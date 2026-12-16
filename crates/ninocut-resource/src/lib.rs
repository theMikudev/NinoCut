//! Deterministic resource governance and job splitting for NinoCut.
//!
//! This crate implements the planning half of the M11 resource work:
//!
//! - [`ResourceBudget`] declares CPU threads, RAM, aggregate GPU memory, and
//!   per-device GPU capacity/backend/throughput.
//! - [`ResourceSnapshot`] carries injected measurements. The crate never reads
//!   the OS or probes hardware. A future CLI integration can call its own
//!   probe and pass the result in through [`Governor::set_snapshot`].
//! - [`Governor`] admits, queues, rejects, throttles, and evicts frame-cache
//!   entries with deterministic priority/FIFO rules and machine-readable
//!   [`GovernorDecision`] values.
//! - [`SplitPlan`] splits a frame range into contiguous per-device chunks, and
//!   [`MergeManifest`] verifies exact coverage.
//! - [`GovernorConfig`] serializes to JSON with optional CLI-style overrides,
//!   validation, and local file load/save. No network access is used.
//!
//! Determinism: all ordering uses explicit sequence numbers, priority ranks,
//! stable identifiers, and ordered maps. Frame indices are integers. The
//! governor does not spawn threads or perform work itself.
//!
//! Limitations: the frame cache is accounted as RAM only, non-pinned GPU tasks
//! are checked against aggregate GPU memory but not against a single adapter,
//! admitted tasks are never preempted, and the splitter uses declared memory
//! weights rather than per-frame memory estimates. The governor is an
//! in-memory policy object; queue and cache state are not persisted.

#![forbid(unsafe_code)]

pub mod adaptive;
pub mod budget;
pub mod config;
pub mod error;
pub mod governor;
pub mod ids;
pub mod split;

pub use adaptive::{
    AdaptiveConfig, AdaptiveLimiterState, AdaptiveMeasurement, AdaptivePlan,
    DEFAULT_CACHE_BUDGET_BYTES, DEFAULT_MIN_RAM_BYTES, DEFAULT_SAMPLE_INTERVAL_SECONDS,
    LimitMode, ResourcePressure,
};
pub use budget::{
    DEFAULT_THROUGHPUT_WEIGHT, GpuBackend, GpuDevice, GpuFreeMemory, Priority, Reserves,
    ResourceBudget, ResourceSnapshot, TaskDemand,
};
pub use config::{GovernorConfig, GovernorConfigOverrides, TaskLimits};
pub use error::{GovernorError, ResourceKind, SplitError};
pub use governor::{
    CacheEntry, CacheInsertion, DecisionOutcome, DecisionReason, Governor, GovernorDecision,
    GovernorResult, GovernorUsage, LimitReport, QueuedTaskView,
};
pub use ids::{CacheEntryId, TaskId};
pub use split::{FrameRange, MergeChunk, MergeManifest, SplitChunk, SplitPlan};