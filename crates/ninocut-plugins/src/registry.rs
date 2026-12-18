//! Local plugin registry: atomic local/marketplace install, update, list,
//! enable/disable, and removal.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::NodeId;
use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::manifest::{
    blake3_hex, validate_skill_bytes, validate_skill_path, validate_version, validate_wasm_header,
    EffectMetadata, PluginManifest, MAX_METADATA_BYTES, MAX_SKILL_FILE_BYTES, MAX_SKILL_TOTAL_BYTES,
    PLUGIN_TYPE_EFFECT, PLUGIN_WASM_FILE,
};
use crate::suite::validate_asset_filename;
use crate::{PluginError, PluginResult};

/// Subdirectory under the registry root that stores installed plugins.
pub const PLUGINS_DIR: &str = "plugins";
/// Metadata file copied into an installed plugin directory.
pub const METADATA_FILE: &str = "marketplace.json";
/// Installed record file inside an installed plugin directory.
pub const RECORD_FILE: &str = "installed.json";
/// Optional README file copied into an installed plugin directory.
pub const README_FILE: &str = "README.md";
/// Version recorded for local development installs without `--version`.
pub const DEFAULT_LOCAL_VERSION: &str = "0.0.0-local";
/// Maximum accepted WASM payload size.
pub const MAX_PLUGIN_WASM_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum accepted README size.
pub const MAX_README_BYTES: u64 = 1024 * 1024;
/// Maximum accepted installed-record size.
const MAX_RECORD_BYTES: u64 = 512 * 1024;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

/// Installed plugin record persisted as `installed.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InstalledRecord {
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    /// Release asset file name recorded for marketplace/suite installs;
    /// omitted for legacy local installs and records without an asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    pub checksum: String,
    pub enabled: bool,
    #[serde(rename = "type")]
    pub plugin_type: String,
    pub effect: EffectMetadata,
    /// Skill file paths copied into the installed plugin directory; omitted
    /// when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}

/// An installed plugin with its validated metadata, record, and location.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
    #[serde(flatten)]
    pub record: InstalledRecord,
    pub manifest: PluginManifest,
    pub path: PathBuf,
}

impl InstalledPlugin {
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.record.enabled
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.record.id
    }

    #[must_use]
    pub fn wasm_path(&self) -> PathBuf {
        self.path.join(PLUGIN_WASM_FILE)
    }

    /// Reads and validates installed plugin skill files in manifest order.
    pub fn read_skills(&self) -> PluginResult<Vec<(String, String)>> {
        let skills = read_skill_files_from_dir(&self.path, &self.manifest)?;
        let mut entries = Vec::with_capacity(self.manifest.skills.len());
        for path in &self.manifest.skills {
            if let Some(bytes) = skills.get(path) {
                let text = String::from_utf8(bytes.clone()).map_err(|error| {
                    PluginError::invalid(format!("skill file `{path}` is not UTF-8: {error}"))
                })?;
                entries.push((path.clone(), text));
            }
        }
        Ok(entries)
    }
}

/// Local registry rooted at a directory containing `plugins/`.
#[derive(Debug, Clone)]
pub struct PluginRegistry {
    root: PathBuf,
}

