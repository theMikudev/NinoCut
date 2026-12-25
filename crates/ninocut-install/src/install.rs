//! Installation from a release payload or from the currently running EXE.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::InstallError;
use crate::layout::{APP_DIR, BIN_DIR, ENGINE_FILE, InstallLayout};
use crate::manifest::InstallManifest;
use crate::paths::{
    FileCopy, copy_file_atomic_within, ensure_directory_within, ensure_root_directory,
    metadata_is_link_or_reparse, open_root, paths_equal, validate_install_root,
    validate_relative_path,
};
use crate::pointer::CurrentPointer;
use crate::process::{ProcessTable, SystemProcessTable};
use crate::registry::{PathRegistry, add_path_entry, has_path_entry};
#[cfg(windows)]
use crate::registry::WindowsPathRegistry;
#[cfg(not(windows))]
use crate::registry::UnixPathRegistry;
use crate::uninstall::{UninstallOptions, UninstallReport, Uninstaller};
use crate::version::Version;

/// Where the installer takes its files from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSource {
    /// A release payload directory containing `bin/` and `app/<version>/`.
    Payload(PathBuf),
    /// Copy the executable that is currently running.
    RunningExe(PathBuf),
}

/// Input for one installation run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRequest {
    /// Version to install.
    pub version: Version,
    /// Source of the bundled files.
    pub source: InstallSource,
    /// Whether to add `<root>/bin` to the user PATH.
    pub register_path: bool,
}

impl InstallRequest {
    /// Install `version` from a release payload directory.
    #[must_use]
    pub fn from_payload(version: Version, payload: impl Into<PathBuf>) -> Self {
        Self {
            version,
            source: InstallSource::Payload(payload.into()),
            register_path: true,
        }
    }

    /// Install `version` from an already running engine binary.
    #[must_use]
    pub fn from_running_exe(version: Version, executable: impl Into<PathBuf>) -> Self {
        Self {
            version,
            source: InstallSource::RunningExe(executable.into()),
            register_path: true,
        }
    }

    /// Disable user PATH registration (used by tests and dry runs).
    #[must_use]
    pub fn without_path_registration(mut self) -> Self {
        self.register_path = false;
        self
    }
}

/// Result of a successful install or idempotent re-install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    /// Installation root.
    pub root: PathBuf,
    /// Installed version.
    pub version: Version,
    /// Version that was active before this run, when any.
    pub previous_version: Option<Version>,
    /// Whether a NinoCut installation already existed.
    pub existing_installation: bool,
    /// Whether the same version was already fully installed.
    pub already_installed: bool,
    /// Number of managed files after the run.
    pub managed_files: usize,
    /// Number of files written or replaced.
    pub files_copied: usize,
    /// Number of files that already matched and were not rewritten.
    pub files_unchanged: usize,
    /// Exact user PATH entry owned by this installation.
    pub path_entry: String,
    /// Whether the entry is present after the run.
    pub path_registered: bool,
    /// Whether this run changed the PATH value.
    pub path_changed: bool,
    /// Result of verifying every managed file after the run.
    pub verified: bool,
}

/// Detect an existing installation without touching the environment.
pub fn detect_installation(
    layout: &InstallLayout,
) -> Result<Option<InstallManifest>, InstallError> {
    InstallManifest::read_optional(layout)
}

/// Performs install and uninstall operations with injectable registry and
/// process access.
pub struct Installer<'a> {
    layout: InstallLayout,
    registry: &'a dyn PathRegistry,
    processes: &'a dyn ProcessTable,
}

impl<'a> Installer<'a> {
    /// Create an installer for `layout`.
    #[must_use]
    pub fn new(
        layout: InstallLayout,
        registry: &'a dyn PathRegistry,
        processes: &'a dyn ProcessTable,
    ) -> Self {
        Self {
            layout,
            registry,
            processes,
        }
    }

