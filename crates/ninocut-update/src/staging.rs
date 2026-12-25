//! Staging a downloaded version payload next to the installed application.
//!
//! A staged update lives at `app/.staging-<version>` and its engine copy at
//! `cache/.engine-<version>.staged`. Neither path is part of the active
//! installation until the swap succeeds. Failed or interrupted staging is
//! removed on the next update run.

use std::fs;
use std::path::{Path, PathBuf};

use ninocut_install::paths::{
    check_existing_within, copy_file_atomic_within, ensure_directory_within,
    ensure_root_directory, metadata_is_link_or_reparse, open_root, remove_dir_all_within,
    remove_file_within, validate_relative_path,
};
use ninocut_install::{
    APP_DIR, BIN_DIR, ENGINE_FILE, InstallError, InstallLayout, ManifestFile, Version, hash_file,
};

use crate::error::UpdateError;

/// Prefix of a staged version directory inside `app/`.
pub const STAGING_PREFIX: &str = ".staging-";
/// Prefix of a staged engine file inside `cache/`.
pub const STAGED_ENGINE_PREFIX: &str = ".engine-";
/// Suffix of a staged engine file.
pub const STAGED_ENGINE_SUFFIX: &str = ".staged";

/// A fully copied and hashed update payload, not yet active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    /// Version being staged.
    pub version: Version,
    /// Staging directory, `app/.staging-<version>`.
    pub directory: PathBuf,
    /// Staged engine copy inside `cache/`.
    pub engine: PathBuf,
    /// Staged application files with BLAKE3 hashes and sizes.
    pub files: Vec<ManifestFile>,
    /// BLAKE3 hash of the staged engine.
    pub engine_hash: String,
}

impl StagedUpdate {
    /// Number of staged payload files, excluding the engine.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.files.len()
    }
}

/// Deterministic staging directory for `version`.
#[must_use]
pub fn staging_dir(layout: &InstallLayout, version: &Version) -> PathBuf {
    layout
        .app_dir()
        .join(format!("{STAGING_PREFIX}{}", version.directory_name()))
}

/// Deterministic staged engine path for `version`.
#[must_use]
pub fn staged_engine_path(layout: &InstallLayout, version: &Version) -> PathBuf {
    layout.cache_dir().join(format!(
        "{STAGED_ENGINE_PREFIX}{}{STAGED_ENGINE_SUFFIX}",
        version.directory_name()
    ))
}

