//! M37 P1 per-project agent memory: `.ninocut/agent.json`.
//!
//! Memory is bounded, strict, deterministic JSON stored inside the project
//! folder. It is advisory only: rendering never enforces style, rules,
//! preferred plugins, resolution, or fps, and no command automatically edits
//! memory except `project memory set`. Symlinks and paths escaping the
//! project folder are rejected before reading or writing.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, NodeId};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::cli::ProjectMemoryCommand;
use crate::editor::common::{project_payload, ProjectArg};
use crate::output::Output;

/// Schema identifier of the per-project memory document.
pub(crate) const AGENT_MEMORY_SCHEMA: &str = "ninocut.agent/v1";
/// Schema identifier of `project memory show`/`set` result payloads.
pub(crate) const PROJECT_MEMORY_RESULT_SCHEMA: &str = "ninocut.project.memory/v1";

const MEMORY_DIR: &str = ".ninocut";
const MEMORY_FILE: &str = "agent.json";

/// Maximum size in bytes of `.ninocut/agent.json` and of `project memory set --file`.
pub(crate) const MAX_AGENT_MEMORY_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_MEMORY_STYLE_CHARS: usize = 256;
pub(crate) const MAX_MEMORY_TARGET_CHARS: usize = 256;
pub(crate) const MAX_MEMORY_RULES: usize = 64;
pub(crate) const MAX_MEMORY_RULE_CHARS: usize = 512;
pub(crate) const MAX_MEMORY_PREFERRED_PLUGINS: usize = 32;
pub(crate) const MIN_MEMORY_RESOLUTION: u32 = 1;
pub(crate) const MAX_MEMORY_RESOLUTION: u32 = 65535;
pub(crate) const MAX_MEMORY_ISSUES: usize = 32;

