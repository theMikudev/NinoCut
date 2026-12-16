//! Folder-scoped concurrent sessions (ADR 0011).
//!
//! A session record lives in `%LOCALAPPDATA%\NinoCut\sessions\<id>.json`
//! (override: `NINOCUT_SESSIONS_DIR`) and owns exactly one folder. Starting a
//! session never stops another one, and stopping a session removes only its
//! record, never the folder.
//!
//! The 1.0 single-project session file (`session.json`, override:
//! `NINOCUT_SESSION_FILE`) stays supported through the `legacy_*` helpers so
//! existing installations, tests, and scripts keep working.
//!
//! Project paths run inside the session folder through `ensure_within`: the
//! candidate is normalized lexically, every existing ancestor is canonicalized
//! so symlinks cannot escape, and the result must stay inside the session
//! folder. This covers `project create`, `project open`, and every explicit
//! `--project` passed to render, capture, inspect, or checkpoint while a store
//! session is selected. Commands without `--session-id` are not restricted.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use ninocut_core::{default_install_root, ErrorCode, ErrorInfo};
use ninocut_resource::AdaptiveConfig;

/// Schema identifier of one folder-scoped session record.
pub const SESSION_SCHEMA: &str = "ninocut.session/v2";

/// Schema identifier of the legacy single-project session file.
pub const LEGACY_SESSION_SCHEMA: &str = "ninocut.session/v1";

/// Overrides the session store directory.
pub const SESSIONS_DIR_ENV: &str = "NINOCUT_SESSIONS_DIR";

/// Overrides the legacy single-project session file.
pub const LEGACY_SESSION_FILE_ENV: &str = "NINOCUT_SESSION_FILE";

/// Maximum accepted session id length.
pub const MAX_ID_LEN: usize = 64;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One persisted folder-scoped session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// Always [`SESSION_SCHEMA`].
    pub schema: String,
    /// Stable session id; also the file stem of the record.
    pub id: String,
    /// Folder that owns this session's projects and outputs.
    pub folder: PathBuf,
    /// Currently opened project file, if any.
    #[serde(default)]
    pub project: Option<PathBuf>,
    /// Creation time in Unix seconds.
    pub created_unix: u64,
    /// Per-session adaptive resource limit configuration.
    #[serde(default)]
    pub resource_limit: AdaptiveConfig,
}

/// Stable, serializable projection of a session for CLI output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub folder: String,
    pub project: Option<String>,
    pub created_unix: u64,
    pub resource_limit: AdaptiveConfig,
}

impl SessionRecord {
    #[must_use]
    pub fn summary(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            folder: self.folder.display().to_string(),
            project: self
                .project
                .as_ref()
                .map(|path| path.display().to_string()),
            created_unix: self.created_unix,
            resource_limit: self.resource_limit.clone(),
        }
    }
}

/// Session store directory.
#[must_use]
pub fn sessions_dir() -> PathBuf {
    std::env::var_os(SESSIONS_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("sessions"))
}

/// Record path for a validated session id.
#[must_use]
fn session_file(id: &str) -> PathBuf {
    sessions_dir().join(format!("{id}.json"))
}

/// Current Unix time in whole seconds.
#[must_use]
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Validate an explicit session id: 1-64 characters of `[A-Za-z0-9._-]`,
/// and no `..` segment that could escape the store directory.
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
    format!(
        "session-{created_unix}-{:08x}",
        u32::from_le_bytes(bytes)
    )
}

/// Start a new folder-scoped session now with default auto limits.
#[allow(dead_code)]
pub fn start(folder: &Path, id: Option<&str>) -> Result<SessionRecord, ErrorInfo> {
    start_at(folder, id, now_unix())
}

/// Start a new folder-scoped session with explicit resource limit settings.
pub fn start_with_limit(
    folder: &Path,
    id: Option<&str>,
    resource_limit: AdaptiveConfig,
) -> Result<SessionRecord, ErrorInfo> {
    start_with_config(folder, id, now_unix(), resource_limit)
}