impl PluginRegistry {
    /// Opens or creates a registry at `root`.
    pub fn new(root: PathBuf) -> PluginResult<Self> {
        fs::create_dir_all(root.join(PLUGINS_DIR))?;
        Ok(Self { root })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn plugins_dir(&self) -> PathBuf {
        self.root.join(PLUGINS_DIR)
    }

    fn staging_dir(&self) -> PathBuf {
        self.root.join("staging")
    }

    fn fresh_stage_path(&self, id: &str, tag: &str) -> PluginResult<PathBuf> {
        let staging = self.staging_dir();
        fs::create_dir_all(&staging)?;
        let unique = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let safe_id: String = id
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        Ok(staging.join(format!(
            "{tag}-{safe_id}-{}-{unique}",
            std::process::id()
        )))
    }

    /// Lists installed plugins in deterministic id order.
    pub fn list(&self) -> PluginResult<Vec<InstalledPlugin>> {
        let plugins_dir = self.plugins_dir();
        if !plugins_dir.exists() {
            return Ok(Vec::new());
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&plugins_dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                return Err(PluginError::UnsafePath(format!(
                    "plugin registry entry is a symlink: {}",
                    entry.path().display()
                )));
            }
            if !file_type.is_dir() {
                continue;
            }
            entries.push(entry.path());
        }
        entries.sort();
        let mut plugins = Vec::with_capacity(entries.len());
        for path in entries {
            let id = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| PluginError::invalid("plugin directory name is not UTF-8"))?
                .to_string();
            validate_id(&id)?;
            plugins.push(read_installed_plugin(&path, &id)?);
        }
        plugins.sort_by(|left, right| left.record.id.cmp(&right.record.id));
        Ok(plugins)
    }

    /// Returns one installed plugin by id after validating its files/checksum.
    pub fn get(&self, id: &str) -> PluginResult<InstalledPlugin> {
        validate_id(id)?;
        let path = self.plugins_dir().join(id);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(PluginError::UnsafePath(format!(
                        "installed plugin directory is a symlink: {}",
                        path.display()
                    )));
                }
                if !metadata.is_dir() {
                    return Err(PluginError::NotFound(id.to_string()));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PluginError::NotFound(id.to_string()));
            }
            Err(error) => return Err(PluginError::Io(error)),
        }
        read_installed_plugin(&path, id)
    }

    /// Installs a local development plugin directory containing `marketplace.json`
    /// and `plugin.wasm` plus an optional `README.md`.
    pub fn install_local(
        &self,
        source: &Path,
        version: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        let metadata = match fs::symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PluginError::NotFound(format!(
                    "plugin source directory `{}` does not exist",
                    source.display()
                )));
            }
            Err(error) => return Err(PluginError::Io(error)),
        };
        if metadata.file_type().is_symlink() {
            return Err(PluginError::UnsafePath(format!(
                "plugin source directory is a symlink: {}",
                source.display()
            )));
        }
        if !metadata.is_dir() {
            return Err(PluginError::invalid(format!(
                "plugin source is not a directory: {}",
                source.display()
            )));
        }
        let metadata_path = source.join(METADATA_FILE);
        let metadata_bytes = read_source_file(&metadata_path, MAX_METADATA_BYTES, true)?
            .ok_or_else(|| PluginError::invalid("missing marketplace.json"))?;
        let metadata_text = String::from_utf8(metadata_bytes).map_err(|error| {
            PluginError::invalid(format!("marketplace.json is not UTF-8: {error}"))
        })?;
        let manifest = PluginManifest::from_json(&metadata_text)?;

        let wasm_path = source.join(PLUGIN_WASM_FILE);
        let wasm = read_source_file(&wasm_path, MAX_PLUGIN_WASM_BYTES, true)?
            .ok_or_else(|| PluginError::invalid("missing plugin.wasm"))?;

        let mut readme = None;
        for name in ["README.md", "readme.md"] {
            if let Some(bytes) = read_source_file(&source.join(name), MAX_README_BYTES, false)? {
                readme = Some(bytes);
                break;
            }
        }

        let skills = read_skill_files_from_dir(source, &manifest)?;
        let version = version.unwrap_or(DEFAULT_LOCAL_VERSION);
        validate_version(version)?;
        self.install_package(
            &manifest,
            &wasm,
            readme.as_deref(),
            &skills,
            version,
            None,
            None,
            None,
        )
    }

    /// Installs prepared plugin bytes as a new installed plugin.
    pub fn install_from_bytes(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_from_bytes_with_asset(manifest, wasm, version, tag, repository, None)
    }

    /// Installs prepared plugin bytes and records the marketplace release
    /// asset file name (for suite installs).
    pub fn install_from_bytes_with_asset(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_from_bytes_with_asset_and_skills(
            manifest,
            wasm,
            version,
            tag,
            repository,
            asset,
            &BTreeMap::new(),
        )
    }

    /// Installs prepared plugin bytes and records the marketplace release
    /// asset file name plus validated plugin-shipped skill files.
    pub fn install_from_bytes_with_asset_and_skills(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
        skills: &BTreeMap<String, Vec<u8>>,
    ) -> PluginResult<InstalledPlugin> {
        self.install_package(
            manifest, wasm, None, skills, version, tag, repository, asset,
        )
    }

    fn install_package(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        readme: Option<&[u8]>,
        skills: &BTreeMap<String, Vec<u8>>,
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        manifest.validate()?;
        validate_id(&manifest.id)?;
        if manifest.plugin_type != PLUGIN_TYPE_EFFECT {
            return Err(PluginError::invalid("only effect plugins can be installed"));
        }
        validate_version(version)?;
        if let Some(asset) = asset {
            validate_asset_filename(asset)?;
        }
        validate_wasm_payload(wasm)?;
        validate_skill_payloads(manifest, skills)?;
        if let Some(readme) = readme {
            if readme.len() as u64 > MAX_README_BYTES {
                return Err(PluginError::invalid(format!(
                    "README of {} bytes exceeds the {MAX_README_BYTES} byte limit",
                    readme.len()
                )));
            }
        }
        let target = self.plugins_dir().join(&manifest.id);
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PluginError::UnsafePath(format!(
                    "installed plugin path is a symlink: {}",
                    target.display()
                )));
            }
            Ok(_) => return Err(PluginError::AlreadyInstalled(manifest.id.clone())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(PluginError::Io(error)),
        }
        let checksum = blake3_hex(wasm);
        let record = InstalledRecord {
            id: manifest.id.clone(),
            version: version.to_string(),
            tag: tag.map(str::to_string),
            repository: repository.map(str::to_string),
            asset: asset.map(str::to_string),
            checksum: checksum.clone(),
            enabled: true,
            plugin_type: PLUGIN_TYPE_EFFECT.to_string(),
            effect: manifest.effect.clone(),
            skills: manifest.skills.clone(),
        };
        let stage = self.fresh_stage_path(&manifest.id, "install")?;
        let result = (|| -> PluginResult<InstalledPlugin> {
            write_package(&stage, manifest, wasm, readme, skills, &record)?;
            fs::rename(&stage, &target).map_err(|error| {
                PluginError::Io(io::Error::new(
                    error.kind(),
                    format!("cannot publish installed plugin `{}`: {error}", manifest.id),
                ))
            })?;
            Ok(InstalledPlugin {
                record,
                manifest: manifest.clone(),
                path: target.clone(),
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&stage);
        }
        result
    }

    /// Atomically replaces installed plugin bytes, preserving the enabled
    /// state and existing tag/repository provenance when not provided.
    pub fn update_from_bytes(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.update_from_bytes_with_asset(manifest, wasm, version, tag, repository, None)
    }

    /// Atomically replaces installed plugin bytes and records a marketplace
    /// release asset file name, preserving the enabled state and existing
    /// tag/repository/asset provenance when not provided.
    pub fn update_from_bytes_with_asset(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
    ) -> PluginResult<InstalledPlugin> {
        self.update_from_bytes_with_asset_and_skills(
            manifest,
            wasm,
            version,
            tag,
            repository,
            asset,
            &BTreeMap::new(),
        )
    }

    /// Atomically replaces installed plugin bytes, asset provenance, and
    /// plugin-shipped skill files while preserving the enabled state.
    pub fn update_from_bytes_with_asset_and_skills(
        &self,
        manifest: &PluginManifest,
        wasm: &[u8],
        version: &str,
        tag: Option<&str>,
        repository: Option<&str>,
        asset: Option<&str>,
        skills: &BTreeMap<String, Vec<u8>>,
    ) -> PluginResult<InstalledPlugin> {
        manifest.validate()?;
        validate_id(&manifest.id)?;
        let existing = self.get(&manifest.id)?;
        validate_version(version)?;
        if let Some(asset) = asset {
            validate_asset_filename(asset)?;
        }
        validate_wasm_payload(wasm)?;
        validate_skill_payloads(manifest, skills)?;
        let checksum = blake3_hex(wasm);
        let record = InstalledRecord {
            id: manifest.id.clone(),
            version: version.to_string(),
            tag: tag.map(str::to_string).or(existing.record.tag),
            repository: repository
                .map(str::to_string)
                .or(existing.record.repository),
            asset: asset.map(str::to_string).or(existing.record.asset),
            checksum,
            enabled: existing.record.enabled,
            plugin_type: PLUGIN_TYPE_EFFECT.to_string(),
            effect: manifest.effect.clone(),
            skills: manifest.skills.clone(),
        };
        let target = self.plugins_dir().join(&manifest.id);
        let stage = self.fresh_stage_path(&manifest.id, "update")?;
        let backup = self.fresh_stage_path(&manifest.id, "backup")?;
        let result = (|| -> PluginResult<InstalledPlugin> {
            write_package(&stage, manifest, wasm, None, skills, &record)?;
            fs::rename(&target, &backup).map_err(|error| {
                PluginError::Io(io::Error::new(
                    error.kind(),
                    format!("cannot stage installed plugin `{}`: {error}", manifest.id),
                ))
            })?;
            if let Err(error) = fs::rename(&stage, &target) {
                let restore = fs::rename(&backup, &target);
                let _ = fs::remove_dir_all(&stage);
                return Err(PluginError::Io(io::Error::new(
                    error.kind(),
                    match restore {
                        Ok(()) => format!(
                            "cannot replace installed plugin `{}`: {error}; previous version restored",
                            manifest.id
                        ),
                        Err(restore_error) => format!(
                            "cannot replace installed plugin `{}`: {error}; rollback failed: {restore_error}",
                            manifest.id
                        ),
                    },
                )));
            }
            let _ = fs::remove_dir_all(&backup);
            Ok(InstalledPlugin {
                record,
                manifest: manifest.clone(),
                path: target.clone(),
            })
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&stage);
            if !backup.exists() {
                // Nothing to clean up when the backup was restored; if the
                // stage failed before the swap the target is untouched.
            } else if !target.exists() {
                let _ = fs::rename(&backup, &target);
            }
        }
        result
    }

    /// Enables or disables an installed plugin by rewriting its record
    /// atomically.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> PluginResult<InstalledPlugin> {
        let plugin = self.get(id)?;
        if plugin.record.enabled == enabled {
            return Ok(plugin);
        }
        let mut record = plugin.record.clone();
        record.enabled = enabled;
        let raw = serde_json::to_vec_pretty(&record).map_err(|error| {
            PluginError::invalid(format!("cannot serialize installed record: {error}"))
        })?;
        fsutil::write_atomic(&plugin.path.join(RECORD_FILE), &raw)?;
        Ok(InstalledPlugin {
            record,
            manifest: plugin.manifest,
            path: plugin.path,
        })
    }

    /// Atomically removes an installed plugin.
    pub fn remove(&self, id: &str) -> PluginResult<()> {
        validate_id(id)?;
        let target = self.plugins_dir().join(id);
        match fs::symlink_metadata(&target) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(PluginError::UnsafePath(format!(
                        "installed plugin directory is a symlink: {}",
                        target.display()
                    )));
                }
                if !metadata.is_dir() {
                    return Err(PluginError::NotFound(id.to_string()));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PluginError::NotFound(id.to_string()));
            }
            Err(error) => return Err(PluginError::Io(error)),
        }
        let trash = self.fresh_stage_path(id, "remove")?;
        fs::rename(&target, &trash).map_err(|error| {
            PluginError::Io(io::Error::new(
                error.kind(),
                format!("cannot remove installed plugin `{id}`: {error}"),
            ))
        })?;
        if let Err(error) = fs::remove_dir_all(&trash) {
            let restore = fs::rename(&trash, &target);
            return Err(PluginError::Io(io::Error::new(
                error.kind(),
                match restore {
                    Ok(()) => format!("cannot remove installed plugin `{id}`: {error}; restored"),
                    Err(restore_error) => format!(
                        "cannot remove installed plugin `{id}`: {error}; restore failed: {restore_error}"
                    ),
                },
            )));
        }
        Ok(())
    }
}

