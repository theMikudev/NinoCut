//! M37 P0 Agent Workflow Engine: strict ninocut.workflow/v1 validation,
//! allowlisted direct NinoCut CLI step execution (no shell), deterministic
//! ordering/retries, atomic checkpoints, status, and exact resume.
//! See docs/adr/0043-agent-workflow-engine.md.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};

use clap::Parser;
use ninocut_core::{ErrorCode, ErrorInfo};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::cli::{Cli, WorkflowCommand};
use crate::output::Output;

/// Workflow definition schema id.
pub(crate) const WORKFLOW_SCHEMA: &str = "ninocut.workflow/v1";
/// Workflow checkpoint schema id.
pub(crate) const WORKFLOW_CHECKPOINT_SCHEMA: &str = "ninocut.workflow.checkpoint/v1";
/// Validation payload schema id.
pub(crate) const WORKFLOW_VALIDATION_SCHEMA: &str = "ninocut.workflow.validation/v1";
/// Run list payload schema id.
pub(crate) const WORKFLOW_RUNS_SCHEMA: &str = "ninocut.workflow.runs/v1";

pub(crate) const MAX_WORKFLOW_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_STEPS: usize = 64;
pub(crate) const MAX_ARGS: usize = 32;
pub(crate) const MAX_ARG_BYTES: usize = 1024;
pub(crate) const MAX_COMMAND_BYTES: usize = 4096;
pub(crate) const MAX_WORKFLOW_ID_CHARS: usize = 48;
pub(crate) const MAX_STEP_ID_CHARS: usize = 64;
pub(crate) const MAX_RUN_ID_CHARS: usize = 64;
pub(crate) const MAX_NAME_CHARS: usize = 128;
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 512;
pub(crate) const MAX_DEPENDS: usize = 64;
pub(crate) const MAX_ATTEMPTS: u32 = 5;
pub(crate) const MAX_ERROR_MESSAGE_BYTES: usize = 1024;
pub(crate) const MAX_CAPTURED_OUTPUT_BYTES: usize = 4096;
pub(crate) const MAX_CHILD_STDOUT_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_CHILD_STDERR_BYTES: usize = 64 * 1024;
pub(crate) const MAX_CHECKPOINT_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_CHECKPOINT_FILES: usize = 128;
pub(crate) const MAX_CHECKPOINT_LIST_BYTES: u64 = 16 * 1024 * 1024;

const PLACEHOLDER_SESSION: &str = "__workflow_session__";
const PLACEHOLDER_PROJECT: &str = "__workflow_project__";
const WORKFLOW_DIR: &str = ".ninocut";
const WORKFLOWS_SUBDIR: &str = "workflows";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectBinding {
    Flag,
    RenderStartPositional,
    None,
}

impl ProjectBinding {
    fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::RenderStartPositional => "render_start_positional",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct AllowedOperation {
    path: &'static str,
    binding: ProjectBinding,
    mutating: bool,
}

const ALLOWED_OPERATIONS: &[AllowedOperation] = &[
    AllowedOperation { path: "project.validate", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "project.context", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "project.info", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "project.doctor", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "project.patch.apply", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.list", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "node.show", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "node.bounds", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "node.tree", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "node.query", binding: ProjectBinding::Flag, mutating: false },
    AllowedOperation { path: "node.create", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.update", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.delete", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.duplicate", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.reparent", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "node.reorder", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "render.start", binding: ProjectBinding::RenderStartPositional, mutating: true },
    AllowedOperation { path: "capture", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "inspect", binding: ProjectBinding::Flag, mutating: true },
    AllowedOperation { path: "audio.synth", binding: ProjectBinding::None, mutating: true },
    AllowedOperation { path: "audio.analyze", binding: ProjectBinding::None, mutating: false },
    AllowedOperation { path: "audio.compose", binding: ProjectBinding::None, mutating: true },
    AllowedOperation { path: "audio.master", binding: ProjectBinding::None, mutating: true },
];

fn allowed_operation(path: &str) -> Option<&'static AllowedOperation> {
    ALLOWED_OPERATIONS.iter().find(|operation| operation.path == path)
}

fn allowed_operation_paths() -> String {
    ALLOWED_OPERATIONS
        .iter()
        .map(|operation| operation.path)
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkflowLimits {
    max_workflow_bytes: u64,
    max_steps: u64,
    max_args: u64,
    max_arg_bytes: u64,
    max_command_bytes: u64,
    max_attempts: u64,
    max_captured_output_bytes: u64,
    max_child_stdout_bytes: u64,
    max_child_stderr_bytes: u64,
    max_checkpoint_bytes: u64,
    max_error_message_bytes: u64,
    max_checkpoint_files: u64,
    max_checkpoint_list_bytes: u64,
}

impl WorkflowLimits {
    fn current() -> Self {
        Self {
            max_workflow_bytes: MAX_WORKFLOW_BYTES,
            max_steps: MAX_STEPS as u64,
            max_args: MAX_ARGS as u64,
            max_arg_bytes: MAX_ARG_BYTES as u64,
            max_command_bytes: MAX_COMMAND_BYTES as u64,
            max_attempts: u64::from(MAX_ATTEMPTS),
            max_captured_output_bytes: MAX_CAPTURED_OUTPUT_BYTES as u64,
            max_child_stdout_bytes: MAX_CHILD_STDOUT_BYTES as u64,
            max_child_stderr_bytes: MAX_CHILD_STDERR_BYTES as u64,
            max_checkpoint_bytes: MAX_CHECKPOINT_BYTES,
            max_error_message_bytes: MAX_ERROR_MESSAGE_BYTES as u64,
            max_checkpoint_files: MAX_CHECKPOINT_FILES as u64,
            max_checkpoint_list_bytes: MAX_CHECKPOINT_LIST_BYTES,
        }
    }
}

#[derive(Debug, Clone)]
struct WorkflowStepDef {
    id: String,
    command: Vec<String>,
    depends_on: Vec<String>,
    max_attempts: u32,
    capture_output: bool,
    operation_path: &'static str,
    binding: ProjectBinding,
    mutating: bool,
}

#[derive(Debug, Clone)]
struct WorkflowDefinition {
    id: String,
    name: String,
    description: Option<String>,
    steps: Vec<WorkflowStepDef>,
    order: Vec<usize>,
}

#[derive(Debug, Clone)]
struct LoadedWorkflow {
    definition: WorkflowDefinition,
    hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RunStatus {
    Running,
    Failed,
    Succeeded,
}

impl RunStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Succeeded => "succeeded",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StepStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
}

impl StepStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepError {
    code: String,
    message: String,
    message_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptError {
    attempt: u32,
    exit_code: Option<i32>,
    code: String,
    message: String,
    message_truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputSummary {
    stdout_bytes: u64,
    stderr_bytes: u64,
    stdout_truncated: bool,
    stderr_truncated: bool,
    capture_requested: bool,
    envelope: Option<Value>,
    envelope_bytes: Option<u64>,
    envelope_truncated: bool,
    max_envelope_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointStep {
    id: String,
    command: Vec<String>,
    depends_on: Vec<String>,
    capture_output: bool,
    max_attempts: u32,
    status: StepStatus,
    attempts: u32,
    exit_code: Option<i32>,
    error: Option<StepError>,
    attempt_errors: Vec<AttemptError>,
    output: Option<OutputSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkflowCheckpoint {
    schema: String,
    run_id: String,
    workflow_id: String,
    workflow_name: String,
    workflow_schema: String,
    workflow_hash: String,
    workflow_path: String,
    project: String,
    status: RunStatus,
    resume_count: u32,
    steps: Vec<CheckpointStep>,
    limits: WorkflowLimits,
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

fn invalid(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
}

fn step_invalid(index: usize, id: Option<&str>, message: impl Into<String>) -> ErrorInfo {
    let id_part = id.map_or_else(String::new, |value| format!(" (id `{value}`)"));
    let mut error = ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("workflow.steps[{index}]{id_part}: {}", message.into()),
    )
    .with_context("step_index", index.to_string());
    if let Some(id) = id {
        error = error.with_context("step", id.to_string());
    }
    error
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let budget = max_bytes.saturating_sub(3);
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}...", &text[..end]), true)
}

fn validate_identifier(value: &str, label: &str, max_chars: usize) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{label} must not be empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{label} must be at most {max_chars} characters"));
    }
    if value.contains("..") {
        return Err(format!("{label} must not contain `..`"));
    }
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return Err(format!("{label} must start with an ASCII letter or digit")),
    }
    if !chars.all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
    }) {
        return Err(format!(
            "{label} may only contain A-Z, a-z, 0-9, dot, underscore, and hyphen"
        ));
    }
    Ok(())
}

