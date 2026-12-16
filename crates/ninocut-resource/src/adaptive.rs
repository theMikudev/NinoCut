//! Adaptive, measurement-driven per-session resource limits.
//!
//! The policy itself is pure and deterministic: callers inject system and
//! process measurements. In auto mode it computes a fair share of the currently
//! available RAM with headroom for other applications, never below a configured
//! minimum floor. As the process approaches its effective limit or the system
//! is under CPU pressure, the plan lowers the cache budget and throttle budget
//! so callers can evict unused cache entries and slow new work down.

use serde::{Deserialize, Serialize};

/// Default minimum memory floor for a session.
pub const DEFAULT_MIN_RAM_BYTES: u64 = 64 * 1024 * 1024;
/// Default cache budget when no memory limit applies.
pub const DEFAULT_CACHE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
/// Default interval between adaptive measurements in seconds.
pub const DEFAULT_SAMPLE_INTERVAL_SECONDS: u64 = 180;

/// How a session derives its resource limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitMode {
    /// Measure system/process usage and compute an adaptive limit.
    #[default]
    Auto,
    /// Use a user-provided fixed memory limit (never below the minimum floor).
    Fixed,
    /// Disable resource limits for this session.
    Unlimited,
}

impl LimitMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fixed => "fixed",
            Self::Unlimited => "unlimited",
        }
    }
}

/// Configuration of one session's resource limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdaptiveConfig {
    /// Limit derivation mode.
    pub mode: LimitMode,
    /// Minimum memory the session needs; auto limits never drop below this.
    pub min_ram_bytes: u64,
    /// Fixed memory ceiling for [`LimitMode::Fixed`].
    pub fixed_ram_bytes: Option<u64>,
    /// Seconds between adaptive measurements in auto and fixed modes.
    pub sample_interval_seconds: u64,
}

impl Default for AdaptiveConfig {
    fn default() -> Self {
        Self {
            mode: LimitMode::Auto,
            min_ram_bytes: DEFAULT_MIN_RAM_BYTES,
            fixed_ram_bytes: None,
            sample_interval_seconds: DEFAULT_SAMPLE_INTERVAL_SECONDS,
        }
    }
}

impl AdaptiveConfig {
    /// Validate configuration invariants.
    pub fn validate(&self) -> Result<(), String> {
        if self.min_ram_bytes == 0 {
            return Err("minimum RAM must be greater than zero".to_string());
        }
        if self.mode == LimitMode::Fixed && self.fixed_ram_bytes.unwrap_or(0) == 0 {
            return Err("fixed memory limit must be greater than zero".to_string());
        }
        if self.sample_interval_seconds == 0 {
            return Err("sample interval must be at least one second".to_string());
        }
        Ok(())
    }

    /// Evaluate the current limit, pressure, and throttle/cache plan.
    #[must_use]
    pub fn evaluate(&self, measurement: &AdaptiveMeasurement) -> AdaptivePlan {
        let sessions = u64::from(measurement.active_sessions.max(1));
        let effective_ram_bytes = match self.mode {
            LimitMode::Unlimited => None,
            LimitMode::Fixed => Some(
                self.fixed_ram_bytes
                    .unwrap_or(self.min_ram_bytes)
                    .max(self.min_ram_bytes),
            ),
            LimitMode::Auto => {
                let floor = self.min_ram_bytes.max(measurement.own_ram_bytes);
                // Keep 25% of currently available memory for the OS and other
                // applications, then split fairly across active sessions.
                let usable = measurement.available_ram_bytes.saturating_mul(3) / 4;
                let share = usable / sessions;
                let limit = share.max(floor);
                Some(if measurement.total_ram_bytes > 0 {
                    limit.min(measurement.total_ram_bytes.max(floor))
                } else {
                    limit
                })
            }
        };

        let pressure = match effective_ram_bytes {
            None => ResourcePressure::Normal,
            Some(limit) => {
                if measurement.own_ram_bytes >= limit {
                    ResourcePressure::Critical
                } else if measurement.own_ram_bytes.saturating_mul(100) >= limit.saturating_mul(85) {
                    ResourcePressure::Critical
                } else if measurement.own_ram_bytes.saturating_mul(100) >= limit.saturating_mul(70) {
                    ResourcePressure::Soft
                } else {
                    ResourcePressure::Normal
                }
            }
        };

        let load_throttle = if measurement.cpu_load_percent >= 90 {
            50u8
        } else if measurement.cpu_load_percent >= 75 {
            25u8
        } else {
            0u8
        };
        let pressure_throttle = match pressure {
            ResourcePressure::Normal => 0,
            ResourcePressure::Soft => 40,
            ResourcePressure::Critical => 70,
        };
        let throttle_percent = if self.mode == LimitMode::Unlimited {
            0
        } else {
            load_throttle.max(pressure_throttle)
        };

        let cache_budget_bytes = match effective_ram_bytes {
            None => DEFAULT_CACHE_BUDGET_BYTES,
            Some(limit) => match pressure {
                ResourcePressure::Normal => limit / 4,
                ResourcePressure::Soft => limit / 10,
                ResourcePressure::Critical => limit.saturating_sub(measurement.own_ram_bytes).min(limit / 20),
            },
        };

        let cpu_threads_limit = if self.mode == LimitMode::Unlimited {
            None
        } else {
            let total_threads = u64::from(measurement.cpu_threads.max(1));
            let available_load = u64::from(100u8.saturating_sub(measurement.cpu_load_percent));
            let usable_threads = total_threads * available_load / 100;
            let share = (usable_threads / sessions).max(1);
            Some(u16::try_from(share).unwrap_or(u16::MAX))
        };

        let soft_limit_bytes = effective_ram_bytes.map(|limit| limit.saturating_mul(70) / 100);
        let hard_limit_bytes = effective_ram_bytes.map(|limit| limit.saturating_mul(85) / 100);

        AdaptivePlan {
            mode: self.mode,
            min_ram_bytes: self.min_ram_bytes,
            effective_ram_bytes,
            own_ram_bytes: measurement.own_ram_bytes,
            soft_limit_bytes,
            hard_limit_bytes,
            pressure,
            cache_budget_bytes,
            throttle_percent,
            cpu_threads_limit,
            eviction_required: pressure != ResourcePressure::Normal,
        }
    }
}

