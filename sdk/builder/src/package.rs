//! Deterministic native `.ncx` plugin package writer for the SDK builder.
//!
//! The builder packages the validated project into a ZIP archive with fixed
//! entry order (UTF-8 path order), fixed DOS timestamp (1980-01-01 00:00:00),
//! fixed permissions (0644), and deflate compression. The archive contains
//! `manifest.json` (`ninocut.plugin-package/v1` wrapper plus the existing
//! plugin manifest and effect.wasm checksums), `effect.wasm`, `README.md`,
//! declared plugin skills, and any regular files under `assets/`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, ErrorKind, Write};
use std::path::{Path, PathBuf};

use semver::Version;

use crate::builder::MARKETPLACE_FILE;
use crate::error::BuildError;
use crate::metadata::parse_metadata;

/// Package wrapper schema identifier.
pub const NCX_PACKAGE_SCHEMA: &str = "ninocut.plugin-package/v1";
/// Stable package format identifier.
pub const NCX_PACKAGE_FORMAT: &str = "ninocut.ncx/v1";
/// Package manifest entry name.
pub const NCX_MANIFEST_FILE: &str = "manifest.json";
/// Compiled WASM entry name.
pub const NCX_WASM_FILE: &str = "effect.wasm";
/// Optional README entry name.
pub const NCX_README_FILE: &str = "README.md";
/// Default semantic version used when `--package-version` is omitted.
pub const DEFAULT_PACKAGE_VERSION: &str = "0.1.0";
/// Maximum ZIP entry count (matches host validation).
pub const MAX_NCX_ENTRIES: usize = 256;
/// Maximum archive size in bytes (matches host validation).
pub const MAX_NCX_PACKAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum manifest size in bytes (matches host validation).
pub const MAX_NCX_MANIFEST_BYTES: usize = 1024 * 1024;
/// Maximum total uncompressed size in bytes (matches host validation).
pub const MAX_NCX_TOTAL_UNCOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum asset file size in bytes (matches host validation).
pub const MAX_NCX_ASSET_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum total asset size in bytes (matches host validation).
pub const MAX_NCX_ASSET_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum package-relative path length (matches host validation).
pub const MAX_NCX_PATH_LEN: usize = 256;

const MAX_README_BYTES: u64 = 1024 * 1024;
const MAX_WASM_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;

/// Built `.ncx` package bytes and metadata.
#[derive(Debug, Clone)]
pub struct BuiltPackage {
    pub format: &'static str,
    pub schema: &'static str,
    pub version: String,
    pub tag: String,
    pub blake3: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub files: Vec<String>,
    pub skills: Vec<String>,
    pub assets: Vec<String>,
}

