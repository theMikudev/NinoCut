//! Staging a downloaded version payload next to the installed application.
//!
//! A staged update lives at `app/.staging-<version>` and its engine copy at
//! `cache/.engine-<version>.staged`. Neither path is part of the active
//! installation until the swap succeeds. Failed or interrupted staging is
//! removed on the next update run.

use std::fs;
use std::path::{Path, PathBuf};

use ninocut_install::{
    APP_DIR, BIN_DIR, ENGINE_FILE, InstallLayout, ManifestFile, Version, hash_file,
    validate_relative_path,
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
    let source_metadata = fs::metadata(source).map_err(|error| {
        UpdateError::io(
            format!("failed to inspect update payload {}", source.display()),
            error,
        )
    })?;
    if !source_metadata.is_dir() {
        return Err(UpdateError::invalid(format!(
            "update payload {} is not a directory",
            source.display()
        )));
    }
    let source_app = source.join(APP_DIR).join(version.directory_name());
    let source_engine = source.join(BIN_DIR).join(ENGINE_FILE);
    if !source_app.is_dir() {
        return Err(UpdateError::NotFound {
            what: format!(
                "version payload {} for version {version}",
                source_app.display()
            ),
        });
    }
    if !source_engine.is_file() {
        return Err(UpdateError::NotFound {
            what: format!("engine binary {}", source_engine.display()),
        });
    }

    let directory = staging_dir(layout, version);
    let engine = staged_engine_path(layout, version);
    cleanup_paths(&directory, &engine);
    if directory.exists() || engine.exists() {
        return Err(UpdateError::invalid(format!(
            "failed to clear stale staging for version {version}"
        )));
    }

    let result = (|| {
        fs::create_dir_all(&directory).map_err(|error| {
            UpdateError::io(
                format!("failed to create {}", directory.display()),
                error,
            )
        })?;
        copy_tree(&source_app, &directory, "", 0)?;

        if let Some(parent) = engine.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                UpdateError::io(
                    format!("failed to create {}", parent.display()),
                    error,
                )
            })?;
        }
        fs::copy(&source_engine, &engine).map_err(|error| {
            UpdateError::io(
                format!(
                    "failed to copy {} to {}",
                    source_engine.display(),
                    engine.display()
                ),
                error,
            )
        })?;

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
        cleanup_paths(&staging_dir(layout, version), &staged_engine_path(layout, version));
    }
    result
}

fn cleanup_paths(directory: &Path, engine: &Path) {
    if directory.is_dir() {
        let _ = fs::remove_dir_all(directory);
    }
    let _ = fs::remove_file(engine);
}

/// Remove leftover staging directories and staged engines.
///
/// Only paths created by [`stage`] are touched.
pub fn cleanup_staging(layout: &InstallLayout) -> Result<Vec<String>, UpdateError> {
    let mut removed = Vec::new();
    if layout.app_dir().is_dir() {
        let entries = fs::read_dir(layout.app_dir()).map_err(|error| {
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
            if name.starts_with(STAGING_PREFIX) && entry.path().is_dir() {
                fs::remove_dir_all(entry.path()).map_err(|error| {
                    UpdateError::io(
                        format!("failed to remove {}", entry.path().display()),
                        error,
                    )
                })?;
                removed.push(format!("{APP_DIR}/{name}"));
            }
        }
    }
    if layout.cache_dir().is_dir() {
        let entries = fs::read_dir(layout.cache_dir()).map_err(|error| {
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
            if name.starts_with(STAGED_ENGINE_PREFIX) && name.ends_with(STAGED_ENGINE_SUFFIX) {
                fs::remove_file(entry.path()).map_err(|error| {
                    UpdateError::io(
                        format!("failed to remove {}", entry.path().display()),
                        error,
                    )
                })?;
                removed.push(name);
            }
        }
    }
    Ok(removed)
}

fn copy_tree(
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
        let file_type = entry.file_type().map_err(|error| {
            UpdateError::io(format!("failed to inspect {}", entry.path().display()), error)
        })?;
        if file_type.is_symlink() {
            return Err(UpdateError::invalid(format!(
                "update payload contains a symlink at {}",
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
        if file_type.is_dir() {
            fs::create_dir_all(&destination_child).map_err(|error| {
                UpdateError::io(
                    format!("failed to create {}", destination_child.display()),
                    error,
                )
            })?;
            copy_tree(
                &entry.path(),
                &destination_child,
                &child_relative,
                depth + 1,
            )?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &destination_child).map_err(|error| {
                UpdateError::io(
                    format!(
                        "failed to copy {} to {}",
                        entry.path().display(),
                        destination_child.display()
                    ),
                    error,
                )
            })?;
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
        let file_type = entry.file_type().map_err(|error| {
            UpdateError::io(format!("failed to inspect {}", entry.path().display()), error)
        })?;
        if file_type.is_dir() {
            scan_directory(&entry.path(), segments, files, depth + 1)?;
        } else if file_type.is_file() {
            let metadata = fs::metadata(entry.path()).map_err(|error| {
                UpdateError::io(
                    format!("failed to stat {}", entry.path().display()),
                    error,
                )
            })?;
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
    for file in &staged.files {
        let path = staged.directory.join(&file.path);
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() == file.size => {
                let hash = hash_file(&path)?;
                if hash != file.hash {
                    issues.push(file.clone());
                }
            }
            _ => issues.push(file.clone()),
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