//! Local plugin registry: install, list, search, enable/disable, and remove.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ninocut_core::NodeId;
use serde::{Deserialize, Serialize};

use crate::manifest::PluginManifest;
use crate::{PluginError, PluginResult};

const MAX_PLUGIN_FILES: usize = 4096;
const MAX_PLUGIN_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
    pub manifest: PluginManifest,
    pub path: PathBuf,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct PluginRegistry {
    root: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RegistryState {
    #[serde(default)]
    enabled: BTreeMap<String, bool>,
}

impl PluginRegistry {
    pub fn new(root: PathBuf) -> PluginResult<Self> {
        fs::create_dir_all(root.join("plugins"))?;
        Ok(Self { root })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list(&self) -> PluginResult<Vec<InstalledPlugin>> {
        let state = self.read_state()?;
        let mut plugins = Vec::new();
        let plugins_dir = self.root.join("plugins");
        if !plugins_dir.exists() {
            return Ok(plugins);
        }
        for entry in fs::read_dir(plugins_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let manifest = PluginManifest::from_path(&path.join("manifest.json"))?;
            if manifest.id != id {
                return Err(PluginError::invalid(format!(
                    "manifest id `{}` does not match directory `{id}`",
                    manifest.id
                )));
            }
            plugins.push(InstalledPlugin {
                enabled: state.enabled.get(id).copied().unwrap_or(false),
                manifest,
                path,
            });
        }
        plugins.sort_by(|left, right| left.manifest.id.cmp(&right.manifest.id));
        Ok(plugins)
    }

    pub fn search(&self, query: &str) -> PluginResult<Vec<InstalledPlugin>> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return self.list();
        }
        let plugins = self.list()?;
        Ok(plugins
            .into_iter()
            .filter(|plugin| {
                let manifest = &plugin.manifest;
                manifest.id.to_lowercase().contains(&query)
                    || manifest.name.to_lowercase().contains(&query)
                    || manifest.description.to_lowercase().contains(&query)
                    || manifest
                        .capabilities
                        .iter()
                        .any(|capability| capability.as_str().contains(&query))
            })
            .collect())
    }

    pub fn get(&self, id: &str) -> PluginResult<InstalledPlugin> {
        validate_id(id)?;
        let path = self.root.join("plugins").join(id);
        if !path.is_dir() {
            return Err(PluginError::NotFound(id.to_string()));
        }
        let manifest = PluginManifest::from_path(&path.join("manifest.json"))?;
        if manifest.id != id {
            return Err(PluginError::invalid(format!(
                "manifest id `{}` does not match requested id `{id}`",
                manifest.id
            )));
        }
        let state = self.read_state()?;
        Ok(InstalledPlugin {
            enabled: state.enabled.get(id).copied().unwrap_or(false),
            manifest,
            path,
        })
    }

    pub fn install_from_dir(
        &self,
        source: &Path,
        require_checksum: bool,
    ) -> PluginResult<InstalledPlugin> {
        if !source.is_dir() {
            return Err(PluginError::invalid(format!(
                "plugin source is not a directory: {}",
                source.display()
            )));
        }
        let manifest = PluginManifest::from_path(&source.join("manifest.json"))?;
        if require_checksum && manifest.checksum.is_none() {
            return Err(PluginError::Checksum(
                "registry installation requires a checksum".to_string(),
            ));
        }
        manifest.verify_checksum(source)?;

        let plugins_dir = self.root.join("plugins");
        let target = plugins_dir.join(&manifest.id);
        if target.exists() {
            return Err(PluginError::AlreadyInstalled(manifest.id.clone()));
        }

        let result = (|| -> PluginResult<InstalledPlugin> {
            let mut files = 0usize;
            let mut bytes = 0u64;
            copy_directory(source, &target, &mut files, &mut bytes)?;
            let installed = PluginManifest::from_path(&target.join("manifest.json"))?;
            installed.verify_checksum(&target)?;
            let mut state = self.read_state()?;
            state.enabled.insert(manifest.id.clone(), true);
            self.write_state(&state)?;
            Ok(InstalledPlugin {
                manifest: installed,
                path: target.clone(),
                enabled: true,
            })
        })();

        if result.is_err() {
            let _ = fs::remove_dir_all(&target);
        }
        result
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> PluginResult<InstalledPlugin> {
        let plugin = self.get(id)?;
        let mut state = self.read_state()?;
        state.enabled.insert(id.to_string(), enabled);
        self.write_state(&state)?;
        Ok(InstalledPlugin {
            enabled,
            ..plugin
        })
    }

    pub fn remove(&self, id: &str) -> PluginResult<()> {
        let plugin = self.get(id)?;
        fs::remove_dir_all(&plugin.path)?;
        let mut state = self.read_state()?;
        state.enabled.remove(id);
        self.write_state(&state)?;
        Ok(())
    }

    fn state_path(&self) -> PathBuf {
        self.root.join("state.json")
    }

    fn read_state(&self) -> PluginResult<RegistryState> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(RegistryState::default());
        }
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw)
            .map_err(|error| PluginError::invalid(format!("invalid registry state: {error}")))
    }

    fn write_state(&self, state: &RegistryState) -> PluginResult<()> {
        let raw = serde_json::to_string_pretty(state)
            .map_err(|error| PluginError::invalid(format!("cannot serialize registry state: {error}")))?;
        fs::write(self.state_path(), raw)?;
        Ok(())
    }
}

