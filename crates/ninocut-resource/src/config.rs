//! Serializable governor configuration, overrides, and local JSON persistence.
//!
//! Configuration files are read and written with the local filesystem only.
//! There is no network access and no hardware probing in this module.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::budget::ResourceBudget;
use crate::error::GovernorError;

/// Hard limits enforced by the governor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskLimits {
    /// Maximum bytes resident in the frame cache at once.
    pub max_frame_cache_bytes: u64,
    /// Maximum admitted tasks, including GPU tasks.
    pub max_concurrent_jobs: u16,
    /// Maximum admitted tasks that hold GPU memory.
    pub max_gpu_jobs: u16,
}

impl Default for TaskLimits {
    fn default() -> Self {
        Self {
            max_frame_cache_bytes: 256 * 1024 * 1024,
            max_concurrent_jobs: 4,
            max_gpu_jobs: 1,
        }
    }
}

impl TaskLimits {
    /// Validates that every limit is positive.
    pub fn validate(&self) -> Result<(), GovernorError> {
        if self.max_frame_cache_bytes == 0 {
            return Err(GovernorError::InvalidConfig(
                "max_frame_cache_bytes must be greater than zero".to_owned(),
            ));
        }
        if self.max_concurrent_jobs == 0 {
            return Err(GovernorError::InvalidConfig(
                "max_concurrent_jobs must be greater than zero".to_owned(),
            ));
        }
        if self.max_gpu_jobs == 0 {
            return Err(GovernorError::InvalidConfig(
                "max_gpu_jobs must be greater than zero".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Complete serializable governor configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernorConfig {
    /// Declared hardware budget.
    pub budget: ResourceBudget,
    /// Hard task and cache limits.
    #[serde(default)]
    pub limits: TaskLimits,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self {
            budget: ResourceBudget {
                cpu_threads: 4,
                ram_bytes: 2 * 1024 * 1024 * 1024,
                gpu_bytes: 0,
                devices: Vec::new(),
                reserves: Default::default(),
            },
            limits: TaskLimits::default(),
        }
    }
}

impl GovernorConfig {
    /// Validates the budget and all limits.
    pub fn validate(&self) -> Result<(), GovernorError> {
        self.budget.validate()?;
        self.limits.validate()?;
        Ok(())
    }

    /// Applies optional CLI-style overrides and validates the result.
    pub fn apply_overrides(
        &mut self,
        overrides: &GovernorConfigOverrides,
    ) -> Result<(), GovernorError> {
        overrides.apply_to(self)
    }

    /// Applies overrides and returns the validated configuration.
    pub fn with_overrides(
        mut self,
        overrides: &GovernorConfigOverrides,
    ) -> Result<Self, GovernorError> {
        self.apply_overrides(overrides)?;
        Ok(self)
    }

    /// Serializes the configuration as pretty JSON after validation.
    pub fn to_json_string(&self) -> Result<String, GovernorError> {
        self.validate()?;
        serde_json::to_string_pretty(self).map_err(|error| GovernorError::Json(error.to_string()))
    }

    /// Parses and validates a configuration from JSON text.
    pub fn from_json_str(text: &str) -> Result<Self, GovernorError> {
        let config: Self =
            serde_json::from_str(text).map_err(|error| GovernorError::Json(error.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// Loads a validated configuration from a local JSON file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, GovernorError> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|error| {
            GovernorError::Io(format!("read {}: {error}", path.display()))
        })?;
        Self::from_json_str(&text)
    }

    /// Validates and writes the configuration to a local JSON file.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), GovernorError> {
        let path = path.as_ref();
        let text = self.to_json_string()?;
        fs::write(path, text)
            .map_err(|error| GovernorError::Io(format!("write {}: {error}", path.display())))
    }
}

/// Optional values a CLI may use to override a loaded configuration.
///
/// Every field is optional. Applying overrides only replaces present values;
/// absent fields leave the loaded configuration untouched. Overrides cannot
/// clear an optional reserve percentage, they can only set it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GovernorConfigOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_threads: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_reserve_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_reserve_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_reserve_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_frame_cache_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrent_jobs: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_gpu_jobs: Option<u16>,
}

impl GovernorConfigOverrides {
    /// Applies every present override to `config`, then validates the result.
    pub fn apply_to(&self, config: &mut GovernorConfig) -> Result<(), GovernorError> {
        if let Some(value) = self.cpu_threads {
            config.budget.cpu_threads = value;
        }
        if let Some(value) = self.ram_bytes {
            config.budget.ram_bytes = value;
        }
        if let Some(value) = self.gpu_bytes {
            config.budget.gpu_bytes = value;
        }
        if let Some(value) = self.cpu_reserve_percent {
            config.budget.reserves.cpu_percent = Some(value);
        }
        if let Some(value) = self.ram_reserve_percent {
            config.budget.reserves.ram_percent = Some(value);
        }
        if let Some(value) = self.gpu_reserve_percent {
            config.budget.reserves.gpu_percent = Some(value);
        }
        if let Some(value) = self.max_frame_cache_bytes {
            config.limits.max_frame_cache_bytes = value;
        }
        if let Some(value) = self.max_concurrent_jobs {
            config.limits.max_concurrent_jobs = value;
        }
        if let Some(value) = self.max_gpu_jobs {
            config.limits.max_gpu_jobs = value;
        }
        config.validate()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{GpuBackend, GpuDevice};

    fn custom_config() -> GovernorConfig {
        GovernorConfig {
            budget: ResourceBudget {
                cpu_threads: 8,
                ram_bytes: 4096,
                gpu_bytes: 2048,
                devices: vec![
                    GpuDevice::new(1, "gpu-a", 1024, GpuBackend::Vulkan),
                    GpuDevice::new(2, "gpu-b", 1024, GpuBackend::Dx12)
                        .with_throughput_weight(2),
                ],
                reserves: Default::default(),
            },
            limits: TaskLimits {
                max_frame_cache_bytes: 1024,
                max_concurrent_jobs: 3,
                max_gpu_jobs: 2,
            },
        }
    }

    fn is_invalid_config(result: Result<(), GovernorError>) -> bool {
        matches!(result, Err(GovernorError::InvalidConfig(_)))
    }

    #[test]
    fn rejects_invalid_percentages() {
        let mut config = custom_config();
        config.budget.reserves.cpu_percent = Some(101);
        assert!(is_invalid_config(config.validate()));
        config.budget.reserves.cpu_percent = Some(100);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn rejects_zero_sizes_and_limits() {
        let mut config = custom_config();
        config.budget.cpu_threads = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.budget.ram_bytes = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.limits.max_frame_cache_bytes = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.limits.max_concurrent_jobs = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.limits.max_gpu_jobs = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));
    }

    #[test]
    fn rejects_duplicate_and_degenerate_devices() {
        let mut config = custom_config();
        config.budget.devices[1].id = 1;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.budget.devices[0].dedicated_bytes = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.budget.devices[0].throughput_weight = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));

        let mut config = custom_config();
        config.budget.gpu_bytes = 0;
        assert!(matches!(config.validate(), Err(GovernorError::InvalidConfig(_))));
    }

