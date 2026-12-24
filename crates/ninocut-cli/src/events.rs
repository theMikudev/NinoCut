//! Live agent event stream (`ninocut events`).
//!
//! `events` is a read-only observer of existing local state: project/scene
//! files, folder-owned sessions and watcher state, the local engine daemon's
//! render job snapshot, and saved inspection reports/evidence manifests. It
//! never mutates projects or sessions, never starts background work, and never
//! uses any network endpoint other than the local loopback daemon already
//! configured for the CLI.
//!
//! Without `--follow` the command emits one bounded deterministic snapshot
//! (`ninocut.cli/v1` envelope whose `data.events` holds `ninocut.event/v1`
//! records). With `--follow --json` it emits one complete compact JSON event
//! record per stdout line, flushed per event, and writes diagnostics only to
//! stderr. Records contain no wall-clock timestamps or randomness; sequence
//! numbers increase monotonically per stream starting at `--since + 1`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ninocut_core::{ErrorCode, ErrorInfo};
use ninocut_daemon::Request;
use ninocut_engine::{Project, PROJECT_SCHEMA};
use ninocut_scene::{ContentHash, Scene, SceneError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::output::Output;
use crate::session::{self, SessionRecord};

const EVENT_SCHEMA: &str = "ninocut.event/v1";
const DEFAULT_INTERVAL_MS: u64 = 500;
const MIN_INTERVAL_MS: u64 = 25;
const MAX_INTERVAL_MS: u64 = 60_000;
const MAX_EVENTS_LIMIT: u64 = 1_000_000;
const SNAPSHOT_MAX_EVENTS: usize = 256;
const MAX_PROJECT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_INSPECT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SESSIONS: usize = 64;
const MAX_INSPECT_SOURCES: usize = 32;
const MAX_INSPECT_RECORDS_PER_SOURCE: usize = 256;
const MAX_EVIDENCE_MANIFESTS: usize = 32;

// ---------------------------------------------------------------------------
// Event records and payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EventRecord {
    schema: String,
    sequence: u64,
    event: String,
    source: String,
    payload: Value,
}

