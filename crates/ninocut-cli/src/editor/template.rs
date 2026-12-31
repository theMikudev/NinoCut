//! M39 slot-based project templates: `.ninocut/template.json`.
//!
//! Templates are bounded, strict, project-local manifests over the existing
//! editable project. They expose typed slots bound to existing node/property
//! targets, optional defaults/ranges/enums, and node/property locks. Slots
//! apply through the same node edit semantics as `node update` and
//! `project patch apply`, with atomic save, readback, rollback, dry-run,
//! idempotence, visibility impact reporting, and diagnostic text-layout
//! checks. The template manifest itself is read-only for every command.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use ninocut_core::{AssetId, Color, ErrorCode, ErrorInfo, NodeId, Vec2, Vec3};
use ninocut_engine::{EngineError, Project, SceneRenderer};
use ninocut_scene::{ContentHash, Node, NodeKind, Scene, SceneError};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::cli::ProjectTemplateCommand;
use crate::editor::common::{
    engine_error, parse_color_arg, project_payload, read_project_json_bytes,
    read_project_json_string, scene_error, ProjectArg,
};
use crate::editor::node::apply_node_edits;
use crate::editor::project::color_hex;
use crate::editor_cli::NodeEditArgs;
use crate::output::Output;

/// Input document schema for `.ninocut/template.json`.
pub(crate) const TEMPLATE_SCHEMA: &str = "ninocut.template/v1";
/// Output payload schema for `project template validate/show/apply`.
pub(crate) const TEMPLATE_RESULT_SCHEMA: &str = "ninocut.project.template/v1";

const TEMPLATE_DIR: &str = ".ninocut";
const TEMPLATE_FILE: &str = "template.json";

/// Maximum size in bytes of `.ninocut/template.json` and `--values FILE`.
pub(crate) const MAX_TEMPLATE_JSON_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_TEMPLATE_VALUES_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_TEMPLATE_SLOTS: usize = 64;
pub(crate) const MAX_TEMPLATE_LOCK_ENTRIES: usize = 64;
pub(crate) const MAX_LOCKED_PROPERTIES_PER_NODE: usize = 32;
pub(crate) const MAX_TEMPLATE_ID_CHARS: usize = 128;
pub(crate) const MAX_TEMPLATE_NAME_CHARS: usize = 128;
pub(crate) const MAX_TEMPLATE_DESCRIPTION_CHARS: usize = 1024;
pub(crate) const MAX_SLOT_DESCRIPTION_CHARS: usize = 1024;
pub(crate) const MAX_SLOT_NAME_CHARS: usize = 64;
pub(crate) const MAX_SLOT_TEXT_CHARS: usize = 4096;
pub(crate) const MAX_SLOT_ENUM_VALUES: usize = 64;
pub(crate) const MAX_TEMPLATE_ISSUES: usize = 32;
const MAX_APPLY_WARNINGS: usize = 64;
const MAX_TEXT_LAYOUT_WARNINGS_PER_NODE: usize = 16;
const MAX_VARIATION_AXES: usize = 8;
const MAX_VARIATION_CHOICES: usize = 64;
const MAX_VARIATION_COMBINATIONS: usize = 1024;
const MAX_VARIATION_VARIANTS: usize = 256;
const VARIATION_MANIFEST_FILE: &str = "variants.json";
const VARIATION_RESULT_SCHEMA: &str = "ninocut.template.variations/v1";

const IMAGE_ASSET_EXTENSIONS: &[&str] = &[
    "png", "gif", "webp", "jpg", "jpeg", "bmp", "dds", "ktx2", "tga", "ico", "cur", "xbm", "xpm", "pcx", "pict", "pct", "dpx", "cin", "emf", "wmf", "xwd", "ras", "sun", "sgi", "rgb", "bw", "rgba",
    "tif", "tiff", "exr", "hdr", "pic", "icns", "avif", "heic", "heif", "qoi", "jxl", "jp2", "j2k", "j2c", "jph", "pnm", "ppm",
    "pgm", "pbm", "pam", "psd",
];
const VIDEO_ASSET_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "mxf", "apv", "m1v", "m2v", "mpv", "ogv", "ivf", "h264", "hevc", "h265", "ts", "flv",
];

/// Clean slot target allowlist. Vector-valued transform/size properties bind
/// to `text` strings (`x,y[,z]` / `w,h`) or to numeric component paths
/// (`position.x`, `size.width`, ...).
pub(crate) const SUPPORTED_SLOT_PROPERTIES: &[&str] = &[
    "visible",
    "opacity",
    "position",
    "position.x",
    "position.y",
    "position.z",
    "rotation",
    "rotation.x",
    "rotation.y",
    "rotation.z",
    "scale",
    "scale.x",
    "scale.y",
    "scale.z",
    "fill",
    "stroke_color",
    "stroke_width",
    "size",
    "size.width",
    "size.height",
    "corner_radius",
    "adjustment",
    "asset",
    "looped",
    "volume",
    "speed",
    "content",
    "font_family",
    "font_size",
    "font_weight",
    "font_style",
    "text_color",
    "line_height",
    "letter_spacing",
    "max_width",
    "box_size",
];

/// Canonical lockable node properties (includes the full patch set-field
/// surface; vector component and corner aliases normalize to these names).
const LOCKABLE_PROPERTIES: &[&str] = &[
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotType {
    Text,
    Color,
    Image,
    Video,
    Number,
    Boolean,
}

impl SlotType {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "text" => Some(Self::Text),
            "color" => Some(Self::Color),
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "number" => Some(Self::Number),
            "boolean" => Some(Self::Boolean),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Color => "color",
            Self::Image => "image",
            Self::Video => "video",
            Self::Number => "number",
            Self::Boolean => "boolean",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum SlotValue {
    Text(String),
    Color(Color),
    Image(String),
    Video(String),
    Number(f32),
    Boolean(bool),
}

impl SlotValue {
    fn to_json(&self) -> Value {
        match self {
            Self::Text(text) | Self::Image(text) | Self::Video(text) => json!(text),
            Self::Color(color) => serde_json::to_value(color).unwrap_or(Value::Null),
            Self::Number(number) => json!(number),
            Self::Boolean(value) => json!(value),
        }
    }
}

#[derive(Debug, Clone)]
struct SlotTarget {
    node: NodeId,
    property: String,
}

#[derive(Debug, Clone)]
struct TemplateSlot {
    slot_type: SlotType,
    required: bool,
    default_raw: Option<Value>,
    default_resolved: Option<SlotValue>,
    min: Option<f32>,
    max: Option<f32>,
    enum_key: Option<&'static str>,
    enum_raw: Option<Vec<Value>>,
    enum_resolved: Option<Vec<SlotValue>>,
    max_length: Option<usize>,
    description: Option<String>,
    target: SlotTarget,
}

#[derive(Debug, Clone)]
enum LockEntry {
    WholeNode(NodeId),
    Properties {
        node: NodeId,
        properties: Vec<String>,
    },
}

#[derive(Debug, Clone)]
struct TemplateDefinition {
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    slots: BTreeMap<String, TemplateSlot>,
    locked: Vec<LockEntry>,
}

#[derive(Debug, Clone)]
pub(crate) struct TemplateIssue {
    pub(crate) code: &'static str,
    pub(crate) severity: &'static str,
    pub(crate) message: String,
    pub(crate) field: Option<String>,
    pub(crate) slot: Option<String>,
    pub(crate) node: Option<String>,
    pub(crate) property: Option<String>,
}

impl TemplateIssue {
    fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: "error",
            message: message.into(),
            field: None,
            slot: None,
            node: None,
            property: None,
        }
    }

    fn with_field(mut self, field: impl Into<String>) -> Self {
        let field = field.into();
        if !field.is_empty() {
            self.field = Some(field);
        }
        self
    }

    fn with_slot(mut self, slot: impl Into<String>) -> Self {
        self.slot = Some(slot.into());
        self
    }

    fn with_node(mut self, node: impl Into<String>) -> Self {
        self.node = Some(node.into());
        self
    }

    fn with_property(mut self, property: impl Into<String>) -> Self {
        self.property = Some(property.into());
        self
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("severity".to_owned(), json!(self.severity));
        object.insert("code".to_owned(), json!(self.code));
        object.insert("message".to_owned(), json!(self.message));
        if let Some(field) = &self.field {
            object.insert("field".to_owned(), json!(field));
        }
        if let Some(slot) = &self.slot {
            object.insert("slot".to_owned(), json!(slot));
        }
        if let Some(node) = &self.node {
            object.insert("node".to_owned(), json!(node));
        }
        if let Some(property) = &self.property {
            object.insert("property".to_owned(), json!(property));
        }
        Value::Object(object)
    }
}

struct IssueCollector {
    issues: Vec<TemplateIssue>,
    truncated: bool,
}

impl IssueCollector {
    fn new() -> Self {
        Self {
            issues: Vec::new(),
            truncated: false,
        }
    }

    fn push(&mut self, issue: TemplateIssue) {
        if self.issues.len() < MAX_TEMPLATE_ISSUES {
            self.issues.push(issue);
        } else {
            self.truncated = true;
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TemplateLocks {
    whole_nodes: BTreeSet<NodeId>,
    properties: BTreeMap<NodeId, BTreeSet<String>>,
}

impl TemplateLocks {
    fn from_definition(definition: &TemplateDefinition) -> Self {
        let mut locks = Self {
            whole_nodes: BTreeSet::new(),
            properties: BTreeMap::new(),
        };
        for entry in &definition.locked {
            match entry {
                LockEntry::WholeNode(node) => {
                    locks.whole_nodes.insert(node.clone());
                }
                LockEntry::Properties { node, properties } => {
                    locks
                        .properties
                        .entry(node.clone())
                        .or_default()
                        .extend(properties.iter().cloned());
                }
            }
        }
        locks
    }

    fn is_whole_locked(&self, id: &NodeId) -> bool {
        self.whole_nodes.contains(id)
    }

    fn is_property_locked(&self, id: &NodeId, property: &str) -> bool {
        let canonical = canonical_lock_property(property);
        self.properties
            .get(id)
            .is_some_and(|properties| properties.contains(canonical))
    }

    fn first_locked_property(&self, id: &NodeId) -> Option<String> {
        self.properties
            .get(id)
            .and_then(|properties| properties.iter().next().cloned())
    }

    fn node_has_locks(&self, id: &NodeId) -> bool {
        self.is_whole_locked(id) || self.properties.contains_key(id)
    }

    pub(crate) fn check_update_fields(
        &self,
        operation: &str,
        id: &NodeId,
        fields: &[&str],
    ) -> Result<(), ErrorInfo> {
        if self.is_whole_locked(id) {
            return Err(locked_mutation_error(
                operation,
                id,
                None,
                "node is locked as a whole",
            ));
        }
        let mut names: Vec<&str> = fields
            .iter()
            .map(|field| canonical_lock_property(*field))
            .collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            if self
                .properties
                .get(id)
                .is_some_and(|properties| properties.contains(name))
            {
                return Err(locked_mutation_error(
                    operation,
                    id,
                    Some(name),
                    format!("property `{name}` is locked"),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_create(
        &self,
        operation: &str,
        id: &NodeId,
        parent: Option<&NodeId>,
    ) -> Result<(), ErrorInfo> {
        if let Some(parent) = parent {
            if self.is_whole_locked(parent) {
                return Err(locked_mutation_error(
                    operation,
                    parent,
                    None,
                    "creating a child alters a locked node",
                ));
            }
        }
        if self.node_has_locks(id) {
            return Err(locked_mutation_error(
                operation,
                id,
                self.first_locked_property(id).as_deref(),
                "node id is locked",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_delete(
        &self,
        operation: &str,
        scene: &Scene,
        id: &NodeId,
    ) -> Result<(), ErrorInfo> {
        for candidate in scene.subtree_preorder(id) {
            if self.is_whole_locked(&candidate) {
                return Err(locked_mutation_error(
                    operation,
                    &candidate,
                    None,
                    "deleting the subtree alters a locked node",
                ));
            }
            if let Some(property) = self.first_locked_property(&candidate) {
                return Err(locked_mutation_error(
                    operation,
                    &candidate,
                    Some(&property),
                    "deleting the node alters locked properties",
                ));
            }
        }
        let mut current = scene.node(id).and_then(|node| node.parent.clone());
        while let Some(ancestor) = current {
            if self.is_whole_locked(&ancestor) {
                return Err(locked_mutation_error(
                    operation,
                    &ancestor,
                    None,
                    "deleting a descendant alters a locked node",
                ));
            }
            current = scene
                .node(&ancestor)
                .and_then(|node| node.parent.clone());
        }
        Ok(())
    }

    pub(crate) fn check_reparent(
        &self,
        operation: &str,
        scene: &Scene,
        id: &NodeId,
        new_parent: Option<&NodeId>,
    ) -> Result<(), ErrorInfo> {
        for candidate in scene.subtree_preorder(id) {
            if self.is_whole_locked(&candidate) {
                return Err(locked_mutation_error(
                    operation,
                    &candidate,
                    None,
                    "reparenting alters a locked node",
                ));
            }
        }
        if let Some(parent) = new_parent {
            if self.is_whole_locked(parent) {
                return Err(locked_mutation_error(
                    operation,
                    parent,
                    None,
                    "reparenting under a locked node alters its children",
                ));
            }
        }
        let old_parent = scene.node(id).and_then(|node| node.parent.clone());
        if let Some(old_parent) = old_parent {
            if Some(&old_parent) != new_parent && self.is_whole_locked(&old_parent) {
                return Err(locked_mutation_error(
                    operation,
                    &old_parent,
                    None,
                    "removing a child alters a locked node",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_reorder(
        &self,
        operation: &str,
        scene: &Scene,
        id: &NodeId,
    ) -> Result<(), ErrorInfo> {
        if self.is_whole_locked(id) {
            return Err(locked_mutation_error(
                operation,
                id,
                None,
                "reordering a locked node is blocked",
            ));
        }
        if let Some(parent) = scene.node(id).and_then(|node| node.parent.clone()) {
            if self.is_whole_locked(&parent) {
                return Err(locked_mutation_error(
                    operation,
                    &parent,
                    None,
                    "reordering a child alters a locked node",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_duplicate(
        &self,
        operation: &str,
        scene: &Scene,
        source: &NodeId,
        new_id: &NodeId,
    ) -> Result<(), ErrorInfo> {
        if self.is_whole_locked(source) {
            return Err(locked_mutation_error(
                operation,
                source,
                None,
                "duplicating a locked node is blocked",
            ));
        }
        if self.node_has_locks(source) {
            return Err(locked_mutation_error(
                operation,
                source,
                self.first_locked_property(source).as_deref(),
                "duplicating a node with locked properties is blocked",
            ));
        }
        if self.node_has_locks(new_id) {
            return Err(locked_mutation_error(
                operation,
                new_id,
                self.first_locked_property(new_id).as_deref(),
                "new node id is locked",
            ));
        }
        let parent = scene.node(source).and_then(|node| node.parent.clone());
        if let Some(parent) = parent {
            if self.is_whole_locked(&parent) {
                return Err(locked_mutation_error(
                    operation,
                    &parent,
                    None,
                    "duplicating into a locked node alters it",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn check_import(
        &self,
        operation: &str,
        scene: &Scene,
        imported: &[Node],
        parent: Option<&NodeId>,
    ) -> Result<(), ErrorInfo> {
        if let Some(parent) = parent {
            if self.is_whole_locked(parent) {
                return Err(locked_mutation_error(
                    operation,
                    parent,
                    None,
                    "importing children under a locked node alters it",
                ));
            }
        }
        for node in imported {
            if self.node_has_locks(&node.id) {
                return Err(locked_mutation_error(
                    operation,
                    &node.id,
                    self.first_locked_property(&node.id).as_deref(),
                    "import would replace or collide with a locked node",
                ));
            }
            if let Some(parent) = &node.parent {
                if self.is_whole_locked(parent) {
                    return Err(locked_mutation_error(
                        operation,
                        parent,
                        None,
                        "imported parent is locked",
                    ));
                }
            }
            for child in &node.children {
                if self.is_whole_locked(child) {
                    return Err(locked_mutation_error(
                        operation,
                        child,
                        None,
                        "import would reparent a locked node",
                    ));
                }
            }
            if scene.node(&node.id).is_some() {
                for candidate in scene.subtree_preorder(&node.id) {
                    if candidate != node.id && self.node_has_locks(&candidate) {
                        return Err(locked_mutation_error(
                            operation,
                            &candidate,
                            self.first_locked_property(&candidate).as_deref(),
                            "import replaces a subtree containing a locked node",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn locked_target_reason(&self, slot: &TemplateSlot) -> Option<(Option<String>, String)> {
        if self.is_whole_locked(&slot.target.node) {
            return Some((
                None,
                format!("target node `{}` is locked as a whole", slot.target.node),
            ));
        }
        let canonical = canonical_slot_property(&slot.target.property);
        if self.is_property_locked(&slot.target.node, canonical) {
            return Some((
                Some(canonical.to_owned()),
                format!("target property `{canonical}` is locked"),
            ));
        }
        None
    }
}

fn locked_mutation_error(
    operation: &str,
    node: &NodeId,
    property: Option<&str>,
    detail: impl AsRef<str>,
) -> ErrorInfo {
    let mut message = format!("{operation} blocked by project template lock on node `{node}`");
    if let Some(property) = property {
        message.push_str(&format!(" property `{property}`"));
    }
    message.push_str(&format!(": {}", detail.as_ref()));
    let mut error = ErrorInfo::new(ErrorCode::InvalidState, message)
        .with_context("kind", "template_locked")
        .with_context("operation", operation)
        .with_context("node", node.to_string());
    if let Some(property) = property {
        error = error.with_context("property", property);
    }
    error
}

#[derive(Debug)]
pub(crate) struct TemplateState {
    path: PathBuf,
    present: bool,
    revision: Option<String>,
    size_bytes: Option<u64>,
    definition: Option<TemplateDefinition>,
    issues: Vec<TemplateIssue>,
    errors_truncated: bool,
}

impl TemplateState {
    pub(crate) fn is_valid(&self) -> bool {
        self.present && self.definition.is_some() && self.issues.is_empty()
    }

    pub(crate) fn status(&self) -> &'static str {
        if !self.present {
            "absent"
        } else if self.is_valid() {
            "valid"
        } else {
            "invalid"
        }
    }
}

struct TemplateLocation {
    path: PathBuf,
    exists: bool,
    canonical: Option<PathBuf>,
}

enum BoundedReadError {
    TooLarge { size: u64 },
    Io(String),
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

fn sorted_keys(object: &Map<String, Value>) -> Vec<&String> {
    let mut keys: Vec<&String> = object.keys().collect();
    keys.sort();
    keys
}

fn canonical_lock_property(property: &str) -> &str {
    match property {
        "position.x" | "position.y" | "position.z" => "position",
        "rotation.x" | "rotation.y" | "rotation.z" => "rotation",
        "scale.x" | "scale.y" | "scale.z" => "scale",
        "size.width" | "size.height" => "size",
        "corner_top_left" | "corner_top_right" | "corner_bottom_right"
        | "corner_bottom_left" => "corner_radius",
        other => other,
    }
}

fn canonical_slot_property(property: &str) -> &'static str {
    match property {
        "visible" => "visible",
        "opacity" => "opacity",
        "position" | "position.x" | "position.y" | "position.z" => "position",
        "rotation" | "rotation.x" | "rotation.y" | "rotation.z" => "rotation",
        "scale" | "scale.x" | "scale.y" | "scale.z" => "scale",
        "fill" => "fill",
        "stroke_color" => "stroke_color",
        "stroke_width" => "stroke_width",
        "size" | "size.width" | "size.height" => "size",
        "corner_radius" => "corner_radius",
        "adjustment" => "adjustment",
        "asset" => "asset",
        "looped" => "looped",
        "volume" => "volume",
        "speed" => "speed",
        "content" => "content",
        "font_family" => "font_family",
        "font_size" => "font_size",
        "font_weight" => "font_weight",
        "font_style" => "font_style",
        "text_color" => "text_color",
        "line_height" => "line_height",
        "letter_spacing" => "letter_spacing",
        "max_width" => "max_width",
        "box_size" => "box_size",
        _ => "unknown",
    }
}

fn normalize_lock_property(property: &str) -> Option<String> {
    let canonical = canonical_lock_property(property);
    if LOCKABLE_PROPERTIES.contains(&canonical) {
        Some(canonical.to_owned())
    } else {
        None
    }
}

fn valid_slot_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SLOT_NAME_CHARS
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_template_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_TEMPLATE_ID_CHARS
        && value.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn bounded_text(
    value: &str,
    label: &str,
    max_chars: usize,
    allow_empty: bool,
) -> Result<(), String> {
    if !allow_empty && value.trim().is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{label} exceeds {max_chars} characters"));
    }
    if value
        .chars()
        .any(|c| c == '\0' || (c.is_control() && c != '\n' && c != '\t'))
    {
        return Err(format!("{label} contains control characters"));
    }
    Ok(())
}

fn template_path_for_project(project_file: &Path) -> PathBuf {
    let directory = project_file.parent().unwrap_or_else(|| Path::new("."));
    directory.join(TEMPLATE_DIR).join(TEMPLATE_FILE)
}

fn template_issue(code: &'static str, message: impl Into<String>) -> TemplateIssue {
    TemplateIssue::error(code, message)
}

fn inspect_template_location(
    project_file: &Path,
) -> Result<TemplateLocation, (PathBuf, TemplateIssue)> {
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let file_path = template_path_for_project(project_file);
    let project_dir_canon = std::fs::canonicalize(project_dir).map_err(|error| {
        (
            file_path.clone(),
            template_issue(
                "template_unreadable",
                format!("resolve project directory for template: {error}"),
            ),
        )
    })?;
    let ninocut_dir = project_dir.join(TEMPLATE_DIR);
    let metadata = match std::fs::symlink_metadata(&ninocut_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TemplateLocation {
                path: file_path,
                exists: false,
                canonical: None,
            });
        }
        Err(error) => {
            return Err((
                file_path,
                template_issue(
                    "template_unreadable",
                    format!(
                        "inspect project template directory {}: {error}",
                        ninocut_dir.display()
                    ),
                ),
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template directory {} is a symlink; symlinks are rejected",
                    ninocut_dir.display()
                ),
            )
            .with_field(TEMPLATE_DIR),
        ));
    }
    if !metadata.is_dir() {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template directory {} is not a directory",
                    ninocut_dir.display()
                ),
            )
            .with_field(TEMPLATE_DIR),
        ));
    }
    let dir_canon = std::fs::canonicalize(&ninocut_dir).map_err(|error| {
        (
            file_path.clone(),
            template_issue(
                "template_unreadable",
                format!(
                    "resolve project template directory {}: {error}",
                    ninocut_dir.display()
                ),
            ),
        )
    })?;
    if dir_canon == project_dir_canon || !crate::session::is_within(&project_dir_canon, &dir_canon) {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template directory {} resolves outside the project directory; escapes are rejected",
                    ninocut_dir.display()
                ),
            )
            .with_field(TEMPLATE_DIR),
        ));
    }
    let template_file = ninocut_dir.join(TEMPLATE_FILE);
    let metadata = match std::fs::symlink_metadata(&template_file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TemplateLocation {
                path: file_path,
                exists: false,
                canonical: None,
            });
        }
        Err(error) => {
            return Err((
                file_path,
                template_issue(
                    "template_unreadable",
                    format!(
                        "inspect project template file {}: {error}",
                        template_file.display()
                    ),
                ),
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template file {} is a symlink; symlinks are rejected",
                    template_file.display()
                ),
            )
            .with_field(TEMPLATE_FILE),
        ));
    }
    if !metadata.is_file() {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template path {} is not a regular file",
                    template_file.display()
                ),
            )
            .with_field(TEMPLATE_FILE),
        ));
    }
    let template_canon = std::fs::canonicalize(&template_file).map_err(|error| {
        (
            file_path.clone(),
            template_issue(
                "template_unreadable",
                format!(
                    "resolve project template file {}: {error}",
                    template_file.display()
                ),
            ),
        )
    })?;
    if template_canon == dir_canon || !crate::session::is_within(&dir_canon, &template_canon) {
        return Err((
            file_path,
            template_issue(
                "template_unsafe_path",
                format!(
                    "project template file {} resolves outside the project template directory; escapes are rejected",
                    template_file.display()
                ),
            )
            .with_field(TEMPLATE_FILE),
        ));
    }
    Ok(TemplateLocation {
        path: file_path,
        exists: true,
        canonical: Some(template_canon),
    })
}

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, BoundedReadError> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| BoundedReadError::Io(format!("read metadata: {error}")))?;
    if metadata.len() > max_bytes {
        return Err(BoundedReadError::TooLarge {
            size: metadata.len(),
        });
    }
    let file = std::fs::File::open(path)
        .map_err(|error| BoundedReadError::Io(format!("open: {error}")))?;
    let mut limited = file.take(max_bytes.saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| BoundedReadError::Io(format!("read: {error}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(BoundedReadError::TooLarge {
            size: bytes.len() as u64,
        });
    }
    Ok(bytes)
}

/// Load and validate `.ninocut/template.json` against the supplied project.
pub(crate) fn load_template_state(project_file: &Path, project: &Project) -> TemplateState {
    let location = match inspect_template_location(project_file) {
        Ok(location) => location,
        Err((failed_path, issue)) => {
            return TemplateState {
                path: failed_path,
                present: true,
                revision: None,
                size_bytes: None,
                definition: None,
                issues: vec![issue],
                errors_truncated: false,
            };
        }
    };
    if !location.exists {
        return TemplateState {
            path: location.path,
            present: false,
            revision: None,
            size_bytes: None,
            definition: None,
            issues: Vec::new(),
            errors_truncated: false,
        };
    }
    let path_text = location.path.display().to_string();
    let canonical = match location.canonical {
        Some(canonical) => canonical,
        None => {
            return TemplateState {
                path: location.path,
                present: true,
                revision: None,
                size_bytes: None,
                definition: None,
                issues: vec![template_issue(
                    "template_unsafe_path",
                    "project template path could not be resolved",
                )],
                errors_truncated: false,
            };
        }
    };
    let bytes = match read_bounded_bytes(&canonical, MAX_TEMPLATE_JSON_BYTES) {
        Ok(bytes) => bytes,
        Err(BoundedReadError::TooLarge { size }) => {
            return TemplateState {
                path: location.path,
                present: true,
                revision: None,
                size_bytes: Some(size),
                definition: None,
                issues: vec![template_issue(
                    "template_oversized",
                    format!(
                        "project template {path_text} is larger than {MAX_TEMPLATE_JSON_BYTES} bytes"
                    ),
                )],
                errors_truncated: false,
            };
        }
        Err(BoundedReadError::Io(message)) => {
            return TemplateState {
                path: location.path,
                present: true,
                revision: None,
                size_bytes: None,
                definition: None,
                issues: vec![template_issue(
                    "template_unreadable",
                    format!("project template {path_text} could not be read: {message}"),
                )],
                errors_truncated: false,
            };
        }
    };
    let revision = sha256_hex(&bytes);
    let size_bytes = bytes.len() as u64;
    let raw = match String::from_utf8(bytes) {
        Ok(raw) => raw,
        Err(_) => {
            return TemplateState {
                path: location.path,
                present: true,
                revision: Some(revision),
                size_bytes: Some(size_bytes),
                definition: None,
                issues: vec![template_issue(
                    "template_invalid_utf8",
                    "project template is not valid UTF-8",
                )],
                errors_truncated: false,
            };
        }
    };
    let value: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            return TemplateState {
                path: location.path,
                present: true,
                revision: Some(revision),
                size_bytes: Some(size_bytes),
                definition: None,
                issues: vec![template_issue(
                    "template_invalid_json",
                    format!("invalid project template JSON: {error}"),
                )],
                errors_truncated: false,
            };
        }
    };
    let mut collector = IssueCollector::new();
    let definition = parse_template_document(&value, project, &mut collector);
    if definition.is_none() && collector.issues.is_empty() {
        collector.push(template_issue(
            "template_invalid_schema",
            format!("project template must declare schema `{TEMPLATE_SCHEMA}`"),
        ));
    }
    TemplateState {
        path: location.path,
        present: true,
        revision: Some(revision),
        size_bytes: Some(size_bytes),
        definition,
        issues: collector.issues,
        errors_truncated: collector.truncated,
    }
}

fn parse_optional_bounded_text(
    value: Option<&Value>,
    field: &str,
    max_chars: usize,
    allow_empty: bool,
    issues: &mut IssueCollector,
) -> Option<String> {
    let value = value?;
    let Some(text) = value.as_str() else {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "template field `{field}` must be a string, got {}",
                    json_type_name(value)
                ),
            )
            .with_field(field),
        );
        return None;
    };
    if let Err(message) = bounded_text(
        text,
        &format!("template field `{field}`"),
        max_chars,
        allow_empty,
    ) {
        issues.push(TemplateIssue::error("template_invalid_field", message).with_field(field));
        return None;
    }
    Some(text.to_owned())
}

fn parse_optional_identifier(
    value: Option<&Value>,
    field: &str,
    issues: &mut IssueCollector,
) -> Option<String> {
    let value = value?;
    let Some(text) = value.as_str() else {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "template field `{field}` must be a string, got {}",
                    json_type_name(value)
                ),
            )
            .with_field(field),
        );
        return None;
    };
    if !valid_template_id(text) {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "template field `{field}` must be 1..={MAX_TEMPLATE_ID_CHARS} characters starting with an ASCII letter or digit and containing only letters, digits, '.', '_' or '-'"
                ),
            )
            .with_field(field),
        );
        return None;
    }
    Some(text.to_owned())
}

