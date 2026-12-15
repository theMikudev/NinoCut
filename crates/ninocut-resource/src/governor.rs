//! Deterministic admission, queueing, throttling, and frame-cache eviction.
//!
//! The governor never probes hardware. It evaluates the configured budget
//! against the most recently injected [`ResourceSnapshot`]. Decisions are
//! explicit values so callers and agents can log or serialize them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::budget::{ResourceSnapshot, TaskDemand};
use crate::config::GovernorConfig;
use crate::error::{GovernorError, ResourceKind};
use crate::ids::{CacheEntryId, TaskId};

/// Result type used by governor operations.
pub type GovernorResult<T> = Result<T, GovernorError>;

/// Whether a submitted task was admitted, queued, or rejected outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionOutcome {
    Admit,
    Queue,
    Reject,
}

/// Machine-readable explanation attached to a governor decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionReason {
    /// The task fit immediately.
    Fits,
    /// The task fit after frame-cache eviction.
    FitsAfterEviction,
    /// The task waits for the concurrent-job limit.
    QueuedForConcurrency,
    /// The task waits for the concurrent-GPU-job limit.
    QueuedForGpuJobs,
    /// The task waits for CPU threads under the measured load.
    QueuedForCpu,
    /// The task waits for RAM.
    QueuedForRam,
    /// The task waits for aggregate GPU memory.
    QueuedForGpuMemory,
    /// The task waits for its pinned GPU device's memory.
    QueuedForDeviceMemory,
    /// The demand can never fit in the configured budget.
    ExceedsConfiguredBudget,
}

/// Resource limits and usage observed when a decision was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitReport {
    pub cpu_threads_budget: u16,
    pub cpu_threads_usable: u16,
    pub cpu_threads_used: u16,
    pub ram_bytes_budget: u64,
    pub ram_bytes_usable: u64,
    pub ram_bytes_used: u64,
    pub gpu_bytes_budget: u64,
    pub gpu_bytes_usable: u64,
    pub gpu_bytes_used: u64,
    pub cache_bytes_limit: u64,
    pub cache_bytes_used: u64,
    pub max_concurrent_jobs: u16,
    pub active_jobs: u16,
    pub max_gpu_jobs: u16,
    pub active_gpu_jobs: u16,
}

/// Machine-readable result of submitting or pumping one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernorDecision {
    pub task_id: TaskId,
    pub outcome: DecisionOutcome,
    pub reason: DecisionReason,
    pub demand: TaskDemand,
    pub limits: LimitReport,
    /// Cache entries evicted to make room, in eviction order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evicted: Vec<CacheEntry>,
    /// Zero-based position in the retry queue when the outcome is `queue`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_position: Option<usize>,
}

/// One resident frame-cache entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub id: CacheEntryId,
    /// Resident bytes.
    pub bytes: u64,
    /// Lower weights are evicted first.
    pub weight: u32,
    /// Monotonic insertion sequence used as the FIFO tie-break.
    pub inserted_at: u64,
}

/// Result of a successful cache insertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheInsertion {
    pub entry: CacheEntry,
    /// Entries evicted to make room, in eviction order.
    pub evicted: Vec<CacheEntry>,
}

/// Current governed usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernorUsage {
    /// RAM held by admitted tasks.
    pub task_ram_bytes: u64,
    /// RAM held by the frame cache.
    pub cache_bytes: u64,
    /// Total tracked RAM.
    pub ram_bytes: u64,
    /// Aggregate GPU memory held by admitted tasks.
    pub gpu_bytes: u64,
    /// CPU threads held by admitted tasks.
    pub cpu_threads: u16,
    /// Admitted tasks.
    pub active_jobs: u16,
    /// Admitted tasks holding GPU memory.
    pub active_gpu_jobs: u16,
}

/// A queued task as reported to callers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedTaskView {
    pub task_id: TaskId,
    pub demand: TaskDemand,
    /// Zero-based retry position, ordered by priority then insertion.
    pub position: usize,
}

#[derive(Debug, Clone)]
struct ActiveTask {
    demand: TaskDemand,
}

#[derive(Debug, Clone)]
struct QueueEntry {
    task_id: TaskId,
    demand: TaskDemand,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FitBlocker {
    Concurrency,
    GpuJobs,
    Cpu,
    Ram,
    Gpu,
    Device,
}

/// Deterministic resource governor.
///
/// State is entirely in memory. The governor is not a thread-safe handle; the
/// owner serializes calls. All iteration uses ordered maps or explicit
/// sequence numbers so repeated inputs produce identical decisions.
pub struct Governor {
    config: GovernorConfig,
    snapshot: ResourceSnapshot,
    active: BTreeMap<TaskId, ActiveTask>,
    queue: Vec<QueueEntry>,
    cache: Vec<CacheEntry>,
    task_ram_bytes: u64,
    cache_bytes: u64,
    gpu_bytes: u64,
    cpu_threads: u16,
    gpu_jobs: u16,
    device_usage: BTreeMap<u32, u64>,
    next_sequence: u64,
}

impl Governor {
    /// Creates a governor with a fully available snapshot derived from the budget.
    pub fn new(config: GovernorConfig) -> GovernorResult<Self> {
        config.validate()?;
        let snapshot = ResourceSnapshot::from_budget(&config.budget);
        Ok(Self::assemble(config, snapshot))
    }

