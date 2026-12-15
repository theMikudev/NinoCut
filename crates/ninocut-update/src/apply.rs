//! Applying a staged update: swap, atomic pointer, relaunch, rollback, cleanup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ninocut_install::{
    ENGINE_RELATIVE, InstallLayout, InstallManifest, CurrentPointer, Version, hash_file,
};

use crate::error::UpdateError;
use crate::plan::{UpdateAction, installed_version, plan_update};
use crate::process::{ProcessBoundary, WaitOutcome};
use crate::staging::{
    cleanup_staging, stage, staged_engine_path, staging_dir, verify_staged,
};

/// Name of the previous engine kept in `bin/` during a swap.
#[cfg(windows)]
pub const ROLLBACK_BACKUP_NAME: &str = "ninocut.exe.rollback";
/// Name of the previous engine kept in `bin/` during a swap.
#[cfg(not(windows))]
pub const ROLLBACK_BACKUP_NAME: &str = "ninocut.rollback";

/// Arguments used to prove a staged engine starts before anything is replaced.
pub const HEALTH_CHECK_ARGS: [&str; 2] = ["version", "--json"];

/// Arguments passed to the engine after a successful update.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineLaunch {
    /// Arguments; empty means start without arguments.
    pub args: Vec<String>,
}

impl EngineLaunch {
    /// Launch with the supplied arguments.
    #[must_use]
    pub fn with_args(args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

/// A request to apply a version payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRequest {
    /// Version to install.
    pub version: Version,
    /// Directory containing `bin/ninocut.exe` and `app/<version>/`.
    pub source: PathBuf,
    /// Arguments for the relaunched engine.
    pub launch: EngineLaunch,
    /// Engine process that must exit before files are replaced.
    pub parent_pid: Option<u32>,
    /// Maximum time to wait for the parent engine.
    pub wait_timeout: Duration,
    /// Maximum time for the staged engine's health check.
    pub health_timeout: Duration,
    /// Number of versions to keep, including the new one.
    pub keep_versions: usize,
}

impl UpdateRequest {
    /// Request with production defaults: wait 60 s, health check 30 s, keep 2.
    #[must_use]
    pub fn new(version: Version, source: impl Into<PathBuf>) -> Self {
        Self {
            version,
            source: source.into(),
            launch: EngineLaunch::default(),
            parent_pid: None,
            wait_timeout: Duration::from_secs(60),
            health_timeout: Duration::from_secs(30),
            keep_versions: 2,
        }
    }
}

/// Result classification of an update run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// New version is active and the engine was relaunched.
    Updated,
    /// The new version was rejected and the previous installation restored.
    RolledBack {
        /// Why the new version was rejected.
        reason: String,
    },
    /// The requested version is already active.
    UpToDate,
}

impl UpdateOutcome {
    /// Stable machine-readable name.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::RolledBack { .. } => "rolled_back",
            Self::UpToDate => "up_to_date",
        }
    }

    /// Whether the update succeeded.
    #[must_use]
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Updated | Self::UpToDate)
    }
}

/// Result of an update run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReport {
    /// Version that was active before the run.
    pub from: Option<Version>,
    /// Version requested by the run.
    pub to: Version,
    /// What happened.
    pub outcome: UpdateOutcome,
    /// Process id of the relaunched engine, when one was started.
    pub engine_pid: Option<u32>,
    /// Version directories removed by cleanup.
    pub removed_versions: Vec<String>,
    /// Cleanup problems that did not fail the update.
    pub cleanup_errors: Vec<String>,
    /// Whether the installation manifest was rewritten.
    pub manifest_updated: bool,
}

/// Result of repairing an interrupted update.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Whether the previous engine was restored from the rollback backup.
    pub restored_backup: bool,
    /// Staging paths that were removed.
    pub removed: Vec<String>,
}

/// Applies staged updates to one installation.
pub struct Updater<'a> {
    layout: InstallLayout,
    boundary: &'a dyn ProcessBoundary,
}

impl<'a> Updater<'a> {
    /// Create an updater for `layout`.
    #[must_use]
    pub fn new(layout: InstallLayout, boundary: &'a dyn ProcessBoundary) -> Self {
        Self { layout, boundary }
    }

    /// Installation layout.
    #[must_use]
    pub fn layout(&self) -> &InstallLayout {
        &self.layout
    }

