//! Declared resource budgets, injected measurements, and task demand.
//!
//! Nothing in this module reads the operating system. Every measurement is
//! supplied by the caller so tests and rendered jobs remain deterministic.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::GovernorError;

/// Throughput weight assigned to a device when none is declared.
pub const DEFAULT_THROUGHPUT_WEIGHT: u32 = 1;

/// Backend that owns a GPU device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackend {
    Dx12,
    Vulkan,
    Metal,
    Gl,
    Cpu,
}

/// A GPU declared in the resource budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDevice {
    /// Stable numeric device identifier. Split tie-breaks use this value.
    pub id: u32,
    /// Human-readable adapter name.
    pub name: String,
    /// Dedicated memory reported by the adapter at configuration time.
    pub dedicated_bytes: u64,
    /// Graphics API used to reach the adapter.
    pub backend: GpuBackend,
    /// Declared relative throughput used when splitting work.
    #[serde(default = "default_throughput_weight")]
    pub throughput_weight: u32,
}

fn default_throughput_weight() -> u32 {
    DEFAULT_THROUGHPUT_WEIGHT
}

impl GpuDevice {
    /// Creates a device with the default throughput weight.
    #[must_use]
    pub fn new(
        id: u32,
        name: impl Into<String>,
        dedicated_bytes: u64,
        backend: GpuBackend,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            dedicated_bytes,
            backend,
            throughput_weight: DEFAULT_THROUGHPUT_WEIGHT,
        }
    }

    /// Sets the declared relative throughput weight.
    #[must_use]
    pub fn with_throughput_weight(mut self, throughput_weight: u32) -> Self {
        self.throughput_weight = throughput_weight;
        self
    }
}

/// Optional percentages withheld from each resource pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reserves {
    /// CPU threads withheld from task scheduling, in percent.
    pub cpu_percent: Option<u8>,
    /// RAM withheld from task scheduling and frame caching, in percent.
    pub ram_percent: Option<u8>,
    /// GPU memory withheld from task scheduling and splitting, in percent.
    pub gpu_percent: Option<u8>,
}

impl Reserves {
    fn validate(&self) -> Result<(), GovernorError> {
        for (name, value) in [
            ("cpu", self.cpu_percent),
            ("ram", self.ram_percent),
            ("gpu", self.gpu_percent),
        ] {
            if let Some(percent) = value.filter(|percent| *percent > 100) {
                return Err(GovernorError::InvalidConfig(format!(
                    "{name} reserve percentage {percent} is outside 0..=100"
                )));
            }
        }
        Ok(())
    }
}

/// Declared hardware budget for one NinoCut process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    /// Maximum CPU threads the engine may use.
    pub cpu_threads: u16,
    /// Maximum RAM in bytes.
    pub ram_bytes: u64,
    /// Aggregate GPU memory cap in bytes. Zero is valid for CPU-only budgets.
    pub gpu_bytes: u64,
    /// Declared GPU adapters. An empty list means CPU-only operation.
    #[serde(default)]
    pub devices: Vec<GpuDevice>,
    /// Optional percentages withheld from the declared pools.
    #[serde(default)]
    pub reserves: Reserves,
}

impl ResourceBudget {
    /// Validates sizes, percentages, and device identifiers.
    pub fn validate(&self) -> Result<(), GovernorError> {
        if self.cpu_threads == 0 {
            return Err(GovernorError::InvalidConfig(
                "cpu_threads must be greater than zero".to_owned(),
            ));
        }
        if self.ram_bytes == 0 {
            return Err(GovernorError::InvalidConfig(
                "ram_bytes must be greater than zero".to_owned(),
            ));
        }
        if !self.devices.is_empty() && self.gpu_bytes == 0 {
            return Err(GovernorError::InvalidConfig(
                "gpu_bytes must be greater than zero when GPU devices are declared".to_owned(),
            ));
        }
        self.reserves.validate()?;
        let mut ids = BTreeSet::new();
        for device in &self.devices {
            if !ids.insert(device.id) {
                return Err(GovernorError::InvalidConfig(format!(
                    "duplicate GPU device id {}",
                    device.id
                )));
            }
            if device.dedicated_bytes == 0 {
                return Err(GovernorError::InvalidConfig(format!(
                    "GPU device {} has zero dedicated bytes",
                    device.id
                )));
            }
            if device.throughput_weight == 0 {
                return Err(GovernorError::InvalidConfig(format!(
                    "GPU device {} has zero throughput weight",
                    device.id
                )));
            }
        }
        Ok(())
    }

    /// CPU threads remaining after the CPU reserve.
    #[must_use]
    pub fn effective_cpu_threads(&self) -> u16 {
        let reserved = u32::from(self.cpu_threads)
            .saturating_mul(u32::from(self.reserves.cpu_percent.unwrap_or(0)))
            / 100;
        self.cpu_threads
            .saturating_sub(u16::try_from(reserved).unwrap_or(u16::MAX))
    }

    /// RAM bytes remaining after the RAM reserve.
    #[must_use]
    pub fn effective_ram_bytes(&self) -> u64 {
        apply_u64_reserve(self.ram_bytes, self.reserves.ram_percent)
    }

