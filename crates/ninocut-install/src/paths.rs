//! Path validation, containment, and safe filesystem operations shared by
//! install, update, and uninstall.
//!
//! Every path written by the installer is relative, uses forward slashes, and
//! is checked against the installation root before any filesystem operation.
//! Manifests are untrusted input: a manifest that points outside its root is
//! rejected before a single file is deleted. Before creating, writing,
//! deleting, or renaming anything below the root, existing components are
//! inspected with `symlink_metadata` and symlink, junction, or other reparse
//! point components are rejected; roots and parents are canonicalized and
//! containment is verified again after resolution.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::InstallError;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Result of copying one file into the installation root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCopy {
    /// The file was written or replaced.
    Copied,
    /// The destination already had identical content.
    Unchanged,
}

/// Reject a filesystem root, relative paths, and paths containing dot segments.
pub fn validate_install_root(root: &Path) -> Result<(), InstallError> {
    if root.as_os_str().is_empty() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "installation root is empty",
        ));
    }
    if !root.is_absolute() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "installation root must be absolute",
        ));
    }
    if root.parent().is_none() {
        return Err(InstallError::UnsupportedLocation {
            path: root.to_string_lossy().into_owned(),
        });
    }
    for component in root.components() {
        match component {
            Component::CurDir | Component::ParentDir => {
                return Err(InstallError::invalid_path(
                    root.to_string_lossy(),
                    "installation root must not contain dot segments",
                ));
            }
            Component::Normal(name) => {
                if name.is_empty() {
                    return Err(InstallError::invalid_path(
                        root.to_string_lossy(),
                        "installation root contains an empty component",
                    ));
                }
            }
            Component::Prefix(_) | Component::RootDir => {}
        }
    }
    Ok(())
}

/// Validate a manifest-relative path and return its platform representation.
///
/// Only forward slashes are accepted so that a manifest written on one
/// platform cannot silently escape the root on another.
pub fn validate_relative_path(relative: &str) -> Result<PathBuf, InstallError> {
    if relative.is_empty() {
        return Err(InstallError::invalid_path(relative, "empty relative path"));
    }
    if relative.starts_with('/') || relative.starts_with('\\') {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    if relative.contains('\\') || relative.contains(':') {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    let mut path = PathBuf::new();
    for segment in relative.split('/') {
        if segment.is_empty() {
            return Err(InstallError::invalid_path(
                relative,
                "relative path contains an empty segment",
            ));
        }
        if segment == "." || segment == ".." {
            return Err(InstallError::Traversal {
                path: relative.to_owned(),
            });
        }
        if segment.chars().any(char::is_control) {
            return Err(InstallError::invalid_path(
                relative,
                "relative path contains a control character",
            ));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(InstallError::invalid_path(
                relative,
                "path segments must not end with a dot or space",
            ));
        }
        if is_reserved_name(segment) {
            return Err(InstallError::invalid_path(
                relative,
                "relative path uses a reserved Windows device name",
            ));
        }
        path.push(segment);
    }
    Ok(path)
}

fn is_reserved_name(segment: &str) -> bool {
    let stem = segment
        .split_once('.')
        .map_or(segment, |(stem, _extension)| stem);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Resolve a validated relative path beneath `root`.
pub fn resolve_under(root: &Path, relative: &str) -> Result<PathBuf, InstallError> {
    let suffix = validate_relative_path(relative)?;
    let resolved = root.join(&suffix);
    if !is_within(root, &resolved) {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    Ok(resolved)
}

fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let trimmed = text.trim_end_matches('\\');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// Compare two paths using the platform's case rules and both separators.
#[must_use]
pub fn paths_equal(left: &Path, right: &Path) -> bool {
    normalized(left) == normalized(right)
}

/// Whether `path` is `root` or lives beneath it.
#[must_use]
pub fn is_within(root: &Path, path: &Path) -> bool {
    let root = normalized(root);
    let path = normalized(path);
    if root.is_empty() {
        return false;
    }
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// Whether metadata describes a symlink, junction, or any other reparse point.
#[must_use]
pub fn metadata_is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn is_filesystem_root(path: &Path) -> bool {
    if path.parent().is_none() {
        return true;
    }
    !path
        .components()
        .any(|component| matches!(component, Component::Normal(_)))
}

fn link_error(path: &Path, reason: &str) -> InstallError {
    InstallError::invalid_path(path.to_string_lossy(), reason)
}

/// Require an existing installation root that is a real directory, not a
/// symlink, junction, reparse point, or filesystem root. Returns the
/// canonical root path.
pub fn open_root(root: &Path) -> Result<PathBuf, InstallError> {
    validate_install_root(root)?;
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(InstallError::NotFound {
                what: format!("installation root {}", root.display()),
            });
        }
        Err(error) => {
            return Err(InstallError::io(
                format!("failed to inspect {}", root.display()),
                error,
            ));
        }
    };
    if metadata_is_link_or_reparse(&metadata) {
        return Err(link_error(
            root,
            "installation root is a symlink, junction, or reparse point",
        ));
    }
    if !metadata.is_dir() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "installation root exists and is not a directory",
        ));
    }
    let canonical = fs::canonicalize(root).map_err(|error| {
        InstallError::io(format!("failed to resolve {}", root.display()), error)
    })?;
    if is_filesystem_root(&canonical) {
        return Err(InstallError::UnsupportedLocation {
            path: root.to_string_lossy().into_owned(),
        });
    }
    Ok(canonical)
}