    /// Creates a governor with an explicit injected snapshot.
    pub fn with_snapshot(
        config: GovernorConfig,
        snapshot: ResourceSnapshot,
    ) -> GovernorResult<Self> {
        config.validate()?;
        snapshot.validate()?;
        Ok(Self::assemble(config, snapshot))
    }

    fn assemble(config: GovernorConfig, snapshot: ResourceSnapshot) -> Self {
        Self {
            config,
            snapshot,
            active: BTreeMap::new(),
            queue: Vec::new(),
            cache: Vec::new(),
            task_ram_bytes: 0,
            cache_bytes: 0,
            gpu_bytes: 0,
            cpu_threads: 0,
            gpu_jobs: 0,
            device_usage: BTreeMap::new(),
            next_sequence: 0,
        }
    }

    /// Borrows the active configuration.
    #[must_use]
    pub fn config(&self) -> &GovernorConfig {
        &self.config
    }

    /// Borrows the injected snapshot currently in use.
    #[must_use]
    pub fn snapshot(&self) -> &ResourceSnapshot {
        &self.snapshot
    }

    /// Replaces the injected snapshot after validating it.
    ///
    /// Queued tasks are not retried automatically; call [`Governor::pump_queue`]
    /// after updating measurements.
    pub fn set_snapshot(&mut self, snapshot: ResourceSnapshot) -> GovernorResult<()> {
        snapshot.validate()?;
        self.snapshot = snapshot;
        Ok(())
    }

    /// CPU threads usable after budget reserves and measured load.
    #[must_use]
    pub fn cpu_capacity(&self) -> u16 {
        self.snapshot
            .cpu_threads_usable(self.config.budget.effective_cpu_threads())
    }

    /// RAM usable by tasks plus cache: the smaller of budget and snapshot.
    #[must_use]
    pub fn ram_capacity(&self) -> u64 {
        self.config
            .budget
            .effective_ram_bytes()
            .min(self.snapshot.available_ram_bytes)
    }

    /// Aggregate GPU memory usable by tasks.
    #[must_use]
    pub fn gpu_capacity(&self) -> u64 {
        if self.config.budget.devices.is_empty() {
            return 0;
        }
        let free = self.config.budget.devices.iter().fold(0u64, |total, device| {
            total.saturating_add(self.device_capacity(device.id).unwrap_or(0))
        });
        self.config.budget.effective_gpu_bytes().min(free)
    }

    /// Usable memory of one declared device, or `None` when undeclared.
    #[must_use]
    pub fn device_capacity(&self, id: u32) -> Option<u64> {
        let device = self.config.budget.device(id)?;
        let free = self.snapshot.device_free_bytes(id)?;
        Some(self.config.budget.effective_device_bytes(device).min(free))
    }

    /// Current governed usage.
    #[must_use]
    pub fn usage(&self) -> GovernorUsage {
        GovernorUsage {
            task_ram_bytes: self.task_ram_bytes,
            cache_bytes: self.cache_bytes,
            ram_bytes: self.ram_bytes(),
            gpu_bytes: self.gpu_bytes,
            cpu_threads: self.cpu_threads,
            active_jobs: self.active_jobs(),
            active_gpu_jobs: self.gpu_jobs,
        }
    }

    /// Admitted tasks in stable identifier order.
    pub fn active_tasks(&self) -> impl Iterator<Item = (&TaskId, &TaskDemand)> + '_ {
        self.active
            .iter()
            .map(|(task_id, task)| (task_id, &task.demand))
    }

    /// Number of admitted tasks.
    #[must_use]
    pub fn active_jobs(&self) -> u16 {
        u16::try_from(self.active.len()).unwrap_or(u16::MAX)
    }

    /// Number of queued tasks.
    #[must_use]
    pub fn queued_jobs(&self) -> usize {
        self.queue.len()
    }

    /// Queued tasks in retry order.
    #[must_use]
    pub fn queued_tasks(&self) -> Vec<QueuedTaskView> {
        self.queue_order()
            .into_iter()
            .enumerate()
            .map(|(position, index)| {
                let entry = &self.queue[index];
                QueuedTaskView {
                    task_id: entry.task_id.clone(),
                    demand: entry.demand.clone(),
                    position,
                }
            })
            .collect()
    }