/// Measurements injected by the caller (system probe plus own RSS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveMeasurement {
    /// Resident memory of this process in bytes.
    pub own_ram_bytes: u64,
    /// Total physical memory in bytes.
    pub total_ram_bytes: u64,
    /// Currently available physical memory in bytes.
    pub available_ram_bytes: u64,
    /// System-wide CPU load, 0..=100.
    pub cpu_load_percent: u8,
    /// Logical CPU count.
    pub cpu_threads: u16,
    /// Number of live NinoCut sessions (including this one).
    pub active_sessions: u32,
}

/// Current pressure against the effective memory limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourcePressure {
    #[default]
    Normal,
    Soft,
    Critical,
}

impl ResourcePressure {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Soft => "soft",
            Self::Critical => "critical",
        }
    }
}

/// Result of evaluating an [`AdaptiveConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptivePlan {
    pub mode: LimitMode,
    pub min_ram_bytes: u64,
    pub effective_ram_bytes: Option<u64>,
    pub own_ram_bytes: u64,
    pub soft_limit_bytes: Option<u64>,
    pub hard_limit_bytes: Option<u64>,
    pub pressure: ResourcePressure,
    /// Target cache budget; evict LRU cache entries above this.
    pub cache_budget_bytes: u64,
    /// Percentage by which new work should be throttled, 0..=100.
    pub throttle_percent: u8,
    pub cpu_threads_limit: Option<u16>,
    /// True when the caller should trim caches/queue work now.
    pub eviction_required: bool,
}

impl AdaptivePlan {
    /// Delay a caller should add after work that took `elapsed_millis`, based
    /// on the current throttle percentage. Capped at two seconds per unit.
    #[must_use]
    pub fn throttle_delay_millis(&self, elapsed_millis: u64) -> u64 {
        if self.throttle_percent == 0 || elapsed_millis == 0 {
            return 0;
        }
        let percent = u64::from(self.throttle_percent.min(95));
        elapsed_millis
            .saturating_mul(percent)
            .checked_div(100 - percent)
            .unwrap_or(0)
            .min(2_000)
    }
}

/// Caller-driven adaptive limiter state. It never reads clocks or hardware
/// itself: callers inject the current Unix time and a measurement, which keeps
/// the policy deterministic and testable.
#[derive(Debug, Clone)]
pub struct AdaptiveLimiterState {
    config: AdaptiveConfig,
    last_sample_unix: Option<u64>,
    last_plan: Option<AdaptivePlan>,
}

impl AdaptiveLimiterState {
    /// Create limiter state for a validated configuration.
    #[must_use]
    pub fn new(config: AdaptiveConfig) -> Self {
        Self {
            config,
            last_sample_unix: None,
            last_plan: None,
        }
    }

    /// Configuration used by this limiter.
    #[must_use]
    pub fn config(&self) -> &AdaptiveConfig {
        &self.config
    }

    /// Most recent plan, if a sample has been taken.
    #[must_use]
    pub fn last_plan(&self) -> Option<&AdaptivePlan> {
        self.last_plan.as_ref()
    }

    /// Unix seconds of the last sample, if any.
    #[must_use]
    pub fn last_sample_unix(&self) -> Option<u64> {
        self.last_sample_unix
    }

    /// Whether a new sample is due at `now_unix`.
    #[must_use]
    pub fn is_due(&self, now_unix: u64) -> bool {
        match self.last_sample_unix {
            None => true,
            Some(last) => {
                now_unix.saturating_sub(last) >= self.config.sample_interval_seconds
            }
        }
    }