fn parse_locked(
    value: Option<&Value>,
    project: &Project,
    issues: &mut IssueCollector,
) -> (Vec<LockEntry>, TemplateLocks) {
    let mut entries = Vec::new();
    let mut locks = TemplateLocks {
        whole_nodes: BTreeSet::new(),
        properties: BTreeMap::new(),
    };
    let Some(value) = value else {
        return (entries, locks);
    };
    let Some(array) = value.as_array() else {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "template field `locked` must be an array, got {}",
                    json_type_name(value)
                ),
            )
            .with_field("locked"),
        );
        return (entries, locks);
    };
    if array.len() > MAX_TEMPLATE_LOCK_ENTRIES {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "`locked` contains {} entries; the maximum is {MAX_TEMPLATE_LOCK_ENTRIES}",
                    array.len()
                ),
            )
            .with_field("locked"),
        );
    }
    for (index, item) in array.iter().enumerate().take(MAX_TEMPLATE_LOCK_ENTRIES) {
        let field = format!("locked[{index}]");
        match item {
            Value::String(text) => {
                let node = match NodeId::new(text.clone()) {
                    Ok(node) => node,
                    Err(error) => {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_node",
                                format!("invalid locked node id `{text}`: {error}"),
                            )
                            .with_field(&field),
                        );
                        continue;
                    }
                };
                if project.scene.node(&node).is_none() {
                    issues.push(
                        TemplateIssue::error(
                            "lock_node_missing",
                            format!("locked node `{node}` does not exist in the project scene"),
                        )
                        .with_field(&field)
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                if locks.whole_nodes.contains(&node) {
                    issues.push(
                        TemplateIssue::error(
                            "lock_duplicate",
                            format!("node `{node}` is locked more than once"),
                        )
                        .with_field(&field)
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                if locks.properties.contains_key(&node) {
                    issues.push(
                        TemplateIssue::error(
                            "lock_conflict",
                            format!(
                                "node `{node}` has both a whole-node lock and a per-property lock"
                            ),
                        )
                        .with_field(&field)
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                locks.whole_nodes.insert(node.clone());
                entries.push(LockEntry::WholeNode(node));
            }
            Value::Object(object) => {
                for key in sorted_keys(object) {
                    if key != "node" && key != "properties" {
                        issues.push(
                            TemplateIssue::error(
                                "lock_unknown_field",
                                format!("unknown locked entry field `{key}`"),
                            )
                            .with_field(format!("{field}.{key}")),
                        );
                    }
                }
                let node = match object.get("node") {
                    Some(Value::String(text)) => match NodeId::new(text.clone()) {
                        Ok(node) => node,
                        Err(error) => {
                            issues.push(
                                TemplateIssue::error(
                                    "lock_invalid_node",
                                    format!("invalid locked node id `{text}`: {error}"),
                                )
                                .with_field(format!("{field}.node")),
                            );
                            continue;
                        }
                    },
                    Some(other) => {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_node",
                                format!(
                                    "locked entry field `node` must be a node id string, got {}",
                                    json_type_name(other)
                                ),
                            )
                            .with_field(format!("{field}.node")),
                        );
                        continue;
                    }
                    None => {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_node",
                                "locked property entry is missing required field `node`",
                            )
                            .with_field(format!("{field}.node")),
                        );
                        continue;
                    }
                };
                if project.scene.node(&node).is_none() {
                    issues.push(
                        TemplateIssue::error(
                            "lock_node_missing",
                            format!("locked node `{node}` does not exist in the project scene"),
                        )
                        .with_field(format!("{field}.node"))
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                let properties_value = match object.get("properties") {
                    Some(value) => value,
                    None => {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_field",
                                "locked property entry is missing required field `properties`",
                            )
                            .with_field(format!("{field}.properties"))
                            .with_node(node.to_string()),
                        );
                        continue;
                    }
                };
                let Some(properties_array) = properties_value.as_array() else {
                    issues.push(
                        TemplateIssue::error(
                            "lock_invalid_field",
                            format!(
                                "locked entry field `properties` must be an array, got {}",
                                json_type_name(properties_value)
                            ),
                        )
                        .with_field(format!("{field}.properties"))
                        .with_node(node.to_string()),
                    );
                    continue;
                };
                if properties_array.is_empty() {
                    issues.push(
                        TemplateIssue::error(
                            "lock_invalid_field",
                            "locked entry field `properties` must contain at least one property",
                        )
                        .with_field(format!("{field}.properties"))
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                if properties_array.len() > MAX_LOCKED_PROPERTIES_PER_NODE {
                    issues.push(
                        TemplateIssue::error(
                            "lock_invalid_field",
                            format!(
                                "locked entry for node `{node}` contains {} properties; the maximum is {MAX_LOCKED_PROPERTIES_PER_NODE}",
                                properties_array.len()
                            ),
                        )
                        .with_field(format!("{field}.properties"))
                        .with_node(node.to_string()),
                    );
                }
                let mut properties = BTreeSet::new();
                for (prop_index, prop_value) in properties_array
                    .iter()
                    .enumerate()
                    .take(MAX_LOCKED_PROPERTIES_PER_NODE)
                {
                    let prop_field = format!("{field}.properties[{prop_index}]");
                    let Some(prop_text) = prop_value.as_str() else {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_property",
                                format!(
                                    "locked property must be a string, got {}",
                                    json_type_name(prop_value)
                                ),
                            )
                            .with_field(&prop_field)
                            .with_node(node.to_string()),
                        );
                        continue;
                    };
                    let Some(canonical) = normalize_lock_property(prop_text) else {
                        issues.push(
                            TemplateIssue::error(
                                "lock_invalid_property",
                                format!(
                                    "unknown or unsupported locked property `{prop_text}` on node `{node}`"
                                ),
                            )
                            .with_field(&prop_field)
                            .with_node(node.to_string())
                            .with_property(prop_text),
                        );
                        continue;
                    };
                    if !properties.insert(canonical.clone()) {
                        issues.push(
                            TemplateIssue::error(
                                "lock_duplicate",
                                format!(
                                    "locked property `{canonical}` is repeated for node `{node}`"
                                ),
                            )
                            .with_field(&prop_field)
                            .with_node(node.to_string())
                            .with_property(canonical),
                        );
                    }
                }
                if properties.is_empty() {
                    continue;
                }
                if locks.whole_nodes.contains(&node) {
                    issues.push(
                        TemplateIssue::error(
                            "lock_conflict",
                            format!(
                                "node `{node}` has both a whole-node lock and a per-property lock"
                            ),
                        )
                        .with_field(&field)
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                if locks.properties.contains_key(&node) {
                    issues.push(
                        TemplateIssue::error(
                            "lock_conflict",
                            format!(
                                "node `{node}` has multiple per-property lock entries; combine them into one entry"
                            ),
                        )
                        .with_field(&field)
                        .with_node(node.to_string()),
                    );
                    continue;
                }
                let property_list: Vec<String> = properties.iter().cloned().collect();
                locks.properties.insert(node.clone(), properties);
                entries.push(LockEntry::Properties {
                    node,
                    properties: property_list,
                });
            }
            other => {
                issues.push(
                    TemplateIssue::error(
                        "lock_invalid_entry",
                        format!(
                            "locked entry must be a node id string or a {{node, properties}} object, got {}",
                            json_type_name(other)
                        ),
                    )
                    .with_field(field),
                );
            }
        }
    }
    (entries, locks)
}

fn parse_template_document(
    value: &Value,
    project: &Project,
    issues: &mut IssueCollector,
) -> Option<TemplateDefinition> {
    let Some(root) = value.as_object() else {
        issues.push(
            TemplateIssue::error(
                "template_invalid_schema",
                format!(
                    "template document must be a JSON object, got {}",
                    json_type_name(value)
                ),
            )
            .with_field(""),
        );
        return None;
    };
    match root.get("schema") {
        Some(Value::String(schema)) if schema == TEMPLATE_SCHEMA => {}
        Some(Value::String(schema)) => {
            issues.push(
                TemplateIssue::error(
                    "template_invalid_schema",
                    format!(
                        "unsupported template schema `{schema}`; expected `{TEMPLATE_SCHEMA}`"
                    ),
                )
                .with_field("schema"),
            );
            return None;
        }
        Some(other) => {
            issues.push(
                TemplateIssue::error(
                    "template_invalid_schema",
                    format!(
                        "template field `schema` must be a string, got {}",
                        json_type_name(other)
                    ),
                )
                .with_field("schema"),
            );
            return None;
        }
        None => {
            issues.push(
                TemplateIssue::error("template_invalid_schema", "missing required field `schema`")
                    .with_field("schema"),
            );
            return None;
        }
    }
    for key in sorted_keys(root) {
        if !matches!(
            key.as_str(),
            "schema" | "id" | "name" | "description" | "slots" | "locked"
        ) {
            issues.push(
                TemplateIssue::error(
                    "template_unknown_field",
                    format!("unknown template field `{key}`"),
                )
                .with_field(key),
            );
        }
    }
    let id = parse_optional_identifier(root.get("id"), "id", issues);
    let name = parse_optional_bounded_text(
        root.get("name"),
        "name",
        MAX_TEMPLATE_NAME_CHARS,
        false,
        issues,
    );
    let description = parse_optional_bounded_text(
        root.get("description"),
        "description",
        MAX_TEMPLATE_DESCRIPTION_CHARS,
        true,
        issues,
    );
    let (locked, locks) = parse_locked(root.get("locked"), project, issues);
    let slots = parse_slots(root.get("slots"), project, &locks, issues);
    Some(TemplateDefinition {
        id,
        name,
        description,
        slots,
        locked,
    })
}

fn parse_slots(
    value: Option<&Value>,
    project: &Project,
    locks: &TemplateLocks,
    issues: &mut IssueCollector,
) -> BTreeMap<String, TemplateSlot> {
    let mut slots = BTreeMap::new();
    let Some(value) = value else {
        return slots;
    };
    let Some(object) = value.as_object() else {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "template field `slots` must be a JSON object, got {}",
                    json_type_name(value)
                ),
            )
            .with_field("slots"),
        );
        return slots;
    };
    let keys = sorted_keys(object);
    if keys.len() > MAX_TEMPLATE_SLOTS {
        issues.push(
            TemplateIssue::error(
                "template_invalid_field",
                format!(
                    "`slots` contains {} slots; the maximum is {MAX_TEMPLATE_SLOTS}",
                    keys.len()
                ),
            )
            .with_field("slots"),
        );
    }
    let mut seen_targets: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut seen_canonical: BTreeMap<(String, String), BTreeMap<String, String>> = BTreeMap::new();
    for name in keys.into_iter().take(MAX_TEMPLATE_SLOTS) {
        if !valid_slot_name(name) {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_name",
                    format!(
                        "invalid slot name `{name}`: use 1..={MAX_SLOT_NAME_CHARS} characters starting with an ASCII letter and containing only letters, digits, '_' or '-'"
                    ),
                )
                .with_field(format!("slots.{name}"))
                .with_slot(name.clone()),
            );
            continue;
        }
        let Some(slot_value) = object.get(name) else {
            continue;
        };
        if let Some(slot) = parse_slot(
            name,
            slot_value,
            project,
            locks,
            issues,
            &mut seen_targets,
            &mut seen_canonical,
        ) {
            slots.insert(name.clone(), slot);
        }
    }
    slots
}