/// Copy `source/app/<version>` and `source/bin/ninocut.exe` into staging.
pub fn stage(
    layout: &InstallLayout,
    source: &Path,
    version: &Version,
) -> Result<StagedUpdate, UpdateError> {
    let source_metadata = fs::symlink_metadata(source).map_err(|error| {
        UpdateError::io(
            format!("failed to inspect update payload {}", source.display()),
            error,
        )
    })?;
    if metadata_is_link_or_reparse(&source_metadata) {
        return Err(UpdateError::invalid(format!(
            "update payload {} is a symlink, junction, or reparse point",
            source.display()
        )));
    }
    if !source_metadata.is_dir() {
        return Err(UpdateError::invalid(format!(
            "update payload {} is not a directory",
            source.display()
        )));
    }
    let source_app = source.join(APP_DIR).join(version.directory_name());
    let source_engine = source.join(BIN_DIR).join(ENGINE_FILE);
    let app_metadata = match fs::symlink_metadata(&source_app) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(UpdateError::NotFound {
                what: format!(
                    "version payload {} for version {version}",
                    source_app.display()
                ),
            });
        }
        Err(error) => {
            return Err(UpdateError::io(
                format!("failed to inspect {}", source_app.display()),
                error,
            ));
        }
    };
    if metadata_is_link_or_reparse(&app_metadata) {
        return Err(UpdateError::invalid(format!(
            "version payload {} is a symlink, junction, or reparse point",
            source_app.display()
        )));
    }
    if !app_metadata.is_dir() {
        return Err(UpdateError::NotFound {
            what: format!(
                "version payload {} for version {version}",
                source_app.display()
            ),
        });
    }
    let engine_metadata = match fs::symlink_metadata(&source_engine) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(UpdateError::NotFound {
                what: format!("engine binary {}", source_engine.display()),
            });
        }
        Err(error) => {
            return Err(UpdateError::io(
                format!("failed to inspect {}", source_engine.display()),
                error,
            ));
        }
    };
    if metadata_is_link_or_reparse(&engine_metadata) {
        return Err(UpdateError::invalid(format!(
            "engine binary {} is a symlink, junction, or reparse point",
            source_engine.display()
        )));
    }
    if !engine_metadata.is_file() {
        return Err(UpdateError::NotFound {
            what: format!("engine binary {}", source_engine.display()),
        });
    }

    ensure_root_directory(layout.root())?;
    let directory = staging_dir(layout, version);
    let engine = staged_engine_path(layout, version);
    cleanup_paths(layout, &directory, &engine)?;
    if check_existing_within(layout.root(), &directory)?.is_some()
        || check_existing_within(layout.root(), &engine)?.is_some()
    {
        return Err(UpdateError::invalid(format!(
            "failed to clear stale staging for version {version}"
        )));
    }

    let result = (|| {
        ensure_directory_within(layout.root(), &directory)?;
        copy_tree(layout.root(), &source_app, &directory, "", 0)?;

        ensure_directory_within(layout.root(), &layout.cache_dir())?;
        copy_file_atomic_within(layout.root(), &source_engine, &engine)?;

        let source_hash = hash_file(&source_engine)?;
        let engine_hash = hash_file(&engine)?;
        if source_hash != engine_hash {
            return Err(UpdateError::invalid(format!(
                "staged engine at {} does not match its source",
                engine.display()
            )));
        }

        let files = scan_staged(&directory)?;
        Ok(StagedUpdate {
            version: version.clone(),
            directory,
            engine,
            files,
            engine_hash,
        })
    })();

    if result.is_err() {
        let _ = cleanup_paths(
            layout,
            &staging_dir(layout, version),
            &staged_engine_path(layout, version),
        );
    }
    result
}

fn cleanup_paths(
    layout: &InstallLayout,
    directory: &Path,
    engine: &Path,
) -> Result<(), UpdateError> {
    remove_dir_all_within(layout.root(), directory)?;
    remove_file_within(layout.root(), engine)?;
    Ok(())
}