/// Safely ensure the installation root exists as a real directory and return
/// its canonical path.
///
/// Existing ancestors may resolve through ordinary directories, but the root
/// itself and any component created here must be real directories. A root
/// that already exists as a symlink, junction, or reparse point is rejected.
pub fn ensure_root_directory(root: &Path) -> Result<PathBuf, InstallError> {
    validate_install_root(root)?;
    match fs::symlink_metadata(root) {
        Ok(metadata) => {
            if metadata_is_link_or_reparse(&metadata) {
                return Err(link_error(
                    root,
                    "installation root is a symlink, junction, or reparse point",
                ));
            }
            if !metadata.is_dir() {
                return Err(InstallError::invalid_path(
                    root.to_string_lossy(),
                    "installation root exists and is not a directory",
                ));
            }
            let canonical = fs::canonicalize(root).map_err(|error| {
                InstallError::io(format!("failed to resolve {}", root.display()), error)
            })?;
            if is_filesystem_root(&canonical) {
                return Err(InstallError::UnsupportedLocation {
                    path: root.to_string_lossy().into_owned(),
                });
            }
            Ok(canonical)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut ancestor = root.to_path_buf();
            let mut missing: Vec<std::ffi::OsString> = Vec::new();
            loop {
                match fs::symlink_metadata(&ancestor) {
                    Ok(_) => break,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        let name = ancestor
                            .file_name()
                            .map(std::ffi::OsStr::to_os_string)
                            .ok_or_else(|| {
                                InstallError::invalid_path(
                                    root.to_string_lossy(),
                                    "installation root has no existing ancestor",
                                )
                            })?;
                        missing.push(name);
                        if !ancestor.pop() {
                            return Err(InstallError::invalid_path(
                                root.to_string_lossy(),
                                "installation root has no existing ancestor",
                            ));
                        }
                    }
                    Err(error) => {
                        return Err(InstallError::io(
                            format!("failed to inspect {}", ancestor.display()),
                            error,
                        ));
                    }
                }
            }
            let mut current = fs::canonicalize(&ancestor).map_err(|error| {
                InstallError::io(format!("failed to resolve {}", ancestor.display()), error)
            })?;
            let ancestor_metadata = fs::metadata(&current).map_err(|error| {
                InstallError::io(format!("failed to inspect {}", current.display()), error)
            })?;
            if !ancestor_metadata.is_dir() {
                return Err(InstallError::invalid_path(
                    current.to_string_lossy(),
                    "installation root ancestor is not a directory",
                ));
            }
            for name in missing.into_iter().rev() {
                current.push(&name);
                loop {
                    match fs::symlink_metadata(&current) {
                        Ok(metadata) => {
                            if metadata_is_link_or_reparse(&metadata) {
                                return Err(link_error(
                                    &current,
                                    "installation root path contains a symlink, junction, or reparse point",
                                ));
                            }
                            if !metadata.is_dir() {
                                return Err(InstallError::invalid_path(
                                    current.to_string_lossy(),
                                    "installation root path component is not a directory",
                                ));
                            }
                            break;
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            match fs::create_dir(&current) {
                                Ok(()) => break,
                                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                                    continue;
                                }
                                Err(error) => {
                                    return Err(InstallError::io(
                                        format!("failed to create {}", current.display()),
                                        error,
                                    ));
                                }
                            }
                        }
                        Err(error) => {
                            return Err(InstallError::io(
                                format!("failed to inspect {}", current.display()),
                                error,
                            ));
                        }
                    }
                }
            }
            let canonical = fs::canonicalize(&current).map_err(|error| {
                InstallError::io(format!("failed to resolve {}", root.display()), error)
            })?;
            if is_filesystem_root(&canonical) {
                return Err(InstallError::UnsupportedLocation {
                    path: root.to_string_lossy().into_owned(),
                });
            }
            Ok(canonical)
        }
        Err(error) => Err(InstallError::io(
            format!("failed to inspect {}", root.display()),
            error,
        )),
    }
}