    /// Evaluate and store a new plan from injected measurements.
    pub fn sample(&mut self, now_unix: u64, measurement: AdaptiveMeasurement) -> AdaptivePlan {
        let plan = self.config.evaluate(&measurement);
        self.last_sample_unix = Some(now_unix);
        self.last_plan = Some(plan.clone());
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AdaptiveConfig, AdaptiveMeasurement, LimitMode, ResourcePressure,
        DEFAULT_MIN_RAM_BYTES,
    };

    fn measurement() -> AdaptiveMeasurement {
        AdaptiveMeasurement {
            own_ram_bytes: 48 * 1024 * 1024,
            total_ram_bytes: 16 * 1024 * 1024 * 1024,
            available_ram_bytes: 8 * 1024 * 1024 * 1024,
            cpu_load_percent: 10,
            cpu_threads: 8,
            active_sessions: 2,
        }
    }

    #[test]
    fn auto_mode_splits_available_ram_with_headroom_and_floor() {
        let config = AdaptiveConfig::default();
        let plan = config.evaluate(&measurement());
        // 8 GiB * 75% / 2 sessions = 3 GiB.
        assert_eq!(plan.effective_ram_bytes, Some(3 * 1024 * 1024 * 1024));
        assert_eq!(plan.pressure, ResourcePressure::Normal);
        assert_eq!(plan.throttle_percent, 0);
        assert!(!plan.eviction_required);
        assert_eq!(plan.cache_budget_bytes, 3 * 1024 * 1024 * 1024 / 4);

        let mut low = measurement();
        low.available_ram_bytes = 8 * 1024 * 1024;
        low.own_ram_bytes = 16 * 1024 * 1024;
        let plan = config.evaluate(&low);
        assert!(plan.effective_ram_bytes.unwrap() >= DEFAULT_MIN_RAM_BYTES);
        assert!(plan.effective_ram_bytes.unwrap() >= 16 * 1024 * 1024);
    }

    #[test]
    fn fixed_and_unlimited_modes_behave_as_configured() {
        let mut config = AdaptiveConfig {
            mode: LimitMode::Fixed,
            min_ram_bytes: 128 * 1024 * 1024,
            fixed_ram_bytes: Some(512 * 1024 * 1024),
            sample_interval_seconds: 180,
        };
        let plan = config.evaluate(&measurement());
        assert_eq!(plan.effective_ram_bytes, Some(512 * 1024 * 1024));
        config.fixed_ram_bytes = Some(16 * 1024 * 1024);
        let plan = config.evaluate(&measurement());
        assert_eq!(plan.effective_ram_bytes, Some(128 * 1024 * 1024));

        let unlimited = AdaptiveConfig {
            mode: LimitMode::Unlimited,
            ..AdaptiveConfig::default()
        };
        let plan = unlimited.evaluate(&measurement());
        assert_eq!(plan.effective_ram_bytes, None);
        assert_eq!(plan.throttle_percent, 0);
        assert!(!plan.eviction_required);
    }

    #[test]
    fn approaching_the_limit_evicts_cache_and_throttles() {
        let config = AdaptiveConfig {
            mode: LimitMode::Fixed,
            min_ram_bytes: 64 * 1024 * 1024,
            fixed_ram_bytes: Some(100 * 1024 * 1024),
            sample_interval_seconds: 180,
        };
        let mut m = measurement();
        m.own_ram_bytes = 75 * 1024 * 1024;
        let soft = config.evaluate(&m);
        assert_eq!(soft.pressure, ResourcePressure::Soft);
        assert!(soft.eviction_required);
        assert!(soft.throttle_percent > 0);
        assert!(soft.cache_budget_bytes <= 10 * 1024 * 1024);

        m.own_ram_bytes = 90 * 1024 * 1024;
        let critical = config.evaluate(&m);
        assert_eq!(critical.pressure, ResourcePressure::Critical);
        assert!(critical.throttle_percent >= 70);
        assert!(critical.cache_budget_bytes <= 5 * 1024 * 1024);
        assert!(critical.cache_budget_bytes < soft.cache_budget_bytes);
        assert!(critical.throttle_delay_millis(100) >= 100);
        assert_eq!(critical.throttle_delay_millis(0), 0);
    }

    #[test]
    fn limiter_state_samples_on_the_configured_interval() {
        use super::AdaptiveLimiterState;
        let config = AdaptiveConfig {
            sample_interval_seconds: 120,
            ..AdaptiveConfig::default()
        };
        let mut state = AdaptiveLimiterState::new(config);
        assert!(state.is_due(1_000));
        let plan = state.sample(1_000, measurement());
        assert_eq!(state.last_sample_unix(), Some(1_000));
        assert_eq!(state.last_plan(), Some(&plan));
        assert!(!state.is_due(1_119));
        assert!(state.is_due(1_120));
    }

    #[test]
    fn invalid_sample_intervals_are_rejected() {
        let mut config = AdaptiveConfig::default();
        assert!(config.validate().is_ok());
        config.sample_interval_seconds = 0;
        assert!(config.validate().is_err());
    }
}