fn validate_run_id(run_id: &str) -> Result<(), ErrorInfo> {
    validate_identifier(run_id, "run id", MAX_RUN_ID_CHARS)
        .map_err(|reason| invalid(format!("invalid workflow run id `{run_id}`: {reason}")))
}

fn reject_unknown_fields(
    object: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
    index: Option<usize>,
    step_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    let mut unknown: Vec<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect();
    unknown.sort_unstable();
    if let Some(key) = unknown.first() {
        let message = format!("unknown field `{key}`");
        return Err(match index {
            Some(index) => step_invalid(index, step_id, message),
            None => invalid(format!("workflow{context}: {message}")),
        });
    }
    Ok(())
}

fn validate_text_field(
    value: &str,
    label: &str,
    min_chars: usize,
    max_chars: usize,
    non_whitespace: bool,
) -> Result<(), String> {
    if value.trim().is_empty() && non_whitespace {
        return Err(format!("{label} must contain non-whitespace characters"));
    }
    let length = value.chars().count();
    if length < min_chars || length > max_chars {
        return Err(format!("{label} must be {min_chars}..={max_chars} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} must not contain control characters"));
    }
    Ok(())
}

fn is_reserved_step_token(token: &str) -> bool {
    token == "--"
        || token == "-h"
        || token == "--help"
        || token == "-V"
        || token == "--version"
        || token == "--json"
        || token.starts_with("--json=")
        || token == "--session-id"
        || token.starts_with("--session-id=")
        || token == "--project"
        || token.starts_with("--project=")
        || token == "--get-skills"
        || token == "--dir"
        || token.starts_with("--dir=")
}

fn step_clap_error(index: usize, step_id: &str, message: &str) -> ErrorInfo {
    let normalized = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let (message, _) = truncate_utf8_bytes(&normalized, 1024);
    step_invalid(index, Some(step_id), format!("invalid command argv: {message}"))
}

fn parse_cli_synthetic(index: usize, step_id: &str, args: &[String]) -> Result<Cli, ErrorInfo> {
    let mut full = Vec::with_capacity(args.len() + 5);
    full.push("ninocut".to_owned());
    full.extend(args.iter().cloned());
    full.push("--json".to_owned());
    full.push("--session-id".to_owned());
    full.push(PLACEHOLDER_SESSION.to_owned());
    Cli::try_parse_from(full).map_err(|error| step_clap_error(index, step_id, &error.to_string()))
}

fn validate_step_command(
    index: usize,
    step_id: &str,
    command: &[String],
) -> Result<&'static AllowedOperation, ErrorInfo> {
    for token in command {
        if is_reserved_step_token(token) {
            return Err(step_invalid(
                index,
                Some(step_id),
                format!(
                    "command must not include reserved flag `{token}` (the engine injects shared --session-id, --json, and project context)"
                ),
            ));
        }
    }
    let parsed = parse_cli_synthetic(index, step_id, command)?;
    let path = match parsed.command.as_ref() {
        Some(parsed_command) => parsed_command.path(),
        None => {
            return Err(step_invalid(
                index,
                Some(step_id),
                "command must invoke an allowlisted NinoCut subcommand",
            ));
        }
    };
    let operation = allowed_operation(path).ok_or_else(|| {
        step_invalid(
            index,
            Some(step_id),
            format!(
                "command `{path}` is not allowlisted in {WORKFLOW_SCHEMA}; allowed operations: {}",
                allowed_operation_paths()
            ),
        )
    })?;
    match operation.binding {
        ProjectBinding::Flag => {
            let mut synthetic = command.to_vec();
            synthetic.push("--project".to_owned());
            synthetic.push(PLACEHOLDER_PROJECT.to_owned());
            let reparsed = parse_cli_synthetic(index, step_id, &synthetic)?;
            let reparsed_path = reparsed
                .command
                .as_ref()
                .map(|parsed_command| parsed_command.path());
            if reparsed_path != Some(operation.path) {
                return Err(step_invalid(
                    index,
                    Some(step_id),
                    format!(
                        "command `{}` does not accept injected --project context",
                        operation.path
                    ),
                ));
            }
        }
        ProjectBinding::RenderStartPositional => {
            if command.len() < 2 || command[0] != "render" || command[1] != "start" {
                return Err(step_invalid(
                    index,
                    Some(step_id),
                    "render.start step argv must start with `render start`",
                ));
            }
            let mut synthetic = Vec::with_capacity(command.len() + 1);
            synthetic.push(command[0].clone());
            synthetic.push(command[1].clone());
            synthetic.push(PLACEHOLDER_PROJECT.to_owned());
            synthetic.extend(command[2..].iter().cloned());
            let reparsed = parse_cli_synthetic(index, step_id, &synthetic)?;
            let reparsed_path = reparsed
                .command
                .as_ref()
                .map(|parsed_command| parsed_command.path());
            if reparsed_path != Some(operation.path) {
                return Err(step_invalid(
                    index,
                    Some(step_id),
                    "render.start argv must not include a project positional (the engine injects the resolved project)",
                ));
            }
        }
        ProjectBinding::None => {}
    }
    Ok(operation)
}

fn parse_step_value(
    index: usize,
    value: &Value,
    seen: &mut BTreeMap<String, usize>,
) -> Result<WorkflowStepDef, ErrorInfo> {
    let Some(object) = value.as_object() else {
        return Err(step_invalid(index, None, "must be a JSON object"));
    };
    let raw_id = object.get("id").and_then(Value::as_str);
    reject_unknown_fields(
        object,
        &["id", "command", "depends_on", "retry", "capture_output"],
        "",
        Some(index),
        raw_id,
    )?;
    let id = match object.get("id") {
        Some(Value::String(id)) => id.clone(),
        Some(_) => return Err(step_invalid(index, None, "id must be a string")),
        None => return Err(step_invalid(index, None, "missing required field `id`")),
    };
    validate_identifier(&id, "step id", MAX_STEP_ID_CHARS)
        .map_err(|reason| step_invalid(index, Some(&id), reason))?;
    if let Some(previous) = seen.insert(id.clone(), index) {
        return Err(step_invalid(
            index,
            Some(&id),
            format!("duplicate step id `{id}` (first defined at index {previous})"),
        ));
    }

    let command = match object.get("command") {
        Some(Value::Array(items)) => {
            if items.is_empty() || items.len() > MAX_ARGS {
                return Err(step_invalid(
                    index,
                    Some(&id),
                    format!("command must contain 1..={MAX_ARGS} argv tokens"),
                ));
            }
            let mut total = 0usize;
            let mut tokens = Vec::with_capacity(items.len());
            for (arg_index, item) in items.iter().enumerate() {
                let Some(token) = item.as_str() else {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("command[{arg_index}] must be a string"),
                    ));
                };
                if token.is_empty() {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("command[{arg_index}] must not be empty"),
                    ));
                }
                if token.len() > MAX_ARG_BYTES {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("command[{arg_index}] exceeds {MAX_ARG_BYTES} bytes"),
                    ));
                }
                if token.contains('\u{0}') {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("command[{arg_index}] must not contain NUL"),
                    ));
                }
                total = total.saturating_add(token.len());
                tokens.push(token.to_owned());
            }
            if total > MAX_COMMAND_BYTES {
                return Err(step_invalid(
                    index,
                    Some(&id),
                    format!("command argv exceeds {MAX_COMMAND_BYTES} bytes"),
                ));
            }
            tokens
        }
        Some(_) => return Err(step_invalid(index, Some(&id), "command must be an array of strings")),
        None => return Err(step_invalid(index, Some(&id), "missing required field `command`")),
    };
    if command.first().is_some_and(|first| first.starts_with('-')) {
        return Err(step_invalid(
            index,
            Some(&id),
            "command must start with a NinoCut subcommand, not a flag",
        ));
    }
    let operation = validate_step_command(index, &id, &command)?;

    let depends_on = match object.get("depends_on") {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            if items.len() > MAX_DEPENDS {
                return Err(step_invalid(
                    index,
                    Some(&id),
                    format!("depends_on may contain at most {MAX_DEPENDS} entries"),
                ));
            }
            let mut deps = Vec::with_capacity(items.len());
            let mut unique = BTreeSet::new();
            for (dep_index, item) in items.iter().enumerate() {
                let Some(dep) = item.as_str() else {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("depends_on[{dep_index}] must be a string"),
                    ));
                };
                validate_identifier(dep, "dependency id", MAX_STEP_ID_CHARS).map_err(|reason| {
                    step_invalid(index, Some(&id), format!("depends_on[{dep_index}]: {reason}"))
                })?;
                if !unique.insert(dep.to_owned()) {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("duplicate dependency `{dep}`"),
                    ));
                }
                if dep == id {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        format!("step `{id}` cannot depend on itself"),
                    ));
                }
                deps.push(dep.to_owned());
            }
            deps
        }
        Some(_) => return Err(step_invalid(index, Some(&id), "depends_on must be an array")),
    };

    let max_attempts = match object.get("retry") {
        None => 1,
        Some(Value::Object(retry)) => {
            reject_unknown_fields(retry, &["max_attempts"], "", Some(index), Some(&id))?;
            match retry.get("max_attempts") {
                Some(Value::Number(number)) => match number.as_u64() {
                    Some(attempts) if (1..=u64::from(MAX_ATTEMPTS)).contains(&attempts) => {
                        attempts as u32
                    }
                    _ => {
                        return Err(step_invalid(
                            index,
                            Some(&id),
                            format!("retry.max_attempts must be an integer 1..={MAX_ATTEMPTS}"),
                        ));
                    }
                },
                Some(_) => {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        "retry.max_attempts must be an integer",
                    ));
                }
                None => {
                    return Err(step_invalid(
                        index,
                        Some(&id),
                        "retry requires max_attempts",
                    ));
                }
            }
        }
        Some(_) => return Err(step_invalid(index, Some(&id), "retry must be an object")),
    };

    let capture_output = match object.get("capture_output") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(step_invalid(
                index,
                Some(&id),
                "capture_output must be a boolean",
            ));
        }
    };

    Ok(WorkflowStepDef {
        id,
        command,
        depends_on,
        max_attempts,
        capture_output,
        operation_path: operation.path,
        binding: operation.binding,
        mutating: operation.mutating,
    })
}