const ALLOWED_FIELDS: &[&str] = &[
    "schema",
    "style",
    "target",
    "resolution",
    "fps",
    "rules",
    "preferred_plugins",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Resolution {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AgentMemory {
    pub(crate) schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resolution: Option<Resolution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fps: Option<FrameRate>,
    pub(crate) rules: Vec<String>,
    pub(crate) preferred_plugins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryIssue {
    pub(crate) code: &'static str,
    pub(crate) severity: &'static str,
    pub(crate) message: String,
    pub(crate) field: Option<String>,
}

impl MemoryIssue {
    fn error(code: &'static str, message: impl Into<String>, field: Option<String>) -> Self {
        Self {
            code,
            severity: "error",
            message: message.into(),
            field,
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("severity".to_owned(), json!(self.severity));
        object.insert("code".to_owned(), json!(self.code));
        object.insert("message".to_owned(), json!(self.message));
        if let Some(field) = &self.field {
            object.insert("field".to_owned(), json!(field));
        }
        Value::Object(object)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum MemoryFile {
    Absent {
        path: PathBuf,
    },
    Invalid {
        path: PathBuf,
        revision: Option<String>,
        size_bytes: Option<u64>,
        issues: Vec<MemoryIssue>,
        errors_truncated: bool,
    },
    Valid {
        path: PathBuf,
        revision: String,
        size_bytes: u64,
        memory: AgentMemory,
        raw_bytes: Vec<u8>,
    },
}

impl MemoryFile {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Absent { path }
            | Self::Invalid { path, .. }
            | Self::Valid { path, .. } => path,
        }
    }

    pub(crate) fn is_absent(&self) -> bool {
        matches!(self, Self::Absent { .. })
    }

    pub(crate) fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }

    pub(crate) fn status(&self) -> &'static str {
        match self {
            Self::Absent { .. } => "absent",
            Self::Invalid { .. } => "invalid",
            Self::Valid { .. } => "valid",
        }
    }

    pub(crate) fn memory(&self) -> Option<&AgentMemory> {
        match self {
            Self::Valid { memory, .. } => Some(memory),
            _ => None,
        }
    }

    pub(crate) fn issues(&self) -> &[MemoryIssue] {
        match self {
            Self::Invalid { issues, .. } => issues.as_slice(),
            _ => &[],
        }
    }

    pub(crate) fn errors_truncated(&self) -> bool {
        match self {
            Self::Invalid {
                errors_truncated, ..
            } => *errors_truncated,
            _ => false,
        }
    }

    pub(crate) fn revision(&self) -> Option<&str> {
        match self {
            Self::Invalid { revision, .. } => revision.as_deref(),
            Self::Valid { revision, .. } => Some(revision.as_str()),
            Self::Absent { .. } => None,
        }
    }

    pub(crate) fn size_bytes(&self) -> Option<u64> {
        match self {
            Self::Invalid { size_bytes, .. } => *size_bytes,
            Self::Valid { size_bytes, .. } => Some(*size_bytes),
            Self::Absent { .. } => None,
        }
    }

    pub(crate) fn raw_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Valid { raw_bytes, .. } => Some(raw_bytes.as_slice()),
            Self::Absent { .. } | Self::Invalid { .. } => None,
        }
    }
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

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(crate) fn memory_path_for_project(project_file: &Path) -> PathBuf {
    let directory = project_file.parent().unwrap_or_else(|| Path::new("."));
    directory.join(MEMORY_DIR).join(MEMORY_FILE)
}

struct MemoryLocation {
    path: PathBuf,
    exists: bool,
    canonical: Option<PathBuf>,
}

fn unsafe_path_issue(message: impl Into<String>) -> MemoryIssue {
    MemoryIssue::error("memory_unsafe_path", message, None)
}

fn inspect_location(project_file: &Path) -> Result<MemoryLocation, (PathBuf, MemoryIssue)> {
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let path = project_dir.join(MEMORY_DIR).join(MEMORY_FILE);
    let project_dir_canon = std::fs::canonicalize(project_dir).map_err(|error| {
        (
            path.clone(),
            MemoryIssue::error(
                "memory_unreadable",
                format!("resolve project directory for project memory: {error}"),
                None,
            ),
        )
    })?;
    let ninocut_dir = project_dir.join(MEMORY_DIR);
    let metadata = match std::fs::symlink_metadata(&ninocut_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MemoryLocation {
                path,
                exists: false,
                canonical: None,
            });
        }
        Err(error) => {
            return Err((
                path,
                MemoryIssue::error(
                    "memory_unreadable",
                    format!(
                        "inspect project memory directory {}: {error}",
                        ninocut_dir.display()
                    ),
                    None,
                ),
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory directory {} is a symlink; symlinks are rejected",
                ninocut_dir.display()
            )),
        ));
    }
    if !metadata.is_dir() {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory directory {} is not a directory",
                ninocut_dir.display()
            )),
        ));
    }
    let dir_canon = std::fs::canonicalize(&ninocut_dir).map_err(|error| {
        (
            path.clone(),
            MemoryIssue::error(
                "memory_unreadable",
                format!(
                    "resolve project memory directory {}: {error}",
                    ninocut_dir.display()
                ),
                None,
            ),
        )
    })?;
    if dir_canon == project_dir_canon
        || !crate::session::is_within(&project_dir_canon, &dir_canon)
    {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory directory {} resolves outside the project directory; escapes are rejected",
                ninocut_dir.display()
            )),
        ));
    }
    let agent_path = ninocut_dir.join(MEMORY_FILE);
    let metadata = match std::fs::symlink_metadata(&agent_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(MemoryLocation {
                path,
                exists: false,
                canonical: None,
            });
        }
        Err(error) => {
            return Err((
                path,
                MemoryIssue::error(
                    "memory_unreadable",
                    format!(
                        "inspect project memory file {}: {error}",
                        agent_path.display()
                    ),
                    None,
                ),
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory file {} is a symlink; symlinks are rejected",
                agent_path.display()
            )),
        ));
    }
    if !metadata.is_file() {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory path {} is not a regular file",
                agent_path.display()
            )),
        ));
    }
    let agent_canon = std::fs::canonicalize(&agent_path).map_err(|error| {
        (
            path.clone(),
            MemoryIssue::error(
                "memory_unreadable",
                format!("resolve project memory file {}: {error}", agent_path.display()),
                None,
            ),
        )
    })?;
    if agent_canon == dir_canon || !crate::session::is_within(&dir_canon, &agent_canon) {
        return Err((
            path,
            unsafe_path_issue(format!(
                "project memory file {} resolves outside the project memory directory; escapes are rejected",
                agent_path.display()
            )),
        ));
    }
    Ok(MemoryLocation {
        path,
        exists: true,
        canonical: Some(agent_canon),
    })
}