/// Builds a deterministic `.ncx` package from a validated project directory.
pub fn build_package(
    project_dir: &Path,
    readme_name: &str,
    wasm: &[u8],
    version: &str,
) -> Result<BuiltPackage, BuildError> {
    Version::parse(version).map_err(|error| {
        BuildError::new(
            "invalid_package_version",
            format!("invalid .ncx package version `{version}`: {error}"),
        )
    })?;
    if wasm.len() as u64 > MAX_WASM_BYTES {
        return Err(BuildError::new(
            "package_limit",
            format!(
                "compiled plugin.wasm is {} bytes, above the {MAX_WASM_BYTES} byte limit",
                wasm.len()
            ),
        ));
    }
    let raw_metadata = read_project_utf8(project_dir, MARKETPLACE_FILE)?;
    let metadata = parse_metadata(&raw_metadata)?;
    let raw_plugin: serde_json::Value = serde_json::from_str(&raw_metadata).map_err(|error| {
        BuildError::at(
            "invalid_metadata",
            MARKETPLACE_FILE,
            None,
            None,
            format!("invalid marketplace.json JSON: {error}"),
        )
    })?;

    let wasm_blake3 = blake3_hex(wasm);
    let wasm_sha256 = sha256_hex(wasm);
    let wrapper = serde_json::json!({
        "schema": NCX_PACKAGE_SCHEMA,
        "version": version,
        "effect_version": version,
        "plugin": raw_plugin,
        "effect_wasm": {
            "size": wasm.len(),
            "blake3": wasm_blake3,
            "sha256": wasm_sha256,
        },
    });
    let manifest_bytes = serde_json::to_vec_pretty(&wrapper).map_err(|error| {
        BuildError::new(
            "io_error",
            format!("cannot serialize .ncx manifest.json: {error}"),
        )
    })?;
    if manifest_bytes.len() > MAX_NCX_MANIFEST_BYTES {
        return Err(BuildError::new(
            "package_limit",
            format!(
                "manifest.json is {} bytes, above the {MAX_NCX_MANIFEST_BYTES} byte limit",
                manifest_bytes.len()
            ),
        ));
    }

    let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    entries.insert(NCX_MANIFEST_FILE.to_string(), manifest_bytes);
    entries.insert(NCX_WASM_FILE.to_string(), wasm.to_vec());

    let readme_bytes = read_project_file(project_dir, readme_name, MAX_README_BYTES)?;
    std::str::from_utf8(&readme_bytes).map_err(|error| {
        BuildError::at(
            "invalid_readme",
            readme_name,
            None,
            None,
            format!("README `{readme_name}` must be valid UTF-8: {error}"),
        )
    })?;
    entries.insert(NCX_README_FILE.to_string(), readme_bytes);

    for skill in &metadata.skills {
        let bytes = read_project_file(project_dir, skill, MAX_SKILL_FILE_BYTES)?;
        if bytes.is_empty() {
            return Err(BuildError::at(
                "invalid_skill",
                skill,
                None,
                None,
                format!("listed skill file `{skill}` must not be empty"),
            ));
        }
        std::str::from_utf8(&bytes).map_err(|error| {
            BuildError::at(
                "invalid_skill",
                skill,
                None,
                None,
                format!("listed skill file `{skill}` must be valid UTF-8: {error}"),
            )
        })?;
        entries.insert(skill.clone(), bytes);
    }

    let mut assets = Vec::new();
    let assets_dir = project_dir.join("assets");
    if assets_dir_exists(&assets_dir)? {
        let mut asset_total = 0u64;
        collect_assets(
            &assets_dir,
            "assets",
            &mut entries,
            &mut assets,
            &mut asset_total,
        )?;
    }
    if entries.len() > MAX_NCX_ENTRIES {
        return Err(BuildError::new(
            "package_limit",
            format!(
                ".ncx package has {} entries, above the {MAX_NCX_ENTRIES} entry limit",
                entries.len()
            ),
        ));
    }
    let mut total = 0u64;
    for (name, data) in &entries {
        total = total.checked_add(data.len() as u64).ok_or_else(|| {
            BuildError::new("package_limit", ".ncx uncompressed size overflow")
        })?;
        if total > MAX_NCX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(BuildError::new(
                "package_limit",
                format!(
                    ".ncx uncompressed payload exceeds the {MAX_NCX_TOTAL_UNCOMPRESSED_BYTES} byte total limit at `{name}`"
                ),
            ));
        }
    }

    let bytes = write_archive(&entries)?;
    if bytes.len() as u64 > MAX_NCX_PACKAGE_BYTES {
        return Err(BuildError::new(
            "package_limit",
            format!(
                ".ncx archive is {} bytes, above the {MAX_NCX_PACKAGE_BYTES} byte limit",
                bytes.len()
            ),
        ));
    }
    let files: Vec<String> = entries.keys().cloned().collect();
    let skills = metadata.skills.clone();
    Ok(BuiltPackage {
        format: NCX_PACKAGE_FORMAT,
        schema: NCX_PACKAGE_SCHEMA,
        version: version.to_string(),
        tag: format!("v{version}"),
        blake3: blake3_hex(&bytes),
        sha256: sha256_hex(&bytes),
        bytes,
        files,
        skills,
        assets,
    })
}