fn make_event<T: Serialize>(
    sequence: u64,
    event: &str,
    source: &str,
    payload: &T,
) -> Result<EventRecord, ErrorInfo> {
    let payload = serde_json::to_value(payload)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize event payload: {error}")))?;
    let record = EventRecord {
        schema: EVENT_SCHEMA.to_string(),
        sequence,
        event: event.to_string(),
        source: source.to_string(),
        payload,
    };
    let value = serde_json::to_value(&record)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize event record: {error}")))?;
    ninocut_schemas::validate_document("event", &value).map_err(|error| {
        ErrorInfo::new(ErrorCode::Internal, format!("event schema violation: {error}"))
    })?;
    Ok(record)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ProjectObservation {
    exists: bool,
    valid: bool,
    revision: Option<String>,
    scene_hash: Option<String>,
    byte_length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ProjectUpdatedPayload {
    path: String,
    exists: bool,
    valid: bool,
    revision: Option<String>,
    scene_hash: Option<String>,
    byte_length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SessionUpdatedPayload {
    session_id: String,
    folder: String,
    label: Option<String>,
    project: Option<String>,
    project_file: Option<String>,
    status: String,
    seq: u64,
    project_hash: Option<String>,
    watcher_pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct RenderPayload {
    job_id: String,
    project: String,
    output: String,
    state: String,
    progress: f32,
    message: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct InspectWarningPayload {
    path: String,
    source: String,
    kind: String,
    frame: Option<u64>,
    severity: String,
    code: String,
    message: String,
    node: Option<String>,
}

enum EventSpec {
    Project(ProjectUpdatedPayload),
    Session(SessionUpdatedPayload),
    Render(&'static str, RenderPayload),
    Inspect(InspectWarningPayload),
}

impl EventSpec {
    fn into_record(self, sequence: u64) -> Result<EventRecord, ErrorInfo> {
        match self {
            Self::Project(payload) => make_event(sequence, "project.updated", "project", &payload),
            Self::Session(payload) => make_event(sequence, "session.updated", "session", &payload),
            Self::Render(event, payload) => make_event(sequence, event, "daemon", &payload),
            Self::Inspect(payload) => make_event(sequence, "inspect.warning", "inspect", &payload),
        }
    }
}

// ---------------------------------------------------------------------------
// Path, hashing, and project observation helpers
// ---------------------------------------------------------------------------

fn canonical_display_path(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        if let Some(text) = resolved.to_str() {
            if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
                return PathBuf::from(format!("\\\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix("\\\\?\\") {
                return PathBuf::from(rest);
            }
        }
    }
    resolved
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn skip_json_whitespace(bytes: &[u8], index: &mut usize) {
    while matches!(bytes.get(*index), Some(b' ' | b'\n' | b'\r' | b'\t')) {
        *index += 1;
    }
}

/// Parse one JSON string token without allocating. Returns byte offsets of the
/// content between the quotes and whether it contains escapes.
fn parse_json_string_token(bytes: &[u8], index: &mut usize) -> Option<(usize, usize, bool)> {
    if bytes.get(*index) != Some(&b'"') {
        return None;
    }
    *index += 1;
    let start = *index;
    let mut escaped = false;
    while let Some(&byte) = bytes.get(*index) {
        match byte {
            b'"' => {
                let end = *index;
                *index += 1;
                return Some((start, end, escaped));
            }
            b'\\' => {
                escaped = true;
                *index += 1;
                match *bytes.get(*index)? {
                    b'u' => {
                        *index += 1;
                        for _ in 0..4 {
                            if !bytes.get(*index)?.is_ascii_hexdigit() {
                                return None;
                            }
                            *index += 1;
                        }
                    }
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                        *index += 1;
                    }
                    _ => return None,
                }
            }
            0..=0x1f => return None,
            _ => *index += 1,
        }
    }
    None
}

fn skip_json_value(bytes: &[u8], index: &mut usize) -> Option<()> {
    skip_json_whitespace(bytes, index);
    match *bytes.get(*index)? {
        b'"' => {
            parse_json_string_token(bytes, index)?;
            Some(())
        }
        b'{' => {
            *index += 1;
            skip_json_whitespace(bytes, index);
            if bytes.get(*index) == Some(&b'}') {
                *index += 1;
                return Some(());
            }
            loop {
                skip_json_whitespace(bytes, index);
                parse_json_string_token(bytes, index)?;
                skip_json_whitespace(bytes, index);
                if bytes.get(*index) != Some(&b':') {
                    return None;
                }
                *index += 1;
                skip_json_value(bytes, index)?;
                skip_json_whitespace(bytes, index);
                match bytes.get(*index)? {
                    b',' => *index += 1,
                    b'}' => {
                        *index += 1;
                        return Some(());
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            *index += 1;
            skip_json_whitespace(bytes, index);
            if bytes.get(*index) == Some(&b']') {
                *index += 1;
                return Some(());
            }
            loop {
                skip_json_value(bytes, index)?;
                skip_json_whitespace(bytes, index);
                match bytes.get(*index)? {
                    b',' => *index += 1,
                    b']' => {
                        *index += 1;
                        return Some(());
                    }
                    _ => return None,
                }
            }
        }
        b't' => {
            let end = (*index).checked_add(4)?;
            if bytes.get(*index..end) != Some(&b"true"[..]) {
                return None;
            }
            *index = end;
            Some(())
        }
        b'f' => {
            let end = (*index).checked_add(5)?;
            if bytes.get(*index..end) != Some(&b"false"[..]) {
                return None;
            }
            *index = end;
            Some(())
        }
        b'n' => {
            let end = (*index).checked_add(4)?;
            if bytes.get(*index..end) != Some(&b"null"[..]) {
                return None;
            }
            *index = end;
            Some(())
        }
        b'-' | b'0'..=b'9' => {
            while matches!(
                bytes.get(*index),
                Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            ) {
                *index += 1;
            }
            Some(())
        }
        _ => None,
    }
}

/// Lightweight top-level schema probe. Returns `None` when the document needs
/// the normal serde parser fallback (malformed JSON, escaped schema keys/values,
/// or unusual top-level shapes).
fn peek_top_level_schema(raw: &str) -> Option<Option<&str>> {
    let bytes = raw.as_bytes();
    let mut index = 0usize;
    skip_json_whitespace(bytes, &mut index);
    if bytes.get(index) != Some(&b'{') {
        return None;
    }
    index += 1;
    let mut schema = None;
    loop {
        skip_json_whitespace(bytes, &mut index);
        match bytes.get(index) {
            Some(b'}') => {
                index += 1;
                skip_json_whitespace(bytes, &mut index);
                return (index == bytes.len()).then_some(schema);
            }
            Some(b'"') => {}
            _ => return None,
        }
        let (key_start, key_end, key_escaped) = parse_json_string_token(bytes, &mut index)?;
        if key_escaped {
            return None;
        }
        let key = &raw[key_start..key_end];
        skip_json_whitespace(bytes, &mut index);
        if bytes.get(index) != Some(&b':') {
            return None;
        }
        index += 1;
        if key == "schema" {
            skip_json_whitespace(bytes, &mut index);
            let (value_start, value_end, value_escaped) =
                parse_json_string_token(bytes, &mut index)?;
            if value_escaped {
                return None;
            }
            schema = Some(&raw[value_start..value_end]);
        } else {
            skip_json_value(bytes, &mut index)?;
        }
        skip_json_whitespace(bytes, &mut index);
        match bytes.get(index) {
            Some(b',') => index += 1,
            Some(b'}') => {
                index += 1;
                skip_json_whitespace(bytes, &mut index);
                return (index == bytes.len()).then_some(schema);
            }
            _ => return None,
        }
    }
}

fn validated_scene_hash(scene: &Scene, label: &str, path: &Path) -> Result<String, ErrorInfo> {
    let bytes = serde_json::to_vec(scene).map_err(|error| {
        let error = SceneError::Serialization {
            message: error.to_string(),
        };
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} for {}: {error}", path.display()),
        )
    })?;
    Ok(ContentHash::of(&bytes).to_hex())
}

fn parse_scene_hash(bytes: &[u8], path: &Path) -> Result<String, ErrorInfo> {
    let raw = std::str::from_utf8(bytes).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid project or scene document {}: {error}", path.display()),
        )
    })?;
    match peek_top_level_schema(raw) {
        Some(Some(schema)) if schema == PROJECT_SCHEMA => {
            let project = Project::from_json(raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid project document {}: {error}", path.display()),
                )
            })?;
            validated_scene_hash(&project.scene, "project scene hash failed", path)
        }
        Some(_) => {
            let scene = Scene::from_json(raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid scene document {}: {error}", path.display()),
                )
            })?;
            validated_scene_hash(&scene, "scene hash failed", path)
        }
        None => {
            let value: Value = serde_json::from_str(raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid JSON document {}: {error}", path.display()),
                )
            })?;
            let schema = value
                .get("schema")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if schema == PROJECT_SCHEMA {
                let project = Project::from_json(raw).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid project document {}: {error}", path.display()),
                    )
                })?;
                validated_scene_hash(&project.scene, "project scene hash failed", path)
            } else {
                let scene = Scene::from_json(raw).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid scene document {}: {error}", path.display()),
                    )
                })?;
                validated_scene_hash(&scene, "scene hash failed", path)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectFileFingerprint {
    len: u64,
    modified: Option<SystemTime>,
    regular_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObservedProject {
    fingerprint: Option<ProjectFileFingerprint>,
    observation: ProjectObservation,
}

fn project_file_fingerprint(metadata: &std::fs::Metadata) -> ProjectFileFingerprint {
    ProjectFileFingerprint {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        regular_file: metadata.is_file(),
    }
}

fn missing_project_observation() -> ProjectObservation {
    ProjectObservation {
        exists: false,
        valid: false,
        revision: None,
        scene_hash: None,
        byte_length: 0,
    }
}

fn validate_project_file(path: &Path) -> Result<ObservedProject, ErrorInfo> {
    let metadata = std::fs::metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ErrorInfo::new(
            ErrorCode::NotFound,
            format!("project file does not exist: {}", path.display()),
        ),
        _ => ErrorInfo::io("inspect project file", error),
    })?;
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("project file does not exist: {}", path.display()),
        ));
    }
    if metadata.len() > MAX_PROJECT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "project file {} exceeds the 64 MiB event-observation limit",
                path.display()
            ),
        ));
    }
    let fingerprint = Some(project_file_fingerprint(&metadata));
    let bytes = std::fs::read(path).map_err(|error| ErrorInfo::io("read project file", error))?;
    let revision = sha256_hex(&bytes);
    let scene_hash = parse_scene_hash(&bytes, path)?;
    Ok(ObservedProject {
        fingerprint,
        observation: ProjectObservation {
            exists: true,
            valid: true,
            revision: Some(revision),
            scene_hash: Some(scene_hash),
            byte_length: bytes.len() as u64,
        },
    })
}

fn observe_project_with_metadata(path: &Path, metadata: std::fs::Metadata) -> ObservedProject {
    let fingerprint = Some(project_file_fingerprint(&metadata));
    if !metadata.is_file() {
        return ObservedProject {
            fingerprint,
            observation: missing_project_observation(),
        };
    }
    if metadata.len() > MAX_PROJECT_BYTES {
        return ObservedProject {
            fingerprint,
            observation: ProjectObservation {
                exists: true,
                valid: false,
                revision: None,
                scene_hash: None,
                byte_length: metadata.len(),
            },
        };
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(_) => {
            return ObservedProject {
                fingerprint,
                observation: ProjectObservation {
                    exists: true,
                    valid: false,
                    revision: None,
                    scene_hash: None,
                    byte_length: metadata.len(),
                },
            }
        }
    };
    let revision = sha256_hex(&bytes);
    let valid_hash = parse_scene_hash(&bytes, path).ok();
    let valid = valid_hash.is_some();
    ObservedProject {
        fingerprint,
        observation: ProjectObservation {
            exists: true,
            valid,
            revision: Some(revision),
            scene_hash: valid_hash,
            byte_length: bytes.len() as u64,
        },
    }
}

