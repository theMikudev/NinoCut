//! Folder-owned sessions, strict active-session lookup, and watcher client
//! (ADR 0016, superseding ADR 0011).
//!
//! Durable session/project state lives inside the session folder under
//! `<folder>/.ninocut/`. The global sessions directory is only a tiny
//! discovery index mapping live session id to folder for `session list/show`.
//! There is intentionally no legacy single-project fallback and no implicit
//! "current" session.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use ninocut_core::{default_install_root, ErrorCode, ErrorInfo};
use ninocut_engine::Project;
use ninocut_resource::AdaptiveConfig;

/// Schema identifier of one live session projection.
pub const SESSION_SCHEMA: &str = "ninocut.session/v3";
/// Schema of durable folder state in `<folder>/.ninocut/state.json`.
pub const SESSION_STATE_SCHEMA: &str = "ninocut.session.state/v1";
/// Schema of the watcher endpoint file in `<folder>/.ninocut/watcher.json`.
pub const WATCHER_SCHEMA: &str = "ninocut.session.watcher/v1";
/// Hidden directory inside a session project folder.
pub const SESSION_DIR: &str = ".ninocut";
/// Overrides the global discovery index directory.
pub const SESSIONS_DIR_ENV: &str = "NINOCUT_SESSIONS_DIR";
/// Maximum accepted session id length.
pub const MAX_ID_LEN: usize = 64;
/// Watcher periodic save cadence.
pub const WATCHER_INTERVAL_SECONDS: u64 = 3;
/// Environment variable carrying the watcher token to the hidden child process.
pub const WATCHER_TOKEN_ENV: &str = "NINOCUT_WATCHER_TOKEN";
/// Maximum accepted newline-delimited watcher request size in bytes.
pub const WATCHER_MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Total time budget for reading one newline-delimited watcher request.
pub(crate) const WATCHER_REQUEST_TIMEOUT: Duration = Duration::from_secs(1);

const ACTIVE_FILE: &str = "active.json";
const STATE_FILE: &str = "state.json";
const WATCHER_FILE: &str = "watcher.json";
const SNAPSHOTS_DIR: &str = "snapshots";
const SNAPSHOT_FILE: &str = "project.json";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Durable folder state persisted inside `<folder>/.ninocut/state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FolderState {
    pub schema: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    /// Relative path of the currently open project, if any.
    #[serde(default)]
    pub project: Option<String>,
    /// Relative path of the folder's one known project file (kept after close).
    #[serde(default)]
    pub project_file: Option<String>,
    #[serde(default)]
    pub updated_unix: u64,
    #[serde(default)]
    pub last_saved_unix: u64,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub project_hash: Option<String>,
}

pub(crate) fn default_folder_state() -> FolderState {
    FolderState {
        schema: SESSION_STATE_SCHEMA.to_string(),
        session_id: None,
        label: None,
        project: None,
        project_file: None,
        updated_unix: 0,
        last_saved_unix: 0,
        seq: 0,
        project_hash: None,
    }
}

/// Live lock stored at `<folder>/.ninocut/active.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActiveLock {
    schema: String,
    id: String,
    created_unix: u64,
    resource_limit: AdaptiveConfig,
    #[serde(default)]
    watcher_pid: Option<u32>,
}

/// Tiny global discovery index entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionIndexEntry {
    schema: String,
    id: String,
    folder: PathBuf,
}

/// Loopback IPC endpoint published by the watcher.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WatcherEndpoint {
    pub schema: String,
    pub session_id: String,
    pub pid: u32,
    pub port: u16,
    pub token: String,
}

/// Request line sent to the session watcher.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WatcherRequest {
    pub token: String,
    pub command: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub project_file: Option<String>,
    #[serde(default)]
    pub updated_unix: Option<u64>,
}

/// Response line from the session watcher.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WatcherResponse {
    pub ok: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub error: Option<String>,
}

/// Result of a durable folder-state save.
#[derive(Debug, Clone, Serialize)]
pub struct SaveResult {
    pub seq: u64,
    pub last_saved_unix: u64,
    pub project_hash: Option<String>,
    pub label: Option<String>,
    pub project: Option<String>,
    pub project_file: Option<String>,
    pub session_id: String,
}

/// One active session assembled from the folder lock, folder state, and watcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub schema: String,
    pub id: String,
    pub folder: PathBuf,
    pub label: Option<String>,
    pub project: Option<PathBuf>,
    pub project_file: Option<PathBuf>,
    pub created_unix: u64,
    pub updated_unix: u64,
    pub last_saved_unix: u64,
    pub seq: u64,
    pub project_hash: Option<String>,
    pub watcher_pid: Option<u32>,
    pub status: String,
    pub resource_limit: AdaptiveConfig,
}

/// Stable serializable projection of a session for CLI output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub label: Option<String>,
    pub folder: String,
    pub project: Option<String>,
    pub status: String,
    pub watcher_pid: Option<u32>,
    #[serde(rename = "watcherPid")]
    pub watcher_pid_camel: Option<u32>,
    pub last_saved_unix: u64,
    pub last_saved_at: u64,
    #[serde(rename = "lastSavedAt")]
    pub last_saved_at_camel: u64,
    pub seq: u64,
    pub hash: Option<String>,
    pub project_hash: Option<String>,
    pub created_unix: u64,
    #[serde(rename = "createdAt")]
    pub created_at: u64,
    pub updated_unix: u64,
    #[serde(rename = "updatedAt")]
    pub updated_at: u64,
    pub resource_limit: AdaptiveConfig,
}

impl SessionRecord {
    #[must_use]
    pub fn summary(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            label: self.label.clone(),
            folder: self.folder.display().to_string(),
            project: self.project.as_ref().map(|p| p.display().to_string()),
            status: self.status.clone(),
            watcher_pid: self.watcher_pid,
            watcher_pid_camel: self.watcher_pid,
            last_saved_unix: self.last_saved_unix,
            last_saved_at: self.last_saved_unix,
            last_saved_at_camel: self.last_saved_unix,
            seq: self.seq,
            hash: self.project_hash.clone(),
            project_hash: self.project_hash.clone(),
            created_unix: self.created_unix,
            created_at: self.created_unix,
            updated_unix: self.updated_unix,
            updated_at: self.updated_unix,
            resource_limit: self.resource_limit.clone(),
        }
    }
}

/// Global discovery index directory (not project state).
#[must_use]
pub fn sessions_dir() -> PathBuf {
    std::env::var_os(SESSIONS_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("sessions"))
}

fn index_path(id: &str) -> PathBuf {
    sessions_dir().join(format!("{id}.json"))
}

fn meta_dir(folder: &Path) -> PathBuf {
    folder.join(SESSION_DIR)
}

fn watcher_path(folder: &Path) -> PathBuf {
    meta_dir(folder).join(WATCHER_FILE)
}

fn active_path(folder: &Path) -> PathBuf {
    meta_dir(folder).join(ACTIVE_FILE)
}

fn state_path(folder: &Path) -> PathBuf {
    meta_dir(folder).join(STATE_FILE)
}

/// Current Unix time in whole seconds.
#[must_use]
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos())
}

/// Validate an explicit session id: 1-64 characters of `[A-Za-z0-9._-]`,
/// and no `..` segment.
pub fn validate_id(id: &str) -> Result<(), ErrorInfo> {
    let invalid = |reason: &str| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid session id `{id}`: {reason}"),
        )
    };
    if id.is_empty() {
        return Err(invalid("must not be empty"));
    }
    if id.len() > MAX_ID_LEN {
        return Err(invalid("must be at most 64 characters"));
    }
    if id == "." || id == ".." || id.contains("..") {
        return Err(invalid("`..` is not allowed"));
    }
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(invalid(
            "only A-Z, a-z, 0-9, dot, underscore, and hyphen are allowed",
        ));
    }
    Ok(())
}

