//! Native `.ncx` plugin package format (`ninocut.plugin-package/v1`).
//!
//! A `.ncx` package is a ZIP archive containing:
//! - `manifest.json` (package wrapper with semver version metadata and the
//!   existing `ninocut.plugin/v2` or `ninocut.plugin/v3` manifest),
//! - `effect.wasm` (sandboxed effect-only WebAssembly payload),
//! - optional `README.md`,
//! - optional skill files listed in the embedded manifest `skills`,
//! - optional `assets/...` presets/resources.
//!
//! Validation treats the archive as untrusted input: only safe relative paths
//! are accepted, directory/symlink/encrypted/duplicate entries are rejected,
//! entry count and compressed/uncompressed sizes are bounded, text/JSON is
//! strict UTF-8, and checksums are verified when declared. No native DLL,
//! Web/JS plugin, runtime, or capability grants are introduced; the embedded
//! WASM remains effect-only and sandboxed.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::Path;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::manifest::{
    blake3_hex, sha256_hex, validate_skill_bytes, validate_skill_path, validate_wasm_header,
    EffectMetadata, PluginManifest, MAX_SKILL_FILE_BYTES,
};
use crate::registry::{MAX_PLUGIN_WASM_BYTES, MAX_README_BYTES};
use crate::{PluginError, PluginResult};

/// Package wrapper schema identifier stored in `manifest.json`.
pub const NCX_PACKAGE_SCHEMA: &str = "ninocut.plugin-package/v1";
/// Stable package format identifier recorded in installed records.
pub const NCX_PACKAGE_FORMAT: &str = "ninocut.ncx/v1";
/// Native plugin package file extension (without the dot).
pub const NCX_EXTENSION: &str = "ncx";
/// Required package manifest entry name inside the ZIP archive.
pub const NCX_MANIFEST_FILE: &str = "manifest.json";
/// Required compiled WebAssembly payload entry name inside the ZIP archive.
pub const NCX_WASM_FILE: &str = "effect.wasm";
/// Optional README entry name inside the ZIP archive.
pub const NCX_README_FILE: &str = "README.md";
/// Maximum number of ZIP entries in one package.
pub const MAX_NCX_ENTRIES: usize = 256;
/// Maximum archive size in bytes.
pub const MAX_NCX_PACKAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum wrapper `manifest.json` size in bytes.
pub const MAX_NCX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// Maximum total uncompressed payload size in bytes.
pub const MAX_NCX_TOTAL_UNCOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum size of one `assets/` file in bytes.
pub const MAX_NCX_ASSET_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum total size of all `assets/` files in bytes.
pub const MAX_NCX_ASSET_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum package-relative path length in bytes.
pub const MAX_NCX_PATH_LEN: usize = 256;

/// Optional `effect_wasm` checksum declaration in `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NcxWasmChecksum {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub blake3: String,
    pub sha256: String,
}

impl NcxWasmChecksum {
    fn validate_shape(&self) -> PluginResult<()> {
        validate_hex64("effect_wasm.blake3", &self.blake3)?;
        validate_hex64("effect_wasm.sha256", &self.sha256)?;
        if let Some(size) = self.size {
            if size < 8 || size > MAX_PLUGIN_WASM_BYTES {
                return Err(PluginError::invalid(format!(
                    "effect_wasm.size {size} is outside 8..={MAX_PLUGIN_WASM_BYTES}"
                )));
            }
        }
        Ok(())
    }
}

/// `.ncx` package wrapper stored as `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NcxManifest {
    pub schema: String,
    /// Package semantic version.
    pub version: String,
    /// Optional effect semantic version; defaults to `version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_version: Option<String>,
    /// Existing effect-only plugin manifest (`ninocut.plugin/v2` or `v3`).
    pub plugin: PluginManifest,
    /// Optional expected checksums for `effect.wasm`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_wasm: Option<NcxWasmChecksum>,
}