fn observe_project(path: &Path) -> ObservedProject {
    match std::fs::metadata(path) {
        Ok(metadata) => observe_project_with_metadata(path, metadata),
        Err(_) => ObservedProject {
            fingerprint: None,
            observation: missing_project_observation(),
        },
    }
}

/// Filesystems can round modification timestamps to a coarse clock tick, so
/// two same-size writes in quick succession may share a metadata fingerprint.
/// Re-check content only while the recorded timestamp is fresh; once it ages
/// past this window steady-state polls rely only on the metadata fingerprint.
const RECENT_MODIFICATION_RECHECK_WINDOW: Duration = Duration::from_secs(2);

fn fingerprint_is_recently_modified(fingerprint: &ProjectFileFingerprint) -> bool {
    match fingerprint.modified {
        Some(modified) => match SystemTime::now().duration_since(modified) {
            Ok(age) => age <= RECENT_MODIFICATION_RECHECK_WINDOW,
            Err(_) => true,
        },
        None => true,
    }
}

/// Reuse the previous observation without reading, hashing, or parsing when
/// the file's cheap metadata fingerprint is unchanged. Any metadata difference
/// (including disappearing, reappearing, or size changes) falls back to a full
/// observation. Freshly modified fingerprints also fall back to a full
/// observation to close the same-size coarse-timestamp race, preserving the
/// same payloads and reliable change detection.
fn observe_project_cached(path: &Path, previous: &ObservedProject) -> ObservedProject {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => {
            if previous.fingerprint.is_none() && previous.observation == missing_project_observation() {
                return previous.clone();
            }
            return ObservedProject {
                fingerprint: None,
                observation: missing_project_observation(),
            };
        }
    };
    let fingerprint = project_file_fingerprint(&metadata);
    if previous.fingerprint.as_ref() == Some(&fingerprint)
        && !fingerprint_is_recently_modified(&fingerprint)
    {
        return previous.clone();
    }
    observe_project_with_metadata(path, metadata)
}

fn project_payload(path: &str, observation: &ProjectObservation) -> ProjectUpdatedPayload {
    ProjectUpdatedPayload {
        path: path.to_string(),
        exists: observation.exists,
        valid: observation.valid,
        revision: observation.revision.clone(),
        scene_hash: observation.scene_hash.clone(),
        byte_length: observation.byte_length,
    }
}

// ---------------------------------------------------------------------------
// Session observation helpers
// ---------------------------------------------------------------------------

fn session_payload(record: &SessionRecord) -> SessionUpdatedPayload {
    SessionUpdatedPayload {
        session_id: record.id.clone(),
        folder: record.folder.display().to_string(),
        label: record.label.clone(),
        project: record.project.as_ref().map(|path| path.display().to_string()),
        project_file: record.project_file.as_ref().map(|path| path.display().to_string()),
        status: record.status.clone(),
        seq: record.seq,
        project_hash: record.project_hash.clone(),
        watcher_pid: record.watcher_pid,
    }
}

enum SessionScope {
    One(String),
    All,
}

fn load_sessions_for_scope(scope: &SessionScope) -> Result<Vec<SessionRecord>, ErrorInfo> {
    match scope {
        SessionScope::One(id) => Ok(vec![session::load(id)?]),
        SessionScope::All => {
            let (records, _unavailable) = session::list_with_unavailable()?;
            Ok(records.into_iter().take(MAX_SESSIONS).collect())
        }
    }
}

// ---------------------------------------------------------------------------
// Daemon render job observation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct DaemonStatusRaw {
    #[serde(default)]
    pid: u64,
    #[serde(default)]
    job: Option<DaemonJobStatus>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct DaemonJobStatus {
    id: String,
    project: String,
    output: String,
    state: String,
    #[serde(default)]
    progress: f32,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct DaemonObservation {
    pid: u64,
    job: Option<DaemonJobStatus>,
}

fn job_state_known(state: &str) -> bool {
    matches!(state, "queued" | "running" | "completed" | "failed" | "stopped")
}

fn observe_daemon(strict: bool) -> Result<Option<DaemonObservation>, ErrorInfo> {
    let endpoint = crate::daemon_endpoint_path();
    if !endpoint.is_file() {
        return Ok(None);
    }
    if let Err(error) = crate::read_daemon_endpoint() {
        if strict {
            return Err(error);
        }
        return Ok(None);
    }
    let value = match crate::daemon_request_with_timeout(
        Request::Status,
        Duration::from_millis(750),
    ) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let raw: DaemonStatusRaw = match serde_json::from_value(value) {
        Ok(raw) => raw,
        Err(error) => {
            if strict {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("invalid daemon status response: {error}"),
                ));
            }
            return Ok(None);
        }
    };
    if let Some(job) = &raw.job {
        if job.id.is_empty() || !job_state_known(&job.state) {
            if strict {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("invalid daemon job snapshot: id={:?} state={:?}", job.id, job.state),
                ));
            }
            return Ok(None);
        }
    }
    Ok(Some(DaemonObservation {
        pid: raw.pid,
        job: raw.job,
    }))
}

fn render_payload(job: &DaemonJobStatus) -> RenderPayload {
    RenderPayload {
        job_id: job.id.clone(),
        project: job.project.clone(),
        output: job.output.clone(),
        state: job.state.clone(),
        progress: job.progress,
        message: job.message.clone(),
        error: job.error.clone(),
    }
}

fn terminal_event_for_state(state: &str) -> Option<&'static str> {
    match state {
        "completed" => Some("render.completed"),
        "failed" => Some("render.failed"),
        "stopped" => Some("render.cancelled"),
        _ => None,
    }
}

fn first_job_event(job: &DaemonJobStatus) -> &'static str {
    terminal_event_for_state(&job.state).unwrap_or("render.started")
}

fn current_job_event(job: &DaemonJobStatus) -> &'static str {
    match job.state.as_str() {
        "queued" => "render.started",
        "running" => {
            if job.progress > 0.0 {
                "render.progress"
            } else {
                "render.started"
            }
        }
        "completed" => "render.completed",
        "failed" => "render.failed",
        "stopped" => "render.cancelled",
        _ => "render.progress",
    }
}