/// Build a fresh session id shaped like `session-<unix>-<hex>`.
#[must_use]
pub fn generate_id(created_unix: u64) -> String {
    let mut bytes = [0u8; 4];
    if getrandom::fill(&mut bytes).is_err() {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mixed = created_unix ^ (u64::from(std::process::id()) << 32) ^ counter;
        bytes = (mixed as u32).to_le_bytes();
    }
    format!("session-{created_unix}-{:08x}", u32::from_le_bytes(bytes))
}

fn generate_token() -> Result<String, ErrorInfo> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("could not generate a watcher token: {error}"),
        )
    })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Write exact bytes through a uniquely named `create_new` temporary file,
/// fsync and read back the temporary bytes, then rename atomically.
///
/// Unlike [`write_atomic`], this helper does not append a newline and returns
/// raw I/O errors so callers can report rollback failures precisely.
pub(crate) fn write_atomic_exact(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_bytes(path, bytes, false)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ErrorInfo> {
    let parent = path.parent().ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, "atomic write target has no parent directory")
    })?;
    std::fs::create_dir_all(parent).map_err(|error| ErrorInfo::io("create state directory", error))?;
    write_atomic_bytes(path, bytes, true).map_err(|error| ErrorInfo::io("write state file", error))
}

fn write_atomic_bytes(path: &Path, bytes: &[u8], append_newline: bool) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let expected_len = bytes.len().saturating_add(usize::from(append_newline));
    let mut last_error = None;
    for _ in 0..32 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(
            ".{name}.tmp-{}-{}-{counter}",
            std::process::id(),
            now_nanos() % 1_000_000_000
        ));
        let mut file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        let written = (|| -> std::io::Result<()> {
            if append_newline {
                file.write_all(bytes)?;
                file.write_all(b"\n")?;
            } else {
                file.write_all(bytes)?;
            }
            file.sync_all()?;
            file.seek(SeekFrom::Start(0))?;
            let mut readback = Vec::with_capacity(expected_len);
            file.read_to_end(&mut readback)?;
            let matches = readback.len() == expected_len
                && &readback[..bytes.len()] == bytes
                && (!append_newline || readback.last() == Some(&b'\n'));
            if !matches {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "temporary file readback did not match written bytes",
                ));
            }
            drop(file);
            std::fs::rename(&temp, path)
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        return Ok(());
    }
    Err(last_error.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate a unique temporary file",
        )
    }))
}

pub(crate) fn validate_folder(folder: &Path) -> Result<PathBuf, ErrorInfo> {
    if folder.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "session start requires --folder DIR pointing to an existing project folder; choose a folder and retry",
        ));
    }
    let metadata = match std::fs::metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "session start requires an existing project folder; {} does not exist, choose an existing folder and retry",
                    folder.display()
                ),
            ));
        }
        Err(error) => return Err(ErrorInfo::io("inspect session folder", error)),
    };
    if !metadata.is_dir() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "session start requires an existing project folder; {} is not a directory, choose an existing folder and retry",
                folder.display()
            ),
        ));
    }
    let canonical = std::fs::canonicalize(folder)
        .map_err(|error| ErrorInfo::io("resolve session folder", error))?;
    if is_filesystem_root(&canonical) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "session start folder must not be a filesystem root: {}; choose a project folder and retry",
                folder.display()
            ),
        ));
    }
    Ok(display_path(&canonical))
}

fn is_filesystem_root(path: &Path) -> bool {
    if path.parent().is_none() {
        return true;
    }
    !path
        .components()
        .any(|component| matches!(component, Component::Normal(_)))
}

fn display_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str() {
            if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
                return PathBuf::from(format!("\\\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix("\\\\?\\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

fn canonical_folder(folder: &Path) -> Result<PathBuf, ErrorInfo> {
    let canonical = std::fs::canonicalize(folder)
        .map_err(|error| ErrorInfo::io("resolve session folder", error))?;
    if !canonical.is_dir() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("session folder is not a directory: {}", folder.display()),
        ));
    }
    Ok(display_path(&canonical))
}

/// Resolve `candidate` and require it to stay inside `folder`.
pub fn ensure_within(folder: &Path, candidate: &Path) -> Result<PathBuf, ErrorInfo> {
    let folder = canonical_folder(folder)?;
    let resolved = resolve_contained(&folder, candidate)?;
    Ok(resolved)
}

fn is_link_like(metadata: &std::fs::Metadata) -> bool {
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

/// Create a directory under `folder`, rejecting symlink/junction components.
///
/// Each existing component below the canonical session folder is inspected
/// with `symlink_metadata`; missing components are created one at a time with
/// `create_dir` instead of following an existing symlink or junction. Returns
/// the resolved directory path inside `folder`, or a typed `invalid_state`
/// error without creating or writing outside the folder.
pub(crate) fn create_dir_all_within(
    folder: &Path,
    directory: &Path,
) -> Result<PathBuf, ErrorInfo> {
    resolve_dir_within(folder, directory, true)?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "directory {} was not created inside {}",
                directory.display(),
                folder.display()
            ),
        )
    })
}

fn resolve_dir_within(
    folder: &Path,
    directory: &Path,
    create: bool,
) -> Result<Option<PathBuf>, ErrorInfo> {
    let folder = canonical_folder(folder)?;
    // Windows callers (notably the watcher) may pass verbatim `\\?\` paths.
    // Normalize the candidate the same way as the canonical folder before
    // comparing lexically so a verbatim prefix cannot look like an escape.
    let normalized = display_path(&normalize_lexically(directory)?);
    let relative = relative_in_folder_lexical(&folder, &normalized)?;
    let mut current = folder.clone();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            if matches!(component, Component::CurDir) {
                continue;
            }
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "directory {} escapes the session folder {}",
                    directory.display(),
                    folder.display()
                ),
            ));
        };
        current.push(name);
        loop {
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if is_link_like(&metadata) => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "directory {} contains a symlink or junction at {}; symlinks are rejected",
                            directory.display(),
                            current.display()
                        ),
                    ));
                }
                Ok(metadata) if !metadata.is_dir() => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "directory path is not a directory: {}",
                            current.display()
                        ),
                    ));
                }
                Ok(_) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if !create {
                        return Ok(None);
                    }
                    match std::fs::create_dir(&current) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            continue;
                        }
                        Err(error) => {
                            return Err(ErrorInfo::io(
                                "create session output directory",
                                error,
                            ))
                        }
                    }
                }
                Err(error) => {
                    return Err(ErrorInfo::io("inspect session output directory", error))
                }
            }
        }
    }
    let resolved = display_path(
        &std::fs::canonicalize(&current)
            .map_err(|error| ErrorInfo::io("resolve session output directory", error))?,
    );
    if !is_within(&folder, &resolved) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "path {} is outside the session folder {}",
                directory.display(),
                folder.display()
            ),
        ));
    }
    Ok(Some(resolved))
}

fn checked_meta_path(
    folder: &Path,
    subdir: Option<&str>,
    file: &str,
    create: bool,
) -> Result<Option<PathBuf>, ErrorInfo> {
    let Some(meta) = resolve_dir_within(folder, &meta_dir(folder), create)? else {
        return Ok(None);
    };
    let directory = match subdir {
        Some(subdir) => {
            let Some(created) = resolve_dir_within(folder, &meta.join(subdir), create)? else {
                return Ok(None);
            };
            created
        }
        None => meta,
    };
    let path = directory.join(file);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if is_link_like(&metadata) => Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session metadata file {} is a symlink or junction; symlinks are rejected",
                path.display()
            ),
        )),
        Ok(metadata) if !metadata.is_file() => Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session metadata path is not a regular file: {}",
                path.display()
            ),
        )),
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Some(path)),
        Err(error) => Err(ErrorInfo::io("inspect session metadata file", error)),
    }
}