    /// Zero-based retry position of a queued task.
    #[must_use]
    pub fn queue_position(&self, task_id: &TaskId) -> Option<usize> {
        self.queue_order()
            .iter()
            .position(|&index| &self.queue[index].task_id == task_id)
    }

    /// Resident cache entries in insertion order.
    #[must_use]
    pub fn cache_entries(&self) -> &[CacheEntry] {
        &self.cache
    }

    /// Resident cache bytes.
    #[must_use]
    pub fn cache_bytes(&self) -> u64 {
        self.cache_bytes
    }

    /// Configured frame-cache ceiling.
    #[must_use]
    pub fn frame_cache_limit(&self) -> u64 {
        self.config.limits.max_frame_cache_bytes
    }

    /// Submits a task and returns a deterministic admission decision.
    ///
    /// A demand larger than the configured budget is rejected permanently.
    /// A demand that fits the budget but not the current snapshot is queued.
    /// Only RAM pressure may evict cache entries; GPU and CPU pressure never
    /// evict admitted tasks.
    pub fn submit(
        &mut self,
        task_id: impl Into<TaskId>,
        demand: TaskDemand,
    ) -> GovernorResult<GovernorDecision> {
        let task_id = task_id.into();
        self.check_new_task(&task_id, &demand)?;

        if self.exceeds_hard_budget(&demand) {
            return Ok(self.decision(
                &task_id,
                &demand,
                DecisionOutcome::Reject,
                DecisionReason::ExceedsConfiguredBudget,
                Vec::new(),
                None,
            ));
        }

        match self.blocker(&demand) {
            None => {
                self.admit(task_id.clone(), demand.clone());
                Ok(self.decision(
                    &task_id,
                    &demand,
                    DecisionOutcome::Admit,
                    DecisionReason::Fits,
                    Vec::new(),
                    None,
                ))
            }
            Some(FitBlocker::Ram) => {
                if let Some(evicted) = self.evict_until_ram_fits(demand.ram_bytes) {
                    self.admit(task_id.clone(), demand.clone());
                    Ok(self.decision(
                        &task_id,
                        &demand,
                        DecisionOutcome::Admit,
                        DecisionReason::FitsAfterEviction,
                        evicted,
                        None,
                    ))
                } else {
                    let position = self.enqueue(task_id.clone(), demand.clone());
                    Ok(self.decision(
                        &task_id,
                        &demand,
                        DecisionOutcome::Queue,
                        DecisionReason::QueuedForRam,
                        Vec::new(),
                        Some(position),
                    ))
                }
            }
            Some(blocker) => {
                let position = self.enqueue(task_id.clone(), demand.clone());
                Ok(self.decision(
                    &task_id,
                    &demand,
                    DecisionOutcome::Queue,
                    queue_reason(blocker),
                    Vec::new(),
                    Some(position),
                ))
            }
        }
    }

    /// Removes an admitted task and frees its accounted resources.
    ///
    /// Released capacity is not reassigned automatically; call
    /// [`Governor::pump_queue`] to retry queued work.
    pub fn release(&mut self, task_id: &TaskId) -> GovernorResult<TaskDemand> {
        let task = self
            .active
            .remove(task_id)
            .ok_or_else(|| GovernorError::UnknownTask(task_id.clone()))?;
        self.task_ram_bytes = self.task_ram_bytes.saturating_sub(task.demand.ram_bytes);
        self.cpu_threads = self.cpu_threads.saturating_sub(task.demand.cpu_threads);
        if task.demand.gpu_bytes > 0 {
            self.gpu_bytes = self.gpu_bytes.saturating_sub(task.demand.gpu_bytes);
            self.gpu_jobs = self.gpu_jobs.saturating_sub(1);
            if let Some(device) = task.demand.device {
                if let Some(used) = self.device_usage.get_mut(&device) {
                    *used = used.saturating_sub(task.demand.gpu_bytes);
                    let empty = *used == 0;
                    if empty {
                        self.device_usage.remove(&device);
                    }
                }
            }
        }
        Ok(task.demand)
    }

