//! Deterministic, sandboxed JavaScript runtime built on Boa.

use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::time::Instant;

use boa_engine::module::IdleModuleLoader;
use boa_engine::property::PropertyKey;
use boa_engine::vm::RuntimeLimits;
use boa_engine::{
    js_string, Context, JsError as BoaError, JsObject, JsString, JsValue, Script, Source,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::{JsConfig, ResourceLimits};
use crate::error::{BudgetResource, HostError, JsError};
use crate::host::{HostEvent, HostSnapshot, JsHost, NodeId};
use crate::jobs::BoundedJobQueue;
use crate::timers::TimerQueue;

const PRELUDE: &str = include_str!("prelude.js");

/// Captured console level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleLevel {
    /// `console.log`
    Log,
    /// `console.info`
    Info,
    /// `console.warn`
    Warn,
    /// `console.error`
    Error,
    /// `console.debug`
    Debug,
    /// `console.trace`
    Trace,
}

impl ConsoleLevel {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "log" => Some(Self::Log),
            "info" => Some(Self::Info),
            "warn" => Some(Self::Warn),
            "error" => Some(Self::Error),
            "debug" => Some(Self::Debug),
            "trace" => Some(Self::Trace),
            _ => None,
        }
    }
}

/// One captured console record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsoleEntry {
    /// Console method used by the script.
    pub level: ConsoleLevel,
    /// Formatted message text.
    pub message: String,
    /// Virtual timestamp in milliseconds.
    pub timestamp_ms: u64,
}

/// Summary of scripted host mutations for cache invalidation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ChangeSet {
    /// Monotonic runtime revision of host mutations.
    pub revision: u64,
    /// Number of host mutations applied.
    pub host_mutations: u64,
    /// Number of redraw requests, including automatic ones after mutations.
    pub redraw_requests: u64,
    /// Whether anything changed since the last [`JsRuntime::take_changes`].
    pub dirty: bool,
}

/// Result of evaluating a script.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScriptResult {
    /// Bounded JSON summary when the result is a primitive, array, or object
    /// with data properties. Accessors, functions, symbols, and cyclic edges
    /// are omitted instead of executing script code during conversion.
    pub json: Option<Value>,
    /// Human-readable value, always available.
    pub display: String,
}

/// Result of advancing virtual time or pumping callbacks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PumpReport {
    /// Timers whose callbacks ran.
    pub timers_fired: u64,
    /// Frame boundaries where animation-frame callbacks were processed.
    pub frames: u64,
    /// Animation-frame callbacks invoked.
    pub raf_callbacks: u64,
    /// Events dispatched by the pump.
    pub events: u64,
    /// Timer and animation-frame callbacks invoked.
    pub callbacks: u64,
    /// Frame index at the end of the pump.
    pub frame_index: u64,
}

/// Result of dispatching an event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct EventReport {
    /// Events pulled from the queue.
    pub dispatched: u64,
    /// JavaScript listeners and inline handlers invoked.
    pub handlers: u64,
    /// Events forwarded to the host.
    pub host_dispatches: u64,
}

#[derive(Debug, Clone)]
struct PendingEvent {
    node: NodeId,
    kind: String,
}

/// Operation payload emitted by the JavaScript mirror.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RawOp {
    Console {
        level: String,
        text: String,
    },
    SetText {
        id: String,
        text: String,
    },
    SetAttribute {
        id: String,
        name: String,
        value: String,
    },
    RemoveAttribute {
        id: String,
        name: String,
    },
    SetStyle {
        id: String,
        property: String,
        value: String,
    },
    RemoveStyle {
        id: String,
        property: String,
    },
    AddClass {
        id: String,
        class: String,
    },
    RemoveClass {
        id: String,
        class: String,
    },
    Redraw,
    TimerAdd {
        id: u64,
        delay_ms: u64,
        repeat: bool,
    },
    TimerClear {
        id: u64,
    },
    RafAdd {
        id: u64,
    },
    RafCancel {
        id: u64,
    },
}

/// Sandboxed JavaScript runtime bound to one host document.
///
/// The runtime is single-threaded and not `Send`: Boa contexts are tied to the
/// thread that created them. Every instance owns its own context, globals,
/// timer queue, RNG stream, and console capture.
pub struct JsRuntime<H: JsHost> {
    context: Context,
    job_queue: Rc<BoundedJobQueue>,
    host: H,
    config: JsConfig,
    now_ms: u64,
    known_nodes: BTreeSet<NodeId>,
    timers: TimerQueue,
    next_sequence: u64,
    raf_pending: VecDeque<u64>,
    last_frame_time: Option<u64>,
    events: VecDeque<PendingEvent>,
    console: Vec<ConsoleEntry>,
    changes: ChangeSet,
}