fn relative_parts(root: &Path, path: &Path) -> Result<Vec<String>, InstallError> {
    let relative = path.strip_prefix(root).map_err(|_| InstallError::Traversal {
        path: path.to_string_lossy().into_owned(),
    })?;
    if relative.as_os_str().is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => {
                let text = name.to_str().ok_or_else(|| {
                    InstallError::invalid_path(
                        path.to_string_lossy(),
                        "path component is not valid UTF-8",
                    )
                })?;
                parts.push(text.to_owned());
            }
            _ => {
                return Err(InstallError::Traversal {
                    path: path.to_string_lossy().into_owned(),
                });
            }
        }
    }
    let joined = parts.join("/");
    validate_relative_path(&joined)?;
    Ok(parts)
}

fn ensure_relative_dir(canonical_root: &Path, parts: &[String]) -> Result<PathBuf, InstallError> {
    let mut current = canonical_root.to_path_buf();
    for part in parts {
        current.push(part);
        loop {
            match fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata_is_link_or_reparse(&metadata) {
                        return Err(link_error(
                            &current,
                            "destination path contains a symlink, junction, or reparse point",
                        ));
                    }
                    if !metadata.is_dir() {
                        return Err(InstallError::invalid_path(
                            current.to_string_lossy(),
                            "destination path component is not a directory",
                        ));
                    }
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match fs::create_dir(&current) {
                        Ok(()) => break,
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                        Err(error) => {
                            return Err(InstallError::io(
                                format!("failed to create {}", current.display()),
                                error,
                            ));
                        }
                    }
                }
                Err(error) => {
                    return Err(InstallError::io(
                        format!("failed to inspect {}", current.display()),
                        error,
                    ));
                }
            }
        }
    }
    let canonical = fs::canonicalize(&current).map_err(|error| {
        InstallError::io(format!("failed to resolve {}", current.display()), error)
    })?;
    if !is_within(canonical_root, &canonical) {
        return Err(InstallError::Traversal {
            path: current.to_string_lossy().into_owned(),
        });
    }
    Ok(canonical)
}

/// Safely create `directory` (which must be `root` or lexically below it) and
/// every missing parent below the root, rejecting existing symlink, junction,
/// or reparse point components. Returns the canonical directory path.
pub fn ensure_directory_within(root: &Path, directory: &Path) -> Result<PathBuf, InstallError> {
    let canonical_root = ensure_root_directory(root)?;
    let parts = relative_parts(root, directory)?;
    ensure_relative_dir(&canonical_root, &parts)
}