fn read_meta_text(
    folder: &Path,
    subdir: Option<&str>,
    file: &str,
    io_context: &str,
) -> Result<Option<String>, ErrorInfo> {
    let Some(path) = checked_meta_path(folder, subdir, file, false)? else {
        return Ok(None);
    };
    match std::fs::read_to_string(&path) {
        Ok(raw) => Ok(Some(raw)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ErrorInfo::io(io_context, error)),
    }
}

fn write_meta_bytes(
    folder: &Path,
    subdir: Option<&str>,
    file: &str,
    bytes: &[u8],
) -> Result<(), ErrorInfo> {
    let path = checked_meta_path(folder, subdir, file, true)?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session metadata directory {} is unavailable",
                meta_dir(folder).display()
            ),
        )
    })?;
    write_atomic_bytes(&path, bytes, true)
        .map_err(|error| ErrorInfo::io("write session metadata file", error))
}

fn remove_meta_file(
    folder: &Path,
    subdir: Option<&str>,
    file: &str,
) -> Result<bool, ErrorInfo> {
    let Some(path) = checked_meta_path(folder, subdir, file, false)? else {
        return Ok(false);
    };
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ErrorInfo::io("remove session metadata file", error)),
    }
}

fn remove_meta_file_best_effort(folder: &Path, subdir: Option<&str>, file: &str) {
    let _ = remove_meta_file(folder, subdir, file);
}

fn meta_file_exists(folder: &Path, subdir: Option<&str>, file: &str) -> Result<bool, ErrorInfo> {
    let Some(path) = checked_meta_path(folder, subdir, file, false)? else {
        return Ok(false);
    };
    match std::fs::symlink_metadata(&path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ErrorInfo::io("inspect session metadata file", error)),
    }
}

fn relative_in_folder_lexical(folder: &Path, candidate: &Path) -> Result<PathBuf, ErrorInfo> {
    if let Ok(rest) = candidate.strip_prefix(folder) {
        return Ok(rest.to_path_buf());
    }
    #[cfg(windows)]
    {
        let folder_components: Vec<_> = folder.components().collect();
        let candidate_components: Vec<_> = candidate.components().collect();
        if candidate_components.len() >= folder_components.len()
            && folder_components.iter().zip(&candidate_components).all(|(left, right)| {
                left.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
            })
        {
            let mut rest = PathBuf::new();
            for component in &candidate_components[folder_components.len()..] {
                rest.push(component.as_os_str());
            }
            return Ok(rest);
        }
    }
    Err(ErrorInfo::new(
        ErrorCode::InvalidState,
        format!(
            "path {} is outside the session folder {}",
            candidate.display(),
            folder.display()
        ),
    ))
}

fn resolve_contained(folder: &Path, candidate: &Path) -> Result<PathBuf, ErrorInfo> {
    if candidate.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "path must not be empty",
        ));
    }
    let normalized = normalize_lexically(candidate)?;
    let resolved = display_path(&canonicalize_with_remainder(&normalized)?);
    if is_within(folder, &resolved) {
        Ok(resolved)
    } else {
        Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "path {} is outside the session folder {}",
                candidate.display(),
                folder.display()
            ),
        ))
    }
}

fn normalize_lexically(path: &Path) -> Result<PathBuf, ErrorInfo> {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                output.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("path escapes its root: {}", path.display()),
                    ));
                }
            }
        }
    }
    if output.as_os_str().is_empty() {
        return Ok(PathBuf::from("."));
    }
    Ok(output)
}

fn canonicalize_with_remainder(path: &Path) -> Result<PathBuf, ErrorInfo> {
    let mut remainder: Vec<OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(base) => {
                let mut resolved = base;
                for part in remainder.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(_) => {
                let Some(name) = current.file_name().map(std::ffi::OsStr::to_os_string) else {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("cannot resolve path: {}", path.display()),
                    ));
                };
                remainder.push(name);
                if !current.pop() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("cannot resolve path: {}", path.display()),
                    ));
                }
            }
        }
    }
}

/// True when `candidate` equals `folder` or lives below it.
#[must_use]
pub fn is_within(folder: &Path, candidate: &Path) -> bool {
    if candidate.starts_with(folder) {
        return true;
    }
    #[cfg(windows)]
    {
        let folder = folder.to_string_lossy().to_ascii_lowercase();
        let candidate = candidate.to_string_lossy().to_ascii_lowercase();
        if let Some(rest) = candidate.strip_prefix(&folder) {
            return rest.is_empty() || rest.starts_with('\\') || rest.starts_with('/');
        }
    }
    false
}

fn relative_in_folder(folder: &Path, path: &Path) -> Result<String, ErrorInfo> {
    let resolved = ensure_within(folder, path)?;
    let folder = canonical_folder(folder)?;
    let relative = resolved
        .strip_prefix(&folder)
        .map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "path {} is outside the session folder {}",
                    path.display(),
                    folder.display()
                ),
            )
        })?;
    if relative.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "project path must not be the session folder itself",
        ));
    }
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

fn resolve_relative_in_folder(folder: &Path, relative: &str) -> Result<PathBuf, ErrorInfo> {
    if relative.trim().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "stored session project path must not be empty",
        ));
    }
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("stored session project path escapes the folder: {relative}"),
        ));
    }
    let candidate = folder.join(rel);
    ensure_within(folder, &candidate)
}

fn read_index(id: &str) -> Result<SessionIndexEntry, ErrorInfo> {
    validate_id(id)?;
    let path = index_path(id);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "session `{id}` is not active; the active session cannot be identified with this id; pass an active session ID from `ninocut session start --folder DIR` or `ninocut session list`"
                ),
            ));
        }
        Err(error) => return Err(ErrorInfo::io("read session index", error)),
    };
    let entry: SessionIndexEntry = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session index `{id}`: {error}; start a new session and use its returned id"),
        )
    })?;
    if entry.schema != SESSION_SCHEMA || entry.id != id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session index `{id}`: unsupported schema or mismatched id"),
        ));
    }
    Ok(entry)
}

fn write_index(id: &str, folder: &Path) -> Result<(), ErrorInfo> {
    validate_id(id)?;
    let entry = SessionIndexEntry {
        schema: SESSION_SCHEMA.to_string(),
        id: id.to_string(),
        folder: folder.to_path_buf(),
    };
    let raw = serde_json::to_vec_pretty(&entry)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    write_atomic(&index_path(id), &raw)
}

fn read_active_lock(folder: &Path) -> Result<ActiveLock, ErrorInfo> {
    let path = active_path(folder);
    let raw = read_meta_text(folder, None, ACTIVE_FILE, "read session lock")?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::NotFound,
            format!(
                "session folder {} has no active session; the active session cannot be identified; start one with `ninocut session start --folder DIR`",
                folder.display()
            ),
        )
    })?;
    let lock: ActiveLock = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session lock {}: {error}", path.display()),
        )
    })?;
    if lock.schema != SESSION_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("unsupported session lock schema `{}`", lock.schema),
        ));
    }
    validate_id(&lock.id)?;
    Ok(lock)
}

fn save_active_lock(folder: &Path, lock: &ActiveLock) -> Result<(), ErrorInfo> {
    let raw = serde_json::to_vec_pretty(lock)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    write_meta_bytes(folder, None, ACTIVE_FILE, &raw)
}