fn write_archive(entries: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, BuildError> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let timestamp = zip::DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).map_err(|error| {
        BuildError::new(
            "io_error",
            format!("cannot create deterministic ZIP timestamp: {error}"),
        )
    })?;
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(timestamp)
        .unix_permissions(0o644);
    for (name, data) in entries {
        writer.start_file(name.clone(), options).map_err(|error| {
            BuildError::new(
                "io_error",
                format!("cannot start .ncx ZIP entry `{name}`: {error}"),
            )
        })?;
        writer.write_all(data).map_err(|error| {
            BuildError::new(
                "io_error",
                format!("cannot write .ncx ZIP entry `{name}`: {error}"),
            )
        })?;
    }
    let cursor = writer.finish().map_err(|error| {
        BuildError::new("io_error", format!("cannot finish .ncx ZIP archive: {error}"))
    })?;
    Ok(cursor.into_inner())
}

fn read_project_utf8(dir: &Path, filename: &str) -> Result<String, BuildError> {
    let bytes = read_project_file(dir, filename, MAX_README_BYTES.max(1024 * 1024))?;
    String::from_utf8(bytes).map_err(|error| {
        BuildError::at(
            "io_error",
            filename,
            None,
            None,
            format!("`{filename}` is not valid UTF-8: {error}"),
        )
    })
}

fn read_project_file(dir: &Path, relative: &str, max_bytes: u64) -> Result<Vec<u8>, BuildError> {
    let path = relative_path(dir, relative);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            BuildError::at(
                "missing_file",
                relative,
                None,
                None,
                format!("missing required file `{relative}`"),
            )
        } else {
            BuildError::at(
                "io_error",
                relative,
                None,
                None,
                format!("cannot inspect `{relative}`: {error}"),
            )
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(BuildError::at(
            "unsafe_path",
            relative,
            None,
            None,
            format!("`{relative}` must not be a symbolic link"),
        ));
    }
    if !metadata.is_file() {
        return Err(BuildError::at(
            "io_error",
            relative,
            None,
            None,
            format!("`{relative}` must be a regular file"),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(BuildError::at(
            "package_limit",
            relative,
            None,
            None,
            format!(
                "`{relative}` is {} bytes, above the {max_bytes} byte limit",
                metadata.len()
            ),
        ));
    }
    let bytes = fs::read(&path).map_err(|error| {
        BuildError::at(
            "io_error",
            relative,
            None,
            None,
            format!("cannot read `{relative}`: {error}"),
        )
    })?;
    if bytes.len() as u64 > max_bytes {
        return Err(BuildError::at(
            "package_limit",
            relative,
            None,
            None,
            format!(
                "`{relative}` is {} bytes, above the {max_bytes} byte limit",
                bytes.len()
            ),
        ));
    }
    Ok(bytes)
}

fn relative_path(dir: &Path, relative: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
    }
    path
}

fn assets_dir_exists(path: &Path) -> Result<bool, BuildError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(BuildError::at(
                    "unsafe_path",
                    "assets",
                    None,
                    None,
                    "assets must not be a symbolic link",
                ));
            }
            if !metadata.is_dir() {
                return Err(BuildError::at(
                    "invalid_asset",
                    "assets",
                    None,
                    None,
                    "assets must be a directory",
                ));
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(BuildError::at(
            "io_error",
            "assets",
            None,
            None,
            format!("cannot inspect assets directory: {error}"),
        )),
    }
}