impl<H: JsHost> JsRuntime<H> {
    /// Build a runtime from a host snapshot and configuration.
    pub fn new(host: H, config: JsConfig) -> Result<Self, JsError> {
        config.validate()?;
        let snapshot = host.snapshot();
        validate_snapshot(&snapshot, &config.limits)?;

        let job_queue = Rc::new(BoundedJobQueue::new(config.limits.max_jobs_per_turn));
        let mut context = Context::builder()
            .module_loader(Rc::new(IdleModuleLoader))
            .job_queue(job_queue.clone())
            .build()
            .map_err(|error| JsError::Internal(format!("could not build Boa context: {error}")))?;
        let mut boa_limits = RuntimeLimits::default();
        boa_limits.set_loop_iteration_limit(config.limits.max_loop_iterations);
        boa_limits.set_recursion_limit(config.limits.max_recursion_depth);
        boa_limits.set_stack_size_limit(config.limits.max_stack_size);
        context.set_runtime_limits(boa_limits);

        let known_nodes = snapshot.nodes.iter().map(|node| node.id.clone()).collect();
        let mut runtime = Self {
            context,
            job_queue,
            host,
            now_ms: config.start_time_ms,
            config,
            known_nodes,
            timers: TimerQueue::default(),
            next_sequence: 1,
            raf_pending: VecDeque::new(),
            last_frame_time: None,
            events: VecDeque::new(),
            console: Vec::new(),
            changes: ChangeSet::default(),
        };

        runtime.eval_prelude()?;
        runtime.install_bridge(&snapshot)?;
        runtime.set_now()?;
        runtime.drain_ops()?;
        Ok(runtime)
    }

    /// Current virtual time in milliseconds.
    #[must_use]
    pub const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    /// Number of completed virtual frames since `start_time_ms`.
    #[must_use]
    pub fn frame_index(&self) -> u64 {
        let interval = self.config.frame_interval_ms;
        self.now_ms.saturating_sub(self.config.start_time_ms) / interval
    }

    /// Active configuration.
    #[must_use]
    pub const fn config(&self) -> &JsConfig {
        &self.config
    }

    /// Borrow the host.
    #[must_use]
    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Consume the runtime and return the host.
    #[must_use]
    pub fn into_host(self) -> H {
        self.host
    }

    /// Current change summary.
    #[must_use]
    pub const fn changes(&self) -> ChangeSet {
        self.changes
    }

    /// Take the change summary and clear the dirty flag and counters.
    ///
    /// The revision remains monotonic and is reported in the returned summary.
    pub fn take_changes(&mut self) -> ChangeSet {
        let previous = self.changes;
        self.changes = ChangeSet {
            revision: previous.revision,
            ..ChangeSet::default()
        };
        previous
    }

    /// Captured console records.
    #[must_use]
    pub fn console(&self) -> &[ConsoleEntry] {
        &self.console
    }