fn load_state_optional(folder: &Path) -> Result<Option<FolderState>, ErrorInfo> {
    let path = state_path(folder);
    let Some(raw) = read_meta_text(folder, None, STATE_FILE, "read session state")? else {
        return Ok(None);
    };
    let state: FolderState = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session state {}: {error}", path.display()),
        )
    })?;
    if state.schema != SESSION_STATE_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "unsupported session state schema `{}` in {}",
                state.schema,
                path.display()
            ),
        ));
    }
    Ok(Some(state))
}

pub(crate) fn load_state_file(folder: &Path) -> Result<Option<FolderState>, ErrorInfo> {
    load_state_optional(folder)
}

fn read_snapshot(folder: &Path) -> Result<Option<(String, String)>, ErrorInfo> {
    let Some(raw) = read_meta_text(
        folder,
        Some(SNAPSHOTS_DIR),
        SNAPSHOT_FILE,
        "read project snapshot",
    )?
    else {
        return Ok(None);
    };
    if Project::from_json(&raw).is_err() {
        return Ok(None);
    }
    let hash = sha256_hex(raw.as_bytes());
    Ok(Some((raw, hash)))
}

fn validate_and_prepare_resume(
    folder: &Path,
    mut state: FolderState,
) -> Result<FolderState, ErrorInfo> {
    if state.schema != SESSION_STATE_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("unsupported session state schema `{}`", state.schema),
        ));
    }
    if let Some(project_rel) = state.project.clone() {
        let project_path = resolve_relative_in_folder(folder, &project_rel)?;
        let snapshot = read_snapshot(folder)?;
        let project_raw = std::fs::read_to_string(&project_path).ok();
        let project_valid = project_raw.as_deref().is_some_and(|raw| Project::from_json(raw).is_ok());
        if project_valid {
            let raw = project_raw.unwrap_or_default();
            let hash = sha256_hex(raw.as_bytes());
            // A completed atomic project write may be newer than the last watcher save.
            state.project_hash = Some(hash);
        } else if let Some((snapshot_raw, snapshot_hash)) = snapshot {
            if state
                .project_hash
                .as_deref()
                .is_some_and(|expected| expected != snapshot_hash)
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "saved project snapshot for {} failed integrity check against session state; start refused",
                        project_path.display()
                    ),
                ));
            }
            write_atomic(&project_path, snapshot_raw.as_bytes())?;
            state.project_hash = Some(snapshot_hash);
        } else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "saved project state for {} is missing or invalid and no verified snapshot exists; repair or remove {}/.ninocut/state.json and start again",
                    project_path.display(),
                    folder.display()
                ),
            ));
        }
        let project_file_rel = state
            .project_file
            .clone()
            .unwrap_or_else(|| project_rel.clone());
        let _ = resolve_relative_in_folder(folder, &project_file_rel)?;
        state.project_file = Some(project_file_rel);
    } else if let Some(project_file_rel) = state.project_file.clone() {
        let _ = resolve_relative_in_folder(folder, &project_file_rel)?;
    }
    Ok(state)
}

/// Validate and persist folder state plus the project snapshot atomically.
pub(crate) fn persist_folder_state(
    folder: &Path,
    state: &mut FolderState,
    session_id: &str,
    now_unix: u64,
) -> Result<SaveResult, ErrorInfo> {
    if !session_lock_matches(folder, session_id)? {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session lock does not belong to session `{session_id}`; refusing to overwrite folder state"
            ),
        ));
    }
    state.schema = SESSION_STATE_SCHEMA.to_string();
    state.session_id = Some(session_id.to_string());
    if let Some(project_rel) = state.project.clone() {
        let project_path = resolve_relative_in_folder(folder, &project_rel)?;
        let raw = std::fs::read_to_string(&project_path).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "session watcher cannot save state: project document {} could not be read: {error}",
                    project_path.display()
                ),
            )
        })?;
        Project::from_json(&raw).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "session watcher cannot save state: project document {} failed validation: {error}",
                    project_path.display()
                ),
            )
        })?;
        let hash = sha256_hex(raw.as_bytes());
        write_meta_bytes(folder, Some(SNAPSHOTS_DIR), SNAPSHOT_FILE, raw.as_bytes())?;
        state.project_hash = Some(hash);
        if state.project_file.is_none() {
            state.project_file = Some(project_rel);
        }
    } else {
        state.project_hash = None;
        remove_meta_file(folder, Some(SNAPSHOTS_DIR), SNAPSHOT_FILE)?;
    }
    if let Some(project_file_rel) = state.project_file.clone() {
        let _ = resolve_relative_in_folder(folder, &project_file_rel)?;
    }
    state.last_saved_unix = now_unix;
    state.seq = state.seq.saturating_add(1);
    let raw = serde_json::to_vec_pretty(state)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    write_meta_bytes(folder, None, STATE_FILE, &raw)?;
    Ok(SaveResult {
        seq: state.seq,
        last_saved_unix: state.last_saved_unix,
        project_hash: state.project_hash.clone(),
        label: state.label.clone(),
        project: state.project.clone(),
        project_file: state.project_file.clone(),
        session_id: session_id.to_string(),
    })
}

fn read_watcher_endpoint(folder: &Path) -> Result<WatcherEndpoint, ErrorInfo> {
    let path = watcher_path(folder);
    read_watcher_endpoint_optional(folder)?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session watcher endpoint {} is missing; the session watcher is not running",
                path.display()
            ),
        )
    })
}

fn read_watcher_endpoint_optional(folder: &Path) -> Result<Option<WatcherEndpoint>, ErrorInfo> {
    let path = watcher_path(folder);
    let Some(raw) = read_meta_text(folder, None, WATCHER_FILE, "read session watcher endpoint")?
    else {
        return Ok(None);
    };
    let endpoint: WatcherEndpoint = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session watcher endpoint {}: {error}", path.display()),
        )
    })?;
    if endpoint.schema != WATCHER_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("unsupported session watcher schema `{}`", endpoint.schema),
        ));
    }
    Ok(Some(endpoint))
}

pub(crate) fn write_watcher_endpoint(
    folder: &Path,
    endpoint: &WatcherEndpoint,
) -> Result<(), ErrorInfo> {
    let lock = read_active_lock(folder)?;
    if lock.id != endpoint.session_id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "session watcher does not own the folder session lock".to_string(),
        ));
    }
    if let Some(existing) = read_watcher_endpoint_optional(folder)? {
        if existing.pid != endpoint.pid && process_alive(existing.pid) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "another session watcher process {} is already running for this folder",
                    existing.pid
                ),
            ));
        }
    }
    let raw = serde_json::to_vec_pretty(endpoint)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    write_meta_bytes(folder, None, WATCHER_FILE, &raw)
}

pub(crate) fn remove_watcher_endpoint_owned(
    folder: &Path,
    session_id: &str,
    pid: u32,
) -> Result<(), ErrorInfo> {
    let Some(raw) = read_meta_text(folder, None, WATCHER_FILE, "read session watcher endpoint")?
    else {
        return Ok(());
    };
    let endpoint: WatcherEndpoint = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session watcher endpoint: {error}"),
        )
    })?;
    if endpoint.schema != WATCHER_SCHEMA || endpoint.session_id != session_id || endpoint.pid != pid
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "session watcher endpoint belongs to another watcher process; refusing to remove it"
                .to_string(),
        ));
    }
    remove_meta_file(folder, None, WATCHER_FILE)?;
    Ok(())
}