    /// Repair an interrupted swap and remove stale staging.
    pub fn recover(&self) -> Result<RecoveryReport, UpdateError> {
        let backup = self.layout.bin_dir().join(ROLLBACK_BACKUP_NAME);
        let engine = self.layout.engine_path();
        let pointer = CurrentPointer::read(&self.layout)?;
        let manifest = InstallManifest::read_optional(&self.layout)?;
        let mut restored_backup = false;

        if backup.exists() {
            let engine_matches = engine_matches_manifest(&self.layout, manifest.as_ref());
            if engine_matches {
                // The active engine already belongs to the recorded manifest;
                // the backup is a stale artifact from a completed swap.
                let _ = fs::remove_file(&backup);
            } else {
                if engine.exists() {
                    fs::remove_file(&engine).map_err(|error| {
                        UpdateError::io(
                            format!("failed to remove {}", engine.display()),
                            error,
                        )
                    })?;
                }
                fs::rename(&backup, &engine).map_err(|error| {
                    UpdateError::io(
                        format!(
                            "failed to restore {} from {}",
                            engine.display(),
                            backup.display()
                        ),
                        error,
                    )
                })?;
                restored_backup = true;
            }
        }

        let mut removed = cleanup_staging(&self.layout)?;
        removed.extend(cleanup_metadata_temps(&self.layout));
        if restored_backup {
            let version = manifest
                .as_ref()
                .map(|manifest| manifest.version.clone())
                .or_else(|| pointer.as_ref().and_then(|pointer| pointer.previous.clone()))
                .or_else(|| pointer.as_ref().map(|pointer| pointer.version.clone()));
            if let Some(version) = version {
                let mut restored = CurrentPointer::for_version(&version);
                restored.previous = None;
                restored.write_atomic(&self.layout)?;
                if let Ok(manifest) = InstallManifest::scan(&self.layout, &version) {
                    manifest.write_atomic(&self.layout)?;
                }
            }
        }
        Ok(RecoveryReport {
            restored_backup,
            removed,
        })
    }

    /// Apply `request`.
    ///
    /// A rejected new version is rolled back and reported as
    /// [`UpdateOutcome::RolledBack`]; only an unrecoverable failure returns
    /// `Err`.
    pub fn apply(&self, request: &UpdateRequest) -> Result<UpdateReport, UpdateError> {
        self.recover()?;
        let installed = installed_version(&self.layout)?;
        let plan = plan_update(installed.as_ref(), &request.version);
        if plan.action == UpdateAction::UpToDate {
            return Ok(UpdateReport {
                from: installed,
                to: request.version.clone(),
                outcome: UpdateOutcome::UpToDate,
                engine_pid: None,
                removed_versions: Vec::new(),
                cleanup_errors: Vec::new(),
                manifest_updated: false,
            });
        }
        if installed.is_none() || InstallManifest::read_optional(&self.layout)?.is_none() {
            return Err(UpdateError::NotFound {
                what: format!(
                    "NinoCut installation manifest in {}",
                    self.layout.root().display()
                ),
            });
        }

        let staged = stage(&self.layout, &request.source, &request.version)?;
        let stage_guard = StageGuard {
            layout: &self.layout,
            version: &request.version,
            active: true,
        };

        if let Some(pid) = request.parent_pid {
            match self.boundary.wait_for_exit(pid, request.wait_timeout)? {
                WaitOutcome::Exited => {}
                WaitOutcome::TimedOut => {
                    return Err(UpdateError::ParentStillRunning { pid });
                }
            }
        }

        let health_args: Vec<String> =
            HEALTH_CHECK_ARGS.iter().map(|arg| (*arg).to_owned()).collect();
        self.boundary
            .health_check(&staged.engine, &health_args, request.health_timeout)?;
        let issues = verify_staged(&staged)?;
        if !issues.is_empty() {
            return Err(UpdateError::invalid(format!(
                "staged payload failed verification: {} file(s) differ",
                issues.len()
            )));
        }

        let previous_pointer = CurrentPointer::read(&self.layout)?;
        let previous_version = previous_pointer
            .as_ref()
            .map(|pointer| pointer.version.clone())
            .or_else(|| installed.clone());
        let new_directory = self.layout.version_dir(&request.version);
        if new_directory.exists() {
            // The pointer never referenced this version, so it is a leftover
            // from an interrupted update. Replace it with the verified payload.
            fs::remove_dir_all(&new_directory).map_err(|error| {
                UpdateError::io(
                    format!(
                        "failed to remove leftover version directory {}",
                        new_directory.display()
                    ),
                    error,
                )
            })?;
        }
        let backup = self.layout.bin_dir().join(ROLLBACK_BACKUP_NAME);
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }

        // Commit the staged application directory.
        fs::rename(&staged.directory, &new_directory).map_err(|error| {
            UpdateError::io(
                format!(
                    "failed to activate {} as {}",
                    staged.directory.display(),
                    new_directory.display()
                ),
                error,
            )
        })?;

        // Swap the engine, keeping the old one for rollback. The running engine
        // has already exited, so nothing replaces itself in place.
        let engine = self.layout.engine_path();
        if engine.exists() {
            fs::rename(&engine, &backup).map_err(|error| {
                UpdateError::io(
                    format!("failed to stage the previous engine at {}", backup.display()),
                    error,
                )
            })?;
        }
        if let Err(error) = fs::rename(&staged.engine, &engine) {
            let reason = format!("failed to move the new engine into place: {error}");
            return self.rollback(
                &request.version,
                &new_directory,
                &backup,
                previous_pointer.as_ref(),
                previous_version.as_ref(),
                reason,
            );
        }

        let mut pointer = CurrentPointer::for_version(&request.version);
        pointer.previous = previous_version.clone();
        if let Err(error) = pointer.write_atomic(&self.layout) {
            let reason = format!("failed to switch current.json: {error}");
            return self.rollback(
                &request.version,
                &new_directory,
                &backup,
                previous_pointer.as_ref(),
                previous_version.as_ref(),
                reason,
            );
        }

        let engine_pid = match self
            .boundary
            .launch(&engine, &request.launch.args)
        {
            Ok(pid) => pid,
            Err(error) => {
                return self.rollback(
                    &request.version,
                    &new_directory,
                    &backup,
                    previous_pointer.as_ref(),
                    previous_version.as_ref(),
                    error.to_string(),
                );
            }
        };

        stage_guard.disarm();
        if backup.exists() {
            if let Err(error) = fs::remove_file(&backup) {
                // A leftover backup is harmless: recovery removes it next run.
                let _ = error;
            }
        }
        let _ = fs::remove_file(staged_engine_path(&self.layout, &request.version));
        let (removed_versions, cleanup_errors) =
            cleanup_versions(&self.layout, &request.version, request.keep_versions);
        let manifest = InstallManifest::scan(&self.layout, &request.version)?;
        manifest.write_atomic(&self.layout)?;

        Ok(UpdateReport {
            from: installed,
            to: request.version.clone(),
            outcome: UpdateOutcome::Updated,
            engine_pid: Some(engine_pid),
            removed_versions,
            cleanup_errors,
            manifest_updated: true,
        })
    }

    fn rollback(
        &self,
        version: &Version,
        new_directory: &Path,
        backup: &Path,
        previous_pointer: Option<&CurrentPointer>,
        previous_version: Option<&Version>,
        reason: String,
    ) -> Result<UpdateReport, UpdateError> {
        let mut errors = Vec::new();
        let engine = self.layout.engine_path();

        if engine.exists() {
            if let Err(error) = fs::remove_file(&engine) {
                errors.push(format!("remove {}: {error}", engine.display()));
            }
        }
        if backup.exists() {
            if let Err(error) = fs::rename(backup, &engine) {
                errors.push(format!(
                    "restore {}: {error}",
                    engine.display()
                ));
            }
        }
        if let Some(pointer) = previous_pointer {
            if let Err(error) = pointer.write_atomic(&self.layout) {
                errors.push(format!("restore current.json: {error}"));
            }
        } else if let Some(previous_version) = previous_version {
            let mut pointer = CurrentPointer::for_version(previous_version);
            pointer.previous = None;
            if let Err(error) = pointer.write_atomic(&self.layout) {
                errors.push(format!("restore current.json: {error}"));
            }
        } else if let Err(error) = fs::remove_file(self.layout.current_pointer_path()) {
            if error.kind() != io::ErrorKind::NotFound {
                errors.push(format!("remove current.json: {error}"));
            }
        }

        if new_directory.exists() {
            if let Err(error) = fs::remove_dir_all(new_directory) {
                errors.push(format!(
                    "remove {}: {error}",
                    new_directory.display()
                ));
            }
        }
        if let Err(error) = cleanup_staging(&self.layout) {
            errors.push(format!("clean staging: {error}"));
        }
        let _ = fs::remove_file(staged_engine_path(&self.layout, version));

        if let Some(previous_version) = previous_version {
            match InstallManifest::scan(&self.layout, previous_version) {
                Ok(manifest) => {
                    if let Err(error) = manifest.write_atomic(&self.layout) {
                        errors.push(format!("restore manifest: {error}"));
                    }
                }
                Err(error) => errors.push(format!("restore manifest: {error}")),
            }
        }

        if errors.is_empty() {
            Ok(UpdateReport {
                from: previous_version.cloned(),
                to: version.clone(),
                outcome: UpdateOutcome::RolledBack { reason },
                engine_pid: None,
                removed_versions: Vec::new(),
                cleanup_errors: Vec::new(),
                manifest_updated: previous_version.is_some(),
            })
        } else {
            Err(UpdateError::RollbackFailed {
                message: format!("{reason}; {}", errors.join("; ")),
            })
        }
    }
}