fn compute_order(
    steps: &[WorkflowStepDef],
    index_by_id: &BTreeMap<String, usize>,
) -> Result<Vec<usize>, ErrorInfo> {
    let count = steps.len();
    let mut indegree = vec![0usize; count];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (index, step) in steps.iter().enumerate() {
        indegree[index] = step.depends_on.len();
        for dependency in &step.depends_on {
            if let Some(&dependency_index) = index_by_id.get(dependency) {
                dependents[dependency_index].push(index);
            }
        }
    }
    let mut ready: BTreeSet<usize> = (0..count).filter(|index| indegree[*index] == 0).collect();
    let mut order = Vec::with_capacity(count);
    while let Some(&index) = ready.iter().next() {
        ready.remove(&index);
        order.push(index);
        for &dependent in &dependents[index] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    if order.len() != count {
        let blocked: Vec<&str> = (0..count)
            .filter(|index| indegree[*index] > 0)
            .map(|index| steps[index].id.as_str())
            .collect();
        let list = blocked.join(", ");
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("workflow: dependency cycle detected involving steps: {list}"),
        )
        .with_context("kind", "dependency_cycle")
        .with_context("steps", list));
    }
    Ok(order)
}

fn parse_workflow_value(value: &Value) -> Result<WorkflowDefinition, ErrorInfo> {
    let Some(object) = value.as_object() else {
        return Err(invalid("workflow: document must be a JSON object"));
    };
    reject_unknown_fields(
        object,
        &["schema", "id", "name", "description", "steps"],
        "",
        None,
        None,
    )?;
    match object.get("schema") {
        Some(Value::String(schema)) if schema == WORKFLOW_SCHEMA => {}
        Some(_) => {
            return Err(invalid(format!(
                "workflow.schema: must be `{WORKFLOW_SCHEMA}`"
            )));
        }
        None => return Err(invalid("workflow.schema: missing required field")),
    }
    let id = match object.get("id") {
        Some(Value::String(id)) => id.clone(),
        Some(_) => return Err(invalid("workflow.id: must be a string")),
        None => return Err(invalid("workflow.id: missing required field")),
    };
    validate_identifier(&id, "workflow.id", MAX_WORKFLOW_ID_CHARS)
        .map_err(|reason| invalid(format!("workflow.id: {reason}")))?;
    let name = match object.get("name") {
        Some(Value::String(name)) => name.clone(),
        Some(_) => return Err(invalid("workflow.name: must be a string")),
        None => return Err(invalid("workflow.name: missing required field")),
    };
    validate_text_field(&name, "workflow.name", 1, MAX_NAME_CHARS, true)
        .map_err(invalid)?;
    let description = match object.get("description") {
        None => None,
        Some(Value::String(description)) => {
            validate_text_field(
                description,
                "workflow.description",
                1,
                MAX_DESCRIPTION_CHARS,
                false,
            )
            .map_err(invalid)?;
            Some(description.clone())
        }
        Some(_) => return Err(invalid("workflow.description: must be a string")),
    };
    let steps_values = match object.get("steps") {
        Some(Value::Array(items)) => items,
        Some(_) => return Err(invalid("workflow.steps: must be an array")),
        None => return Err(invalid("workflow.steps: missing required field")),
    };
    if steps_values.is_empty() || steps_values.len() > MAX_STEPS {
        return Err(invalid(format!(
            "workflow.steps: must contain 1..={MAX_STEPS} steps"
        )));
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut steps = Vec::with_capacity(steps_values.len());
    for (index, step_value) in steps_values.iter().enumerate() {
        let step = parse_step_value(index, step_value, &mut seen)?;
        steps.push(step);
    }
    for (index, step) in steps.iter().enumerate() {
        for dependency in &step.depends_on {
            if !seen.contains_key(dependency) {
                return Err(step_invalid(
                    index,
                    Some(&step.id),
                    format!("unknown dependency `{dependency}`"),
                ));
            }
        }
    }
    let order = compute_order(&steps, &seen)?;
    Ok(WorkflowDefinition {
        id,
        name,
        description,
        steps,
        order,
    })
}

fn load_workflow_bytes(bytes: &[u8], label: &str) -> Result<LoadedWorkflow, ErrorInfo> {
    if bytes.len() as u64 > MAX_WORKFLOW_BYTES {
        return Err(invalid(format!(
            "{label} is larger than {MAX_WORKFLOW_BYTES} bytes"
        )));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid(format!("{label} is not valid UTF-8")))?;
    let value: Value = serde_json::from_str(text)
        .map_err(|error| invalid(format!("{label} is not valid JSON: {error}")))?;
    let definition = parse_workflow_value(&value)?;
    if let Err(error) = ninocut_schemas::validate_document("workflow", &value) {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            format!("workflow schema validation mismatch: {error}"),
        ));
    }
    Ok(LoadedWorkflow {
        definition,
        hash: sha256_hex(bytes),
    })
}

fn read_file_bounded(path: &Path, label: &str, max_bytes: u64) -> Result<Vec<u8>, ErrorInfo> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("{label} file does not exist: {}", path.display()),
            )
        } else {
            ErrorInfo::io(&format!("read {label} metadata"), error)
        }
    })?;
    if !metadata.is_file() {
        return Err(invalid(format!(
            "{label} is not a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > max_bytes {
        return Err(invalid(format!(
            "{label} is larger than {max_bytes} bytes: {}",
            path.display()
        )));
    }
    let file = std::fs::File::open(path)
        .map_err(|error| ErrorInfo::io(&format!("open {label}"), error))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io(&format!("read {label}"), error))?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid(format!(
            "{label} is larger than {max_bytes} bytes: {}",
            path.display()
        )));
    }
    Ok(bytes)
}