pub(crate) fn session_lock_matches(
    folder: &Path,
    session_id: &str,
) -> Result<bool, ErrorInfo> {
    match read_active_lock(folder) {
        Ok(lock) => Ok(lock.id == session_id),
        Err(error) if error.code == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn request_watcher_endpoint(
    endpoint: &WatcherEndpoint,
    request: &WatcherRequest,
    timeout: Duration,
) -> Result<Value, ErrorInfo> {
    let address = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(750)).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("cannot connect to session watcher: {error}"),
        )
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let mut line = serde_json::to_vec(request)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    line.push(b'\n');
    stream
        .write_all(&line)
        .map_err(|error| ErrorInfo::io("write session watcher request", error))?;
    stream
        .flush()
        .map_err(|error| ErrorInfo::io("flush session watcher request", error))?;
    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader
        .read_line(&mut response_line)
        .map_err(|error| ErrorInfo::io("read session watcher response", error))?;
    if response_line.trim().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "session watcher closed the connection without a response",
        ));
    }
    let response: WatcherResponse = serde_json::from_str(&response_line).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session watcher response: {error}"),
        )
    })?;
    if !response.ok {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            response
                .error
                .unwrap_or_else(|| "session watcher request failed".to_string()),
        ));
    }
    Ok(response.data)
}

fn send_watcher(
    folder: &Path,
    session_id: &str,
    command: &str,
    label: Option<String>,
    project: Option<String>,
    project_file: Option<String>,
    updated_unix: Option<u64>,
) -> Result<Value, ErrorInfo> {
    let endpoint = read_watcher_endpoint(folder)?;
    if endpoint.session_id != session_id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session watcher belongs to session `{}`, not `{session_id}`",
                endpoint.session_id
            ),
        ));
    }
    let request = WatcherRequest {
        token: endpoint.token.clone(),
        command: command.to_string(),
        label,
        project,
        project_file,
        updated_unix,
    };
    request_watcher_endpoint(&endpoint, &request, Duration::from_secs(10))
}

fn watcher_ping_endpoint(endpoint: &WatcherEndpoint) -> bool {
    let request = WatcherRequest {
        token: endpoint.token.clone(),
        command: "ping".to_string(),
        label: None,
        project: None,
        project_file: None,
        updated_unix: None,
    };
    request_watcher_endpoint(endpoint, &request, Duration::from_millis(750)).is_ok()
}

pub(crate) fn process_alive(pid: u32) -> bool {
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    system
        .process(sysinfo::Pid::from_u32(pid))
        .is_some_and(|process| {
            !matches!(
                process.status(),
                sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
            )
        })
}

struct WatcherProbe {
    endpoint: Option<WatcherEndpoint>,
    pid: Option<u32>,
    ping: bool,
    alive: bool,
}

fn probe_watcher(folder: &Path, session_id: &str) -> Result<WatcherProbe, ErrorInfo> {
    let endpoint = read_watcher_endpoint_optional(folder)?
        .filter(|endpoint| endpoint.session_id == session_id);
    let ping = endpoint
        .as_ref()
        .is_some_and(|endpoint| watcher_ping_endpoint(endpoint));
    let lock_pid = match read_active_lock(folder) {
        Ok(lock) if lock.id == session_id => lock.watcher_pid,
        Ok(_) => None,
        Err(error) if error.code == ErrorCode::NotFound => None,
        Err(error) => return Err(error),
    };
    let endpoint_pid = endpoint.as_ref().map(|endpoint| endpoint.pid);
    let endpoint_alive = endpoint_pid.is_some_and(process_alive);
    let lock_alive = lock_pid.is_some_and(process_alive);
    let alive = endpoint_alive || lock_alive;
    let pid = if endpoint_alive {
        endpoint_pid
    } else if lock_alive {
        lock_pid
    } else {
        endpoint_pid.or(lock_pid)
    };
    Ok(WatcherProbe {
        endpoint,
        pid,
        ping,
        alive,
    })
}

fn active_session_error(folder: &Path, old_id: &str, pid: Option<u32>) -> ErrorInfo {
    let process_note = pid
        .map(|pid| format!(" (watcher process {pid} is still running)"))
        .unwrap_or_default();
    ErrorInfo::new(
        ErrorCode::InvalidState,
        format!(
            "project folder {} already has an active session `{old_id}`{process_note}; only one live session is allowed per folder; stop it with `ninocut session stop --id {old_id}` first",
            folder.display()
        ),
    )
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn same_existing_path(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => paths_equal(&left, &right),
        _ => paths_equal(left, right),
    }
}

fn process_matches_watcher(pid: u32, folder: &Path, session_id: &str) -> bool {
    let mut system = sysinfo::System::new();
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[target]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    let Some(process) = system.process(target) else {
        return false;
    };
    let args: Vec<String> = process
        .cmd()
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let has_mode = args.iter().any(|argument| argument == "__session-watch");
    let session_ok = args
        .windows(2)
        .any(|pair| pair[0] == "--session-id" && pair[1] == session_id);
    let folder_ok = args.windows(2).any(|pair| {
        pair[0] == "--folder" && same_existing_path(Path::new(&pair[1]), folder)
    });
    has_mode && session_ok && folder_ok
}

fn terminate_verified_watcher(folder: &Path, session_id: &str, pid: u32) -> Result<(), ErrorInfo> {
    if !process_alive(pid) {
        return Ok(());
    }
    if !process_matches_watcher(pid, folder, session_id) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "recorded watcher process {pid} could not be verified as this session's watcher; refusing to terminate it; the session was kept so the stop can be retried"
            ),
        ));
    }
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let Some(process) = system.process(sysinfo::Pid::from_u32(pid)) else {
        return Ok(());
    };
    if !process.kill() && process_alive(pid) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session watcher process {pid} did not accept termination; the session was kept so the stop can be retried"
            ),
        ));
    }
    Ok(())
}

fn wait_process_exit(pid: u32, timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        if !process_alive(pid) {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_watcher_ready(folder: &Path, session_id: &str, expected_pid: u32) -> bool {
    for attempt in 0..120 {
        if let Ok(endpoint) = read_watcher_endpoint(folder) {
            if endpoint.session_id == session_id
                && endpoint.pid == expected_pid
                && watcher_ping_endpoint(&endpoint)
            {
                let active = read_active_lock(folder).ok();
                if let Some(mut lock) = active {
                    if lock.id == session_id {
                        lock.watcher_pid = Some(expected_pid);
                        if save_active_lock(folder, &lock).is_ok() {
                            return true;
                        }
                    }
                }
            }
        }
        if attempt >= 4 && !process_alive(expected_pid) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn request_watcher_shutdown(
    endpoint: &WatcherEndpoint,
    timeout: Duration,
) -> Result<Value, ErrorInfo> {
    let request = WatcherRequest {
        token: endpoint.token.clone(),
        command: "shutdown".to_string(),
        label: None,
        project: None,
        project_file: None,
        updated_unix: None,
    };
    request_watcher_endpoint(endpoint, &request, timeout)
}

fn remove_watcher_endpoint_if_dead(folder: &Path, session_id: &str) -> Result<(), ErrorInfo> {
    if !meta_file_exists(folder, None, WATCHER_FILE)? {
        return Ok(());
    }
    let endpoint = read_watcher_endpoint(folder)?;
    if endpoint.session_id != session_id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session watcher endpoint belongs to session `{}`, not `{session_id}`; refusing to remove it",
                endpoint.session_id
            ),
        ));
    }
    remove_meta_file(folder, None, WATCHER_FILE)?;
    Ok(())
}