    /// Create an installer with the real platform PATH store and process table.
    #[cfg(windows)]
    #[must_use]
    pub fn new_system(layout: InstallLayout) -> Installer<'static> {
        static REGISTRY: WindowsPathRegistry = WindowsPathRegistry;
        static PROCESSES: SystemProcessTable = SystemProcessTable;
        Installer::new(layout, &REGISTRY, &PROCESSES)
    }

    /// Create an installer with the real platform PATH store and process table.
    #[cfg(not(windows))]
    #[must_use]
    pub fn new_system(layout: InstallLayout) -> Installer<'static> {
        static REGISTRY: UnixPathRegistry = UnixPathRegistry;
        static PROCESSES: SystemProcessTable = SystemProcessTable;
        Installer::new(layout, &REGISTRY, &PROCESSES)
    }

    /// Current layout.
    #[must_use]
    pub fn layout(&self) -> &InstallLayout {
        &self.layout
    }

    /// Detect an existing NinoCut installation in the layout root.
    pub fn detect(&self) -> Result<Option<InstallManifest>, InstallError> {
        InstallManifest::read_optional(&self.layout)
    }

    /// Install or idempotently re-install `request`.
    pub fn install(&self, request: &InstallRequest) -> Result<InstallReport, InstallError> {
        validate_install_root(self.layout.root())?;
        let existing = self.prepare_root()?;
        let previous_version = self.previous_version(&existing, &request.version)?;

        let already_installed = match &existing {
            Some(manifest) => {
                manifest.version == request.version && manifest.verify(&self.layout)?.is_ok()
            }
            None => false,
        };

        self.ensure_directories()?;
        let (files_copied, files_unchanged) = match &request.source {
            InstallSource::Payload(payload) => {
                self.copy_payload(payload, &request.version)?
            }
            InstallSource::RunningExe(executable) => {
                self.install_running_exe(executable)?
            }
        };

        let mut pointer = CurrentPointer::for_version(&request.version);
        pointer.previous = previous_version.clone();
        pointer.write_atomic(&self.layout)?;

        let manifest = InstallManifest::scan(&self.layout, &request.version)?;
        manifest.write_atomic(&self.layout)?;
        let verification = manifest.verify(&self.layout)?;

        let (path_registered, path_changed) = self.register_path(request.register_path)?;

        Ok(InstallReport {
            root: self.layout.root().to_path_buf(),
            version: request.version.clone(),
            previous_version,
            existing_installation: existing.is_some(),
            already_installed,
            managed_files: manifest.files.len(),
            files_copied,
            files_unchanged,
            path_entry: self.layout.path_entry(),
            path_registered,
            path_changed,
            verified: verification.is_ok(),
        })
    }

    /// Uninstall the installation in this layout.
    pub fn uninstall(&self, options: &UninstallOptions) -> Result<UninstallReport, InstallError> {
        Uninstaller::new(&self.layout, self.registry, self.processes).run(options)
    }

    fn prepare_root(&self) -> Result<Option<InstallManifest>, InstallError> {
        let root = self.layout.root();
        validate_install_root(root)?;
        match fs::symlink_metadata(root) {
            Ok(_) => {
                let canonical = open_root(root)?;
                let existing = InstallManifest::read_optional(&self.layout)?;
                if existing.is_none() {
                    let mut entries = fs::read_dir(&canonical).map_err(|error| {
                        InstallError::io(format!("failed to read {}", root.display()), error)
                    })?;
                    if entries.next().is_some() {
                        return Err(InstallError::UnrelatedDirectory {
                            path: root.to_string_lossy().into_owned(),
                        });
                    }
                }
                Ok(existing)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(InstallError::io(
                format!("failed to inspect {}", root.display()),
                error,
            )),
        }
    }

    fn previous_version(
        &self,
        existing: &Option<InstallManifest>,
        target: &Version,
    ) -> Result<Option<Version>, InstallError> {
        let pointer = CurrentPointer::read(&self.layout)?;
        let installed = pointer
            .as_ref()
            .map(|pointer| pointer.version.clone())
            .or_else(|| existing.as_ref().map(|manifest| manifest.version.clone()));
        Ok(installed.filter(|version| version != target))
    }

    fn ensure_directories(&self) -> Result<(), InstallError> {
        ensure_root_directory(self.layout.root())?;
        for directory in [
            self.layout.bin_dir(),
            self.layout.app_dir(),
            self.layout.config_dir(),
            self.layout.cache_dir(),
            self.layout.logs_dir(),
        ] {
            ensure_directory_within(self.layout.root(), &directory)?;
        }
        Ok(())
    }

    fn register_path(&self, enabled: bool) -> Result<(bool, bool), InstallError> {
        let entry = self.layout.path_entry();
        let current = self.registry.read_path()?;
        let present = has_path_entry(current.as_deref(), &entry);
        if !enabled {
            return Ok((present, false));
        }
        let (updated, changed) = add_path_entry(current.as_deref(), &entry);
        if changed {
            self.registry.write_path(&updated)?;
        }
        Ok((true, changed))
    }

    fn install_running_exe(&self, executable: &Path) -> Result<(usize, usize), InstallError> {
        let metadata = fs::metadata(executable).map_err(|error| {
            InstallError::io(
                format!("failed to inspect {}", executable.display()),
                error,
            )
        })?;
        if !metadata.is_file() {
            return Err(InstallError::invalid_path(
                executable.to_string_lossy(),
                "running executable is not a regular file",
            ));
        }
        let destination = self.layout.engine_path();
        if paths_equal(executable, &destination) {
            return Err(InstallError::InvalidState {
                message: format!(
                    "{} is already the installed engine; refusing to replace a running executable",
                    executable.display()
                ),
            });
        }
        let outcome =
            copy_file_atomic_within(self.layout.root(), executable, &destination)?;
        Ok(match outcome {
            FileCopy::Copied => (1, 0),
            FileCopy::Unchanged => (0, 1),
        })
    }

    fn copy_payload(&self, payload: &Path, version: &Version) -> Result<(usize, usize), InstallError> {
        let metadata = fs::symlink_metadata(payload).map_err(|error| {
            InstallError::io(
                format!("failed to inspect payload {}", payload.display()),
                error,
            )
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(InstallError::invalid_path(
                payload.to_string_lossy(),
                "release payload is a symlink, junction, or reparse point",
            ));
        }
        if !metadata.is_dir() {
            return Err(InstallError::invalid_path(
                payload.to_string_lossy(),
                "release payload is not a directory",
            ));
        }
        let payload_version = payload.join(APP_DIR).join(version.directory_name());
        let version_metadata = match fs::symlink_metadata(&payload_version) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InstallError::NotFound {
                    what: format!(
                        "version payload {} for version {version}",
                        payload_version.display()
                    ),
                });
            }
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to inspect {}", payload_version.display()),
                    error,
                ));
            }
        };
        if metadata_is_link_or_reparse(&version_metadata) {
            return Err(InstallError::invalid_path(
                payload_version.to_string_lossy(),
                "version payload is a symlink, junction, or reparse point",
            ));
        }
        if !version_metadata.is_dir() {
            return Err(InstallError::NotFound {
                what: format!(
                    "version payload {} for version {version}",
                    payload_version.display()
                ),
            });
        }
        let payload_engine = payload.join(BIN_DIR).join(ENGINE_FILE);
        let engine_metadata = match fs::symlink_metadata(&payload_engine) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InstallError::NotFound {
                    what: format!("engine binary {}", payload_engine.display()),
                });
            }
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to inspect {}", payload_engine.display()),
                    error,
                ));
            }
        };
        if metadata_is_link_or_reparse(&engine_metadata) {
            return Err(InstallError::invalid_path(
                payload_engine.to_string_lossy(),
                "engine binary is a symlink, junction, or reparse point",
            ));
        }
        if !engine_metadata.is_file() {
            return Err(InstallError::NotFound {
                what: format!("engine binary {}", payload_engine.display()),
            });
        }

        let mut copied = 0;
        let mut unchanged = 0;
        self.copy_tree(&payload.join(BIN_DIR), &self.layout.bin_dir(), &mut copied, &mut unchanged)?;
        self.copy_tree(
            &payload_version,
            &self.layout.version_dir(version),
            &mut copied,
            &mut unchanged,
        )?;
        Ok((copied, unchanged))
    }

    fn copy_tree(
        &self,
        source: &Path,
        destination: &Path,
        copied: &mut usize,
        unchanged: &mut usize,
    ) -> Result<(), InstallError> {
        copy_tree_recursive(
            self.layout.root(),
            source,
            destination,
            "",
            copied,
            unchanged,
            0,
        )
    }
}

