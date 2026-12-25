//! Read-only session discovery and path containment for daemon requests.
//!
//! Session records are owned by the CLI (ADR 0016): the global discovery
//! index maps an active session id to its folder, and the folder lock
//! `.ninocut/active.json` proves that the session still owns that folder.
//! The daemon does not mutate session state; it only verifies the same
//! on-disk contract before accepting project or render paths.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::{DaemonError, DaemonResult};

/// Schema identifier of one live session projection (ADR 0016).
pub const SESSION_SCHEMA: &str = "ninocut.session/v3";
/// Hidden directory inside a session project folder.
pub const SESSION_DIR: &str = ".ninocut";
/// Overrides the global discovery index directory.
pub const SESSIONS_DIR_ENV: &str = "NINOCUT_SESSIONS_DIR";
/// Maximum accepted session id length.
pub const MAX_ID_LEN: usize = 64;

#[derive(Debug, Deserialize)]
struct SessionIndexEntry {
    schema: String,
    id: String,
    folder: PathBuf,
}

#[derive(Debug, Deserialize)]
struct ActiveLock {
    schema: String,
    id: String,
}

/// A validated session folder or daemon workspace root that owns request paths.
#[derive(Debug, Clone)]
pub struct SessionScope {
    root: PathBuf,
    session_id: Option<String>,
}

impl SessionScope {
    /// Resolve the scope for a request: an active folder-owned session when
    /// `session_id` is present, otherwise the daemon process workspace folder.
    pub fn for_request(session_id: Option<&str>) -> DaemonResult<Self> {
        match session_id {
            Some(id) => Self::for_session(id),
            None => Self::workspace(),
        }
    }

    /// Load and verify one active session by id from the discovery index.
    pub fn for_session(id: &str) -> DaemonResult<Self> {
        let sessions_dir = sessions_dir();
        Self::for_session_in(&sessions_dir, id)
    }

