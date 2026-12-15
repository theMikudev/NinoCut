//! Typed errors for the embedded JavaScript runtime.

use std::fmt;

use serde::Serialize;

/// Machine-readable error class for [`JsError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JsErrorCode {
    /// The runtime configuration is invalid.
    InvalidConfig,
    /// The script could not be parsed.
    ParseError,
    /// The script or a callback threw an uncaught exception.
    ExecutionError,
    /// A resource budget was exhausted.
    BudgetExceeded,
    /// The host rejected an operation.
    HostError,
    /// The JavaScript bridge produced or received malformed data.
    ProtocolError,
    /// The runtime itself failed to initialize or pump.
    Internal,
}

impl JsErrorCode {
    /// Stable snake_case name used in machine-readable output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidConfig => "invalid_config",
            Self::ParseError => "parse_error",
            Self::ExecutionError => "execution_error",
            Self::BudgetExceeded => "budget_exceeded",
            Self::HostError => "host_error",
            Self::ProtocolError => "protocol_error",
            Self::Internal => "internal",
        }
    }
}

/// Resource guarded by a deterministic budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetResource {
    /// Maximum bytes of script source.
    SourceBytes,
    /// Maximum loop iterations inside one Boa call frame.
    LoopIterations,
    /// Maximum nested calls.
    RecursionDepth,
    /// Maximum Boa value stack length.
    StackEntries,
    /// Maximum queued host operations per script or callback.
    Operations,
    /// Maximum captured console entries per script or callback.
    ConsoleEntries,
    /// Maximum captured console message size.
    ConsoleMessageBytes,
    /// Maximum size of element text.
    TextBytes,
    /// Maximum size of an attribute or inline-style value.
    AttributeBytes,
    /// Maximum number of elements in the host snapshot.
    Nodes,
    /// Maximum number of scheduled timers.
    Timers,
    /// Maximum number of pending animation-frame callbacks.
    AnimationFrames,
    /// Maximum number of queued events.
    Events,
    /// Maximum number of promise jobs run by one turn.
    Jobs,
    /// Maximum number of callbacks fired by one pump.
    Callbacks,
    /// Maximum serialized host-operation payload size.
    HostOutputBytes,
    /// Maximum serialized result size.
    ResultBytes,
    /// Optional host-side wall-clock guard. Not deterministic preemption.
    WallTime,
}

impl BudgetResource {
    /// Stable snake_case name used in machine-readable output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceBytes => "source_bytes",
            Self::LoopIterations => "loop_iterations",
            Self::RecursionDepth => "recursion_depth",
            Self::StackEntries => "stack_entries",
            Self::Operations => "operations",
            Self::ConsoleEntries => "console_entries",
            Self::ConsoleMessageBytes => "console_message_bytes",
            Self::TextBytes => "text_bytes",
            Self::AttributeBytes => "attribute_bytes",
            Self::Nodes => "nodes",
            Self::Timers => "timers",
            Self::AnimationFrames => "animation_frames",
            Self::Events => "events",
            Self::Jobs => "jobs",
            Self::Callbacks => "callbacks",
            Self::HostOutputBytes => "host_output_bytes",
            Self::ResultBytes => "result_bytes",
            Self::WallTime => "wall_time",
        }
    }
}

/// Failure returned by the JavaScript runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsError {
    /// The supplied configuration cannot be used.
    InvalidConfig(String),
    /// The script failed to parse.
    ParseError(String),
    /// An uncaught JavaScript exception occurred.
    ExecutionError(String),
    /// A deterministic resource budget was exhausted.
    BudgetExceeded {
        /// The exhausted resource.
        resource: BudgetResource,
        /// The configured limit, where a numeric limit applies.
        limit: u64,
    },
    /// The host rejected a DOM or scene operation.
    Host(HostError),
    /// The internal bridge or an operation payload was malformed.
    ProtocolError(String),
    /// The runtime failed to initialize or call its own bridge.
    Internal(String),
}