/// Start a new folder-scoped session with a caller-provided clock.
///
/// A new start always creates a new record; it never stops an existing session.
#[allow(dead_code)]
pub fn start_at(
    folder: &Path,
    id: Option<&str>,
    created_unix: u64,
) -> Result<SessionRecord, ErrorInfo> {
    start_with_config(folder, id, created_unix, AdaptiveConfig::default())
}

/// Start a new folder-scoped session with a caller-provided clock and limit.
pub fn start_with_config(
    folder: &Path,
    id: Option<&str>,
    created_unix: u64,
    resource_limit: AdaptiveConfig,
) -> Result<SessionRecord, ErrorInfo> {
    resource_limit.validate().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid session resource limit: {error}"),
        )
    })?;
    let folder = display_path(&canonical_folder(folder, true)?);
    let id = match id {
        Some(id) => {
            validate_id(id)?;
            if session_file(id).is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "session `{id}` already exists; a new start always creates a new session"
                    ),
                ));
            }
            id.to_string()
        }
        None => allocate_id(created_unix)?,
    };
    let record = SessionRecord {
        schema: SESSION_SCHEMA.to_string(),
        id,
        folder,
        project: None,
        created_unix,
        resource_limit,
    };
    save(&record)?;
    Ok(record)
}

fn allocate_id(created_unix: u64) -> Result<String, ErrorInfo> {
    for _ in 0..32 {
        let candidate = generate_id(created_unix);
        if !session_file(&candidate).is_file() {
            return Ok(candidate);
        }
    }
    Err(ErrorInfo::new(
        ErrorCode::Internal,
        "could not allocate a unique session id",
    ))
}

/// All live sessions, sorted by id and creation time.
pub fn list() -> Result<Vec<SessionRecord>, ErrorInfo> {
    let directory = sessions_dir();
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(ErrorInfo::io("read session directory", error)),
    };
    let mut records = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ErrorInfo::io("read session directory", error))?;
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
        let record = match read_record(&path) {
            Ok(record) => record,
            Err(error) => {
                eprintln!(
                    "warning: skipping unreadable session {}: {}",
                    path.display(),
                    error.message
                );
                continue;
            }
        };
        if record.id != stem {
            eprintln!(
                "warning: skipping session {} because its id does not match the file name",
                path.display()
            );
            continue;
        }
        records.push(record);
    }
    records.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then(left.created_unix.cmp(&right.created_unix))
    });
    Ok(records)
}

/// Load one live session by id.
pub fn load(id: &str) -> Result<SessionRecord, ErrorInfo> {
    validate_id(id)?;
    let path = session_file(id);
    if !path.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("session `{id}` was not found"),
        ));
    }
    read_record(&path)
}

/// Persist a session record atomically (temporary file plus rename).
pub fn save(record: &SessionRecord) -> Result<(), ErrorInfo> {
    validate_id(&record.id)?;
    let path = session_file(&record.id);
    let parent = path.parent().ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, "session record has no parent directory")
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| ErrorInfo::io("create session directory", error))?;
    let raw = serde_json::to_string_pretty(record)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{}.tmp-{}-{counter}",
        record.id,
        std::process::id()
    ));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(raw.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &path)
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(ErrorInfo::io("write session record", error));
    }
    Ok(())
}

/// Point a live session at a project file, or clear it with `None`.
pub fn set_project(id: &str, project: Option<&Path>) -> Result<SessionRecord, ErrorInfo> {
    let mut record = load(id)?;
    record.project = project.map(Path::to_path_buf);
    save(&record)?;
    Ok(record)
}

/// Stop one session by id. Only the record is removed; the folder is kept.
pub fn stop(id: &str) -> Result<SessionRecord, ErrorInfo> {
    let record = load(id)?;
    let path = session_file(&record.id);
    std::fs::remove_file(&path).map_err(|error| ErrorInfo::io("remove session record", error))?;
    Ok(record)
}

fn read_record(path: &Path) -> Result<SessionRecord, ErrorInfo> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| ErrorInfo::io("read session record", error))?;
    let record: SessionRecord = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid session record {}: {error}", path.display()),
        )
    })?;
    if record.schema != SESSION_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "unsupported session schema `{}` in {}",
                record.schema,
                path.display()
            ),
        ));
    }
    validate_id(&record.id).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "session record {} is invalid: {}",
                path.display(),
                error.message
            ),
        )
    })?;
    Ok(record)
}