    #[test]
    fn config_json_round_trips() {
        let config = custom_config();
        let text = config.to_json_string().expect("serialize config");
        let decoded = GovernorConfig::from_json_str(&text).expect("deserialize config");
        assert_eq!(decoded, config);
    }

    #[test]
    fn invalid_config_json_is_rejected() {
        let mut value = serde_json::to_value(custom_config()).expect("value");
        value["budget"]["reserves"]["ram_percent"] = serde_json::json!(200);
        let text = serde_json::to_string(&value).expect("text");
        assert!(matches!(
            GovernorConfig::from_json_str(&text),
            Err(GovernorError::InvalidConfig(_))
        ));
    }

    #[test]
    fn overrides_replace_present_values_only() {
        let mut config = custom_config();
        let before_gpu = config.budget.gpu_bytes;
        let overrides = GovernorConfigOverrides {
            cpu_threads: Some(16),
            ram_bytes: Some(8192),
            ram_reserve_percent: Some(25),
            max_frame_cache_bytes: Some(2048),
            max_gpu_jobs: Some(1),
            ..GovernorConfigOverrides::default()
        };
        config.apply_overrides(&overrides).expect("overrides apply");
        assert_eq!(config.budget.cpu_threads, 16);
        assert_eq!(config.budget.ram_bytes, 8192);
        assert_eq!(config.budget.gpu_bytes, before_gpu);
        assert_eq!(config.budget.reserves.ram_percent, Some(25));
        assert_eq!(config.limits.max_frame_cache_bytes, 2048);
        assert_eq!(config.limits.max_concurrent_jobs, 3);
        assert_eq!(config.limits.max_gpu_jobs, 1);
    }

    #[test]
    fn invalid_overrides_are_rejected() {
        let mut config = custom_config();
        let overrides = GovernorConfigOverrides {
            cpu_threads: Some(0),
            ..GovernorConfigOverrides::default()
        };
        assert!(matches!(
            config.apply_overrides(&overrides),
            Err(GovernorError::InvalidConfig(_))
        ));

        let mut config = custom_config();
        let overrides = GovernorConfigOverrides {
            gpu_reserve_percent: Some(150),
            ..GovernorConfigOverrides::default()
        };
        assert!(matches!(
            config.apply_overrides(&overrides),
            Err(GovernorError::InvalidConfig(_))
        ));
    }

    #[test]
    fn overrides_json_round_trip() {
        let overrides = GovernorConfigOverrides {
            cpu_threads: Some(6),
            max_gpu_jobs: Some(1),
            ..GovernorConfigOverrides::default()
        };
        let text = serde_json::to_string(&overrides).expect("serialize overrides");
        let decoded: GovernorConfigOverrides =
            serde_json::from_str(&text).expect("deserialize overrides");
        assert_eq!(decoded, overrides);
        assert!(!text.contains("ram_bytes"));
    }

    #[test]
    fn config_file_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "ninocut-resource-config-{}.json",
            std::process::id()
        ));
        let config = custom_config();
        config.save(&path).expect("save config");
        let loaded = GovernorConfig::load(&path).expect("load config");
        assert_eq!(loaded, config);
        let _ = std::fs::remove_file(&path);
    }
}