impl NcxManifest {
    /// Parses and validates a wrapper manifest JSON document.
    pub fn from_json(raw: &str) -> PluginResult<Self> {
        if raw.len() as u64 > MAX_NCX_MANIFEST_BYTES {
            return Err(PluginError::PackageLimit(format!(
                "manifest.json is {} bytes, above the {MAX_NCX_MANIFEST_BYTES} byte limit",
                raw.len()
            )));
        }
        let manifest: Self = serde_json::from_str(raw).map_err(|error| {
            PluginError::invalid(format!("invalid .ncx manifest.json: {error}"))
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates schema, semver versions, embedded plugin manifest, and
    /// checksum metadata shape.
    pub fn validate(&self) -> PluginResult<()> {
        if self.schema != NCX_PACKAGE_SCHEMA {
            return Err(PluginError::IncompatiblePackage(format!(
                "unsupported .ncx package schema `{}`, expected `{NCX_PACKAGE_SCHEMA}`",
                self.schema
            )));
        }
        Version::parse(&self.version).map_err(|error| {
            PluginError::IncompatiblePackage(format!(
                "invalid .ncx package version `{}`: {error}",
                self.version
            ))
        })?;
        if let Some(effect_version) = &self.effect_version {
            Version::parse(effect_version).map_err(|error| {
                PluginError::IncompatiblePackage(format!(
                    "invalid .ncx effect_version `{effect_version}`: {error}"
                ))
            })?;
        }
        self.plugin.validate()?;
        if let Some(checksums) = &self.effect_wasm {
            checksums.validate_shape()?;
        }
        Ok(())
    }

    /// Resolved effect version (explicit `effect_version` or package `version`).
    #[must_use]
    pub fn resolved_effect_version(&self) -> &str {
        self.effect_version
            .as_deref()
            .unwrap_or(self.version.as_str())
    }

    /// Canonical release tag recorded for this package (`v<version>`).
    #[must_use]
    pub fn tag(&self) -> String {
        format!("v{}", self.version)
    }
}

/// Checksum summary for the package archive or embedded WASM payload.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NcxChecksumSummary {
    pub size: u64,
    pub blake3: String,
    pub sha256: String,
}

/// One file entry inside a validated `.ncx` package.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NcxFileInfo {
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub blake3: String,
    pub sha256: String,
}

/// Validated in-memory `.ncx` package.
#[derive(Debug, Clone)]
pub struct NcxPackage {
    pub manifest: NcxManifest,
    pub wasm: Vec<u8>,
    pub readme: Option<Vec<u8>>,
    pub skills: BTreeMap<String, Vec<u8>>,
    pub assets: BTreeMap<String, Vec<u8>>,
    pub package_size: u64,
    pub package_blake3: String,
    pub package_sha256: String,
    pub wasm_blake3: String,
    pub wasm_sha256: String,
    pub files: Vec<NcxFileInfo>,
}

/// Non-mutating summary returned by `plugin inspect`.
#[derive(Debug, Clone, Serialize)]
pub struct NcxInspectReport {
    pub format: String,
    pub schema: String,
    pub version: String,
    pub effect_version: String,
    pub tag: String,
    pub package: NcxChecksumSummary,
    pub id: String,
    pub name: String,
    pub plugin_schema: String,
    pub effect: EffectMetadata,
    pub manifest: PluginManifest,
    pub wasm: NcxChecksumSummary,
    pub readme: Option<String>,
    pub skills: Vec<String>,
    pub assets: Vec<String>,
    pub files: Vec<NcxFileInfo>,
}

impl NcxPackage {
    /// Reads, bounds-checks, and validates a local `.ncx` file.
    pub fn from_path(path: &Path) -> PluginResult<Self> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(PluginError::NotFound(format!(
                    ".ncx plugin package `{}` does not exist",
                    path.display()
                )));
            }
            Err(error) => return Err(PluginError::Io(error)),
        };
        if metadata.file_type().is_symlink() {
            return Err(PluginError::UnsafePath(format!(
                "plugin package is a symlink: {}",
                path.display()
            )));
        }
        if !metadata.is_file() {
            return Err(PluginError::invalid(format!(
                "plugin package is not a regular file: {}",
                path.display()
            )));
        }
        if metadata.len() > MAX_NCX_PACKAGE_BYTES {
            return Err(PluginError::PackageLimit(format!(
                "plugin package `{}` is {} bytes, above the {MAX_NCX_PACKAGE_BYTES} byte limit",
                path.display(),
                metadata.len()
            )));
        }
        let bytes = crate::fsutil::read_regular_file_bounded(path, MAX_NCX_PACKAGE_BYTES)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => PluginError::NotFound(format!(
                    ".ncx plugin package `{}` does not exist",
                    path.display()
                )),
                std::io::ErrorKind::InvalidInput => {
                    PluginError::UnsafePath(format!("{}: {error}", path.display()))
                }
                std::io::ErrorKind::InvalidData => {
                    PluginError::PackageLimit(format!("{}: {error}", path.display()))
                }
                _ => PluginError::Io(error),
            })?;
        Self::from_bytes(&bytes)
    }

    /// Validates a `.ncx` ZIP archive held in memory.
    pub fn from_bytes(bytes: &[u8]) -> PluginResult<Self> {
        if bytes.len() as u64 > MAX_NCX_PACKAGE_BYTES {
            return Err(PluginError::PackageLimit(format!(
                ".ncx archive is {} bytes, above the {MAX_NCX_PACKAGE_BYTES} byte limit",
                bytes.len()
            )));
        }
        let package_size = bytes.len() as u64;
        let package_blake3 = blake3_hex(bytes);
        let package_sha256 = sha256_hex(bytes);
        let mut entries = read_zip_entries(bytes)?;

        let manifest_bytes = entries.remove(NCX_MANIFEST_FILE).ok_or_else(|| {
            PluginError::invalid("missing manifest.json in .ncx package")
        })?;
        if manifest_bytes.len() as u64 > MAX_NCX_MANIFEST_BYTES {
            return Err(PluginError::PackageLimit(format!(
                "manifest.json is {} bytes, above the {MAX_NCX_MANIFEST_BYTES} byte limit",
                manifest_bytes.len()
            )));
        }
        let manifest_text = std::str::from_utf8(&manifest_bytes).map_err(|error| {
            PluginError::invalid(format!("manifest.json is not valid UTF-8: {error}"))
        })?;
        let manifest = NcxManifest::from_json(manifest_text)?;
        let mut files = vec![file_info(NCX_MANIFEST_FILE, "manifest", &manifest_bytes)];

        let wasm = entries
            .remove(NCX_WASM_FILE)
            .ok_or_else(|| PluginError::invalid("missing effect.wasm in .ncx package"))?;
        if wasm.len() as u64 > MAX_PLUGIN_WASM_BYTES {
            return Err(PluginError::PackageLimit(format!(
                "effect.wasm is {} bytes, above the {MAX_PLUGIN_WASM_BYTES} byte limit",
                wasm.len()
            )));
        }
        validate_wasm_header(&wasm)?;
        let wasm_blake3 = blake3_hex(&wasm);
        let wasm_sha256 = sha256_hex(&wasm);
        verify_wasm_checksums(&manifest, &wasm, &wasm_blake3, &wasm_sha256)?;
        files.push(file_info(NCX_WASM_FILE, "wasm", &wasm));

        let readme = entries.remove(NCX_README_FILE);
        if let Some(readme_bytes) = &readme {
            if readme_bytes.len() as u64 > MAX_README_BYTES {
                return Err(PluginError::PackageLimit(format!(
                    "README.md is {} bytes, above the {MAX_README_BYTES} byte limit",
                    readme_bytes.len()
                )));
            }
            std::str::from_utf8(readme_bytes).map_err(|error| {
                PluginError::invalid(format!("README.md is not valid UTF-8: {error}"))
            })?;
            files.push(file_info(NCX_README_FILE, "readme", readme_bytes));
        }

        let mut skills = BTreeMap::new();
        for path in &manifest.plugin.skills {
            validate_skill_path(path)?;
            let bytes = entries.remove(path).ok_or_else(|| {
                PluginError::invalid(format!(
                    "missing declared skill file `{path}` in .ncx package"
                ))
            })?;
            validate_skill_bytes(path, &bytes)?;
            files.push(file_info(path, "skill", &bytes));
            skills.insert(path.clone(), bytes);
        }

        let mut assets = BTreeMap::new();
        let mut asset_total = 0u64;
        for (path, data) in entries {
            if !path.starts_with("assets/") {
                return Err(PluginError::invalid(format!(
                    "unexpected .ncx package entry `{path}`; allowed entries are {NCX_MANIFEST_FILE}, {NCX_WASM_FILE}, README.md, declared skills, and assets/..."
                )));
            }
            validate_ncx_asset_path(&path)?;
            if data.len() as u64 > MAX_NCX_ASSET_FILE_BYTES {
                return Err(PluginError::PackageLimit(format!(
                    "asset `{path}` is {} bytes, above the {MAX_NCX_ASSET_FILE_BYTES} byte limit",
                    data.len()
                )));
            }
            asset_total = asset_total.checked_add(data.len() as u64).ok_or_else(|| {
                PluginError::PackageLimit(
                    "package assets exceed the total size limit".to_string(),
                )
            })?;
            if asset_total > MAX_NCX_ASSET_TOTAL_BYTES {
                return Err(PluginError::PackageLimit(format!(
                    "package assets total {asset_total} bytes, above the {MAX_NCX_ASSET_TOTAL_BYTES} byte limit"
                )));
            }
            files.push(file_info(&path, "asset", &data));
            assets.insert(path, data);
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));

        Ok(Self {
            manifest,
            wasm,
            readme,
            skills,
            assets,
            package_size,
            package_blake3,
            package_sha256,
            wasm_blake3,
            wasm_sha256,
            files,
        })
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.manifest.plugin.id
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.manifest.version
    }

    #[must_use]
    pub fn effect_version(&self) -> &str {
        self.manifest.resolved_effect_version()
    }

    #[must_use]
    pub fn tag(&self) -> String {
        self.manifest.tag()
    }

    /// Builds the non-mutating summary returned by `plugin inspect`.
    #[must_use]
    pub fn inspect(&self) -> NcxInspectReport {
        let plugin = &self.manifest.plugin;
        NcxInspectReport {
            format: NCX_PACKAGE_FORMAT.to_string(),
            schema: self.manifest.schema.clone(),
            version: self.manifest.version.clone(),
            effect_version: self.effect_version().to_string(),
            tag: self.tag(),
            package: NcxChecksumSummary {
                size: self.package_size,
                blake3: self.package_blake3.clone(),
                sha256: self.package_sha256.clone(),
            },
            id: plugin.id.clone(),
            name: plugin.name.clone(),
            plugin_schema: plugin.schema.clone(),
            effect: plugin.effect.clone(),
            manifest: plugin.clone(),
            wasm: NcxChecksumSummary {
                size: self.wasm.len() as u64,
                blake3: self.wasm_blake3.clone(),
                sha256: self.wasm_sha256.clone(),
            },
            readme: self.readme.as_ref().map(|_| NCX_README_FILE.to_string()),
            skills: self.skills.keys().cloned().collect(),
            assets: self.assets.keys().cloned().collect(),
            files: self.files.clone(),
        }
    }
}