    /// Attempts every queued task in priority then insertion order.
    ///
    /// Tasks that still cannot fit stay queued. Returned decisions are only
    /// admissions; callers can inspect [`Governor::queued_tasks`] afterward.
    #[must_use]
    pub fn pump_queue(&mut self) -> Vec<GovernorDecision> {
        let mut slots: Vec<Option<QueueEntry>> = std::mem::take(&mut self.queue)
            .into_iter()
            .map(Some)
            .collect();
        let mut order: Vec<usize> = (0..slots.len()).collect();
        order.sort_by_key(|&index| {
            slots[index]
                .as_ref()
                .map(|entry| (entry.demand.priority.rank(), entry.sequence))
                .unwrap_or((u8::MAX, u64::MAX))
        });

        let mut admitted = Vec::new();
        let mut remaining = Vec::new();
        for index in order {
            let slot = &mut slots[index];
            let Some(entry) = slot.take() else {
                continue;
            };
            if self.exceeds_hard_budget(&entry.demand) {
                remaining.push(entry);
                continue;
            }
            let plan = match self.blocker(&entry.demand) {
                None => Some((DecisionReason::Fits, Vec::new())),
                Some(FitBlocker::Ram) => self
                    .evict_until_ram_fits(entry.demand.ram_bytes)
                    .map(|evicted| (DecisionReason::FitsAfterEviction, evicted)),
                Some(_) => None,
            };
            if let Some((reason, evicted)) = plan {
                self.admit(entry.task_id.clone(), entry.demand.clone());
                admitted.push(self.decision(
                    &entry.task_id,
                    &entry.demand,
                    DecisionOutcome::Admit,
                    reason,
                    evicted,
                    None,
                ));
            } else {
                remaining.push(entry);
            }
        }
        self.queue = remaining;
        admitted
    }

    /// Inserts a frame-cache entry, evicting lowest-weight entries when needed.
    ///
    /// Eviction order is lowest weight first, then oldest insertion. Insertion
    /// never exceeds the frame-cache limit or the RAM capacity. If the entry
    /// cannot fit even after eviction, a typed error is returned and the cache
    /// is left unchanged except for entries already evicted by this call.
    pub fn insert_cache(
        &mut self,
        id: CacheEntryId,
        bytes: u64,
        weight: u32,
    ) -> GovernorResult<CacheInsertion> {
        if id.is_empty() {
            return Err(GovernorError::InvalidCacheEntry(
                "cache id must not be empty".to_owned(),
            ));
        }
        if bytes == 0 {
            return Err(GovernorError::InvalidCacheEntry(
                "cache bytes must be greater than zero".to_owned(),
            ));
        }
        let limit = self.config.limits.max_frame_cache_bytes;
        if bytes > limit {
            return Err(GovernorError::CacheEntryTooLarge {
                requested: bytes,
                limit,
            });
        }
        if self.cache.iter().any(|entry| entry.id == id) {
            return Err(GovernorError::DuplicateCacheEntry(id));
        }
        let capacity = self.ram_capacity();
        if self.task_ram_bytes.saturating_add(bytes) > capacity {
            return Err(GovernorError::InsufficientCapacity {
                resource: ResourceKind::Ram,
                requested: bytes,
                available: capacity.saturating_sub(self.task_ram_bytes),
            });
        }

        let mut evicted = Vec::new();
        while self
            .task_ram_bytes
            .saturating_add(self.cache_bytes)
            .saturating_add(bytes)
            > capacity
            || self.cache_bytes.saturating_add(bytes) > limit
        {
            let Some(index) = self.eviction_candidate() else {
                return Err(GovernorError::InsufficientCapacity {
                    resource: ResourceKind::Ram,
                    requested: bytes,
                    available: capacity.saturating_sub(self.task_ram_bytes),
                });
            };
            let entry = self.cache.remove(index);
            self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
            evicted.push(entry);
        }

        let entry = CacheEntry {
            id,
            bytes,
            weight,
            inserted_at: self.next_sequence,
        };
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.cache_bytes = self.cache_bytes.saturating_add(bytes);
        self.cache.push(entry.clone());
        Ok(CacheInsertion { entry, evicted })
    }

    /// Inserts a cache entry using an admitted task's configured eviction weight.
    pub fn insert_task_cache(
        &mut self,
        task_id: &TaskId,
        id: CacheEntryId,
        bytes: u64,
    ) -> GovernorResult<CacheInsertion> {
        let weight = self
            .active
            .get(task_id)
            .map(|task| task.demand.eviction_weight)
            .ok_or_else(|| GovernorError::UnknownTask(task_id.clone()))?;
        self.insert_cache(id, bytes, weight)
    }

    /// Removes one cache entry and frees its bytes.
    pub fn remove_cache(&mut self, id: &CacheEntryId) -> GovernorResult<CacheEntry> {
        let index = self
            .cache
            .iter()
            .position(|entry| &entry.id == id)
            .ok_or_else(|| GovernorError::UnknownCacheEntry(id.clone()))?;
        let entry = self.cache.remove(index);
        self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
        Ok(entry)
    }

    fn check_new_task(&self, task_id: &TaskId, demand: &TaskDemand) -> GovernorResult<()> {
        if task_id.is_empty() {
            return Err(GovernorError::InvalidTask(
                "task id must not be empty".to_owned(),
            ));
        }
        if self.active.contains_key(task_id)
            || self.queue.iter().any(|entry| &entry.task_id == task_id)
        {
            return Err(GovernorError::DuplicateTask(task_id.clone()));
        }
        demand.validate()?;
        if let Some(device) = demand
            .device
            .filter(|device| self.config.budget.device(*device).is_none())
        {
            return Err(GovernorError::UnknownDevice(device));
        }
        Ok(())
    }