enum BoundedReadError {
    TooLarge { size: u64 },
    Io(String),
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

pub(crate) fn load_for_project(project_file: &Path) -> MemoryFile {
    let location = match inspect_location(project_file) {
        Ok(location) => location,
        Err((path, issue)) => {
            return MemoryFile::Invalid {
                path,
                revision: None,
                size_bytes: None,
                issues: vec![issue],
                errors_truncated: false,
            };
        }
    };
    if !location.exists {
        return MemoryFile::Absent {
            path: location.path,
        };
    }
    let path_text = location.path.display().to_string();
    let canonical = match location.canonical {
        Some(canonical) => canonical,
        None => {
            return MemoryFile::Invalid {
                path: location.path,
                revision: None,
                size_bytes: None,
                issues: vec![unsafe_path_issue("project memory path could not be resolved")],
                errors_truncated: false,
            };
        }
    };
    let bytes = match read_bounded_bytes(&canonical, MAX_AGENT_MEMORY_BYTES) {
        Ok(bytes) => bytes,
        Err(BoundedReadError::TooLarge { size }) => {
            return MemoryFile::Invalid {
                path: location.path,
                revision: None,
                size_bytes: Some(size),
                issues: vec![MemoryIssue::error(
                    "memory_oversized",
                    format!(
                        "project memory {path_text} is larger than {MAX_AGENT_MEMORY_BYTES} bytes"
                    ),
                    None,
                )],
                errors_truncated: false,
            };
        }
        Err(BoundedReadError::Io(message)) => {
            return MemoryFile::Invalid {
                path: location.path,
                revision: None,
                size_bytes: None,
                issues: vec![MemoryIssue::error(
                    "memory_unreadable",
                    format!("project memory {path_text} could not be read: {message}"),
                    None,
                )],
                errors_truncated: false,
            };
        }
    };
    let revision = sha256_hex(&bytes);
    let size_bytes = bytes.len() as u64;
    let (memory, issues, errors_truncated) = validate_memory_bytes(&bytes);
    match memory {
        Some(memory) if issues.is_empty() && !errors_truncated => MemoryFile::Valid {
            path: location.path,
            revision,
            size_bytes,
            memory,
            raw_bytes: bytes,
        },
        _ => MemoryFile::Invalid {
            path: location.path,
            revision: Some(revision),
            size_bytes: Some(size_bytes),
            issues,
            errors_truncated,
        },
    }
}

/// Validate exact UTF-8 JSON memory bytes, returning the canonical typed
/// document only when every check passed. All issues are deterministic and
/// bounded to `MAX_MEMORY_ISSUES`.
pub(crate) fn validate_memory_bytes(bytes: &[u8]) -> (Option<AgentMemory>, Vec<MemoryIssue>, bool) {
    if bytes.len() as u64 > MAX_AGENT_MEMORY_BYTES {
        return (
            None,
            vec![MemoryIssue::error(
                "memory_oversized",
                format!("project memory is larger than {MAX_AGENT_MEMORY_BYTES} bytes"),
                None,
            )],
            false,
        );
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            return (
                None,
                vec![MemoryIssue::error(
                    "memory_invalid_utf8",
                    format!("project memory is not valid UTF-8: {error}"),
                    None,
                )],
                false,
            );
        }
    };
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            return (
                None,
                vec![MemoryIssue::error(
                    "memory_invalid_json",
                    format!("project memory is not valid JSON: {error}"),
                    None,
                )],
                false,
            );
        }
    };
    let Some(object) = value.as_object() else {
        return (
            None,
            vec![MemoryIssue::error(
                "memory_invalid_schema",
                format!(
                    "project memory root must be a JSON object, got {}",
                    value_type(&value)
                ),
                None,
            )],
            false,
        );
    };
    let mut issues = IssueCollector::default();
    let mut fields_ok = true;

    let schema_valid = match object.get("schema") {
        Some(Value::String(schema)) if schema == AGENT_MEMORY_SCHEMA => true,
        Some(Value::String(schema)) => {
            issues.push(MemoryIssue::error(
                "memory_invalid_schema",
                format!(
                    "unsupported project memory schema `{schema}`; expected `{AGENT_MEMORY_SCHEMA}`"
                ),
                Some("schema".to_owned()),
            ));
            false
        }
        Some(other) => {
            issues.push(MemoryIssue::error(
                "memory_invalid_schema",
                format!(
                    "project memory field `schema` must be the string `{AGENT_MEMORY_SCHEMA}`, got {}",
                    value_type(other)
                ),
                Some("schema".to_owned()),
            ));
            false
        }
        None => {
            issues.push(MemoryIssue::error(
                "memory_invalid_schema",
                format!("missing required project memory field `schema`; expected `{AGENT_MEMORY_SCHEMA}`"),
                Some("schema".to_owned()),
            ));
            false
        }
    };
    if !schema_valid {
        fields_ok = false;
    }

    let mut unknown: Vec<&String> = object
        .keys()
        .filter(|key| !ALLOWED_FIELDS.contains(&key.as_str()))
        .collect();
    unknown.sort();
    if !unknown.is_empty() {
        fields_ok = false;
        for key in unknown {
            issues.push(MemoryIssue::error(
                "memory_unknown_field",
                format!(
                    "unknown project memory field `{key}`; allowed fields are schema, style, target, resolution, fps, rules, preferred_plugins"
                ),
                Some(key.clone()),
            ));
        }
    }

    let style = match object.get("style") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) => match validate_text_field("style", text, MAX_MEMORY_STYLE_CHARS) {
                Ok(()) => Some(text.to_owned()),
                Err(message) => {
                    fields_ok = false;
                    issues.push(MemoryIssue::error(
                        "memory_invalid_field",
                        message,
                        Some("style".to_owned()),
                    ));
                    None
                }
            },
            None => {
                fields_ok = false;
                issues.push(MemoryIssue::error(
                    "memory_invalid_field",
                    format!(
                        "project memory field `style` must be a string, got {}",
                        value_type(value)
                    ),
                    Some("style".to_owned()),
                ));
                None
            }
        },
    };

    let target = match object.get("target") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) => match validate_text_field("target", text, MAX_MEMORY_TARGET_CHARS) {
                Ok(()) => Some(text.to_owned()),
                Err(message) => {
                    fields_ok = false;
                    issues.push(MemoryIssue::error(
                        "memory_invalid_field",
                        message,
                        Some("target".to_owned()),
                    ));
                    None
                }
            },
            None => {
                fields_ok = false;
                issues.push(MemoryIssue::error(
                    "memory_invalid_field",
                    format!(
                        "project memory field `target` must be a string, got {}",
                        value_type(value)
                    ),
                    Some("target".to_owned()),
                ));
                None
            }
        },
    };

    let resolution = match object.get("resolution") {
        None => None,
        Some(value) => {
            let parsed = parse_resolution(value, &mut issues);
            if parsed.is_none() {
                fields_ok = false;
            }
            parsed
        }
    };

    let fps = match object.get("fps") {
        None => None,
        Some(value) => {
            let parsed = parse_fps(value, &mut issues);
            if parsed.is_none() {
                fields_ok = false;
            }
            parsed
        }
    };

    let rules = match object.get("rules") {
        None => Vec::new(),
        Some(value) => match parse_rules(value, &mut issues) {
            Some(rules) => rules,
            None => {
                fields_ok = false;
                Vec::new()
            }
        },
    };

    let preferred_plugins = match object.get("preferred_plugins") {
        None => Vec::new(),
        Some(value) => match parse_preferred_plugins(value, &mut issues) {
            Some(plugins) => plugins,
            None => {
                fields_ok = false;
                Vec::new()
            }
        },
    };

    if fields_ok && issues.issues.is_empty() && !issues.truncated {
        (
            Some(AgentMemory {
                schema: AGENT_MEMORY_SCHEMA.to_owned(),
                style,
                target,
                resolution,
                fps,
                rules,
                preferred_plugins,
            }),
            issues.issues,
            false,
        )
    } else {
        (None, issues.issues, issues.truncated)
    }
}

