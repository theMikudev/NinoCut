//! Runtime wiring for the adaptive per-session resource limiter.
//!
//! The policy itself lives in `ninocut-resource` and is deterministic. This
//! module injects real system/process measurements, lowers the renderer frame
//! cache budget when memory pressure requires eviction, and throttles frame
//! pacing without changing rendered pixels or frame timing.

use std::time::Duration;

use ninocut_core::{ErrorCode, ErrorInfo};
use ninocut_engine::SceneRenderer;
use ninocut_resource::{
    AdaptiveConfig, AdaptiveLimiterState, AdaptiveMeasurement, AdaptivePlan, DEFAULT_MIN_RAM_BYTES,
    LimitMode, ResourcePressure,
};
use serde::Serialize;

use crate::session;

/// Maximum delay added after a single rendered frame while throttled.
const MAX_FRAME_THROTTLE_MILLIS: u64 = 2_000;

/// Machine-readable report of the adaptive limiter attached to a command.
#[derive(Debug, Clone, Serialize)]
pub struct LimiterReport {
    pub mode: LimitMode,
    pub samples: u64,
    pub effective_ram_bytes: Option<u64>,
    pub soft_limit_bytes: Option<u64>,
    pub hard_limit_bytes: Option<u64>,
    pub cpu_threads_limit: Option<u16>,
    pub pressure: ResourcePressure,
    pub throttle_percent: u8,
    pub cache_budget_bytes: u64,
    pub eviction_required: bool,
    pub evicted_bytes: u64,
}

/// Live adaptive limiter for one render or capture process.
pub struct SampledLimiter {
    state: AdaptiveLimiterState,
    system: sysinfo::System,
    last_plan: Option<AdaptivePlan>,
    base_cache_budget: Option<usize>,
    applied_cache_budget: Option<usize>,
    samples: u64,
    evicted_bytes: u64,
    quiet_session_scan: bool,
}

impl SampledLimiter {
    /// Build a limiter for a validated configuration.
    pub fn new(config: AdaptiveConfig) -> Result<Self, ErrorInfo> {
        config.validate().map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid resource limit config: {error}"),
            )
        })?;
        Ok(Self {
            state: AdaptiveLimiterState::new(config),
            system: sysinfo::System::new(),
            last_plan: None,
            base_cache_budget: None,
            applied_cache_budget: None,
            samples: 0,
            evicted_bytes: 0,
            quiet_session_scan: false,
        })
    }

    /// Build a limiter for an active session record. Returns `None` when no
    /// session is active or the session disabled limits with `--no-limit`.
    pub fn for_record(record: Option<&session::SessionRecord>) -> Result<Option<Self>, ErrorInfo> {
        let Some(record) = record else {
            return Ok(None);
        };
        if record.resource_limit.mode == LimitMode::Unlimited {
            return Ok(None);
        }
        Self::new(record.resource_limit.clone()).map(Some)
    }

    /// Suppress stderr warnings about unavailable session index entries
    /// (used in JSON mode so stderr stays quiet while stdout carries the
    /// machine-readable envelope).
    pub fn with_quiet_session_scan(mut self, quiet: bool) -> Self {
        self.quiet_session_scan = quiet;
        self
    }

    /// Apply the initial sample before the first frame is rendered.
    pub fn start(&mut self, renderer: &SceneRenderer) -> Result<(), ErrorInfo> {
        if self.base_cache_budget.is_none() {
            self.base_cache_budget = Some(renderer.cache_budget());
        }
        self.sample_and_apply(renderer)
    }

    /// Sample when the interval elapsed, apply cache limits, and return the
    /// extra delay to add after a frame that took `frame_elapsed`.
    pub fn after_frame(
        &mut self,
        renderer: &SceneRenderer,
        frame_elapsed: Duration,
    ) -> Result<Duration, ErrorInfo> {
        if self.last_plan.is_none() || self.state.is_due(session::now_unix()) {
            self.sample_and_apply(renderer)?;
        }
        let Some(plan) = &self.last_plan else {
            return Ok(Duration::ZERO);
        };
        let elapsed_millis = u64::try_from(frame_elapsed.as_millis()).unwrap_or(u64::MAX);
        let delay = plan
            .throttle_delay_millis(elapsed_millis)
            .min(MAX_FRAME_THROTTLE_MILLIS);
        Ok(Duration::from_millis(delay))
    }

    /// Sleep helper for callers that do not need the returned duration.
    pub fn throttle_after_frame(
        &mut self,
        renderer: &SceneRenderer,
        frame_elapsed: Duration,
    ) -> Result<(), ErrorInfo> {
        let delay = self.after_frame(renderer, frame_elapsed)?;
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        Ok(())
    }

    /// Serialize the current limiter state for JSON command summaries.
    #[must_use]
    pub fn report(&self) -> LimiterReport {
        let plan = self.last_plan.as_ref();
        LimiterReport {
            mode: self.state.config().mode,
            samples: self.samples,
            effective_ram_bytes: plan.and_then(|plan| plan.effective_ram_bytes),
            soft_limit_bytes: plan.and_then(|plan| plan.soft_limit_bytes),
            hard_limit_bytes: plan.and_then(|plan| plan.hard_limit_bytes),
            cpu_threads_limit: plan.and_then(|plan| plan.cpu_threads_limit),
            pressure: plan.map_or(ResourcePressure::Normal, |plan| plan.pressure),
            throttle_percent: plan.map_or(0, |plan| plan.throttle_percent),
            cache_budget_bytes: plan.map_or(0, |plan| plan.cache_budget_bytes),
            eviction_required: plan.is_some_and(|plan| plan.eviction_required),
            evicted_bytes: self.evicted_bytes,
        }
    }

    fn sample_and_apply(&mut self, renderer: &SceneRenderer) -> Result<(), ErrorInfo> {
        let active_sessions = if self.quiet_session_scan {
            session::list_quiet()
        } else {
            session::list()
        }
        .map(|records| u32::try_from(records.len()).unwrap_or(u32::MAX))
        .unwrap_or(1)
        .max(1);
        let measurement = measure_with(&mut self.system, active_sessions)?;
        let plan = self.state.sample(session::now_unix(), measurement);
        self.samples = self.samples.saturating_add(1);
        self.apply_cache_budget(renderer, &plan);
        self.last_plan = Some(plan);
        Ok(())
    }

    fn apply_cache_budget(&mut self, renderer: &SceneRenderer, plan: &AdaptivePlan) {
        if plan.mode == LimitMode::Unlimited {
            return;
        }
        let base = self.base_cache_budget.unwrap_or_else(|| renderer.cache_budget());
        let desired = if plan.eviction_required {
            usize::try_from(plan.cache_budget_bytes)
                .unwrap_or(usize::MAX)
                .min(base)
        } else {
            base
        };
        if self.applied_cache_budget == Some(desired) {
            return;
        }
        let before = renderer.cache_bytes();
        renderer.set_cache_budget(desired);
        let after = renderer.cache_bytes();
        if before > after {
            self.evicted_bytes = self
                .evicted_bytes
                .saturating_add(u64::try_from(before - after).unwrap_or(u64::MAX));
        }
        self.applied_cache_budget = Some(desired);
    }
}