    pub(crate) fn for_session_in(sessions_dir: &Path, id: &str) -> DaemonResult<Self> {
        validate_id(id)?;
        let index_path = sessions_dir.join(format!("{id}.json"));
        let raw = match std::fs::read_to_string(&index_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(DaemonError::not_found(format!(
                    "session `{id}` is not active; provide an active session ID from `ninocut session start --folder DIR` or `ninocut session list`"
                )));
            }
            Err(error) => {
                return Err(DaemonError::Session(format!(
                    "read session index `{id}`: {error}"
                )));
            }
        };
        let entry: SessionIndexEntry = serde_json::from_str(&raw).map_err(|error| {
            DaemonError::Session(format!("invalid session index `{id}`: {error}"))
        })?;
        if entry.schema != SESSION_SCHEMA || entry.id != id {
            return Err(DaemonError::Session(format!(
                "invalid session index `{id}`: unsupported schema or mismatched id"
            )));
        }
        let folder = canonical_folder(&entry.folder).map_err(|error| {
            DaemonError::Session(format!(
                "session `{id}` folder {} is unavailable: {error}",
                entry.folder.display()
            ))
        })?;
        if is_filesystem_root(&folder) {
            return Err(DaemonError::Session(format!(
                "session `{id}` folder must not be a filesystem root"
            )));
        }
        let lock_path = folder.join(SESSION_DIR).join("active.json");
        let raw = match std::fs::read_to_string(&lock_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(DaemonError::not_found(format!(
                    "session `{id}` is not active; folder {} has no active session lock",
                    folder.display()
                )));
            }
            Err(error) => {
                return Err(DaemonError::Session(format!(
                    "read session lock for `{id}`: {error}"
                )));
            }
        };
        let lock: ActiveLock = serde_json::from_str(&raw).map_err(|error| {
            DaemonError::Session(format!("invalid session lock for `{id}`: {error}"))
        })?;
        if lock.schema != SESSION_SCHEMA {
            return Err(DaemonError::Session(format!(
                "invalid session lock for `{id}`: unsupported schema `{}`",
                lock.schema
            )));
        }
        if lock.id != id {
            return Err(DaemonError::Session(format!(
                "session `{id}` does not own folder {}; the active lock belongs to session `{}`",
                folder.display(),
                lock.id
            )));
        }
        Ok(Self {
            root: folder,
            session_id: Some(id.to_string()),
        })
    }

    pub(crate) fn workspace() -> DaemonResult<Self> {
        let current = std::env::current_dir().map_err(|error| {
            DaemonError::invalid(format!("resolve daemon workspace directory: {error}"))
        })?;
        let canonical = std::fs::canonicalize(&current).map_err(|error| {
            DaemonError::invalid(format!("resolve daemon workspace directory: {error}"))
        })?;
        let root = display_path(&canonical);
        if is_filesystem_root(&root) {
            return Err(DaemonError::invalid(
                "the daemon workspace must not be a filesystem root; pass a session_id",
            ));
        }
        Ok(Self {
            root,
            session_id: None,
        })
    }

    /// Canonical folder that contains every path accepted for this request.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Selected session id, or `None` for a legacy workspace-scoped request.
    #[must_use]
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Resolve a request path against the scope root and require containment.
    pub fn resolve_path(&self, field: &str, candidate: &str) -> DaemonResult<PathBuf> {
        if candidate.trim().is_empty() {
            return Err(DaemonError::invalid(format!(
                "{field} path must not be empty"
            )));
        }
        let candidate_path = Path::new(candidate);
        let joined = if candidate_path.is_absolute() {
            candidate_path.to_path_buf()
        } else {
            self.root.join(candidate_path)
        };
        let normalized = normalize_lexically(&joined)?;
        let resolved = canonicalize_with_remainder(&normalized)?;
        if !is_within(&self.root, &resolved) {
            let owner = match &self.session_id {
                Some(id) => format!("session `{id}` folder"),
                None => "daemon workspace folder".to_string(),
            };
            return Err(DaemonError::Containment(format!(
                "{field} path {} is outside the {owner} {}",
                candidate,
                self.root.display()
            )));
        }
        Ok(resolved)
    }

    /// Resolve an output path; the output file itself must not be the scope root.
    pub fn resolve_output(&self, candidate: &str) -> DaemonResult<PathBuf> {
        let resolved = self.resolve_path("output", candidate)?;
        if resolved == self.root {
            return Err(DaemonError::invalid(
                "output path must not be the session/workspace folder itself",
            ));
        }
        Ok(resolved)
    }
}

/// Validate an explicit session id using the ADR 0016 rules.
pub fn validate_id(id: &str) -> DaemonResult<()> {
    let invalid = |reason: &str| {
        DaemonError::invalid(format!("invalid session id `{id}`: {reason}"))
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

/// Global discovery index directory, matching the CLI session store.
#[must_use]
pub fn sessions_dir() -> PathBuf {
    std::env::var_os(SESSIONS_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| ninocut_core::default_install_root().join("sessions"))
}

fn canonical_folder(folder: &Path) -> DaemonResult<PathBuf> {
    let canonical = std::fs::canonicalize(folder)
        .map_err(|error| DaemonError::invalid(format!("resolve session folder: {error}")))?;
    if !canonical.is_dir() {
        return Err(DaemonError::invalid(format!(
            "session folder is not a directory: {}",
            folder.display()
        )));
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

fn normalize_lexically(path: &Path) -> DaemonResult<PathBuf> {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                output.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    return Err(DaemonError::Containment(format!(
                        "path escapes its root: {}",
                        path.display()
                    )));
                }
            }
        }
    }
    if output.as_os_str().is_empty() {
        return Ok(PathBuf::from("."));
    }
    Ok(output)
}