/// Resolve `candidate` and require it to stay inside `folder`.
///
/// The candidate is normalized lexically first, then its deepest existing
/// ancestor is canonicalized so symlinks and junctions are followed before the
/// containment check.
pub fn ensure_within(folder: &Path, candidate: &Path) -> Result<PathBuf, ErrorInfo> {
    let folder = canonical_folder(folder, false)?;
    let resolved = resolve_contained(&folder, candidate)?;
    Ok(display_path(&resolved))
}

fn resolve_contained(folder: &Path, candidate: &Path) -> Result<PathBuf, ErrorInfo> {
    if candidate.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "path must not be empty",
        ));
    }
    let normalized = normalize_lexically(candidate)?;
    let resolved = canonicalize_with_remainder(&normalized)?;
    if is_within(folder, &resolved) {
        Ok(resolved)
    } else {
        Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "path {} is outside the session folder {}",
                candidate.display(),
                display_path(folder).display()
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
        // "." and "a/.." name the current directory.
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

fn canonical_folder(folder: &Path, create: bool) -> Result<PathBuf, ErrorInfo> {
    if create {
        std::fs::create_dir_all(folder)
            .map_err(|error| ErrorInfo::io("create session folder", error))?;
    }
    let canonical = std::fs::canonicalize(folder)
        .map_err(|error| ErrorInfo::io("resolve session folder", error))?;
    if !canonical.is_dir() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("session folder is not a directory: {}", folder.display()),
        ));
    }
    Ok(canonical)
}

/// Strip the Windows verbatim prefix so stored and printed paths stay readable.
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

/// Legacy single-project session file path (`ninocut.session/v1`).
#[must_use]
pub fn legacy_session_path() -> PathBuf {
    std::env::var_os(LEGACY_SESSION_FILE_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("session.json"))
}

#[derive(Debug, Serialize, Deserialize)]
struct LegacySession {
    schema: String,
    project: PathBuf,
}

/// Read the project file of the legacy single-session store.
pub fn read_legacy_project() -> Result<Option<PathBuf>, ErrorInfo> {
    let path = legacy_session_path();
    if !path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|error| ErrorInfo::io("read project session", error))?;
    let session: LegacySession = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid project session: {error}"),
        )
    })?;
    if session.schema != LEGACY_SESSION_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("unsupported session schema `{}`", session.schema),
        ));
    }
    Ok(Some(session.project))
}

/// Write the legacy single-session store for a project file.
pub fn write_legacy_project(project: &Path) -> Result<(), ErrorInfo> {
    let path = legacy_session_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ErrorInfo::io("create session directory", error))?;
    }
    let session = LegacySession {
        schema: LEGACY_SESSION_SCHEMA.to_string(),
        project: project.to_path_buf(),
    };
    let raw = serde_json::to_string_pretty(&session)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, error.to_string()))?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let temporary = path.with_extension(format!("json.{unique}.tmp"));
    std::fs::write(&temporary, raw)
        .map_err(|error| ErrorInfo::io("write project session", error))?;
    std::fs::rename(&temporary, &path)
        .map_err(|error| ErrorInfo::io("finish project session", error))
}

/// Remove the legacy single-session store; reports whether it existed.
pub fn clear_legacy_project() -> Result<bool, ErrorInfo> {
    let path = legacy_session_path();
    if path.is_file() {
        std::fs::remove_file(&path)
            .map_err(|error| ErrorInfo::io("remove project session", error))?;
        Ok(true)
    } else {
        Ok(false)
    }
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
        let canonical = super::display_path(&std::fs::canonicalize(&folder).unwrap());
        assert!(is_within(&canonical, &inside));
        let _ = ensure_within(&folder, &root.join("outside")).unwrap_err();
        let _ = ensure_within(&folder, &folder.join("..").join("outside")).unwrap_err();
        let _ = ensure_within(&folder, Path::new("C:\\Windows\\System32")).unwrap_err();
        let _ = std::fs::remove_dir_all(root);
    }
}