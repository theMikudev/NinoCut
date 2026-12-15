//! The `current.json` pointer that names the active application version.
//!
//! The pointer is replaced with a single rename so that an interrupted update
//! leaves either the old or the new document, never a partial one.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::InstallError;
use crate::layout::{ENGINE_RELATIVE, InstallLayout};
use crate::paths::paths_equal;
use crate::version::Version;

/// Schema identifier of `current.json`.
pub const CURRENT_POINTER_SCHEMA: &str = "ninocut.current/v1";

/// Active-version document stored at the installation root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentPointer {
    /// Must equal [`CURRENT_POINTER_SCHEMA`].
    pub schema: String,
    /// Active application version.
    pub version: Version,
    /// Relative application directory, `app/<version>`.
    pub app_dir: String,
    /// Relative engine path, `bin/ninocut.exe`.
    pub engine: String,
    /// Version that was active before the last update, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Version>,
}

impl CurrentPointer {
    /// Pointer for a fresh installation of `version`.
    #[must_use]
    pub fn for_version(version: &Version) -> Self {
        Self {
            schema: CURRENT_POINTER_SCHEMA.to_owned(),
            version: version.clone(),
            app_dir: InstallLayout::relative_version_dir(version),
            engine: ENGINE_RELATIVE.to_owned(),
            previous: None,
        }
    }

    /// Validate the document against an installation layout.
    pub fn validate(&self, layout: &InstallLayout) -> Result<(), InstallError> {
        if self.schema != CURRENT_POINTER_SCHEMA {
            return Err(InstallError::manifest(
                layout.current_pointer_path().to_string_lossy(),
                format!(
                    "unexpected current pointer schema {:?}; expected {CURRENT_POINTER_SCHEMA:?}",
                    self.schema
                ),
            ));
        }
        let expected_app_dir = InstallLayout::relative_version_dir(&self.version);
        if self.app_dir != expected_app_dir {
            return Err(InstallError::manifest(
                layout.current_pointer_path().to_string_lossy(),
                format!(
                    "app_dir {:?} does not match version {} (expected {expected_app_dir:?})",
                    self.app_dir, self.version
                ),
            ));
        }
        if self.engine != ENGINE_RELATIVE {
            return Err(InstallError::manifest(
                layout.current_pointer_path().to_string_lossy(),
                format!("engine must be {ENGINE_RELATIVE:?}, found {:?}", self.engine),
            ));
        }
        Ok(())
    }

    /// Read the pointer, returning `None` when the file does not exist.
    pub fn read(layout: &InstallLayout) -> Result<Option<Self>, InstallError> {
        let path = layout.current_pointer_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to read {}", path.display()),
                    error,
                ));
            }
        };
        let pointer: Self = serde_json::from_str(&text).map_err(|source| InstallError::Json {
            path: path.to_string_lossy().into_owned(),
            source,
        })?;
        pointer.validate(layout)?;
        Ok(Some(pointer))
    }

    /// Atomically replace the pointer.
    pub fn write_atomic(&self, layout: &InstallLayout) -> Result<(), InstallError> {
        self.validate(layout)?;
        fs::create_dir_all(layout.root()).map_err(|error| {
            InstallError::io(
                format!("failed to create {}", layout.root().display()),
                error,
            )
        })?;
        let destination = layout.current_pointer_path();
        let temporary = destination.with_file_name(format!(
            "{}.tmp-{}",
            destination
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("current.json"),
            std::process::id()
        ));
        let json = serde_json::to_string_pretty(self).map_err(|source| InstallError::Json {
            path: temporary.to_string_lossy().into_owned(),
            source,
        })?;
        fs::write(&temporary, format!("{json}\n")).map_err(|error| {
            InstallError::io(
                format!("failed to write {}", temporary.display()),
                error,
            )
        })?;
        if let Err(error) = fs::rename(&temporary, &destination) {
            let _ = fs::remove_file(&temporary);
            return Err(InstallError::io(
                format!(
                    "failed to replace {} with {}",
                    destination.display(),
                    temporary.display()
                ),
                error,
            ));
        }
        Ok(())
    }
}

/// Whether `path` is an atomic-write staging file for the current pointer.
#[must_use]
pub fn is_pointer_staging_file(layout: &InstallLayout, path: &Path) -> bool {
    path.parent()
        .is_some_and(|parent| paths_equal(parent, layout.root()))
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("current.json.tmp-"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{CURRENT_POINTER_SCHEMA, CurrentPointer, is_pointer_staging_file};
    use crate::layout::InstallLayout;
    use crate::version::Version;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    #[test]
    fn roundtrips_the_pointer() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        let pointer = CurrentPointer::for_version(&version("0.1.0"));
        pointer.write_atomic(&layout).unwrap();

        let read = CurrentPointer::read(&layout).unwrap().unwrap();
        assert_eq!(read, pointer);
        assert_eq!(read.schema, CURRENT_POINTER_SCHEMA);
        assert_eq!(read.app_dir, "app/0.1.0");
        assert_eq!(read.previous, None);
    }

    #[test]
    fn replaces_an_existing_pointer_atomically() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        CurrentPointer::for_version(&version("0.1.0"))
            .write_atomic(&layout)
            .unwrap();
        let mut next = CurrentPointer::for_version(&version("0.2.0"));
        next.previous = Some(version("0.1.0"));
        next.write_atomic(&layout).unwrap();

        let read = CurrentPointer::read(&layout).unwrap().unwrap();
        assert_eq!(read.version, version("0.2.0"));
        assert_eq!(read.previous, Some(version("0.1.0")));

        let unexpected: Vec<_> = fs::read_dir(layout.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("current.json.tmp-"))
            .collect();
        assert!(
            unexpected.is_empty(),
            "leftover pointer staging files: {unexpected:?}"
        );
    }

    #[test]
    fn rejects_a_mismatched_document() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        let mut pointer = CurrentPointer::for_version(&version("0.1.0"));
        pointer.app_dir = "app/0.2.0".to_owned();
        assert!(pointer.validate(&layout).is_err());

        let text = serde_json::to_string(&pointer).unwrap();
        fs::create_dir_all(layout.root()).unwrap();
        fs::write(layout.current_pointer_path(), text).unwrap();
        assert!(CurrentPointer::read(&layout).is_err());
    }

    #[test]
    fn identifies_pointer_staging_files() {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        assert!(is_pointer_staging_file(
            &layout,
            &layout.root().join("current.json.tmp-1234")
        ));
        assert!(!is_pointer_staging_file(
            &layout,
            &layout.root().join("current.json")
        ));
        assert!(!is_pointer_staging_file(
            &layout,
            Path::new(r"C:\elsewhere\current.json.tmp-1")
        ));
    }
}