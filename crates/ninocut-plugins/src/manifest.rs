//! Machine-readable plugin manifests and validation.

use std::fs;
use std::path::Path;

use ninocut_core::NodeId;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{PluginError, PluginResult};

pub const PLUGIN_SCHEMA: &str = "ninocut.plugin/v1";
pub const PLUGIN_API_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginManifest {
    #[serde(default)]
    pub schema: String,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub capabilities: Vec<PluginCapability>,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    #[serde(default)]
    pub entrypoints: Entrypoints,
    #[serde(default)]
    pub checksum: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Entrypoints {
    #[serde(default)]
    pub native: Option<String>,
    #[serde(default)]
    pub wasm: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapability {
    Renderer,
    Effect,
    Importer,
    Exporter,
    SceneNode,
    Timeline,
    Inspection,
    AssetProvider,
    Codec,
}

impl PluginCapability {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Renderer => "renderer",
            Self::Effect => "effect",
            Self::Importer => "importer",
            Self::Exporter => "exporter",
            Self::SceneNode => "scene_node",
            Self::Timeline => "timeline",
            Self::Inspection => "inspection",
            Self::AssetProvider => "asset_provider",
            Self::Codec => "codec",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PluginPermission {
    Network,
    FilesystemRead,
    FilesystemWrite,
    ProcessSpawn,
    Gpu,
}

impl PluginPermission {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::FilesystemRead => "filesystem_read",
            Self::FilesystemWrite => "filesystem_write",
            Self::ProcessSpawn => "process_spawn",
            Self::Gpu => "gpu",
        }
    }
}

impl PluginManifest {
    pub fn from_path(path: &Path) -> PluginResult<Self> {
        let raw = fs::read_to_string(path)?;
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &str) -> PluginResult<Self> {
        let manifest: Self = serde_json::from_str(raw)
            .map_err(|error| PluginError::invalid(format!("invalid manifest JSON: {error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> PluginResult<()> {
        if self.schema != PLUGIN_SCHEMA {
            return Err(PluginError::invalid(format!(
                "unsupported manifest schema `{}`",
                self.schema
            )));
        }
        NodeId::new(&self.id).map_err(|error| {
            PluginError::invalid(format!("invalid plugin id `{}`: {error}", self.id))
        })?;
        Version::parse(&self.version).map_err(|error| {
            PluginError::invalid(format!("invalid plugin version `{}`: {error}", self.version))
        })?;
        if self.api_version != PLUGIN_API_VERSION {
            return Err(PluginError::invalid(format!(
                "unsupported plugin API version {}",
                self.api_version
            )));
        }
        if self.name.trim().is_empty() {
            return Err(PluginError::invalid("plugin name must not be empty"));
        }
        if self.capabilities.is_empty() {
            return Err(PluginError::invalid(
                "plugin must declare at least one capability",
            ));
        }
        if self.entrypoints.native.is_none() && self.entrypoints.wasm.is_none() {
            return Err(PluginError::invalid(
                "plugin must provide a native or wasm entrypoint",
            ));
        }
        if let Some(path) = &self.entrypoints.native {
            validate_relative_entrypoint("native", path)?;
        }
        if let Some(path) = &self.entrypoints.wasm {
            validate_relative_entrypoint("wasm", path)?;
        }
        if let Some(checksum) = &self.checksum {
            if checksum.len() != 64 || !checksum.chars().all(|character| character.is_ascii_hexdigit()) {
                return Err(PluginError::invalid(
                    "checksum must be a 64-character hexadecimal BLAKE3 digest",
                ));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn entrypoint(&self) -> Option<&str> {
        self.entrypoints
            .wasm
            .as_deref()
            .or(self.entrypoints.native.as_deref())
    }

    pub fn verify_checksum(&self, plugin_dir: &Path) -> PluginResult<()> {
        let Some(expected) = &self.checksum else {
            return Ok(());
        };
        let entrypoint = self
            .entrypoint()
            .ok_or_else(|| PluginError::invalid("plugin has no entrypoint"))?;
        let path = plugin_dir.join(entrypoint);
        let actual = file_checksum(&path)?;
        if actual.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(PluginError::Checksum(format!(
                "expected {expected}, got {actual}"
            )))
        }
    }
}

pub fn file_checksum(path: &Path) -> PluginResult<String> {
    let bytes = fs::read(path)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

pub(crate) fn validate_relative_entrypoint(kind: &str, value: &str) -> PluginResult<()> {
    let path = Path::new(value);
    if value.trim().is_empty()
        || value.contains('\\')
        || value.contains(':')
        || path.is_absolute()
    {
        return Err(PluginError::invalid(format!(
            "{kind} entrypoint must be a relative path"
        )));
    }
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::RootDir
        )
    }) {
        return Err(PluginError::UnsafePath(format!(
            "{kind} entrypoint `{value}` escapes the plugin directory"
        )));
    }
    Ok(())
}

fn default_api_version() -> u32 {
    PLUGIN_API_VERSION
}

#[cfg(test)]
mod tests {
    use super::{PluginManifest, PLUGIN_SCHEMA};

    fn valid_manifest() -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: "com.example.blur".to_string(),
            name: "Blur Pro".to_string(),
            version: "1.2.3".to_string(),
            api_version: 1,
            description: "A blur effect".to_string(),
            author: "Example".to_string(),
            license: "MIT".to_string(),
            capabilities: vec![super::PluginCapability::Effect],
            permissions: vec![super::PluginPermission::Gpu],
            entrypoints: super::Entrypoints {
                native: None,
                wasm: Some("blur.wasm".to_string()),
            },
            checksum: None,
            signature: None,
        }
    }

    #[test]
    fn accepts_a_valid_manifest() {
        assert!(valid_manifest().validate().is_ok());
    }

    #[test]
    fn rejects_wrong_schema_and_api_version() {
        let mut manifest = valid_manifest();
        manifest.schema = "ninocut.plugin/v99".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.api_version = 99;
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn rejects_bad_ids_versions_and_entrypoints() {
        let mut manifest = valid_manifest();
        manifest.id = "../escape".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.version = "not-semver".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.entrypoints.native = Some("../outside.dll".to_string());
        manifest.entrypoints.wasm = None;
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn rejects_empty_capabilities() {
        let mut manifest = valid_manifest();
        manifest.capabilities.clear();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn round_trips_through_json() {
        let manifest = valid_manifest();
        let json = serde_json::to_string(&manifest).unwrap();
        let parsed = PluginManifest::from_json(&json).unwrap();
        assert_eq!(manifest, parsed);
    }
}