    fn exceeds_hard_budget(&self, demand: &TaskDemand) -> bool {
        let budget = &self.config.budget;
        if demand.cpu_threads > budget.effective_cpu_threads() {
            return true;
        }
        if demand.ram_bytes > budget.effective_ram_bytes() {
            return true;
        }
        if demand.gpu_bytes > budget.effective_gpu_capacity() {
            return true;
        }
        if let Some(device_id) = demand.device {
            let Some(device) = budget.device(device_id) else {
                return true;
            };
            if demand.gpu_bytes > budget.effective_device_bytes(device) {
                return true;
            }
        }
        false
    }

    fn blocker(&self, demand: &TaskDemand) -> Option<FitBlocker> {
        let limits = &self.config.limits;
        if self.active.len() >= usize::from(limits.max_concurrent_jobs) {
            return Some(FitBlocker::Concurrency);
        }
        if demand.gpu_bytes > 0 && self.gpu_jobs >= limits.max_gpu_jobs {
            return Some(FitBlocker::GpuJobs);
        }
        if demand.cpu_threads > self.cpu_capacity().saturating_sub(self.cpu_threads) {
            return Some(FitBlocker::Cpu);
        }
        if demand.gpu_bytes > self.gpu_capacity().saturating_sub(self.gpu_bytes) {
            return Some(FitBlocker::Gpu);
        }
        if let Some(device_id) = demand.device {
            let capacity = self.device_capacity(device_id).unwrap_or(0);
            let used = self.device_usage.get(&device_id).copied().unwrap_or(0);
            if demand.gpu_bytes > capacity.saturating_sub(used) {
                return Some(FitBlocker::Device);
            }
        }
        if demand.ram_bytes > self.ram_capacity().saturating_sub(self.ram_bytes()) {
            return Some(FitBlocker::Ram);
        }
        None
    }

    fn admit(&mut self, task_id: TaskId, demand: TaskDemand) {
        self.task_ram_bytes = self.task_ram_bytes.saturating_add(demand.ram_bytes);
        self.cpu_threads = self.cpu_threads.saturating_add(demand.cpu_threads);
        if demand.gpu_bytes > 0 {
            self.gpu_bytes = self.gpu_bytes.saturating_add(demand.gpu_bytes);
            self.gpu_jobs = self.gpu_jobs.saturating_add(1);
            if let Some(device) = demand.device {
                let used = self.device_usage.entry(device).or_insert(0);
                *used = used.saturating_add(demand.gpu_bytes);
            }
        }
        self.active.insert(task_id, ActiveTask { demand });
    }

    fn enqueue(&mut self, task_id: TaskId, demand: TaskDemand) -> usize {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        self.queue.push(QueueEntry {
            task_id: task_id.clone(),
            demand,
            sequence,
        });
        self.queue_position(&task_id)
            .unwrap_or_else(|| self.queue.len().saturating_sub(1))
    }

    fn queue_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.queue.len()).collect();
        order.sort_by_key(|&index| {
            let entry = &self.queue[index];
            (entry.demand.priority.rank(), entry.sequence)
        });
        order
    }

    fn eviction_candidate(&self) -> Option<usize> {
        self.cache
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| (entry.weight, entry.inserted_at))
            .map(|(index, _)| index)
    }

    fn evict_until_ram_fits(&mut self, needed_ram: u64) -> Option<Vec<CacheEntry>> {
        let capacity = self.ram_capacity();
        if self.task_ram_bytes.saturating_add(needed_ram) > capacity {
            return None;
        }
        let mut evicted = Vec::new();
        while self
            .task_ram_bytes
            .saturating_add(self.cache_bytes)
            .saturating_add(needed_ram)
            > capacity
        {
            let index = self.eviction_candidate()?;
            let entry = self.cache.remove(index);
            self.cache_bytes = self.cache_bytes.saturating_sub(entry.bytes);
            evicted.push(entry);
        }
        Some(evicted)
    }

    fn ram_bytes(&self) -> u64 {
        self.task_ram_bytes.saturating_add(self.cache_bytes)
    }

    fn limit_report(&self) -> LimitReport {
        let budget = &self.config.budget;
        let limits = &self.config.limits;
        LimitReport {
            cpu_threads_budget: budget.effective_cpu_threads(),
            cpu_threads_usable: self.cpu_capacity(),
            cpu_threads_used: self.cpu_threads,
            ram_bytes_budget: budget.effective_ram_bytes(),
            ram_bytes_usable: self.ram_capacity(),
            ram_bytes_used: self.ram_bytes(),
            gpu_bytes_budget: budget.effective_gpu_capacity(),
            gpu_bytes_usable: self.gpu_capacity(),
            gpu_bytes_used: self.gpu_bytes,
            cache_bytes_limit: limits.max_frame_cache_bytes,
            cache_bytes_used: self.cache_bytes,
            max_concurrent_jobs: limits.max_concurrent_jobs,
            active_jobs: self.active_jobs(),
            max_gpu_jobs: limits.max_gpu_jobs,
            active_gpu_jobs: self.gpu_jobs,
        }
    }

    fn decision(
        &self,
        task_id: &TaskId,
        demand: &TaskDemand,
        outcome: DecisionOutcome,
        reason: DecisionReason,
        evicted: Vec<CacheEntry>,
        queue_position: Option<usize>,
    ) -> GovernorDecision {
        GovernorDecision {
            task_id: task_id.clone(),
            outcome,
            reason,
            demand: demand.clone(),
            limits: self.limit_report(),
            evicted,
            queue_position,
        }
    }
}