fn recover_dead_session_state(folder: &Path, id: &str) -> Result<(), ErrorInfo> {
    let mut state = load_state_optional(folder)?.unwrap_or_else(default_folder_state);
    if let Some(project_rel) = state.project.clone() {
        let project_path = resolve_relative_in_folder(folder, &project_rel)?;
        if !project_path.is_file() {
            if let Some((raw, _)) = read_snapshot(folder)? {
                write_atomic(&project_path, raw.as_bytes())?;
            }
        }
    }
    let updated = now_unix();
    state.updated_unix = updated;
    persist_folder_state(folder, &mut state, id, updated)?;
    Ok(())
}

fn stop_watcher_best_effort(folder: &Path, session_id: &str, spawned_pid: Option<u32>) -> bool {
    let probe = probe_watcher(folder, session_id).unwrap_or(WatcherProbe {
        endpoint: None,
        pid: None,
        ping: false,
        alive: false,
    });
    let mut known: Vec<u32> = Vec::new();
    if let Some(pid) = spawned_pid {
        known.push(pid);
    }
    if let Some(endpoint) = probe.endpoint.as_ref() {
        if !known.contains(&endpoint.pid) {
            known.push(endpoint.pid);
        }
    }
    if known.is_empty() {
        if let Some(pid) = probe.pid {
            known.push(pid);
        }
    }
    if probe.ping {
        if let Some(endpoint) = probe.endpoint.as_ref() {
            if request_watcher_shutdown(endpoint, Duration::from_secs(2)).is_ok() {
                for pid in &known {
                    if !wait_process_exit(*pid, Duration::from_secs(2)) {
                        break;
                    }
                }
            }
        }
    }
    let mut stopped = true;
    for pid in known {
        if !process_alive(pid) {
            continue;
        }
        if !process_matches_watcher(pid, folder, session_id) {
            stopped = false;
            continue;
        }
        if terminate_verified_watcher(folder, session_id, pid).is_err() {
            stopped = false;
            continue;
        }
        if !wait_process_exit(pid, Duration::from_secs(3)) {
            stopped = false;
        }
    }
    stopped
}

fn record_watcher_pid(folder: &Path, session_id: &str, pid: u32) -> Result<(), ErrorInfo> {
    let mut lock = read_active_lock(folder)?;
    if lock.id != session_id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("session lock does not belong to session `{session_id}`"),
        ));
    }
    lock.watcher_pid = Some(pid);
    save_active_lock(folder, &lock)
}

fn cleanup_unstarted_session(folder: &Path, id: &str) {
    let _ = remove_watcher_endpoint_if_dead(folder, id);
    if session_lock_matches(folder, id).unwrap_or(false) {
        remove_meta_file_best_effort(folder, None, ACTIVE_FILE);
    }
    let _ = std::fs::remove_file(index_path(id));
}

fn fail_started_watcher(folder: &Path, id: &str, watcher_pid: u32, error: ErrorInfo) -> ErrorInfo {
    if stop_watcher_best_effort(folder, id, Some(watcher_pid)) {
        cleanup_unstarted_session(folder, id);
        error
    } else {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "{}; session watcher process {watcher_pid} could not be stopped, the session lock was kept so `ninocut session stop --id {id}` can stop it",
                error.message
            ),
        )
    }
}

fn build_record(
    folder: &Path,
    id: &str,
    lock: &ActiveLock,
    state: &FolderState,
    status: &str,
    watcher_pid: Option<u32>,
) -> Result<SessionRecord, ErrorInfo> {
    let project = state
        .project
        .as_deref()
        .map(|relative| resolve_relative_in_folder(folder, relative))
        .transpose()?;
    let project_file = state
        .project_file
        .as_deref()
        .map(|relative| resolve_relative_in_folder(folder, relative))
        .transpose()?;
    Ok(SessionRecord {
        schema: SESSION_SCHEMA.to_string(),
        id: id.to_string(),
        folder: folder.to_path_buf(),
        label: state.label.clone(),
        project,
        project_file,
        created_unix: lock.created_unix,
        updated_unix: state.updated_unix,
        last_saved_unix: state.last_saved_unix,
        seq: state.seq,
        project_hash: state.project_hash.clone(),
        watcher_pid,
        status: status.to_string(),
        resource_limit: lock.resource_limit.clone(),
    })
}

/// Start a new folder-scoped session with explicit resource limit settings.
pub fn start_with_limit(
    folder: Option<&Path>,
    id: Option<&str>,
    label: Option<&str>,
    resource_limit: AdaptiveConfig,
) -> Result<SessionRecord, ErrorInfo> {
    start_with_config(folder, id, label, now_unix(), resource_limit)
}