fn check_relative_existing(
    canonical_root: &Path,
    parts: &[String],
) -> Result<Option<PathBuf>, InstallError> {
    if parts.is_empty() {
        return Ok(Some(canonical_root.to_path_buf()));
    }
    let mut current = canonical_root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata_is_link_or_reparse(&metadata) {
                    return Err(link_error(
                        &current,
                        "path contains a symlink, junction, or reparse point",
                    ));
                }
                if !metadata.is_dir() {
                    return Err(InstallError::invalid_path(
                        current.to_string_lossy(),
                        "path parent component is not a directory",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to inspect {}", current.display()),
                    error,
                ));
            }
        }
    }
    current.push(&parts[parts.len() - 1]);
    match fs::symlink_metadata(&current) {
        Ok(metadata) => {
            if metadata_is_link_or_reparse(&metadata) {
                return Err(link_error(
                    &current,
                    "path is a symlink, junction, or reparse point",
                ));
            }
            let canonical = fs::canonicalize(&current).map_err(|error| {
                InstallError::io(format!("failed to resolve {}", current.display()), error)
            })?;
            if !is_within(canonical_root, &canonical) {
                return Err(InstallError::Traversal {
                    path: current.to_string_lossy().into_owned(),
                });
            }
            Ok(Some(canonical))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallError::io(
            format!("failed to inspect {}", current.display()),
            error,
        )),
    }
}

/// Resolve an existing path below `root` without following symlinks, junctions,
/// or reparse points. Returns `None` when the path (or an ancestor) is
/// missing and a typed error when any existing component is a link, a reparse
/// point, or an invalid parent.
pub fn check_existing_within(root: &Path, path: &Path) -> Result<Option<PathBuf>, InstallError> {
    let canonical_root = open_root(root)?;
    let parts = relative_parts(root, path)?;
    check_relative_existing(&canonical_root, &parts)
}

fn check_destination_file(parent: &Path, name: &str) -> Result<PathBuf, InstallError> {
    let destination = parent.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            if metadata_is_link_or_reparse(&metadata) {
                return Err(link_error(
                    &destination,
                    "destination file is a symlink, junction, or reparse point",
                ));
            }
            if !metadata.is_file() {
                return Err(InstallError::invalid_path(
                    destination.to_string_lossy(),
                    "destination path is not a regular file",
                ));
            }
            Ok(destination)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(destination),
        Err(error) => Err(InstallError::io(
            format!("failed to inspect {}", destination.display()),
            error,
        )),
    }
}

fn unique_temp_name(name: &str, hidden: bool) -> String {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    if hidden {
        format!(".{name}.tmp-{}-{nanos}-{counter}", std::process::id())
    } else {
        format!("{name}.tmp-{}-{nanos}-{counter}", std::process::id())
    }
}

fn sync_parent(parent: &Path) {
    #[cfg(unix)]
    {
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
    }
}

fn write_temp_bytes(
    mut file: fs::File,
    temporary: &Path,
    destination: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(0))?;
    let mut readback = Vec::with_capacity(bytes.len());
    file.read_to_end(&mut readback)?;
    if readback != bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "temporary file readback did not match written bytes",
        ));
    }
    drop(file);
    fs::rename(temporary, destination)
}

fn write_temp_copy(
    source: &Path,
    source_hash: &str,
    permissions: fs::Permissions,
    mut temp_file: fs::File,
    temporary: &Path,
    destination: &Path,
) -> io::Result<()> {
    let mut source_file = fs::File::open(source)?;
    io::copy(&mut source_file, &mut temp_file)?;
    temp_file.sync_all()?;
    temp_file.seek(SeekFrom::Start(0))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = temp_file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if hasher.finalize().to_hex().to_string() != source_hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "temporary file readback did not match source content",
        ));
    }
    temp_file.set_permissions(permissions)?;
    drop(temp_file);
    fs::rename(temporary, destination)
}