#[derive(Default)]
struct IssueCollector {
    issues: Vec<MemoryIssue>,
    truncated: bool,
}

impl IssueCollector {
    fn push(&mut self, issue: MemoryIssue) {
        if self.issues.len() < MAX_MEMORY_ISSUES {
            self.issues.push(issue);
        } else {
            self.truncated = true;
        }
    }
}

fn validate_text_field(label: &str, value: &str, max_chars: usize) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!(
            "project memory field `{label}` must not be empty or whitespace-only"
        ));
    }
    let count = value.chars().count();
    if count > max_chars {
        return Err(format!(
            "project memory field `{label}` is longer than {max_chars} characters (got {count})"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "project memory field `{label}` must not contain control characters"
        ));
    }
    Ok(())
}

fn parse_resolution(value: &Value, issues: &mut IssueCollector) -> Option<Resolution> {
    let Some(object) = value.as_object() else {
        issues.push(MemoryIssue::error(
            "memory_invalid_resolution",
            format!(
                "project memory field `resolution` must be an object with integer width and height, got {}",
                value_type(value)
            ),
            Some("resolution".to_owned()),
        ));
        return None;
    };
    let mut ok = true;
    for key in object.keys() {
        if key != "width" && key != "height" {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_resolution",
                format!(
                    "unknown project memory field `resolution.{key}`; allowed fields are width and height"
                ),
                Some(format!("resolution.{key}")),
            ));
        }
    }
    let width = parse_resolution_dimension(object.get("width"), "width", issues, &mut ok);
    let height = parse_resolution_dimension(object.get("height"), "height", issues, &mut ok);
    if ok {
        match (width, height) {
            (Some(width), Some(height)) => Some(Resolution { width, height }),
            _ => None,
        }
    } else {
        None
    }
}

fn parse_resolution_dimension(
    value: Option<&Value>,
    name: &str,
    issues: &mut IssueCollector,
    ok: &mut bool,
) -> Option<u32> {
    let field = format!("resolution.{name}");
    let Some(value) = value else {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_resolution",
            format!("missing required project memory field `{field}`"),
            Some(field),
        ));
        return None;
    };
    let Some(number) = value.as_u64() else {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_resolution",
            format!(
                "project memory field `{field}` must be an integer between {MIN_MEMORY_RESOLUTION} and {MAX_MEMORY_RESOLUTION}, got {}",
                value_type(value)
            ),
            Some(field),
        ));
        return None;
    };
    if number < u64::from(MIN_MEMORY_RESOLUTION) || number > u64::from(MAX_MEMORY_RESOLUTION) {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_resolution",
            format!(
                "project memory field `{field}` must be between {MIN_MEMORY_RESOLUTION} and {MAX_MEMORY_RESOLUTION} (got {number})"
            ),
            Some(field),
        ));
        return None;
    }
    u32::try_from(number).ok()
}

fn parse_fps(value: &Value, issues: &mut IssueCollector) -> Option<FrameRate> {
    let Some(object) = value.as_object() else {
        issues.push(MemoryIssue::error(
            "memory_invalid_fps",
            format!(
                "project memory field `fps` must be an object with integer numerator and denominator, got {}",
                value_type(value)
            ),
            Some("fps".to_owned()),
        ));
        return None;
    };
    let mut ok = true;
    for key in object.keys() {
        if key != "numerator" && key != "denominator" {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_fps",
                format!(
                    "unknown project memory field `fps.{key}`; allowed fields are numerator and denominator"
                ),
                Some(format!("fps.{key}")),
            ));
        }
    }
    let numerator = parse_fps_part(object.get("numerator"), "numerator", issues, &mut ok);
    let denominator = parse_fps_part(object.get("denominator"), "denominator", issues, &mut ok);
    if !ok {
        return None;
    }
    match (numerator, denominator) {
        (Some(numerator), Some(denominator)) => match FrameRate::new(numerator, denominator) {
            Ok(rate) => Some(rate),
            Err(error) => {
                issues.push(MemoryIssue::error(
                    "memory_invalid_fps",
                    format!("project memory field `fps` is invalid: {error}"),
                    Some("fps".to_owned()),
                ));
                None
            }
        },
        _ => None,
    }
}