/// Validates a safe package-relative path (ASCII segments, no traversal,
/// absolute prefixes, drive/backslash separators, control characters, or
/// Windows device names).
pub fn validate_ncx_path(path: &str) -> PluginResult<()> {
    let invalid = |reason: &str| {
        PluginError::UnsafePackage(format!("unsafe .ncx entry path `{path}`: {reason}"))
    };
    if path.is_empty() || path.len() > MAX_NCX_PATH_LEN {
        return Err(invalid("path must be 1..=256 bytes"));
    }
    if path.starts_with('/') || path.ends_with('/') || path.contains("//") {
        return Err(invalid("path must not be absolute or contain empty segments"));
    }
    if path.contains('\\') {
        return Err(invalid("backslashes are not allowed"));
    }
    if path.contains(':') {
        return Err(invalid("drive prefixes and ':' are not allowed"));
    }
    for character in path.chars() {
        if character.is_control() || !character.is_ascii() {
            return Err(invalid("path must be printable ASCII"));
        }
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(invalid("'.' and '..' path segments are not allowed"));
        }
        if segment.len() > 128 {
            return Err(invalid("path segment is longer than 128 bytes"));
        }
        if segment.ends_with('.') || segment.ends_with(' ') || segment.starts_with(' ') {
            return Err(invalid("path segment has leading/trailing spaces or trailing dots"));
        }
        if !segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(invalid(
                "path segments may only contain ASCII letters, digits, '.', '_' and '-'",
            ));
        }
        if is_windows_reserved_name(segment) {
            return Err(invalid("Windows reserved device names are not allowed"));
        }
    }
    Ok(())
}