    /// Take every captured console record.
    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        std::mem::take(&mut self.console)
    }

    /// Number of scheduled timeouts and intervals.
    #[must_use]
    pub fn pending_timers(&self) -> usize {
        self.timers.len()
    }

    /// Number of pending animation-frame callbacks.
    #[must_use]
    pub fn pending_animation_frames(&self) -> usize {
        self.raf_pending.len()
    }

    /// Number of queued events.
    #[must_use]
    pub fn pending_events(&self) -> usize {
        self.events.len()
    }

    /// Evaluate a script in the persistent realm.
    pub fn eval_script(&mut self, source: &str) -> Result<ScriptResult, JsError> {
        if source.len() > self.config.limits.max_source_bytes {
            return Err(JsError::budget(
                BudgetResource::SourceBytes,
                self.config.limits.max_source_bytes,
            ));
        }
        self.set_now()?;
        let started = self.wall_start();
        let script = match Script::parse(
            Source::from_bytes(source.as_bytes()),
            None,
            &mut self.context,
        ) {
            Ok(script) => script,
            Err(error) => return Err(JsError::ParseError(error.to_string())),
        };
        let result = script
            .evaluate(&mut self.context)
            .map_err(|error| map_boa_error(&error, &self.config.limits));
        let value = self.finish_unit(result, started)?;
        self.script_result(&value)
    }

    /// Advance virtual time by `delta_ms`, firing due timers, animation frames,
    /// and queued events in deterministic order.
    pub fn advance_by(&mut self, delta_ms: u64) -> Result<PumpReport, JsError> {
        self.advance_to(self.now_ms.saturating_add(delta_ms))
    }

    /// Advance to an absolute virtual time. Time must not move backwards.
    pub fn advance_to(&mut self, target_ms: u64) -> Result<PumpReport, JsError> {
        if target_ms < self.now_ms {
            return Err(JsError::InvalidConfig(format!(
                "virtual time cannot move backwards (now {}, target {target_ms})",
                self.now_ms
            )));
        }

        let mut report = PumpReport::default();
        let mut events = EventReport::default();
        self.pump_events_into(&mut events)?;
        report.events = events.dispatched;

        let mut steps = 0_usize;
        loop {
            steps = steps.saturating_add(1);
            if steps > self.config.limits.max_callbacks_per_pump.saturating_add(64) {
                return Err(JsError::budget(
                    BudgetResource::Callbacks,
                    self.config.limits.max_callbacks_per_pump,
                ));
            }

            let next_timer = self.timers.earliest_due();
            let next_frame = if self.raf_pending.is_empty() {
                None
            } else {
                Some(self.next_frame_time())
            };
            let candidate = match (next_timer, next_frame) {
                (Some(timer), Some(frame)) => timer.min(frame),
                (Some(timer), None) => timer,
                (None, Some(frame)) => frame,
                (None, None) => target_ms,
            }
            .min(target_ms);

            if candidate > target_ms {
                break;
            }
            if candidate > self.now_ms {
                self.now_ms = candidate;
                self.set_now()?;
            }

            if self
                .timers
                .earliest_due()
                .is_some_and(|due| due <= self.now_ms)
            {
                self.fire_due_timers(&mut report)?;
            }

            let frame_here = !self.raf_pending.is_empty()
                && self.is_frame_boundary(self.now_ms)
                && self.last_frame_time != Some(self.now_ms);
            if frame_here {
                self.run_frame_callbacks(&mut report)?;
                self.last_frame_time = Some(self.now_ms);
            }

            let due_after = self
                .timers
                .earliest_due()
                .is_some_and(|due| due <= self.now_ms);
            let frame_after = !self.raf_pending.is_empty()
                && self.is_frame_boundary(self.now_ms)
                && self.last_frame_time != Some(self.now_ms);
            if candidate >= target_ms && !due_after && !frame_after {
                break;
            }
        }

        self.now_ms = target_ms;
        self.set_now()?;
        report.frame_index = self.frame_index();

        let mut trailing = EventReport::default();
        self.pump_events_into(&mut trailing)?;
        report.events = report.events.saturating_add(trailing.dispatched);
        Ok(report)
    }

    /// Pump callbacks and events due at the current virtual time.
    pub fn pump(&mut self) -> Result<PumpReport, JsError> {
        self.advance_to(self.now_ms)
    }

    /// Advance to the next virtual frame boundary and run that frame's queued
    /// animation-frame callbacks.
    pub fn run_next_frame(&mut self) -> Result<PumpReport, JsError> {
        let target = self.next_frame_time();
        self.advance_to(target)
    }

    /// Queue an event for deterministic dispatch without pumping it yet.
    pub fn queue_event(&mut self, node: &NodeId, kind: &str) -> Result<(), JsError> {
        validate_event_kind(kind)?;
        if !self.known_nodes.contains(node) {
            return Err(HostError::invalid_node(node).into());
        }
        if self.events.len() >= self.config.limits.max_events {
            return Err(JsError::budget(
                BudgetResource::Events,
                self.config.limits.max_events,
            ));
        }
        self.events.push_back(PendingEvent {
            node: node.clone(),
            kind: kind.to_owned(),
        });
        Ok(())
    }

    /// Queue and dispatch an event. Nested events queued by listeners run after
    /// the current event, in FIFO order.
    pub fn dispatch_event(&mut self, node: &NodeId, kind: &str) -> Result<EventReport, JsError> {
        self.queue_event(node, kind)?;
        let mut report = EventReport::default();
        self.pump_events_into(&mut report)?;
        Ok(report)
    }

    /// Dispatch every queued event, in FIFO order.
    pub fn pump_events(&mut self) -> Result<EventReport, JsError> {
        let mut report = EventReport::default();
        self.pump_events_into(&mut report)?;
        Ok(report)
    }

    fn eval_prelude(&mut self) -> Result<(), JsError> {
        self.context
            .eval(Source::from_bytes(PRELUDE.as_bytes()))
            .map(|_| ())
            .map_err(|error| JsError::Internal(format!("JavaScript prelude failed: {error}")))
    }

    fn install_bridge(&mut self, snapshot: &HostSnapshot) -> Result<(), JsError> {
        let snapshot_json = serde_json::to_string(snapshot)
            .map_err(|error| JsError::Internal(format!("snapshot serialization failed: {error}")))?;
        let limits = &self.config.limits;
        let config_json = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "seed": self.config.seed.to_string(),
            "start_time_ms": self.config.start_time_ms,
            "max_ops": limits.max_operations_per_unit,
            "max_console": limits.max_console_entries,
            "max_console_bytes": limits.max_console_message_bytes,
            "max_text": limits.max_text_bytes,
            "max_attr": limits.max_attribute_bytes,
            "max_class": limits.max_class_name_bytes,
            "max_nodes": limits.max_nodes,
            "max_timers": limits.max_timers,
            "max_timer_delay": limits.max_timer_delay_ms,
            "max_raf": limits.max_animation_frames,
            "max_events": limits.max_events,
            "max_output": limits.max_host_output_bytes,
        })
        .to_string();

        self.call_internal(
            "install",
            &[
                JsValue::from(JsString::from(snapshot_json)),
                JsValue::from(JsString::from(config_json)),
            ],
        )?;
        Ok(())
    }

    fn set_now(&mut self) -> Result<(), JsError> {
        let value = JsValue::from(self.now_ms);
        self.call_internal("setNow", &[value])?;
        Ok(())
    }

    fn wall_start(&self) -> Option<Instant> {
        self.config.wall_time_budget_ms.map(|_| Instant::now())
    }

    fn finish_unit(
        &mut self,
        result: Result<JsValue, JsError>,
        started: Option<Instant>,
    ) -> Result<JsValue, JsError> {
        self.context.run_jobs();
        let jobs_overflow = self.job_queue.take_overflow();

        let limit = self.take_limit_hit();
        let drained = self.drain_ops();

        match limit {
            Ok(Some(error)) => return Err(error),
            Err(error) => return Err(error),
            Ok(None) => {}
        }
        if jobs_overflow {
            return Err(JsError::budget(
                BudgetResource::Jobs,
                self.config.limits.max_jobs_per_turn,
            ));
        }
        drained?;

        if let (Some(start), Some(limit_ms)) = (started, self.config.wall_time_budget_ms) {
            if start.elapsed().as_millis() > u128::from(limit_ms) {
                return Err(JsError::budget_u64(
                    BudgetResource::WallTime,
                    limit_ms,
                ));
            }
        }

        result
    }

    fn script_result(&mut self, value: &JsValue) -> Result<ScriptResult, JsError> {
        let display = value.display().to_string();
        if display.len() > self.config.limits.max_result_bytes {
            return Err(JsError::budget(
                BudgetResource::ResultBytes,
                self.config.limits.max_result_bytes,
            ));
        }
        let json = json_summary(value);
        if let Some(value) = &json {
            let size = serde_json::to_string(value)
                .map(|text| text.len())
                .unwrap_or(usize::MAX);
            if size > self.config.limits.max_result_bytes {
                return Err(JsError::budget(
                    BudgetResource::ResultBytes,
                    self.config.limits.max_result_bytes,
                ));
            }
        }
        Ok(ScriptResult { json, display })
    }

    fn take_limit_hit(&mut self) -> Result<Option<JsError>, JsError> {
        let value = self.call_internal("limitHit", &[])?;
        let Some(text) = value.as_string() else {
            return Err(JsError::ProtocolError(
                "limitHit did not return a string".to_owned(),
            ));
        };
        let kind = text.to_std_string_escaped();
        if kind.is_empty() {
            return Ok(None);
        }
        let limits = &self.config.limits;
        let error = match kind.as_str() {
            "operations" => JsError::budget(BudgetResource::Operations, limits.max_operations_per_unit),
            "console" => JsError::budget(BudgetResource::ConsoleEntries, limits.max_console_entries),
            "text" => JsError::budget(BudgetResource::TextBytes, limits.max_text_bytes),
            "attribute" => {
                JsError::budget(BudgetResource::AttributeBytes, limits.max_attribute_bytes)
            }
            "timers" => JsError::budget(BudgetResource::Timers, limits.max_timers),
            "raf" => JsError::budget(
                BudgetResource::AnimationFrames,
                limits.max_animation_frames,
            ),
            "events" => JsError::budget(BudgetResource::Events, limits.max_events),
            "nodes" => JsError::budget(BudgetResource::Nodes, limits.max_nodes),
            "output" => JsError::budget(
                BudgetResource::HostOutputBytes,
                limits.max_host_output_bytes,
            ),
            other => {
                return Err(JsError::ProtocolError(format!(
                    "unknown JavaScript limit marker `{other}`"
                )));
            }
        };
        Ok(Some(error))
    }

    fn call_internal(&mut self, method: &str, args: &[JsValue]) -> Result<JsValue, JsError> {
        let global = self.context.global_object();
        let bridge = global
            .get(js_string!("__ninocut_internal"), &mut self.context)
            .map_err(|error| {
                JsError::Internal(format!("internal bridge is unavailable: {error}"))
            })?;
        let bridge = bridge.as_object().ok_or_else(|| {
            JsError::Internal("internal bridge is not an object".to_owned())
        })?;
        let function = bridge
            .get(JsString::from(method), &mut self.context)
            .map_err(|error| {
                JsError::Internal(format!("internal bridge method `{method}` failed: {error}"))
            })?;
        let callable = function
            .as_callable()
            .ok_or_else(|| {
                JsError::Internal(format!("internal bridge method `{method}` is not callable"))
            })?
            .clone();
        callable
            .call(&JsValue::undefined(), args, &mut self.context)
            .map_err(|error| map_boa_error(&error, &self.config.limits))
    }

    fn drain_ops(&mut self) -> Result<usize, JsError> {
        let value = self.call_internal("drain", &[])?;
        let Some(text) = value.as_string() else {
            return Err(JsError::ProtocolError(
                "drain did not return a JSON string".to_owned(),
            ));
        };
        let payload = text.to_std_string_escaped();
        if payload.len() > self.config.limits.max_host_output_bytes {
            return Err(JsError::budget(
                BudgetResource::HostOutputBytes,
                self.config.limits.max_host_output_bytes,
            ));
        }
        let ops: Vec<RawOp> = if payload.trim() == "[]" || payload.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&payload).map_err(|error| {
                JsError::ProtocolError(format!("malformed host operation payload: {error}"))
            })?
        };
        if ops.len() > self.config.limits.max_operations_per_unit {
            return Err(JsError::budget(
                BudgetResource::Operations,
                self.config.limits.max_operations_per_unit,
            ));
        }

        let mut console_in_unit = 0_usize;
        let count = ops.len();
        for op in ops {
            self.apply_op(op, &mut console_in_unit)?;
        }
        Ok(count)
    }

    fn apply_op(&mut self, op: RawOp, console_in_unit: &mut usize) -> Result<(), JsError> {
        match op {
            RawOp::Console { level, text } => {
                let Some(level) = ConsoleLevel::parse(&level) else {
                    return Err(JsError::ProtocolError(format!(
                        "unknown console level `{level}`"
                    )));
                };
                if text.len() > self.config.limits.max_console_message_bytes {
                    return Err(JsError::budget(
                        BudgetResource::ConsoleMessageBytes,
                        self.config.limits.max_console_message_bytes,
                    ));
                }
                *console_in_unit = console_in_unit.saturating_add(1);
                if *console_in_unit > self.config.limits.max_console_entries {
                    return Err(JsError::budget(
                        BudgetResource::ConsoleEntries,
                        self.config.limits.max_console_entries,
                    ));
                }
                if self.console.len() >= self.config.limits.max_console_entries {
                    return Err(JsError::budget(
                        BudgetResource::ConsoleEntries,
                        self.config.limits.max_console_entries,
                    ));
                }
                self.console.push(ConsoleEntry {
                    level,
                    message: text,
                    timestamp_ms: self.now_ms,
                });
                Ok(())
            }
            RawOp::SetText { id, text } => {
                let id = self.resolve_node(&id)?;
                if text.len() > self.config.limits.max_text_bytes {
                    return Err(JsError::budget(
                        BudgetResource::TextBytes,
                        self.config.limits.max_text_bytes,
                    ));
                }
                self.host.set_text(&id, &text)?;
                self.record_mutation()
            }
            RawOp::SetAttribute { id, name, value } => {
                let id = self.resolve_node(&id)?;
                validate_attribute_name(&name)?;
                if value.len() > self.config.limits.max_attribute_bytes {
                    return Err(JsError::budget(
                        BudgetResource::AttributeBytes,
                        self.config.limits.max_attribute_bytes,
                    ));
                }
                self.host.set_attribute(&id, &name, Some(&value))?;
                self.record_mutation()
            }
            RawOp::RemoveAttribute { id, name } => {
                let id = self.resolve_node(&id)?;
                validate_attribute_name(&name)?;
                self.host.set_attribute(&id, &name, None)?;
                self.record_mutation()
            }
            RawOp::SetStyle {
                id,
                property,
                value,
            } => {
                let id = self.resolve_node(&id)?;
                validate_style_name(&property)?;
                if value.len() > self.config.limits.max_attribute_bytes {
                    return Err(JsError::budget(
                        BudgetResource::AttributeBytes,
                        self.config.limits.max_attribute_bytes,
                    ));
                }
                self.host.set_style(&id, &property, Some(&value))?;
                self.record_mutation()
            }
            RawOp::RemoveStyle { id, property } => {
                let id = self.resolve_node(&id)?;
                validate_style_name(&property)?;
                self.host.set_style(&id, &property, None)?;
                self.record_mutation()
            }
            RawOp::AddClass { id, class } => {
                let id = self.resolve_node(&id)?;
                validate_class_name(&class, self.config.limits.max_class_name_bytes)?;
                self.host.add_class(&id, &class)?;
                self.record_mutation()
            }
            RawOp::RemoveClass { id, class } => {
                let id = self.resolve_node(&id)?;
                validate_class_name(&class, self.config.limits.max_class_name_bytes)?;
                self.host.remove_class(&id, &class)?;
                self.record_mutation()
            }
            RawOp::Redraw => {
                self.host.request_redraw()?;
                self.record_redraw();
                Ok(())
            }
            RawOp::TimerAdd {
                id,
                delay_ms,
                repeat,
            } => {
                if id == 0 {
                    return Err(JsError::ProtocolError(
                        "timer id must be greater than zero".to_owned(),
                    ));
                }
                if self.timers.len() >= self.config.limits.max_timers {
                    return Err(JsError::budget(
                        BudgetResource::Timers,
                        self.config.limits.max_timers,
                    ));
                }
                let delay = delay_ms.min(self.config.limits.max_timer_delay_ms);
                let repeat_ms = repeat.then(|| delay.max(1));
                let sequence = self.next_sequence;
                self.next_sequence = self.next_sequence.saturating_add(1);
                if !self
                    .timers
                    .insert(id, self.now_ms.saturating_add(delay), repeat_ms, sequence)
                {
                    return Err(JsError::ProtocolError(format!(
                        "timer id {id} is already scheduled"
                    )));
                }
                Ok(())
            }
            RawOp::TimerClear { id } => {
                self.timers.remove(id);
                Ok(())
            }
            RawOp::RafAdd { id } => {
                if self.raf_pending.len() >= self.config.limits.max_animation_frames {
                    return Err(JsError::budget(
                        BudgetResource::AnimationFrames,
                        self.config.limits.max_animation_frames,
                    ));
                }
                self.raf_pending.push_back(id);
                Ok(())
            }
            RawOp::RafCancel { id } => {
                self.raf_pending.retain(|pending| *pending != id);
                Ok(())
            }
        }
    }

    fn resolve_node(&self, raw: &str) -> Result<NodeId, JsError> {
        let id = NodeId::new(raw)?;
        if !self.known_nodes.contains(&id) {
            return Err(HostError::invalid_node(&id).into());
        }
        Ok(id)
    }

    fn record_mutation(&mut self) -> Result<(), JsError> {
        self.changes.host_mutations = self.changes.host_mutations.saturating_add(1);
        self.changes.revision = self.changes.revision.saturating_add(1);
        self.changes.dirty = true;
        self.host.request_redraw()?;
        self.changes.redraw_requests = self.changes.redraw_requests.saturating_add(1);
        Ok(())
    }

    fn record_redraw(&mut self) {
        self.changes.revision = self.changes.revision.saturating_add(1);
        self.changes.redraw_requests = self.changes.redraw_requests.saturating_add(1);
        self.changes.dirty = true;
    }

    fn fire_due_timers(&mut self, report: &mut PumpReport) -> Result<(), JsError> {
        loop {
            let Some(due) = self.timers.earliest_due() else {
                break;
            };
            if due > self.now_ms {
                break;
            }
            if report.callbacks >= self.config.limits.max_callbacks_per_pump as u64 {
                return Err(JsError::budget(
                    BudgetResource::Callbacks,
                    self.config.limits.max_callbacks_per_pump,
                ));
            }
            let Some(timer) = self.timers.pop_earliest() else {
                break;
            };
            if let Some(interval) = timer.repeat_ms {
                let next_due = due.saturating_add(interval);
                if !self
                    .timers
                    .insert(timer.id, next_due, Some(interval), timer.sequence)
                {
                    return Err(JsError::Internal(format!(
                        "could not reschedule interval {}",
                        timer.id
                    )));
                }
            }
            self.invoke_timer(timer.id, timer.repeat_ms.is_some(), report)?;
        }
        Ok(())
    }

    fn invoke_timer(
        &mut self,
        id: u64,
        repeating: bool,
        report: &mut PumpReport,
    ) -> Result<(), JsError> {
        self.set_now()?;
        let method = if repeating {
            "invokeInterval"
        } else {
            "invokeTimeout"
        };
        let result = self.call_internal(method, &[JsValue::from(id)]);
        let invoked = matches!(&result, Ok(JsValue::Boolean(true)));
        report.callbacks = report.callbacks.saturating_add(1);
        self.finish_unit(result, None)?;
        if invoked {
            report.timers_fired = report.timers_fired.saturating_add(1);
        }
        Ok(())
    }

    fn run_frame_callbacks(&mut self, report: &mut PumpReport) -> Result<(), JsError> {
        let callbacks = std::mem::take(&mut self.raf_pending);
        if callbacks.is_empty() {
            return Ok(());
        }
        report.frames = report.frames.saturating_add(1);
        let timestamp = self.now_ms;
        for id in callbacks {
            if report.callbacks >= self.config.limits.max_callbacks_per_pump as u64 {
                return Err(JsError::budget(
                    BudgetResource::Callbacks,
                    self.config.limits.max_callbacks_per_pump,
                ));
            }
            self.set_now()?;
            let result = self.call_internal(
                "invokeRaf",
                &[JsValue::from(id), JsValue::from(timestamp)],
            );
            let invoked = matches!(&result, Ok(JsValue::Boolean(true)));
            report.callbacks = report.callbacks.saturating_add(1);
            self.finish_unit(result, None)?;
            if invoked {
                report.raf_callbacks = report.raf_callbacks.saturating_add(1);
            }
        }
        Ok(())
    }

    fn next_frame_time(&self) -> u64 {
        let interval = self.config.frame_interval_ms.max(1);
        let start = self.config.start_time_ms;
        let elapsed = self.now_ms.saturating_sub(start);
        let remainder = elapsed % interval;
        if remainder == 0 {
            self.now_ms.saturating_add(interval)
        } else {
            self.now_ms.saturating_add(interval - remainder)
        }
    }

    fn is_frame_boundary(&self, time_ms: u64) -> bool {
        let interval = self.config.frame_interval_ms.max(1);
        let start = self.config.start_time_ms;
        time_ms > start && time_ms.saturating_sub(start) % interval == 0
    }

    fn pump_events_into(&mut self, report: &mut EventReport) -> Result<(), JsError> {
        loop {
            if self.events.is_empty() {
                break;
            }
            if report.dispatched >= self.config.limits.max_events_per_pump as u64 {
                return Err(JsError::budget(
                    BudgetResource::Events,
                    self.config.limits.max_events_per_pump,
                ));
            }
            let Some(event) = self.events.pop_front() else {
                break;
            };
            self.set_now()?;
            let result = self.call_internal(
                "dispatch",
                &[
                    JsValue::from(JsString::from(event.node.as_str())),
                    JsValue::from(JsString::from(event.kind.as_str())),
                ],
            );
            let handlers = match &result {
                Ok(value) => value.as_number().map_or(0, |value| value.max(0.0) as u64),
                Err(_) => 0,
            };
            self.finish_unit(result, None)?;

            let host_event = HostEvent::new(event.kind, self.now_ms);
            self.host.dispatch_event(&event.node, &host_event)?;
            report.dispatched = report.dispatched.saturating_add(1);
            report.handlers = report.handlers.saturating_add(handlers);
            report.host_dispatches = report.host_dispatches.saturating_add(1);
        }
        Ok(())
    }
}