fn collect_assets(
    directory: &Path,
    prefix: &str,
    entries: &mut BTreeMap<String, Vec<u8>>,
    assets: &mut Vec<String>,
    total: &mut u64,
) -> Result<(), BuildError> {
    let mut children: Vec<fs::DirEntry> = fs::read_dir(directory)
        .map_err(|error| {
            BuildError::at(
                "io_error",
                prefix,
                None,
                None,
                format!("cannot list `{prefix}`: {error}"),
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            BuildError::at(
                "io_error",
                prefix,
                None,
                None,
                format!("cannot list `{prefix}`: {error}"),
            )
        })?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| BuildError::at("invalid_asset", prefix, None, None, "asset name is not UTF-8"))?;
        let relative = format!("{prefix}/{name}");
        validate_asset_path(&relative)?;
        let metadata = fs::symlink_metadata(child.path()).map_err(|error| {
            BuildError::at(
                "io_error",
                &relative,
                None,
                None,
                format!("cannot inspect `{relative}`: {error}"),
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(BuildError::at(
                "unsafe_path",
                &relative,
                None,
                None,
                format!("asset `{relative}` must not be a symbolic link"),
            ));
        }
        if metadata.is_dir() {
            collect_assets(&child.path(), &relative, entries, assets, total)?;
        } else if metadata.is_file() {
            if assets.len() >= MAX_NCX_ENTRIES {
                return Err(BuildError::at(
                    "package_limit",
                    &relative,
                    None,
                    None,
                    format!("package has more than {MAX_NCX_ENTRIES} assets"),
                ));
            }
            if metadata.len() > MAX_NCX_ASSET_FILE_BYTES {
                return Err(BuildError::at(
                    "package_limit",
                    &relative,
                    None,
                    None,
                    format!(
                        "asset `{relative}` is {} bytes, above the {MAX_NCX_ASSET_FILE_BYTES} byte limit",
                        metadata.len()
                    ),
                ));
            }
            *total = total.checked_add(metadata.len()).ok_or_else(|| {
                BuildError::new("package_limit", "package assets exceed the total size limit")
            })?;
            if *total > MAX_NCX_ASSET_TOTAL_BYTES {
                return Err(BuildError::new(
                    "package_limit",
                    format!(
                        "package assets total {} bytes, above the {MAX_NCX_ASSET_TOTAL_BYTES} byte limit",
                        *total
                    ),
                ));
            }
            let bytes = read_project_file(directory, &name, MAX_NCX_ASSET_FILE_BYTES).map_err(|_| {
                BuildError::at(
                    "io_error",
                    &relative,
                    None,
                    None,
                    format!("cannot read asset `{relative}`"),
                )
            })?;
            entries.insert(relative.clone(), bytes);
            assets.push(relative);
        } else {
            return Err(BuildError::at(
                "invalid_asset",
                &relative,
                None,
                None,
                format!("asset `{relative}` is not a regular file"),
            ));
        }
    }
    Ok(())
}

fn validate_asset_path(path: &str) -> Result<(), BuildError> {
    let invalid = |message: String| BuildError::at("invalid_asset", path, None, None, message);
    if !path.starts_with("assets/") {
        return Err(invalid("asset path must start with `assets/`".to_string()));
    }
    if path.is_empty() || path.len() > MAX_NCX_PATH_LEN {
        return Err(invalid("asset path must be 1..=256 bytes".to_string()));
    }
    if path.contains('\\') || path.contains(':') || path.contains("//") || path.ends_with('/') {
        return Err(invalid("asset path is not a safe relative path".to_string()));
    }
    for segment in path.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.len() > 128
            || segment.ends_with('.')
            || !segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(invalid(format!(
                "asset path segment `{segment}` is not safe"
            )));
        }
        if is_windows_reserved_name(segment) {
            return Err(invalid(format!(
                "asset path segment `{segment}` is a Windows reserved name"
            )));
        }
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

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        encoded.push_str(&format!("{byte:02x}"));
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::validate_asset_path;

    #[test]
    fn rejects_unsafe_asset_paths() {
        assert!(validate_asset_path("assets/presets/soft.json").is_ok());
        assert!(validate_asset_path("assets/../escape.json").is_err());
        assert!(validate_asset_path("assets\\escape.json").is_err());
        assert!(validate_asset_path("/assets/x.json").is_err());
        assert!(validate_asset_path("assets/CON").is_err());
        assert!(validate_asset_path("other/x.json").is_err());
    }
}