fn copy_tree_recursive(
    root: &Path,
    source: &Path,
    destination: &Path,
    relative: &str,
    copied: &mut usize,
    unchanged: &mut usize,
    depth: usize,
) -> Result<(), InstallError> {
    if depth > 64 {
        return Err(InstallError::InvalidState {
            message: format!("payload directory {} is nested too deeply", source.display()),
        });
    }
    let source_metadata = fs::symlink_metadata(source).map_err(|error| {
        InstallError::io(format!("failed to inspect {}", source.display()), error)
    })?;
    if metadata_is_link_or_reparse(&source_metadata) {
        return Err(InstallError::invalid_path(
            source.to_string_lossy(),
            "payload directory is a symlink, junction, or reparse point",
        ));
    }
    if !source_metadata.is_dir() {
        return Err(InstallError::invalid_path(
            source.to_string_lossy(),
            "payload directory is not a directory",
        ));
    }
    let entries = fs::read_dir(source).map_err(|error| {
        InstallError::io(format!("failed to read {}", source.display()), error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            InstallError::io(format!("failed to read {}", source.display()), error)
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            InstallError::io(format!("failed to inspect {}", path.display()), error)
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(InstallError::InvalidState {
                message: format!(
                    "release payload contains a symlink, junction, or reparse point at {}",
                    path.display()
                ),
            });
        }
        let file_type = metadata.file_type();
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_relative = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        validate_relative_path(&child_relative)?;
        let destination_child = destination.join(&name);
        if file_type.is_dir() {
            ensure_directory_within(root, &destination_child)?;
            copy_tree_recursive(
                root,
                &path,
                &destination_child,
                &child_relative,
                copied,
                unchanged,
                depth + 1,
            )?;
        } else if file_type.is_file() {
            let outcome = copy_file_atomic_within(root, &path, &destination_child)?;
            match outcome {
                FileCopy::Copied => *copied += 1,
                FileCopy::Unchanged => *unchanged += 1,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{InstallRequest, Installer};
    use crate::layout::{ENGINE_FILE, ENGINE_RELATIVE, InstallLayout};
    use crate::manifest::InstallManifest;
    use crate::paths::resolve_under;
    use crate::pointer::CurrentPointer;
    use crate::process::NoProcessTable;
    use crate::registry::{MemoryPathRegistry, PATH_SEPARATOR};
    use crate::version::Version;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    fn payload(temp: &TempDir, version: &Version) -> std::path::PathBuf {
        let payload = temp.path().join("payload");
        fs::create_dir_all(payload.join("bin")).unwrap();
        fs::create_dir_all(
            payload
                .join("app")
                .join(version.directory_name())
                .join("fonts"),
        )
        .unwrap();
        fs::create_dir_all(
            payload
                .join("app")
                .join(version.directory_name())
                .join("skills"),
        )
        .unwrap();
        fs::write(payload.join("bin").join(ENGINE_FILE), b"engine").unwrap();
        fs::write(
            payload
                .join("app")
                .join(version.directory_name())
                .join("fonts")
                .join("Inter.ttf"),
            b"font",
        )
        .unwrap();
        fs::write(
            payload
                .join("app")
                .join(version.directory_name())
                .join("skills")
                .join("render.md"),
            b"skill",
        )
        .unwrap();
        payload
    }

    fn install(
        temp: &TempDir,
        version: &Version,
        registry: &MemoryPathRegistry,
    ) -> (InstallLayout, super::InstallReport) {
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        let installer = Installer::new(layout.clone(), registry, &NoProcessTable);
        let report = installer
            .install(&InstallRequest::from_payload(
                version.clone(),
                payload(temp, version),
            ))
            .unwrap();
        (layout, report)
    }

    #[test]
    fn installs_payload_into_the_documented_layout() {
        let temp = tempfile::tempdir().unwrap();
        let registry = MemoryPathRegistry::with_path("Windows");
        let v = version("0.1.0");
        let (layout, report) = install(&temp, &v, &registry);

        assert_eq!(report.version, v);
        assert!(!report.existing_installation);
        assert!(!report.already_installed);
        assert_eq!(report.files_copied, 3);
        assert_eq!(report.files_unchanged, 0);
        assert!(report.verified);
        assert!(report.path_registered);
        assert!(report.path_changed);
        assert_eq!(
            fs::read(layout.engine_path()).unwrap(),
            b"engine".to_vec()
        );
        assert_eq!(
            fs::read(layout.version_dir(&v).join("fonts").join("Inter.ttf")).unwrap(),
            b"font".to_vec()
        );
        assert!(layout.config_dir().is_dir());
        assert!(layout.cache_dir().is_dir());
        assert!(layout.logs_dir().is_dir());

        let pointer = CurrentPointer::read(&layout).unwrap().unwrap();
        assert_eq!(pointer.version, v);
        assert_eq!(pointer.previous, None);

        let manifest = InstallManifest::read_layout(&layout).unwrap();
        assert_eq!(manifest.version, v);
        assert_eq!(manifest.files.len(), report.managed_files);
        assert!(manifest.verify(&layout).unwrap().is_ok());
        assert!(manifest.files.iter().any(|file| file.path == ENGINE_RELATIVE));
        assert!(
            manifest
                .files
                .iter()
                .any(|file| file.path == "app/0.1.0/fonts/Inter.ttf")
        );
        assert!(manifest.files.iter().any(|file| file.path == "current.json"));

        let path = registry.value().unwrap().unwrap();
        assert_eq!(
            path,
            format!("Windows{}{}", PATH_SEPARATOR, layout.path_entry())
        );
        assert_eq!(registry.write_count().unwrap(), 1);
    }

    #[test]
    fn reinstall_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let registry = MemoryPathRegistry::new();
        let v = version("0.1.0");
        let (layout, first) = install(&temp, &v, &registry);

        let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
        let second = installer
            .install(&InstallRequest::from_payload(
                v.clone(),
                payload(&temp, &v),
            ))
            .unwrap();

        assert!(second.existing_installation);
        assert!(second.already_installed);
        assert_eq!(second.files_copied, 0);
        assert_eq!(second.files_unchanged, first.files_copied);
        assert_eq!(second.managed_files, first.managed_files);
        assert!(!second.path_changed);
        assert_eq!(registry.write_count().unwrap(), 1);
        assert_eq!(
            registry.value().unwrap().unwrap(),
            format!("{}", layout.path_entry())
        );
        assert!(InstallManifest::read_layout(&layout)
            .unwrap()
            .verify(&layout)
            .unwrap()
            .is_ok());
    }

    #[test]
    fn installs_from_the_running_executable() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        let registry = MemoryPathRegistry::new();
        let running = temp.path().join("release-exe");
        fs::write(&running, b"release-exe").unwrap();

        let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
        let report = installer
            .install(&InstallRequest::from_running_exe(version("0.1.0"), &running))
            .unwrap();

        assert_eq!(report.files_copied, 1);
        assert_eq!(fs::read(layout.engine_path()).unwrap(), b"release-exe".to_vec());
        let manifest = InstallManifest::read_layout(&layout).unwrap();
        assert!(manifest.files.iter().any(|file| file.path == ENGINE_RELATIVE));
        assert!(manifest.verify(&layout).unwrap().is_ok());
        assert!(layout.app_dir().is_dir());
    }

    #[test]
    fn refuses_an_unrelated_existing_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("NinoCut");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("user-notes.txt"), b"keep me").unwrap();
        let layout = InstallLayout::for_root(&root);
        let registry = MemoryPathRegistry::new();
        let installer = Installer::new(layout, &registry, &NoProcessTable);
        let error = installer
            .install(&InstallRequest::from_payload(
                version("0.1.0"),
                payload(&temp, &version("0.1.0")),
            ))
            .unwrap_err();
        assert!(error.to_string().contains("not empty"));
        assert_eq!(fs::read(root.join("user-notes.txt")).unwrap(), b"keep me".to_vec());
    }

    #[test]
    fn refuses_filesystem_roots_and_relative_roots() {
        let registry = MemoryPathRegistry::new();
        let mut request = InstallRequest::from_payload(
            version("0.1.0"),
            std::env::temp_dir().join("payload"),
        );
        request.register_path = false;

        if cfg!(windows) {
            let installer = Installer::new(
                InstallLayout::for_root(std::path::Path::new("C:\\")),
                &registry,
                &NoProcessTable,
            );
            assert!(installer.install(&request).is_err());
        }
        let installer = Installer::new(
            InstallLayout::for_root(std::path::Path::new("relative\\NinoCut")),
            &registry,
            &NoProcessTable,
        );
        assert!(installer.install(&request).is_err());
    }

    #[test]
    fn missing_payload_engine_fails_without_creating_an_installation() {
        let temp = tempfile::tempdir().unwrap();
        let payload = temp.path().join("payload");
        fs::create_dir_all(payload.join("bin")).unwrap();
        fs::create_dir_all(payload.join("app").join("0.1.0")).unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        let registry = MemoryPathRegistry::new();
        let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
        let error = installer
            .install(&InstallRequest::from_payload(version("0.1.0"), &payload))
            .unwrap_err();
        assert!(error.to_string().contains("engine binary"));
        assert!(!layout.manifest_path().exists());
        assert!(!layout.engine_path().exists());
    }

    #[test]
    fn manifest_hashes_survive_reinstall_and_resolve_inside_the_root() {
        let temp = tempfile::tempdir().unwrap();
        let registry = MemoryPathRegistry::new();
        let v = version("0.1.0");
        let (layout, _) = install(&temp, &v, &registry);
        let manifest = InstallManifest::read_layout(&layout).unwrap();
        for file in &manifest.files {
            let path = resolve_under(layout.root(), &file.path).unwrap();
            assert!(path.starts_with(layout.root()), "{} escaped", file.path);
        }

        fs::write(layout.engine_path(), b"tampered").unwrap();
        let installer = Installer::new(layout.clone(), &registry, &NoProcessTable);
        let report = installer
            .install(&InstallRequest::from_payload(v.clone(), payload(&temp, &v)))
            .unwrap();
        assert!(!report.already_installed);
        assert_eq!(report.files_copied, 1);
        assert_eq!(fs::read(layout.engine_path()).unwrap(), b"engine".to_vec());
        assert!(
            InstallManifest::read_layout(&layout)
                .unwrap()
                .verify(&layout)
                .unwrap()
                .is_ok()
        );
    }
}