fn hash_path(path: &Path) -> Result<String, InstallError> {
    let mut hasher = blake3::Hasher::new();
    let mut file = fs::File::open(path).map_err(|error| {
        InstallError::io(format!("failed to open {}", path.display()), error)
    })?;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            InstallError::io(format!("failed to read {}", path.display()), error)
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Write `bytes` atomically to `destination` below `root` using a unique
/// `create_new` temporary file in the validated destination parent, fsync,
/// readback verification, and rename. Existing destination links, junctions,
/// reparse points, or directories are rejected.
pub fn write_bytes_atomic_within(
    root: &Path,
    destination: &Path,
    bytes: &[u8],
) -> Result<(), InstallError> {
    let canonical_root = ensure_root_directory(root)?;
    let parts = relative_parts(root, destination)?;
    if parts.is_empty() {
        return Err(InstallError::invalid_path(
            destination.to_string_lossy(),
            "destination has no file name",
        ));
    }
    let parent = ensure_relative_dir(&canonical_root, &parts[..parts.len() - 1])?;
    let name = &parts[parts.len() - 1];
    let destination = check_destination_file(&parent, name)?;
    let mut last_error = None;
    for _ in 0..64 {
        let temporary = parent.join(unique_temp_name(name, false));
        let file = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to create {}", temporary.display()),
                    error,
                ));
            }
        };
        if let Err(error) = write_temp_bytes(file, &temporary, &destination, bytes) {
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
        sync_parent(&parent);
        return Ok(());
    }
    Err(InstallError::io(
        format!(
            "failed to create a unique temporary file for {}",
            destination.display()
        ),
        last_error.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a unique temporary file",
            )
        }),
    ))
}

/// Atomically copy `source` to `destination` below `root`.
///
/// The destination parent is created safely, existing destination links or
/// directories are rejected, an unchanged destination is left untouched, and
/// the content is written through a unique `create_new` temporary file that
/// is fsynced, readback-verified by hash, and renamed into place.
pub fn copy_file_atomic_within(
    root: &Path,
    source: &Path,
    destination: &Path,
) -> Result<FileCopy, InstallError> {
    let source_metadata = fs::symlink_metadata(source).map_err(|error| {
        InstallError::io(format!("failed to inspect {}", source.display()), error)
    })?;
    if metadata_is_link_or_reparse(&source_metadata) {
        return Err(link_error(
            source,
            "source file is a symlink, junction, or reparse point",
        ));
    }
    if !source_metadata.is_file() {
        return Err(InstallError::invalid_path(
            source.to_string_lossy(),
            "payload entry is not a regular file",
        ));
    }
    let canonical_root = ensure_root_directory(root)?;
    let parts = relative_parts(root, destination)?;
    if parts.is_empty() {
        return Err(InstallError::invalid_path(
            destination.to_string_lossy(),
            "destination has no file name",
        ));
    }
    let parent = ensure_relative_dir(&canonical_root, &parts[..parts.len() - 1])?;
    let name = &parts[parts.len() - 1];
    let destination = check_destination_file(&parent, name)?;
    let source_hash = hash_path(source)?;
    match fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            if metadata.is_file() && metadata.len() == source_metadata.len() {
                if hash_path(&destination)? == source_hash {
                    return Ok(FileCopy::Unchanged);
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(InstallError::io(
                format!("failed to inspect {}", destination.display()),
                error,
            ));
        }
    }
    let mut last_error = None;
    for _ in 0..64 {
        let temporary = parent.join(unique_temp_name(name, true));
        let temp_file = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => {
                return Err(InstallError::io(
                    format!("failed to create {}", temporary.display()),
                    error,
                ));
            }
        };
        let written = write_temp_copy(
            source,
            &source_hash,
            source_metadata.permissions(),
            temp_file,
            &temporary,
            &destination,
        );
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(InstallError::io(
                format!(
                    "failed to copy {} to {}",
                    source.display(),
                    destination.display()
                ),
                error,
            ));
        }
        sync_parent(&parent);
        return Ok(FileCopy::Copied);
    }
    Err(InstallError::io(
        format!(
            "failed to create a unique temporary file for {}",
            destination.display()
        ),
        last_error.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate a unique temporary file",
            )
        }),
    ))
}