fn parse_fps_part(
    value: Option<&Value>,
    name: &str,
    issues: &mut IssueCollector,
    ok: &mut bool,
) -> Option<u32> {
    let field = format!("fps.{name}");
    let Some(value) = value else {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_fps",
            format!("missing required project memory field `{field}`"),
            Some(field),
        ));
        return None;
    };
    let Some(number) = value.as_u64() else {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_fps",
            format!(
                "project memory field `{field}` must be a positive 32-bit integer, got {}",
                value_type(value)
            ),
            Some(field),
        ));
        return None;
    };
    if number == 0 || number > u64::from(u32::MAX) {
        *ok = false;
        issues.push(MemoryIssue::error(
            "memory_invalid_fps",
            format!(
                "project memory field `{field}` must be between 1 and {} (got {number})",
                u32::MAX
            ),
            Some(field),
        ));
        return None;
    }
    u32::try_from(number).ok()
}

fn parse_rules(value: &Value, issues: &mut IssueCollector) -> Option<Vec<String>> {
    let Some(items) = value.as_array() else {
        issues.push(MemoryIssue::error(
            "memory_invalid_rule",
            format!(
                "project memory field `rules` must be an array of strings, got {}",
                value_type(value)
            ),
            Some("rules".to_owned()),
        ));
        return None;
    };
    if items.len() > MAX_MEMORY_RULES {
        issues.push(MemoryIssue::error(
            "memory_invalid_rule",
            format!(
                "project memory field `rules` has {} items; maximum is {MAX_MEMORY_RULES}",
                items.len()
            ),
            Some("rules".to_owned()),
        ));
        return None;
    }
    let mut ok = true;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut rules = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let field = format!("rules[{index}]");
        let Some(text) = item.as_str() else {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_rule",
                format!(
                    "project memory field `{field}` must be a string, got {}",
                    value_type(item)
                ),
                Some(field),
            ));
            continue;
        };
        if let Err(message) = validate_text_field(&field, text, MAX_MEMORY_RULE_CHARS) {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_rule",
                message,
                Some(field),
            ));
            continue;
        }
        if let Some(first) = seen.get(text) {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_rule",
                format!("project memory field `{field}` duplicates rules[{first}]"),
                Some(field),
            ));
            continue;
        }
        seen.insert(text.to_owned(), index);
        rules.push(text.to_owned());
    }
    if ok {
        Some(rules)
    } else {
        None
    }
}

fn parse_preferred_plugins(value: &Value, issues: &mut IssueCollector) -> Option<Vec<String>> {
    let Some(items) = value.as_array() else {
        issues.push(MemoryIssue::error(
            "memory_invalid_plugin",
            format!(
                "project memory field `preferred_plugins` must be an array of plugin id strings, got {}",
                value_type(value)
            ),
            Some("preferred_plugins".to_owned()),
        ));
        return None;
    };
    if items.len() > MAX_MEMORY_PREFERRED_PLUGINS {
        issues.push(MemoryIssue::error(
            "memory_invalid_plugin",
            format!(
                "project memory field `preferred_plugins` has {} items; maximum is {MAX_MEMORY_PREFERRED_PLUGINS}",
                items.len()
            ),
            Some("preferred_plugins".to_owned()),
        ));
        return None;
    }
    let mut ok = true;
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut plugins = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let field = format!("preferred_plugins[{index}]");
        let Some(text) = item.as_str() else {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_plugin",
                format!(
                    "project memory field `{field}` must be a string, got {}",
                    value_type(item)
                ),
                Some(field),
            ));
            continue;
        };
        if let Err(error) = NodeId::new(text.to_owned()) {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_plugin",
                format!(
                    "project memory field `{field}` must be a valid plugin id (ASCII letters, digits, `.`, `_`, `:`, `-`, max 128 bytes, no `..`): {error}"
                ),
                Some(field),
            ));
            continue;
        }
        if let Some(first) = seen.get(text) {
            ok = false;
            issues.push(MemoryIssue::error(
                "memory_invalid_plugin",
                format!("project memory field `{field}` duplicates preferred_plugins[{first}]"),
                Some(field),
            ));
            continue;
        }
        seen.insert(text.to_owned(), index);
        plugins.push(text.to_owned());
    }
    if ok {
        Some(plugins)
    } else {
        None
    }
}