/// Bounded, getter-free JSON summary of a script result.
///
/// Boa's `JsValue::to_json` walks object properties without cycle detection and
/// can overflow the stack on a self-referential result. This converter reads
/// data descriptors directly (never accessors or `toJSON`), tracks visited
/// objects, and caps depth and node count.
fn json_summary(value: &JsValue) -> Option<Value> {
    let mut seen = Vec::new();
    let mut budget = 4096_usize;
    json_summary_inner(value, 0, &mut seen, &mut budget)
}

fn json_summary_inner(
    value: &JsValue,
    depth: usize,
    seen: &mut Vec<JsObject>,
    budget: &mut usize,
) -> Option<Value> {
    if depth > 32 || *budget == 0 {
        return None;
    }
    *budget = budget.saturating_sub(1);

    match value {
        JsValue::Null => Some(Value::Null),
        JsValue::Boolean(value) => Some(Value::Bool(*value)),
        JsValue::String(value) => Some(Value::String(value.to_std_string_escaped())),
        JsValue::Undefined | JsValue::Symbol(_) | JsValue::BigInt(_) => None,
        JsValue::Object(object) => object_summary(object, depth, seen, budget),
        _ => number_summary(value.as_number()?),
    }
}

fn number_summary(number: f64) -> Option<Value> {
    if !number.is_finite() {
        return None;
    }
    if number.fract() == 0.0
        && number >= i64::MIN as f64
        && number <= i64::MAX as f64
    {
        return Some(Value::Number(serde_json::Number::from(number as i64)));
    }
    serde_json::Number::from_f64(number).map(Value::Number)
}