/// Remove an existing regular file below `root`, rejecting linked ancestors,
/// linked files, and directories. Returns `false` when the file is missing.
pub fn remove_file_within(root: &Path, path: &Path) -> Result<bool, InstallError> {
    let canonical_root = open_root(root)?;
    let parts = relative_parts(root, path)?;
    if parts.is_empty() {
        return Err(InstallError::invalid_path(
            path.to_string_lossy(),
            "refusing to remove the installation root as a file",
        ));
    }
    let Some(existing) = check_relative_existing(&canonical_root, &parts)? else {
        return Ok(false);
    };
    let metadata = fs::symlink_metadata(&existing).map_err(|error| {
        InstallError::io(format!("failed to inspect {}", existing.display()), error)
    })?;
    if metadata_is_link_or_reparse(&metadata) {
        return Err(link_error(
            &existing,
            "refusing to remove a symlink, junction, or reparse point",
        ));
    }
    if !metadata.is_file() {
        return Err(InstallError::invalid_path(
            existing.to_string_lossy(),
            "refusing to remove a path that is not a regular file",
        ));
    }
    match fs::remove_file(&existing) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(InstallError::io(
            format!("failed to remove {}", existing.display()),
            error,
        )),
    }
}

/// Remove an existing real directory tree below `root`, rejecting linked
/// ancestors and symlink, junction, or reparse point targets. Returns `false`
/// when the directory is missing.
pub fn remove_dir_all_within(root: &Path, path: &Path) -> Result<bool, InstallError> {
    let canonical_root = open_root(root)?;
    let parts = relative_parts(root, path)?;
    if parts.is_empty() {
        return Err(InstallError::invalid_path(
            path.to_string_lossy(),
            "refusing to remove the installation root as a directory",
        ));
    }
    let Some(existing) = check_relative_existing(&canonical_root, &parts)? else {
        return Ok(false);
    };
    let metadata = fs::symlink_metadata(&existing).map_err(|error| {
        InstallError::io(format!("failed to inspect {}", existing.display()), error)
    })?;
    if metadata_is_link_or_reparse(&metadata) {
        return Err(link_error(
            &existing,
            "refusing to remove a symlink, junction, or reparse point",
        ));
    }
    if !metadata.is_dir() {
        return Err(InstallError::invalid_path(
            existing.to_string_lossy(),
            "refusing to remove a path that is not a directory",
        ));
    }
    match remove_directory_tree(&existing) {
        Ok(()) => Ok(true),
        Err(InstallError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn clear_readonly_and_remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let metadata = fs::symlink_metadata(path)?;
            if metadata.is_file() && metadata.permissions().readonly() {
                let mut permissions = metadata.permissions();
                permissions.set_readonly(false);
                fs::set_permissions(path, permissions)?;
                fs::remove_file(path)
            } else {
                Err(error)
            }
        }
        other => other,
    }
}

fn remove_directory_tree(directory: &Path) -> Result<(), InstallError> {
    let entries = fs::read_dir(directory).map_err(|error| {
        InstallError::io(format!("failed to read {}", directory.display()), error)
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            InstallError::io(format!("failed to read {}", directory.display()), error)
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            InstallError::io(format!("failed to inspect {}", path.display()), error)
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(link_error(
                &path,
                "refusing to delete a symlink, junction, or reparse point inside a directory tree",
            ));
        }
        if metadata.is_dir() {
            remove_directory_tree(&path)?;
            fs::remove_dir(&path).map_err(|error| {
                InstallError::io(format!("failed to remove {}", path.display()), error)
            })?;
        } else if metadata.is_file() {
            clear_readonly_and_remove_file(&path).map_err(|error| {
                InstallError::io(format!("failed to remove {}", path.display()), error)
            })?;
        } else {
            return Err(InstallError::invalid_path(
                path.to_string_lossy(),
                "refusing to delete a path that is not a regular file or directory",
            ));
        }
    }
    fs::remove_dir(directory).map_err(|error| {
        InstallError::io(format!("failed to remove {}", directory.display()), error)
    })
}