fn diff_daemon(
    previous: Option<&DaemonObservation>,
    current: &DaemonObservation,
) -> Vec<(&'static str, RenderPayload)> {
    let mut events = Vec::new();
    let Some(job) = current.job.as_ref() else {
        return events;
    };
    let previous_job = previous.and_then(|observation| {
        if observation.pid == current.pid {
            observation.job.as_ref()
        } else {
            None
        }
    });
    match previous_job {
        None => {
            events.push((first_job_event(job), render_payload(job)));
        }
        Some(previous) if previous.id != job.id => {
            events.push((first_job_event(job), render_payload(job)));
        }
        Some(previous) => {
            if terminal_event_for_state(&previous.state).is_some() {
                // A terminal job stays terminal; never emit duplicate completion events.
            } else if let Some(event) = terminal_event_for_state(&job.state) {
                events.push((event, render_payload(job)));
            } else if job.state == "running"
                && (previous.state != job.state
                    || previous.progress != job.progress
                    || previous.message != job.message)
            {
                events.push(("render.progress", render_payload(job)));
            }
        }
    }
    events
}

// ---------------------------------------------------------------------------
// Inspect report and evidence manifest observation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InspectSourceKind {
    InspectionReport,
    EvidenceFile,
    EvidenceDir,
}

#[derive(Debug, Clone)]
struct ResolvedInspectSource {
    kind: InspectSourceKind,
    path: PathBuf,
    display: String,
    baseline: Vec<InspectWarningPayload>,
    baseline_truncated: bool,
}

fn read_json_file(path: &Path, label: &str) -> Result<Value, ErrorInfo> {
    let metadata = std::fs::metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ErrorInfo::new(
            ErrorCode::NotFound,
            format!("{label} does not exist: {}", path.display()),
        ),
        _ => ErrorInfo::io("inspect input file", error),
    })?;
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} path must be a file: {}", path.display()),
        ));
    }
    if metadata.len() > MAX_INSPECT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} {} exceeds the 16 MiB event-observation limit",
                path.display()
            ),
        ));
    }
    let raw = std::fs::read_to_string(path).map_err(|error| ErrorInfo::io("read input file", error))?;
    serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid JSON in {label} {}: {error}", path.display()),
        )
    })
}

fn string_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn extract_inspection_warnings(
    path: &str,
    value: &Value,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    ninocut_schemas::validate_document("inspection-report", value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid inspection report {path}: {error}"),
        )
    })?;
    let report_frame = value.get("frame").and_then(Value::as_u64);
    let mut warnings = Vec::new();
    let mut truncated = false;
    if let Some(items) = value.get("warnings").and_then(Value::as_array) {
        for item in items {
            if warnings.len() >= MAX_INSPECT_RECORDS_PER_SOURCE {
                truncated = true;
                break;
            }
            warnings.push(InspectWarningPayload {
                path: path.to_string(),
                source: "inspection_report".to_string(),
                kind: "render_warning".to_string(),
                frame: report_frame,
                severity: "warning".to_string(),
                code: string_field(item, "code"),
                message: string_field(item, "message"),
                node: item
                    .get("node")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    if let Some(issues) = value.pointer("/feedback/issues").and_then(Value::as_array) {
        for issue in issues {
            if warnings.len() >= MAX_INSPECT_RECORDS_PER_SOURCE {
                truncated = true;
                break;
            }
            warnings.push(InspectWarningPayload {
                path: path.to_string(),
                source: "inspection_report".to_string(),
                kind: "feedback_issue".to_string(),
                frame: issue
                    .get("frame")
                    .and_then(Value::as_u64)
                    .or(report_frame),
                severity: issue
                    .get("severity")
                    .and_then(Value::as_str)
                    .unwrap_or("warning")
                    .to_string(),
                code: string_field(issue, "code"),
                message: string_field(issue, "message"),
                node: issue
                    .get("node")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    Ok((warnings, truncated))
}

fn extract_evidence_warnings(
    path: &str,
    value: &Value,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    ninocut_schemas::validate_document("evidence", value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid evidence manifest {path}: {error}"),
        )
    })?;
    let frame = value.get("frame_index").and_then(Value::as_u64);
    let mut warnings = Vec::new();
    let mut truncated = false;
    for (array_key, kind) in [("crops", "evidence_crop"), ("skipped", "evidence_skipped")] {
        if let Some(items) = value.get(array_key).and_then(Value::as_array) {
            for item in items {
                if warnings.len() >= MAX_INSPECT_RECORDS_PER_SOURCE {
                    truncated = true;
                    break;
                }
                warnings.push(InspectWarningPayload {
                    path: path.to_string(),
                    source: "evidence_manifest".to_string(),
                    kind: kind.to_string(),
                    frame,
                    severity: item
                        .get("severity")
                        .and_then(Value::as_str)
                        .unwrap_or("warning")
                        .to_string(),
                    code: string_field(item, "code"),
                    message: string_field(item, "message"),
                    node: item
                        .get("object_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
        }
    }
    Ok((warnings, truncated))
}

fn load_inspect_report(
    path: &Path,
    display: &str,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    let value = read_json_file(path, "inspection report")?;
    extract_inspection_warnings(display, &value)
}

fn load_evidence_manifest_file(
    path: &Path,
    display: &str,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    let value = read_json_file(path, "evidence manifest")?;
    extract_evidence_warnings(display, &value)
}

fn discover_evidence_manifests(root: &Path) -> Result<Vec<PathBuf>, ErrorInfo> {
    let mut manifests = Vec::new();
    let mut visited = 0usize;
    walk_evidence_dir(root, 0, &mut visited, &mut manifests)?;
    manifests.sort();
    Ok(manifests)
}

fn walk_evidence_dir(
    dir: &Path,
    depth: usize,
    visited: &mut usize,
    manifests: &mut Vec<PathBuf>,
) -> Result<(), ErrorInfo> {
    if depth > 3 || *visited >= 512 || manifests.len() > MAX_EVIDENCE_MANIFESTS {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|error| ErrorInfo::io("read evidence directory", error))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        if *visited >= 512 {
            break;
        }
        let entry = entry.map_err(|error| ErrorInfo::io("read evidence directory entry", error))?;
        *visited += 1;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        if manifests.len() > MAX_EVIDENCE_MANIFESTS {
            break;
        }
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_dir() {
            walk_evidence_dir(&path, depth + 1, visited, manifests)?;
        } else if metadata.file_type().is_file()
            && path.file_name().and_then(|name| name.to_str()) == Some("evidence.json")
        {
            manifests.push(path);
        }
    }
    Ok(())
}

fn validate_evidence_dir(
    dir: &Path,
    display: &str,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    let manifests = discover_evidence_manifests(dir)?;
    if manifests.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("no evidence.json manifest found under {display}"),
        ));
    }
    let mut warnings = Vec::new();
    let mut truncated = manifests.len() > MAX_EVIDENCE_MANIFESTS;
    for manifest in manifests.iter().take(MAX_EVIDENCE_MANIFESTS) {
        let manifest_path = canonical_display_path(manifest);
        let manifest_display = manifest_path.display().to_string();
        let (mut items, source_truncated) =
            load_evidence_manifest_file(&manifest_path, &manifest_display)?;
        truncated |= source_truncated;
        warnings.append(&mut items);
    }
    if warnings.len() > MAX_INSPECT_RECORDS_PER_SOURCE {
        warnings.truncate(MAX_INSPECT_RECORDS_PER_SOURCE);
        truncated = true;
    }
    Ok((warnings, truncated))
}

fn rescan_evidence_dir(dir: &Path) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    let manifests = discover_evidence_manifests(dir)?;
    let mut warnings = Vec::new();
    let mut truncated = manifests.len() > MAX_EVIDENCE_MANIFESTS;
    for manifest in manifests.iter().take(MAX_EVIDENCE_MANIFESTS) {
        let manifest_path = canonical_display_path(manifest);
        let manifest_display = manifest_path.display().to_string();
        let (mut items, source_truncated) =
            load_evidence_manifest_file(&manifest_path, &manifest_display)?;
        truncated |= source_truncated;
        warnings.append(&mut items);
    }
    if warnings.len() > MAX_INSPECT_RECORDS_PER_SOURCE {
        warnings.truncate(MAX_INSPECT_RECORDS_PER_SOURCE);
        truncated = true;
    }
    Ok((warnings, truncated))
}

fn read_source_current(
    source: &ResolvedInspectSource,
) -> Result<(Vec<InspectWarningPayload>, bool), ErrorInfo> {
    match source.kind {
        InspectSourceKind::InspectionReport => load_inspect_report(&source.path, &source.display),
        InspectSourceKind::EvidenceFile => load_evidence_manifest_file(&source.path, &source.display),
        InspectSourceKind::EvidenceDir => rescan_evidence_dir(&source.path),
    }
}

fn inspect_key(warning: &InspectWarningPayload) -> String {
    let frame = warning
        .frame
        .map_or_else(|| "null".to_string(), |value| value.to_string());
    let node = warning.node.as_deref().unwrap_or("\u{0}");
    format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        warning.path,
        warning.source,
        warning.kind,
        frame,
        warning.severity,
        warning.code,
        warning.message,
        node
    )
}

// ---------------------------------------------------------------------------
// Source resolution
// ---------------------------------------------------------------------------

struct ResolvedSources {
    scope: SessionScope,
    explicit_project: Option<(PathBuf, String, ObservedProject)>,
    inspect_sources: Vec<ResolvedInspectSource>,
    truncated_hint: bool,
}

fn resolve_explicit_project(
    path: &Path,
    session_folder: Option<&Path>,
) -> Result<(PathBuf, String, ObservedProject), ErrorInfo> {
    if path.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--project path must not be empty",
        ));
    }
    let resolved = match session_folder {
        Some(folder) => {
            let candidate = session::ensure_within(folder, path)?;
            let file = if candidate.is_dir() {
                session::ensure_within(folder, &candidate.join("project.json"))?
            } else {
                candidate
            };
            if !file.is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("project file does not exist: {}", file.display()),
                ));
            }
            file
        }
        None => {
            let file = if path.is_dir() {
                path.join("project.json")
            } else {
                path.to_path_buf()
            };
            if !file.is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("project file does not exist: {}", file.display()),
                ));
            }
            canonical_display_path(&file)
        }
    };
    let canonical = canonical_display_path(&resolved);
    let display = canonical.display().to_string();
    let observation = validate_project_file(&canonical)?;
    Ok((canonical, display, observation))
}