fn canonical_bytes(memory: &AgentMemory) -> Result<Vec<u8>, ErrorInfo> {
    let mut text = serde_json::to_string_pretty(memory).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize project memory: {error}"),
        )
    })?;
    text.push('\n');
    let bytes = text.into_bytes();
    if bytes.len() as u64 > MAX_AGENT_MEMORY_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "canonical project memory is larger than {MAX_AGENT_MEMORY_BYTES} bytes"
            ),
        )
        .with_context("kind", "memory_oversized")
        .with_context("max_bytes", MAX_AGENT_MEMORY_BYTES.to_string()));
    }
    Ok(bytes)
}

fn issue_error(issue: &MemoryIssue, path: &Path) -> ErrorInfo {
    let code = match issue.code {
        "memory_unsafe_path" => ErrorCode::InvalidState,
        "memory_unreadable" => ErrorCode::Io,
        _ => ErrorCode::InvalidArgument,
    };
    let mut error = ErrorInfo::new(code, issue.message.clone())
        .with_context("kind", issue.code)
        .with_context("path", path.display().to_string());
    if let Some(field) = &issue.field {
        error = error.with_context("field", field.clone());
    }
    if issue.code == "memory_oversized" {
        error = error.with_context("max_bytes", MAX_AGENT_MEMORY_BYTES.to_string());
    }
    error
}

fn missing_memory_error(path: &Path, project_file: &Path) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::NotFound,
        format!(
            "project memory does not exist: {}; create it with `ninocut project memory set --file <FILE> --project {}`",
            path.display(),
            project_file.display()
        ),
    )
    .with_context("kind", "memory_not_found")
    .with_context("path", path.display().to_string())
}

pub(crate) fn limits_value() -> Value {
    json!({
        "max_memory_json_bytes": MAX_AGENT_MEMORY_BYTES,
        "max_style_chars": MAX_MEMORY_STYLE_CHARS,
        "max_target_chars": MAX_MEMORY_TARGET_CHARS,
        "max_rules": MAX_MEMORY_RULES,
        "max_rule_chars": MAX_MEMORY_RULE_CHARS,
        "max_preferred_plugins": MAX_MEMORY_PREFERRED_PLUGINS,
        "min_resolution_dimension": MIN_MEMORY_RESOLUTION,
        "max_resolution_dimension": MAX_MEMORY_RESOLUTION,
        "max_fps_numerator": u32::MAX,
        "max_fps_denominator": u32::MAX,
        "max_errors": MAX_MEMORY_ISSUES,
        "advisory": true,
        "note": "Per-project .ninocut/agent.json is advisory memory; rendering never enforces it. Symlinks and paths escaping the project folder are rejected."
    })
}

pub(crate) fn context_section(state: &MemoryFile) -> Value {
    let config = state
        .memory()
        .and_then(|memory| serde_json::to_value(memory).ok())
        .unwrap_or(Value::Null);
    let errors: Vec<Value> = state.issues().iter().map(MemoryIssue::to_json).collect();
    json!({
        "path": state.path().display().to_string(),
        "present": !state.is_absent(),
        "valid": state.is_valid(),
        "status": state.status(),
        "revision": state.revision(),
        "size_bytes": state.size_bytes(),
        "config": config,
        "errors": errors,
        "errors_truncated": state.errors_truncated(),
        "advisory": true,
        "note": "Advisory per-project agent memory; not enforced by rendering. Local project folder only; symlinks are rejected."
    })
}

pub(crate) fn diagnostic_entries(state: &MemoryFile) -> Vec<Value> {
    let path = state.path().display().to_string();
    state
        .issues()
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

fn read_memory_input_file(file: &Path, session_id: Option<&str>) -> Result<Vec<u8>, ErrorInfo> {
    let record = crate::active_session(session_id)?;
    let resolved = crate::session::ensure_within(&record.folder, file)?;
    let metadata = match std::fs::symlink_metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "project memory input file does not exist: {}",
                    resolved.display()
                ),
            )
            .with_context("kind", "memory_input_not_found")
            .with_context("path", resolved.display().to_string()));
        }
        Err(error) => {
            return Err(ErrorInfo::io("inspect project memory input file", error));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "project memory input file {} is a symlink; symlinks are rejected",
                resolved.display()
            ),
        )
        .with_context("kind", "memory_unsafe_path")
        .with_context("path", resolved.display().to_string()));
    }
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "project memory input path is not a regular file: {}",
                resolved.display()
            ),
        )
        .with_context("kind", "memory_invalid_input")
        .with_context("path", resolved.display().to_string()));
    }
    if metadata.len() > MAX_AGENT_MEMORY_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "project memory input file is larger than {MAX_AGENT_MEMORY_BYTES} bytes: {}",
                resolved.display()
            ),
        )
        .with_context("kind", "memory_oversized")
        .with_context("path", resolved.display().to_string())
        .with_context("max_bytes", MAX_AGENT_MEMORY_BYTES.to_string()));
    }
    let file_handle = std::fs::File::open(&resolved)
        .map_err(|error| ErrorInfo::io("open project memory input file", error))?;
    let mut limited = file_handle.take(MAX_AGENT_MEMORY_BYTES.saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io("read project memory input file", error))?;
    if bytes.len() as u64 > MAX_AGENT_MEMORY_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "project memory input file is larger than {MAX_AGENT_MEMORY_BYTES} bytes: {}",
                resolved.display()
            ),
        )
        .with_context("kind", "memory_oversized")
        .with_context("path", resolved.display().to_string())
        .with_context("max_bytes", MAX_AGENT_MEMORY_BYTES.to_string()));
    }
    Ok(bytes)
}