/// Rename `from` to `to` within `root`, verifying both paths stay inside the
/// root, rejecting linked components, requiring a real existing source, and
/// refusing to overwrite an existing destination.
pub fn rename_within(root: &Path, from: &Path, to: &Path) -> Result<(), InstallError> {
    let canonical_root = open_root(root)?;
    let from_parts = relative_parts(root, from)?;
    let to_parts = relative_parts(root, to)?;
    if from_parts.is_empty() || to_parts.is_empty() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "rename source and destination must name entries below the installation root",
        ));
    }
    let source = check_relative_existing(&canonical_root, &from_parts)?.ok_or_else(|| {
        InstallError::NotFound {
            what: format!("rename source {}", from.display()),
        }
    })?;
    let destination_parent = ensure_relative_dir(&canonical_root, &to_parts[..to_parts.len() - 1])?;
    let to_name = &to_parts[to_parts.len() - 1];
    let destination = destination_parent.join(to_name);
    match fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            if metadata_is_link_or_reparse(&metadata) {
                return Err(link_error(
                    &destination,
                    "rename destination is a symlink, junction, or reparse point",
                ));
            }
            return Err(InstallError::InvalidState {
                message: format!(
                    "refusing to overwrite existing path {}",
                    destination.display()
                ),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(InstallError::io(
                format!("failed to inspect {}", destination.display()),
                error,
            ));
        }
    }
    fs::rename(&source, &destination).map_err(|error| {
        InstallError::io(
            format!(
                "failed to move {} to {}",
                source.display(),
                destination.display()
            ),
            error,
        )
    })?;
    sync_parent(&destination_parent);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{paths_equal, resolve_under, validate_install_root, validate_relative_path};

    #[test]
    fn accepts_normal_relative_paths() {
        assert_eq!(
            validate_relative_path("app/0.1.0/fonts/Inter.ttf").unwrap(),
            Path::new("app").join("0.1.0").join("fonts").join("Inter.ttf")
        );
        assert!(validate_relative_path("bin/ninocut.exe").is_ok());
        assert!(validate_relative_path("current.json").is_ok());
    }

    #[test]
    fn rejects_traversal_and_ambiguous_separators() {
        for path in [
            "",
            "/absolute",
            "\\\\server\\share",
            "app/../../evil",
            "app\\evil",
            "C:evil",
            "app//file",
            "./file",
            "app/.",
        ] {
            assert!(validate_relative_path(path).is_err(), "{path:?} should be rejected");
        }
    }

    #[test]
    fn rejects_reserved_windows_names() {
        for path in ["CON", "app/NUL.txt", "bin/com1.dll", "lpt9"] {
            assert!(validate_relative_path(path).is_err(), "{path:?} should be rejected");
        }
        assert!(validate_relative_path("app/console.txt").is_ok());
    }

    #[test]
    fn resolves_only_inside_the_root() {
        let root = std::env::temp_dir().join("ninocut-path-test");
        assert_eq!(
            resolve_under(&root, "bin/ninocut.exe").unwrap(),
            root.join("bin").join("ninocut.exe")
        );
        assert!(resolve_under(&root, "../outside").is_err());
    }

    #[test]
    fn rejects_filesystem_roots() {
        let root = std::env::temp_dir();
        assert!(validate_install_root(&root).is_ok());

        let windows_root = Path::new("C:\\");
        if cfg!(windows) {
            assert!(validate_install_root(windows_root).is_err());
        }
        assert!(validate_install_root(Path::new("relative")).is_err());
        assert!(validate_install_root(Path::new("C:\\a\\..\\b")).is_err());
    }

    #[test]
    fn path_comparison_is_platform_aware() {
        assert!(paths_equal(
            Path::new("C:\\Users\\Test\\NinoCut"),
            Path::new("C:\\Users\\Test\\NinoCut")
        ));
        if cfg!(windows) {
            assert!(paths_equal(
                Path::new("C:\\Users\\Test\\NinoCut"),
                Path::new("c:\\users\\test\\ninocut")
            ));
        }
    }
}