fn resolve_local_path(
    path: &Path,
    session_folder: Option<&Path>,
    label: &str,
) -> Result<(PathBuf, String), ErrorInfo> {
    if path.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} path must not be empty"),
        ));
    }
    let resolved = match session_folder {
        Some(folder) => session::ensure_within(folder, path)?,
        None => {
            if !path.exists() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("{label} does not exist: {}", path.display()),
                ));
            }
            canonical_display_path(path)
        }
    };
    if !resolved.exists() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("{label} does not exist: {}", resolved.display()),
        ));
    }
    let canonical = canonical_display_path(&resolved);
    let display = canonical.display().to_string();
    Ok((canonical, display))
}

fn resolve_sources(
    project: Option<PathBuf>,
    inspect_paths: &[PathBuf],
    evidence_paths: &[PathBuf],
    session_id: Option<&str>,
) -> Result<ResolvedSources, ErrorInfo> {
    let (scope, session_folder) = match session_id {
        Some(id) => {
            let record = session::load(id)?;
            (SessionScope::One(id.to_string()), Some(record.folder))
        }
        None => (SessionScope::All, None),
    };
    let explicit_project = match project {
        Some(path) => Some(resolve_explicit_project(&path, session_folder.as_deref())?),
        None => None,
    };
    let mut inspect_sources = Vec::new();
    let mut seen_sources: BTreeSet<(InspectSourceKind, String)> = BTreeSet::new();
    let mut truncated_hint = false;
    for path in inspect_paths {
        let (resolved, display) = resolve_local_path(path, session_folder.as_deref(), "inspection report")?;
        if resolved.is_dir() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("inspection report path must be a file: {display}"),
            ));
        }
        if !seen_sources.insert((InspectSourceKind::InspectionReport, display.clone())) {
            continue;
        }
        let (baseline, truncated) = load_inspect_report(&resolved, &display)?;
        truncated_hint |= truncated;
        inspect_sources.push(ResolvedInspectSource {
            kind: InspectSourceKind::InspectionReport,
            path: resolved,
            display,
            baseline,
            baseline_truncated: truncated,
        });
    }
    for path in evidence_paths {
        let (resolved, display) = resolve_local_path(path, session_folder.as_deref(), "evidence path")?;
        if resolved.is_file() {
            if !seen_sources.insert((InspectSourceKind::EvidenceFile, display.clone())) {
                continue;
            }
            let (baseline, truncated) = load_evidence_manifest_file(&resolved, &display)?;
            truncated_hint |= truncated;
            inspect_sources.push(ResolvedInspectSource {
                kind: InspectSourceKind::EvidenceFile,
                path: resolved,
                display,
                baseline,
                baseline_truncated: truncated,
            });
        } else if resolved.is_dir() {
            if !seen_sources.insert((InspectSourceKind::EvidenceDir, display.clone())) {
                continue;
            }
            let (baseline, truncated) = validate_evidence_dir(&resolved, &display)?;
            truncated_hint |= truncated;
            inspect_sources.push(ResolvedInspectSource {
                kind: InspectSourceKind::EvidenceDir,
                path: resolved,
                display,
                baseline,
                baseline_truncated: truncated,
            });
        } else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("evidence path must be a manifest file or directory: {display}"),
            ));
        }
    }
    inspect_sources.sort_by(|left, right| {
        left.display
            .cmp(&right.display)
            .then_with(|| left.kind.cmp(&right.kind))
    });
    let daemon_endpoint = crate::daemon_endpoint_path();
    if daemon_endpoint.is_file() {
        crate::read_daemon_endpoint()?;
    }
    Ok(ResolvedSources {
        scope,
        explicit_project,
        inspect_sources,
        truncated_hint,
    })
}