fn load_workflow_file(path: &Path, label: &str) -> Result<LoadedWorkflow, ErrorInfo> {
    let bytes = read_file_bounded(path, label, MAX_WORKFLOW_BYTES)?;
    load_workflow_bytes(&bytes, label)
}

fn checkpoint_from_value(value: Value, label: &str) -> Result<WorkflowCheckpoint, ErrorInfo> {
    if let Err(error) = ninocut_schemas::validate_document("workflow-checkpoint", &value) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid workflow checkpoint {label}: {error}"),
        )
        .with_context("kind", "invalid_checkpoint"));
    }
    let checkpoint: WorkflowCheckpoint = serde_json::from_value(value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid workflow checkpoint {label}: {error}"),
        )
        .with_context("kind", "invalid_checkpoint")
    })?;
    let mut ids = BTreeSet::new();
    for step in &checkpoint.steps {
        if !ids.insert(step.id.clone()) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!("invalid workflow checkpoint {label}: duplicate step id `{}`", step.id),
            )
            .with_context("kind", "invalid_checkpoint"));
        }
        if step.attempts > step.max_attempts {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "invalid workflow checkpoint {label}: step `{}` attempts exceed max_attempts",
                    step.id
                ),
            )
            .with_context("kind", "invalid_checkpoint"));
        }
        if step.attempt_errors.len() as u32 > step.max_attempts {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "invalid workflow checkpoint {label}: step `{}` has too many attempt errors",
                    step.id
                ),
            )
            .with_context("kind", "invalid_checkpoint"));
        }
    }
    Ok(checkpoint)
}

fn initial_checkpoint(
    loaded: &LoadedWorkflow,
    run_id: &str,
    workflow_path: &str,
    project: &str,
) -> WorkflowCheckpoint {
    let steps = loaded
        .definition
        .steps
        .iter()
        .map(|step| CheckpointStep {
            id: step.id.clone(),
            command: step.command.clone(),
            depends_on: step.depends_on.clone(),
            capture_output: step.capture_output,
            max_attempts: step.max_attempts,
            status: StepStatus::Pending,
            attempts: 0,
            exit_code: None,
            error: None,
            attempt_errors: Vec::new(),
            output: None,
        })
        .collect();
    WorkflowCheckpoint {
        schema: WORKFLOW_CHECKPOINT_SCHEMA.to_owned(),
        run_id: run_id.to_owned(),
        workflow_id: loaded.definition.id.clone(),
        workflow_name: loaded.definition.name.clone(),
        workflow_schema: WORKFLOW_SCHEMA.to_owned(),
        workflow_hash: loaded.hash.clone(),
        workflow_path: workflow_path.to_owned(),
        project: project.to_owned(),
        status: RunStatus::Running,
        resume_count: 0,
        steps,
        limits: WorkflowLimits::current(),
    }
}

fn unsafe_workflow_path(message: impl Into<String>, path: &Path) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidState, message.into())
        .with_context("kind", "workflow_unsafe_path")
        .with_context("path", path.display().to_string())
}

fn ensure_real_directory_inside(
    root_canon: &Path,
    candidate: &Path,
    create: bool,
    label: &str,
) -> Result<Option<PathBuf>, ErrorInfo> {
    match std::fs::symlink_metadata(candidate) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(unsafe_workflow_path(
                    format!("{label} {} is a symlink; symlinks are rejected", candidate.display()),
                    candidate,
                ));
            }
            if !metadata.is_dir() {
                return Err(unsafe_workflow_path(
                    format!("{label} {} is not a directory", candidate.display()),
                    candidate,
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !create {
                return Ok(None);
            }
            match std::fs::create_dir(candidate) {
                Ok(()) => {}
                Err(create_error) if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(create_error) => {
                    return Err(ErrorInfo::io(
                        &format!("create {label}"),
                        create_error,
                    ));
                }
            }
            let metadata = std::fs::symlink_metadata(candidate).map_err(|error| {
                ErrorInfo::io(&format!("inspect {label}"), error)
            })?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(unsafe_workflow_path(
                    format!("{label} {} is not a real directory", candidate.display()),
                    candidate,
                ));
            }
        }
        Err(error) => {
            return Err(ErrorInfo::io(&format!("inspect {label}"), error));
        }
    }
    let canonical = std::fs::canonicalize(candidate)
        .map_err(|error| ErrorInfo::io(&format!("resolve {label}"), error))?;
    if canonical == root_canon || !crate::session::is_within(root_canon, &canonical) {
        return Err(unsafe_workflow_path(
            format!(
                "{label} {} resolves outside the project directory; escapes are rejected",
                candidate.display()
            ),
            candidate,
        ));
    }
    Ok(Some(canonical))
}

fn resolve_workflow_dir(project_file: &Path, create: bool) -> Result<Option<PathBuf>, ErrorInfo> {
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let project_dir_canon = std::fs::canonicalize(project_dir)
        .map_err(|error| ErrorInfo::io("resolve project directory", error))?;
    if !project_dir_canon.is_dir() {
        return Err(unsafe_workflow_path(
            format!("project directory {} is not a directory", project_dir.display()),
            project_dir,
        ));
    }
    let ninocut_path = project_dir_canon.join(WORKFLOW_DIR);
    let Some(ninocut_canon) = ensure_real_directory_inside(
        &project_dir_canon,
        &ninocut_path,
        create,
        ".ninocut directory",
    )? else {
        return Ok(None);
    };
    let workflows_path = ninocut_canon.join(WORKFLOWS_SUBDIR);
    ensure_real_directory_inside(
        &project_dir_canon,
        &workflows_path,
        create,
        "workflow directory",
    )
}

fn relative_to_folder(folder: &Path, path: &Path) -> Result<String, ErrorInfo> {
    let folder_canon = std::fs::canonicalize(folder)
        .map_err(|error| ErrorInfo::io("resolve session folder", error))?;
    let path_canon = std::fs::canonicalize(path)
        .map_err(|error| ErrorInfo::io("resolve contained path", error))?;
    let relative = path_canon.strip_prefix(&folder_canon).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "path {} is outside the session folder {}",
                path.display(),
                folder.display()
            ),
        )
    })?;
    let text = relative.to_str().ok_or_else(|| {
        invalid(format!(
            "relative path for {} is not valid UTF-8",
            path.display()
        ))
    })?;
    if text.is_empty() {
        return Err(invalid(format!(
            "path {} must not be the session folder itself",
            path.display()
        )));
    }
    Ok(text.to_owned())
}

fn resolve_relative_in_folder(folder: &Path, relative: &str, label: &str) -> Result<PathBuf, ErrorInfo> {
    if relative.is_empty() {
        return Err(invalid(format!("{label} must not be empty")));
    }
    let relative_path = Path::new(relative);
    if relative_path.is_absolute() {
        return Err(invalid(format!("{label} must be a relative path")));
    }
    for component in relative_path.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(invalid(format!(
                    "{label} must contain only normal relative path components"
                )));
            }
        }
    }
    crate::session::ensure_within(folder, &folder.join(relative_path))
}

fn existing_checkpoint_path(workflows_dir: &Path, run_id: &str) -> Result<PathBuf, ErrorInfo> {
    validate_run_id(run_id)?;
    let target = workflows_dir.join(format!("{run_id}.json"));
    let metadata = match std::fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!("workflow run `{run_id}` was not found"),
            )
            .with_context("kind", "run_not_found")
            .with_context("run_id", run_id));
        }
        Err(error) => return Err(ErrorInfo::io("inspect workflow checkpoint", error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(unsafe_workflow_path(
            format!("workflow checkpoint {} is a symlink; symlinks are rejected", target.display()),
            &target,
        ));
    }
    if !metadata.is_file() {
        return Err(unsafe_workflow_path(
            format!("workflow checkpoint {} is not a regular file", target.display()),
            &target,
        ));
    }
    let canonical = std::fs::canonicalize(&target)
        .map_err(|error| ErrorInfo::io("resolve workflow checkpoint", error))?;
    if canonical == workflows_dir || !crate::session::is_within(workflows_dir, &canonical) {
        return Err(unsafe_workflow_path(
            format!(
                "workflow checkpoint {} resolves outside the workflow directory; escapes are rejected",
                target.display()
            ),
            &target,
        ));
    }
    Ok(canonical)
}

