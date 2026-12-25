//! Bounded, atomic, and containment-checked filesystem helpers shared by the
//! registry and marketplace.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Creates a unique temporary path next to `path`.
pub(crate) fn sibling_temp_path(path: &Path, tag: &str) -> io::Result<PathBuf> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{}` is not a file path", path.display()),
        )
    })?;
    let unique = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let mut temporary = OsString::from(".");
    temporary.push(file_name);
    temporary.push(format!(".{tag}-{}-{unique}.tmp", std::process::id()));
    Ok(path.with_file_name(temporary))
}

/// Returns true for symbolic links, Windows junctions, and other Windows
/// reparse-point directory/file entries.
pub(crate) fn is_link_or_reparse(metadata: &fs::Metadata) -> bool {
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

fn unsafe_path_error(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn reject_link(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if is_link_or_reparse(metadata) {
        return Err(unsafe_path_error(format!(
            "refusing symbolic link, junction, or reparse point `{}`",
            path.display()
        )));
    }
    Ok(())
}

fn validate_root_metadata(root: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    reject_link(root, metadata)?;
    if !metadata.is_dir() {
        return Err(io::Error::other(format!(
            "plugin registry root `{}` is not a directory",
            root.display()
        )));
    }
    Ok(())
}

fn canonical_root_existing(root: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(root)?;
    validate_root_metadata(root, &metadata)?;
    fs::canonicalize(root)
}

/// Validates or creates a registry root directory without accepting a
/// symbolic link, junction, or reparse point as the root itself.
pub(crate) fn ensure_root_dir(root: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(root) {
        Ok(metadata) => validate_root_metadata(root, &metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(root)?;
            let metadata = fs::symlink_metadata(root)?;
            validate_root_metadata(root, &metadata)?;
        }
        Err(error) => return Err(error),
    }
    fs::canonicalize(root)
}

/// Opens an existing registry root directory without creating it.
pub(crate) fn open_root_dir(root: &Path) -> io::Result<Option<PathBuf>> {
    match fs::symlink_metadata(root) {
        Ok(metadata) => {
            validate_root_metadata(root, &metadata)?;
            Ok(Some(fs::canonicalize(root)?))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn contained_relative<'a>(root: &Path, path: &'a Path) -> io::Result<&'a Path> {
    let relative = path.strip_prefix(root).map_err(|_| {
        unsafe_path_error(format!(
            "path `{}` is outside registry root `{}`",
            path.display(),
            root.display()
        ))
    })?;
    for component in relative.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(unsafe_path_error(format!(
                "path `{}` contains an unsafe component",
                path.display()
            )));
        }
    }
    Ok(relative)
}

fn verify_canonical_containment(canonical_root: &Path, path: &Path) -> io::Result<()> {
    let canonical = fs::canonicalize(path)?;
    if !canonical.starts_with(canonical_root) {
        return Err(unsafe_path_error(format!(
            "path `{}` resolves outside registry root",
            path.display()
        )));
    }
    Ok(())
}

/// Returns an existing contained directory, or `None` when the root or a path
/// component does not exist. Linked/reparse components are rejected.
pub(crate) fn existing_contained_dir(root: &Path, path: &Path) -> io::Result<Option<PathBuf>> {
    let Some(canonical_root) = open_root_dir(root)? else {
        return Ok(None);
    };
    let relative = contained_relative(root, path)?;
    if relative.as_os_str().is_empty() {
        verify_canonical_containment(&canonical_root, path)?;
        return Ok(Some(path.to_path_buf()));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(unsafe_path_error(format!(
                "path `{}` contains an unsafe component",
                path.display()
            )));
        };
        current.push(name);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        reject_link(&current, &metadata)?;
        if !metadata.is_dir() {
            return Err(io::Error::other(format!(
                "`{}` is not a directory",
                current.display()
            )));
        }
    }
    verify_canonical_containment(&canonical_root, &current)?;
    Ok(Some(current))
}

/// Validates or creates a contained directory one component at a time,
/// rejecting symbolic links, junctions, reparse points, and non-directory
/// components before creating anything below them.
pub(crate) fn ensure_contained_dir(root: &Path, path: &Path) -> io::Result<()> {
    let canonical_root = canonical_root_existing(root)?;
    let relative = contained_relative(root, path)?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(unsafe_path_error(format!(
                "path `{}` contains an unsafe component",
                path.display()
            )));
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                reject_link(&current, &metadata)?;
                if !metadata.is_dir() {
                    return Err(io::Error::other(format!(
                        "`{}` is not a directory",
                        current.display()
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let metadata = fs::symlink_metadata(&current)?;
                    reject_link(&current, &metadata)?;
                    if !metadata.is_dir() {
                        return Err(io::Error::other(format!(
                            "`{}` is not a directory",
                            current.display()
                        )));
                    }
                }
                Err(error) => return Err(error),
            },
            Err(error) => return Err(error),
        }
    }
    verify_canonical_containment(&canonical_root, path)?;
    Ok(())
}

/// Validates an existing path below `root` by checking every component for
/// symbolic links/junctions/reparse points and verifying canonical containment.
pub(crate) fn validate_contained_existing(root: &Path, path: &Path) -> io::Result<fs::Metadata> {
    let canonical_root = canonical_root_existing(root)?;
    let relative = contained_relative(root, path)?;
    if relative.as_os_str().is_empty() {
        return Err(unsafe_path_error("expected a path below registry root"));
    }
    let mut current = root.to_path_buf();
    let mut components = relative.components().peekable();
    let mut metadata = None;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(unsafe_path_error(format!(
                "path `{}` contains an unsafe component",
                path.display()
            )));
        };
        current.push(name);
        let current_metadata = fs::symlink_metadata(&current)?;
        reject_link(&current, &current_metadata)?;
        if components.peek().is_some() {
            if !current_metadata.is_dir() {
                return Err(io::Error::other(format!(
                    "`{}` is not a directory",
                    current.display()
                )));
            }
        } else {
            metadata = Some(current_metadata);
        }
    }
    verify_canonical_containment(&canonical_root, &current)?;
    metadata.ok_or_else(|| unsafe_path_error("expected a path below registry root"))
}

fn validate_regular_file_metadata(
    path: &Path,
    metadata: &fs::Metadata,
    max_bytes: u64,
) -> io::Result<()> {
    if is_link_or_reparse(metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing symlink, junction, or reparse point `{}`", path.display()),
        ));
    }
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    if metadata.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "`{}` is {} bytes, above the {max_bytes} byte limit",
                path.display(),
                metadata.len()
            ),
        ));
    }
    Ok(())
}

/// Validates regular, non-symlink file metadata against a strict byte cap
/// without opening or reading the file.
pub(crate) fn regular_file_metadata_bounded(
    path: &Path,
    max_bytes: u64,
) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    validate_regular_file_metadata(path, &metadata, max_bytes)?;
    Ok(metadata)
}

/// Validates contained regular file metadata without opening the file.
pub(crate) fn regular_contained_file_metadata_bounded(
    root: &Path,
    path: &Path,
    max_bytes: u64,
) -> io::Result<fs::Metadata> {
    contained_file_metadata_bounded(root, path, max_bytes)
}

fn contained_file_metadata_bounded(
    root: &Path,
    path: &Path,
    max_bytes: u64,
) -> io::Result<fs::Metadata> {
    let canonical_root = canonical_root_existing(root)?;
    let relative = contained_relative(root, path)?;
    if relative.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    let mut current = root.to_path_buf();
    let mut components = relative.components().peekable();
    let mut metadata = None;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(unsafe_path_error(format!(
                "path `{}` contains an unsafe component",
                path.display()
            )));
        };
        current.push(name);
        let current_metadata = fs::symlink_metadata(&current)?;
        reject_link(&current, &current_metadata)?;
        if components.peek().is_some() {
            if !current_metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("`{}` parent is not a directory", current.display()),
                ));
            }
        } else {
            metadata = Some(current_metadata);
        }
    }
    let metadata = metadata.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{}` is not a regular file", path.display()),
        )
    })?;
    validate_regular_file_metadata(&current, &metadata, max_bytes)?;
    verify_canonical_containment(&canonical_root, &current)?;
    Ok(metadata)
}