/// Validates a safe asset path (`assets/...`) as stored in an installed
/// package.
pub fn validate_ncx_asset_path(path: &str) -> PluginResult<()> {
    validate_ncx_path(path)?;
    if !path.starts_with("assets/") {
        return Err(PluginError::UnsafePackage(format!(
            "asset path `{path}` must start with `assets/`"
        )));
    }
    Ok(())
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && bytes[3].is_ascii_digit()
        && bytes[3] != b'0'
}

fn validate_hex64(label: &str, value: &str) -> PluginResult<()> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(PluginError::invalid(format!(
            "{label} must be a 64-character hexadecimal digest"
        )));
    }
    Ok(())
}

fn file_info(path: &str, kind: &str, bytes: &[u8]) -> NcxFileInfo {
    NcxFileInfo {
        path: path.to_string(),
        kind: kind.to_string(),
        size: bytes.len() as u64,
        blake3: blake3_hex(bytes),
        sha256: sha256_hex(bytes),
    }
}

fn verify_wasm_checksums(
    manifest: &NcxManifest,
    wasm: &[u8],
    actual_blake3: &str,
    actual_sha256: &str,
) -> PluginResult<()> {
    let Some(expected) = &manifest.effect_wasm else {
        return Ok(());
    };
    if let Some(size) = expected.size {
        if size != wasm.len() as u64 {
            return Err(PluginError::Checksum(format!(
                "effect.wasm size mismatch: manifest declares {size} bytes, got {}",
                wasm.len()
            )));
        }
    }
    if !expected.blake3.eq_ignore_ascii_case(actual_blake3) {
        return Err(PluginError::Checksum(format!(
            "effect.wasm BLAKE3 mismatch: manifest declares {}, got {actual_blake3}",
            expected.blake3
        )));
    }
    if !expected.sha256.eq_ignore_ascii_case(actual_sha256) {
        return Err(PluginError::Checksum(format!(
            "effect.wasm SHA-256 mismatch: manifest declares {}, got {actual_sha256}",
            expected.sha256
        )));
    }
    Ok(())
}