fn writable_checkpoint_path(workflows_dir: &Path, run_id: &str) -> Result<PathBuf, ErrorInfo> {
    validate_run_id(run_id)?;
    let target = workflows_dir.join(format!("{run_id}.json"));
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(unsafe_workflow_path(
                    format!("workflow checkpoint {} is a symlink; symlinks are rejected", target.display()),
                    &target,
                ));
            }
            if !metadata.is_file() {
                return Err(unsafe_workflow_path(
                    format!("workflow checkpoint {} is not a regular file", target.display()),
                    &target,
                ));
            }
            let canonical = std::fs::canonicalize(&target)
                .map_err(|error| ErrorInfo::io("resolve workflow checkpoint", error))?;
            if canonical == workflows_dir || !crate::session::is_within(workflows_dir, &canonical) {
                return Err(unsafe_workflow_path(
                    format!(
                        "workflow checkpoint {} resolves outside the workflow directory; escapes are rejected",
                        target.display()
                    ),
                    &target,
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("inspect workflow checkpoint", error)),
    }
    Ok(target)
}

fn ensure_run_absent(workflows_dir: &Path, run_id: &str) -> Result<(), ErrorInfo> {
    validate_run_id(run_id)?;
    let target = workflows_dir.join(format!("{run_id}.json"));
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(unsafe_workflow_path(
                    format!("workflow checkpoint {} is a symlink; symlinks are rejected", target.display()),
                    &target,
                ));
            }
            Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "workflow run `{run_id}` already exists; choose a different --run-id or use `workflow resume {run_id}`"
                ),
            )
            .with_context("kind", "run_exists")
            .with_context("run_id", run_id))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ErrorInfo::io("inspect workflow checkpoint", error)),
    }
}

fn serialize_checkpoint(checkpoint: &WorkflowCheckpoint) -> Result<Vec<u8>, ErrorInfo> {
    let value = serde_json::to_value(checkpoint).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize workflow checkpoint: {error}"),
        )
    })?;
    if let Err(error) = ninocut_schemas::validate_document("workflow-checkpoint", &value) {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            format!("workflow checkpoint schema violation: {error}"),
        ));
    }
    let mut text = serde_json::to_string_pretty(&value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize workflow checkpoint: {error}"),
        )
    })?;
    text.push('\n');
    let bytes = text.into_bytes();
    if bytes.len() as u64 > MAX_CHECKPOINT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "workflow checkpoint would exceed {MAX_CHECKPOINT_BYTES} bytes; reduce capture_output or steps"
            ),
        )
        .with_context("kind", "checkpoint_too_large"));
    }
    Ok(bytes)
}

fn persist_checkpoint(project_file: &Path, checkpoint: &WorkflowCheckpoint) -> Result<(), ErrorInfo> {
    let bytes = serialize_checkpoint(checkpoint)?;
    let workflows_dir = resolve_workflow_dir(project_file, true)?.ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, "workflow directory is unavailable")
    })?;
    let target = writable_checkpoint_path(&workflows_dir, &checkpoint.run_id)?;
    crate::session::write_atomic_exact(&target, &bytes)
        .map_err(|error| ErrorInfo::io("write workflow checkpoint", error))?;
    let readback = std::fs::read(&target)
        .map_err(|error| ErrorInfo::io("verify workflow checkpoint", error))?;
    if readback != bytes {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "workflow checkpoint write verification failed at {}",
                target.display()
            ),
        ));
    }
    Ok(())
}

fn load_checkpoint_from_dir(
    workflows_dir: &Path,
    run_id: &str,
    expected_project: &str,
) -> Result<WorkflowCheckpoint, ErrorInfo> {
    let target = existing_checkpoint_path(workflows_dir, run_id)?;
    let bytes = read_file_bounded(&target, "workflow checkpoint", MAX_CHECKPOINT_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("workflow checkpoint {} is not valid UTF-8", target.display()),
        )
        .with_context("kind", "invalid_checkpoint")
    })?;
    let value: Value = serde_json::from_str(text).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("workflow checkpoint {} is not valid JSON: {error}", target.display()),
        )
        .with_context("kind", "invalid_checkpoint")
    })?;
    let checkpoint = checkpoint_from_value(value, &target.display().to_string())?;
    if checkpoint.run_id != run_id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "workflow checkpoint {} declares run_id `{}` but filename is `{run_id}.json`",
                target.display(),
                checkpoint.run_id
            ),
        )
        .with_context("kind", "invalid_checkpoint"));
    }
    if checkpoint.project != expected_project {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "workflow run `{run_id}` is bound to project `{}`, not `{expected_project}`",
                checkpoint.project
            ),
        )
        .with_context("kind", "checkpoint_project_mismatch")
        .with_context("run_id", run_id));
    }
    Ok(checkpoint)
}

fn load_checkpoint(
    project_file: &Path,
    folder: &Path,
    run_id: &str,
) -> Result<WorkflowCheckpoint, ErrorInfo> {
    validate_run_id(run_id)?;
    let expected_project = relative_to_folder(folder, project_file)?;
    let Some(workflows_dir) = resolve_workflow_dir(project_file, false)? else {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("workflow run `{run_id}` was not found"),
        )
        .with_context("kind", "run_not_found")
        .with_context("run_id", run_id));
    };
    load_checkpoint_from_dir(&workflows_dir, run_id, &expected_project)
}

fn effective_step_args(
    step: &WorkflowStepDef,
    project_file: &Path,
    session_id: &str,
) -> Result<Vec<String>, ErrorInfo> {
    let project_text = project_file.to_str().ok_or_else(|| {
        invalid(format!(
            "project file path is not valid UTF-8: {}",
            project_file.display()
        ))
    })?;
    let mut args = match step.binding {
        ProjectBinding::Flag => {
            let mut args = step.command.clone();
            args.push("--project".to_owned());
            args.push(project_text.to_owned());
            args
        }
        ProjectBinding::RenderStartPositional => {
            let mut args = Vec::with_capacity(step.command.len() + 1);
            args.push(step.command[0].clone());
            args.push(step.command[1].clone());
            args.push(project_text.to_owned());
            args.extend(step.command[2..].iter().cloned());
            args
        }
        ProjectBinding::None => step.command.clone(),
    };
    args.push("--session-id".to_owned());
    args.push(session_id.to_owned());
    args.push("--json".to_owned());
    Ok(args)
}

#[derive(Debug)]
struct CapturedStream {
    bytes: Vec<u8>,
    total_bytes: u64,
    truncated: bool,
}

impl CapturedStream {
    fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            total_bytes: 0,
            truncated: false,
        }
    }
}