fn object_summary(
    object: &JsObject,
    depth: usize,
    seen: &mut Vec<JsObject>,
    budget: &mut usize,
) -> Option<Value> {
    if object.is_callable() || seen.contains(object) {
        return None;
    }
    let borrowed = object.try_borrow().ok()?;
    let properties = borrowed.properties();
    let array_length = if object.is_array() {
        Some(
            properties
                .get(&PropertyKey::from(js_string!("length")))
                .and_then(|descriptor| descriptor.value().and_then(JsValue::as_number))
                .map_or(0_usize, |length| {
                    if length.is_finite() && length > 0.0 {
                        length.min(4096.0) as usize
                    } else {
                        0
                    }
                }),
        )
    } else {
        None
    };

    seen.push(object.clone());
    let result = if let Some(length) = array_length {
        let mut array = Vec::with_capacity(length.min(*budget));
        for index in 0..length {
            let key = PropertyKey::from(index as u64);
            let Some(descriptor) = properties.get(&key) else {
                array.push(Value::Null);
                continue;
            };
            let Some(element) = descriptor.value() else {
                array.push(Value::Null);
                continue;
            };
            array.push(
                json_summary_inner(element, depth + 1, seen, budget).unwrap_or(Value::Null),
            );
        }
        Value::Array(array)
    } else {
        let mut map = Map::new();
        let mut keys: Vec<PropertyKey> = properties
            .index_property_keys()
            .map(|index| PropertyKey::from(u64::from(index)))
            .collect();
        keys.extend(borrowed.shape().keys());
        for key in keys {
            let name = match &key {
                PropertyKey::String(value) => value.to_std_string_escaped(),
                PropertyKey::Index(value) => value.get().to_string(),
                PropertyKey::Symbol(_) => continue,
            };
            let Some(descriptor) = properties.get(&key) else {
                continue;
            };
            let Some(property) = descriptor.value() else {
                continue;
            };
            if let Some(summary) = json_summary_inner(property, depth + 1, seen, budget) {
                map.insert(name, summary);
            }
        }
        Value::Object(map)
    };
    seen.pop();
    Some(result)
}