    /// Aggregate GPU bytes remaining after the GPU reserve.
    #[must_use]
    pub fn effective_gpu_bytes(&self) -> u64 {
        apply_u64_reserve(self.gpu_bytes, self.reserves.gpu_percent)
    }

    /// Looks up a declared GPU device by identifier.
    #[must_use]
    pub fn device(&self, id: u32) -> Option<&GpuDevice> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// Dedicated bytes of one device after the GPU reserve.
    #[must_use]
    pub fn effective_device_bytes(&self, device: &GpuDevice) -> u64 {
        apply_u64_reserve(device.dedicated_bytes, self.reserves.gpu_percent)
    }

    /// Aggregate GPU capacity, capped by the sum of declared device capacities.
    #[must_use]
    pub fn effective_gpu_capacity(&self) -> u64 {
        if self.devices.is_empty() {
            return 0;
        }
        let declared = self.devices.iter().fold(0u64, |total, device| {
            total.saturating_add(self.effective_device_bytes(device))
        });
        self.effective_gpu_bytes().min(declared)
    }
}

/// Injected hardware measurements.
///
/// The caller supplies these values from its own probe, a test fixture, or a
/// recorded trace. The governor never queries the operating system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceSnapshot {
    /// RAM currently usable by the engine in bytes.
    pub available_ram_bytes: u64,
    /// Current CPU load in percent, 0..=100.
    pub cpu_load_percent: u8,
    /// Free memory per GPU adapter. Devices not listed are treated as unavailable.
    #[serde(default)]
    pub devices: Vec<GpuFreeMemory>,
}

/// Injected free memory for one GPU adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuFreeMemory {
    /// Device identifier matching a declared GPU device.
    pub id: u32,
    /// Free device memory in bytes.
    pub free_bytes: u64,
}

impl ResourceSnapshot {
    /// Builds a fully available snapshot from a budget, without probing hardware.
    #[must_use]
    pub fn from_budget(budget: &ResourceBudget) -> Self {
        Self {
            available_ram_bytes: budget.effective_ram_bytes(),
            cpu_load_percent: 0,
            devices: budget
                .devices
                .iter()
                .map(|device| GpuFreeMemory {
                    id: device.id,
                    free_bytes: budget.effective_device_bytes(device),
                })
                .collect(),
        }
    }

    /// Validates the load percentage and device list.
    pub fn validate(&self) -> Result<(), GovernorError> {
        if self.cpu_load_percent > 100 {
            return Err(GovernorError::InvalidSnapshot(format!(
                "cpu_load_percent {} is outside 0..=100",
                self.cpu_load_percent
            )));
        }
        let mut ids = BTreeSet::new();
        for device in &self.devices {
            if !ids.insert(device.id) {
                return Err(GovernorError::InvalidSnapshot(format!(
                    "duplicate GPU device id {} in snapshot",
                    device.id
                )));
            }
        }
        Ok(())
    }

    /// CPU threads usable under the measured load.
    #[must_use]
    pub fn cpu_threads_usable(&self, threads: u16) -> u16 {
        let load = u32::from(self.cpu_load_percent.min(100));
        let usable = u32::from(threads).saturating_mul(100 - load) / 100;
        u16::try_from(usable).unwrap_or(u16::MAX)
    }

    /// Free bytes of a device, or `None` when the snapshot omits it.
    #[must_use]
    pub fn device_free_bytes(&self, id: u32) -> Option<u64> {
        self.devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.free_bytes)
    }
}

/// Scheduling priority for queued tasks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    /// Served first.
    High,
    /// Default priority.
    #[default]
    Normal,
    /// Served last.
    Low,
}

impl Priority {
    /// Numeric rank used for deterministic queue ordering.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::High => 0,
            Self::Normal => 1,
            Self::Low => 2,
        }
    }
}

/// Estimated demand of one render or batch task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDemand {
    /// Estimated RAM in bytes.
    pub ram_bytes: u64,
    /// Estimated GPU memory in bytes. Zero means the task does not need a GPU.
    pub gpu_bytes: u64,
    /// Estimated CPU threads.
    pub cpu_threads: u16,
    /// Queue priority.
    pub priority: Priority,
    /// Weight used when the task's cache entries compete for eviction.
    pub eviction_weight: u32,
    /// Optional GPU device to pin the task to.
    #[serde(default)]
    pub device: Option<u32>,
}

impl TaskDemand {
    /// Creates a complete demand.
    #[must_use]
    pub fn new(
        ram_bytes: u64,
        gpu_bytes: u64,
        cpu_threads: u16,
        priority: Priority,
        eviction_weight: u32,
    ) -> Self {
        Self {
            ram_bytes,
            gpu_bytes,
            cpu_threads,
            priority,
            eviction_weight,
            device: None,
        }
    }

    /// Creates a CPU-only demand with normal priority and weight 1.
    #[must_use]
    pub fn cpu(ram_bytes: u64, cpu_threads: u16) -> Self {
        Self::new(ram_bytes, 0, cpu_threads, Priority::Normal, 1)
    }