fn parse_number_constraint(
    value: Option<&Value>,
    slot_type: SlotType,
    field: &str,
    base: &str,
    name: &str,
    issues: &mut IssueCollector,
) -> Option<f32> {
    let value = value?;
    if slot_type != SlotType::Number {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_field",
                format!("slot `{name}` field `{field}` is only valid for number slots"),
            )
            .with_field(format!("{base}.{field}"))
            .with_slot(name.to_owned()),
        );
        return None;
    }
    let Some(number) = value.as_f64() else {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_range",
                format!("slot `{name}` field `{field}` must be a finite number"),
            )
            .with_field(format!("{base}.{field}"))
            .with_slot(name.to_owned()),
        );
        return None;
    };
    if !number.is_finite() {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_range",
                format!("slot `{name}` field `{field}` must be a finite number"),
            )
            .with_field(format!("{base}.{field}"))
            .with_slot(name.to_owned()),
        );
        return None;
    }
    let number = number as f32;
    if !number.is_finite() {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_range",
                format!("slot `{name}` field `{field}` must be a finite 32-bit number"),
            )
            .with_field(format!("{base}.{field}"))
            .with_slot(name.to_owned()),
        );
        return None;
    }
    Some(number)
}

#[allow(clippy::too_many_arguments)]
fn parse_slot(
    name: &str,
    value: &Value,
    project: &Project,
    locks: &TemplateLocks,
    issues: &mut IssueCollector,
    seen_targets: &mut BTreeMap<(String, String), String>,
    seen_canonical: &mut BTreeMap<(String, String), BTreeMap<String, String>>,
) -> Option<TemplateSlot> {
    let base = format!("slots.{name}");
    let Some(object) = value.as_object() else {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_field",
                format!(
                    "slot `{name}` must be a JSON object, got {}",
                    json_type_name(value)
                ),
            )
            .with_field(&base)
            .with_slot(name.to_owned()),
        );
        return None;
    };
    const ALLOWED: &[&str] = &[
        "type",
        "default",
        "required",
        "min",
        "max",
        "enum",
        "one_of",
        "target",
        "description",
        "max_length",
    ];
    for key in sorted_keys(object) {
        if !ALLOWED.contains(&key.as_str()) {
            issues.push(
                TemplateIssue::error(
                    "slot_unknown_field",
                    format!("unknown slot field `{key}` in slot `{name}`"),
                )
                .with_field(format!("{base}.{key}"))
                .with_slot(name.to_owned()),
            );
        }
    }
    let slot_type = match object.get("type") {
        Some(Value::String(text)) => match SlotType::parse(text) {
            Some(slot_type) => slot_type,
            None => {
                issues.push(
                    TemplateIssue::error(
                        "slot_invalid_type",
                        format!(
                            "slot `{name}` has unsupported type `{text}`; expected text, color, image, video, number, or boolean"
                        ),
                    )
                    .with_field(format!("{base}.type"))
                    .with_slot(name.to_owned()),
                );
                return None;
            }
        },
        Some(other) => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_type",
                    format!(
                        "slot `{name}` field `type` must be a string, got {}",
                        json_type_name(other)
                    ),
                )
                .with_field(format!("{base}.type"))
                .with_slot(name.to_owned()),
            );
            return None;
        }
        None => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_type",
                    format!("slot `{name}` is missing required field `type`"),
                )
                .with_field(format!("{base}.type"))
                .with_slot(name.to_owned()),
            );
            return None;
        }
    };
    let required = match object.get("required") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(other) => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_field",
                    format!(
                        "slot `{name}` field `required` must be a boolean, got {}",
                        json_type_name(other)
                    ),
                )
                .with_field(format!("{base}.required"))
                .with_slot(name.to_owned()),
            );
            false
        }
    };
    let description = match object.get("description") {
        None => None,
        Some(Value::String(text)) => {
            if let Err(message) = bounded_text(
                text,
                &format!("slot `{name}` description"),
                MAX_SLOT_DESCRIPTION_CHARS,
                true,
            ) {
                issues.push(
                    TemplateIssue::error("slot_invalid_field", message)
                        .with_field(format!("{base}.description"))
                        .with_slot(name.to_owned()),
                );
                None
            } else {
                Some(text.clone())
            }
        }
        Some(other) => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_field",
                    format!(
                        "slot `{name}` field `description` must be a string, got {}",
                        json_type_name(other)
                    ),
                )
                .with_field(format!("{base}.description"))
                .with_slot(name.to_owned()),
            );
            None
        }
    };
    let min = parse_number_constraint(object.get("min"), slot_type, "min", &base, name, issues);
    let max = parse_number_constraint(object.get("max"), slot_type, "max", &base, name, issues);
    if let (Some(min_value), Some(max_value)) = (min, max) {
        if min_value > max_value {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_range",
                    format!("slot `{name}` min {min_value} must not exceed max {max_value}"),
                )
                .with_field(format!("{base}.min"))
                .with_slot(name.to_owned()),
            );
        }
    }
    let max_length = match object.get("max_length") {
        None => None,
        Some(value) => {
            if slot_type != SlotType::Text {
                issues.push(
                    TemplateIssue::error(
                        "slot_invalid_field",
                        format!("slot `{name}` field `max_length` is only valid for text slots"),
                    )
                    .with_field(format!("{base}.max_length"))
                    .with_slot(name.to_owned()),
                );
                None
            } else {
                let parsed = value
                    .as_u64()
                    .and_then(|number| usize::try_from(number).ok())
                    .filter(|limit| (1..=MAX_SLOT_TEXT_CHARS).contains(limit));
                if let Some(limit) = parsed {
                    Some(limit)
                } else {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_max_length",
                            format!(
                                "slot `{name}` max_length must be an integer within 1..={MAX_SLOT_TEXT_CHARS}"
                            ),
                        )
                        .with_field(format!("{base}.max_length"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
            }
        }
    };
    let has_enum = object.contains_key("enum");
    let has_one_of = object.contains_key("one_of");
    let mut enum_key: Option<&'static str> = None;
    let mut enum_raw: Option<Vec<Value>> = None;
    let mut enum_resolved: Option<Vec<SlotValue>> = None;
    let mut enum_indices: Vec<usize> = Vec::new();
    if has_enum && has_one_of {
        issues.push(
            TemplateIssue::error(
                "slot_invalid_field",
                format!("slot `{name}` declares both `enum` and `one_of`; they are aliases"),
            )
            .with_field(format!("{base}.enum"))
            .with_slot(name.to_owned()),
        );
    } else if let Some((key, enum_value)) = if has_enum {
        object
            .get("enum")
            .map(|enum_value| ("enum" as &'static str, enum_value))
    } else {
        object
            .get("one_of")
            .map(|enum_value| ("one_of" as &'static str, enum_value))
    } {
        match enum_value.as_array() {
            None => {
                issues.push(
                    TemplateIssue::error(
                        "slot_invalid_enum",
                        format!(
                            "slot `{name}` field `{key}` must be an array, got {}",
                            json_type_name(enum_value)
                        ),
                    )
                    .with_field(format!("{base}.{key}"))
                    .with_slot(name.to_owned()),
                );
            }
            Some(array) if array.is_empty() => {
                issues.push(
                    TemplateIssue::error(
                        "slot_invalid_enum",
                        format!("slot `{name}` field `{key}` must contain at least one value"),
                    )
                    .with_field(format!("{base}.{key}"))
                    .with_slot(name.to_owned()),
                );
            }
            Some(array) if array.len() > MAX_SLOT_ENUM_VALUES => {
                issues.push(
                    TemplateIssue::error(
                        "slot_invalid_enum",
                        format!(
                            "slot `{name}` field `{key}` contains {} values; the maximum is {MAX_SLOT_ENUM_VALUES}",
                            array.len()
                        ),
                    )
                    .with_field(format!("{base}.{key}"))
                    .with_slot(name.to_owned()),
                );
            }
            Some(array) => {
                let mut raw_values = Vec::new();
                let mut resolved_values = Vec::new();
                for (index, item) in array.iter().enumerate() {
                    let field = format!("{base}.{key}[{index}]");
                    match parse_raw_slot_value(slot_type, item) {
                        Err(message) => {
                            issues.push(
                                TemplateIssue::error(
                                    "slot_invalid_enum",
                                    format!("slot `{name}` {key} value: {message}"),
                                )
                                .with_field(field)
                                .with_slot(name.to_owned()),
                            );
                        }
                        Ok(resolved) => {
                            if let Err(message) = check_value_constraints(
                                min,
                                max,
                                max_length,
                                None,
                                None,
                                &resolved,
                            ) {
                                issues.push(
                                    TemplateIssue::error(
                                        "slot_invalid_enum",
                                        format!("slot `{name}` {key} value: {message}"),
                                    )
                                    .with_field(field)
                                    .with_slot(name.to_owned()),
                                );
                                continue;
                            }
                            if resolved_values.iter().any(|existing| existing == &resolved) {
                                issues.push(
                                    TemplateIssue::error(
                                        "slot_invalid_enum",
                                        format!("slot `{name}` {key} contains a duplicate value"),
                                    )
                                    .with_field(field)
                                    .with_slot(name.to_owned()),
                                );
                                continue;
                            }
                            raw_values.push(item.clone());
                            resolved_values.push(resolved);
                            enum_indices.push(index);
                        }
                    }
                }
                if !raw_values.is_empty() {
                    enum_key = Some(key);
                    enum_raw = Some(raw_values);
                    enum_resolved = Some(resolved_values);
                }
            }
        }
    }

    let mut target_node: Option<NodeId> = None;
    let mut target_property: Option<String> = None;
    let mut canonical_field: Option<&'static str> = None;
    match object.get("target") {
        Some(Value::Object(target_object)) => {
            for key in sorted_keys(target_object) {
                if key != "node" && key != "property" {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!("unknown target field `{key}` in slot `{name}`"),
                        )
                        .with_field(format!("{base}.target.{key}"))
                        .with_slot(name.to_owned()),
                    );
                }
            }
            let parsed_node = match target_object.get("node") {
                Some(Value::String(text)) => match NodeId::new(text.clone()) {
                    Ok(node) => Some(node),
                    Err(error) => {
                        issues.push(
                            TemplateIssue::error(
                                "slot_invalid_target",
                                format!(
                                    "slot `{name}` target node id `{text}` is invalid: {error}"
                                ),
                            )
                            .with_field(format!("{base}.target.node"))
                            .with_slot(name.to_owned()),
                        );
                        None
                    }
                },
                Some(other) => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!(
                                "slot `{name}` target field `node` must be a node id string, got {}",
                                json_type_name(other)
                            ),
                        )
                        .with_field(format!("{base}.target.node"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
                None => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!("slot `{name}` target is missing required field `node`"),
                        )
                        .with_field(format!("{base}.target.node"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
            };
            let parsed_property = match target_object.get("property") {
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                Some(Value::String(_)) => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!("slot `{name}` target field `property` must not be empty"),
                        )
                        .with_field(format!("{base}.target.property"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
                Some(other) => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!(
                                "slot `{name}` target field `property` must be a string, got {}",
                                json_type_name(other)
                            ),
                        )
                        .with_field(format!("{base}.target.property"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
                None => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_target",
                            format!("slot `{name}` target is missing required field `property`"),
                        )
                        .with_field(format!("{base}.target.property"))
                        .with_slot(name.to_owned()),
                    );
                    None
                }
            };
            if let (Some(node_id), Some(property)) = (parsed_node, parsed_property) {
                target_node = Some(node_id.clone());
                target_property = Some(property.clone());
                match project.scene.node(&node_id) {
                    None => {
                        issues.push(
                            TemplateIssue::error(
                                "slot_target_missing",
                                format!("slot `{name}` targets missing node `{node_id}`"),
                            )
                            .with_field(format!("{base}.target.node"))
                            .with_slot(name.to_owned())
                            .with_node(node_id.to_string()),
                        );
                    }
                    Some(node) => {
                        match validate_target_binding(node, &property, slot_type) {
                            Ok(canonical) => {
                                canonical_field = Some(canonical);
                            }
                            Err(error) => {
                                issues.push(binding_issue(
                                    &error, name, &base, &node_id, &property,
                                ));
                            }
                        }
                        if locks.is_whole_locked(&node_id) {
                            issues.push(
                                TemplateIssue::error(
                                    "slot_target_locked",
                                    format!(
                                        "slot `{name}` targets node `{node_id}` which is locked as a whole"
                                    ),
                                )
                                .with_field(format!("{base}.target"))
                                .with_slot(name.to_owned())
                                .with_node(node_id.to_string())
                                .with_property(property.clone()),
                            );
                        } else if let Some(canonical) = canonical_field {
                            if locks.is_property_locked(&node_id, canonical) {
                                issues.push(
                                    TemplateIssue::error(
                                        "slot_target_locked",
                                        format!(
                                            "slot `{name}` targets locked property `{canonical}` on node `{node_id}`"
                                        ),
                                    )
                                    .with_field(format!("{base}.target.property"))
                                    .with_slot(name.to_owned())
                                    .with_node(node_id.to_string())
                                    .with_property(canonical.to_owned()),
                                );
                            }
                        }
                        if canonical_field.is_some() {
                            let canonical = canonical_slot_property(&property);
                            let node_key = node_id.to_string();
                            if let Some(existing) =
                                seen_targets.get(&(node_key.clone(), property.clone()))
                            {
                                issues.push(
                                    TemplateIssue::error(
                                        "slot_duplicate_target",
                                        format!(
                                            "slot `{name}` duplicates target `{node_id}` property `{property}` already bound by slot `{existing}`"
                                        ),
                                    )
                                    .with_field(format!("{base}.target"))
                                    .with_slot(name.to_owned())
                                    .with_node(node_id.to_string())
                                    .with_property(property.clone()),
                                );
                            } else {
                                seen_targets
                                    .insert((node_key.clone(), property.clone()), name.to_owned());
                            }
                            let canonical_map = seen_canonical
                                .entry((node_key, canonical.to_owned()))
                                .or_default();
                            let conflict =
                                canonical_map.iter().find_map(|(other_prop, other_slot)| {
                                    if other_prop == &property {
                                        return None;
                                    }
                                    let new_whole = property == canonical;
                                    let existing_whole = other_prop.as_str() == canonical;
                                    if new_whole || existing_whole {
                                        Some((other_prop.clone(), other_slot.clone()))
                                    } else {
                                        None
                                    }
                                });
                            if let Some((other_prop, other_slot)) = conflict {
                                issues.push(
                                    TemplateIssue::error(
                                        "slot_target_conflict",
                                        format!(
                                            "slot `{name}` property `{property}` conflicts with slot `{other_slot}` property `{other_prop}` on node `{node_id}`"
                                        ),
                                    )
                                    .with_field(format!("{base}.target.property"))
                                    .with_slot(name.to_owned())
                                    .with_node(node_id.to_string())
                                    .with_property(property.clone()),
                                );
                            } else if !canonical_map.contains_key(&property) {
                                canonical_map.insert(property.clone(), name.to_owned());
                            }
                        }
                    }
                }
            }
        }
        Some(other) => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_target",
                    format!(
                        "slot `{name}` field `target` must be a JSON object, got {}",
                        json_type_name(other)
                    ),
                )
                .with_field(format!("{base}.target"))
                .with_slot(name.to_owned()),
            );
        }
        None => {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_target",
                    format!("slot `{name}` is missing required field `target`"),
                )
                .with_field(format!("{base}.target"))
                .with_slot(name.to_owned()),
            );
        }
    }

    if let (Some(node_id), Some(property)) = (&target_node, &target_property) {
        if let Some(node) = project.scene.node(node_id) {
            if let (Some(key), Some(resolved_values)) = (enum_key, enum_resolved.as_deref()) {
                for (position, resolved) in resolved_values.iter().enumerate() {
                    if let Err(message) = validate_target_value(project, node, property, resolved) {
                        let index = enum_indices.get(position).copied().unwrap_or(position);
                        issues.push(
                            TemplateIssue::error(
                                "slot_invalid_enum",
                                format!("slot `{name}` {key} value: {message}"),
                            )
                            .with_field(format!("{base}.{key}[{index}]"))
                            .with_slot(name.to_owned())
                            .with_node(node_id.to_string())
                            .with_property(property.clone()),
                        );
                    }
                }
            }
        }
    }

    let mut default_raw: Option<Value> = None;
    let mut default_resolved: Option<SlotValue> = None;
    if let Some(default_value) = object.get("default") {
        if required {
            issues.push(
                TemplateIssue::error(
                    "slot_invalid_field",
                    format!("required slot `{name}` cannot declare a default"),
                )
                .with_field(format!("{base}.default"))
                .with_slot(name.to_owned()),
            );
        } else {
            match parse_raw_slot_value(slot_type, default_value) {
                Err(message) => {
                    issues.push(
                        TemplateIssue::error(
                            "slot_invalid_default",
                            format!("slot `{name}` default: {message}"),
                        )
                        .with_field(format!("{base}.default"))
                        .with_slot(name.to_owned()),
                    );
                }
                Ok(resolved) => {
                    let mut valid = true;
                    if let Err(message) = check_value_constraints(
                        min,
                        max,
                        max_length,
                        enum_raw.as_deref(),
                        enum_resolved.as_deref(),
                        &resolved,
                    ) {
                        issues.push(
                            TemplateIssue::error(
                                "slot_invalid_default",
                                format!("slot `{name}` default: {message}"),
                            )
                            .with_field(format!("{base}.default"))
                            .with_slot(name.to_owned()),
                        );
                        valid = false;
                    }
                    if valid {
                        if let (Some(node_id), Some(property)) = (&target_node, &target_property) {
                            if let Some(node) = project.scene.node(node_id) {
                                if let Err(message) =
                                    validate_target_value(project, node, property, &resolved)
                                {
                                    issues.push(
                                        TemplateIssue::error(
                                            "slot_invalid_default",
                                            format!(
                                                "slot `{name}` default for target `{node_id}` property `{property}`: {message}"
                                            ),
                                        )
                                        .with_field(format!("{base}.default"))
                                        .with_slot(name.to_owned())
                                        .with_node(node_id.to_string())
                                        .with_property(property.clone()),
                                    );
                                    valid = false;
                                }
                            }
                        }
                    }
                    if valid {
                        default_raw = Some(default_value.clone());
                        default_resolved = Some(resolved);
                    }
                }
            }
        }
    }
    let (Some(node), Some(property)) = (target_node, target_property) else {
        return None;
    };
    Some(TemplateSlot {
        slot_type,
        required,
        default_raw,
        default_resolved,
        min,
        max,
        enum_key,
        enum_raw,
        enum_resolved,
        max_length,
        description,
        target: SlotTarget { node, property },
    })
}

enum BindingError {
    UnknownProperty(String),
    UnsupportedKind { property: String, kind: String },
    TypeMismatch {
        property: String,
        expected: SlotType,
        got: SlotType,
    },
}

fn binding_issue(
    error: &BindingError,
    slot: &str,
    base: &str,
    node: &NodeId,
    fallback_property: &str,
) -> TemplateIssue {
    match error {
        BindingError::UnknownProperty(property) => TemplateIssue::error(
            "slot_invalid_property",
            format!("slot `{slot}` targets unknown or unsupported property `{property}`"),
        )
        .with_field(format!("{base}.target.property"))
        .with_slot(slot.to_owned())
        .with_node(node.to_string())
        .with_property(property.clone()),
        BindingError::UnsupportedKind { property, kind } => TemplateIssue::error(
            "slot_target_kind_unsupported",
            format!("slot `{slot}` property `{property}` is not supported on {kind} nodes"),
        )
        .with_field(format!("{base}.target.property"))
        .with_slot(slot.to_owned())
        .with_node(node.to_string())
        .with_property(property.clone()),
        BindingError::TypeMismatch {
            property,
            expected,
            got,
        } => TemplateIssue::error(
            "slot_target_type_mismatch",
            format!(
                "slot `{slot}` has type `{}` but property `{property}` requires `{}`",
                got.as_str(),
                expected.as_str()
            ),
        )
        .with_field(format!("{base}.target.property"))
        .with_slot(slot.to_owned())
        .with_node(node.to_string())
        .with_property(if property.is_empty() {
            fallback_property.to_owned()
        } else {
            property.clone()
        }),
    }
}