fn map_boa_error(error: &BoaError, limits: &ResourceLimits) -> JsError {
    if let Some(native) = error.as_native() {
        let message = native.message().to_owned();
        if native.is_runtime_limit() {
            let lower = message.to_ascii_lowercase();
            let (resource, limit) = if lower.contains("loop") {
                (
                    BudgetResource::LoopIterations,
                    limits.max_loop_iterations,
                )
            } else if lower.contains("recursive") {
                (
                    BudgetResource::RecursionDepth,
                    limits.max_recursion_depth as u64,
                )
            } else {
                (
                    BudgetResource::StackEntries,
                    limits.max_stack_size as u64,
                )
            };
            return JsError::BudgetExceeded { resource, limit };
        }
    }
    JsError::ExecutionError(error.to_string())
}

fn validate_snapshot(snapshot: &HostSnapshot, limits: &ResourceLimits) -> Result<(), JsError> {
    snapshot.validate_structure()?;
    if snapshot.nodes.len() > limits.max_nodes {
        return Err(JsError::budget(BudgetResource::Nodes, limits.max_nodes));
    }
    for node in &snapshot.nodes {
        if node.tag.trim().is_empty() || node.tag.len() > 64 {
            return Err(HostError::invalid_snapshot(format!(
                "element `{}` has an invalid tag",
                node.id
            ))
            .into());
        }
        if node.text.len() > limits.max_text_bytes {
            return Err(JsError::budget(
                BudgetResource::TextBytes,
                limits.max_text_bytes,
            ));
        }
        if node.attributes.len() > 64 || node.styles.len() > 64 {
            return Err(HostError::invalid_snapshot(format!(
                "element `{}` has too many attributes or styles",
                node.id
            ))
            .into());
        }
        for (name, value) in &node.attributes {
            validate_attribute_name(&name.to_ascii_lowercase())?;
            if value.len() > limits.max_attribute_bytes {
                return Err(JsError::budget(
                    BudgetResource::AttributeBytes,
                    limits.max_attribute_bytes,
                ));
            }
        }
        for (property, value) in &node.styles {
            validate_style_name(&property.to_ascii_lowercase())?;
            if value.len() > limits.max_attribute_bytes {
                return Err(JsError::budget(
                    BudgetResource::AttributeBytes,
                    limits.max_attribute_bytes,
                ));
            }
        }
        if node.classes.len() > 256 {
            return Err(HostError::invalid_snapshot(format!(
                "element `{}` has too many classes",
                node.id
            ))
            .into());
        }
        for class in &node.classes {
            validate_class_name(class, limits.max_class_name_bytes)?;
        }
    }
    Ok(())
}

