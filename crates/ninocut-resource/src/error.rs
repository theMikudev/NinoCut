//! Typed failures for resource planning, configuration, and merging.

use std::fmt;

use crate::ids::{CacheEntryId, TaskId};

/// A limited hardware resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Cpu,
    Ram,
    Gpu,
}

impl fmt::Display for ResourceKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Cpu => "CPU",
            Self::Ram => "RAM",
            Self::Gpu => "GPU memory",
        })
    }
}

/// Failures returned by the governor, its configuration, or persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GovernorError {
    /// The configuration is structurally or numerically invalid.
    InvalidConfig(String),
    /// An injected resource snapshot is invalid.
    InvalidSnapshot(String),
    /// A task identifier or demand is invalid.
    InvalidTask(String),
    /// A cache identifier or cache entry is invalid.
    InvalidCacheEntry(String),
    /// The task is not currently admitted.
    UnknownTask(TaskId),
    /// The task is already admitted or queued.
    DuplicateTask(TaskId),
    /// A task requested a GPU that is not declared in the budget.
    UnknownDevice(u32),
    /// A cache entry is larger than the configured frame-cache limit.
    CacheEntryTooLarge { requested: u64, limit: u64 },
    /// The cache entry identifier is already registered.
    DuplicateCacheEntry(CacheEntryId),
    /// The cache entry identifier is not registered.
    UnknownCacheEntry(CacheEntryId),
    /// A fixed allocation cannot fit in the available capacity.
    InsufficientCapacity {
        resource: ResourceKind,
        requested: u64,
        available: u64,
    },
    /// JSON serialization or deserialization failed.
    Json(String),
    /// Reading or writing a local configuration file failed.
    Io(String),
}

impl fmt::Display for GovernorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(formatter, "invalid resource config: {message}"),
            Self::InvalidSnapshot(message) => write!(formatter, "invalid resource snapshot: {message}"),
            Self::InvalidTask(message) => write!(formatter, "invalid task demand: {message}"),
            Self::InvalidCacheEntry(message) => write!(formatter, "invalid cache entry: {message}"),
            Self::UnknownTask(task) => write!(formatter, "task `{task}` is not admitted"),
            Self::DuplicateTask(task) => write!(formatter, "task `{task}` is already admitted or queued"),
            Self::UnknownDevice(device) => write!(formatter, "GPU device {device} is not declared in the budget"),
            Self::CacheEntryTooLarge { requested, limit } => write!(
                formatter,
                "cache entry of {requested} bytes exceeds the {limit} byte frame-cache limit"
            ),
            Self::DuplicateCacheEntry(entry) => write!(formatter, "cache entry `{entry}` is already registered"),
            Self::UnknownCacheEntry(entry) => write!(formatter, "cache entry `{entry}` is not registered"),
            Self::InsufficientCapacity { resource, requested, available } => write!(
                formatter,
                "{resource} allocation of {requested} bytes cannot fit in {available} available bytes"
            ),
            Self::Json(message) => write!(formatter, "resource config JSON error: {message}"),
            Self::Io(message) => write!(formatter, "resource config I/O error: {message}"),
        }
    }
}

impl std::error::Error for GovernorError {}

/// Failures returned while building split plans or verifying merge manifests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitError {
    /// The end frame is before the start frame.
    InvalidRange { start: u64, end: u64 },
    /// The budget failed validation.
    InvalidBudget(String),
    /// The snapshot failed validation.
    InvalidSnapshot(String),
    /// The manifest range length does not match the requested total.
    MergeFrameCountMismatch { plan_frames: u64, expected_frames: u64 },
    /// A non-empty range produced no chunks.
    MergeEmpty { expected_frames: u64 },
    /// A zero-length range produced chunks.
    MergeUnexpectedChunks,
    /// Chunk indices are not sequential in merge order.
    MergeIndex { expected: u32, found: u32 },
    /// A chunk is empty or reversed.
    MergeChunkRange { index: u32 },
    /// There is an uncovered hole between chunks.
    MergeGap { expected: u64, found: u64 },
    /// Two chunks cover the same frame.
    MergeOverlap { previous_end: u64, next_start: u64 },
    /// A chunk extends beyond the requested range.
    MergeOutOfBounds { end: u64, expected_end: u64 },
    /// The chunks stop before the requested range ends.
    MergeIncomplete { covered_until: u64, expected_end: u64 },
}

impl fmt::Display for SplitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end } => {
                write!(formatter, "invalid frame range {start}..{end}")
            }
            Self::InvalidBudget(message) => write!(formatter, "invalid split budget: {message}"),
            Self::InvalidSnapshot(message) => write!(formatter, "invalid split snapshot: {message}"),
            Self::MergeFrameCountMismatch {
                plan_frames,
                expected_frames,
            } => write!(
                formatter,
                "merge manifest covers {plan_frames} frames but {expected_frames} were requested"
            ),
            Self::MergeEmpty { expected_frames } => write!(
                formatter,
                "merge manifest has no chunks for {expected_frames} frames"
            ),
            Self::MergeUnexpectedChunks => {
                formatter.write_str("merge manifest has chunks for an empty frame range")
            }
            Self::MergeIndex { expected, found } => write!(
                formatter,
                "merge chunk index {found} appears where index {expected} was expected"
            ),
            Self::MergeChunkRange { index } => {
                write!(formatter, "merge chunk {index} has an empty or reversed range")
            }
            Self::MergeGap { expected, found } => write!(
                formatter,
                "merge chunk starts at frame {found} but frame {expected} was expected"
            ),
            Self::MergeOverlap {
                previous_end,
                next_start,
            } => write!(
                formatter,
                "merge chunk starts at frame {next_start} before the previous chunk ended at {previous_end}"
            ),
            Self::MergeOutOfBounds { end, expected_end } => write!(
                formatter,
                "merge chunk ends at frame {end} beyond the requested end {expected_end}"
            ),
            Self::MergeIncomplete {
                covered_until,
                expected_end,
            } => write!(
                formatter,
                "merge manifest covers up to frame {covered_until} but frame {expected_end} was expected"
            ),
        }
    }
}

impl std::error::Error for SplitError {}