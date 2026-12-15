//! Manifest-driven uninstall with process cleanup, exact PATH removal, and a
//! residue report.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::InstallError;
use crate::layout::{CONFIG_DIR, ENGINE_FILE, InstallLayout, UPDATER_FILE};
use crate::manifest::InstallManifest;
use crate::paths::{is_within, paths_equal, resolve_under};
use crate::process::ProcessTable;
use crate::registry::{PathRegistry, remove_path_entry};
use crate::version::Version;

/// Options for an uninstall run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UninstallOptions {
    /// Keep `config/` and its contents.
    pub keep_user_data: bool,
}

/// A process that was stopped before file removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedProcess {
    /// Process id.
    pub pid: u32,
    /// Executable file name.
    pub name: String,
    /// Full executable path when it was known.
    pub executable: Option<PathBuf>,
}

/// A managed path that could not be removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallFailure {
    /// Root-relative path.
    pub path: String,
    /// Human-readable reason.
    pub message: String,
}

/// Files and directories that remain after an uninstall.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResidueReport {
    /// Files that are not preserved user data.
    pub remaining_files: Vec<String>,
    /// Directories that are not preserved user data.
    pub remaining_directories: Vec<String>,
    /// User data preserved by `--keep-user-data`.
    pub preserved_files: Vec<String>,
    /// Preserved directories (the configuration directory).
    pub preserved_directories: Vec<String>,
}

impl ResidueReport {
    /// Whether nothing outside preserved user data remains.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.remaining_files.is_empty() && self.remaining_directories.is_empty()
    }
}

/// Result of an uninstall run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallReport {
    /// Installation root.
    pub root: PathBuf,
    /// Version that was uninstalled.
    pub version: Version,
    /// Whether user data was preserved.
    pub kept_user_data: bool,
    /// Processes stopped before removal.
    pub stopped_processes: Vec<StoppedProcess>,
    /// Process names that could not be stopped; uninstall continued.
    pub stop_errors: Vec<String>,
    /// Whether the install PATH entry existed before removal.
    pub path_entry_present: bool,
    /// Whether this run removed the PATH entry.
    pub path_entry_removed: bool,
    /// Managed files that were deleted.
    pub removed_files: Vec<String>,
    /// Managed files that were already missing.
    pub missing_files: Vec<String>,
    /// Managed files preserved as user data.
    pub preserved_files: Vec<String>,
    /// Managed directories that were removed because they were empty.
    pub removed_directories: Vec<String>,
    /// Managed paths that could not be removed.
    pub failures: Vec<UninstallFailure>,
    /// Whether the manifest itself was removed.
    pub manifest_removed: bool,
    /// Whether the installation root was removed.
    pub root_removed: bool,
    /// Residue scan after the run.
    pub residue: ResidueReport,
}

/// Uninstalls a NinoCut installation.
pub struct Uninstaller<'a> {
    layout: &'a InstallLayout,
    registry: &'a dyn PathRegistry,
    processes: &'a dyn ProcessTable,
}

impl<'a> Uninstaller<'a> {
    /// Create an uninstaller for `layout`.
    #[must_use]
    pub fn new(
        layout: &'a InstallLayout,
        registry: &'a dyn PathRegistry,
        processes: &'a dyn ProcessTable,
    ) -> Self {
        Self {
            layout,
            registry,
            processes,
        }
    }