fn canonicalize_with_remainder(path: &Path) -> DaemonResult<PathBuf> {
    let mut remainder: Vec<OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(base) => {
                let mut resolved = display_path(&base);
                for part in remainder.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(_) => {
                let Some(name) = current.file_name().map(std::ffi::OsStr::to_os_string) else {
                    return Err(DaemonError::invalid(format!(
                        "cannot resolve path: {}",
                        path.display()
                    )));
                };
                remainder.push(name);
                if !current.pop() {
                    return Err(DaemonError::invalid(format!(
                        "cannot resolve path: {}",
                        path.display()
                    )));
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{validate_id, SessionScope, SESSION_DIR, SESSION_SCHEMA};
    use crate::DaemonError;

    fn unique_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-daemon-session-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create temp root");
        root
    }

    fn write_session(sessions: &std::path::Path, folder: &std::path::Path, id: &str, lock_id: &str) {
        let index = serde_json::json!({
            "schema": SESSION_SCHEMA,
            "id": id,
            "folder": folder,
        });
        std::fs::create_dir_all(sessions).expect("create sessions dir");
        std::fs::write(
            sessions.join(format!("{id}.json")),
            serde_json::to_vec(&index).expect("index JSON"),
        )
        .expect("write index");
        let meta = folder.join(SESSION_DIR);
        std::fs::create_dir_all(&meta).expect("create session metadata");
        let lock = serde_json::json!({
            "schema": SESSION_SCHEMA,
            "id": lock_id,
        });
        std::fs::write(
            meta.join("active.json"),
            serde_json::to_vec(&lock).expect("lock JSON"),
        )
        .expect("write lock");
    }

    #[test]
    fn session_ids_follow_folder_session_rules() {
        assert!(validate_id("session-1").is_ok());
        assert!(validate_id("").is_err());
        assert!(validate_id("..").is_err());
        assert!(validate_id("a/b").is_err());
        assert!(validate_id("a b").is_err());
        assert!(validate_id(&"a".repeat(65)).is_err());
    }

    #[test]
    fn valid_session_rejects_outside_and_traversal_paths() {
        let root = unique_root("valid");
        let sessions = root.join("sessions");
        let folder = root.join("folder");
        std::fs::create_dir_all(&folder).expect("folder");
        write_session(&sessions, &folder, "session-valid", "session-valid");
        let scope = SessionScope::for_session_in(&sessions, "session-valid").expect("scope");
        assert!(scope.root().is_dir());
        assert_eq!(scope.session_id(), Some("session-valid"));
        let inside = folder.join("project.json");
        std::fs::write(&inside, b"{}").expect("project");
        let resolved = scope.resolve_path("project", "project.json").expect("inside");
        assert!(super::is_within(scope.root(), &resolved));

        let outside = root.join("outside.json");
        let error = scope.resolve_path("project", outside.to_str().expect("utf8"));
        assert!(matches!(error, Err(DaemonError::Containment(_))), "{error:?}");
        let error = scope.resolve_path("project", "../outside.json");
        assert!(matches!(error, Err(DaemonError::Containment(_))), "{error:?}");
        let output = scope.resolve_output("../outside.png");
        assert!(matches!(output, Err(DaemonError::Containment(_))), "{output:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_and_mismatched_sessions_are_rejected() {
        let root = unique_root("mismatch");
        let sessions = root.join("sessions");
        let folder = root.join("folder");
        std::fs::create_dir_all(&folder).expect("folder");
        write_session(&sessions, &folder, "session-a", "session-b");
        let error = SessionScope::for_session_in(&sessions, "session-a");
        assert!(matches!(error, Err(DaemonError::Session(_))), "{error:?}");
        let missing = SessionScope::for_session_in(&sessions, "session-missing");
        assert!(matches!(missing, Err(DaemonError::NotFound(_))), "{missing:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_rejected() {
        let root = unique_root("symlink");
        let sessions = root.join("sessions");
        let folder = root.join("folder");
        let outside = root.join("outside");
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::create_dir_all(&outside).expect("outside");
        write_session(&sessions, &folder, "session-link", "session-link");
        std::os::unix::fs::symlink(&outside, folder.join("escape")).expect("symlink");
        let scope = SessionScope::for_session_in(&sessions, "session-link").expect("scope");
        let error = scope.resolve_output("escape/out.png");
        assert!(matches!(error, Err(DaemonError::Containment(_))), "{error:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}
