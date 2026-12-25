//! Installation manifest: the authoritative list of managed files.
//!
//! The manifest records a BLAKE3 hash and size for every managed file, the
//! version, the installation root, and the engine binary. Uninstall deletes
//! only paths listed here, so a tampered manifest cannot reach outside the
//! installation root: every path is validated before use.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use ninocut_core::PRODUCT_NAME;
use serde::{Deserialize, Serialize};

use crate::error::InstallError;
use crate::layout::{
    APP_DIR, BIN_DIR, CACHE_DIR, CONFIG_DIR, CURRENT_POINTER_FILE, ENGINE_RELATIVE, InstallLayout,
    LOGS_DIR, MANIFEST_FILE, UPDATER_RELATIVE,
};
use crate::paths::{paths_equal, resolve_under, validate_relative_path};
use crate::version::Version;

/// Schema identifier of the installation manifest.
pub const INSTALL_MANIFEST_SCHEMA: &str = "ninocut.install/v1";

/// One managed file with its content hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    /// Root-relative path using forward slashes.
    pub path: String,
    /// Lowercase BLAKE3 hash of the file content.
    pub hash: String,
    /// File size in bytes.
    pub size: u64,
}

/// Machine-readable record of everything an installation owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallManifest {
    /// Must equal [`INSTALL_MANIFEST_SCHEMA`].
    pub schema: String,
    /// Product name.
    pub product: String,
    /// Installed application version.
    pub version: Version,
    /// Absolute installation root this manifest belongs to.
    pub install_root: String,
    /// Relative engine binary path, always `bin/ninocut.exe`.
    pub engine_binary: String,
    /// Relative updater helper path when one is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updater_binary: Option<String>,
    /// Managed files, sorted by path.
    pub files: Vec<ManifestFile>,
    /// Managed directories, root-relative and sorted.
    pub directories: Vec<String>,
}

/// Why a managed file did not verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestIssueKind {
    /// File does not exist.
    Missing,
    /// File exists but its size differs.
    SizeMismatch,
    /// File exists with the expected size but different content.
    HashMismatch,
}

/// One verification finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestIssue {
    /// Root-relative path.
    pub path: String,
    /// Kind of mismatch.
    pub kind: ManifestIssueKind,
    /// Expected value (size or hash).
    pub expected: String,
    /// Observed value, or `"missing"`.
    pub actual: String,
}

impl std::fmt::Display for ManifestIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {}", self.path, self.kind_name(), self.actual)
    }
}

impl ManifestIssue {
    fn kind_name(&self) -> &'static str {
        match self.kind {
            ManifestIssueKind::Missing => "missing",
            ManifestIssueKind::SizeMismatch => "size mismatch",
            ManifestIssueKind::HashMismatch => "hash mismatch",
        }
    }
}

/// Result of verifying every manifest entry against the filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestVerification {
    /// Number of files that were checked.
    pub checked: usize,
    /// Findings in manifest order.
    pub issues: Vec<ManifestIssue>,
}

impl ManifestVerification {
    /// Whether every managed file exists and matches its hash.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty()
    }
}