struct StageGuard<'a> {
    layout: &'a InstallLayout,
    version: &'a Version,
    active: bool,
}

impl StageGuard<'_> {
    fn disarm(mut self) {
        self.active = false;
    }
}

impl Drop for StageGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_dir_all(staging_dir(self.layout, self.version));
            let _ = fs::remove_file(staged_engine_path(self.layout, self.version));
        }
    }
}

fn cleanup_metadata_temps(layout: &InstallLayout) -> Vec<String> {
    let mut removed = Vec::new();
    if !layout.root().is_dir() {
        return removed;
    }
    let Ok(entries) = fs::read_dir(layout.root()) else {
        return removed;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("current.json.tmp-")
            || name.starts_with("install-manifest.json.tmp-")
        {
            if fs::remove_file(entry.path()).is_ok() {
                removed.push(name);
            }
        }
    }
    removed
}

fn cleanup_versions(
    layout: &InstallLayout,
    current: &Version,
    keep: usize,
) -> (Vec<String>, Vec<String>) {
    let mut removed = Vec::new();
    let mut errors = Vec::new();
    let keep_old = keep.max(1).saturating_sub(1);
    if !layout.app_dir().is_dir() {
        return (removed, errors);
    }
    let entries = match fs::read_dir(layout.app_dir()) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!("read {}: {error}", layout.app_dir().display()));
            return (removed, errors);
        }
    };
    let mut old_versions = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(version) = name.parse::<Version>() else {
            continue;
        };
        if &version == current {
            continue;
        }
        old_versions.push((version, path));
    }
    old_versions.sort_by(|left, right| right.0.cmp(&left.0));
    for (version, path) in old_versions.into_iter().skip(keep_old) {
        match fs::remove_dir_all(&path) {
            Ok(()) => removed.push(version.to_string()),
            Err(error) => errors.push(format!("remove {}: {error}", path.display())),
        }
    }
    (removed, errors)
}

fn engine_matches_manifest(
    layout: &InstallLayout,
    manifest: Option<&InstallManifest>,
) -> bool {
    let Some(manifest) = manifest else {
        return false;
    };
    let engine = layout.engine_path();
    if !engine.is_file() {
        return false;
    }
    let Ok(hash) = hash_file(&engine) else {
        return false;
    };
    manifest
        .files
        .iter()
        .any(|file| file.path == ENGINE_RELATIVE && file.hash == hash)
}

/// Check that the active engine still matches the active manifest.
pub fn verify_active(layout: &InstallLayout) -> Result<bool, UpdateError> {
    let manifest = InstallManifest::read_layout(layout)?;
    Ok(manifest.verify(layout)?.is_ok() && layout.engine_path().is_file())
}

/// BLAKE3 hash of the active engine, useful for update reports.
pub fn active_engine_hash(layout: &InstallLayout) -> Result<String, UpdateError> {
    hash_file(&layout.engine_path()).map_err(UpdateError::from)
}

/// Relative engine path recorded in manifests and the current pointer.
pub const fn engine_relative() -> &'static str {
    ENGINE_RELATIVE
}

