//! On-disk installation layout.

use std::env;
use std::path::{Path, PathBuf};

use ninocut_core::PRODUCT_NAME;
use serde::{Deserialize, Serialize};

use crate::error::InstallError;
use crate::version::Version;

/// Name of the `bin` directory.
pub const BIN_DIR: &str = "bin";
/// Name of the versioned `app` directory.
pub const APP_DIR: &str = "app";
/// Name of the user configuration directory.
pub const CONFIG_DIR: &str = "config";
/// Name of the cache directory.
pub const CACHE_DIR: &str = "cache";
/// Name of the log directory.
pub const LOGS_DIR: &str = "logs";
/// File name of the engine binary inside `bin`.
#[cfg(windows)]
pub const ENGINE_FILE: &str = "ninocut.exe";
/// File name of the engine binary inside `bin`.
#[cfg(not(windows))]
pub const ENGINE_FILE: &str = "ninocut";
/// File name of the updater helper inside `bin`.
#[cfg(windows)]
pub const UPDATER_FILE: &str = "ninocut-updater.exe";
/// File name of the updater helper inside `bin`.
#[cfg(not(windows))]
pub const UPDATER_FILE: &str = "ninocut-updater";
/// File name of the installation manifest at the root.
pub const MANIFEST_FILE: &str = "install-manifest.json";
/// File name of the atomic current-version pointer at the root.
pub const CURRENT_POINTER_FILE: &str = "current.json";

/// Relative path of the engine binary.
#[cfg(windows)]
pub const ENGINE_RELATIVE: &str = "bin/ninocut.exe";
/// Relative path of the engine binary.
#[cfg(not(windows))]
pub const ENGINE_RELATIVE: &str = "bin/ninocut";
/// Relative path of the updater helper.
#[cfg(windows)]
pub const UPDATER_RELATIVE: &str = "bin/ninocut-updater.exe";
/// Relative path of the updater helper.
#[cfg(not(windows))]
pub const UPDATER_RELATIVE: &str = "bin/ninocut-updater";

/// The directories an installation owns at its root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedDirectory {
    Bin,
    App,
    Config,
    Cache,
    Logs,
}

/// Root-relative installation layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallLayout {
    root: PathBuf,
}

impl InstallLayout {
    /// Wrap an existing root. Validation happens in `validate_install_root`.
    #[must_use]
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Build the default root from a base directory such as `%LOCALAPPDATA%`.
    #[must_use]
    pub fn default_root_from(base: &Path) -> PathBuf {
        base.join(PRODUCT_NAME)
    }

    /// Resolve the default installation root from the platform base directory.
    ///
    /// Windows uses `%LOCALAPPDATA%`; Unix uses `$XDG_DATA_HOME` or
    /// `$HOME/.local/share`.
    pub fn default_location() -> Result<Self, InstallError> {
        #[cfg(windows)]
        let base = env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| InstallError::NotFound {
                what: "the LOCALAPPDATA environment variable".to_owned(),
            })?;
        #[cfg(not(windows))]
        let base = env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .ok_or_else(|| InstallError::NotFound {
                what: "the XDG_DATA_HOME or HOME environment variable".to_owned(),
            })?;
        if !base.is_absolute() {
            return Err(InstallError::invalid_path(
                base.to_string_lossy(),
                "the default installation base must be absolute",
            ));
        }
        Ok(Self::for_root(Self::default_root_from(&base)))
    }

    /// Installation root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<root>/bin`
    #[must_use]
    pub fn bin_dir(&self) -> PathBuf {
        self.root.join(BIN_DIR)
    }

    /// `<root>/app`
    #[must_use]
    pub fn app_dir(&self) -> PathBuf {
        self.root.join(APP_DIR)
    }

    /// `<root>/config`
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.root.join(CONFIG_DIR)
    }

    /// `<root>/cache`
    #[must_use]
    pub fn cache_dir(&self) -> PathBuf {
        self.root.join(CACHE_DIR)
    }

    /// `<root>/logs`
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join(LOGS_DIR)
    }

    /// `<root>/app/<version>`
    #[must_use]
    pub fn version_dir(&self, version: &Version) -> PathBuf {
        self.app_dir().join(version.directory_name())
    }

    /// Relative version directory, `app/<version>`.
    #[must_use]
    pub fn relative_version_dir(version: &Version) -> String {
        format!("{APP_DIR}/{}", version.directory_name())
    }

    /// `<root>/bin/ninocut.exe`
    #[must_use]
    pub fn engine_path(&self) -> PathBuf {
        self.root.join(ENGINE_RELATIVE)
    }

    /// `<root>/bin/ninocut-updater.exe`
    #[must_use]
    pub fn updater_path(&self) -> PathBuf {
        self.root.join(UPDATER_RELATIVE)
    }

    /// `<root>/install-manifest.json`
    #[must_use]
    pub fn manifest_path(&self) -> PathBuf {
        self.root.join(MANIFEST_FILE)
    }

    /// `<root>/current.json`
    #[must_use]
    pub fn current_pointer_path(&self) -> PathBuf {
        self.root.join(CURRENT_POINTER_FILE)
    }

    /// Exact user PATH entry added by the installer (`<root>/bin`).
    #[must_use]
    pub fn path_entry(&self) -> String {
        self.bin_dir().to_string_lossy().into_owned()
    }

    /// Top-level directories owned by an installation.
    #[must_use]
    pub fn managed_directories(&self) -> [(ManagedDirectory, PathBuf); 5] {
        [
            (ManagedDirectory::Bin, self.bin_dir()),
            (ManagedDirectory::App, self.app_dir()),
            (ManagedDirectory::Config, self.config_dir()),
            (ManagedDirectory::Cache, self.cache_dir()),
            (ManagedDirectory::Logs, self.logs_dir()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::InstallLayout;
    use crate::version::Version;

    #[test]
    fn default_root_is_localappdata_ninocut() {
        let base = Path::new(r"C:\Users\Test\AppData\Local");
        assert_eq!(
            InstallLayout::default_root_from(base),
            base.join("NinoCut")
        );
    }

    #[test]
    fn exposes_the_documented_layout() {
        let root = Path::new("install-root");
        let layout = InstallLayout::for_root(root);
        assert_eq!(layout.bin_dir(), root.join("bin"));
        assert_eq!(layout.app_dir(), root.join("app"));
        assert_eq!(layout.config_dir(), root.join("config"));
        assert_eq!(layout.cache_dir(), root.join("cache"));
        assert_eq!(layout.logs_dir(), root.join("logs"));
        assert_eq!(
            layout.version_dir(&Version::parse("1.2.3").unwrap()),
            root.join("app").join("1.2.3")
        );
        assert_eq!(
            layout.engine_path(),
            root.join("bin").join(super::ENGINE_FILE)
        );
        assert_eq!(
            layout.manifest_path(),
            root.join("install-manifest.json")
        );
        assert_eq!(
            layout.current_pointer_path(),
            root.join("current.json")
        );
    }
}