fn validate_id(id: &str) -> PluginResult<()> {
    NodeId::new(id)
        .map(|_| ())
        .map_err(|error| PluginError::invalid(format!("invalid plugin id `{id}`: {error}")))
}

fn copy_directory(
    source: &Path,
    target: &Path,
    files: &mut usize,
    bytes: &mut u64,
) -> PluginResult<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if metadata.file_type().is_symlink() {
            return Err(PluginError::UnsafePath(format!(
                "plugin contains a symlink: {}",
                entry.path().display()
            )));
        }
        let destination = target.join(entry.file_name());
        if metadata.is_dir() {
            copy_directory(&entry.path(), &destination, files, bytes)?;
        } else if metadata.is_file() {
            *files += 1;
            *bytes = bytes.saturating_add(metadata.len());
            if *files > MAX_PLUGIN_FILES {
                return Err(PluginError::invalid("plugin contains too many files"));
            }
            if *bytes > MAX_PLUGIN_BYTES {
                return Err(PluginError::invalid("plugin payload is too large"));
            }
            fs::copy(entry.path(), &destination)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::PluginRegistry;
    use crate::manifest::{
        file_checksum, Entrypoints, PluginCapability, PluginManifest, PluginPermission,
        PLUGIN_SCHEMA,
    };

    #[derive(Clone, Copy)]
    enum ChecksumMode {
        Valid,
        Missing,
        Bad,
    }

    fn unique_root() -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ninocut-plugins-{}-{unique}", std::process::id()))
    }

    fn make_source(root: &std::path::Path, checksum_mode: ChecksumMode) -> std::path::PathBuf {
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("blur.wasm"), b"fake wasm payload").unwrap();
        let checksum = match checksum_mode {
            ChecksumMode::Valid => Some(file_checksum(&source.join("blur.wasm")).unwrap()),
            ChecksumMode::Missing => None,
            ChecksumMode::Bad => Some("0".repeat(64)),
        };
        let manifest = PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: "com.example.blur".to_string(),
            name: "Blur Pro".to_string(),
            version: "1.0.0".to_string(),
            api_version: 1,
            description: "Blur effect for agents".to_string(),
            author: "Example".to_string(),
            license: "MIT".to_string(),
            capabilities: vec![PluginCapability::Effect],
            permissions: vec![PluginPermission::Gpu],
            entrypoints: Entrypoints {
                native: None,
                wasm: Some("blur.wasm".to_string()),
            },
            checksum,
            signature: None,
        };
        std::fs::write(
            source.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        source
    }

    #[test]
    fn installs_searches_disables_and_removes_plugins() {
        let root = unique_root();
        let source = make_source(&root, ChecksumMode::Valid);
        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        let installed = registry.install_from_dir(&source, true).unwrap();
        assert!(installed.enabled);
        assert_eq!(registry.list().unwrap().len(), 1);
        assert_eq!(registry.search("blur").unwrap().len(), 1);
        assert_eq!(registry.search("effect").unwrap().len(), 1);

        let disabled = registry.set_enabled("com.example.blur", false).unwrap();
        assert!(!disabled.enabled);
        assert!(!registry.get("com.example.blur").unwrap().enabled);

        registry.remove("com.example.blur").unwrap();
        assert!(registry.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_bad_checksums_without_installing() {
        let root = unique_root();
        let source = make_source(&root, ChecksumMode::Bad);
        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        assert!(registry.install_from_dir(&source, true).is_err());
        assert!(registry.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn registry_install_requires_a_checksum() {
        let root = unique_root();
        let source = make_source(&root, ChecksumMode::Missing);
        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        assert!(registry.install_from_dir(&source, true).is_err());
        assert!(registry.install_from_dir(&source, false).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }
}