fn validate_target_binding(
    node: &Node,
    property: &str,
    slot_type: SlotType,
) -> Result<&'static str, BindingError> {
    let kind = node.kind.kind_name();
    let unsupported = || BindingError::UnsupportedKind {
        property: property.to_owned(),
        kind: kind.to_owned(),
    };
    let expected = match property {
        "visible" => SlotType::Boolean,
        "opacity" => SlotType::Number,
        "position" | "rotation" | "scale" => SlotType::Text,
        "position.x" | "position.y" | "position.z" | "rotation.x" | "rotation.y"
        | "rotation.z" | "scale.x" | "scale.y" | "scale.z" => SlotType::Number,
        "fill" | "stroke_color" => SlotType::Color,
        "stroke_width" => SlotType::Number,
        "size" => {
            if !matches!(
                kind,
                "rect" | "ellipse" | "image" | "video" | "html" | "mesh3d"
            ) {
                return Err(unsupported());
            }
            SlotType::Text
        }
        "size.width" | "size.height" => {
            if !matches!(
                kind,
                "rect" | "ellipse" | "image" | "video" | "html" | "mesh3d"
            ) {
                return Err(unsupported());
            }
            if matches!(node.kind, NodeKind::Mesh3D { size: None, .. }) {
                return Err(BindingError::UnsupportedKind {
                    property: property.to_owned(),
                    kind: "mesh3d without size (bind size or set size first)".to_owned(),
                });
            }
            SlotType::Number
        }
        "corner_radius" => {
            if !matches!(kind, "rect" | "image") {
                return Err(unsupported());
            }
            SlotType::Number
        }
        "adjustment" => {
            if kind != "group" {
                return Err(unsupported());
            }
            SlotType::Boolean
        }
        "asset" => match &node.kind {
            NodeKind::Image { .. } => SlotType::Image,
            NodeKind::Video { .. } => SlotType::Video,
            _ => return Err(unsupported()),
        },
        "looped" => {
            if kind != "video" {
                return Err(unsupported());
            }
            SlotType::Boolean
        }
        "volume" | "speed" => {
            if kind != "video" {
                return Err(unsupported());
            }
            SlotType::Number
        }
        "content" | "font_family" | "font_style" => {
            if kind != "text" {
                return Err(unsupported());
            }
            SlotType::Text
        }
        "font_size" | "font_weight" | "line_height" | "letter_spacing" | "max_width" => {
            if kind != "text" {
                return Err(unsupported());
            }
            SlotType::Number
        }
        "text_color" => {
            if kind != "text" {
                return Err(unsupported());
            }
            SlotType::Color
        }
        "box_size" => {
            if kind != "text" {
                return Err(unsupported());
            }
            SlotType::Text
        }
        other => return Err(BindingError::UnknownProperty(other.to_owned())),
    };
    if slot_type != expected {
        return Err(BindingError::TypeMismatch {
            property: property.to_owned(),
            expected,
            got: slot_type,
        });
    }
    Ok(canonical_slot_property(property))
}

fn parse_asset_text(value: &Value) -> Result<String, String> {
    let Some(text) = value.as_str() else {
        return Err(format!(
            "must be an asset id string, got {}",
            json_type_name(value)
        ));
    };
    AssetId::new(text.to_owned()).map_err(|error| format!("invalid asset id `{text}`: {error}"))?;
    Ok(text.to_owned())
}

fn parse_color_slot_value(value: &Value) -> Result<Color, String> {
    match value {
        Value::String(text) => parse_color_arg(text, "color").map_err(|error| error.message),
        Value::Object(map) => {
            if map.len() != 4 || !["r", "g", "b", "a"].iter().all(|key| map.contains_key(*key)) {
                return Err("color object must contain exactly r, g, b, and a".to_owned());
            }
            let mut channels = [0.0f32; 4];
            for (index, key) in ["r", "g", "b", "a"].iter().enumerate() {
                let Some(number) = map[*key].as_f64() else {
                    return Err(format!("color field `{key}` must be a finite number"));
                };
                if !number.is_finite() {
                    return Err(format!("color field `{key}` must be a finite number"));
                }
                let number = number as f32;
                if !number.is_finite() {
                    return Err(format!("color field `{key}` must be a finite 32-bit number"));
                }
                channels[index] = number;
            }
            if !(0.0..=1.0).contains(&channels[3]) {
                return Err("color alpha must be within 0..=1".to_owned());
            }
            Ok(Color::new(
                channels[0], channels[1], channels[2], channels[3],
            ))
        }
        _ => Err(
            "must be a #rgb/#rgba/#rrggbb/#rrggbbaa hex string or {r,g,b,a} color object"
                .to_owned(),
        ),
    }
}

fn parse_raw_slot_value(slot_type: SlotType, value: &Value) -> Result<SlotValue, String> {
    match slot_type {
        SlotType::Text => value
            .as_str()
            .map(|text| SlotValue::Text(text.to_owned()))
            .ok_or_else(|| format!("must be a string, got {}", json_type_name(value))),
        SlotType::Boolean => value
            .as_bool()
            .map(SlotValue::Boolean)
            .ok_or_else(|| format!("must be a boolean, got {}", json_type_name(value))),
        SlotType::Number => {
            let Some(number) = value.as_f64() else {
                return Err(format!(
                    "must be a finite number, got {}",
                    json_type_name(value)
                ));
            };
            if !number.is_finite() {
                return Err("must be a finite number".to_owned());
            }
            let number = number as f32;
            if !number.is_finite() {
                return Err("must be a finite 32-bit number".to_owned());
            }
            Ok(SlotValue::Number(number))
        }
        SlotType::Color => parse_color_slot_value(value).map(SlotValue::Color),
        SlotType::Image => parse_asset_text(value).map(SlotValue::Image),
        SlotType::Video => parse_asset_text(value).map(SlotValue::Video),
    }
}

fn check_value_constraints(
    min: Option<f32>,
    max: Option<f32>,
    max_length: Option<usize>,
    enum_raw: Option<&[Value]>,
    enum_resolved: Option<&[SlotValue]>,
    value: &SlotValue,
) -> Result<(), String> {
    if let SlotValue::Text(text) = value {
        let limit = max_length.unwrap_or(MAX_SLOT_TEXT_CHARS);
        let length = text.chars().count();
        if length > limit {
            return Err(format!("text length {length} exceeds max_length {limit}"));
        }
    }
    if let SlotValue::Number(number) = value {
        if let Some(min_value) = min {
            if *number < min_value {
                return Err(format!("value {number} is less than min {min_value}"));
            }
        }
        if let Some(max_value) = max {
            if *number > max_value {
                return Err(format!("value {number} is greater than max {max_value}"));
            }
        }
    }
    if let Some(resolved_values) = enum_resolved {
        if !resolved_values.iter().any(|candidate| candidate == value) {
            let allowed = enum_raw
                .map(|values| serde_json::to_string(values).unwrap_or_default())
                .unwrap_or_default();
            return Err(format!(
                "value {} is not one of the allowed values {allowed}",
                value.to_json()
            ));
        }
    }
    Ok(())
}

fn check_slot_constraints(slot: &TemplateSlot, value: &SlotValue) -> Result<(), String> {
    check_value_constraints(
        slot.min,
        slot.max,
        slot.max_length,
        slot.enum_raw.as_deref(),
        slot.enum_resolved.as_deref(),
        value,
    )
}

fn validate_asset_kind(relative: &str, asset: &str, slot_type: SlotType) -> Result<(), String> {
    let extension = Path::new(relative)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let matches_kind = match slot_type {
        SlotType::Image => IMAGE_ASSET_EXTENSIONS.contains(&extension.as_str()),
        SlotType::Video => VIDEO_ASSET_EXTENSIONS.contains(&extension.as_str()),
        _ => return Ok(()),
    };
    if !matches_kind {
        let expected = match slot_type {
            SlotType::Image => "image",
            SlotType::Video => "video",
            _ => "asset",
        };
        return Err(format!(
            "asset `{asset}` mapped to `{relative}` is not a {expected} asset extension"
        ));
    }
    Ok(())
}

fn validate_target_value(
    project: &Project,
    node: &Node,
    property: &str,
    value: &SlotValue,
) -> Result<(), String> {
    match value {
        SlotValue::Image(asset) | SlotValue::Video(asset) => {
            let slot_type = match value {
                SlotValue::Image(_) => SlotType::Image,
                SlotValue::Video(_) => SlotType::Video,
                _ => SlotType::Image,
            };
            let asset_id = AssetId::new(asset.clone())
                .map_err(|error| format!("invalid asset id `{asset}`: {error}"))?;
            let Some(relative) = project.assets.get(&asset_id) else {
                return Err(format!("asset `{asset}` is not mapped in project.assets"));
            };
            validate_asset_kind(relative, asset, slot_type)?;
            let _ = node;
        }
        SlotValue::Text(text) => match property {
            "position" | "rotation" | "scale" => {
                crate::parse_vec3(text).map_err(|error| error.message)?;
            }
            "size" => {
                let size = crate::parse_vec2(text, "size").map_err(|error| error.message)?;
                if size.x < 0.0 || size.y < 0.0 {
                    return Err("size must be non-negative".to_owned());
                }
            }
            "box_size" => {
                let trimmed = text.trim();
                if !trimmed.eq_ignore_ascii_case("auto") {
                    let size =
                        crate::parse_vec2(trimmed, "box size").map_err(|error| error.message)?;
                    if !(size.x > 0.0 && size.y > 0.0) {
                        return Err(
                            "box size must be \"auto\" or W,H with positive finite numbers"
                                .to_owned(),
                        );
                    }
                }
            }
            "font_style" => {
                if !matches!(text.as_str(), "normal" | "italic" | "oblique") {
                    return Err("font_style must be normal, italic, or oblique".to_owned());
                }
            }
            _ => {}
        },
        SlotValue::Number(number) => match property {
            "opacity" if !(0.0..=1.0).contains(number) => {
                return Err("opacity must be within 0..=1".to_owned());
            }
            "font_size" if *number <= 0.0 => {
                return Err("font_size must be greater than 0".to_owned());
            }
            "font_weight" if number.fract() != 0.0 || !(1.0..=1000.0).contains(number) => {
                return Err("font_weight must be an integer within 1..=1000".to_owned());
            }
            "line_height" if *number <= 0.0 => {
                return Err("line_height must be greater than 0".to_owned());
            }
            "max_width" if *number <= 0.0 => {
                return Err("max_width must be greater than 0".to_owned());
            }
            "stroke_width" if *number < 0.0 => {
                return Err("stroke_width must be non-negative".to_owned());
            }
            "corner_radius" if *number < 0.0 => {
                return Err("corner_radius must be non-negative".to_owned());
            }
            "volume" if *number < 0.0 => {
                return Err("volume must be non-negative".to_owned());
            }
            "speed" if *number <= 0.0 => {
                return Err("speed must be greater than 0".to_owned());
            }
            "size.width" | "size.height" if *number < 0.0 => {
                return Err("size components must be non-negative".to_owned());
            }
            _ => {}
        },
        SlotValue::Color(_) | SlotValue::Boolean(_) => {}
    }
    Ok(())
}

fn resolve_slot_value(
    project: &Project,
    slot_name: &str,
    slot: &TemplateSlot,
    raw: &Value,
) -> Result<SlotValue, ErrorInfo> {
    let value = parse_raw_slot_value(slot.slot_type, raw)
        .map_err(|message| template_value_error(slot_name, message))?;
    check_slot_constraints(slot, &value)
        .map_err(|message| template_value_error(slot_name, message))?;
    let node = project.scene.node(&slot.target.node).ok_or_else(|| {
        template_value_error(
            slot_name,
            format!("target node `{}` does not exist", slot.target.node),
        )
    })?;
    validate_target_value(project, node, &slot.target.property, &value).map_err(|message| {
        template_value_error(
            slot_name,
            format!(
                "target `{}` property `{}`: {message}",
                slot.target.node, slot.target.property
            ),
        )
    })?;
    Ok(value)
}

/// Read the current scene JSON value for a validated slot property.
fn current_property_value(node: &Node, property: &str) -> Value {
    match property {
        "visible" => json!(node.visible),
        "opacity" => json!(node.opacity),
        "position" => serde_json::to_value(node.transform.position).unwrap_or(Value::Null),
        "position.x" => json!(node.transform.position.x),
        "position.y" => json!(node.transform.position.y),
        "position.z" => json!(node.transform.position.z),
        "rotation" => serde_json::to_value(node.transform.rotation).unwrap_or(Value::Null),
        "rotation.x" => json!(node.transform.rotation.x),
        "rotation.y" => json!(node.transform.rotation.y),
        "rotation.z" => json!(node.transform.rotation.z),
        "scale" => serde_json::to_value(node.transform.scale).unwrap_or(Value::Null),
        "scale.x" => json!(node.transform.scale.x),
        "scale.y" => json!(node.transform.scale.y),
        "scale.z" => json!(node.transform.scale.z),
        "fill" => serde_json::to_value(node.material.fill).unwrap_or(Value::Null),
        "stroke_color" => node
            .material
            .stroke
            .map(|stroke| serde_json::to_value(stroke.color).unwrap_or(Value::Null))
            .unwrap_or(Value::Null),
        "stroke_width" => node
            .material
            .stroke
            .map(|stroke| json!(stroke.width))
            .unwrap_or(Value::Null),
        "size" => match current_node_size(node) {
            Some(size) => serde_json::to_value(size).unwrap_or(Value::Null),
            None => Value::Null,
        },
        "size.width" => current_node_size(node)
            .map(|size| json!(size.x))
            .unwrap_or(Value::Null),
        "size.height" => current_node_size(node)
            .map(|size| json!(size.y))
            .unwrap_or(Value::Null),
        "corner_radius" => match &node.kind {
            NodeKind::Rect { corner_radii, .. } | NodeKind::Image { corner_radii, .. } => {
                match corner_radii.uniform_radius() {
                    Some(radius) => json!(radius),
                    None => serde_json::to_value(corner_radii).unwrap_or(Value::Null),
                }
            }
            _ => Value::Null,
        },
        "adjustment" => json!(node.adjustment),
        "asset" => match &node.kind {
            NodeKind::Image { asset, .. } | NodeKind::Video { asset, .. } => {
                json!(asset.to_string())
            }
            _ => Value::Null,
        },
        "looped" => match &node.kind {
            NodeKind::Video { looped, .. } => json!(looped),
            _ => Value::Null,
        },
        "volume" => match &node.kind {
            NodeKind::Video { volume, .. } => json!(volume),
            _ => Value::Null,
        },
        "speed" => match &node.kind {
            NodeKind::Video { speed, .. } => json!(speed),
            _ => Value::Null,
        },
        "content" => match &node.kind {
            NodeKind::Text { content, .. } => json!(content),
            _ => Value::Null,
        },
        "font_family" => match &node.kind {
            NodeKind::Text { style, .. } => json!(&style.font_family),
            _ => Value::Null,
        },
        "font_size" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.font_size),
            _ => Value::Null,
        },
        "font_weight" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.font_weight),
            _ => Value::Null,
        },
        "font_style" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.font_style.as_str()),
            _ => Value::Null,
        },
        "text_color" => match &node.kind {
            NodeKind::Text { style, .. } => {
                serde_json::to_value(style.color).unwrap_or(Value::Null)
            }
            _ => Value::Null,
        },
        "line_height" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.line_height),
            _ => Value::Null,
        },
        "letter_spacing" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.letter_spacing),
            _ => Value::Null,
        },
        "max_width" => match &node.kind {
            NodeKind::Text { style, .. } => json!(style.max_width),
            _ => Value::Null,
        },
        "box_size" => match &node.kind {
            NodeKind::Text { box_size, .. } => {
                serde_json::to_value(box_size).unwrap_or(Value::Null)
            }
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}

fn current_node_size(node: &Node) -> Option<Vec2> {
    match &node.kind {
        NodeKind::Rect { size, .. }
        | NodeKind::Image { size, .. }
        | NodeKind::Video { size, .. }
        | NodeKind::Html { size, .. } => Some(*size),
        NodeKind::Ellipse { radii } => Some(Vec2::new(radii.x * 2.0, radii.y * 2.0)),
        NodeKind::Mesh3D { size, .. } => *size,
        _ => None,
    }
}

/// Patch/update fields touched by `NodeEditArgs`, used by direct node guards.
pub(crate) fn node_edit_touched_fields(edit: &NodeEditArgs) -> Vec<&'static str> {
    let mut fields = Vec::new();
    let fill_gradient = edit.fill_gradient.is_some()
        || edit.clear_fill_gradient
        || edit.fill_gradient_kind.is_some()
        || edit.fill_gradient_angle.is_some()
        || edit.fill_gradient_shape.is_some()
        || edit.fill_gradient_center.is_some()
        || !edit.fill_gradient_stops.is_empty();
    let stroke_gradient = edit.stroke_gradient.is_some()
        || edit.clear_stroke_gradient
        || edit.stroke_gradient_kind.is_some()
        || edit.stroke_gradient_angle.is_some()
        || edit.stroke_gradient_shape.is_some()
        || edit.stroke_gradient_center.is_some()
        || edit.stroke_gradient_width.is_some()
        || !edit.stroke_gradient_stops.is_empty();
    if edit.name.is_some() {
        fields.push("name");
    }
    if edit.position.is_some() {
        fields.push("position");
    }
    if edit.rotation.is_some() {
        fields.push("rotation");
    }
    if edit.scale.is_some() {
        fields.push("scale");
    }
    if edit.anchor.is_some() {
        fields.push("anchor");
    }
    if edit.anchor_mode.is_some() {
        fields.push("anchor_mode");
    }
    if edit.visible.is_some() {
        fields.push("visible");
    }
    if edit.adjustment.is_some() {
        fields.push("adjustment");
    }
    if !edit.tags.is_empty() || edit.clear_tags {
        fields.push("tags");
    }
    if edit.opacity.is_some() {
        fields.push("opacity");
    }
    if edit.blend_mode.is_some() {
        fields.push("blend_mode");
    }
    if edit.track_matte.is_some() || edit.clear_track_matte {
        fields.push("track_matte");
    }
    if edit.fill.is_some() || edit.clear_fill || fill_gradient {
        fields.push("fill");
    }
    if edit.stroke_color.is_some() || edit.clear_stroke || stroke_gradient {
        fields.push("stroke_color");
    }
    if edit.stroke_width.is_some() || edit.clear_stroke || stroke_gradient {
        fields.push("stroke_width");
    }
    if edit.size.is_some() || edit.clear_size {
        fields.push("size");
    }
    if edit.corner_radius.is_some()
        || edit.corner_top_left.is_some()
        || edit.corner_top_right.is_some()
        || edit.corner_bottom_right.is_some()
        || edit.corner_bottom_left.is_some()
    {
        fields.push("corner_radius");
    }
    if edit.asset.is_some() {
        fields.push("asset");
    }
    if edit.fit.is_some() {
        fields.push("fit");
    }
    if edit.source_in.is_some() || edit.source_in_frame.is_some() {
        fields.push("source_in");
    }
    if edit.source_out.is_some() || edit.source_out_frame.is_some() || edit.clear_source_out {
        fields.push("source_out");
    }
    if edit.speed.is_some() {
        fields.push("speed");
    }
    if edit.volume.is_some() {
        fields.push("volume");
    }
    if edit.looped.is_some() {
        fields.push("looped");
    }
    if edit.content.is_some() {
        fields.push("content");
    }
    if edit.font_family.is_some() {
        fields.push("font_family");
    }
    if edit.font_size.is_some() {
        fields.push("font_size");
    }
    if edit.font_weight.is_some() {
        fields.push("font_weight");
    }
    if edit.font_style.is_some() {
        fields.push("font_style");
    }
    if edit.text_color.is_some() {
        fields.push("text_color");
    }
    if edit.line_height.is_some() {
        fields.push("line_height");
    }
    if edit.letter_spacing.is_some() {
        fields.push("letter_spacing");
    }
    if edit.text_align.is_some() {
        fields.push("text_align");
    }
    if edit.max_width.is_some() || edit.clear_max_width {
        fields.push("max_width");
    }
    if edit.box_size.is_some() || edit.clear_box {
        fields.push("box_size");
    }
    if edit.markup.is_some() || edit.markup_file.is_some() {
        fields.push("markup");
    }
    if edit.commands.is_some() || edit.commands_file.is_some() {
        fields.push("commands");
    }
    if edit.closed.is_some() {
        fields.push("closed");
    }
    if edit.fill_rule.is_some() {
        fields.push("fill_rule");
    }
    if edit.precomp.is_some() {
        fields.push("precomp");
    }
    if edit.time_offset.is_some() {
        fields.push("time_offset");
    }
    if edit.time_scale.is_some()
        || edit.time_remap.is_some()
        || edit.time_remap_file.is_some()
        || edit.clear_time_remap
    {
        fields.push("time_scale");
    }
    if edit.time_remap.is_some() || edit.time_remap_file.is_some() || edit.clear_time_remap {
        fields.push("precomp");
    }
    fields
}