// ---------------------------------------------------------------------------
// Snapshot mode
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct SnapshotPaths {
    paths: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SnapshotSessionIds {
    ids: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SnapshotDaemonSource {
    available: bool,
    job_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct SnapshotSources {
    project: SnapshotPaths,
    session: SnapshotSessionIds,
    daemon: SnapshotDaemonSource,
    inspect: SnapshotPaths,
    evidence: SnapshotPaths,
}

#[derive(Debug, Serialize)]
struct SnapshotLimits {
    snapshot_max_events: usize,
    max_sessions: usize,
    max_inspect_sources: usize,
    max_inspect_records_per_source: usize,
    max_evidence_manifests: usize,
}

#[derive(Debug, Serialize)]
struct SnapshotData {
    follow: bool,
    events: Vec<EventRecord>,
    count: usize,
    since: u64,
    last_sequence: u64,
    truncated: bool,
    sources: SnapshotSources,
    limits: SnapshotLimits,
}

fn build_snapshot(
    resolved: ResolvedSources,
    since: u64,
    max_events: Option<u64>,
) -> Result<SnapshotData, ErrorInfo> {
    let ResolvedSources {
        scope,
        explicit_project,
        inspect_sources,
        truncated_hint,
    } = resolved;
    let mut truncated = truncated_hint;
    let mut specs: Vec<EventSpec> = Vec::new();
    let records = match &scope {
        SessionScope::One(id) => vec![session::load(id)?],
        SessionScope::All => {
            let (records, _unavailable) = session::list_with_unavailable()?;
            if records.len() > MAX_SESSIONS {
                truncated = true;
            }
            records.into_iter().take(MAX_SESSIONS).collect()
        }
    };
    let mut session_ids = BTreeSet::new();
    let mut project_inputs: BTreeMap<String, ProjectObservation> = BTreeMap::new();
    if let Some((_path, display, observed)) = explicit_project {
        project_inputs.insert(display, observed.observation);
    }
    for record in &records {
        session_ids.insert(record.id.clone());
        specs.push(EventSpec::Session(session_payload(record)));
        if let Some(project_path) = record.project.as_ref() {
            let canonical = canonical_display_path(project_path);
            let display = canonical.display().to_string();
            if !project_inputs.contains_key(&display) {
                let observation = observe_project(&canonical);
                project_inputs.insert(display, observation.observation);
            }
        }
    }
    let project_paths: Vec<String> = project_inputs.keys().cloned().collect();
    for (display, observation) in &project_inputs {
        specs.push(EventSpec::Project(project_payload(display, observation)));
    }
    let daemon = observe_daemon(true)?;
    let (daemon_available, daemon_job_id) = match &daemon {
        Some(observation) => {
            let job_id = observation.job.as_ref().map(|job| job.id.clone());
            if let Some(job) = &observation.job {
                specs.push(EventSpec::Render(current_job_event(job), render_payload(job)));
            }
            (true, job_id)
        }
        None => (false, None),
    };
    let mut inspect_paths = Vec::new();
    let mut evidence_paths = Vec::new();
    for source in &inspect_sources {
        match source.kind {
            InspectSourceKind::InspectionReport => inspect_paths.push(source.display.clone()),
            InspectSourceKind::EvidenceFile | InspectSourceKind::EvidenceDir => {
                evidence_paths.push(source.display.clone());
            }
        }
        if source.baseline_truncated {
            truncated = true;
        }
        for warning in &source.baseline {
            specs.push(EventSpec::Inspect(warning.clone()));
        }
    }
    inspect_paths.sort();
    inspect_paths.dedup();
    evidence_paths.sort();
    evidence_paths.dedup();
    let cap = max_events
        .map(|value| value as usize)
        .unwrap_or(SNAPSHOT_MAX_EVENTS);
    if specs.len() > cap {
        specs.truncate(cap);
        truncated = true;
    }
    let count = specs.len();
    let start = since
        .checked_add(1)
        .ok_or_else(|| ErrorInfo::new(ErrorCode::InvalidArgument, "--since is too large to compute sequence N+1"))?;
    let mut events = Vec::with_capacity(count);
    for (index, spec) in specs.into_iter().enumerate() {
        let sequence = start.checked_add(index as u64).ok_or_else(|| {
            ErrorInfo::new(ErrorCode::Internal, "event sequence overflow".to_string())
        })?;
        events.push(spec.into_record(sequence)?);
    }
    let last_sequence = since.checked_add(count as u64).ok_or_else(|| {
        ErrorInfo::new(ErrorCode::InvalidArgument, "--since plus event count overflows the sequence counter")
    })?;
    Ok(SnapshotData {
        follow: false,
        events,
        count,
        since,
        last_sequence,
        truncated,
        sources: SnapshotSources {
            project: SnapshotPaths {
                paths: project_paths,
            },
            session: SnapshotSessionIds {
                ids: session_ids.into_iter().collect(),
            },
            daemon: SnapshotDaemonSource {
                available: daemon_available,
                job_id: daemon_job_id,
            },
            inspect: SnapshotPaths {
                paths: inspect_paths,
            },
            evidence: SnapshotPaths {
                paths: evidence_paths,
            },
        },
        limits: SnapshotLimits {
            snapshot_max_events: SNAPSHOT_MAX_EVENTS,
            max_sessions: MAX_SESSIONS,
            max_inspect_sources: MAX_INSPECT_SOURCES,
            max_inspect_records_per_source: MAX_INSPECT_RECORDS_PER_SOURCE,
            max_evidence_manifests: MAX_EVIDENCE_MANIFESTS,
        },
    })
}

// ---------------------------------------------------------------------------
// Follow mode
// ---------------------------------------------------------------------------

struct ProjectFeed {
    path: PathBuf,
    display: String,
    last: Option<ObservedProject>,
}

struct FollowInspectSource {
    resolved: ResolvedInspectSource,
    last_keys: BTreeSet<String>,
}

struct FollowState {
    scope: SessionScope,
    explicit_project_key: Option<String>,
    project_feeds: BTreeMap<String, ProjectFeed>,
    session_projects: BTreeMap<String, String>,
    last_sessions: BTreeMap<String, SessionUpdatedPayload>,
    last_daemon: Option<DaemonObservation>,
    inspect_sources: Vec<FollowInspectSource>,
}

struct PollBatch {
    specs: Vec<EventSpec>,
    session_gone: bool,
}

fn build_follow_state(resolved: ResolvedSources) -> Result<FollowState, ErrorInfo> {
    let ResolvedSources {
        scope,
        explicit_project,
        inspect_sources,
        truncated_hint: _,
    } = resolved;
    let mut project_feeds = BTreeMap::new();
    let mut explicit_project_key = None;
    if let Some((path, display, observation)) = explicit_project {
        let key = display.clone();
        explicit_project_key = Some(key.clone());
        project_feeds.insert(
            key,
            ProjectFeed {
                path,
                display,
                last: Some(observation),
            },
        );
    }
    let records = load_sessions_for_scope(&scope)?;
    let mut last_sessions = BTreeMap::new();
    let mut session_projects = BTreeMap::new();
    for record in &records {
        let payload = session_payload(record);
        if let Some(project_path) = record.project.as_ref() {
            let canonical = canonical_display_path(project_path);
            let display = canonical.display().to_string();
            let key = display.clone();
            session_projects.insert(record.id.clone(), key.clone());
            if !project_feeds.contains_key(&key) {
                let observation = observe_project(&canonical);
                project_feeds.insert(
                    key,
                    ProjectFeed {
                        path: canonical,
                        display,
                        last: Some(observation),
                    },
                );
            }
        }
        last_sessions.insert(record.id.clone(), payload);
    }
    let last_daemon = observe_daemon(true)?;
    let mut inspect_sources_inner = Vec::new();
    for source in inspect_sources {
        let last_keys = source.baseline.iter().map(inspect_key).collect();
        inspect_sources_inner.push(FollowInspectSource {
            resolved: source,
            last_keys,
        });
    }
    Ok(FollowState {
        scope,
        explicit_project_key,
        project_feeds,
        session_projects,
        last_sessions,
        last_daemon,
        inspect_sources: inspect_sources_inner,
    })
}

impl FollowState {
    fn poll(&mut self) -> Result<PollBatch, ErrorInfo> {
        let mut specs = Vec::new();
        // 1. Session state / watcher sync updates (sorted by session id).
        let records = match &self.scope {
            SessionScope::One(id) => match session::load(id) {
                Ok(record) => vec![record],
                Err(error) if error.code == ErrorCode::NotFound => {
                    return Ok(PollBatch {
                        specs: Vec::new(),
                        session_gone: true,
                    });
                }
                Err(error) => return Err(error),
            },
            SessionScope::All => {
                let (records, _unavailable) = session::list_with_unavailable()?;
                records.into_iter().take(MAX_SESSIONS).collect()
            }
        };
        let mut current_sessions = BTreeMap::new();
        let mut new_session_projects = BTreeMap::new();
        for record in &records {
            let payload = session_payload(record);
            if let Some(project_path) = record.project.as_ref() {
                let canonical = canonical_display_path(project_path);
                let display = canonical.display().to_string();
                let key = display.clone();
                new_session_projects.insert(record.id.clone(), key.clone());
                if !self.project_feeds.contains_key(&key) {
                    // A project newly attached to a session is a real
                    // observed change: emit its current state on this poll.
                    self.project_feeds.insert(
                        key,
                        ProjectFeed {
                            path: canonical,
                            display,
                            last: None,
                        },
                    );
                }
            }
            current_sessions.insert(record.id.clone(), payload);
        }
        for (id, payload) in &current_sessions {
            if self.last_sessions.get(id) != Some(payload) {
                specs.push(EventSpec::Session(payload.clone()));
            }
        }
        self.session_projects = new_session_projects;
        let referenced: BTreeSet<String> = self.session_projects.values().cloned().collect();
        let explicit_key = self.explicit_project_key.clone();
        self.last_sessions = current_sessions;
        self.project_feeds.retain(|key, _| {
            explicit_key.as_deref() == Some(key.as_str()) || referenced.contains(key)
        });
        // 2. Project file changes (sorted by canonical display path).
        for feed in self.project_feeds.values_mut() {
            let current = match &feed.last {
                Some(previous) => observe_project_cached(&feed.path, previous),
                None => observe_project(&feed.path),
            };
            let changed = match &feed.last {
                None => true,
                Some(previous) => previous.observation != current.observation,
            };
            if changed {
                specs.push(EventSpec::Project(project_payload(
                    &feed.display,
                    &current.observation,
                )));
            }
            // Refresh the cached metadata fingerprint even when an identical
            // rewrite produced the same observation payload.
            feed.last = Some(current);
        }
        // 3. Daemon render job changes.
        match observe_daemon(false) {
            Ok(Some(current)) => {
                for (event, payload) in diff_daemon(self.last_daemon.as_ref(), &current) {
                    specs.push(EventSpec::Render(event, payload));
                }
                self.last_daemon = Some(current);
            }
            Ok(None) => {}
            Err(_) => {}
        }
        // 4. Saved inspection/evidence warnings (sorted by source path).
        for source in self.inspect_sources.iter_mut() {
            let current = match read_source_current(&source.resolved) {
                Ok((warnings, _truncated)) => warnings,
                Err(_) => continue,
            };
            let current_keys: BTreeSet<String> = current.iter().map(inspect_key).collect();
            let mut seen_now = BTreeSet::new();
            for warning in &current {
                let key = inspect_key(warning);
                if !source.last_keys.contains(&key) && seen_now.insert(key) {
                    specs.push(EventSpec::Inspect(warning.clone()));
                }
            }
            source.last_keys = current_keys;
        }
        Ok(PollBatch {
            specs,
            session_gone: false,
        })
    }
}

fn is_closed_pipe(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
    )
}

enum WriteOutcome {
    Written,
    Closed,
}

fn human_event_line(record: &EventRecord) -> Result<String, ErrorInfo> {
    let payload = serde_json::to_string(&record.payload)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize event payload: {error}")))?;
    Ok(format!("[{}] {} {}", record.sequence, record.event, payload))
}

fn write_follow_record(record: &EventRecord, json: bool) -> Result<WriteOutcome, ErrorInfo> {
    let mut line = if json {
        serde_json::to_string(record)
            .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize event record: {error}")))?
    } else {
        human_event_line(record)?
    };
    line.push('\n');
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    if let Err(error) = handle.write_all(line.as_bytes()).and_then(|()| handle.flush()) {
        if is_closed_pipe(&error) {
            return Ok(WriteOutcome::Closed);
        }
        return Err(ErrorInfo::io("write event stream", error));
    }
    Ok(WriteOutcome::Written)
}

fn fail_stream(error: &ErrorInfo) -> ! {
    eprintln!("error [{}]: {}", error.code.as_str(), error.message);
    std::process::exit(i32::from(error.code.exit_code()));
}

fn follow_stream(
    state: &mut FollowState,
    interval: Duration,
    max_events: Option<u64>,
    since: u64,
    json: bool,
) -> Result<(), ErrorInfo> {
    let mut next_sequence = since
        .checked_add(1)
        .ok_or_else(|| ErrorInfo::new(ErrorCode::InvalidArgument, "--since is too large to compute sequence N+1"))?;
    let mut emitted = 0u64;
    loop {
        std::thread::sleep(interval);
        let batch = match state.poll() {
            Ok(batch) => batch,
            Err(error) => fail_stream(&error),
        };
        for spec in batch.specs {
            let record = match spec.into_record(next_sequence) {
                Ok(record) => record,
                Err(error) => fail_stream(&error),
            };
            match write_follow_record(&record, json) {
                Ok(WriteOutcome::Written) => {}
                Ok(WriteOutcome::Closed) => return Ok(()),
                Err(error) => fail_stream(&error),
            }
            emitted += 1;
            next_sequence = match next_sequence.checked_add(1) {
                Some(value) => value,
                None => fail_stream(&ErrorInfo::new(
                    ErrorCode::Internal,
                    "event sequence overflow".to_string(),
                )),
            };
            if max_events.is_some_and(|limit| emitted >= limit) {
                return Ok(());
            }
        }
        if batch.session_gone {
            return Ok(());
        }
    }
}

// ---------------------------------------------------------------------------
// Command entry point
// ---------------------------------------------------------------------------

fn validate_options(
    follow: bool,
    interval_ms: Option<u64>,
    max_events: Option<u64>,
    since: u64,
    inspect: &[PathBuf],
    evidence: &[PathBuf],
) -> Result<Duration, ErrorInfo> {
    if since == u64::MAX {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--since must be at most 18446744073709551614 so sequence N+1 fits in u64",
        ));
    }
    if let Some(max) = max_events {
        if max == 0 || max > MAX_EVENTS_LIMIT {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--max-events must be between 1 and {MAX_EVENTS_LIMIT}"),
            ));
        }
    }
    if inspect.len() > MAX_INSPECT_SOURCES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("at most {MAX_INSPECT_SOURCES} --inspect reports are supported"),
        ));
    }
    if evidence.len() > MAX_INSPECT_SOURCES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("at most {MAX_INSPECT_SOURCES} --evidence paths are supported"),
        ));
    }
    if !follow && interval_ms.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--interval-ms requires --follow",
        ));
    }
    let ms = interval_ms.unwrap_or(DEFAULT_INTERVAL_MS);
    if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&ms) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--interval-ms must be between {MIN_INTERVAL_MS} and {MAX_INTERVAL_MS}"),
        ));
    }
    Ok(Duration::from_millis(ms))
}