fn validate_id(id: &str) -> PluginResult<()> {
    NodeId::new(id)
        .map(|_| ())
        .map_err(|error| PluginError::invalid(format!("invalid plugin id `{id}`: {error}")))
}

fn validate_wasm_payload(wasm: &[u8]) -> PluginResult<()> {
    if wasm.len() as u64 > MAX_PLUGIN_WASM_BYTES {
        return Err(PluginError::invalid(format!(
            "plugin.wasm is {} bytes, above the {MAX_PLUGIN_WASM_BYTES} byte limit",
            wasm.len()
        )));
    }
    validate_wasm_header(wasm)
}

fn read_source_file(path: &Path, max_bytes: u64, required: bool) -> PluginResult<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if required {
                return Err(PluginError::NotFound(format!(
                    "plugin source is missing `{}`",
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                )));
            }
            return Ok(None);
        }
        Err(error) => return Err(PluginError::Io(error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(PluginError::UnsafePath(format!(
            "plugin source contains a symlink: {}",
            path.display()
        )));
    }
    if !metadata.is_file() {
        return Err(PluginError::invalid(format!(
            "plugin source entry is not a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > max_bytes {
        return Err(PluginError::invalid(format!(
            "`{}` is {} bytes, above the {max_bytes} byte limit",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > max_bytes {
        return Err(PluginError::invalid(format!(
            "`{}` exceeds the {max_bytes} byte limit",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

fn validate_skill_payloads(
    manifest: &PluginManifest,
    skills: &BTreeMap<String, Vec<u8>>,
) -> PluginResult<()> {
    for path in skills.keys() {
        if !manifest.skills.iter().any(|declared| declared == path) {
            return Err(PluginError::invalid(format!(
                "skill file `{path}` is not declared in marketplace.json"
            )));
        }
    }
    let mut total = 0u64;
    for path in &manifest.skills {
        let bytes = skills.get(path).ok_or_else(|| {
            PluginError::invalid(format!("missing plugin-shipped skill file `{path}`"))
        })?;
        validate_skill_bytes(path, bytes)?;
        total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
            PluginError::invalid("plugin-shipped skill files exceed the total size limit")
        })?;
    }
    if total > MAX_SKILL_TOTAL_BYTES {
        return Err(PluginError::invalid(format!(
            "plugin-shipped skill files are {total} bytes, above the {MAX_SKILL_TOTAL_BYTES} byte total limit"
        )));
    }
    Ok(())
}

fn read_skill_files_from_dir(
    directory: &Path,
    manifest: &PluginManifest,
) -> PluginResult<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for path in &manifest.skills {
        validate_skill_path(path)?;
        let mut current = directory.to_path_buf();
        let components: Vec<&str> = path.split('/').collect();
        for (index, component) in components.iter().enumerate() {
            current.push(*component);
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(PluginError::NotFound(format!(
                        "plugin skill file `{path}` is missing"
                    )));
                }
                Err(error) => return Err(PluginError::Io(error)),
            };
            if metadata.file_type().is_symlink() {
                return Err(PluginError::UnsafePath(format!(
                    "plugin skill path contains a symlink: {}",
                    current.display()
                )));
            }
            if index + 1 < components.len() {
                if !metadata.is_dir() {
                    return Err(PluginError::invalid(format!(
                        "plugin skill path `{path}` parent is not a directory"
                    )));
                }
            } else if !metadata.is_file() {
                return Err(PluginError::invalid(format!(
                    "plugin skill path `{path}` is not a regular file"
                )));
            }
        }
        let bytes = read_source_file(&directory.join(path.as_str()), MAX_SKILL_FILE_BYTES, true)?
            .ok_or_else(|| PluginError::invalid(format!("missing skill file `{path}`")))?;
        validate_skill_bytes(path, &bytes)?;
        total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
            PluginError::invalid("plugin-shipped skill files exceed the total size limit")
        })?;
        if total > MAX_SKILL_TOTAL_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin-shipped skill files are {total} bytes, above the {MAX_SKILL_TOTAL_BYTES} byte total limit"
            )));
        }
        files.insert(path.clone(), bytes);
    }
    Ok(files)
}

fn write_package(
    directory: &Path,
    manifest: &PluginManifest,
    wasm: &[u8],
    readme: Option<&[u8]>,
    skills: &BTreeMap<String, Vec<u8>>,
    record: &InstalledRecord,
) -> PluginResult<()> {
    fs::create_dir_all(directory)?;
    let metadata_json = serde_json::to_vec_pretty(manifest).map_err(|error| {
        PluginError::invalid(format!("cannot serialize marketplace.json: {error}"))
    })?;
    fsutil::write_atomic(&directory.join(METADATA_FILE), &metadata_json)?;
    fsutil::write_atomic(&directory.join(PLUGIN_WASM_FILE), wasm)?;
    if let Some(readme) = readme {
        fsutil::write_atomic(&directory.join(README_FILE), readme)?;
    }
    for path in &manifest.skills {
        let bytes = skills.get(path).ok_or_else(|| {
            PluginError::invalid(format!("missing plugin-shipped skill file `{path}`"))
        })?;
        fsutil::write_atomic(&directory.join(path.as_str()), bytes)?;
    }
    let record_json = serde_json::to_vec_pretty(record).map_err(|error| {
        PluginError::invalid(format!("cannot serialize installed record: {error}"))
    })?;
    fsutil::write_atomic(&directory.join(RECORD_FILE), &record_json)?;
    Ok(())
}

fn read_installed_plugin(path: &Path, expected_id: &str) -> PluginResult<InstalledPlugin> {
    let metadata_bytes = fsutil::read_regular_file_bounded(&path.join(METADATA_FILE), MAX_METADATA_BYTES)
        .map_err(|error| map_read_error(&path.join(METADATA_FILE), error))?;
    let metadata_text = String::from_utf8(metadata_bytes).map_err(|error| {
        PluginError::invalid(format!("installed marketplace.json is not UTF-8: {error}"))
    })?;
    let manifest = PluginManifest::from_json(&metadata_text)?;
    if manifest.id != expected_id {
        return Err(PluginError::invalid(format!(
            "installed metadata id `{}` does not match directory `{expected_id}`",
            manifest.id
        )));
    }
    let record_bytes = fsutil::read_regular_file_bounded(&path.join(RECORD_FILE), MAX_RECORD_BYTES)
        .map_err(|error| map_read_error(&path.join(RECORD_FILE), error))?;
    let record: InstalledRecord = serde_json::from_slice(&record_bytes)
        .map_err(|error| PluginError::invalid(format!("invalid installed record JSON: {error}")))?;
    if record.id != manifest.id {
        return Err(PluginError::invalid(format!(
            "installed record id `{}` does not match metadata id `{}`",
            record.id, manifest.id
        )));
    }
    if record.plugin_type != PLUGIN_TYPE_EFFECT || manifest.plugin_type != PLUGIN_TYPE_EFFECT {
        return Err(PluginError::invalid(
            "installed plugin is not an effect plugin",
        ));
    }
    if record.effect != manifest.effect {
        return Err(PluginError::invalid(
            "installed record effect metadata does not match marketplace.json",
        ));
    }
    if record.skills != manifest.skills {
        return Err(PluginError::invalid(
            "installed record skills do not match marketplace.json",
        ));
    }
    let _ = read_skill_files_from_dir(path, &manifest)?;
    if let Some(asset) = &record.asset {
        validate_asset_filename(asset)?;
    }
    validate_version(&record.version)?;
    let wasm = fsutil::read_regular_file_bounded(&path.join(PLUGIN_WASM_FILE), MAX_PLUGIN_WASM_BYTES)
        .map_err(|error| map_read_error(&path.join(PLUGIN_WASM_FILE), error))?;
    validate_wasm_header(&wasm)?;
    let actual = blake3_hex(&wasm);
    if !actual.eq_ignore_ascii_case(&record.checksum) {
        return Err(PluginError::Checksum(format!(
            "installed plugin `{expected_id}` expected {}, got {actual}",
            record.checksum
        )));
    }
    Ok(InstalledPlugin {
        record,
        manifest,
        path: path.to_path_buf(),
    })
}

fn map_read_error(path: &Path, error: io::Error) -> PluginError {
    match error.kind() {
        io::ErrorKind::NotFound => PluginError::NotFound(path.display().to_string()),
        io::ErrorKind::InvalidInput => {
            PluginError::UnsafePath(format!("{}: {error}", path.display()))
        }
        _ => PluginError::Io(error),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{PluginRegistry, DEFAULT_LOCAL_VERSION};
    use crate::manifest::{
        validate_wasm_header, EffectMetadata, PluginManifest, PLUGIN_SCHEMA,
    };

    fn unique_root(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "ninocut-plugins-unit-{}-{unique}-{label}",
            std::process::id()
        ))
    }

    fn sample_manifest(id: &str) -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: id.to_string(),
            name: "Test Effect".to_string(),
            plugin_type: "effect".to_string(),
            description: String::new(),
            author: String::new(),
            license: "MIT".to_string(),
            skills: Vec::new(),
            effect: EffectMetadata {
                name: "Test Effect".to_string(),
                description: String::new(),
                media: crate::manifest::EffectMedia::Image,
                state_bytes: 0,
                params: Vec::new(),
                inputs: Vec::new(),
                output: None,
                presets: Vec::new(),
            },
        }
    }

    const WASM: &[u8] = b"\0asm\x01\0\0\0";

    #[test]
    fn installs_updates_preserves_enabled_and_removes() {
        let root = unique_root("lifecycle");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        std::fs::write(source.join("README.md"), "hello").unwrap();

        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        let installed = registry.install_local(&source, None).unwrap();
        assert!(installed.record.enabled);
        assert_eq!(installed.record.version, DEFAULT_LOCAL_VERSION);
        assert!(validate_wasm_header(WASM).is_ok());
        assert!(registry.list().unwrap().len() == 1);

        let disabled = registry.set_enabled("com.example.test", false).unwrap();
        assert!(!disabled.record.enabled);
        let updated = registry
            .update_from_bytes(
                &sample_manifest("com.example.test"),
                b"\0asm\x01\0\0\0\x01",
                "1.2.3",
                Some("v1.2.3"),
                Some("https://github.com/acme/test"),
            )
            .unwrap();
        assert!(!updated.record.enabled);
        assert_eq!(updated.record.version, "1.2.3");
        assert_eq!(updated.record.tag.as_deref(), Some("v1.2.3"));
        assert!(registry.get("com.example.test").unwrap().record.enabled == false);
        assert_eq!(registry.list().unwrap()[0].record.version, "1.2.3");

        registry.remove("com.example.test").unwrap();
        assert!(registry.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_invalid_wasm_checksum_tampering_and_duplicates() {
        let root = unique_root("reject");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        let registry = PluginRegistry::new(root.join("registry")).unwrap();
        registry.install_local(&source, Some("1.0.0")).unwrap();
        let duplicate = registry.install_local(&source, Some("1.0.0")).unwrap_err();
        assert_eq!(duplicate.code(), "plugin.already_installed");
        let installed = registry.get("com.example.test").unwrap();
        std::fs::write(installed.path.join("plugin.wasm"), b"\0asm\x01\0\0\0x").unwrap();
        let error = registry.get("com.example.test").unwrap_err();
        assert_eq!(error.code(), "plugin.checksum");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_symlinked_source_files() {
        let root = unique_root("symlink");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(root.join("real.wasm"), WASM).unwrap();
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&sample_manifest("com.example.test")).unwrap(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("real.wasm"), source.join("plugin.wasm")).unwrap();
            let registry = PluginRegistry::new(root.join("registry")).unwrap();
            let error = registry.install_local(&source, None).unwrap_err();
            assert_eq!(error.code(), "plugin.unsafe_path");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