pub(crate) fn check_node_edit_allowed(
    locks: &TemplateLocks,
    operation: &str,
    id: &NodeId,
    edit: &NodeEditArgs,
) -> Result<(), ErrorInfo> {
    let fields = node_edit_touched_fields(edit);
    locks.check_update_fields(operation, id, &fields)
}

/// Load template locks for mutating command guards. Absent template returns
/// `Ok(None)`; a present invalid/unsafe template fails closed.
pub(crate) fn load_guard_for_project(
    project_file: &Path,
    project: &Project,
) -> Result<Option<TemplateLocks>, ErrorInfo> {
    let state = load_template_state(project_file, project);
    if !state.present {
        return Ok(None);
    }
    if let Some(issue) = state.issues.first() {
        let mut error = ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "project template {} is invalid: {}",
                state.path.display(),
                issue.message
            ),
        )
        .with_context("kind", "template_invalid")
        .with_context("issue", issue.code)
        .with_context("path", state.path.display().to_string());
        if let Some(field) = &issue.field {
            error = error.with_context("field", field.clone());
        }
        if let Some(slot) = &issue.slot {
            error = error.with_context("slot", slot.clone());
        }
        if let Some(node) = &issue.node {
            error = error.with_context("node", node.clone());
        }
        if let Some(property) = &issue.property {
            error = error.with_context("property", property.clone());
        }
        return Err(error);
    }
    let Some(definition) = state.definition.as_ref() else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "project template {} could not be validated",
                state.path.display()
            ),
        )
        .with_context("kind", "template_invalid")
        .with_context("path", state.path.display().to_string()));
    };
    Ok(Some(TemplateLocks::from_definition(definition)))
}

impl TemplateState {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn issues(&self) -> &[TemplateIssue] {
        &self.issues
    }
}

pub(crate) fn limits_value() -> Value {
    json!({
        "max_template_json_bytes": MAX_TEMPLATE_JSON_BYTES,
        "max_values_json_bytes": MAX_TEMPLATE_VALUES_BYTES,
        "max_slots": MAX_TEMPLATE_SLOTS,
        "max_slot_name_chars": MAX_SLOT_NAME_CHARS,
        "max_slot_text_chars": MAX_SLOT_TEXT_CHARS,
        "max_slot_enum_values": MAX_SLOT_ENUM_VALUES,
        "max_variation_axes": MAX_VARIATION_AXES,
        "max_variation_choices": MAX_VARIATION_CHOICES,
        "max_variation_combinations": MAX_VARIATION_COMBINATIONS,
        "max_variation_variants": MAX_VARIATION_VARIANTS,
        "max_locked_entries": MAX_TEMPLATE_LOCK_ENTRIES,
        "max_locked_properties_per_node": MAX_LOCKED_PROPERTIES_PER_NODE,
        "max_template_id_chars": MAX_TEMPLATE_ID_CHARS,
        "max_template_name_chars": MAX_TEMPLATE_NAME_CHARS,
        "max_template_description_chars": MAX_TEMPLATE_DESCRIPTION_CHARS,
        "max_slot_description_chars": MAX_SLOT_DESCRIPTION_CHARS,
        "max_errors": MAX_TEMPLATE_ISSUES,
        "max_warnings": MAX_APPLY_WARNINGS,
        "template_schema": TEMPLATE_SCHEMA,
        "supported_types": ["text", "color", "image", "video", "number", "boolean"],
        "supported_properties": SUPPORTED_SLOT_PROPERTIES,
        "lockable_properties": LOCKABLE_PROPERTIES,
        "scope": r#"Project-local manifest over existing editable nodes/properties; not a new composition language. No template marketplace, placeholders, loops, conditionals, expressions, or auto-resizing."#,
        "defaults": r#"Optional slots use their declared default when omitted from values; omitted slots without defaults leave the current project value unchanged. Required slots must be supplied explicitly and cannot declare defaults."#,
        "color_conversion": r#"Color slot values accept CSS #rgb/#rgba/#rrggbb/#rrggbbaa (sRGB converted to linear RGBA via Color::from_srgba8) or existing scene color JSON {r,g,b,a} (linear components; alpha 0..=1). Both resolve to the exact linear Color stored on the target; reports and diffs show scene color JSON."#,
        "assets": r#"Image/video slot values must be asset ids already mapped in project.assets whose relative path extension matches an image or video asset extension. Media file existence and decode are not checked here (doctor reports asset file issues)."#,
        "locks": r#"Locked node IDs block node update/delete/reparent/reorder/duplicate/import and template targets; per-node locked properties block updates to those canonical properties (vector components share the parent property; all corner radii share corner_radius). Enforced by project template apply, project patch apply (node.update/create/delete/reparent), and direct node create/update/delete/duplicate/reparent/reorder/import. Other low-level commands (node effect/mask/plugin-effect, animation, precomp, timeline, asset, project update, doctor --apply-safe) are not intercepted and may bypass locks."#,
        "text_fit": r#"After changed text/font/box slots apply, unanimated text layout is measured with the CPU font path and reported as text_layout entries and warning diagnostics (text_overflow, text_missing_font, text_missing_glyph, hidden_node_change); overflow is a diagnostic warning, never an automatic resize or rejection. Horizontal glyph overhang beyond a fixed box width may not be reported by the underlying layout."#,
        "atomicity": r#"Apply loads the project once, validates all values and the resulting project, rejects stale revisions immediately before save, writes atomically, verifies exact saved bytes, sends one watcher notification, and rolls back exact original bytes if verification/notify fails. Dry-run and no-op apply (changed:false) do not write or notify."#,
        "revision": r#"SHA-256 hex of project.json raw bytes re-checked before save; no OS file lock (a concurrent writer between the final check and atomic rename is outside the guarantee)."#,
        "variations": r#"project template vary generates deterministic seeded slot-axis combinations, validates each variant in memory with the same apply rules, and optionally writes per-variant apply-compatible values JSON files plus variants.json. v1 does generation/validation/manifest output only: it does not automatically batch render, preview, apply variants, or modify the master project/session/watcher."#
    })
}

fn template_slot_json(slot: &TemplateSlot) -> Value {
    let mut object = Map::new();
    object.insert("type".to_owned(), json!(slot.slot_type.as_str()));
    object.insert("required".to_owned(), json!(slot.required));
    if let Some(default) = &slot.default_raw {
        object.insert("default".to_owned(), default.clone());
    }
    if let Some(min) = slot.min {
        object.insert("min".to_owned(), json!(min));
    }
    if let Some(max) = slot.max {
        object.insert("max".to_owned(), json!(max));
    }
    if let (Some(key), Some(values)) = (slot.enum_key, &slot.enum_raw) {
        object.insert(key.to_owned(), json!(values));
    }
    if let Some(max_length) = slot.max_length {
        object.insert("max_length".to_owned(), json!(max_length));
    }
    if let Some(description) = &slot.description {
        object.insert("description".to_owned(), json!(description));
    }
    object.insert(
        "target".to_owned(),
        json!({
            "node": slot.target.node.to_string(),
            "property": slot.target.property,
        }),
    );
    Value::Object(object)
}

fn locked_json(definition: &TemplateDefinition) -> Vec<Value> {
    definition
        .locked
        .iter()
        .map(|entry| match entry {
            LockEntry::WholeNode(node) => json!(node.to_string()),
            LockEntry::Properties { node, properties } => json!({
                "node": node.to_string(),
                "properties": properties,
            }),
        })
        .collect()
}

fn definition_json(definition: &TemplateDefinition) -> Value {
    let mut slots = Map::new();
    for (name, slot) in &definition.slots {
        slots.insert(name.clone(), template_slot_json(slot));
    }
    let mut object = Map::new();
    object.insert("schema".to_owned(), json!(TEMPLATE_SCHEMA));
    if let Some(id) = &definition.id {
        object.insert("id".to_owned(), json!(id));
    }
    if let Some(name) = &definition.name {
        object.insert("name".to_owned(), json!(name));
    }
    if let Some(description) = &definition.description {
        object.insert("description".to_owned(), json!(description));
    }
    object.insert("slots".to_owned(), Value::Object(slots));
    object.insert("locked".to_owned(), json!(locked_json(definition)));
    Value::Object(object)
}

fn template_summary(definition: Option<&TemplateDefinition>) -> Value {
    let mut locked_nodes: BTreeSet<String> = BTreeSet::new();
    let mut locked_entry_count = 0usize;
    let mut locked_property_count = 0usize;
    if let Some(definition) = definition {
        for entry in &definition.locked {
            locked_entry_count += 1;
            match entry {
                LockEntry::WholeNode(node) => {
                    locked_nodes.insert(node.to_string());
                }
                LockEntry::Properties { node, properties } => {
                    locked_nodes.insert(node.to_string());
                    locked_property_count += properties.len();
                }
            }
        }
    }
    json!({
        "slot_count": definition.map_or(0, |definition| definition.slots.len()),
        "locked_count": locked_nodes.len(),
        "locked_entry_count": locked_entry_count,
        "locked_property_count": locked_property_count,
    })
}

pub(crate) fn context_section(state: &TemplateState) -> Value {
    let summary = template_summary(state.definition.as_ref());
    let errors: Vec<Value> = state.issues.iter().map(TemplateIssue::to_json).collect();
    json!({
        "path": state.path.display().to_string(),
        "present": state.present,
        "valid": state.is_valid(),
        "status": state.status(),
        "id": state.definition.as_ref().and_then(|definition| definition.id.clone()),
        "name": state.definition.as_ref().and_then(|definition| definition.name.clone()),
        "revision": &state.revision,
        "size_bytes": &state.size_bytes,
        "slot_count": summary["slot_count"].clone(),
        "locked_count": summary["locked_count"].clone(),
        "locked_entry_count": summary["locked_entry_count"].clone(),
        "locked_property_count": summary["locked_property_count"].clone(),
        "errors": errors,
        "errors_truncated": state.errors_truncated,
    })
}

pub(crate) fn diagnostic_entries(state: &TemplateState) -> Vec<Value> {
    let path = state.path.display().to_string();
    state
        .issues
        .iter()
        .map(|issue| {
            let mut value = issue.to_json();
            if let Some(object) = value.as_object_mut() {
                object.insert("path".to_owned(), json!(&path));
            }
            value
        })
        .collect()
}

fn template_payload(project_file: &Path, session_id: Option<&str>) -> Value {
    let mut payload = project_payload(project_file, session_id);
    payload["schema"] = json!(TEMPLATE_RESULT_SCHEMA);
    payload["template_schema"] = json!(TEMPLATE_SCHEMA);
    payload
}

fn template_state_fields(payload: &mut Value, state: &TemplateState) {
    payload["template_path"] = json!(state.path.display().to_string());
    payload["present"] = json!(state.present);
    payload["status"] = json!(state.status());
    payload["revision"] = json!(&state.revision);
    payload["size_bytes"] = json!(&state.size_bytes);
    payload["errors_truncated"] = json!(state.errors_truncated);
}

fn issue_error(issue: &TemplateIssue, path: &Path) -> ErrorInfo {
    let code = match issue.code {
        "template_unsafe_path" => ErrorCode::InvalidState,
        "template_unreadable" => ErrorCode::Io,
        _ => ErrorCode::InvalidArgument,
    };
    let mut error = ErrorInfo::new(code, issue.message.clone())
        .with_context("kind", issue.code)
        .with_context("path", path.display().to_string());
    if let Some(field) = &issue.field {
        error = error.with_context("field", field.clone());
    }
    if let Some(slot) = &issue.slot {
        error = error.with_context("slot", slot.clone());
    }
    if let Some(node) = &issue.node {
        error = error.with_context("node", node.clone());
    }
    if let Some(property) = &issue.property {
        error = error.with_context("property", property.clone());
    }
    if issue.code == "template_oversized" {
        error = error.with_context("max_bytes", MAX_TEMPLATE_JSON_BYTES.to_string());
    }
    error
}

fn missing_template_error(path: &Path, project_file: &Path) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::NotFound,
        format!(
            "project template does not exist: {}; place {TEMPLATE_DIR}/{TEMPLATE_FILE} in the project folder for {}",
            path.display(),
            project_file.display()
        ),
    )
    .with_context("kind", "template_not_found")
    .with_context("path", path.display().to_string())
}

fn ensure_valid_definition<'a>(
    state: &'a TemplateState,
    project_file: &Path,
) -> Result<&'a TemplateDefinition, ErrorInfo> {
    if !state.present {
        return Err(missing_template_error(&state.path, project_file));
    }
    if let Some(issue) = state.issues.first() {
        return Err(issue_error(issue, &state.path));
    }
    state.definition.as_ref().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "project template {} has no validated definition",
                state.path.display()
            ),
        )
    })
}

fn template_value_error(slot: &str, message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!(
            "invalid template value at values.{slot}: {}",
            message.into()
        ),
    )
    .with_context("kind", "template_value_invalid")
    .with_context("field", format!("values.{slot}"))
    .with_context("slot", slot)
}

fn missing_required_error(slot: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("invalid template value at values.{slot}: missing required slot"),
    )
    .with_context("kind", "template_value_missing")
    .with_context("field", format!("values.{slot}"))
    .with_context("slot", slot)
}

fn unknown_slot_error(slot: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("invalid template values: unknown slot `{slot}`"),
    )
    .with_context("kind", "template_value_unknown_slot")
    .with_context("field", format!("values.{slot}"))
    .with_context("slot", slot)
}

fn values_file_error(kind: &str, code: ErrorCode, message: impl Into<String>, path: &Path) -> ErrorInfo {
    let mut error = ErrorInfo::new(code, message.into())
        .with_context("kind", kind)
        .with_context("path", path.display().to_string());
    if kind == "template_values_oversized" {
        error = error.with_context("max_bytes", MAX_TEMPLATE_VALUES_BYTES.to_string());
    }
    error
}

fn read_values_file(file: &Path, session_id: Option<&str>) -> Result<String, ErrorInfo> {
    if let Ok(metadata) = std::fs::symlink_metadata(file) {
        if metadata.file_type().is_symlink() {
            return Err(values_file_error(
                "template_values_unsafe_path",
                ErrorCode::InvalidState,
                format!(
                    "template values file {} is a symlink; symlinks are rejected",
                    file.display()
                ),
                file,
            ));
        }
    }
    let record = crate::active_session(session_id)?;
    let resolved = crate::session::ensure_within(&record.folder, file)?;
    let metadata = match std::fs::symlink_metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(values_file_error(
                "template_values_not_found",
                ErrorCode::NotFound,
                format!(
                    "template values file does not exist: {}",
                    resolved.display()
                ),
                &resolved,
            ));
        }
        Err(error) => {
            return Err(ErrorInfo::io(
                "inspect template values file",
                error,
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(values_file_error(
            "template_values_unsafe_path",
            ErrorCode::InvalidState,
            format!(
                "template values file {} is a symlink; symlinks are rejected",
                resolved.display()
            ),
            &resolved,
        ));
    }
    if !metadata.is_file() {
        return Err(values_file_error(
            "template_values_invalid_input",
            ErrorCode::InvalidArgument,
            format!(
                "template values path is not a regular file: {}",
                resolved.display()
            ),
            &resolved,
        ));
    }
    if metadata.len() > MAX_TEMPLATE_VALUES_BYTES {
        return Err(values_file_error(
            "template_values_oversized",
            ErrorCode::InvalidArgument,
            format!(
                "template values file is larger than {MAX_TEMPLATE_VALUES_BYTES} bytes: {}",
                resolved.display()
            ),
            &resolved,
        ));
    }
    let file_handle = std::fs::File::open(&resolved)
        .map_err(|error| ErrorInfo::io("open template values file", error))?;
    let mut limited = file_handle.take(MAX_TEMPLATE_VALUES_BYTES.saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io("read template values file", error))?;
    if bytes.len() as u64 > MAX_TEMPLATE_VALUES_BYTES {
        return Err(values_file_error(
            "template_values_oversized",
            ErrorCode::InvalidArgument,
            format!(
                "template values file is larger than {MAX_TEMPLATE_VALUES_BYTES} bytes: {}",
                resolved.display()
            ),
            &resolved,
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        values_file_error(
            "template_values_invalid_utf8",
            ErrorCode::InvalidArgument,
            format!(
                "template values file is not valid UTF-8: {}",
                resolved.display()
            ),
            &resolved,
        )
    })
}

pub fn validate(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&raw).map_err(engine_error)?;
    let state = load_template_state(&project_file, &project);
    if !state.present {
        return Err(missing_template_error(&state.path, &project_file));
    }
    let valid = state.is_valid();
    let diagnostics: Vec<Value> = state.issues.iter().map(TemplateIssue::to_json).collect();
    let errors = diagnostics
        .iter()
        .filter(|entry| entry["severity"] == "error")
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|entry| entry["severity"] == "warning")
        .count();
    let mut payload = template_payload(&project_file, session_id);
    template_state_fields(&mut payload, &state);
    payload["valid"] = json!(valid);
    payload["errors"] = json!(errors);
    payload["warnings"] = json!(warnings);
    payload["diagnostics"] = json!(diagnostics);
    payload["summary"] = template_summary(state.definition.as_ref());
    payload["template"] = if valid {
        state
            .definition
            .as_ref()
            .map(definition_json)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    payload["limits"] = limits_value();
    if output.is_json() {
        output.success("project.template.validate", &payload)
    } else {
        println!(
            "template {} ({}, {} error(s), {} slot(s), {} locked node(s))",
            state.path.display(),
            state.status(),
            errors,
            payload["summary"]["slot_count"].as_u64().unwrap_or(0),
            payload["summary"]["locked_count"].as_u64().unwrap_or(0)
        );
        for entry in &diagnostics {
            println!(
                "  [{}] {}: {}",
                entry["severity"].as_str().unwrap_or("?"),
                entry["code"].as_str().unwrap_or("?"),
                entry["message"].as_str().unwrap_or("")
            );
        }
        Ok(())
    }
}

pub fn show(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&raw).map_err(engine_error)?;
    let state = load_template_state(&project_file, &project);
    let definition = ensure_valid_definition(&state, &project_file)?;
    let locks = TemplateLocks::from_definition(definition);
    let mut slots = Vec::new();
    let mut current_values = Map::new();
    for (name, slot) in &definition.slots {
        let node = project.scene.node(&slot.target.node).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!(
                    "validated template slot `{name}` target node `{}` vanished",
                    slot.target.node
                ),
            )
        })?;
        let current_value = current_property_value(node, &slot.target.property);
        let mut entry = template_slot_json(slot);
        if let Some(object) = entry.as_object_mut() {
            object.insert("name".to_owned(), json!(name));
            object.insert("current_value".to_owned(), current_value.clone());
            object.insert(
                "current".to_owned(),
                json!({
                    "node": slot.target.node.to_string(),
                    "property": slot.target.property,
                    "value": current_value,
                }),
            );
            object.insert(
                "locked".to_owned(),
                json!({
                    "node": locks.is_whole_locked(&slot.target.node),
                    "property": locks.is_property_locked(
                        &slot.target.node,
                        canonical_slot_property(&slot.target.property)
                    ),
                }),
            );
        }
        slots.push(entry);
        current_values.insert(
            name.clone(),
            json!({
                "node": slot.target.node.to_string(),
                "property": slot.target.property,
                "value": current_value,
            }),
        );
    }
    let mut payload = template_payload(&project_file, session_id);
    template_state_fields(&mut payload, &state);
    payload["valid"] = json!(true);
    payload["template"] = definition_json(definition);
    payload["summary"] = template_summary(Some(definition));
    payload["slots"] = json!(slots);
    payload["current_values"] = Value::Object(current_values);
    payload["locked"] = json!(locked_json(definition));
    payload["limits"] = limits_value();
    if output.is_json() {
        output.success("project.template.show", &payload)
    } else {
        println!(
            "template {} ({}, id={}, name={}, {} slot(s), {} locked node(s))",
            state.path.display(),
            state.status(),
            definition.id.as_deref().unwrap_or("-"),
            definition.name.as_deref().unwrap_or("-"),
            definition.slots.len(),
            payload["summary"]["locked_count"].as_u64().unwrap_or(0)
        );
        for (name, slot) in &definition.slots {
            let current = payload["current_values"][name.as_str()]["value"].clone();
            println!(
                "  slot `{name}` ({}{}): {} -> `{}`.`{}`",
                slot.slot_type.as_str(),
                if slot.required { ", required" } else { "" },
                serde_json::to_string(&current).unwrap_or_default(),
                slot.target.node,
                slot.target.property
            );
        }
        Ok(())
    }
}