fn validate_attribute_name(name: &str) -> Result<(), JsError> {
    let bytes = name.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_' || bytes[0] == b':')
        && bytes[1..].iter().all(|byte| {
            byte.is_ascii_alphanumeric()
                || *byte == b'_'
                || *byte == b'-'
                || *byte == b':'
                || *byte == b'.'
        });
    if valid {
        Ok(())
    } else {
        Err(HostError::invalid_name("attribute", name).into())
    }
}

fn validate_style_name(name: &str) -> Result<(), JsError> {
    let bytes = name.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'-')
        && bytes[1..].iter().all(|byte| {
            byte.is_ascii_alphanumeric() || *byte == b'-'
        });
    if valid {
        Ok(())
    } else {
        Err(HostError::invalid_name("style property", name).into())
    }
}

fn validate_class_name(name: &str, max_bytes: usize) -> Result<(), JsError> {
    if name.is_empty()
        || name.len() > max_bytes
        || name.chars().any(char::is_whitespace)
        || name.chars().any(char::is_control)
    {
        return Err(HostError::invalid_name("class", name).into());
    }
    Ok(())
}

fn validate_event_kind(kind: &str) -> Result<(), JsError> {
    let valid = !kind.is_empty()
        && kind.len() <= 64
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(HostError::invalid_name("event type", kind).into())
    }
}