fn entry_size_limit(name: &str) -> u64 {
    if name == NCX_WASM_FILE {
        MAX_PLUGIN_WASM_BYTES
    } else if name == NCX_MANIFEST_FILE {
        MAX_NCX_MANIFEST_BYTES
    } else if name == NCX_README_FILE {
        MAX_README_BYTES
    } else if name == "SKILL.md"
        || (name.starts_with("skills/") && name.ends_with("/SKILL.md"))
    {
        MAX_SKILL_FILE_BYTES
    } else if name.starts_with("assets/") {
        MAX_NCX_ASSET_FILE_BYTES
    } else {
        MAX_NCX_TOTAL_UNCOMPRESSED_BYTES
    }
}

fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Preflights the raw ZIP central directory before the zip crate deduplicates
/// entries by name. This enforces the entry cap, strict UTF-8 safe names,
/// duplicate/case-collision rejection, and encrypted-entry rejection on the
/// authoritative central directory records.
fn preflight_zip_directory(bytes: &[u8]) -> PluginResult<usize> {
    if bytes.len() < 22 {
        return Err(PluginError::invalid(
            "invalid .ncx ZIP archive: missing end of central directory",
        ));
    }
    let search_start = bytes.len().saturating_sub(22 + 0xffff);
    let mut eocd = None;
    for index in (search_start..=bytes.len() - 22).rev() {
        if &bytes[index..index + 4] == b"PK\x05\x06" {
            let comment_len =
                read_le_u16(bytes, index + 20).unwrap_or(0) as usize;
            if index + 22 + comment_len == bytes.len() {
                eocd = Some(index);
                break;
            }
        }
    }
    let eocd = eocd.ok_or_else(|| {
        PluginError::invalid("invalid .ncx ZIP archive: missing end of central directory")
    })?;
    let disk_number = read_le_u16(bytes, eocd + 4).unwrap_or(0);
    let cd_disk = read_le_u16(bytes, eocd + 6).unwrap_or(0);
    let entries_disk = read_le_u16(bytes, eocd + 8).unwrap_or(0);
    let entries_total = read_le_u16(bytes, eocd + 10).unwrap_or(0);
    let cd_size = read_le_u32(bytes, eocd + 12).unwrap_or(0) as usize;
    let cd_offset = read_le_u32(bytes, eocd + 16).unwrap_or(0) as usize;
    if disk_number != 0 || cd_disk != 0 || entries_disk != entries_total {
        return Err(PluginError::UnsafePackage(
            "multi-disk .ncx ZIP archives are not supported".to_string(),
        ));
    }
    if entries_total == 0xffff || cd_offset == 0xffff_ffff || cd_size == 0xffff_ffff {
        return Err(PluginError::PackageLimit(
            "ZIP64 .ncx archives are not supported".to_string(),
        ));
    }
    let entry_count = entries_total as usize;
    if entry_count > MAX_NCX_ENTRIES {
        return Err(PluginError::PackageLimit(format!(
            ".ncx archive has {entry_count} entries, above the {MAX_NCX_ENTRIES} entry limit"
        )));
    }
    let cd_end = cd_offset.checked_add(cd_size).ok_or_else(|| {
        PluginError::invalid("invalid .ncx ZIP archive: central directory size overflow")
    })?;
    if cd_end != eocd {
        return Err(PluginError::invalid(
            "invalid .ncx ZIP archive: central directory bounds do not match EOCD",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut pos = cd_offset;
    for _ in 0..entry_count {
        let header_end = pos.checked_add(46).ok_or_else(|| {
            PluginError::invalid("invalid .ncx ZIP archive: central directory overflow")
        })?;
        if header_end > cd_end || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            return Err(PluginError::invalid(
                "invalid .ncx ZIP archive: malformed central directory entry",
            ));
        }
        let flags = read_le_u16(bytes, pos + 8).unwrap_or(0);
        if flags & 0x0001 != 0 {
            return Err(PluginError::UnsafePackage(
                ".ncx ZIP entry is encrypted".to_string(),
            ));
        }
        let name_len = read_le_u16(bytes, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_le_u16(bytes, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_le_u16(bytes, pos + 32).unwrap_or(0) as usize;
        let name_start = header_end;
        let name_end = name_start.checked_add(name_len).ok_or_else(|| {
            PluginError::invalid("invalid .ncx ZIP archive: entry name overflow")
        })?;
        let record_len = 46usize
            .checked_add(name_len)
            .and_then(|value| value.checked_add(extra_len))
            .and_then(|value| value.checked_add(comment_len))
            .ok_or_else(|| {
                PluginError::invalid("invalid .ncx ZIP archive: central directory overflow")
            })?;
        let next_pos = pos.checked_add(record_len).ok_or_else(|| {
            PluginError::invalid("invalid .ncx ZIP archive: central directory overflow")
        })?;
        if name_end > cd_end || next_pos > cd_end {
            return Err(PluginError::invalid(
                "invalid .ncx ZIP archive: central directory entry out of bounds",
            ));
        }
        let name = std::str::from_utf8(&bytes[name_start..name_end]).map_err(|error| {
            PluginError::UnsafePackage(format!(
                ".ncx entry name is not valid UTF-8: {error}"
            ))
        })?;
        validate_ncx_path(name)?;
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(PluginError::UnsafePackage(format!(
                ".ncx archive contains duplicate entry `{name}`"
            )));
        }
        pos = next_pos;
    }
    if pos != cd_end {
        return Err(PluginError::invalid(
            "invalid .ncx ZIP archive: trailing central directory data",
        ));
    }
    Ok(entry_count)
}

fn read_zip_entries(bytes: &[u8]) -> PluginResult<BTreeMap<String, Vec<u8>>> {
    let expected_entries = preflight_zip_directory(bytes)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|error| {
        PluginError::invalid(format!("invalid .ncx ZIP archive: {error}"))
    })?;
    if archive.len() > MAX_NCX_ENTRIES || archive.len() != expected_entries {
        return Err(PluginError::UnsafePackage(
            ".ncx archive contains duplicate or unsupported entries".to_string(),
        ));
    }
    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut seen_casefold = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            let message = error.to_string();
            let lower = message.to_ascii_lowercase();
            if lower.contains("password") || lower.contains("encrypt") {
                PluginError::UnsafePackage(format!(
                    ".ncx ZIP entry {index} is encrypted: {message}"
                ))
            } else {
                PluginError::invalid(format!("cannot read .ncx ZIP entry {index}: {message}"))
            }
        })?;
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|error| {
                PluginError::UnsafePackage(format!(
                    ".ncx entry name is not valid UTF-8: {error}"
                ))
            })?
            .to_string();
        validate_ncx_path(&name)?;
        if entry.is_dir() {
            return Err(PluginError::UnsafePackage(format!(
                ".ncx archive contains directory entry `{name}`; only regular files are allowed"
            )));
        }
        if entry.is_symlink() {
            return Err(PluginError::UnsafePackage(format!(
                ".ncx archive contains symlink entry `{name}`"
            )));
        }
        if let Some(mode) = entry.unix_mode() {
            let file_type = mode & 0o170000;
            if file_type == 0o120000 {
                return Err(PluginError::UnsafePackage(format!(
                    ".ncx archive contains symlink entry `{name}`"
                )));
            }
            if file_type != 0 && file_type != 0o100000 {
                return Err(PluginError::UnsafePackage(format!(
                    ".ncx archive entry `{name}` is not a regular file (mode {mode:o})"
                )));
            }
        }
        if entry.encrypted() {
            return Err(PluginError::UnsafePackage(format!(
                ".ncx archive entry `{name}` is encrypted"
            )));
        }
        if entries.contains_key(&name) || !seen_casefold.insert(name.to_ascii_lowercase()) {
            return Err(PluginError::UnsafePackage(format!(
                ".ncx archive contains duplicate entry `{name}`"
            )));
        }
        let declared_size = entry.size();
        let per_entry_limit = entry_size_limit(&name);
        if declared_size > per_entry_limit {
            return Err(PluginError::PackageLimit(format!(
                ".ncx entry `{name}` is {declared_size} bytes, above the {per_entry_limit} byte limit"
            )));
        }
        let total_with_declared = total.checked_add(declared_size).ok_or_else(|| {
            PluginError::PackageLimit(
                ".ncx uncompressed payload size overflow".to_string(),
            )
        })?;
        if total_with_declared > MAX_NCX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(PluginError::PackageLimit(format!(
                ".ncx uncompressed payload exceeds the {MAX_NCX_TOTAL_UNCOMPRESSED_BYTES} byte total limit"
            )));
        }
        let mut data = Vec::new();
        let mut limited = entry.take(per_entry_limit.saturating_add(1));
        limited.read_to_end(&mut data).map_err(|error| {
            PluginError::invalid(format!("cannot read .ncx entry `{name}`: {error}"))
        })?;
        if data.len() as u64 > per_entry_limit {
            return Err(PluginError::PackageLimit(format!(
                ".ncx entry `{name}` is {} bytes, above the {per_entry_limit} byte limit",
                data.len()
            )));
        }
        total = total.checked_add(data.len() as u64).ok_or_else(|| {
            PluginError::PackageLimit(
                ".ncx uncompressed payload size overflow".to_string(),
            )
        })?;
        if total > MAX_NCX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(PluginError::PackageLimit(format!(
                ".ncx uncompressed payload is {total} bytes, above the {MAX_NCX_TOTAL_UNCOMPRESSED_BYTES} byte total limit"
            )));
        }
        entries.insert(name, data);
    }
    Ok(entries)
}