struct SlotAssignment {
    slot: String,
    source: &'static str,
    property: String,
    #[allow(dead_code)]
    canonical: &'static str,
    value: SlotValue,
    node: NodeId,
}

fn invariant_error(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::Internal,
        format!("template apply invariant: {}", message.into()),
    )
}

fn slot_bool(value: &SlotValue) -> Result<bool, ErrorInfo> {
    match value {
        SlotValue::Boolean(value) => Ok(*value),
        _ => Err(invariant_error("expected boolean slot value")),
    }
}

fn slot_number(value: &SlotValue) -> Result<f32, ErrorInfo> {
    match value {
        SlotValue::Number(number) => Ok(*number),
        _ => Err(invariant_error("expected number slot value")),
    }
}

fn slot_text(value: &SlotValue) -> Result<String, ErrorInfo> {
    match value {
        SlotValue::Text(text) => Ok(text.clone()),
        _ => Err(invariant_error("expected text slot value")),
    }
}

fn slot_color(value: &SlotValue) -> Result<Color, ErrorInfo> {
    match value {
        SlotValue::Color(color) => Ok(*color),
        _ => Err(invariant_error("expected color slot value")),
    }
}

fn slot_asset_id(value: &SlotValue) -> Result<String, ErrorInfo> {
    match value {
        SlotValue::Image(asset) | SlotValue::Video(asset) => Ok(asset.clone()),
        _ => Err(invariant_error("expected image/video asset slot value")),
    }
}

fn warning_entry(code: &str, message: impl Into<String>, fields: &[(&str, Value)]) -> Value {
    let mut object = Map::new();
    object.insert("severity".to_owned(), json!("warning"));
    object.insert("code".to_owned(), json!(code));
    object.insert("message".to_owned(), json!(message.into()));
    for (key, value) in fields {
        if !value.is_null() {
            object.insert((*key).to_owned(), value.clone());
        }
    }
    Value::Object(object)
}

struct WarningCollector {
    items: Vec<Value>,
    truncated: bool,
}

impl WarningCollector {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            truncated: false,
        }
    }

    fn push(&mut self, warning: Value) {
        if self.items.len() < MAX_APPLY_WARNINGS {
            self.items.push(warning);
        } else {
            self.truncated = true;
        }
    }
}

fn static_effective_visibility(scene: &Scene, id: &NodeId) -> (bool, f32) {
    let visible = scene.is_effectively_visible(id).unwrap_or(false);
    let mut opacity = 1.0f32;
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
        let node_opacity = if node.opacity.is_finite() {
            node.opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        opacity = (opacity * node_opacity).clamp(0.0, 1.0);
        current = node.parent.clone();
    }
    (visible, opacity)
}

fn evaluate_text_layout(
    project: &Project,
    renderer: &SceneRenderer,
    id: &NodeId,
) -> Result<Option<(Value, Vec<Value>)>, ErrorInfo> {
    let evaluated = renderer
        .evaluate_node_at_frame(&project.scene, id, None)
        .map_err(engine_error)?;
    let Some(evaluated) = evaluated else {
        return Ok(None);
    };
    let Some(metrics) = evaluated.text_metrics else {
        return Ok(None);
    };
    let mut clipped_lines = 0usize;
    let mut truncated_lines = 0usize;
    let mut missing_font: Option<(String, Option<String>)> = None;
    let mut missing_glyphs = 0usize;
    for warning in &metrics.warnings {
        match warning {
            ninocut_text::TextWarning::Clipped { hidden_lines } => {
                clipped_lines += *hidden_lines;
            }
            ninocut_text::TextWarning::Truncated { hidden_lines } => {
                truncated_lines += *hidden_lines;
            }
            ninocut_text::TextWarning::MissingFont { family, fallback } => {
                if missing_font.is_none() {
                    missing_font = Some((family.clone(), fallback.clone()));
                }
            }
            ninocut_text::TextWarning::MissingGlyph { .. } => {
                missing_glyphs += 1;
            }
        }
    }
    let overflow = metrics.truncated || clipped_lines > 0 || truncated_lines > 0;
    let warnings_total = metrics.warnings.len();
    let warnings_shown: Vec<Value> = metrics
        .warnings
        .iter()
        .take(MAX_TEXT_LAYOUT_WARNINGS_PER_NODE)
        .filter_map(|warning| serde_json::to_value(warning).ok())
        .collect();
    let warnings_truncated = warnings_total > warnings_shown.len();
    let entry = json!({
        "node": id.to_string(),
        "available": true,
        "auto_size": metrics.auto_size,
        "width": metrics.width,
        "height": metrics.height,
        "measured_width": metrics.measured_width,
        "measured_height": metrics.measured_height,
        "lines": metrics.lines,
        "truncated": metrics.truncated,
        "clipped_lines": clipped_lines,
        "overflow": overflow,
        "fits": !overflow,
        "warnings_total": warnings_total,
        "warnings_truncated": warnings_truncated,
        "warnings": warnings_shown,
    });
    let mut layout_warnings = Vec::new();
    if overflow {
        layout_warnings.push(warning_entry(
            "text_overflow",
            format!(
                "text node `{id}` overflows its box after template apply: {clipped_lines} clipped line(s), {truncated_lines} truncated line(s), truncated={}",
                metrics.truncated
            ),
            &[
                ("node", json!(id.to_string())),
                ("clipped_lines", json!(clipped_lines)),
                ("truncated", json!(metrics.truncated)),
            ],
        ));
    }
    if let Some((family, fallback)) = missing_font {
        layout_warnings.push(warning_entry(
            "text_missing_font",
            format!("text node `{id}` uses missing font family `{family}`"),
            &[
                ("node", json!(id.to_string())),
                ("font", json!(family)),
                ("fallback", json!(fallback)),
            ],
        ));
    }
    if missing_glyphs > 0 {
        layout_warnings.push(warning_entry(
            "text_missing_glyph",
            format!("text node `{id}` has {missing_glyphs} missing glyph(s)"),
            &[
                ("node", json!(id.to_string())),
                ("missing_glyphs", json!(missing_glyphs)),
            ],
        ));
    }
    Ok(Some((entry, layout_warnings)))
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

enum TemplateRollbackOutcome {
    NothingToDo,
    Restored { notify_error: Option<ErrorInfo> },
    Skipped(String),
    RestoreFailed(std::io::Error),
}

fn rollback_template_written(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
) -> TemplateRollbackOutcome {
    let current = match read_project_json_bytes(project_file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return TemplateRollbackOutcome::Skipped(format!(
                "current project bytes could not be read safely: {}",
                error.message
            ));
        }
    };
    if current == original_bytes {
        return TemplateRollbackOutcome::NothingToDo;
    }
    if current != written_bytes {
        return TemplateRollbackOutcome::Skipped(format!(
            "project file was modified externally after save (current sha256 {}, written sha256 {}); external changes preserved",
            sha256_hex(&current),
            sha256_hex(written_bytes)
        ));
    }
    if let Err(error) = crate::session::write_atomic_exact(project_file, original_bytes) {
        return TemplateRollbackOutcome::RestoreFailed(error);
    }
    let notify_error = crate::session::notify_project_changed(session_id).err();
    TemplateRollbackOutcome::Restored { notify_error }
}

fn append_error_detail(mut error: ErrorInfo, detail: String) -> ErrorInfo {
    error.message = format!("{}; {detail}", error.message);
    error
}

fn template_save_failure(cause: ErrorInfo, outcome: TemplateRollbackOutcome) -> ErrorInfo {
    match outcome {
        TemplateRollbackOutcome::NothingToDo => cause,
        TemplateRollbackOutcome::Restored { notify_error: None } => append_error_detail(
            cause,
            "rollback restored the exact original project bytes".to_owned(),
        ),
        TemplateRollbackOutcome::Restored {
            notify_error: Some(notify),
        } => append_error_detail(
            cause,
            format!(
                "rollback restored the exact original project bytes, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        TemplateRollbackOutcome::Skipped(reason) => {
            append_error_detail(cause, format!("rollback was not applied: {reason}"))
        }
        TemplateRollbackOutcome::RestoreFailed(restore) => append_error_detail(
            cause,
            format!("additionally failed to restore exact original project bytes: {restore}"),
        ),
    }
}

fn template_verification_failure(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
    reason: String,
) -> ErrorInfo {
    match rollback_template_written(project_file, session_id, original_bytes, written_bytes) {
        TemplateRollbackOutcome::NothingToDo => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); project file currently matches the original bytes"
            ),
        ),
        TemplateRollbackOutcome::Restored { notify_error: None } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored"
            ),
        ),
        TemplateRollbackOutcome::Restored {
            notify_error: Some(notify),
        } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        TemplateRollbackOutcome::Skipped(skip_reason) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); rollback was not applied: {skip_reason}"
            ),
        ),
        TemplateRollbackOutcome::RestoreFailed(restore) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); additionally failed to restore exact original project bytes: {restore}"
            ),
        ),
    }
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

struct StagedTemplate {
    project: Project,
    changes: Vec<Value>,
    changed_nodes: Vec<String>,
    resolved_values: Vec<Value>,
    unset_slots: Vec<String>,
    visibility: Vec<Value>,
    text_layout: Vec<Value>,
    warnings: WarningCollector,
    changed: bool,
    after_scene_hash: String,
}

/// Hash an already-validated scene with the canonical compact JSON hash used by
/// Scene::content_hash_hex, skipping a redundant full scene validation pass.
fn validated_scene_hash(scene: &Scene) -> Result<String, ErrorInfo> {
    let bytes = serde_json::to_vec(scene).map_err(|error| {
        scene_error(SceneError::Serialization {
            message: error.to_string(),
        })
    })?;
    Ok(ContentHash::of(&bytes).to_hex())
}

struct Sha256Sink {
    hasher: Sha256,
}

impl Write for Sha256Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Compute the exact revision hash of `project.to_json_pretty() + "\n"` by
/// streaming the pretty serializer directly into SHA-256 without retaining a
/// second full project JSON string per variant.
fn pretty_project_revision(project: &Project) -> Result<String, ErrorInfo> {
    let mut sink = Sha256Sink {
        hasher: Sha256::new(),
    };
    serde_json::to_writer_pretty(&mut sink, project).map_err(|error| {
        engine_error(EngineError::invalid(format!("serialize project: {error}")))
    })?;
    sink.hasher.update(b"\n");
    let digest = sink.hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Resolve slot values, apply all bound node edits to an in-memory project
/// clone, validate it, and compute changes/visibility/text-layout/warning
/// diagnostics exactly like `project template apply`, without touching disk
/// or notifying the session watcher.
fn stage_template_values(
    project: &Project,
    definition: &TemplateDefinition,
    values: &BTreeMap<String, Value>,
    before_scene_hash: &str,
    session_id: Option<&str>,
) -> Result<StagedTemplate, ErrorInfo> {
    let locks = TemplateLocks::from_definition(definition);
    let mut assignments: Vec<SlotAssignment> = Vec::new();
    let mut resolved_values_json: Vec<Value> = Vec::new();
    let mut unset_slots: Vec<String> = Vec::new();
    for (slot_name, slot) in &definition.slots {
        let (source, value): (&'static str, Option<SlotValue>) = if let Some(raw) = values.get(slot_name)
        {
            let resolved = resolve_slot_value(project, slot_name, slot, raw)?;
            ("value", Some(resolved))
        } else if slot.required {
            return Err(missing_required_error(slot_name));
        } else if let Some(default) = slot.default_resolved.clone() {
            ("default", Some(default))
        } else {
            ("unset", None)
        };
        match value {
            None => unset_slots.push(slot_name.clone()),
            Some(value) => {
                if let Some((property, reason)) = locks.locked_target_reason(slot) {
                    return Err(locked_mutation_error(
                        "project.template.apply",
                        &slot.target.node,
                        property.as_deref(),
                        format!(
                            "slot `{slot_name}` ({source}) targets a locked target: {reason}"
                        ),
                    ));
                }
                let canonical = canonical_slot_property(&slot.target.property);
                resolved_values_json.push(json!({
                    "slot": slot_name,
                    "source": source,
                    "value": value.to_json(),
                    "target": {
                        "node": slot.target.node.to_string(),
                        "property": slot.target.property,
                    },
                }));
                assignments.push(SlotAssignment {
                    slot: slot_name.clone(),
                    source,
                    property: slot.target.property.clone(),
                    canonical,
                    value,
                    node: slot.target.node.clone(),
                });
            }
        }
    }
    let mut by_node: BTreeMap<NodeId, Vec<SlotAssignment>> = BTreeMap::new();
    for assignment in assignments {
        by_node
            .entry(assignment.node.clone())
            .or_default()
            .push(assignment);
    }
    let mut changes: Vec<Value> = Vec::new();
    let mut changed_nodes: Vec<String> = Vec::new();
    let mut changed_node_ids: Vec<NodeId> = Vec::new();
    let mut changed_node_fields: BTreeMap<NodeId, BTreeSet<String>> = BTreeMap::new();
    // Clone only after all slot values resolved and validated so invalid
    // variants do not pay for a full project copy.
    let mut staged_project = Project::clone(project);
    for (node_id, node_assignments) in &by_node {
        let before_node = project
            .scene
            .node(node_id)
            .cloned()
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("template target node `{node_id}` does not exist"),
                )
                .with_context("kind", "template_target_missing")
                .with_context("node", node_id.to_string())
            })?;
        let mut edit = NodeEditArgs::default();
        let mut fill_exact: Option<Color> = None;
        let mut stroke_exact: Option<Color> = None;
        let mut text_color_exact: Option<Color> = None;
        let mut position_override: Option<Vec3> = None;
        let mut rotation_override: Option<Vec3> = None;
        let mut scale_override: Option<Vec3> = None;
        let mut size_override: Option<Vec2> = None;
        for assignment in node_assignments {
            match assignment.property.as_str() {
                "visible" => edit.visible = Some(slot_bool(&assignment.value)?),
                "opacity" => edit.opacity = Some(slot_number(&assignment.value)?),
                "adjustment" => edit.adjustment = Some(slot_bool(&assignment.value)?),
                "looped" => edit.looped = Some(slot_bool(&assignment.value)?),
                "volume" => edit.volume = Some(slot_number(&assignment.value)?),
                "speed" => edit.speed = Some(slot_number(&assignment.value)?),
                "position" => {
                    edit.position = Some(slot_text(&assignment.value)?.trim().to_owned())
                }
                "rotation" => {
                    edit.rotation = Some(slot_text(&assignment.value)?.trim().to_owned())
                }
                "scale" => edit.scale = Some(slot_text(&assignment.value)?.trim().to_owned()),
                "position.x" => {
                    let mut vector = position_override.unwrap_or(before_node.transform.position);
                    vector.x = slot_number(&assignment.value)?;
                    position_override = Some(vector);
                }
                "position.y" => {
                    let mut vector = position_override.unwrap_or(before_node.transform.position);
                    vector.y = slot_number(&assignment.value)?;
                    position_override = Some(vector);
                }
                "position.z" => {
                    let mut vector = position_override.unwrap_or(before_node.transform.position);
                    vector.z = slot_number(&assignment.value)?;
                    position_override = Some(vector);
                }
                "rotation.x" => {
                    let mut vector = rotation_override.unwrap_or(before_node.transform.rotation);
                    vector.x = slot_number(&assignment.value)?;
                    rotation_override = Some(vector);
                }
                "rotation.y" => {
                    let mut vector = rotation_override.unwrap_or(before_node.transform.rotation);
                    vector.y = slot_number(&assignment.value)?;
                    rotation_override = Some(vector);
                }
                "rotation.z" => {
                    let mut vector = rotation_override.unwrap_or(before_node.transform.rotation);
                    vector.z = slot_number(&assignment.value)?;
                    rotation_override = Some(vector);
                }
                "scale.x" => {
                    let mut vector = scale_override.unwrap_or(before_node.transform.scale);
                    vector.x = slot_number(&assignment.value)?;
                    scale_override = Some(vector);
                }
                "scale.y" => {
                    let mut vector = scale_override.unwrap_or(before_node.transform.scale);
                    vector.y = slot_number(&assignment.value)?;
                    scale_override = Some(vector);
                }
                "scale.z" => {
                    let mut vector = scale_override.unwrap_or(before_node.transform.scale);
                    vector.z = slot_number(&assignment.value)?;
                    scale_override = Some(vector);
                }
                "fill" => {
                    let color = slot_color(&assignment.value)?;
                    edit.fill = Some(color_hex(color));
                    fill_exact = Some(color);
                }
                "stroke_color" => {
                    let color = slot_color(&assignment.value)?;
                    edit.stroke_color = Some(color_hex(color));
                    stroke_exact = Some(color);
                }
                "stroke_width" => edit.stroke_width = Some(slot_number(&assignment.value)?),
                "size" => edit.size = Some(slot_text(&assignment.value)?.trim().to_owned()),
                "size.width" => {
                    let Some(mut size) = size_override.or_else(|| current_node_size(&before_node))
                    else {
                        return Err(invariant_error(format!(
                            "node `{node_id}` has no size for size.width"
                        )));
                    };
                    size.x = slot_number(&assignment.value)?;
                    size_override = Some(size);
                }
                "size.height" => {
                    let Some(mut size) = size_override.or_else(|| current_node_size(&before_node))
                    else {
                        return Err(invariant_error(format!(
                            "node `{node_id}` has no size for size.height"
                        )));
                    };
                    size.y = slot_number(&assignment.value)?;
                    size_override = Some(size);
                }
                "corner_radius" => edit.corner_radius = Some(slot_number(&assignment.value)?),
                "asset" => edit.asset = Some(slot_asset_id(&assignment.value)?),
                "content" => edit.content = Some(slot_text(&assignment.value)?),
                "font_family" => edit.font_family = Some(slot_text(&assignment.value)?),
                "font_size" => edit.font_size = Some(slot_number(&assignment.value)?),
                "font_weight" => {
                    let weight = slot_number(&assignment.value)?;
                    if weight.fract() != 0.0 || !(1.0..=1000.0).contains(&weight) {
                        return Err(invariant_error("font_weight out of range"));
                    }
                    edit.font_weight = Some(weight as u16);
                }
                "font_style" => edit.font_style = Some(slot_text(&assignment.value)?),
                "text_color" => {
                    let color = slot_color(&assignment.value)?;
                    edit.text_color = Some(color_hex(color));
                    text_color_exact = Some(color);
                }
                "line_height" => edit.line_height = Some(slot_number(&assignment.value)?),
                "letter_spacing" => edit.letter_spacing = Some(slot_number(&assignment.value)?),
                "max_width" => edit.max_width = Some(slot_number(&assignment.value)?),
                "box_size" => edit.box_size = Some(slot_text(&assignment.value)?.trim().to_owned()),
                other => {
                    return Err(invariant_error(format!(
                        "unsupported assignment property `{other}`"
                    )));
                }
            }
        }
        if let Some(vector) = position_override {
            edit.position = Some(format!("{},{},{}", vector.x, vector.y, vector.z));
        }
        if let Some(vector) = rotation_override {
            edit.rotation = Some(format!("{},{},{}", vector.x, vector.y, vector.z));
        }
        if let Some(vector) = scale_override {
            edit.scale = Some(format!("{},{},{}", vector.x, vector.y, vector.z));
        }
        if let Some(size) = size_override {
            edit.size = Some(format!("{},{}", size.x, size.y));
        }
        let mut candidate = before_node.clone();
        apply_node_edits(&mut candidate, &edit, false, staged_project.fps, session_id).map_err(|error| {
            let code = error.code;
            let context = error.context;
            let message = format!("template apply on node `{node_id}`: {}", error.message);
            let mut mapped = ErrorInfo { code, message, context };
            mapped = mapped
                .with_context("kind", "template_apply")
                .with_context("node", node_id.to_string());
            mapped
        })?;
        if let Some(color) = fill_exact {
            candidate.material.fill = Some(color);
            candidate.material.fill_gradient = None;
        }
        if let Some(color) = stroke_exact {
            if let Some(stroke) = candidate.material.stroke.as_mut() {
                stroke.color = color;
            } else {
                return Err(invariant_error(format!(
                    "stroke_color on node `{node_id}` produced no stroke"
                )));
            }
        }
        if let Some(color) = text_color_exact {
            if let NodeKind::Text { style, .. } = &mut candidate.kind {
                style.color = color;
            } else {
                return Err(invariant_error(format!(
                    "text_color on node `{node_id}` is not a text node"
                )));
            }
        }
        staged_project
            .scene
            .update_node(node_id, move |node| {
                *node = candidate;
                Ok(())
            })
            .map_err(scene_error)?;
        let after_node = staged_project.scene.node(node_id).cloned().ok_or_else(|| {
            invariant_error(format!("updated node `{node_id}` vanished"))
        })?;
        let mut node_changed = false;
        for assignment in node_assignments {
            let before_value = current_property_value(&before_node, &assignment.property);
            let after_value = current_property_value(&after_node, &assignment.property);
            if before_value != after_value {
                node_changed = true;
                changed_node_fields
                    .entry(node_id.clone())
                    .or_default()
                    .insert(assignment.property.clone());
                changes.push(json!({
                    "slot": assignment.slot,
                    "source": assignment.source,
                    "node": node_id.to_string(),
                    "property": assignment.property,
                    "before": before_value,
                    "after": after_value,
                }));
            }
        }
        if node_changed {
            changed_node_ids.push(node_id.clone());
            changed_nodes.push(node_id.to_string());
        }
    }
    // The input project was validated when loaded. Scene::update_node validates
    // every changed node, and no slot edit can change project-level or scene
    // graph invariants; asset references are checked explicitly here.
    validate_asset_references(&staged_project)?;
    let mut warnings = WarningCollector::new();
    let mut visibility_entries = Vec::new();
    for node_id in &changed_node_ids {
        let (before_visible, before_opacity) =
            static_effective_visibility(&project.scene, node_id);
        let (after_visible, after_opacity) =
            static_effective_visibility(&staged_project.scene, node_id);
        let visibility_changed =
            before_visible != after_visible || (before_opacity - after_opacity).abs() > 0.0;
        visibility_entries.push(json!({
            "node": node_id.to_string(),
            "effective_visible_before": before_visible,
            "effective_visible_after": after_visible,
            "effective_opacity_before": before_opacity,
            "effective_opacity_after": after_opacity,
            "visibility_changed": visibility_changed,
        }));
        if !after_visible {
            warnings.push(warning_entry(
                "hidden_node_change",
                format!(
                    "changed node `{node_id}` is not effectively visible after template apply (hidden ancestor or zero opacity); changes may not appear in rendered output"
                ),
                &[("node", json!(node_id.to_string()))],
            ));
        }
    }
    let mut text_layout_entries = Vec::new();
    let layout_node_ids: Vec<NodeId> = changed_node_ids
        .iter()
        .filter(|node_id| {
            let Some(node) = staged_project.scene.node(*node_id) else {
                return false;
            };
            if !matches!(node.kind, NodeKind::Text { .. }) {
                return false;
            }
            changed_node_fields.get(*node_id).is_some_and(|fields| {
                fields.iter().any(|field| {
                    matches!(
                        field.as_str(),
                        "content"
                            | "font_family"
                            | "font_size"
                            | "font_weight"
                            | "font_style"
                            | "line_height"
                            | "letter_spacing"
                            | "max_width"
                            | "box_size"
                    )
                })
            })
        })
        .cloned()
        .collect();
    if !layout_node_ids.is_empty() {
        match crate::select_renderer("cpu") {
            Ok(renderer) => {
                for node_id in &layout_node_ids {
                    match evaluate_text_layout(&staged_project, &renderer, node_id) {
                        Ok(Some((entry, layout_warnings))) => {
                            for warning in layout_warnings {
                                warnings.push(warning);
                            }
                            text_layout_entries.push(entry);
                        }
                        Ok(None) => {
                            warnings.push(warning_entry(
                                "text_measure_unavailable",
                                format!(
                                    "text layout check returned no metrics for node `{node_id}`"
                                ),
                                &[("node", json!(node_id.to_string()))],
                            ));
                            text_layout_entries.push(json!({
                                "node": node_id.to_string(),
                                "available": false,
                                "error": "no text metrics",
                            }));
                        }
                        Err(error) => {
                            warnings.push(warning_entry(
                                "text_measure_unavailable",
                                format!(
                                    "text layout check failed for node `{node_id}`: {}",
                                    error.message
                                ),
                                &[("node", json!(node_id.to_string()))],
                            ));
                            text_layout_entries.push(json!({
                                "node": node_id.to_string(),
                                "available": false,
                                "error": error.message,
                            }));
                        }
                    }
                }
            }
            Err(error) => {
                for node_id in &layout_node_ids {
                    warnings.push(warning_entry(
                        "text_measure_unavailable",
                        format!(
                            "text layout check unavailable for node `{node_id}`: {}",
                            error.message
                        ),
                        &[("node", json!(node_id.to_string()))],
                    ));
                    text_layout_entries.push(json!({
                        "node": node_id.to_string(),
                        "available": false,
                        "error": error.message,
                    }));
                }
            }
        }
    }
    let changed = !changes.is_empty();
    let after_scene_hash = if changed {
        validated_scene_hash(&staged_project.scene)?
    } else {
        before_scene_hash.to_owned()
    };
    Ok(StagedTemplate {
        project: staged_project,
        changes,
        changed_nodes,
        resolved_values: resolved_values_json,
        unset_slots,
        visibility: visibility_entries,
        text_layout: text_layout_entries,
        warnings,
        changed,
        after_scene_hash,
    })
}