    /// Pins the demand to a GPU device.
    #[must_use]
    pub fn with_device(mut self, device: u32) -> Self {
        self.device = Some(device);
        self
    }

    /// Overrides the queue priority.
    #[must_use]
    pub fn with_priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    /// Overrides the cache eviction weight.
    #[must_use]
    pub fn with_eviction_weight(mut self, eviction_weight: u32) -> Self {
        self.eviction_weight = eviction_weight;
        self
    }

    /// Validates that a task asks for a usable amount of work.
    pub fn validate(&self) -> Result<(), GovernorError> {
        if self.ram_bytes == 0 {
            return Err(GovernorError::InvalidTask(
                "ram_bytes must be greater than zero".to_owned(),
            ));
        }
        if self.cpu_threads == 0 {
            return Err(GovernorError::InvalidTask(
                "cpu_threads must be greater than zero".to_owned(),
            ));
        }
        if self.device.is_some() && self.gpu_bytes == 0 {
            return Err(GovernorError::InvalidTask(
                "a device-pinned task must request gpu_bytes greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}

fn apply_u64_reserve(value: u64, percent: Option<u8>) -> u64 {
    let percent = u64::from(percent.unwrap_or(0).min(100));
    value.saturating_sub(value.saturating_mul(percent) / 100)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> ResourceBudget {
        ResourceBudget {
            cpu_threads: 8,
            ram_bytes: 1000,
            gpu_bytes: 2000,
            devices: vec![
                GpuDevice::new(1, "gpu-a", 1000, GpuBackend::Vulkan),
                GpuDevice::new(2, "gpu-b", 1000, GpuBackend::Dx12),
            ],
            reserves: Reserves {
                cpu_percent: Some(25),
                ram_percent: Some(10),
                gpu_percent: Some(10),
            },
        }
    }

    #[test]
    fn reserves_apply_before_capacity_checks() {
        let budget = budget();
        assert_eq!(budget.effective_cpu_threads(), 6);
        assert_eq!(budget.effective_ram_bytes(), 900);
        assert_eq!(budget.effective_gpu_bytes(), 1800);
        assert_eq!(budget.effective_gpu_capacity(), 1800);
        assert_eq!(budget.effective_device_bytes(&budget.devices[0]), 900);
    }

    #[test]
    fn cpu_only_budget_has_zero_gpu_capacity() {
        let budget = ResourceBudget {
            cpu_threads: 4,
            ram_bytes: 100,
            gpu_bytes: 0,
            devices: Vec::new(),
            reserves: Reserves::default(),
        };
        assert!(budget.validate().is_ok());
        assert_eq!(budget.effective_gpu_capacity(), 0);
    }

    #[test]
    fn snapshot_from_budget_tracks_effective_values() {
        let budget = budget();
        let snapshot = ResourceSnapshot::from_budget(&budget);
        assert_eq!(snapshot.available_ram_bytes, 900);
        assert_eq!(snapshot.cpu_load_percent, 0);
        assert_eq!(snapshot.device_free_bytes(1), Some(900));
        assert_eq!(snapshot.device_free_bytes(9), None);
        assert_eq!(snapshot.cpu_threads_usable(8), 8);
    }

    #[test]
    fn snapshot_validation_rejects_impossible_values() {
        let mut snapshot = ResourceSnapshot::from_budget(&budget());
        snapshot.cpu_load_percent = 101;
        assert!(matches!(
            snapshot.validate(),
            Err(GovernorError::InvalidSnapshot(_))
        ));

        let mut snapshot = ResourceSnapshot::from_budget(&budget());
        snapshot.devices.push(snapshot.devices[0]);
        assert!(matches!(
            snapshot.validate(),
            Err(GovernorError::InvalidSnapshot(_))
        ));
    }

    #[test]
    fn cpu_load_reduces_usable_threads() {
        let mut snapshot = ResourceSnapshot::from_budget(&budget());
        snapshot.cpu_load_percent = 50;
        assert_eq!(snapshot.cpu_threads_usable(6), 3);
        snapshot.cpu_load_percent = 100;
        assert_eq!(snapshot.cpu_threads_usable(6), 0);
    }

    #[test]
    fn demand_validation_rejects_degenerate_tasks() {
        assert!(TaskDemand::cpu(100, 1).validate().is_ok());
        assert!(matches!(
            TaskDemand::cpu(0, 1).validate(),
            Err(GovernorError::InvalidTask(_))
        ));
        assert!(matches!(
            TaskDemand::cpu(100, 0).validate(),
            Err(GovernorError::InvalidTask(_))
        ));
        assert!(matches!(
            TaskDemand::new(100, 0, 1, Priority::Normal, 1)
                .with_device(1)
                .validate(),
            Err(GovernorError::InvalidTask(_))
        ));
    }

    #[test]
    fn budget_json_round_trips() {
        let budget = budget();
        let text = serde_json::to_string(&budget).expect("serialize budget");
        let decoded: ResourceBudget = serde_json::from_str(&text).expect("deserialize budget");
        assert_eq!(decoded, budget);
    }
}