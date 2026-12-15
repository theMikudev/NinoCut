//! Runtime configuration and deterministic resource budgets.

use serde::{Deserialize, Serialize};

use crate::error::JsError;

/// Default virtual frame interval in milliseconds.
pub const DEFAULT_FRAME_INTERVAL_MS: u64 = 16;

/// Inputs and budgets for one [`crate::JsRuntime`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JsConfig {
    /// Seed for the deterministic `Math.random`/`ninocut.random` stream.
    pub seed: u64,
    /// Virtual time at which the runtime starts, in milliseconds.
    pub start_time_ms: u64,
    /// Virtual frame interval in milliseconds. Must be greater than zero.
    pub frame_interval_ms: u64,
    /// Optional host-side wall-clock guard in milliseconds.
    ///
    /// This is a hardening net, not preemption: Boa evaluates the script to
    /// completion, then the runtime reports a budget error if the measurement
    /// exceeded the guard. It is disabled by default because wall-clock
    /// measurements would make outcomes machine-dependent.
    pub wall_time_budget_ms: Option<u64>,
    /// Deterministic limits applied to scripts and host operations.
    pub limits: ResourceLimits,
}

impl Default for JsConfig {
    fn default() -> Self {
        Self {
            seed: 0,
            start_time_ms: 0,
            frame_interval_ms: DEFAULT_FRAME_INTERVAL_MS,
            wall_time_budget_ms: None,
            limits: ResourceLimits::default(),
        }
    }
}

impl JsConfig {
    /// Validate configuration values before building a runtime.
    pub fn validate(&self) -> Result<(), JsError> {
        if self.frame_interval_ms == 0 {
            return Err(JsError::InvalidConfig(
                "frame_interval_ms must be greater than zero".to_owned(),
            ));
        }
        if let Some(0) = self.wall_time_budget_ms {
            return Err(JsError::InvalidConfig(
                "wall_time_budget_ms must be greater than zero when set".to_owned(),
            ));
        }
        self.limits.validate()?;
        Ok(())
    }
}

/// Deterministic limits for one runtime instance.
///
/// Every limit is enforced before or while host data is collected, so a script
/// cannot force unbounded allocation through the DOM, console, timer, or event
/// bridges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourceLimits {
    /// Maximum source size accepted by [`crate::JsRuntime::eval_script`].
    pub max_source_bytes: usize,
    /// Maximum host operations queued by one script or callback.
    pub max_operations_per_unit: usize,
    /// Maximum console entries captured by one script or callback and retained
    /// until they are taken.
    pub max_console_entries: usize,
    /// Maximum bytes in one captured console message.
    pub max_console_message_bytes: usize,
    /// Maximum bytes in element text.
    pub max_text_bytes: usize,
    /// Maximum bytes in an attribute or inline-style value.
    pub max_attribute_bytes: usize,
    /// Maximum bytes in a class token.
    pub max_class_name_bytes: usize,
    /// Maximum elements accepted from the host snapshot.
    pub max_nodes: usize,
    /// Maximum scheduled timers.
    pub max_timers: usize,
    /// Maximum pending animation-frame callbacks.
    pub max_animation_frames: usize,
    /// Maximum queued events.
    pub max_events: usize,
    /// Maximum events dispatched by one pump.
    pub max_events_per_pump: usize,
    /// Maximum promise jobs run by one evaluation or callback turn.
    pub max_jobs_per_turn: usize,
    /// Maximum timer and frame callbacks fired by one pump.
    pub max_callbacks_per_pump: usize,
    /// Maximum delay accepted for `setTimeout`/`setInterval`, in milliseconds.
    pub max_timer_delay_ms: u64,
    /// Maximum loop iterations inside one Boa call frame.
    pub max_loop_iterations: u64,
    /// Maximum nested JavaScript calls.
    pub max_recursion_depth: usize,
    /// Maximum Boa value-stack entries.
    pub max_stack_size: usize,
    /// Maximum serialized script result size.
    pub max_result_bytes: usize,
    /// Maximum serialized host-operation payload returned by one drain.
    pub max_host_output_bytes: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: 1024 * 1024,
            max_operations_per_unit: 4096,
            max_console_entries: 1024,
            max_console_message_bytes: 8 * 1024,
            max_text_bytes: 64 * 1024,
            max_attribute_bytes: 4 * 1024,
            max_class_name_bytes: 128,
            max_nodes: 4096,
            max_timers: 1024,
            max_animation_frames: 1024,
            max_events: 1024,
            max_events_per_pump: 1024,
            max_jobs_per_turn: 10_000,
            max_callbacks_per_pump: 10_000,
            max_timer_delay_ms: 24 * 60 * 60 * 1000,
            max_loop_iterations: 100_000,
            max_recursion_depth: 128,
            max_stack_size: 4096,
            max_result_bytes: 64 * 1024,
            max_host_output_bytes: 4 * 1024 * 1024,
        }
    }
}

impl ResourceLimits {
    /// Validate that every limit is usable.
    pub fn validate(&self) -> Result<(), JsError> {
        let entries: [(&str, usize); 16] = [
            ("max_source_bytes", self.max_source_bytes),
            ("max_operations_per_unit", self.max_operations_per_unit),
            ("max_console_entries", self.max_console_entries),
            ("max_console_message_bytes", self.max_console_message_bytes),
            ("max_text_bytes", self.max_text_bytes),
            ("max_attribute_bytes", self.max_attribute_bytes),
            ("max_class_name_bytes", self.max_class_name_bytes),
            ("max_nodes", self.max_nodes),
            ("max_timers", self.max_timers),
            ("max_animation_frames", self.max_animation_frames),
            ("max_events", self.max_events),
            ("max_events_per_pump", self.max_events_per_pump),
            ("max_jobs_per_turn", self.max_jobs_per_turn),
            ("max_callbacks_per_pump", self.max_callbacks_per_pump),
            ("max_recursion_depth", self.max_recursion_depth),
            ("max_stack_size", self.max_stack_size),
        ];
        for (name, value) in entries {
            if value == 0 {
                return Err(JsError::InvalidConfig(format!(
                    "{name} must be greater than zero"
                )));
            }
        }
        if self.max_timer_delay_ms == 0 {
            return Err(JsError::InvalidConfig(
                "max_timer_delay_ms must be greater than zero".to_owned(),
            ));
        }
        if self.max_loop_iterations == 0 {
            return Err(JsError::InvalidConfig(
                "max_loop_iterations must be greater than zero".to_owned(),
            ));
        }
        if self.max_result_bytes == 0 {
            return Err(JsError::InvalidConfig(
                "max_result_bytes must be greater than zero".to_owned(),
            ));
        }
        if self.max_host_output_bytes == 0 {
            return Err(JsError::InvalidConfig(
                "max_host_output_bytes must be greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}