pub fn apply(
    values_file: PathBuf,
    dry_run: bool,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let session = crate::session_required(session_id)?;
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let project_raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&project_raw).map_err(engine_error)?;
    let before_revision = sha256_hex(project_raw.as_bytes());
    let before_scene_hash = validated_scene_hash(&project.scene)?;
    let before_node_count = project.scene.node_count();
    let state = load_template_state(&project_file, &project);
    if !state.present {
        return Err(missing_template_error(&state.path, &project_file));
    }
    let definition = ensure_valid_definition(&state, &project_file)?;
    let values_raw = read_values_file(&values_file, session_id)?;
    let values_value: Value = serde_json::from_str(&values_raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid template values JSON: {error}"),
        )
        .with_context("kind", "template_values_invalid_json")
        .with_context("path", values_file.display().to_string())
    })?;
    let Some(values_object) = values_value.as_object() else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "template values must be a JSON object mapping slot names to values, got {}",
                json_type_name(&values_value)
            ),
        )
        .with_context("kind", "template_values_invalid_format")
        .with_context("path", values_file.display().to_string()));
    };
    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    for (key, value) in values_object {
        values.insert(key.clone(), value.clone());
    }
    let locks = TemplateLocks::from_definition(definition);
    for (slot_name, slot) in &definition.slots {
        if !values.contains_key(slot_name) {
            continue;
        }
        if let Some((property, reason)) = locks.locked_target_reason(slot) {
            return Err(locked_mutation_error(
                "project.template.apply",
                &slot.target.node,
                property.as_deref(),
                format!("slot `{slot_name}` attempts to modify a locked target: {reason}"),
            ));
        }
    }
    for slot_name in values.keys() {
        if !definition.slots.contains_key(slot_name) {
            return Err(unknown_slot_error(slot_name));
        }
    }
    let staged = stage_template_values(
        &project,
        definition,
        &values,
        &before_scene_hash,
        session_id,
    )?;
    let project = staged.project;
    let changes = staged.changes;
    let changed_nodes = staged.changed_nodes;
    let resolved_values_json = staged.resolved_values;
    let unset_slots = staged.unset_slots;
    let visibility_entries = staged.visibility;
    let text_layout_entries = staged.text_layout;
    let warnings = staged.warnings;
    let changed = staged.changed;
    let after_scene_hash = staged.after_scene_hash;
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
                        "project file disappeared after template apply load",
                    ));
                }
                if error.code == ErrorCode::InvalidArgument {
                    return Err(stale_revision_error(
                        &before_revision,
                        "unreadable_or_oversized",
                        "project changed after template apply load",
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
                "project changed after template apply load",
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
                return Err(template_verification_failure(
                    &project_file,
                    session,
                    project_raw.as_bytes(),
                    written,
                    format!("read saved project failed: {}", error.message),
                ));
            }
        };
        if saved_bytes != written {
            let expected = sha256_hex(written);
            let actual = sha256_hex(&saved_bytes);
            return Err(template_verification_failure(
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
            let outcome = rollback_template_written(
                &project_file,
                session,
                project_raw.as_bytes(),
                written,
            );
            return Err(template_save_failure(error, outcome));
        }
        sha256_hex(&saved_bytes)
    };
    let values_revision = sha256_hex(values_raw.as_bytes());
    let resolved_count = resolved_values_json.len();
    let mut payload = template_payload(&project_file, session_id);
    template_state_fields(&mut payload, &state);
    payload["valid"] = json!(true);
    payload["template"] = definition_json(definition);
    payload["template_revision"] = json!(&state.revision);
    payload["values_file"] = json!(values_file.display().to_string());
    payload["values_revision"] = json!(values_revision);
    payload["dry_run"] = json!(dry_run);
    payload["applied"] = json!(!dry_run);
    payload["changed"] = json!(changed);
    payload["changes"] = json!(changes);
    payload["changed_nodes"] = json!(changed_nodes);
    payload["resolved_values"] = json!(resolved_values_json);
    payload["unset_slots"] = json!(unset_slots);
    payload["visibility"] = json!(visibility_entries);
    payload["text_layout"] = json!(text_layout_entries);
    payload["warnings"] = json!(warnings.items.len());
    payload["warnings_truncated"] = json!(warnings.truncated);
    payload["diagnostics"] = json!(warnings.items);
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
    payload["limits"] = limits_value();
    if output.is_json() {
        output.success("project.template.apply", &payload)
    } else {
        let mode = if dry_run {
            "template apply valid (dry-run)"
        } else if changed {
            "template applied"
        } else {
            "template applied (no changes)"
        };
        println!(
            "{mode}: {resolved_count} slot(s) resolved, {} change(s), {} node(s) changed, warnings={}",
            payload["changes"].as_array().map_or(0, Vec::len),
            payload["changed_nodes"].as_array().map_or(0, Vec::len),
            payload["warnings"].as_u64().unwrap_or(0)
        );
        if let Some(entries) = payload["changes"].as_array() {
            for change in entries {
                println!(
                    "  slot `{}` ({}) node `{}` property `{}`: {} -> {}",
                    change["slot"].as_str().unwrap_or("?"),
                    change["source"].as_str().unwrap_or("?"),
                    change["node"].as_str().unwrap_or("?"),
                    change["property"].as_str().unwrap_or("?"),
                    serde_json::to_string(&change["before"]).unwrap_or_default(),
                    serde_json::to_string(&change["after"]).unwrap_or_default()
                );
            }
        }
        if let Some(entries) = payload["diagnostics"].as_array() {
            for entry in entries {
                println!(
                    "  [{}] {}: {}",
                    entry["severity"].as_str().unwrap_or("?"),
                    entry["code"].as_str().unwrap_or("?"),
                    entry["message"].as_str().unwrap_or("")
                );
            }
        }
        Ok(())
    }
}

static VARIATION_TEMP_COUNTER: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

struct VariationAxis {
    slot: String,
    choices: Vec<Value>,
}

struct VariationOutDirPlan {
    root: PathBuf,
    manifest_path: PathBuf,
    variant_paths: Vec<PathBuf>,
}

fn variation_error(kind: &str, message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message).with_context("kind", kind)
}

fn variation_axis_error(axis: &str, kind: &str, message: impl Into<String>) -> ErrorInfo {
    variation_error(kind, message).with_context("axis", axis)
}

fn variation_limit_error(message: impl Into<String>, limit: &str) -> ErrorInfo {
    variation_error("template_variation_limit", message).with_context("limit", limit)
}

fn variation_output_error(
    kind: &str,
    code: ErrorCode,
    message: impl Into<String>,
    path: &Path,
) -> ErrorInfo {
    ErrorInfo::new(code, message)
        .with_context("kind", kind)
        .with_context("path", path.display().to_string())
}

fn variation_selection_description() -> Value {
    json!({
        "algorithm": "splitmix64-fisher-yates",
        "enumeration": "stable lexicographic Cartesian product in --axis order with the last axis varying fastest (index = (((choice0 * choices1) + choice1) * choices2) + ...)",
        "rng": "splitmix64: state = state.wrapping_add(0x9e3779b97f4a7c15); z = state; z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9); z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb); return z ^ (z >> 31)",
        "shuffle": "Fisher-Yates over combination indices: for i from total-1 down to 1, j = rng.next_u64() % (i + 1), swap(index[i], index[j])",
        "take": "first count combination indices from the shuffled order",
        "default_seed": 0
    })
}

fn validate_variation_axis_names(
    definition: &TemplateDefinition,
    axis_names: &[String],
    locks: &TemplateLocks,
) -> Result<(), ErrorInfo> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for name in axis_names {
        if name.is_empty() {
            return Err(variation_error(
                "template_variation_axis_unknown",
                "variation axis slot name must not be empty",
            )
            .with_context("axis", ""));
        }
        if !seen.insert(name.clone()) {
            return Err(variation_axis_error(
                name,
                "template_variation_axis_duplicate",
                format!("duplicate variation axis {name}; each slot may be used as an axis at most once"),
            ));
        }
        let Some(slot) = definition.slots.get(name) else {
            return Err(variation_axis_error(
                name,
                "template_variation_axis_unknown",
                format!("unknown variation axis {name}: the project template has no slot named {name}"),
            ));
        };
        if let Some((property, reason)) = locks.locked_target_reason(slot) {
            let target = property
                .as_deref()
                .map(|property| format!("locked property {property}"))
                .unwrap_or_else(|| "locked node".to_owned());
            return Err(variation_axis_error(
                name,
                "template_variation_axis_locked",
                format!("variation axis {name} targets a {target}: {reason}"),
            ));
        }
    }
    Ok(())
}

fn build_variation_axes(
    definition: &TemplateDefinition,
    axis_names: &[String],
) -> Result<Vec<VariationAxis>, ErrorInfo> {
    let mut axes = Vec::with_capacity(axis_names.len());
    for name in axis_names {
        let Some(slot) = definition.slots.get(name) else {
            return Err(variation_axis_error(
                name,
                "template_variation_axis_unknown",
                format!("unknown variation axis {name}: the project template has no slot named {name}"),
            ));
        };
        let choices = if let Some(raw) = &slot.enum_raw {
            raw.clone()
        } else if slot.slot_type == SlotType::Boolean {
            vec![json!(true), json!(false)]
        } else {
            return Err(variation_axis_error(
                name,
                "template_variation_axis_not_variable",
                format!(
                    "variation axis {name} is not variable: slot type {} has no enum/one_of choices and is not boolean",
                    slot.slot_type.as_str()
                ),
            ));
        };
        if choices.len() < 2 {
            return Err(variation_axis_error(
                name,
                "template_variation_axis_choices",
                format!(
                    "variation axis {name} has {} choice(s); at least 2 choices are required",
                    choices.len()
                ),
            ));
        }
        if choices.len() > MAX_VARIATION_CHOICES {
            return Err(variation_axis_error(
                name,
                "template_variation_limit",
                format!(
                    "variation axis {name} has {} choices; the maximum is {MAX_VARIATION_CHOICES}",
                    choices.len()
                ),
            )
            .with_context("limit", "choices"));
        }
        axes.push(VariationAxis {
            slot: name.clone(),
            choices,
        });
    }
    Ok(axes)
}

fn total_variation_combinations(axes: &[VariationAxis]) -> Result<usize, ErrorInfo> {
    let mut total = 1usize;
    for axis in axes {
        let choices = axis.choices.len();
        total = total
            .checked_mul(choices)
            .filter(|value| *value <= MAX_VARIATION_COMBINATIONS)
            .ok_or_else(|| {
                variation_limit_error(
                    format!(
                        "variation axes produce more than the maximum {MAX_VARIATION_COMBINATIONS} total combinations (adding axis {} with {choices} choices)",
                        axis.slot
                    ),
                    "combinations",
                )
            })?;
    }
    Ok(total)
}

fn variation_axes_json(
    axes: &[VariationAxis],
    definition: &TemplateDefinition,
) -> Vec<Value> {
    axes.iter()
        .map(|axis| {
            let slot = definition.slots.get(&axis.slot);
            let (slot_type, choice_source, required, target) = match slot {
                Some(slot) => {
                    let choice_source = if slot.enum_key.is_some() {
                        slot.enum_key.unwrap_or("enum")
                    } else {
                        "boolean"
                    };
                    (
                        slot.slot_type.as_str(),
                        choice_source,
                        slot.required,
                        json!({
                            "node": slot.target.node.to_string(),
                            "property": slot.target.property,
                        }),
                    )
                }
                None => ("unknown", "unknown", false, Value::Null),
            };
            json!({
                "slot": &axis.slot,
                "type": slot_type,
                "choice_source": choice_source,
                "choices": &axis.choices,
                "choice_count": axis.choices.len(),
                "required": required,
                "target": target,
            })
        })
        .collect()
}

fn variation_combination_values(
    axes: &[VariationAxis],
    mut combination_index: usize,
) -> BTreeMap<String, Value> {
    let mut choice_indices = vec![0usize; axes.len()];
    for position in (0..axes.len()).rev() {
        let choices = axes[position].choices.len();
        choice_indices[position] = combination_index % choices;
        combination_index /= choices;
    }
    let mut values = BTreeMap::new();
    for (axis, choice_index) in axes.iter().zip(choice_indices) {
        values.insert(axis.slot.clone(), axis.choices[choice_index].clone());
    }
    values
}

struct VariationRng {
    state: u64,
}

impl VariationRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn shuffled_variation_indices(total: usize, seed: u64) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..total).collect();
    let mut rng = VariationRng::new(seed);
    for index in (1..total).rev() {
        let upper = index as u64 + 1;
        let swap = (rng.next_u64() % upper) as usize;
        indices.swap(index, swap);
    }
    indices
}

fn same_path(left: &Path, right: &Path) -> bool {
    crate::session::is_within(left, right) && crate::session::is_within(right, left)
}

fn reject_symlink_variation_path(path: &Path, label: &str) -> Result<(), ErrorInfo> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        if matches!(component, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(variation_output_error(
                    "template_variations_unsafe_path",
                    ErrorCode::InvalidState,
                    format!(
                        "{label} {} contains symlink component {}; symlinks are rejected",
                        path.display(),
                        current.display()
                    ),
                    &current,
                ));
            }
            Ok(metadata) if !metadata.is_dir() => break,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                let context = format!("inspect {label}");
                return Err(ErrorInfo::io(&context, error));
            }
        }
    }
    Ok(())
}