fn print_snapshot_human(data: &SnapshotData) -> Result<(), ErrorInfo> {
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    if data.events.is_empty() {
        writeln!(handle, "no events").map_err(|error| ErrorInfo::io("write events", error))?;
    } else {
        for record in &data.events {
            writeln!(handle, "{}", human_event_line(record)?)
                .map_err(|error| ErrorInfo::io("write events", error))?;
        }
    }
    handle.flush().map_err(|error| ErrorInfo::io("write events", error))?;
    Ok(())
}

pub(crate) fn dispatch(
    follow: bool,
    project: Option<PathBuf>,
    inspect: Vec<PathBuf>,
    evidence: Vec<PathBuf>,
    interval_ms: Option<u64>,
    max_events: Option<u64>,
    since: u64,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let interval = validate_options(follow, interval_ms, max_events, since, &inspect, &evidence)?;
    let resolved = resolve_sources(project, &inspect, &evidence, session_id)?;
    if follow {
        let mut state = build_follow_state(resolved)?;
        follow_stream(&mut state, interval, max_events, since, output.is_json())
    } else {
        let data = build_snapshot(resolved, since, max_events)?;
        if output.is_json() {
            output.success("events", &data)
        } else {
            print_snapshot_human(&data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use ninocut_core::Color;
    use ninocut_scene::SCENE_SCHEMA;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-events-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn schema_probe_matches_serde_and_falls_back_for_escaped_schema() {
        let project = Project::new("Probe", 64.0, 36.0).unwrap();
        let project_json = project.to_json_pretty().unwrap();
        assert_eq!(peek_top_level_schema(&project_json), Some(Some(PROJECT_SCHEMA)));
        let path = Path::new("probe.json");
        let project_hash = parse_scene_hash(project_json.as_bytes(), path).unwrap();
        assert_eq!(
            project_hash,
            project.scene.content_hash_hex().unwrap()
        );

        let scene = Scene::new(64.0, 36.0, Color::BLACK).unwrap();
        let scene_json = scene.to_json_pretty().unwrap();
        assert_eq!(peek_top_level_schema(&scene_json), Some(Some(SCENE_SCHEMA)));
        let scene_hash = parse_scene_hash(scene_json.as_bytes(), path).unwrap();
        assert_eq!(scene_hash, scene.content_hash_hex().unwrap());

        let escaped = scene_json.replace(SCENE_SCHEMA, "ninocut.scene\\/v1");
        assert_eq!(peek_top_level_schema(&escaped), None);
        assert_eq!(
            parse_scene_hash(escaped.as_bytes(), path).unwrap(),
            scene_hash
        );

        let error = parse_scene_hash(b"{not json", path).unwrap_err();
        assert!(error.message.contains("invalid JSON document"));
    }

    #[test]
    fn cached_observation_reuses_unchanged_stat_and_detects_changes() {
        let root = temp_dir("cache");
        let path = root.join("scene.json");
        let scene = Scene::new(64.0, 36.0, Color::BLACK).unwrap();
        let first_json = scene.to_json_pretty().unwrap();
        std::fs::write(&path, &first_json).unwrap();

        let baseline = observe_project(&path);
        assert!(baseline.observation.exists);
        assert!(baseline.observation.valid);
        assert_eq!(
            baseline.observation.revision.as_deref(),
            Some(sha256_hex(first_json.as_bytes()).as_str())
        );
        assert_eq!(
            baseline.observation.scene_hash.as_deref(),
            Some(scene.content_hash_hex().unwrap().as_str())
        );
        let cached = observe_project_cached(&path, &baseline);
        assert_eq!(cached, baseline, "unchanged file must reuse cached observation");

        let second_scene = Scene::new(80.0, 36.0, Color::BLACK).unwrap();
        let second_json = second_scene.to_json_pretty().unwrap();
        std::fs::write(&path, &second_json).unwrap();
        let changed = observe_project_cached(&path, &baseline);
        assert_ne!(changed.observation, baseline.observation);
        assert_eq!(
            changed.observation.scene_hash.as_deref(),
            Some(second_scene.content_hash_hex().unwrap().as_str())
        );
        assert_eq!(
            changed.observation.revision.as_deref(),
            Some(sha256_hex(second_json.as_bytes()).as_str())
        );

        std::fs::write(&path, b"{not json").unwrap();
        let invalid = observe_project_cached(&path, &changed);
        assert!(invalid.observation.exists);
        assert!(!invalid.observation.valid);
        assert!(invalid.observation.revision.is_some());
        assert!(invalid.observation.scene_hash.is_none());

        std::fs::remove_file(&path).unwrap();
        let missing = observe_project_cached(&path, &invalid);
        assert!(!missing.observation.exists);
        assert_eq!(missing, observe_project_cached(&path, &missing));

        std::fs::write(&path, &first_json).unwrap();
        let restored = observe_project_cached(&path, &missing);
        assert_eq!(restored.observation, baseline.observation);
        let _ = std::fs::remove_dir_all(root);
    }
}