    /// Run the uninstall described by `options`.
    pub fn run(&self, options: &UninstallOptions) -> Result<UninstallReport, InstallError> {
        let manifest = InstallManifest::read_layout(self.layout)?;
        let (stopped_processes, stop_errors) = self.stop_processes(&manifest)?;
        let (path_entry_present, path_entry_removed) = self.remove_path_entry()?;

        let mut removed_files = Vec::new();
        let mut missing_files = Vec::new();
        let mut preserved_files = Vec::new();
        let mut failures = Vec::new();

        for entry in &manifest.files {
            let path = resolve_under(self.layout.root(), &entry.path)?;
            if options.keep_user_data && is_config_path(&entry.path) {
                preserved_files.push(entry.path.clone());
                continue;
            }
            if !path.exists() {
                missing_files.push(entry.path.clone());
                continue;
            }
            if path.is_dir() {
                failures.push(UninstallFailure {
                    path: entry.path.clone(),
                    message: "managed file path is a directory; refusing to delete it".to_owned(),
                });
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => removed_files.push(entry.path.clone()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    missing_files.push(entry.path.clone());
                }
                Err(error) => failures.push(UninstallFailure {
                    path: entry.path.clone(),
                    message: error.to_string(),
                }),
            }
        }

        let mut removed_directories = Vec::new();
        let mut directories = manifest.directories.clone();
        directories.sort();
        directories.reverse();
        for relative in directories {
            if options.keep_user_data && is_config_path(&relative) {
                continue;
            }
            let path = match resolve_under(self.layout.root(), &relative) {
                Ok(path) => path,
                Err(error) => {
                    failures.push(UninstallFailure {
                        path: relative,
                        message: error.to_string(),
                    });
                    continue;
                }
            };
            if !path.exists() {
                continue;
            }
            match fs::remove_dir(&path) {
                Ok(()) => removed_directories.push(relative),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                Err(error) => failures.push(UninstallFailure {
                    path: relative,
                    message: error.to_string(),
                }),
            }
        }

        let manifest_path = self.layout.manifest_path();
        let manifest_removed = match fs::remove_file(&manifest_path) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                failures.push(UninstallFailure {
                    path: manifest_path.to_string_lossy().into_owned(),
                    message: error.to_string(),
                });
                false
            }
        };

        let root_removed = remove_root_if_empty(self.layout.root())?;

        let residue = scan_residue(self.layout, options.keep_user_data)?;

        Ok(UninstallReport {
            root: self.layout.root().to_path_buf(),
            version: manifest.version,
            kept_user_data: options.keep_user_data,
            stopped_processes,
            stop_errors,
            path_entry_present,
            path_entry_removed,
            removed_files,
            missing_files,
            preserved_files,
            removed_directories,
            failures,
            manifest_removed,
            root_removed,
            residue,
        })
    }

    fn stop_processes(
        &self,
        manifest: &InstallManifest,
    ) -> Result<(Vec<StoppedProcess>, Vec<String>), InstallError> {
        let mut registered = vec![
            file_name_of(&manifest.engine_binary).unwrap_or(ENGINE_FILE).to_owned(),
        ];
        if let Some(updater) = &manifest.updater_binary {
            if let Some(name) = file_name_of(updater) {
                registered.push(name.to_owned());
            }
        }
        let snapshot = match self.processes.snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Ok((
                    Vec::new(),
                    vec![format!("failed to enumerate processes: {error}")],
                ));
            }
        };
        let mut stopped = Vec::new();
        let mut errors = Vec::new();
        for process in snapshot {
            if process.pid == std::process::id() {
                continue;
            }
            let Some(executable) = &process.executable else {
                continue;
            };
            let Some(parent) = executable.parent() else {
                continue;
            };
            if !paths_equal(parent, &self.layout.bin_dir()) {
                continue;
            }
            let exe_name = executable
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !name_matches(&process.name, &registered)
                || !name_matches(&exe_name, &registered)
            {
                continue;
            }
            match self.processes.terminate(process.pid) {
                Ok(true) => stopped.push(StoppedProcess {
                    pid: process.pid,
                    name: process.name,
                    executable: Some(executable.clone()),
                }),
                Ok(false) => {}
                Err(error) => errors.push(format!("{} ({}): {error}", process.name, process.pid)),
            }
        }
        Ok((stopped, errors))
    }

    fn remove_path_entry(&self) -> Result<(bool, bool), InstallError> {
        let entry = self.layout.path_entry();
        let Some(current) = self.registry.read_path()? else {
            return Ok((false, false));
        };
        let (updated, changed) = remove_path_entry(&current, &entry);
        if changed {
            self.registry.write_path(&updated)?;
        }
        Ok((changed, changed))
    }
}

fn file_name_of(relative: &str) -> Option<&str> {
    relative
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
}

fn name_matches(candidate: &str, registered: &[String]) -> bool {
    let candidate = candidate.to_ascii_lowercase();
    registered.iter().any(|name| {
        let name = name.to_ascii_lowercase();
        candidate == name || candidate == name.trim_end_matches(".exe")
    })
}

fn is_config_path(relative: &str) -> bool {
    relative == CONFIG_DIR
        || relative
            .strip_prefix(CONFIG_DIR)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn remove_root_if_empty(root: &Path) -> Result<bool, InstallError> {
    if !root.is_dir() {
        return Ok(false);
    }
    let mut entries = fs::read_dir(root).map_err(|error| {
        InstallError::io(format!("failed to read {}", root.display()), error)
    })?;
    if entries.next().is_some() {
        return Ok(false);
    }
    match fs::remove_dir(root) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(InstallError::io(
            format!("failed to remove {}", root.display()),
            error,
        )),
    }
}

/// Scan an installation root without modifying it.
pub fn scan_residue(
    layout: &InstallLayout,
    keep_user_data: bool,
) -> Result<ResidueReport, InstallError> {
    let root = layout.root();
    let mut report = ResidueReport::default();
    if !root.exists() {
        return Ok(report);
    }
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((directory, relative)) = stack.pop() {
        let entries = fs::read_dir(&directory).map_err(|error| {
            InstallError::io(format!("failed to read {}", directory.display()), error)
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                InstallError::io(format!("failed to read {}", directory.display()), error)
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_relative = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let preserved = keep_user_data && is_config_path(&child_relative);
            let file_type = entry.file_type().map_err(|error| {
                InstallError::io(format!("failed to inspect {}", entry.path().display()), error)
            })?;
            if file_type.is_dir() {
                if preserved {
                    report.preserved_directories.push(child_relative.clone());
                } else {
                    report.remaining_directories.push(child_relative.clone());
                }
                stack.push((entry.path(), child_relative));
            } else if preserved {
                report.preserved_files.push(child_relative);
            } else {
                report.remaining_files.push(child_relative);
            }
        }
    }
    report.remaining_files.sort();
    report.remaining_directories.sort();
    report.preserved_files.sort();
    report.preserved_directories.sort();
    Ok(report)
}

/// Whether `path` is the engine or updater inside `layout`'s `bin` directory.
#[must_use]
pub fn is_registered_binary(layout: &InstallLayout, path: &Path) -> bool {
    is_within(&layout.bin_dir(), path)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.eq_ignore_ascii_case(ENGINE_FILE)
                    || name.eq_ignore_ascii_case(UPDATER_FILE)
            })
}