fn prepare_variation_out_dir(
    session_id: Option<&str>,
    project_file: &Path,
    template_path: &Path,
    out_dir: &Path,
    variant_count: usize,
) -> Result<VariationOutDirPlan, ErrorInfo> {
    if out_dir.as_os_str().is_empty() {
        return Err(variation_error(
            "template_variations_invalid_output",
            "--out-dir must not be empty",
        ));
    }
    reject_symlink_variation_path(out_dir, "variation output directory")?;
    let record = crate::active_session(session_id)?;
    let root = match crate::session::ensure_within(&record.folder, out_dir) {
        Ok(root) => root,
        Err(error) => {
            return Err(error
                .with_context("kind", "template_variations_unsafe_path")
                .with_context("path", out_dir.display().to_string()));
        }
    };
    let project_canonical = crate::session::ensure_within(&record.folder, project_file)
        .unwrap_or_else(|_| project_file.to_path_buf());
    let template_canonical = crate::session::ensure_within(&record.folder, template_path)
        .unwrap_or_else(|_| template_path.to_path_buf());
    let project_dir_collision = project_canonical
        .parent()
        .is_some_and(|directory| same_path(&root, directory));
    let template_dir_collision = template_canonical
        .parent()
        .is_some_and(|directory| same_path(&root, directory));
    if same_path(&root, &project_canonical)
        || same_path(&root, &template_canonical)
        || project_dir_collision
        || template_dir_collision
    {
        return Err(variation_output_error(
            "template_variations_unsafe_path",
            ErrorCode::InvalidState,
            format!(
                "variation output directory {} collides with the project or template path; collisions are rejected",
                root.display()
            ),
            &root,
        ));
    }
    match std::fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(variation_output_error(
                "template_variations_unsafe_path",
                ErrorCode::InvalidState,
                format!(
                    "variation output directory {} is a symlink; symlinks are rejected",
                    root.display()
                ),
                &root,
            ));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(variation_output_error(
                "template_variations_invalid_output",
                ErrorCode::InvalidArgument,
                format!(
                    "variation output path is not a directory: {}",
                    root.display()
                ),
                &root,
            ));
        }
        Ok(_) => {}
        Err(root_error) => {
            let mut parent = root.parent();
            let mut ancestor_error = None;
            while let Some(candidate) = parent {
                match std::fs::symlink_metadata(candidate) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return Err(variation_output_error(
                            "template_variations_unsafe_path",
                            ErrorCode::InvalidState,
                            format!(
                                "variation output directory {} has symlink ancestor {}; symlinks are rejected",
                                root.display(),
                                candidate.display()
                            ),
                            candidate,
                        ));
                    }
                    Ok(metadata) if !metadata.is_dir() => {
                        return Err(variation_output_error(
                            "template_variations_invalid_output",
                            ErrorCode::InvalidArgument,
                            format!(
                                "variation output parent is not a directory: {}",
                                candidate.display()
                            ),
                            candidate,
                        ));
                    }
                    Ok(_) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        parent = candidate.parent();
                    }
                    Err(error) => {
                        ancestor_error = Some(error);
                        break;
                    }
                }
            }
            if let Some(error) = ancestor_error {
                return Err(ErrorInfo::io(
                    "inspect variation output parent directory",
                    error,
                ));
            }
            if root_error.kind() != std::io::ErrorKind::NotFound {
                return Err(ErrorInfo::io(
                    "inspect variation output directory",
                    root_error,
                ));
            }
        }
    }
    let manifest_path = root.join(VARIATION_MANIFEST_FILE);
    let mut variant_paths = Vec::with_capacity(variant_count);
    for ordinal in 1..=variant_count {
        variant_paths.push(root.join(format!("variant-{ordinal:04}.json")));
    }
    for target in variant_paths
        .iter()
        .map(PathBuf::as_path)
        .chain(std::iter::once(manifest_path.as_path()))
    {
        if same_path(target, &project_canonical) || same_path(target, &template_canonical) {
            return Err(variation_output_error(
                "template_variations_unsafe_path",
                ErrorCode::InvalidState,
                format!(
                    "variation output file {} collides with the project or template file; collisions are rejected",
                    target.display()
                ),
                target,
            ));
        }
        match std::fs::symlink_metadata(target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(variation_output_error(
                    "template_variations_unsafe_path",
                    ErrorCode::InvalidState,
                    format!(
                        "variation output target {} is a symlink; symlinks are rejected",
                        target.display()
                    ),
                    target,
                ));
            }
            Ok(metadata) if !metadata.is_file() => {
                return Err(variation_output_error(
                    "template_variations_invalid_output",
                    ErrorCode::InvalidArgument,
                    format!(
                        "variation output target is not a regular file: {}",
                        target.display()
                    ),
                    target,
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(ErrorInfo::io("inspect variation output file", error)),
        }
    }
    Ok(VariationOutDirPlan {
        root,
        manifest_path,
        variant_paths,
    })
}

fn write_variation_file(path: &Path, bytes: &[u8]) -> Result<(), ErrorInfo> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(variation_output_error(
                "template_variations_unsafe_path",
                ErrorCode::InvalidState,
                format!(
                    "variation output target {} is a symlink; symlinks are rejected",
                    path.display()
                ),
                path,
            ));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(variation_output_error(
                "template_variations_invalid_output",
                ErrorCode::InvalidArgument,
                format!(
                    "variation output target is not a regular file: {}",
                    path.display()
                ),
                path,
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("inspect variation output target", error)),
    }
    let parent = path.parent().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("variation output target has no parent: {}", path.display()),
        )
    })?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("variation");
    for _ in 0..16 {
        let counter = VARIATION_TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = parent.join(format!(
            ".{name}.tmp-{}-{counter}",
            std::process::id()
        ));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(ErrorInfo::io("create temporary variation file", error));
            }
        };
        if let Err(error) = file.write_all(bytes) {
            drop(file);
            let _ = std::fs::remove_file(&temp);
            return Err(ErrorInfo::io("write temporary variation file", error));
        }
        if let Err(error) = file.flush() {
            drop(file);
            let _ = std::fs::remove_file(&temp);
            return Err(ErrorInfo::io("flush temporary variation file", error));
        }
        if let Err(error) = file.sync_all() {
            drop(file);
            let _ = std::fs::remove_file(&temp);
            return Err(ErrorInfo::io("sync temporary variation file", error));
        }
        drop(file);
        let readback = match std::fs::read(&temp) {
            Ok(readback) => readback,
            Err(error) => {
                let _ = std::fs::remove_file(&temp);
                return Err(ErrorInfo::io("read temporary variation file", error));
            }
        };
        if readback != bytes {
            let _ = std::fs::remove_file(&temp);
            return Err(ErrorInfo::new(
                ErrorCode::Internal,
                format!(
                    "temporary variation file readback does not match generated bytes: {}",
                    temp.display()
                ),
            ));
        }
        if let Err(error) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(ErrorInfo::io("finish variation file write", error));
        }
        let final_readback = match std::fs::read(path) {
            Ok(readback) => readback,
            Err(error) => return Err(ErrorInfo::io("read back variation file", error)),
        };
        if final_readback != bytes {
            return Err(ErrorInfo::new(
                ErrorCode::Internal,
                format!(
                    "variation output readback does not match written bytes: {}",
                    path.display()
                ),
            ));
        }
        return Ok(());
    }
    Err(ErrorInfo::new(
        ErrorCode::Io,
        format!(
            "could not allocate a unique temporary file for variation output {}",
            path.display()
        ),
    ))
}

fn build_variation_variant_report(
    index: usize,
    id: &str,
    values: &BTreeMap<String, Value>,
    staged: Result<StagedTemplate, ErrorInfo>,
    before_revision: &str,
    before_scene_hash: &str,
    before_nodes: usize,
) -> Result<Value, ErrorInfo> {
    let values_json = serde_json::to_value(values)
        .map_err(|error| ErrorInfo::io("encode variation values", error))?;
    match staged {
        Ok(staged) => {
            let after_revision = if staged.changed {
                pretty_project_revision(&staged.project)?
            } else {
                before_revision.to_owned()
            };
            let nodes = staged.project.scene.node_count();
            Ok(json!({
                "index": index,
                "id": id,
                "values": &values_json,
                "valid": true,
                "errors": [],
                "changed": staged.changed,
                "changes": &staged.changes,
                "changed_nodes": &staged.changed_nodes,
                "resolved_values": &staged.resolved_values,
                "unset_slots": &staged.unset_slots,
                "visibility": &staged.visibility,
                "text_layout": &staged.text_layout,
                "warnings": staged.warnings.items.len(),
                "warnings_truncated": staged.warnings.truncated,
                "diagnostics": &staged.warnings.items,
                "revision": &after_revision,
                "scene_hash": &staged.after_scene_hash,
                "nodes": nodes,
                "after": {
                    "revision": &after_revision,
                    "scene_hash": &staged.after_scene_hash,
                    "nodes": nodes,
                },
            }))
        }
        Err(error) => {
            let error_json = serde_json::to_value(&error)
                .map_err(|encode_error| ErrorInfo::io("encode variation error", encode_error))?;
            Ok(json!({
                "index": index,
                "id": id,
                "values": &values_json,
                "valid": false,
                "errors": [error_json],
                "changed": false,
                "changes": [],
                "changed_nodes": [],
                "resolved_values": [],
                "unset_slots": [],
                "visibility": [],
                "text_layout": [],
                "warnings": 0,
                "warnings_truncated": false,
                "diagnostics": [],
                "revision": before_revision,
                "scene_hash": before_scene_hash,
                "nodes": before_nodes,
                "after": {
                    "revision": before_revision,
                    "scene_hash": before_scene_hash,
                    "nodes": before_nodes,
                },
            }))
        }
    }
}

pub fn vary(
    axis: Vec<String>,
    count: Option<usize>,
    seed: u64,
    out_dir: Option<PathBuf>,
    max_variants: usize,
    dry_run: bool,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let project_raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&project_raw).map_err(engine_error)?;
    let before_revision = sha256_hex(project_raw.as_bytes());
    let before_scene_hash = validated_scene_hash(&project.scene)?;
    let before_node_count = project.scene.node_count();
    let state = load_template_state(&project_file, &project);
    if !state.present {
        return Err(missing_template_error(&state.path, &project_file));
    }
    let definition = ensure_valid_definition(&state, &project_file)?;
    if !(1..=MAX_VARIATION_VARIANTS).contains(&max_variants) {
        return Err(variation_limit_error(
            format!(
                "--max-variants must be within 1..={MAX_VARIATION_VARIANTS}, got {max_variants}"
            ),
            "max-variants",
        ));
    }
    if axis.is_empty() {
        return Err(variation_error(
            "template_variation_limit",
            "at least one --axis SLOT is required",
        ));
    }
    if axis.len() > MAX_VARIATION_AXES {
        return Err(variation_limit_error(
            format!(
                "project template vary supports at most {MAX_VARIATION_AXES} axes (got {})",
                axis.len()
            ),
            "axes",
        ));
    }
    let locks = TemplateLocks::from_definition(definition);
    validate_variation_axis_names(definition, &axis, &locks)?;
    let axes = build_variation_axes(definition, &axis)?;
    let total_combinations = total_variation_combinations(&axes)?;
    let cap = total_combinations.min(max_variants);
    let selected_count = match count {
        None => cap,
        Some(0) => {
            return Err(variation_limit_error(
                "--count must be at least 1, got 0",
                "count",
            ));
        }
        Some(requested) if requested > total_combinations => {
            return Err(variation_limit_error(
                format!(
                    "--count {requested} exceeds the {total_combinations} total combination(s) for the selected axes"
                ),
                "count",
            ));
        }
        Some(requested) if requested > cap => {
            return Err(variation_limit_error(
                format!(
                    "--count {requested} exceeds the effective maximum of {cap} variants (total combinations {total_combinations}, --max-variants {max_variants})"
                ),
                "count",
            ));
        }
        Some(requested) => requested,
    };
    let out_plan = match out_dir.as_ref() {
        Some(path) => Some(prepare_variation_out_dir(
            session_id,
            &project_file,
            &state.path,
            path,
            selected_count,
        )?),
        None => None,
    };
    let shuffled = shuffled_variation_indices(total_combinations, seed);
    let selected = &shuffled[..selected_count];
    let mut variant_reports: Vec<Value> = Vec::with_capacity(selected_count);
    let mut variant_values: Vec<BTreeMap<String, Value>> = Vec::with_capacity(selected_count);
    let mut valid_count = 0usize;
    let mut invalid_count = 0usize;
    for (position, combination_index) in selected.iter().copied().enumerate() {
        let ordinal = position + 1;
        let id = format!("variant-{ordinal:04}");
        let values_map = variation_combination_values(&axes, combination_index);
        let staged = stage_template_values(
            &project,
            definition,
            &values_map,
            &before_scene_hash,
            session_id,
        );
        let is_valid = staged.is_ok();
        let report = build_variation_variant_report(
            position,
            &id,
            &values_map,
            staged,
            &before_revision,
            &before_scene_hash,
            before_node_count,
        )?;
        if is_valid {
            valid_count += 1;
        } else {
            invalid_count += 1;
        }
        variant_reports.push(report);
        variant_values.push(values_map);
    }
    let mut variant_value_bytes: Vec<Vec<u8>> = Vec::new();
    if let Some(_plan) = &out_plan {
        variant_value_bytes.reserve(selected_count);
        for (position, values_map) in variant_values.iter().enumerate() {
            let text = serde_json::to_string_pretty(values_map)
                .map_err(|error| ErrorInfo::io("encode variation values file", error))?;
            let bytes = format!("{text}\n").into_bytes();
            let ordinal = position + 1;
            let file_name = format!("variant-{ordinal:04}.json");
            let values_revision = sha256_hex(&bytes);
            if let Some(object) = variant_reports[position].as_object_mut() {
                object.insert("values_file".to_owned(), json!(file_name));
                object.insert("values_revision".to_owned(), json!(values_revision));
            }
            variant_value_bytes.push(bytes);
        }
    }
    let axes_json = variation_axes_json(&axes, definition);
    let selection = variation_selection_description();
    let summary = json!({
        "count": variant_reports.len(),
        "total_combinations": total_combinations,
        "valid": valid_count,
        "invalid": invalid_count,
    });
    let source = json!({
        "project": project_file.display().to_string(),
        "project_revision": &before_revision,
        "project_scene_hash": &before_scene_hash,
        "project_nodes": before_node_count,
        "template_path": state.path.display().to_string(),
        "template_revision": &state.revision,
        "template_size_bytes": &state.size_bytes,
    });
    let manifest_value = json!({
        "schema": VARIATION_RESULT_SCHEMA,
        "project": project_file.display().to_string(),
        "project_revision": &before_revision,
        "project_scene_hash": &before_scene_hash,
        "project_nodes": before_node_count,
        "template_schema": TEMPLATE_SCHEMA,
        "template_path": state.path.display().to_string(),
        "template_revision": &state.revision,
        "template_size_bytes": &state.size_bytes,
        "template_id": &definition.id,
        "template_name": &definition.name,
        "source": &source,
        "axes": &axes_json,
        "seed": seed,
        "axis_count": axes.len(),
        "total_combinations": total_combinations,
        "max_variants": max_variants,
        "count": selected_count,
        "valid": invalid_count == 0,
        "selection": &selection,
        "summary": &summary,
        "variants": &variant_reports,
        "limits": limits_value(),
    });
    let manifest_bytes = if out_plan.is_some() {
        let text = serde_json::to_string_pretty(&manifest_value)
            .map_err(|error| ErrorInfo::io("encode variation manifest", error))?;
        Some(format!("{text}\n").into_bytes())
    } else {
        None
    };
    let mut written_paths: Vec<String> = Vec::new();
    if let Some(plan) = &out_plan {
        if !dry_run {
            std::fs::create_dir_all(&plan.root)
                .map_err(|error| ErrorInfo::io("create variation output directory", error))?;
            for (position, path) in plan.variant_paths.iter().enumerate() {
                let bytes = variant_value_bytes.get(position).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        "variation values file bytes are missing",
                    )
                })?;
                write_variation_file(path, bytes)?;
                written_paths.push(path.display().to_string());
            }
            let bytes = manifest_bytes.as_ref().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    "variation manifest bytes are missing",
                )
            })?;
            write_variation_file(&plan.manifest_path, bytes)?;
            written_paths.push(plan.manifest_path.display().to_string());
        }
    }
    let mut payload = template_payload(&project_file, session_id);
    template_state_fields(&mut payload, &state);
    payload["valid"] = json!(true);
    payload["all_valid"] = json!(invalid_count == 0);
    payload["template"] = definition_json(definition);
    payload["template_revision"] = json!(&state.revision);
    payload["variation_schema"] = json!(VARIATION_RESULT_SCHEMA);
    payload["source"] = source;
    payload["dry_run"] = json!(dry_run);
    payload["out_dir"] = json!(out_plan
        .as_ref()
        .map(|plan| plan.root.display().to_string()));
    payload["manifest_path"] = json!(out_plan
        .as_ref()
        .map(|plan| plan.manifest_path.display().to_string()));
    payload["written"] = json!(&written_paths);
    payload["seed"] = json!(seed);
    payload["axis_count"] = json!(axes.len());
    payload["axes"] = json!(&axes_json);
    payload["total_combinations"] = json!(total_combinations);
    payload["max_variants"] = json!(max_variants);
    payload["count"] = json!(selected_count);
    payload["selection"] = json!(&selection);
    payload["summary"] = json!(&summary);
    payload["variants"] = json!(&variant_reports);
    payload["limits"] = limits_value();
    if output.is_json() {
        output.success("project.template.vary", &payload)
    } else {
        println!(
            "template variations: {selected_count} generated ({valid_count} valid, {invalid_count} invalid), seed={seed}, axes={}, total_combinations={total_combinations}",
            axes.len()
        );
        for report in &variant_reports {
            println!(
                "  {} (index {}): valid={}, changes={}, warnings={}",
                report["id"].as_str().unwrap_or("?"),
                report["index"].as_u64().unwrap_or(0),
                report["valid"].as_bool().unwrap_or(false),
                report["changes"].as_array().map_or(0, Vec::len),
                report["warnings"].as_u64().unwrap_or(0)
            );
            if report["valid"].as_bool() == Some(false) {
                if let Some(errors) = report["errors"].as_array() {
                    for error in errors {
                        println!(
                            "    error [{}]: {}",
                            error["code"].as_str().unwrap_or("?"),
                            error["message"].as_str().unwrap_or("")
                        );
                    }
                }
            }
        }
        if let Some(plan) = &out_plan {
            if dry_run {
                println!(
                    "dry-run: no variation files written (planned manifest {})",
                    plan.manifest_path.display()
                );
            } else {
                println!(
                    "wrote {} file(s) to {} (manifest {})",
                    written_paths.len(),
                    plan.root.display(),
                    plan.manifest_path.display()
                );
            }
        } else {
            println!("no --out-dir: report only (no files written)");
        }
        Ok(())
    }
}

pub fn dispatch(
    command: ProjectTemplateCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        ProjectTemplateCommand::Validate { project } => {
            validate(project, session_id, output)
        }
        ProjectTemplateCommand::Show { project } => show(project, session_id, output),
        ProjectTemplateCommand::Apply {
            values,
            dry_run,
            project,
        } => apply(values, dry_run, project, session_id, output),
        ProjectTemplateCommand::Vary {
            axis,
            count,
            seed,
            out_dir,
            max_variants,
            dry_run,
            project,
        } => vary(
            axis,
            count,
            seed,
            out_dir,
            max_variants,
            dry_run,
            project,
            session_id,
            output,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-template-{label}-{}-{unique}",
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
        let outcome = rollback_template_written(
            &project_file,
            "missing-session-for-test",
            original,
            written,
        );
        match outcome {
            TemplateRollbackOutcome::Restored { notify_error } => {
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
        let outcome = rollback_template_written(
            &project_file,
            "missing-session-for-test",
            original,
            written,
        );
        assert!(matches!(outcome, TemplateRollbackOutcome::Skipped(_)));
        assert_eq!(std::fs::read(&project_file).unwrap(), external);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn validated_scene_hash_matches_scene_content_hash() {
        let scene = Scene::new(64.0, 36.0, Color::BLACK).unwrap();
        assert_eq!(
            validated_scene_hash(&scene).unwrap(),
            scene.content_hash_hex().unwrap()
        );
    }

    #[test]
    fn streamed_pretty_revision_matches_serialized_project_hash() {
        let project = Project::new("Streamed", 64.0, 36.0).unwrap();
        let pretty = project.to_json_pretty().unwrap();
        let expected = sha256_hex(format!("{pretty}\n").as_bytes());
        assert_eq!(pretty_project_revision(&project).unwrap(), expected);
    }
}