fn read_bounded_drain<R: Read>(mut reader: R, max_bytes: usize) -> CapturedStream {
    let mut bytes = Vec::new();
    let mut total_bytes = 0u64;
    let mut truncated = false;
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                total_bytes = total_bytes.saturating_add(read as u64);
                if bytes.len() < max_bytes {
                    let take = (max_bytes - bytes.len()).min(read);
                    bytes.extend_from_slice(&buffer[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    CapturedStream {
        bytes,
        total_bytes,
        truncated,
    }
}

fn parse_cli_envelope(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let object = value.as_object()?;
    if object.get("schema").and_then(Value::as_str) != Some("ninocut.cli/v1") {
        return None;
    }
    Some(value)
}

fn error_from_envelope(value: &Value) -> Option<StepError> {
    if value.get("ok").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let error = value.get("error")?.as_object()?;
    let code = error.get("code")?.as_str()?;
    let message = error.get("message")?.as_str()?;
    if code.is_empty() {
        return None;
    }
    let (code, _) = truncate_utf8_bytes(code, 128);
    let (message, message_truncated) = truncate_utf8_bytes(message, MAX_ERROR_MESSAGE_BYTES);
    Some(StepError {
        code,
        message,
        message_truncated,
    })
}

fn output_summary(
    capture_requested: bool,
    stdout: &CapturedStream,
    stderr: &CapturedStream,
) -> OutputSummary {
    let mut envelope = None;
    let mut envelope_bytes = None;
    let mut envelope_truncated = false;
    if capture_requested {
        if stdout.truncated {
            envelope_truncated = true;
        } else if let Some(value) = parse_cli_envelope(&stdout.bytes) {
            if let Ok(compact) = serde_json::to_vec(&value) {
                envelope_bytes = Some(compact.len() as u64);
                if compact.len() <= MAX_CAPTURED_OUTPUT_BYTES {
                    envelope = Some(value);
                } else {
                    envelope_truncated = true;
                }
            }
        }
    }
    OutputSummary {
        stdout_bytes: stdout.total_bytes,
        stderr_bytes: stderr.total_bytes,
        stdout_truncated: stdout.truncated,
        stderr_truncated: stderr.truncated,
        capture_requested,
        envelope,
        envelope_bytes,
        envelope_truncated,
        max_envelope_bytes: MAX_CAPTURED_OUTPUT_BYTES as u64,
    }
}

struct AttemptOutcome {
    exit_code: Option<i32>,
    error: Option<StepError>,
    output: OutputSummary,
}

fn spawn_failure(message: impl Into<String>, capture_requested: bool) -> AttemptOutcome {
    let (message, message_truncated) = truncate_utf8_bytes(&message.into(), MAX_ERROR_MESSAGE_BYTES);
    let empty = CapturedStream::empty();
    AttemptOutcome {
        exit_code: None,
        error: Some(StepError {
            code: "step_spawn_failed".to_owned(),
            message,
            message_truncated,
        }),
        output: output_summary(capture_requested, &empty, &empty),
    }
}

fn execute_step_attempt(
    step: &WorkflowStepDef,
    effective_args: &[String],
    executable: &Path,
    working_directory: &Path,
) -> AttemptOutcome {
    let mut command = ProcessCommand::new(executable);
    command
        .args(effective_args)
        .current_dir(working_directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return spawn_failure(
                format!(
                    "failed to spawn current ninocut executable {}: {error}",
                    executable.display()
                ),
                step.capture_output,
            );
        }
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = stdout_pipe.map(|pipe| {
        std::thread::spawn(move || read_bounded_drain(pipe, MAX_CHILD_STDOUT_BYTES))
    });
    let stderr_handle = stderr_pipe.map(|pipe| {
        std::thread::spawn(move || read_bounded_drain(pipe, MAX_CHILD_STDERR_BYTES))
    });
    let wait_result = child.wait();
    let stdout = match stdout_handle {
        Some(handle) => match handle.join() {
            Ok(stream) => stream,
            Err(_) => CapturedStream {
                bytes: Vec::new(),
                total_bytes: 0,
                truncated: true,
            },
        },
        None => CapturedStream::empty(),
    };
    let stderr = match stderr_handle {
        Some(handle) => match handle.join() {
            Ok(stream) => stream,
            Err(_) => CapturedStream {
                bytes: Vec::new(),
                total_bytes: 0,
                truncated: true,
            },
        },
        None => CapturedStream::empty(),
    };
    let output = output_summary(step.capture_output, &stdout, &stderr);
    let status = match wait_result {
        Ok(status) => status,
        Err(error) => {
            let (message, message_truncated) = truncate_utf8_bytes(
                &format!("failed to wait for workflow step process: {error}"),
                MAX_ERROR_MESSAGE_BYTES,
            );
            return AttemptOutcome {
                exit_code: None,
                error: Some(StepError {
                    code: "step_wait_failed".to_owned(),
                    message,
                    message_truncated,
                }),
                output,
            };
        }
    };
    let exit_code = status.code();
    if status.success() {
        return AttemptOutcome {
            exit_code,
            error: None,
            output,
        };
    }
    let parsed_error = if stdout.truncated {
        None
    } else {
        parse_cli_envelope(&stdout.bytes).and_then(|value| error_from_envelope(&value))
    };
    let error = parsed_error.unwrap_or_else(|| {
        let stderr_text = String::from_utf8_lossy(&stderr.bytes);
        let stderr_trimmed = stderr_text.trim();
        let message = match (exit_code, stderr_trimmed.is_empty()) {
            (Some(code), true) => format!("step exited with status {code}"),
            (Some(code), false) => format!("step exited with status {code}: {stderr_trimmed}"),
            (None, true) => "step process terminated without an exit code".to_owned(),
            (None, false) => {
                format!("step process terminated without an exit code: {stderr_trimmed}")
            }
        };
        let (message, message_truncated) =
            truncate_utf8_bytes(&message, MAX_ERROR_MESSAGE_BYTES);
        StepError {
            code: "step_failed".to_owned(),
            message,
            message_truncated,
        }
    });
    AttemptOutcome {
        exit_code,
        error: Some(error),
        output,
    }
}

enum AttemptAction {
    Retry,
    NextStep,
    Failed,
}

fn execute_workflow(
    project_file: &Path,
    record: &crate::session::SessionRecord,
    loaded: &LoadedWorkflow,
    checkpoint: &mut WorkflowCheckpoint,
) -> Result<(), ErrorInfo> {
    let executable = std::env::current_exe().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("resolve current ninocut executable: {error}"),
        )
    })?;
    for &step_index in &loaded.definition.order {
        if checkpoint.steps[step_index].status == StepStatus::Succeeded {
            continue;
        }
        let step_def = &loaded.definition.steps[step_index];
        let effective_args = effective_step_args(step_def, project_file, &record.id)?;
        loop {
            let attempt = {
                let checkpoint_step = &mut checkpoint.steps[step_index];
                if checkpoint_step.attempts >= step_def.max_attempts {
                    return Err(ErrorInfo::new(
                        ErrorCode::Internal,
                        format!(
                            "workflow step `{}` exhausted attempts without a failure",
                            step_def.id
                        ),
                    ));
                }
                checkpoint_step.attempts += 1;
                checkpoint_step.status = StepStatus::Running;
                checkpoint_step.exit_code = None;
                checkpoint_step.error = None;
                checkpoint_step.output = None;
                checkpoint_step.attempts
            };
            checkpoint.status = RunStatus::Running;
            persist_checkpoint(project_file, checkpoint)?;
            let outcome = execute_step_attempt(
                step_def,
                &effective_args,
                &executable,
                &record.folder,
            );
            let AttemptOutcome {
                exit_code,
                error,
                output,
            } = outcome;
            let action = {
                let checkpoint_step = &mut checkpoint.steps[step_index];
                checkpoint_step.exit_code = exit_code;
                checkpoint_step.output = Some(output);
                match error {
                    Some(error) => {
                        checkpoint_step.attempt_errors.push(AttemptError {
                            attempt,
                            exit_code,
                            code: error.code.clone(),
                            message: error.message.clone(),
                            message_truncated: error.message_truncated,
                        });
                        if attempt >= step_def.max_attempts {
                            checkpoint_step.status = StepStatus::Failed;
                            checkpoint_step.error = Some(error);
                            checkpoint.status = RunStatus::Failed;
                            AttemptAction::Failed
                        } else {
                            checkpoint_step.status = StepStatus::Running;
                            checkpoint_step.error = Some(error);
                            AttemptAction::Retry
                        }
                    }
                    None => {
                        checkpoint_step.status = StepStatus::Succeeded;
                        checkpoint_step.error = None;
                        AttemptAction::NextStep
                    }
                }
            };
            persist_checkpoint(project_file, checkpoint)?;
            match action {
                AttemptAction::Retry => continue,
                AttemptAction::NextStep => break,
                AttemptAction::Failed => return Ok(()),
            }
        }
    }
    checkpoint.status = RunStatus::Succeeded;
    persist_checkpoint(project_file, checkpoint)?;
    Ok(())
}

