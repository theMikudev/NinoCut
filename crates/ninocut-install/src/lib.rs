//! Portable installation, PATH registration, and uninstall for NinoCut.
//!
//! The installer writes a self-contained tree under `%LOCALAPPDATA%\NinoCut`
//! (or a custom root), registers `<root>\bin` in the user PATH through
//! `HKCU\Environment`, and records every managed file with a BLAKE3 hash in
//! `install-manifest.json`. Uninstall uses that manifest exclusively, so files
//! the installer did not create are never deleted.
//!
//! Registry and process access are injected through traits. Tests and dry runs
//! use [`MemoryPathRegistry`] and [`NoProcessTable`] and never touch the real
//! user environment.

pub mod error;
pub mod install;
pub mod layout;
pub mod manifest;
pub mod paths;
pub mod pointer;
pub mod process;
pub mod registry;
pub mod uninstall;
pub mod version;

pub use error::InstallError;
pub use install::{
    InstallReport, InstallRequest, InstallSource, Installer, detect_installation,
};
pub use layout::{
    APP_DIR, BIN_DIR, CACHE_DIR, CONFIG_DIR, CURRENT_POINTER_FILE, ENGINE_FILE, ENGINE_RELATIVE,
    InstallLayout, LOGS_DIR, MANIFEST_FILE, ManagedDirectory, UPDATER_FILE, UPDATER_RELATIVE,
};
pub use manifest::{
    INSTALL_MANIFEST_SCHEMA, InstallManifest, ManifestFile, ManifestIssue, ManifestIssueKind,
    ManifestVerification, hash_bytes, hash_file,
};
pub use paths::{
    is_within, paths_equal, resolve_under, validate_install_root, validate_relative_path,
};
pub use pointer::{CURRENT_POINTER_SCHEMA, CurrentPointer};
pub use process::{NoProcessTable, ProcessInfo, ProcessTable, SystemProcessTable};
pub use registry::{
    MemoryPathRegistry, PATH_SEPARATOR, PathRegistry, add_path_entry, has_path_entry,
    remove_path_entry,
};
pub use uninstall::{
    ResidueReport, StoppedProcess, UninstallFailure, UninstallOptions, UninstallReport,
    Uninstaller, is_registered_binary, scan_residue,
};
pub use version::{Version, VersionError};

#[cfg(windows)]
pub use registry::WindowsPathRegistry;
#[cfg(not(windows))]
pub use registry::UnixPathRegistry;