fn read_bounded_from_path(
    path: &Path,
    metadata: &fs::Metadata,
    max_bytes: u64,
) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
    let mut reader = file.take(max_bytes.saturating_add(1));
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("`{}` exceeds the {max_bytes} byte limit", path.display()),
        ));
    }
    Ok(bytes)
}

/// Reads a regular, non-symlink file with a strict byte cap.
pub(crate) fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let metadata = regular_file_metadata_bounded(path, max_bytes)?;
    read_bounded_from_path(path, &metadata, max_bytes)
}

/// Reads a contained regular file with a strict byte cap, rejecting linked or
/// reparse-point components from `root` through the final path.
pub(crate) fn read_contained_file_bounded(
    root: &Path,
    path: &Path,
    max_bytes: u64,
) -> io::Result<Vec<u8>> {
    let metadata = contained_file_metadata_bounded(root, path, max_bytes)?;
    read_bounded_from_path(path, &metadata, max_bytes)
}

fn create_temp_file(path: &Path, tag: &str) -> io::Result<(File, PathBuf)> {
    for _ in 0..64 {
        let temporary = sibling_temp_path(path, tag)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((file, temporary)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(format!(
        "cannot allocate a unique temporary file for `{}`",
        path.display()
    )))
}

fn write_atomic_existing_parent(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (mut file, temporary) = create_temp_file(path, "write")?;
    let write = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(error) = write {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn reject_existing_target_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            reject_link(path, &metadata)?;
            if !metadata.is_file() {
                return Err(io::Error::other(format!(
                    "`{}` is not a regular file",
                    path.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Writes bytes to a sibling temporary file created exclusively, flushes it,
/// and renames it over the target so a crash leaves either the old or the new
/// file in place.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    reject_existing_target_link(path)?;
    write_atomic_existing_parent(path, bytes)
}

/// Writes bytes atomically to a contained path below `root`, creating missing
/// parent directories one component at a time and rejecting linked components
/// and linked targets.
pub(crate) fn write_atomic_contained(root: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let canonical_root = canonical_root_existing(root)?;
    let relative = contained_relative(root, path)?;
    if relative.as_os_str().is_empty() {
        return Err(unsafe_path_error("cannot write registry root as a file"));
    }
    let parent = path.parent().ok_or_else(|| {
        unsafe_path_error(format!("`{}` has no parent directory", path.display()))
    })?;
    ensure_contained_dir(root, parent)?;
    let canonical_parent = fs::canonicalize(parent)?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(unsafe_path_error(format!(
            "path `{}` resolves outside registry root",
            path.display()
        )));
    }
    reject_existing_target_link(path)?;
    write_atomic_existing_parent(path, bytes)
}

/// Renames one contained path to another, rejecting linked/reparse source or
/// target components and requiring the destination to be absent.
pub(crate) fn rename_contained(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let canonical_root = canonical_root_existing(root)?;
    let from_relative = contained_relative(root, from)?;
    let to_relative = contained_relative(root, to)?;
    if from_relative.as_os_str().is_empty() || to_relative.as_os_str().is_empty() {
        return Err(unsafe_path_error("cannot rename registry root"));
    }
    let _ = validate_contained_existing(root, from)?;
    let to_parent = to.parent().ok_or_else(|| {
        unsafe_path_error(format!("`{}` has no parent directory", to.display()))
    })?;
    if existing_contained_dir(root, to_parent)?.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("`{}` does not exist", to_parent.display()),
        ));
    }
    let canonical_parent = fs::canonicalize(to_parent)?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(unsafe_path_error(format!(
            "path `{}` resolves outside registry root",
            to.display()
        )));
    }
    match fs::symlink_metadata(to) {
        Ok(metadata) => {
            reject_link(to, &metadata)?;
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("`{}` already exists", to.display()),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(from, to)
}

fn validate_removable_entry(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    reject_link(path, metadata)?;
    if metadata.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let child = entry.path();
            let child_metadata = fs::symlink_metadata(&child)?;
            validate_removable_entry(&child, &child_metadata)?;
        }
        Ok(())
    } else if metadata.is_file() {
        Ok(())
    } else {
        Err(unsafe_path_error(format!(
            "refusing special filesystem entry `{}`",
            path.display()
        )))
    }
}

fn remove_tree_entry(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let child = entry.path();
            let child_metadata = fs::symlink_metadata(&child)?;
            remove_tree_entry(&child, &child_metadata)?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// Recursively removes a contained directory tree without ever following
/// symbolic links, junctions, or reparse points. The whole tree is validated
/// before anything is deleted so a rejected link leaves the tree intact.
pub(crate) fn remove_tree_contained(root: &Path, path: &Path) -> io::Result<()> {
    let relative = contained_relative(root, path)?;
    if relative.as_os_str().is_empty() {
        return Err(unsafe_path_error("refusing to remove registry root"));
    }
    let metadata = validate_contained_existing(root, path)?;
    validate_removable_entry(path, &metadata)?;
    remove_tree_entry(path, &metadata)
}