fn validate_resume_integrity(
    run_id: &str,
    checkpoint: &WorkflowCheckpoint,
    loaded: &LoadedWorkflow,
) -> Result<(), ErrorInfo> {
    let mismatch = |message: String| {
        ErrorInfo::new(ErrorCode::InvalidState, message)
            .with_context("kind", "checkpoint_mismatch")
            .with_context("run_id", run_id)
    };
    if checkpoint.workflow_schema != WORKFLOW_SCHEMA {
        return Err(mismatch(format!(
            "workflow run `{run_id}` has unsupported workflow schema `{}`",
            checkpoint.workflow_schema
        )));
    }
    if checkpoint.workflow_id != loaded.definition.id
        || checkpoint.workflow_name != loaded.definition.name
    {
        return Err(mismatch(format!(
            "workflow run `{run_id}` checkpoint metadata does not match the workflow definition"
        )));
    }
    if checkpoint.steps.len() != loaded.definition.steps.len() {
        return Err(mismatch(format!(
            "workflow run `{run_id}` checkpoint has {} steps but definition has {}",
            checkpoint.steps.len(),
            loaded.definition.steps.len()
        )));
    }
    for (index, (checkpoint_step, definition_step)) in checkpoint
        .steps
        .iter()
        .zip(loaded.definition.steps.iter())
        .enumerate()
    {
        if checkpoint_step.id != definition_step.id
            || checkpoint_step.command != definition_step.command
            || checkpoint_step.depends_on != definition_step.depends_on
            || checkpoint_step.capture_output != definition_step.capture_output
            || checkpoint_step.max_attempts != definition_step.max_attempts
        {
            return Err(mismatch(format!(
                "workflow run `{run_id}` checkpoint step[{index}] does not match the workflow definition"
            ))
            .with_context("step", definition_step.id.clone()));
        }
    }
    let by_id: BTreeMap<&str, &CheckpointStep> = checkpoint
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step))
        .collect();
    for step in &checkpoint.steps {
        if step.status == StepStatus::Succeeded {
            for dependency in &step.depends_on {
                let succeeded = by_id
                    .get(dependency.as_str())
                    .is_some_and(|dep| dep.status == StepStatus::Succeeded);
                if !succeeded {
                    return Err(mismatch(format!(
                        "workflow run `{run_id}` checkpoint step `{}` succeeded before dependency `{dependency}` succeeded",
                        step.id
                    )));
                }
            }
        }
        if step.attempt_errors.len() as u32 > step.attempts {
            return Err(mismatch(format!(
                "workflow run `{run_id}` checkpoint step `{}` has more errors than attempts",
                step.id
            )));
        }
    }
    match checkpoint.status {
        RunStatus::Succeeded => {
            if checkpoint.steps.iter().any(|step| step.status != StepStatus::Succeeded) {
                return Err(mismatch(format!(
                    "workflow run `{run_id}` is marked succeeded but not all steps succeeded"
                )));
            }
        }
        RunStatus::Failed => {
            if !checkpoint.steps.iter().any(|step| step.status == StepStatus::Failed) {
                return Err(mismatch(format!(
                    "workflow run `{run_id}` is marked failed but no step is failed"
                )));
            }
        }
        RunStatus::Running => {}
    }
    Ok(())
}

fn derived_run_id(workflow_id: &str, workflow_hash: &str) -> String {
    let prefix: String = workflow_hash.chars().take(12).collect();
    format!("{workflow_id}-{prefix}")
}

fn validation_payload(loaded: &LoadedWorkflow, path: &Path) -> Value {
    let definition = &loaded.definition;
    let order: Vec<&str> = definition
        .order
        .iter()
        .map(|&index| definition.steps[index].id.as_str())
        .collect();
    let steps: Vec<Value> = definition
        .steps
        .iter()
        .map(|step| {
            json!({
                "id": step.id,
                "command": step.command,
                "operation": step.operation_path,
                "mutating": step.mutating,
                "project_context": step.binding.as_str(),
                "depends_on": step.depends_on,
                "max_attempts": step.max_attempts,
                "capture_output": step.capture_output,
            })
        })
        .collect();
    let allowlist: Vec<Value> = ALLOWED_OPERATIONS
        .iter()
        .map(|operation| {
            json!({
                "operation": operation.path,
                "mutating": operation.mutating,
                "project_context": operation.binding.as_str(),
            })
        })
        .collect();
    json!({
        "schema": WORKFLOW_VALIDATION_SCHEMA,
        "valid": true,
        "workflow_id": definition.id,
        "name": definition.name,
        "description": definition.description,
        "workflow_schema": WORKFLOW_SCHEMA,
        "workflow_hash": loaded.hash,
        "path": path.display().to_string(),
        "step_count": definition.steps.len(),
        "order": order,
        "steps": steps,
        "allowlist": allowlist,
        "limits": WorkflowLimits::current(),
        "note": "Read-only validation. Steps run the current ninocut executable directly with explicit argv plus injected --session-id/--json and resolved project context; no shell, PATH lookup, arbitrary external programs, install/update/uninstall, or nested workflow commands.",
    })
}

fn checkpoint_summary_value(checkpoint: &WorkflowCheckpoint) -> Value {
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut pending = 0usize;
    let mut running = 0usize;
    for step in &checkpoint.steps {
        match step.status {
            StepStatus::Succeeded => succeeded += 1,
            StepStatus::Failed => failed += 1,
            StepStatus::Pending => pending += 1,
            StepStatus::Running => running += 1,
        }
    }
    json!({
        "run_id": checkpoint.run_id,
        "workflow_id": checkpoint.workflow_id,
        "workflow_name": checkpoint.workflow_name,
        "workflow_schema": checkpoint.workflow_schema,
        "workflow_hash": checkpoint.workflow_hash,
        "status": checkpoint.status,
        "resume_count": checkpoint.resume_count,
        "steps_total": checkpoint.steps.len(),
        "steps_succeeded": succeeded,
        "steps_failed": failed,
        "steps_pending": pending,
        "steps_running": running,
    })
}

fn list_runs(project_file: &Path, folder: &Path) -> Result<Value, ErrorInfo> {
    let expected_project = relative_to_folder(folder, project_file)?;
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let Some(workflows_dir) = resolve_workflow_dir(project_file, false)? else {
        return Ok(json!({
            "schema": WORKFLOW_RUNS_SCHEMA,
            "project": project_file.display().to_string(),
            "workflow_directory": project_dir.join(WORKFLOW_DIR).join(WORKFLOWS_SUBDIR).display().to_string(),
            "runs": [],
            "count": 0,
            "skipped": 0,
            "truncated": false,
            "limits": {
                "max_checkpoint_files": MAX_CHECKPOINT_FILES,
                "max_checkpoint_list_bytes": MAX_CHECKPOINT_LIST_BYTES,
                "max_checkpoint_bytes": MAX_CHECKPOINT_BYTES,
            },
        }));
    };
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let read_dir = std::fs::read_dir(&workflows_dir)
        .map_err(|error| ErrorInfo::io("scan workflow directory", error))?;
    for entry in read_dir {
        let entry = entry.map_err(|error| ErrorInfo::io("scan workflow directory entry", error))?;
        let name = entry.file_name();
        let Some(name_text) = name.to_str() else {
            continue;
        };
        let Some(stem) = name_text.strip_suffix(".json") else {
            continue;
        };
        entries.push((stem.to_owned(), entry.path()));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let mut runs: Vec<Value> = Vec::new();
    let mut skipped = 0u64;
    let mut truncated = false;
    let mut accumulated_bytes = 0u64;
    for (index, (stem, path)) in entries.iter().enumerate() {
        if index >= MAX_CHECKPOINT_FILES {
            truncated = true;
            break;
        }
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            skipped += 1;
            continue;
        }
        let length = metadata.len();
        if length > MAX_CHECKPOINT_BYTES {
            skipped += 1;
            continue;
        }
        if accumulated_bytes.saturating_add(length) > MAX_CHECKPOINT_LIST_BYTES {
            truncated = true;
            break;
        }
        accumulated_bytes = accumulated_bytes.saturating_add(length);
        match load_checkpoint_from_dir(&workflows_dir, stem, &expected_project) {
            Ok(checkpoint) => runs.push(checkpoint_summary_value(&checkpoint)),
            Err(_) => skipped += 1,
        }
    }
    Ok(json!({
        "schema": WORKFLOW_RUNS_SCHEMA,
        "project": project_file.display().to_string(),
        "workflow_directory": workflows_dir.display().to_string(),
        "runs": runs,
        "count": runs.len(),
        "skipped": skipped,
        "truncated": truncated,
        "limits": {
            "max_checkpoint_files": MAX_CHECKPOINT_FILES,
            "max_checkpoint_list_bytes": MAX_CHECKPOINT_LIST_BYTES,
            "max_checkpoint_bytes": MAX_CHECKPOINT_BYTES,
        },
    }))
}