fn memory_payload(project_file: &Path, session_id: Option<&str>) -> Value {
    let mut payload = project_payload(project_file, session_id);
    payload["schema"] = json!(PROJECT_MEMORY_RESULT_SCHEMA);
    payload["advisory"] = json!(true);
    payload["note"] = json!(
        "Advisory per-project agent memory; rendering does not enforce it. Stored locally in the project folder; symlinks are rejected."
    );
    payload["limits"] = limits_value();
    payload
}

fn print_memory_human(payload: &Value) {
    println!(
        "project memory at {} (project {}, status={}, revision={}, size_bytes={})",
        payload["path"].as_str().unwrap_or("?"),
        payload["project"].as_str().unwrap_or("?"),
        payload["status"].as_str().unwrap_or("?"),
        payload["revision"].as_str().unwrap_or("?"),
        payload["size_bytes"]
    );
    let memory = &payload["memory"];
    if let Some(style) = memory["style"].as_str() {
        println!("  style: {style}");
    }
    if let Some(target) = memory["target"].as_str() {
        println!("  target: {target}");
    }
    if let Some(resolution) = memory["resolution"].as_object() {
        println!(
            "  resolution: {}x{}",
            resolution.get("width").and_then(Value::as_u64).unwrap_or(0),
            resolution.get("height").and_then(Value::as_u64).unwrap_or(0)
        );
    }
    if let Some(fps) = memory["fps"].as_object() {
        println!(
            "  fps: {}/{}",
            fps.get("numerator").and_then(Value::as_u64).unwrap_or(0),
            fps.get("denominator").and_then(Value::as_u64).unwrap_or(0)
        );
    }
    if let Some(rules) = memory["rules"].as_array() {
        println!("  rules: {}", rules.len());
        for rule in rules {
            if let Some(text) = rule.as_str() {
                println!("    - {text}");
            }
        }
    }
    if let Some(plugins) = memory["preferred_plugins"].as_array() {
        println!("  preferred_plugins: {}", plugins.len());
        for plugin in plugins {
            if let Some(text) = plugin.as_str() {
                println!("    - {text}");
            }
        }
    }
}

pub fn show(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let state = load_for_project(&project_file);
    if let Some(issue) = state.issues().first() {
        return Err(issue_error(issue, state.path()));
    }
    if state.is_absent() {
        return Err(missing_memory_error(state.path(), &project_file));
    }
    let Some(memory) = state.memory() else {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            "project memory state is missing a validated document",
        ));
    };
    let revision = state.revision().unwrap_or_default().to_owned();
    let size_bytes = state.size_bytes().unwrap_or(0);
    let mut payload = memory_payload(&project_file, session_id);
    payload["present"] = json!(true);
    payload["status"] = json!("valid");
    payload["path"] = json!(state.path().display().to_string());
    payload["revision"] = json!(revision);
    payload["size_bytes"] = json!(size_bytes);
    payload["memory"] = serde_json::to_value(memory).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize project memory: {error}"),
        )
    })?;
    if output.is_json() {
        output.success("project.memory.show", &payload)
    } else {
        print_memory_human(&payload);
        Ok(())
    }
}

