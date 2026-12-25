//! Bounded, atomic filesystem helpers shared by the registry and marketplace.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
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

/// Writes bytes to a sibling temporary file, flushes it, and renames it over
/// the target so a crash leaves either the old or the new file in place.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let temporary = sibling_temp_path(path, "write")?;
    let write = (|| -> io::Result<()> {
        let mut file = File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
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

/// Validates regular, non-symlink file metadata against a strict byte cap
/// without opening or reading the file.
pub(crate) fn regular_file_metadata_bounded(
    path: &Path,
    max_bytes: u64,
) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing symlink `{}`", path.display()),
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
    Ok(metadata)
}

/// Reads a regular, non-symlink file with a strict byte cap.
pub(crate) fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let metadata = regular_file_metadata_bounded(path, max_bytes)?;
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