fn queue_reason(blocker: FitBlocker) -> DecisionReason {
    match blocker {
        FitBlocker::Concurrency => DecisionReason::QueuedForConcurrency,
        FitBlocker::GpuJobs => DecisionReason::QueuedForGpuJobs,
        FitBlocker::Cpu => DecisionReason::QueuedForCpu,
        FitBlocker::Ram => DecisionReason::QueuedForRam,
        FitBlocker::Gpu => DecisionReason::QueuedForGpuMemory,
        FitBlocker::Device => DecisionReason::QueuedForDeviceMemory,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{GpuBackend, GpuDevice, Priority, Reserves, ResourceBudget};
    use crate::config::{GovernorConfig, TaskLimits};

    fn config() -> GovernorConfig {
        GovernorConfig {
            budget: ResourceBudget {
                cpu_threads: 4,
                ram_bytes: 1000,
                gpu_bytes: 800,
                devices: vec![GpuDevice::new(1, "gpu-a", 800, GpuBackend::Vulkan)],
                reserves: Reserves::default(),
            },
            limits: TaskLimits {
                max_frame_cache_bytes: 400,
                max_concurrent_jobs: 2,
                max_gpu_jobs: 1,
            },
        }
    }

    fn governor() -> Governor {
        Governor::new(config()).expect("valid test config")
    }

    fn admit(governor: &mut Governor, id: &str) -> GovernorDecision {
        governor
            .submit(id, TaskDemand::cpu(100, 1))
            .expect("admission succeeds")
    }

    #[test]
    fn admits_tasks_that_fit() {
        let mut governor = governor();
        let decision = governor
            .submit("t1", TaskDemand::cpu(300, 1))
            .expect("submit succeeds");
        assert_eq!(decision.outcome, DecisionOutcome::Admit);
        assert_eq!(decision.reason, DecisionReason::Fits);
        assert_eq!(governor.usage().ram_bytes, 300);
        assert_eq!(governor.usage().active_jobs, 1);
    }

    #[test]
    fn duplicate_task_ids_are_rejected_with_typed_error() {
        let mut governor = governor();
        admit(&mut governor, "t1");
        let error = governor
            .submit("t1", TaskDemand::cpu(100, 1))
            .expect_err("duplicate must fail");
        assert_eq!(error, GovernorError::DuplicateTask(TaskId::from("t1")));
    }

    #[test]
    fn concurrency_limit_queues_then_promotes() {
        let mut governor = governor();
        admit(&mut governor, "t1");
        admit(&mut governor, "t2");
        let queued = governor
            .submit("t3", TaskDemand::cpu(100, 1))
            .expect("submit succeeds");
        assert_eq!(queued.outcome, DecisionOutcome::Queue);
        assert_eq!(queued.reason, DecisionReason::QueuedForConcurrency);
        assert_eq!(queued.queue_position, Some(0));
        assert_eq!(governor.queued_jobs(), 1);

        governor.release(&TaskId::from("t1")).expect("release works");
        let promoted = governor.pump_queue();
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].task_id, TaskId::from("t3"));
        assert_eq!(promoted[0].outcome, DecisionOutcome::Admit);
        assert_eq!(governor.queued_jobs(), 0);
    }

    #[test]
    fn ram_snapshot_changes_queue_and_promote() {
        let mut config = config();
        config.limits.max_concurrent_jobs = 4;
        let mut governor = Governor::new(config).expect("valid config");
        admit(&mut governor, "t1");
        governor
            .submit("t2", TaskDemand::cpu(500, 1))
            .expect("submit succeeds");

        let mut snapshot = ResourceSnapshot::from_budget(&governor.config().budget);
        snapshot.available_ram_bytes = 700;
        governor.set_snapshot(snapshot).expect("snapshot valid");

        let queued = governor
            .submit("t3", TaskDemand::cpu(200, 1))
            .expect("submit succeeds");
        assert_eq!(queued.outcome, DecisionOutcome::Queue);
        assert_eq!(queued.reason, DecisionReason::QueuedForRam);

        let mut snapshot = ResourceSnapshot::from_budget(&governor.config().budget);
        snapshot.available_ram_bytes = 800;
        governor.set_snapshot(snapshot).expect("snapshot valid");
        let promoted = governor.pump_queue();
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].task_id, TaskId::from("t3"));
    }

    #[test]
    fn cpu_load_throttles_admission() {
        let mut governor = governor();
        let mut snapshot = ResourceSnapshot::from_budget(&governor.config().budget);
        snapshot.cpu_load_percent = 50;
        governor.set_snapshot(snapshot).expect("snapshot valid");
        assert_eq!(governor.cpu_capacity(), 2);

        let queued = governor
            .submit("t1", TaskDemand::cpu(100, 3))
            .expect("submit succeeds");
        assert_eq!(queued.outcome, DecisionOutcome::Queue);
        assert_eq!(queued.reason, DecisionReason::QueuedForCpu);

        let snapshot = ResourceSnapshot::from_budget(&governor.config().budget);
        governor.set_snapshot(snapshot).expect("snapshot valid");
        assert_eq!(governor.pump_queue().len(), 1);
    }

    #[test]
    fn gpu_job_limit_queues() {
        let mut governor = governor();
        let gpu = TaskDemand::new(100, 100, 1, Priority::Normal, 1).with_device(1);
        assert_eq!(
            governor.submit("g1", gpu.clone()).expect("submit").outcome,
            DecisionOutcome::Admit
        );
        let queued = governor.submit("g2", gpu).expect("submit");
        assert_eq!(queued.outcome, DecisionOutcome::Queue);
        assert_eq!(queued.reason, DecisionReason::QueuedForGpuJobs);
        governor.release(&TaskId::from("g1")).expect("release");
        assert_eq!(governor.pump_queue().len(), 1);
    }

    #[test]
    fn oversized_demands_are_rejected_not_queued() {
        let mut governor = governor();
        let decision = governor
            .submit("huge", TaskDemand::cpu(1001, 1))
            .expect("submit succeeds");
        assert_eq!(decision.outcome, DecisionOutcome::Reject);
        assert_eq!(decision.reason, DecisionReason::ExceedsConfiguredBudget);
        assert_eq!(governor.queued_jobs(), 0);

        let decision = governor
            .submit("cpu-heavy", TaskDemand::cpu(10, 5))
            .expect("submit succeeds");
        assert_eq!(decision.outcome, DecisionOutcome::Reject);
    }

    #[test]
    fn unknown_device_is_a_typed_error() {
        let mut governor = governor();
        let demand = TaskDemand::new(100, 50, 1, Priority::Normal, 1).with_device(99);
        let error = governor
            .submit("t1", demand)
            .expect_err("unknown device must fail");
        assert_eq!(error, GovernorError::UnknownDevice(99));
    }

    #[test]
    fn eviction_uses_lowest_weight_then_fifo() {
        let mut governor = governor();
        governor
            .insert_cache(CacheEntryId::from("heavy"), 100, 5)
            .expect("cache insert");
        governor
            .insert_cache(CacheEntryId::from("light-a"), 100, 1)
            .expect("cache insert");
        governor
            .insert_cache(CacheEntryId::from("light-b"), 100, 1)
            .expect("cache insert");

        let decision = governor
            .submit("t1", TaskDemand::cpu(900, 1))
            .expect("submit succeeds");
        assert_eq!(decision.outcome, DecisionOutcome::Admit);
        assert_eq!(decision.reason, DecisionReason::FitsAfterEviction);
        let evicted: Vec<&str> = decision
            .evicted
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        assert_eq!(evicted, vec!["light-a", "light-b"]);
        assert_eq!(governor.cache_bytes(), 100);
        assert_eq!(governor.cache_entries()[0].id.as_str(), "heavy");
    }

    #[test]
    fn cache_insertion_evicts_to_stay_under_limit() {
        let mut governor = governor();
        governor
            .insert_cache(CacheEntryId::from("first"), 300, 7)
            .expect("cache insert");
        let insertion = governor
            .insert_cache(CacheEntryId::from("second"), 300, 9)
            .expect("cache insert");
        assert_eq!(insertion.evicted.len(), 1);
        assert_eq!(insertion.evicted[0].id.as_str(), "first");
        assert_eq!(governor.cache_bytes(), 300);
        assert!(governor.cache_bytes() <= governor.frame_cache_limit());
    }

    #[test]
    fn oversized_cache_entry_is_a_typed_error() {
        let mut governor = governor();
        let error = governor
            .insert_cache(CacheEntryId::from("huge"), 401, 1)
            .expect_err("oversized cache entry must fail");
        assert_eq!(
            error,
            GovernorError::CacheEntryTooLarge {
                requested: 401,
                limit: 400
            }
        );
    }

    #[test]
    fn cache_cannot_squeeze_out_admitted_tasks() {
        let mut governor = governor();
        governor
            .submit("t1", TaskDemand::cpu(700, 1))
            .expect("submit succeeds");
        let error = governor
            .insert_cache(CacheEntryId::from("cache"), 400, 1)
            .expect_err("cache must not exceed RAM");
        assert_eq!(
            error,
            GovernorError::InsufficientCapacity {
                resource: ResourceKind::Ram,
                requested: 400,
                available: 300
            }
        );
    }

    #[test]
    fn task_cache_uses_task_eviction_weight() {
        let mut governor = governor();
        governor
            .submit(
                "t1",
                TaskDemand::new(100, 0, 1, Priority::Normal, 0),
            )
            .expect("submit succeeds");
        governor
            .insert_task_cache(&TaskId::from("t1"), CacheEntryId::from("own"), 100)
            .expect("task cache insert");
        governor
            .insert_cache(CacheEntryId::from("other"), 100, 9)
            .expect("cache insert");

        let decision = governor
            .submit("t2", TaskDemand::cpu(750, 1))
            .expect("submit succeeds");
        assert_eq!(decision.outcome, DecisionOutcome::Admit);
        assert_eq!(decision.evicted.len(), 1);
        assert_eq!(decision.evicted[0].id.as_str(), "own");
        assert_eq!(governor.cache_bytes(), 100);
    }

    #[test]
    fn cache_stays_bounded_across_thousands_of_insertions() {
        let mut config = config();
        config.budget.ram_bytes = 10_000;
        config.limits.max_frame_cache_bytes = 4096;
        let mut governor = Governor::new(config).expect("valid config");

        for index in 0..10_000u32 {
            let id = CacheEntryId::new(format!("entry-{index:05}"));
            governor
                .insert_cache(id, 1, index % 7)
                .expect("small cache entry fits");
            assert!(governor.cache_bytes() <= governor.frame_cache_limit());
        }
        assert_eq!(governor.cache_bytes(), 4096);
        assert_eq!(governor.cache_entries().len(), 4096);
    }

    #[test]
    fn priority_order_is_deterministic() {
        let mut config = config();
        config.limits.max_concurrent_jobs = 1;
        let mut governor = Governor::new(config).expect("valid config");
        admit(&mut governor, "base");

        governor
            .submit(
                "low",
                TaskDemand::cpu(10, 1).with_priority(Priority::Low),
            )
            .expect("queue");
        governor
            .submit(
                "high",
                TaskDemand::cpu(10, 1).with_priority(Priority::High),
            )
            .expect("queue");
        governor
            .submit(
                "normal",
                TaskDemand::cpu(10, 1).with_priority(Priority::Normal),
            )
            .expect("queue");

        let queued = governor.queued_tasks();
        let positions: Vec<&str> = queued
            .iter()
            .map(|task| task.task_id.as_str())
            .collect();
        assert_eq!(positions, vec!["high", "normal", "low"]);

        governor.release(&TaskId::from("base")).expect("release");
        let promoted = governor.pump_queue();
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].task_id.as_str(), "high");
    }

    #[test]
    fn release_frees_usage_and_errors_on_unknown_task() {
        let mut governor = governor();
        admit(&mut governor, "t1");
        governor.release(&TaskId::from("t1")).expect("release");
        assert_eq!(governor.usage(), GovernorUsage {
            task_ram_bytes: 0,
            cache_bytes: 0,
            ram_bytes: 0,
            gpu_bytes: 0,
            cpu_threads: 0,
            active_jobs: 0,
            active_gpu_jobs: 0,
        });
        let error = governor
            .release(&TaskId::from("missing"))
            .expect_err("unknown task must fail");
        assert_eq!(error, GovernorError::UnknownTask(TaskId::from("missing")));
    }

    #[test]
    fn decisions_round_trip_through_json() {
        let mut governor = governor();
        let decision = governor
            .submit("t1", TaskDemand::new(100, 20, 1, Priority::Normal, 3).with_device(1))
            .expect("submit succeeds");
        let text = serde_json::to_string(&decision).expect("serialize decision");
        let decoded: GovernorDecision = serde_json::from_str(&text).expect("deserialize decision");
        assert_eq!(decoded, decision);
    }

    #[test]
    fn invalid_snapshot_load_is_rejected() {
        let mut governor = governor();
        let mut snapshot = ResourceSnapshot::from_budget(&governor.config().budget);
        snapshot.cpu_load_percent = 101;
        assert!(matches!(
            governor.set_snapshot(snapshot),
            Err(GovernorError::InvalidSnapshot(_))
        ));
    }
}