/// BLAKE3 hash of a byte slice, lowercase hexadecimal.
#[must_use]
pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// BLAKE3 hash of a file, lowercase hexadecimal.
pub fn hash_file(path: &Path) -> Result<String, InstallError> {
    let mut hasher = blake3::Hasher::new();
    let mut file = fs::File::open(path).map_err(|error| {
        InstallError::io(format!("failed to open {}", path.display()), error)
    })?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = io::Read::read(&mut file, &mut buffer).map_err(|error| {
            InstallError::io(format!("failed to read {}", path.display()), error)
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn validate_hash(path: &str, hash: &str) -> Result<(), InstallError> {
    let valid = hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(InstallError::manifest(
            path,
            format!("{} is not a lowercase BLAKE3 hash", hash),
        ))
    }
}

impl InstallManifest {
    /// Create an empty manifest for `layout` and `version`.
    #[must_use]
    pub fn new(layout: &InstallLayout, version: &Version) -> Self {
        Self {
            schema: INSTALL_MANIFEST_SCHEMA.to_owned(),
            product: PRODUCT_NAME.to_owned(),
            version: version.clone(),
            install_root: layout.root().to_string_lossy().into_owned(),
            engine_binary: ENGINE_RELATIVE.to_owned(),
            updater_binary: None,
            files: Vec::new(),
            directories: Vec::new(),
        }
    }

    /// Read and validate a manifest for `layout` from a path.
    pub fn read_at(path: &Path, layout: &InstallLayout) -> Result<Self, InstallError> {
        let existing = match crate::paths::check_existing_within(layout.root(), path) {
            Ok(Some(existing)) => existing,
            Ok(None) => {
                return Err(InstallError::NotFound {
                    what: format!("installation manifest {}", path.display()),
                });
            }
            Err(InstallError::NotFound { .. }) => {
                return Err(InstallError::NotFound {
                    what: format!("installation manifest {}", path.display()),
                });
            }
            Err(error) => return Err(error),
        };
        let metadata = fs::symlink_metadata(&existing).map_err(|error| {
            InstallError::io(
                format!("failed to inspect {}", existing.display()),
                error,
            )
        })?;
        if !metadata.is_file() {
            return Err(InstallError::invalid_path(
                existing.to_string_lossy(),
                "installation manifest is not a regular file",
            ));
        }
        let text = fs::read_to_string(&existing).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                InstallError::NotFound {
                    what: format!("installation manifest {}", path.display()),
                }
            } else {
                InstallError::io(format!("failed to read {}", path.display()), error)
            }
        })?;
        let manifest: Self =
            serde_json::from_str(&text).map_err(|source| InstallError::Json {
                path: path.to_string_lossy().into_owned(),
                source,
            })?;
        manifest.validate(layout)?;
        Ok(manifest)
    }

    /// Read and validate the installation manifest for `layout`.
    pub fn read_layout(layout: &InstallLayout) -> Result<Self, InstallError> {
        Self::read_at(&layout.manifest_path(), layout)
    }

    /// Read the manifest when it exists, returning `None` otherwise.
    pub fn read_optional(layout: &InstallLayout) -> Result<Option<Self>, InstallError> {
        let root = layout.root();
        match fs::symlink_metadata(root) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to inspect {}", root.display()),
                    error,
                ));
            }
            Ok(_) => {
                crate::paths::open_root(root)?;
            }
        }
        let manifest_path = layout.manifest_path();
        match crate::paths::check_existing_within(root, &manifest_path)? {
            None => Ok(None),
            Some(_) => Self::read_layout(layout).map(Some),
        }
    }

    /// Write the manifest atomically to `layout`.
    pub fn write_atomic(&self, layout: &InstallLayout) -> Result<(), InstallError> {
        self.validate(layout)?;
        let destination = layout.manifest_path();
        let json = serde_json::to_string_pretty(self).map_err(|source| InstallError::Json {
            path: destination.to_string_lossy().into_owned(),
            source,
        })?;
        crate::paths::write_bytes_atomic_within(
            layout.root(),
            &destination,
            format!("{json}\n").as_bytes(),
        )
    }

    /// Validate the document against its layout and its own invariants.
    pub fn validate(&self, layout: &InstallLayout) -> Result<(), InstallError> {
        let context = layout.manifest_path().to_string_lossy().into_owned();
        if self.schema != INSTALL_MANIFEST_SCHEMA {
            return Err(InstallError::manifest(
                context,
                format!(
                    "unexpected schema {:?}; expected {INSTALL_MANIFEST_SCHEMA:?}",
                    self.schema
                ),
            ));
        }
        if self.product != PRODUCT_NAME {
            return Err(InstallError::manifest(
                context,
                format!("unexpected product {:?}", self.product),
            ));
        }
        if self.install_root.is_empty() || !paths_equal(Path::new(&self.install_root), layout.root())
        {
            return Err(InstallError::manifest(
                context,
                format!(
                    "manifest root {:?} does not match installation root {:?}",
                    self.install_root,
                    layout.root().display().to_string()
                ),
            ));
        }
        if self.engine_binary != ENGINE_RELATIVE {
            return Err(InstallError::manifest(
                context,
                format!(
                    "engine binary must be {ENGINE_RELATIVE:?}, found {:?}",
                    self.engine_binary
                ),
            ));
        }
        if let Some(updater) = &self.updater_binary {
            if updater != UPDATER_RELATIVE {
                return Err(InstallError::manifest(
                    context,
                    format!(
                        "updater binary must be {UPDATER_RELATIVE:?}, found {updater:?}"
                    ),
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for file in &self.files {
            validate_relative_path(&file.path)?;
            validate_top_level(&file.path)?;
            validate_hash(&context, &file.hash)?;
            if !seen.insert(file.path.clone()) {
                return Err(InstallError::manifest(
                    context,
                    format!("duplicate managed file {:?}", file.path),
                ));
            }
            resolve_under(layout.root(), &file.path)?;
        }
        let engine_listed = self
            .files
            .iter()
            .any(|file| file.path == self.engine_binary);
        if !engine_listed {
            return Err(InstallError::manifest(
                context,
                "manifest does not list the engine binary".to_owned(),
            ));
        }
        let mut directories = BTreeSet::new();
        for directory in &self.directories {
            validate_relative_path(directory)?;
            validate_top_level(directory)?;
            if !directories.insert(directory.clone()) {
                return Err(InstallError::manifest(
                    context,
                    format!("duplicate managed directory {directory:?}"),
                ));
            }
            resolve_under(layout.root(), directory)?;
        }
        Ok(())
    }

    /// Verify every listed file against the filesystem.
    pub fn verify(&self, layout: &InstallLayout) -> Result<ManifestVerification, InstallError> {
        let mut issues = Vec::new();
        for entry in &self.files {
            let path = resolve_under(layout.root(), &entry.path)?;
            let Some(path) = crate::paths::check_existing_within(layout.root(), &path)? else {
                issues.push(ManifestIssue {
                    path: entry.path.clone(),
                    kind: ManifestIssueKind::Missing,
                    expected: entry.hash.clone(),
                    actual: "missing".to_owned(),
                });
                continue;
            };
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    issues.push(ManifestIssue {
                        path: entry.path.clone(),
                        kind: ManifestIssueKind::Missing,
                        expected: entry.hash.clone(),
                        actual: "missing".to_owned(),
                    });
                    continue;
                }
                Err(error) => {
                    return Err(InstallError::io(
                        format!("failed to stat {}", path.display()),
                        error,
                    ));
                }
            };
            if !metadata.is_file() {
                issues.push(ManifestIssue {
                    path: entry.path.clone(),
                    kind: ManifestIssueKind::Missing,
                    expected: entry.hash.clone(),
                    actual: "not a regular file".to_owned(),
                });
                continue;
            }
            if metadata.len() != entry.size {
                issues.push(ManifestIssue {
                    path: entry.path.clone(),
                    kind: ManifestIssueKind::SizeMismatch,
                    expected: entry.size.to_string(),
                    actual: metadata.len().to_string(),
                });
                continue;
            }
            let actual = hash_file(&path)?;
            if actual != entry.hash {
                issues.push(ManifestIssue {
                    path: entry.path.clone(),
                    kind: ManifestIssueKind::HashMismatch,
                    expected: entry.hash.clone(),
                    actual,
                });
            }
        }
        Ok(ManifestVerification {
            checked: self.files.len(),
            issues,
        })
    }

    /// Rebuild the manifest from the files that currently exist on disk.
    pub fn scan(layout: &InstallLayout, version: &Version) -> Result<Self, InstallError> {
        let root = layout.root();
        crate::paths::open_root(root)?;
        let mut manifest = Self::new(layout, version);
        let mut segments = Vec::new();

        for (name, path) in [(BIN_DIR, layout.bin_dir()), (APP_DIR, layout.app_dir())] {
            if let Some(safe) = crate::paths::check_existing_within(root, &path)? {
                let metadata = fs::symlink_metadata(&safe).map_err(|error| {
                    InstallError::io(
                        format!("failed to inspect {}", safe.display()),
                        error,
                    )
                })?;
                if metadata.is_dir() {
                    manifest.directories.push(name.to_owned());
                    segments.push(name.to_owned());
                    collect_tree(layout, &safe, &mut segments, &mut manifest, 0)?;
                    segments.pop();
                }
            }
        }

        if let Some(safe) =
            crate::paths::check_existing_within(root, &layout.current_pointer_path())?
        {
            let metadata = fs::symlink_metadata(&safe).map_err(|error| {
                InstallError::io(format!("failed to inspect {}", safe.display()), error)
            })?;
            if metadata.is_file() {
                manifest
                    .files
                    .push(scan_file(CURRENT_POINTER_FILE, &safe)?);
            }
        }

        for (name, path) in [
            (CONFIG_DIR, layout.config_dir()),
            (CACHE_DIR, layout.cache_dir()),
            (LOGS_DIR, layout.logs_dir()),
        ] {
            if let Some(safe) = crate::paths::check_existing_within(root, &path)? {
                let metadata = fs::symlink_metadata(&safe).map_err(|error| {
                    InstallError::io(
                        format!("failed to inspect {}", safe.display()),
                        error,
                    )
                })?;
                if metadata.is_dir() {
                    manifest.directories.push(name.to_owned());
                }
            }
        }

        manifest.files.sort_by(|left, right| left.path.cmp(&right.path));
        manifest.directories.sort();
        manifest.directories.dedup();
        if !manifest
            .files
            .iter()
            .any(|file| file.path == ENGINE_RELATIVE)
        {
            return Err(InstallError::InvalidState {
                message: format!(
                    "cannot write a manifest for {} without {}",
                    layout.root().display(),
                    ENGINE_RELATIVE
                ),
            });
        }
        manifest.updater_binary =
            match crate::paths::check_existing_within(root, &layout.updater_path())? {
                Some(safe) => {
                    let metadata = fs::symlink_metadata(&safe).map_err(|error| {
                        InstallError::io(
                            format!("failed to inspect {}", safe.display()),
                            error,
                        )
                    })?;
                    if metadata.is_file() {
                        Some(UPDATER_RELATIVE.to_owned())
                    } else {
                        None
                    }
                }
                None => None,
            };
        Ok(manifest)
    }
}

fn validate_top_level(relative: &str) -> Result<(), InstallError> {
    let top = relative.split('/').next().unwrap_or_default();
    if matches!(top, BIN_DIR | APP_DIR | CONFIG_DIR | CACHE_DIR | LOGS_DIR)
        || relative == CURRENT_POINTER_FILE
    {
        Ok(())
    } else {
        Err(InstallError::manifest(
            relative,
            format!("{relative:?} is not a managed installation path"),
        ))
    }
}

fn collect_tree(
    layout: &InstallLayout,
    directory: &Path,
    segments: &mut Vec<String>,
    manifest: &mut InstallManifest,
    depth: usize,
) -> Result<(), InstallError> {
    if depth > 64 {
        return Err(InstallError::InvalidState {
            message: format!(
                "directory {} is nested too deeply to manage",
                directory.display()
            ),
        });
    }
    let entries = fs::read_dir(directory).map_err(|error| {
        InstallError::io(format!("failed to read {}", directory.display()), error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            InstallError::io(format!("failed to read {}", directory.display()), error)
        })?;
        let metadata = fs::symlink_metadata(&entry.path()).map_err(|error| {
            InstallError::io(format!("failed to inspect {}", entry.path().display()), error)
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains('/') || name.contains('\\') {
            return Err(InstallError::InvalidState {
                message: format!("unexpected file name {name:?} in {}", directory.display()),
            });
        }
        segments.push(name);
        let relative = segments.join("/");
        if crate::paths::metadata_is_link_or_reparse(&metadata) {
            segments.pop();
            continue;
        }
        if metadata.is_dir() {
            manifest.directories.push(relative.clone());
            collect_tree(layout, &entry.path(), segments, manifest, depth + 1)?;
        } else if metadata.is_file() {
            manifest
                .files
                .push(scan_file(&relative, &entry.path())?);
        }
        segments.pop();
    }
    Ok(())
}

fn scan_file(relative: &str, path: &Path) -> Result<ManifestFile, InstallError> {
    validate_relative_path(relative)?;
    let metadata = fs::metadata(path).map_err(|error| {
        InstallError::io(format!("failed to stat {}", path.display()), error)
    })?;
    Ok(ManifestFile {
        path: relative.to_owned(),
        hash: hash_file(path)?,
        size: metadata.len(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{
        INSTALL_MANIFEST_SCHEMA, InstallManifest, ManifestIssueKind, hash_bytes, hash_file,
    };
    use crate::layout::{ENGINE_RELATIVE, InstallLayout};
    use crate::version::Version;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    fn sample_install() -> (tempfile::TempDir, InstallLayout) {
        let temp = tempfile::tempdir().unwrap();
        let layout = InstallLayout::for_root(temp.path().join("NinoCut"));
        fs::create_dir_all(layout.bin_dir()).unwrap();
        fs::create_dir_all(layout.version_dir(&version("0.1.0")).join("fonts")).unwrap();
        fs::create_dir_all(layout.config_dir()).unwrap();
        fs::write(layout.engine_path(), b"engine").unwrap();
        fs::write(
            layout.version_dir(&version("0.1.0")).join("fonts").join("a.ttf"),
            b"font",
        )
        .unwrap();
        fs::write(
            layout.current_pointer_path(),
            b"{\"schema\":\"ninocut.current/v1\"}\n",
        )
        .unwrap();
        (temp, layout)
    }

    #[test]
    fn hashes_are_blake3_hex() {
        let hash = hash_bytes(b"abc");
        assert_eq!(
            hash,
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert_eq!(hash.len(), 64);
    }

    #[test]
    fn scans_managed_files_and_directories() {
        let (_temp, layout) = sample_install();
        let manifest = InstallManifest::scan(&layout, &version("0.1.0")).unwrap();
        manifest.validate(&layout).unwrap();
        assert_eq!(manifest.schema, INSTALL_MANIFEST_SCHEMA);
        assert_eq!(manifest.product, "NinoCut");
        assert_eq!(manifest.engine_binary, ENGINE_RELATIVE);
        assert_eq!(manifest.updater_binary, None);
        assert!(manifest.files.iter().any(|file| file.path == ENGINE_RELATIVE));
        assert!(manifest.files.iter().any(|file| file.path == "current.json"));
        assert!(
            manifest
                .directories
                .contains(&"app/0.1.0/fonts".to_owned())
        );
        assert!(manifest.directories.contains(&"config".to_owned()));
        assert_eq!(
            manifest
                .files
                .iter()
                .find(|file| file.path == "app/0.1.0/fonts/a.ttf")
                .unwrap()
                .hash,
            hash_bytes(b"font")
        );
        assert_eq!(
            manifest
                .files
                .iter()
                .find(|file| file.path == ENGINE_RELATIVE)
                .unwrap()
                .hash,
            hash_file(&layout.engine_path()).unwrap()
        );
    }

    #[test]
    fn writes_and_reads_atomically() {
        let (_temp, layout) = sample_install();
        let manifest = InstallManifest::scan(&layout, &version("0.1.0")).unwrap();
        manifest.write_atomic(&layout).unwrap();
        let read = InstallManifest::read_layout(&layout).unwrap();
        assert_eq!(read, manifest);
        let leftovers: Vec<_> = fs::read_dir(layout.root())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("install-manifest.json.tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn verification_reports_missing_and_modified_files() {
        let (_temp, layout) = sample_install();
        let manifest = InstallManifest::scan(&layout, &version("0.1.0")).unwrap();
        assert!(manifest.verify(&layout).unwrap().is_ok());

        fs::write(
            layout.version_dir(&version("0.1.0")).join("fonts").join("a.ttf"),
            b"changed",
        )
        .unwrap();
        fs::remove_file(layout.engine_path()).unwrap();

        let report = manifest.verify(&layout).unwrap();
        assert_eq!(report.checked, manifest.files.len());
        assert_eq!(report.issues.len(), 2);
        let engine = report
            .issues
            .iter()
            .find(|issue| issue.path == ENGINE_RELATIVE)
            .unwrap();
        assert_eq!(engine.kind, ManifestIssueKind::Missing);
        let font = report
            .issues
            .iter()
            .find(|issue| issue.path == "app/0.1.0/fonts/a.ttf")
            .unwrap();
        assert_eq!(font.kind, ManifestIssueKind::SizeMismatch);
    }

    #[test]
    fn rejects_traversal_duplicates_and_foreign_roots() {
        let (_temp, layout) = sample_install();
        let mut manifest = InstallManifest::scan(&layout, &version("0.1.0")).unwrap();

        let mut traversal = manifest.clone();
        traversal.files[0].path = "../outside".to_owned();
        assert!(traversal.validate(&layout).is_err());

        let mut duplicate = manifest.clone();
        duplicate.files.push(duplicate.files[0].clone());
        assert!(duplicate.validate(&layout).is_err());

        let other = InstallLayout::for_root(Path::new(r"C:\Somewhere\Else"));
        assert!(manifest.validate(&other).is_err());

        let mut bad_hash = manifest.clone();
        bad_hash.files[0].hash = "not-a-hash".to_owned();
        assert!(bad_hash.validate(&layout).is_err());

        manifest.files.retain(|file| file.path != ENGINE_RELATIVE);
        assert!(manifest.validate(&layout).is_err());
    }
}