fn print_checkpoint(checkpoint: &WorkflowCheckpoint) {
    let succeeded = checkpoint
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Succeeded)
        .count();
    println!(
        "workflow run {} status={} steps={}/{} resumes={} hash={}",
        checkpoint.run_id,
        checkpoint.status.as_str(),
        succeeded,
        checkpoint.steps.len(),
        checkpoint.resume_count,
        checkpoint.workflow_hash
    );
    for step in &checkpoint.steps {
        let exit = step
            .exit_code
            .map_or_else(|| "-".to_owned(), |code| code.to_string());
        let mut line = format!(
            "  [{}] {} attempts={}/{} exit={} command={}",
            step.status.as_str(),
            step.id,
            step.attempts,
            step.max_attempts,
            exit,
            step.command.join(" ")
        );
        if let Some(output) = &step.output {
            line.push_str(&format!(
                " stdout_bytes={} stderr_bytes={} capture={} captured={} truncated={}",
                output.stdout_bytes,
                output.stderr_bytes,
                output.capture_requested,
                output.envelope.is_some(),
                output.envelope_truncated || output.stdout_truncated || output.stderr_truncated
            ));
        }
        println!("{line}");
        if let Some(error) = &step.error {
            println!("    error [{}]: {}", error.code, error.message);
        }
    }
}

fn print_validation(loaded: &LoadedWorkflow, path: &Path) {
    let definition = &loaded.definition;
    let order: Vec<&str> = definition
        .order
        .iter()
        .map(|&index| definition.steps[index].id.as_str())
        .collect();
    println!(
        "workflow {} valid: {} step(s), hash {}, path {}",
        definition.id,
        definition.steps.len(),
        loaded.hash,
        path.display()
    );
    println!("order: {}", order.join(" -> "));
}

fn print_runs(payload: &Value) {
    let runs = payload["runs"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if runs.is_empty() {
        println!("no workflow runs");
        return;
    }
    for run in runs {
        println!(
            "{} status={} workflow={} steps={}/{} resumes={} hash={}",
            run["run_id"].as_str().unwrap_or("?"),
            run["status"].as_str().unwrap_or("?"),
            run["workflow_id"].as_str().unwrap_or("?"),
            run["steps_succeeded"].as_u64().unwrap_or(0),
            run["steps_total"].as_u64().unwrap_or(0),
            run["resume_count"].as_u64().unwrap_or(0),
            run["workflow_hash"].as_str().unwrap_or("?")
        );
    }
    if payload["truncated"].as_bool() == Some(true) {
        println!("(list truncated)");
    }
}

fn dispatch_validate(file: PathBuf, output: Output) -> Result<(), ErrorInfo> {
    let loaded = load_workflow_file(&file, "workflow")?;
    if output.is_json() {
        let payload = validation_payload(&loaded, &file);
        output.success("workflow.validate", &payload)
    } else {
        print_validation(&loaded, &file);
        Ok(())
    }
}

fn dispatch_run(
    file: PathBuf,
    run_id: Option<String>,
    project: Option<PathBuf>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let record = crate::active_session(session_id)?;
    let project_file = crate::resolve_project_path(project, session_id)?;
    let workflow_file = crate::session::ensure_within(&record.folder, &file)?;
    let loaded = load_workflow_file(&workflow_file, "workflow")?;
    let workflow_rel = relative_to_folder(&record.folder, &workflow_file)?;
    let project_rel = relative_to_folder(&record.folder, &project_file)?;
    let run_id = match run_id {
        Some(id) => {
            validate_run_id(&id)?;
            id
        }
        None => derived_run_id(&loaded.definition.id, &loaded.hash),
    };
    validate_run_id(&run_id)?;
    let workflows_dir = resolve_workflow_dir(&project_file, true)?.ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, "workflow directory is unavailable")
    })?;
    ensure_run_absent(&workflows_dir, &run_id)?;
    let mut checkpoint = initial_checkpoint(&loaded, &run_id, &workflow_rel, &project_rel);
    persist_checkpoint(&project_file, &checkpoint)?;
    execute_workflow(&project_file, &record, &loaded, &mut checkpoint)?;
    if output.is_json() {
        output.success("workflow.run", &checkpoint)
    } else {
        print_checkpoint(&checkpoint);
        Ok(())
    }
}

fn dispatch_status(
    run_id: Option<String>,
    project: Option<PathBuf>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let record = crate::active_session(session_id)?;
    let project_file = crate::resolve_project_path(project, session_id)?;
    match run_id {
        Some(run_id) => {
            validate_run_id(&run_id)?;
            let checkpoint = load_checkpoint(&project_file, &record.folder, &run_id)?;
            if output.is_json() {
                output.success("workflow.status", &checkpoint)
            } else {
                print_checkpoint(&checkpoint);
                Ok(())
            }
        }
        None => {
            let payload = list_runs(&project_file, &record.folder)?;
            if output.is_json() {
                output.success("workflow.status", &payload)
            } else {
                print_runs(&payload);
                Ok(())
            }
        }
    }
}

fn dispatch_resume(
    run_id: String,
    project: Option<PathBuf>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    validate_run_id(&run_id)?;
    let record = crate::active_session(session_id)?;
    let project_file = crate::resolve_project_path(project, session_id)?;
    let mut checkpoint = load_checkpoint(&project_file, &record.folder, &run_id)?;
    if checkpoint.status == RunStatus::Succeeded {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("workflow run `{run_id}` already succeeded; nothing to resume"),
        )
        .with_context("kind", "run_already_succeeded")
        .with_context("run_id", run_id));
    }
    let workflow_file = resolve_relative_in_folder(
        &record.folder,
        &checkpoint.workflow_path,
        "workflow_path",
    )?;
    let bytes = match read_file_bounded(&workflow_file, "workflow", MAX_WORKFLOW_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.code == ErrorCode::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "workflow definition for run `{run_id}` is missing: {}",
                    workflow_file.display()
                ),
            )
            .with_context("kind", "workflow_missing")
            .with_context("run_id", run_id));
        }
        Err(error) => return Err(error),
    };
    let actual_hash = sha256_hex(&bytes);
    if actual_hash != checkpoint.workflow_hash {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "workflow definition changed for run `{run_id}`: checkpoint hash {} does not match current hash {}",
                checkpoint.workflow_hash, actual_hash
            ),
        )
        .with_context("kind", "workflow_changed")
        .with_context("run_id", run_id)
        .with_context("expected_hash", checkpoint.workflow_hash.clone())
        .with_context("actual_hash", actual_hash));
    }
    let loaded = load_workflow_bytes(&bytes, "workflow")?;
    validate_resume_integrity(&run_id, &checkpoint, &loaded)?;
    checkpoint.resume_count = checkpoint.resume_count.checked_add(1).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("workflow run `{run_id}` resume count overflow"),
        )
        .with_context("kind", "resume_count_overflow")
        .with_context("run_id", run_id)
    })?;
    for step in &mut checkpoint.steps {
        if step.status != StepStatus::Succeeded {
            step.status = StepStatus::Pending;
            step.attempts = 0;
            step.exit_code = None;
            step.error = None;
            step.attempt_errors.clear();
            step.output = None;
        }
    }
    checkpoint.status = RunStatus::Running;
    persist_checkpoint(&project_file, &checkpoint)?;
    execute_workflow(&project_file, &record, &loaded, &mut checkpoint)?;
    if output.is_json() {
        output.success("workflow.resume", &checkpoint)
    } else {
        print_checkpoint(&checkpoint);
        Ok(())
    }
}

/// Dispatch `ninocut workflow ...` commands.
pub fn dispatch(
    command: WorkflowCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        WorkflowCommand::Validate { file } => dispatch_validate(file, output),
        WorkflowCommand::Run {
            file,
            run_id,
            project,
        } => dispatch_run(file, run_id, project, session_id, output),
        WorkflowCommand::Status { run_id, project } => {
            dispatch_status(run_id, project, session_id, output)
        }
        WorkflowCommand::Resume { run_id, project } => {
            dispatch_resume(run_id, project, session_id, output)
        }
    }
}