impl JsError {
    /// Stable machine-readable error class.
    #[must_use]
    pub const fn code(&self) -> JsErrorCode {
        match self {
            Self::InvalidConfig(_) => JsErrorCode::InvalidConfig,
            Self::ParseError(_) => JsErrorCode::ParseError,
            Self::ExecutionError(_) => JsErrorCode::ExecutionError,
            Self::BudgetExceeded { .. } => JsErrorCode::BudgetExceeded,
            Self::Host(_) => JsErrorCode::HostError,
            Self::ProtocolError(_) => JsErrorCode::ProtocolError,
            Self::Internal(_) => JsErrorCode::Internal,
        }
    }

    /// Human-readable message.
    #[must_use]
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// The exhausted resource, when this is a budget error.
    #[must_use]
    pub const fn budget_resource(&self) -> Option<BudgetResource> {
        match self {
            Self::BudgetExceeded { resource, .. } => Some(*resource),
            _ => None,
        }
    }

    pub(crate) fn budget(resource: BudgetResource, limit: usize) -> Self {
        Self::BudgetExceeded {
            resource,
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
        }
    }

    pub(crate) fn budget_u64(resource: BudgetResource, limit: u64) -> Self {
        Self::BudgetExceeded { resource, limit }
    }
}

impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid JavaScript runtime config: {message}"),
            Self::ParseError(message) => write!(f, "JavaScript parse error: {message}"),
            Self::ExecutionError(message) => write!(f, "JavaScript execution error: {message}"),
            Self::BudgetExceeded { resource, limit } => {
                write!(f, "JavaScript budget exceeded: {} (limit {limit})", resource.as_str())
            }
            Self::Host(error) => write!(f, "JavaScript host rejected an operation: {error}"),
            Self::ProtocolError(message) => write!(f, "JavaScript bridge protocol error: {message}"),
            Self::Internal(message) => write!(f, "JavaScript runtime internal error: {message}"),
        }
    }
}

impl std::error::Error for JsError {}

impl From<HostError> for JsError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

/// Machine-readable host rejection class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostErrorCode {
    /// The node ID is not present in the host.
    InvalidNode,
    /// An attribute, style, or class name is not valid.
    InvalidName,
    /// A value is not acceptable to the host.
    InvalidValue,
    /// The host snapshot is inconsistent.
    InvalidSnapshot,
    /// The operation is not supported by this host.
    Unsupported,
    /// The host failed internally.
    Internal,
}

impl HostErrorCode {
    /// Stable snake_case name used in machine-readable output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidNode => "invalid_node",
            Self::InvalidName => "invalid_name",
            Self::InvalidValue => "invalid_value",
            Self::InvalidSnapshot => "invalid_snapshot",
            Self::Unsupported => "unsupported",
            Self::Internal => "internal",
        }
    }
}

/// Error returned by a [`crate::JsHost`] implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostError {
    /// Stable error class.
    pub code: HostErrorCode,
    /// Human-readable message.
    pub message: String,
}

impl HostError {
    /// Build a host error.
    #[must_use]
    pub fn new(code: HostErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The node was not found.
    #[must_use]
    pub fn invalid_node(id: &crate::NodeId) -> Self {
        Self::new(
            HostErrorCode::InvalidNode,
            format!("element `{id}` does not exist in the host document"),
        )
    }

    /// A name failed validation.
    #[must_use]
    pub fn invalid_name(what: &str, name: &str) -> Self {
        Self::new(
            HostErrorCode::InvalidName,
            format!("invalid {what} name `{name}`"),
        )
    }

    /// The host snapshot is inconsistent.
    #[must_use]
    pub fn invalid_snapshot(message: impl Into<String>) -> Self {
        Self::new(HostErrorCode::InvalidSnapshot, message)
    }

    /// The host does not support this operation.
    #[must_use]
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(HostErrorCode::Unsupported, message)
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for HostError {}