/// Measure the current machine and process without storing limiter state.
pub fn measure_now(active_sessions: u32) -> Result<AdaptiveMeasurement, ErrorInfo> {
    let mut system = sysinfo::System::new();
    measure_with(&mut system, active_sessions)
}

fn measure_with(
    system: &mut sysinfo::System,
    active_sessions: u32,
) -> Result<AdaptiveMeasurement, ErrorInfo> {
    system.refresh_memory();
    system.refresh_cpu_usage();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let own_ram_bytes = system
        .process(sysinfo::Pid::from_u32(std::process::id()))
        .map_or(0, |process| process.memory());
    let total_ram_bytes = system.total_memory();
    let available_ram_bytes = system.available_memory();
    let cpu_load_percent = system
        .global_cpu_usage()
        .round()
        .clamp(0.0, 100.0) as u8;
    let cpu_threads = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .clamp(1, usize::from(u16::MAX)) as u16;
    Ok(AdaptiveMeasurement {
        own_ram_bytes,
        total_ram_bytes,
        available_ram_bytes,
        cpu_load_percent,
        cpu_threads,
        active_sessions: active_sessions.max(1),
    })
}

/// Parse a byte size such as `512MiB`, `2GiB`, `500MB`, or a raw byte count.
pub fn parse_byte_size(value: &str) -> Result<u64, ErrorInfo> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid_size(value));
    }
    let lower = trimmed.to_ascii_lowercase();
    let suffixes: &[(&str, u64)] = &[
        ("gib", 1024 * 1024 * 1024),
        ("mib", 1024 * 1024),
        ("kib", 1024),
        ("gb", 1_000_000_000),
        ("mb", 1_000_000),
        ("kb", 1_000),
        ("bytes", 1),
        ("byte", 1),
        ("b", 1),
    ];
    let (number, multiplier) = suffixes
        .iter()
        .find_map(|(suffix, multiplier)| {
            lower
                .strip_suffix(suffix)
                .map(|number| (number.trim(), *multiplier))
        })
        .unwrap_or((trimmed, 1));
    if number.is_empty() {
        return Err(invalid_size(value));
    }
    if let Ok(parsed) = number.parse::<u64>() {
        return parsed.checked_mul(multiplier).filter(|bytes| *bytes > 0).ok_or_else(|| invalid_size(value));
    }
    let parsed = number.parse::<f64>().map_err(|_| invalid_size(value))?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return Err(invalid_size(value));
    }
    let bytes = (parsed * multiplier as f64).round();
    if bytes < 1.0 || bytes > u64::MAX as f64 {
        return Err(invalid_size(value));
    }
    Ok(bytes as u64)
}

fn invalid_size(value: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("invalid byte size `{value}`; examples: 536870912, 512MiB, 2GiB"),
    )
}

/// Default minimum allocation when a session does not override it.
#[must_use]
pub const fn default_min_ram_bytes() -> u64 {
    DEFAULT_MIN_RAM_BYTES
}

#[cfg(test)]
mod tests {
    use super::parse_byte_size;

    #[test]
    fn parses_byte_sizes() {
        assert_eq!(parse_byte_size("1024").unwrap(), 1024);
        assert_eq!(parse_byte_size("512MiB").unwrap(), 512 * 1024 * 1024);
        assert_eq!(parse_byte_size("2GiB").unwrap(), 2 * 1024 * 1024 * 1024);
        assert_eq!(parse_byte_size("1.5MiB").unwrap(), 1024 * 1024 + 512 * 1024);
        assert_eq!(parse_byte_size("2MB").unwrap(), 2_000_000);
        assert!(parse_byte_size("").is_err());
        assert!(parse_byte_size("0").is_err());
        assert!(parse_byte_size("many").is_err());
    }
}