pub fn set(
    file: PathBuf,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let input_bytes = read_memory_input_file(&file, session_id)?;
    let target_path = memory_path_for_project(&project_file);
    let (memory_opt, issues, _truncated) = validate_memory_bytes(&input_bytes);
    if let Some(issue) = issues.first() {
        return Err(issue_error(issue, &target_path));
    }
    let Some(memory) = memory_opt else {
        let issue = MemoryIssue::error(
            "memory_invalid_json",
            "project memory validation failed without diagnostics",
            None,
        );
        return Err(issue_error(&issue, &target_path));
    };
    let bytes = canonical_bytes(&memory)?;
    let revision = sha256_hex(&bytes);

    let location = match inspect_location(&project_file) {
        Ok(location) => location,
        Err((path, issue)) => return Err(issue_error(&issue, &path)),
    };
    let previous = if location.exists {
        let canonical = location.canonical.as_ref().ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                "project memory path could not be resolved",
            )
            .with_context("kind", "memory_unsafe_path")
            .with_context("path", location.path.display().to_string())
        })?;
        match read_bounded_bytes(canonical, MAX_AGENT_MEMORY_BYTES) {
            Ok(previous) => Some(previous),
            Err(BoundedReadError::TooLarge { .. }) => None,
            Err(BoundedReadError::Io(message)) => {
                return Err(ErrorInfo::new(
                    ErrorCode::Io,
                    format!(
                        "existing project memory {} could not be read: {message}",
                        location.path.display()
                    ),
                ));
            }
        }
    } else {
        None
    };
    let previous_revision = previous.as_ref().map(|bytes| sha256_hex(bytes));
    let created = !location.exists;
    let changed = previous.as_deref() != Some(bytes.as_slice());

    if changed {
        let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
        let ninocut_dir = project_dir.join(MEMORY_DIR);
        match std::fs::symlink_metadata(&ninocut_dir) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project memory directory {} is a symlink; symlinks are rejected",
                            ninocut_dir.display()
                        ),
                    )
                    .with_context("kind", "memory_unsafe_path")
                    .with_context("path", location.path.display().to_string()));
                }
                if !metadata.is_dir() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project memory directory {} is not a directory",
                            ninocut_dir.display()
                        ),
                    )
                    .with_context("kind", "memory_unsafe_path")
                    .with_context("path", location.path.display().to_string()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::create_dir(&ninocut_dir) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        let metadata = std::fs::symlink_metadata(&ninocut_dir).map_err(|error| {
                            ErrorInfo::io("inspect project memory directory", error)
                        })?;
                        if metadata.file_type().is_symlink() || !metadata.is_dir() {
                            return Err(ErrorInfo::new(
                                ErrorCode::InvalidState,
                                format!(
                                    "project memory directory {} is a symlink or not a directory; symlinks are rejected",
                                    ninocut_dir.display()
                                ),
                            )
                            .with_context("kind", "memory_unsafe_path")
                            .with_context("path", location.path.display().to_string()));
                        }
                    }
                    Err(error) => {
                        return Err(ErrorInfo::io("create project memory directory", error));
                    }
                }
            }
            Err(error) => {
                return Err(ErrorInfo::io("inspect project memory directory", error));
            }
        }
        let project_dir_canon = std::fs::canonicalize(project_dir)
            .map_err(|error| ErrorInfo::io("resolve project directory", error))?;
        let dir_canon = std::fs::canonicalize(&ninocut_dir)
            .map_err(|error| ErrorInfo::io("resolve project memory directory", error))?;
        if dir_canon == project_dir_canon
            || !crate::session::is_within(&project_dir_canon, &dir_canon)
        {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "project memory directory {} resolves outside the project directory; escapes are rejected",
                    ninocut_dir.display()
                ),
            )
            .with_context("kind", "memory_unsafe_path")
            .with_context("path", location.path.display().to_string()));
        }
        let target = ninocut_dir.join(MEMORY_FILE);
        match std::fs::symlink_metadata(&target) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project memory file {} is a symlink; symlinks are rejected",
                            target.display()
                        ),
                    )
                    .with_context("kind", "memory_unsafe_path")
                    .with_context("path", location.path.display().to_string()));
                }
                if !metadata.is_file() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project memory path {} is not a regular file",
                            target.display()
                        ),
                    )
                    .with_context("kind", "memory_unsafe_path")
                    .with_context("path", location.path.display().to_string()));
                }
                let target_canon = std::fs::canonicalize(&target)
                    .map_err(|error| ErrorInfo::io("resolve project memory file", error))?;
                if target_canon == dir_canon
                    || !crate::session::is_within(&dir_canon, &target_canon)
                {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project memory file {} resolves outside the project memory directory; escapes are rejected",
                            target.display()
                        ),
                    )
                    .with_context("kind", "memory_unsafe_path")
                    .with_context("path", location.path.display().to_string()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(ErrorInfo::io("inspect project memory file", error));
            }
        }
        crate::session::write_atomic_exact(&target, &bytes)
            .map_err(|error| ErrorInfo::io("write project memory", error))?;
        let written = std::fs::read(&target)
            .map_err(|error| ErrorInfo::io("verify project memory", error))?;
        if written != bytes {
            return Err(ErrorInfo::new(
                ErrorCode::Internal,
                format!(
                    "project memory write verification failed at {}",
                    target.display()
                ),
            ));
        }
    }

    let mut payload = memory_payload(&project_file, session_id);
    payload["present"] = json!(true);
    payload["status"] = json!("valid");
    payload["path"] = json!(location.path.display().to_string());
    payload["revision"] = json!(revision);
    payload["previous_revision"] = json!(previous_revision);
    payload["size_bytes"] = json!(bytes.len());
    payload["created"] = json!(created);
    payload["changed"] = json!(changed);
    payload["memory"] = serde_json::to_value(&memory).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize project memory: {error}"),
        )
    })?;
    if output.is_json() {
        output.success("project.memory.set", &payload)
    } else {
        println!(
            "project memory {} at {} (project {}, revision={}, size_bytes={}, changed={}, created={})",
            if changed { "saved" } else { "unchanged" },
            payload["path"].as_str().unwrap_or("?"),
            payload["project"].as_str().unwrap_or("?"),
            payload["revision"].as_str().unwrap_or("?"),
            payload["size_bytes"],
            payload["changed"],
            payload["created"]
        );
        Ok(())
    }
}

pub fn dispatch(
    command: ProjectMemoryCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        ProjectMemoryCommand::Show {
            project: project_arg,
        } => show(project_arg, session_id, output),
        ProjectMemoryCommand::Set {
            file,
            project: project_arg,
        } => set(file, project_arg, session_id, output),
    }
}