/// Start a new folder-scoped session with explicit clock, label, and limit.
pub fn start_with_config(
    folder: Option<&Path>,
    id: Option<&str>,
    label: Option<&str>,
    created_unix: u64,
    resource_limit: AdaptiveConfig,
) -> Result<SessionRecord, ErrorInfo> {
    resource_limit.validate().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid session resource limit: {error}"),
        )
    })?;
    let folder = match folder {
        Some(folder) => validate_folder(folder)?,
        None => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "session start requires --folder DIR pointing to an existing project folder; choose an existing folder and retry",
            ));
        }
    };
    let id = match id {
        Some(id) => {
            validate_id(id)?;
            if index_path(id).is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "session `{id}` already exists; a new start always creates a new session id, use `session list` to find active sessions"
                    ),
                ));
            }
            id.to_string()
        }
        None => allocate_id(created_unix)?,
    };
    let meta = resolve_dir_within(&folder, &meta_dir(&folder), true)?.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "session state directory for {} was not created",
                folder.display()
            ),
        )
    })?;
    let active = meta.join(ACTIVE_FILE);
    let mut claimed = false;
    let mut lock_retries = 0u32;
    for _ in 0..16 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&active)
        {
            Ok(mut file) => {
                let lock = ActiveLock {
                    schema: SESSION_SCHEMA.to_string(),
                    id: id.clone(),
                    created_unix,
                    resource_limit: resource_limit.clone(),
                    // The starting CLI owns the live process slot until the
                    // spawned watcher PID replaces it below.
                    watcher_pid: Some(std::process::id()),
                };
                let raw = match serde_json::to_vec_pretty(&lock) {
                    Ok(raw) => raw,
                    Err(error) => {
                        let _ = std::fs::remove_file(&active);
                        return Err(ErrorInfo::new(ErrorCode::Internal, error.to_string()));
                    }
                };
                let written = (|| -> std::io::Result<()> {
                    file.write_all(&raw)?;
                    file.write_all(b"\n")?;
                    file.sync_all()
                })();
                drop(file);
                if let Err(error) = written {
                    let _ = std::fs::remove_file(&active);
                    return Err(ErrorInfo::io("write session lock", error));
                }
                claimed = true;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let existing = match read_active_lock(&folder) {
                    Ok(lock) => lock,
                    Err(error) if error.code == ErrorCode::NotFound => continue,
                    Err(error)
                        if error.code == ErrorCode::InvalidState && lock_retries < 8 =>
                    {
                        // Another start may still be writing active.json;
                        // retry briefly instead of deleting an unreadable lock.
                        lock_retries += 1;
                        std::thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let old_id = existing.id.clone();
                let probe = probe_watcher(&folder, &old_id)?;
                if probe.ping || probe.alive {
                    return Err(active_session_error(&folder, &old_id, probe.pid));
                }
                // The recorded watcher process is dead; recover the stale lock,
                // endpoint, and discovery index only after liveness checks.
                if let Some(endpoint) = probe.endpoint.as_ref() {
                    if endpoint.session_id == old_id {
                        remove_watcher_endpoint_if_dead(&folder, &old_id)?;
                    }
                }
                let _ = std::fs::remove_file(index_path(&old_id));
                remove_meta_file(&folder, None, ACTIVE_FILE)?;
            }
            Err(error) => return Err(ErrorInfo::io("create session lock", error)),
        }
    }
    if !claimed {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "could not acquire the session lock for {}; another session may be starting",
                folder.display()
            ),
        ));
    }

    // From here on, remove the lock on any failure before the watcher owns it.
    let prepared = (|| -> Result<FolderState, ErrorInfo> {
        let saved = load_state_optional(&folder)?.unwrap_or_else(default_folder_state);
        validate_and_prepare_resume(&folder, saved)
    })();
    let mut state = match prepared {
        Ok(state) => state,
        Err(error) => {
            cleanup_unstarted_session(&folder, &id);
            return Err(error);
        }
    };
    let final_label = label
        .map(|value| value.to_string())
        .or_else(|| state.label.clone());
    if let Err(error) = write_index(&id, &folder) {
        cleanup_unstarted_session(&folder, &id);
        return Err(error);
    }
    let token = match generate_token() {
        Ok(token) => token,
        Err(error) => {
            cleanup_unstarted_session(&folder, &id);
            return Err(error);
        }
    };
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            cleanup_unstarted_session(&folder, &id);
            return Err(ErrorInfo::io("locate current executable", error));
        }
    };
    let arguments = vec![
        "__session-watch".to_string(),
        "--folder".to_string(),
        folder.display().to_string(),
        "--session-id".to_string(),
        id.clone(),
    ];
    let watcher_pid = match crate::process_launch::spawn_detached_with_env_pid(
        &executable,
        &arguments,
        &[(WATCHER_TOKEN_ENV, token.as_str())],
    ) {
        Ok(pid) => pid,
        Err(error) => {
            cleanup_unstarted_session(&folder, &id);
            return Err(ErrorInfo::io("start session watcher", error));
        }
    };
    if let Err(error) = record_watcher_pid(&folder, &id, watcher_pid) {
        return Err(fail_started_watcher(&folder, &id, watcher_pid, error));
    }
    if !wait_watcher_ready(&folder, &id, watcher_pid) {
        return Err(fail_started_watcher(
            &folder,
            &id,
            watcher_pid,
            ErrorInfo::new(
                ErrorCode::InvalidState,
                "session watcher did not start; the session was not created; check logs and retry",
            ),
        ));
    }

    let endpoint = match read_watcher_endpoint(&folder) {
        Ok(endpoint) => endpoint,
        Err(error) => return Err(fail_started_watcher(&folder, &id, watcher_pid, error)),
    };
    let lock = match read_active_lock(&folder) {
        Ok(mut lock) => {
            lock.watcher_pid = Some(endpoint.pid);
            if let Err(error) = save_active_lock(&folder, &lock) {
                return Err(fail_started_watcher(&folder, &id, watcher_pid, error));
            }
            lock
        }
        Err(error) => {
            return Err(fail_started_watcher(&folder, &id, watcher_pid, error));
        }
    };
    state.label = final_label;
    state.updated_unix = created_unix;
    let record_for_sync = match build_record(
        &folder,
        &id,
        &lock,
        &state,
        "active",
        Some(endpoint.pid),
    ) {
        Ok(record) => record,
        Err(error) => {
            return Err(fail_started_watcher(&folder, &id, watcher_pid, error));
        }
    };
    if let Err(error) = push_state(&record_for_sync, true) {
        return Err(fail_started_watcher(&folder, &id, watcher_pid, error));
    }
    load(&id)
}

fn allocate_id(created_unix: u64) -> Result<String, ErrorInfo> {
    for _ in 0..32 {
        let candidate = generate_id(created_unix);
        if !index_path(&candidate).is_file() {
            return Ok(candidate);
        }
    }
    Err(ErrorInfo::new(
        ErrorCode::Internal,
        "could not allocate a unique session id",
    ))
}

/// A discovery index entry that could not be loaded and was skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnavailableSession {
    /// Session id from the index file name.
    pub id: String,
    /// Why the entry could not be loaded.
    pub message: String,
}

/// All live sessions, sorted by id and creation time, plus unavailable entries
/// that were skipped. Never writes to stderr.
pub fn list_with_unavailable() -> Result<(Vec<SessionRecord>, Vec<UnavailableSession>), ErrorInfo> {
    let directory = sessions_dir();
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),

        Err(error) => return Err(ErrorInfo::io("read session index directory", error)),
    };
    let mut records = Vec::new();
    let mut unavailable = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ErrorInfo::io("read session index directory", error))?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if stem.starts_with('.') {
            continue;
        }
        match load(stem) {
            Ok(record) => records.push(record),
            Err(error) => unavailable.push(UnavailableSession {
                id: stem.to_string(),
                message: error.message,
            }),

        }
    }
    records.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then(left.created_unix.cmp(&right.created_unix))
    });
    unavailable.sort_by(|left, right| left.id.cmp(&right.id));
    Ok((records, unavailable))
}

/// All live sessions, sorted by id and creation time. Unavailable discovery
/// entries are skipped silently; use [`list_with_unavailable`] to report them.
pub fn list() -> Result<Vec<SessionRecord>, ErrorInfo> {
    Ok(list_with_unavailable()?.0)

}

/// All live sessions without stderr diagnostics (JSON mode).
pub fn list_quiet() -> Result<Vec<SessionRecord>, ErrorInfo> {
    Ok(list_with_unavailable()?.0)
}

/// Print human-mode stderr warnings for unavailable session index entries.
pub fn report_unavailable(unavailable: &[UnavailableSession]) {
    for item in unavailable {
        eprintln!(
            "warning: skipping unavailable session {}: {}",
            item.id, item.message
        );
    }
}

/// Load one active session by id.
pub fn load(id: &str) -> Result<SessionRecord, ErrorInfo> {
    let entry = read_index(id)?;
    let folder = canonical_folder(&entry.folder).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session `{id}` folder {} is unavailable: {}; start a new session and use its returned id",
                entry.folder.display(),
                error.message
            ),
        )
    })?;
    let lock = read_active_lock(&folder).map_err(|error| {
        if error.code == ErrorCode::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "session `{id}` is not active; the active session cannot be identified with this id; provide an active session ID from `ninocut session start --folder DIR`"
                ),
            )
        } else {
            error
        }
    })?;
    if lock.id != id {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!(
                "session `{id}` is not active; folder {} belongs to session `{}`; provide the active session ID",
                folder.display(),
                lock.id
            ),
        ));
    }
    let state = load_state_optional(&folder)?.unwrap_or_else(default_folder_state);
    let probe = probe_watcher(&folder, id)?;
    let healthy = probe.ping || probe.alive;
    let watcher_pid = probe.pid.or(lock.watcher_pid);
    let status = if healthy { "active" } else { "watcher_dead" };
    build_record(&folder, id, &lock, &state, status, watcher_pid)
}