/// Remove leftover staging directories and staged engines.
///
/// Only paths created by [`stage`] are touched.
pub fn cleanup_staging(layout: &InstallLayout) -> Result<Vec<String>, UpdateError> {
    let root = layout.root();
    match open_root(root) {
        Ok(_) => {}
        Err(InstallError::NotFound { .. }) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    }
    let mut removed = Vec::new();
    if let Some(safe_app) = check_existing_within(root, &layout.app_dir())? {
        let entries = fs::read_dir(&safe_app).map_err(|error| {
            UpdateError::io(
                format!("failed to read {}", layout.app_dir().display()),
                error,
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                UpdateError::io(
                    format!("failed to read {}", layout.app_dir().display()),
                    error,
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(STAGING_PREFIX) {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
                UpdateError::io(
                    format!("failed to inspect {}", entry.path().display()),
                    error,
                )
            })?;
            if metadata_is_link_or_reparse(&metadata) {
                return Err(UpdateError::invalid(format!(
                    "refusing to remove linked staging path app/{name}"
                )));
            }
            if metadata.is_dir() {
                let path = layout.app_dir().join(&name);
                if remove_dir_all_within(root, &path)? {
                    removed.push(format!("{APP_DIR}/{name}"));
                }
            }
        }
    }
    if let Some(safe_cache) = check_existing_within(root, &layout.cache_dir())? {
        let entries = fs::read_dir(&safe_cache).map_err(|error| {
            UpdateError::io(
                format!("failed to read {}", layout.cache_dir().display()),
                error,
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                UpdateError::io(
                    format!("failed to read {}", layout.cache_dir().display()),
                    error,
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with(STAGED_ENGINE_PREFIX) && name.ends_with(STAGED_ENGINE_SUFFIX)) {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
                UpdateError::io(
                    format!("failed to inspect {}", entry.path().display()),
                    error,
                )
            })?;
            if metadata_is_link_or_reparse(&metadata) {
                return Err(UpdateError::invalid(format!(
                    "refusing to remove linked staged engine cache/{name}"
                )));
            }
            if !metadata.is_file() {
                return Err(UpdateError::invalid(format!(
                    "staged engine path cache/{name} is not a regular file"
                )));
            }
            let path = layout.cache_dir().join(&name);
            if remove_file_within(root, &path)? {
                removed.push(name);
            }
        }
    }
    Ok(removed)
}

fn copy_tree(
    root: &Path,
    source: &Path,
    destination: &Path,
    relative: &str,
    depth: usize,
) -> Result<(), UpdateError> {
    if depth > 64 {
        return Err(UpdateError::invalid(format!(
            "payload directory {} is nested too deeply",
            source.display()
        )));
    }
    let entries = fs::read_dir(source).map_err(|error| {
        UpdateError::io(format!("failed to read {}", source.display()), error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            UpdateError::io(format!("failed to read {}", source.display()), error)
        })?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            UpdateError::io(format!("failed to inspect {}", entry.path().display()), error)
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(UpdateError::invalid(format!(
                "update payload contains a symlink, junction, or reparse point at {}",
                entry.path().display()
            )));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains('/') || name.contains('\\') {
            return Err(UpdateError::invalid(format!(
                "unexpected payload file name {name:?}"
            )));
        }
        let child_relative = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        validate_relative_path(&child_relative)?;
        let destination_child = destination.join(&name);
        if metadata.is_dir() {
            ensure_directory_within(root, &destination_child)?;
            copy_tree(
                root,
                &entry.path(),
                &destination_child,
                &child_relative,
                depth + 1,
            )?;
        } else if metadata.is_file() {
            copy_file_atomic_within(root, &entry.path(), &destination_child)?;
        }
    }
    Ok(())
}

fn scan_staged(directory: &Path) -> Result<Vec<ManifestFile>, UpdateError> {
    let mut files = Vec::new();
    let mut segments = Vec::new();
    scan_directory(directory, &mut segments, &mut files, 0)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn scan_directory(
    directory: &Path,
    segments: &mut Vec<String>,
    files: &mut Vec<ManifestFile>,
    depth: usize,
) -> Result<(), UpdateError> {
    if depth > 64 {
        return Err(UpdateError::invalid(format!(
            "staged directory {} is nested too deeply",
            directory.display()
        )));
    }
    let entries = fs::read_dir(directory).map_err(|error| {
        UpdateError::io(format!("failed to read {}", directory.display()), error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            UpdateError::io(format!("failed to read {}", directory.display()), error)
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        segments.push(name);
        let relative = segments.join("/");
        validate_relative_path(&relative)?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            UpdateError::io(format!("failed to inspect {}", entry.path().display()), error)
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(UpdateError::invalid(format!(
                "staged directory contains a symlink, junction, or reparse point at {}",
                entry.path().display()
            )));
        }
        if metadata.is_dir() {
            scan_directory(&entry.path(), segments, files, depth + 1)?;
        } else if metadata.is_file() {
            files.push(ManifestFile {
                path: relative,
                hash: hash_file(&entry.path())?,
                size: metadata.len(),
            });
        }
        segments.pop();
    }
    Ok(())
}

/// Verify every staged file against its recorded hash.
pub fn verify_staged(staged: &StagedUpdate) -> Result<Vec<ManifestFile>, UpdateError> {
    let mut issues = Vec::new();
    let directory_ok = fs::symlink_metadata(&staged.directory)
        .map(|metadata| !metadata_is_link_or_reparse(&metadata) && metadata.is_dir())
        .unwrap_or(false);
    if !directory_ok {
        return Err(UpdateError::invalid(format!(
            "staged directory {} is missing, linked, or not a directory",
            staged.directory.display()
        )));
    }
    for file in &staged.files {
        validate_relative_path(&file.path)?;
        let mut current = staged.directory.clone();
        let mut safe = true;
        let parts: Vec<&str> = file.path.split('/').collect();
        for (index, part) in parts.iter().enumerate() {
            current.push(part);
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(_) => {
                    safe = false;
                    break;
                }
            };
            if metadata_is_link_or_reparse(&metadata) {
                safe = false;
                break;
            }
            let last = index + 1 == parts.len();
            if (last && !metadata.is_file()) || (!last && !metadata.is_dir()) {
                safe = false;
                break;
            }
        }
        if !safe {
            issues.push(file.clone());
            continue;
        }
        let path = current;
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            UpdateError::io(format!("failed to inspect {}", path.display()), error)
        })?;
        if metadata.is_file() && metadata.len() == file.size {
            let hash = hash_file(&path)?;
            if hash != file.hash {
                issues.push(file.clone());
            }
        } else {
            issues.push(file.clone());
        }
    }
    Ok(issues)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ninocut_install::{InstallLayout, Version};

    use super::{cleanup_staging, stage, staging_dir, verify_staged};
    use crate::error::UpdateError;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    fn payload(base: &std::path::Path, version: &Version) -> std::path::PathBuf {
        let payload = base.join("payload");
        let app = payload.join("app").join(version.directory_name());
        fs::create_dir_all(payload.join("bin")).unwrap();
        fs::create_dir_all(app.join("fonts")).unwrap();
        fs::write(payload.join("bin").join(ninocut_install::ENGINE_FILE), b"engine-v2").unwrap();
        fs::write(app.join("fonts").join("Inter.ttf"), b"font-v2").unwrap();
        payload
    }

    #[test]
    fn stages_and_verifies_a_payload() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        fs::create_dir_all(layout.app_dir()).unwrap();
        fs::create_dir_all(layout.cache_dir()).unwrap();
        let staged = stage(&layout, &payload(temp.path(), &version("0.2.0")), &version("0.2.0"))
            .unwrap();
        assert_eq!(staged.file_count(), 1);
        assert!(!staged.engine_hash.is_empty());
        assert_eq!(
            fs::read(staged.directory.join("fonts").join("Inter.ttf")).unwrap(),
            b"font-v2".to_vec()
        );
        assert!(staged.engine.is_file());
        assert!(verify_staged(&staged).unwrap().is_empty());
        assert_eq!(staged.directory, staging_dir(&layout, &version("0.2.0")));
    }

    #[test]
    fn rejects_missing_payload_parts_and_cleans_up() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        fs::create_dir_all(layout.app_dir()).unwrap();
        let payload = temp.path().join("payload");
        fs::create_dir_all(payload.join("app").join("0.2.0")).unwrap();
        assert!(matches!(
            stage(&layout, &payload, &version("0.2.0")),
            Err(UpdateError::NotFound { .. })
        ));
        assert!(!staging_dir(&layout, &version("0.2.0")).exists());
    }

    #[test]
    fn cleanup_removes_only_our_staging_paths() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        fs::create_dir_all(layout.app_dir().join(".staging-0.2.0")).unwrap();
        fs::create_dir_all(layout.app_dir().join("0.1.0")).unwrap();
        fs::create_dir_all(layout.cache_dir()).unwrap();
        fs::write(
            layout.cache_dir().join(".engine-0.2.0.staged"),
            b"engine",
        )
        .unwrap();
        fs::write(layout.cache_dir().join("keep.bin"), b"keep").unwrap();

        let removed = cleanup_staging(&layout).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(!layout.app_dir().join(".staging-0.2.0").exists());
        assert!(layout.app_dir().join("0.1.0").exists());
        assert!(!layout.cache_dir().join(".engine-0.2.0.staged").exists());
        assert!(layout.cache_dir().join("keep.bin").exists());
    }
}