fn push_state(record: &SessionRecord, flush: bool) -> Result<(), ErrorInfo> {
    let project_rel = record
        .project
        .as_ref()
        .map(|path| relative_in_folder(&record.folder, path))
        .transpose()?;
    let project_file_rel = record
        .project_file
        .as_ref()
        .map(|path| relative_in_folder(&record.folder, path))
        .transpose()?;
    let updated = now_unix();
    let synced = send_watcher(
        &record.folder,
        &record.id,
        "sync",
        record.label.clone(),
        project_rel.clone(),
        project_file_rel.clone(),
        Some(updated),
    );
    match synced {
        Ok(_) => {
            if flush {
                send_watcher(&record.folder, &record.id, "flush", None, None, None, None)?;
            }
            Ok(())
        }
        Err(sync_error) => {
            let probe = probe_watcher(&record.folder, &record.id)?;
            if probe.ping || probe.alive {
                return Err(sync_error);
            }
            // Watcher is dead: perform the same durable atomic save directly.
            let mut state = load_state_optional(&record.folder)?.unwrap_or_else(default_folder_state);
            state.session_id = Some(record.id.clone());
            state.label = record.label.clone();
            state.project = project_rel;
            state.project_file = project_file_rel;
            if state.project_file.is_none() && state.project.is_some() {
                state.project_file = state.project.clone();
            }
            state.updated_unix = updated;
            persist_folder_state(&record.folder, &mut state, &record.id, updated)?;
            Ok(())
        }
    }
}

/// Point a live session at a project file, or clear it with `None`.
/// The folder's one project identity is kept when clearing.
pub fn set_project(id: &str, project: Option<&Path>) -> Result<SessionRecord, ErrorInfo> {
    let mut record = load(id)?;
    match project {
        Some(path) => {
            let resolved = ensure_within(&record.folder, path)?;
            record.project = Some(resolved.clone());
            record.project_file = Some(resolved);
        }
        None => {
            record.project = None;
        }
    }
    record.updated_unix = now_unix();
    push_state(&record, true)?;
    load(id)
}

/// Notify the watcher that the project document changed (marks state dirty).
pub fn notify_project_changed(id: &str) -> Result<(), ErrorInfo> {
    let mut record = load(id)?;
    record.updated_unix = now_unix();
    push_state(&record, false)
}

/// Update the session label and persist immediately.
pub fn update_label(id: &str, label: Option<&str>) -> Result<SessionRecord, ErrorInfo> {
    let mut record = load(id)?;
    record.label = label.map(str::to_string);
    record.updated_unix = now_unix();
    push_state(&record, true)?;
    load(id)
}

/// Stop one active session after a successful final save. Keeps folder state
/// and project files for resume.
pub fn stop(id: &str) -> Result<SessionRecord, ErrorInfo> {
    let record = load(id)?;
    let folder = record.folder.clone();
    let probe = probe_watcher(&folder, id)?;
    let endpoint_pid = probe.endpoint.as_ref().map(|endpoint| endpoint.pid);
    let mut candidate_pids: Vec<u32> = Vec::new();
    if let Some(pid) = endpoint_pid {
        candidate_pids.push(pid);
    }
    match read_active_lock(&folder) {
        Ok(lock) if lock.id == id => {
            if let Some(pid) = lock.watcher_pid {
                if !candidate_pids.contains(&pid) {
                    candidate_pids.push(pid);
                }
            }
        }
        Ok(_) => {}
        Err(error) if error.code == ErrorCode::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut graceful = false;
    if let Some(endpoint) = probe.endpoint.as_ref() {
        let timeout = if probe.ping {
            Duration::from_secs(10)
        } else if probe.alive {
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
        if !timeout.is_zero()
            && request_watcher_shutdown(endpoint, timeout).is_ok()
        {
            graceful = true;
            if let Some(pid) = endpoint_pid {
                let _ = wait_process_exit(pid, Duration::from_secs(5));
            }
        }
    }

    for pid in &candidate_pids {
        if !process_alive(*pid) {
            continue;
        }
        if !process_matches_watcher(*pid, &folder, id) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "recorded watcher process {pid} could not be verified as this session's watcher; refusing to stop; the session was kept so the stop can be retried"
                ),
            ));
        }
        terminate_verified_watcher(&folder, id, *pid)?;
        if !wait_process_exit(*pid, Duration::from_secs(5)) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "session watcher process {pid} did not exit; the session was kept so the stop can be retried"
                ),
            ));
        }
    }

    if !graceful {
        // The watcher was dead or had to be terminated: recover by persisting
        // the last completed project document.
        recover_dead_session_state(&folder, id)?;
    }
    remove_watcher_endpoint_if_dead(&folder, id)?;

    let final_state = load_state_optional(&folder)?.unwrap_or_else(default_folder_state);
    let lock = read_active_lock(&folder)?;
    if lock.id != id {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session lock now belongs to session `{}`; refusing to finish stopping `{id}`",
                lock.id
            ),
        ));
    }
    let updated_record = build_record(
        &folder,
        id,
        &lock,
        &final_state,
        "stopped",
        record.watcher_pid,
    )?;
    if !remove_meta_file(&folder, None, ACTIVE_FILE)? {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            "session lock disappeared before stop completed".to_string(),
        ));
    }
    match std::fs::remove_file(index_path(id)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("remove session index", error)),
    }
    Ok(updated_record)
}

#[cfg(test)]
mod tests {
    use super::{
        ensure_within, generate_id, is_within, normalize_lexically, validate_id, MAX_ID_LEN,
    };
    use std::path::Path;

    fn temp_root(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-session-unit-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn session_ids_are_validated() {
        assert!(validate_id("session-1700000000-deadbeef").is_ok());
        assert!(validate_id("beta-1").is_ok());
        assert!(validate_id("a.b_c-d").is_ok());
        assert!(validate_id("").is_err());
        assert!(validate_id("..").is_err());
        assert!(validate_id("../escape").is_err());
        assert!(validate_id("a/../b").is_err());
        assert!(validate_id("with space").is_err());
        assert!(validate_id("with/slash").is_err());
        assert!(validate_id(&"a".repeat(MAX_ID_LEN)).is_ok());
        assert!(validate_id(&"a".repeat(MAX_ID_LEN + 1)).is_err());
    }

    #[test]
    fn generated_ids_have_the_documented_shape() {
        let id = generate_id(1_700_000_000);
        assert!(id.starts_with("session-1700000000-"));
        assert_eq!(id.len(), "session-1700000000-".len() + 8);
        assert!(validate_id(&id).is_ok());
        assert_ne!(generate_id(1_700_000_000), generate_id(1_700_000_000));
    }

    #[test]
    fn lexical_normalization_collapses_dot_segments() {
        let path = normalize_lexically(Path::new("a/./b/../c")).unwrap();
        assert_eq!(path, Path::new("a/c"));
        assert_eq!(normalize_lexically(Path::new("./")).unwrap(), Path::new("."));
        assert!(normalize_lexically(Path::new("..")).is_err());
    }

    #[test]
    fn containment_rejects_parent_escapes_and_accepts_children() {
        let root = temp_root("containment");
        let folder = root.join("session");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        let inside = ensure_within(&folder, &folder.join("nested").join("project")).unwrap();
        let canonical = super::canonical_folder(&folder).unwrap();
        assert!(is_within(&canonical, &inside));
        let _ = ensure_within(&folder, &root.join("outside")).unwrap_err();
        let _ = ensure_within(&folder, &folder.join("..").join("outside")).unwrap_err();
        let _ = ensure_within(&folder, Path::new("C:\\Windows\\System32")).unwrap_err();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn safe_directory_creation_rejects_symlink_ancestors() {
        use ninocut_core::ErrorCode;
        let root = temp_root("safe-dir");
        let folder = root.join("session");
        let outside = root.join("outside");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join("feedback")).unwrap();
        let error = super::create_dir_all_within(&folder, &folder.join("feedback"))
            .expect_err("symlinked nested directory rejected");
        assert_eq!(error.code, ErrorCode::InvalidState);
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        // Normal nested creation remains available.
        let created = super::create_dir_all_within(&folder, &folder.join("evidence/frame-000000"))
            .expect("create normal nested directory");
        assert!(created.is_dir());
        let _ = std::fs::remove_dir_all(root);
    }
}
