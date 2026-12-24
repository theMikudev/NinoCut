//! M38 project packaging / media collection (`ninocut project collect`).
//!
//! Builds a deterministic, self-contained `.ncpkg` ZIP archive
//! (`ninocut.project-package/v1`) containing the exact original
//! `project.json` bytes, only referenced media assets, used user font files
//! (system/bundled/override fonts are recorded but never bundled), installed
//! referenced plugin metadata + `plugin.wasm`, valid `.ninocut/agent.json`
//! project memory, and `manifest.json`.
//!
//! Collection is collect-only: there is no restore/import command yet. The
//! package is deterministic (sorted entries, fixed 1980-01-01 ZIP timestamps,
//! fixed compression methods/permissions, no absolute paths, no timestamps,
//! signatures, or encryption) and never uses the network. Inputs are treated
//! as untrusted: symlinked/escaping asset, user-font, plugin, or memory paths
//! fail typed, and entry count/per-file/total size/path bounds are enforced.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, VERSION};
use ninocut_engine::Project;
use ninocut_plugins::{PluginError, PluginRegistry};
use ninocut_scene::{Node, NodeKind};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::editor::asset::{asset_kind, asset_references};
use crate::editor::common::{
    engine_error, finish, read_project_json_bytes, scene_error, ProjectArg, MAX_PROJECT_JSON_BYTES,
};
use crate::editor::context::{parse_font_families, project_duration};
use crate::editor::memory::{self, MemoryFile};
use crate::editor::project::safe_relative_asset_path;
use crate::output::Output;

/// Package manifest schema identifier.
pub(crate) const PROJECT_PACKAGE_SCHEMA: &str = "ninocut.project-package/v1";
/// Stable package format identifier recorded in the manifest.
const PROJECT_PACKAGE_FORMAT: &str = "ninocut.ncpkg/v1";
/// Package file extension without the dot.
const PACKAGE_EXTENSION: &str = "ncpkg";
/// Required manifest entry name in the archive.
const MANIFEST_FILE: &str = "manifest.json";
/// Required project entry name in the archive.
const PROJECT_FILE: &str = "project.json";
/// Optional project memory entry path in the archive.
const MEMORY_ARCHIVE_PATH: &str = "metadata/agent.json";
/// Maximum number of archive entries (including manifest.json).
const MAX_PACKAGE_ENTRIES: usize = 1024;
/// Maximum size in bytes of one collected entry.
const MAX_PACKAGE_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum total uncompressed payload size in bytes (including manifest.json).
const MAX_PACKAGE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum package-relative entry path length in bytes.
const MAX_PACKAGE_PATH_LEN: usize = 512;
/// Maximum path segment length in bytes.
const MAX_PACKAGE_PATH_SEGMENT_LEN: usize = 128;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn note(kind: &str, id: impl Into<String>, reason: &str) -> ResolutionNote {
    ResolutionNote {
        kind: kind.to_string(),
        id: id.into(),
        reason: reason.to_string(),
    }
}

fn invalid_argument(message: impl Into<String>, kind: &str) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message).with_context("kind", kind)
}

fn invalid_state(message: impl Into<String>, kind: &str) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidState, message).with_context("kind", kind)
}

fn not_found(message: impl Into<String>, kind: &str) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::NotFound, message).with_context("kind", kind)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && bytes[3].is_ascii_digit()
        && bytes[3] != b'0'
}

/// Validate a safe, normalized, relative package entry path.
fn validate_archive_path(path: &str) -> Result<(), ErrorInfo> {
    let fail = |reason: &str| {
        invalid_argument(
            format!("unsafe package entry path `{path}`: {reason}"),
            "unsafe_package_path",
        )
    };
    if path.is_empty() || path.len() > MAX_PACKAGE_PATH_LEN {
        return Err(fail("path length is outside 1..=512 bytes"));
    }
    if path.starts_with('/') || path.ends_with('/') || path.contains("//") {
        return Err(fail("path must not be absolute or contain empty segments"));
    }
    if path.contains('\\') || path.contains(':') {
        return Err(fail("backslashes and ':' are not allowed"));
    }
    for character in path.chars() {
        if character.is_control() || matches!(character, '<' | '>' | '"' | '|' | '?' | '*') {
            return Err(fail("path contains control or non-portable characters"));
        }
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(fail("'.' and '..' segments are not allowed"));
        }
        if segment.len() > MAX_PACKAGE_PATH_SEGMENT_LEN {
            return Err(fail("path segment is longer than 128 bytes"));
        }
        if segment.starts_with('.') {
            return Err(fail("hidden dot-prefixed path segments are not allowed"));
        }
        if segment.starts_with(' ') || segment.ends_with(' ') || segment.ends_with('.') {
            return Err(fail("path segment has leading/trailing spaces or a trailing dot"));
        }
        if is_windows_reserved_name(segment) {
            return Err(fail("Windows reserved device names are not allowed"));
        }
    }
    Ok(())
}

/// Deterministic, collision-free archive paths for one plugin id.
///
/// IDs already valid as archive path segments keep their historical
/// `plugins/<id>/` layout. Other valid plugin IDs (for example IDs containing
/// `:`, leading/trailing dots, or Windows device names) are percent-encoded
/// with a leading `%` segment prefix; `%` is not allowed in NodeId, so encoded
/// segments can never collide with raw ids or with each other. Long encoded
/// ids split on token boundaries into multiple path segments within limits.
fn plugin_archive_paths(id: &str) -> Result<(String, String), ErrorInfo> {
    let direct_metadata = format!("plugins/{id}/marketplace.json");
    let directory = if validate_archive_path(&direct_metadata).is_ok() {
        format!("plugins/{id}")
    } else {
        let mut tokens: Vec<String> = Vec::new();
        for byte in id.as_bytes() {
            if byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(*byte, b'_' | b'-')
            {
                tokens.push((*byte as char).to_string());
            } else {
                tokens.push(format!("%{:02X}", *byte));
            }
        }
        let mut segments: Vec<String> = Vec::new();
        let mut current = String::from("%");
        for token in tokens {
            if current.len() + token.len() > MAX_PACKAGE_PATH_SEGMENT_LEN {
                segments.push(current);
                current = String::from("%");
            }
            current.push_str(&token);
        }
        if current.len() > 1 {
            segments.push(current);
        }
        if segments.is_empty() {
            segments.push("%".to_string());
        }
        format!("plugins/{}", segments.join("/"))
    };
    let metadata_archive = format!("{directory}/marketplace.json");
    let wasm_archive = format!("{directory}/plugin.wasm");
    validate_archive_path(&metadata_archive)?;
    validate_archive_path(&wasm_archive)?;
    Ok((metadata_archive, wasm_archive))
}

/// Read a bounded regular file below `root`, rejecting symlinks in the
/// relative path and non-regular files without trusting metadata alone.
fn read_relative_regular_file(
    root: &Path,
    relative: &str,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, ErrorInfo> {
    if relative.is_empty() || relative.starts_with('/') || relative.contains('\\') || relative.contains(':') {
        return Err(invalid_state(
            format!("{label} has an unsafe relative path `{relative}`"),
            "unsafe_input_path",
        ));
    }
    let components: Vec<&str> = relative.split('/').collect();
    if components
        .iter()
        .any(|component| component.is_empty() || *component == "." || *component == "..")
    {
        return Err(invalid_state(
            format!("{label} has an unnormalized relative path `{relative}`"),
            "unsafe_input_path",
        ));
    }
    let mut current = root.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("{label} does not exist: {}", current.display()),
                ));
            }
            Err(error) => return Err(ErrorInfo::io(&format!("inspect {label}"), error)),
        };
        if metadata.file_type().is_symlink() {
            return Err(invalid_state(
                format!("{label} path contains a symlink: {}", current.display()),
                "unsafe_symlink",
            ));
        }
        if index + 1 < components.len() {
            if !metadata.is_dir() {
                return Err(invalid_state(
                    format!("{label} parent is not a directory: {}", current.display()),
                    "unsafe_input_path",
                ));
            }
        } else if !metadata.is_file() {
            return Err(invalid_state(
                format!("{label} is not a regular file: {}", current.display()),
                "unsafe_input_path",
            ));
        }
    }
    let metadata = fs::symlink_metadata(&current)
        .map_err(|error| ErrorInfo::io(&format!("inspect {label}"), error))?;
    if metadata.len() > max_bytes {
        return Err(invalid_argument(
            format!(
                "{label} is {} bytes, above the {max_bytes} byte package limit",
                metadata.len()
            ),
            "package_limit",
        ));
    }
    let file = fs::File::open(&current)
        .map_err(|error| ErrorInfo::io(&format!("open {label}"), error))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io(&format!("read {label}"), error))?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid_argument(
            format!("{label} exceeds the {max_bytes} byte package limit"),
            "package_limit",
        ));
    }
    Ok(bytes)
}

#[derive(Debug, Clone)]
struct EntryMeta {
    sha256: String,
    size: u64,
}

struct PendingEntry {
    kind: &'static str,
    data: Vec<u8>,
    sha256: String,
    size: u64,
}

struct EntryStore {
    entries: BTreeMap<String, PendingEntry>,
    casefold: BTreeSet<String>,
    total_bytes: u64,
}

impl EntryStore {
    fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            casefold: BTreeSet::new(),
            total_bytes: 0,
        }
    }

    fn insert(
        &mut self,
        path: &str,
        kind: &'static str,
        data: Vec<u8>,
    ) -> Result<EntryMeta, ErrorInfo> {
        validate_archive_path(path)?;
        let folded = path.to_ascii_lowercase();
        if self.entries.contains_key(path) || self.casefold.contains(&folded) {
            return Err(invalid_state(
                format!("package entry path collision at `{path}`"),
                "archive_path_collision",
            ));
        }
        if self.entries.len() + 1 >= MAX_PACKAGE_ENTRIES {
            return Err(invalid_argument(
                format!(
                    "package would contain more than {MAX_PACKAGE_ENTRIES} entries (including manifest.json)"
                ),
                "package_limit",
            ));
        }
        let size = data.len() as u64;
        if size > MAX_PACKAGE_FILE_BYTES {
            return Err(invalid_argument(
                format!(
                    "package entry `{path}` is {size} bytes, above the {MAX_PACKAGE_FILE_BYTES} byte per-file limit"
                ),
                "package_limit",
            ));
        }
        let total = self.total_bytes.checked_add(size).ok_or_else(|| {
            invalid_argument("package payload size overflow", "package_limit")
        })?;
        if total > MAX_PACKAGE_TOTAL_BYTES {
            return Err(invalid_argument(
                format!(
                    "package payload exceeds the {MAX_PACKAGE_TOTAL_BYTES} byte total limit"
                ),
                "package_limit",
            ));
        }
        let sha256 = sha256_hex(&data);
        self.total_bytes = total;
        self.casefold.insert(folded);
        self.entries.insert(
            path.to_string(),
            PendingEntry {
                kind,
                data,
                sha256: sha256.clone(),
                size,
            },
        );
        Ok(EntryMeta { sha256, size })
    }
}

fn normalize_notes(mut notes: Vec<ResolutionNote>) -> Vec<ResolutionNote> {
    notes.sort_by(|left, right| {
        (&left.kind, &left.id, &left.reason).cmp(&(&right.kind, &right.id, &right.reason))
    });
    notes.dedup_by(|left, right| {
        left.kind == right.kind && left.id == right.id && left.reason == right.reason
    });
    notes
}

fn is_generic_font_family(family: &str) -> bool {
    matches!(
        family.trim().to_ascii_lowercase().as_str(),
        "serif"
            | "sans-serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "system-ui"
            | "ui-serif"
            | "ui-sans-serif"
            | "ui-monospace"
            | "ui-rounded"
            | "emoji"
            | "math"
            | "fangsong"
    )
}

fn strip_font_family_important(value: &str) -> &str {
    let trimmed = value.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(stripped) = lower.strip_suffix("!important") {
        trimmed[..stripped.len()].trim_end()
    } else {
        trimmed
    }
}

/// Best-effort deterministic inventory of `font-family` declarations in HTML
/// inline styles and `<style>` blocks. Falls back to `sans-serif` (the HTML
/// default) when no declaration is found.
fn html_font_families(markup: &str) -> Vec<String> {
    let lower = markup.to_ascii_lowercase();
    let bytes = markup.as_bytes();
    let mut families = BTreeSet::new();
    let mut search = 0usize;
    const KEY: &str = "font-family";
    while let Some(offset) = lower[search..].find(KEY) {
        let after_key = search + offset + KEY.len();
        let mut index = after_key;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b':' {
            search = after_key;
            continue;
        }
        index += 1;
        let value_start = index;
        let mut quote: Option<u8> = None;
        let mut end = index;
        while end < bytes.len() {
            let byte = bytes[end];
            if let Some(active) = quote {
                if byte == active {
                    quote = None;
                }
                end += 1;
                continue;
            }
            if byte == b'"' || byte == b'\'' {
                let rest = &bytes[end + 1..];
                if let Some(pos) = rest.iter().position(|candidate| *candidate == byte) {
                    let delimiter = rest.iter().position(|candidate| {
                        matches!(*candidate, b';' | b'}' | b'<' | b'>' | b'\n' | b'\r')
                    });
                    if delimiter.is_none_or(|delimiter| pos < delimiter) {
                        quote = Some(byte);
                        end += 1;
                        continue;
                    }
                }
                break;
            }
            if matches!(byte, b';' | b'}' | b'<' | b'>' | b'\n' | b'\r') {
                break;
            }
            end += 1;
        }
        let raw_value = strip_font_family_important(markup[value_start..end].trim());
        for part in raw_value.split(',') {
            let label = part
                .trim()
                .trim_matches(|character| character == '"' || character == '\'')
                .trim();
            if !label.is_empty() && !label.chars().any(char::is_control) {
                families.insert(label.to_string());
            }
        }
        search = after_key.max(end);
    }
    if families.is_empty() {
        families.insert("sans-serif".to_string());
    }
    families.into_iter().collect()
}

fn add_node_font_uses(
    node_id: &str,
    precomp: Option<&str>,
    node: &Node,
    used: &mut BTreeMap<String, BTreeSet<(String, Option<String>, &'static str)>>,
) {
    match &node.kind {
        NodeKind::Text { style, .. } => {
            for family in parse_font_families(&style.font_family) {
                used.entry(family).or_default().insert((
                    node_id.to_string(),
                    precomp.map(str::to_owned),
                    "text",
                ));
            }
        }
        NodeKind::Html { markup, .. } => {
            for family in html_font_families(markup) {
                used.entry(family).or_default().insert((
                    node_id.to_string(),
                    precomp.map(str::to_owned),
                    "html",
                ));
            }
        }
        _ => {}
    }
}

fn collect_assets(
    project: &Project,
    project_dir: &Path,
    store: &mut EntryStore,
) -> Result<(AssetsSection, Vec<ResolutionNote>), ErrorInfo> {
    let mut referenced = project.scene.asset_ids();
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    referenced.insert(asset.clone());
                }
            }
        }
    }
    for asset in &referenced {
        if !project.assets.contains_key(asset) {
            return Err(not_found(
                format!("referenced asset `{asset}` has no mapping in project assets"),
                "missing_asset_mapping",
            )
            .with_context("asset", asset.to_string()));
        }
    }

    let mut skipped = Vec::new();
    let mut items = Vec::new();
    let mut files: BTreeMap<String, EntryMeta> = BTreeMap::new();
    for (asset, relative) in &project.assets {
        if !referenced.contains(asset) {
            skipped.push(note("asset", asset.to_string(), "unreferenced"));
            continue;
        }
        if !safe_relative_asset_path(relative) || relative.contains('\\') {
            return Err(invalid_state(
                format!(
                    "asset `{asset}` uses an unsafe or non-portable project-relative path `{relative}`"
                ),
                "unsafe_asset_path",
            )
            .with_context("asset", asset.to_string())
            .with_context("path", relative.clone()));
        }
        let archive_path = format!(
            "assets/{}",
            relative.strip_prefix("assets/").unwrap_or(relative.as_str())
        );
        validate_archive_path(&archive_path)?;
        let meta = match files.get(relative).cloned() {
            Some(existing) => existing,
            None => {
                let bytes = read_relative_regular_file(
                    project_dir,
                    relative,
                    MAX_PACKAGE_FILE_BYTES,
                    &format!("asset `{asset}`"),
                )
                .map_err(|error| {
                    if error.code == ErrorCode::NotFound {
                        error
                            .with_context("kind", "missing_asset")
                            .with_context("asset", asset.to_string())
                            .with_context("path", relative.clone())
                    } else {
                        error
                            .with_context("asset", asset.to_string())
                            .with_context("path", relative.clone())
                    }
                })?;
                let meta = store.insert(&archive_path, "asset", bytes)?;
                files.insert(relative.clone(), meta.clone());
                meta
            }
        };
        items.push(AssetSummary {
            id: asset.to_string(),
            path: relative.clone(),
            archive_path,
            kind: asset_kind(relative).to_string(),
            sha256: meta.sha256,
            size: meta.size,
            references: asset_references(project, asset),
        });
    }
    let section = AssetsSection {
        count: items.len(),
        files: files.len(),
        items,
    };
    Ok((section, skipped))
}

fn fold_font_family(family: &str) -> String {
    family.trim().to_ascii_lowercase()
}

const MAX_FONT_PROBE_FACES: usize = 256;
const MAX_FONT_PROBE_TABLES: usize = 4096;
const MAX_FONT_PROBE_NAME_RECORDS: usize = 4096;
const MAX_FONT_PROBE_NAME_TABLE_BYTES: usize = 4 * 1024 * 1024;

fn probe_read_at(file: &mut fs::File, offset: u64, len: usize) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buffer = vec![0u8; len];
    file.read_exact(&mut buffer).ok()?;
    Some(buffer)
}

fn probe_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn probe_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_font_name_table(data: &[u8]) -> Vec<String> {
    let Some(format) = probe_u16(data, 0) else {
        return Vec::new();
    };
    if format > 1 {
        return Vec::new();
    }
    let Some(count) = probe_u16(data, 2).map(usize::from) else {
        return Vec::new();
    };
    let Some(string_offset) = probe_u16(data, 4).map(usize::from) else {
        return Vec::new();
    };
    if count > MAX_FONT_PROBE_NAME_RECORDS {
        return Vec::new();
    }
    let Some(records_end) = count
        .checked_mul(12)
        .and_then(|value| value.checked_add(6))
    else {
        return Vec::new();
    };
    if records_end > data.len() {
        return Vec::new();
    }
    let mut families = BTreeSet::new();
    for index in 0..count {
        let base = 6 + index * 12;
        let Some(platform) = probe_u16(data, base) else {
            continue;
        };
        let Some(name_id) = probe_u16(data, base + 6) else {
            continue;
        };
        let Some(length) = probe_u16(data, base + 8).map(usize::from) else {
            continue;
        };
        let Some(offset) = probe_u16(data, base + 10).map(usize::from) else {
            continue;
        };
        if !matches!(name_id, 1 | 16) {
            continue;
        }
        let Some(start) = string_offset.checked_add(offset) else {
            continue;
        };
        let Some(end) = start.checked_add(length) else {
            continue;
        };
        let Some(slice) = data.get(start..end) else {
            continue;
        };
        let decoded = match platform {
            0 | 3 => {
                if slice.len() % 2 != 0 {
                    continue;
                }
                let units: Vec<u16> = slice
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            1 => slice.iter().map(|byte| *byte as char).collect(),
            _ => continue,
        };
        let trimmed = decoded.trim_matches('\0').trim();
        if !trimmed.is_empty() {
            families.insert(trimmed.to_string());
        }
    }
    families.into_iter().collect()
}

fn probe_sfnt_face(file: &mut fs::File, file_len: u64, offset: u64) -> Option<Vec<String>> {
    let directory = probe_read_at(file, offset, 12)?;
    let tag: [u8; 4] = directory.get(0..4)?.try_into().ok()?;
    if !matches!(
        tag,
        [0, 1, 0, 0]
            | [b'O', b'T', b'T', b'O']
            | [b't', b'r', b'u', b'e']
            | [b't', b'y', b'p', b'1']
    ) {
        return None;
    }
    let num_tables = probe_u16(&directory, 4).map(usize::from)?;
    if num_tables == 0 || num_tables > MAX_FONT_PROBE_TABLES {
        return None;
    }
    let records_offset = offset.checked_add(12)?;
    let records = probe_read_at(file, records_offset, num_tables.checked_mul(16)?)?;
    let mut name_range = None;
    for index in 0..num_tables {
        let base = index * 16;
        if records.get(base..base + 4)? == b"name".as_slice() {
            let table_offset = u64::from(probe_u32(&records, base + 8)?);
            let table_length = probe_u32(&records, base + 12)? as usize;
            if table_length > MAX_FONT_PROBE_NAME_TABLE_BYTES {
                return None;
            }
            let table_end = table_offset.checked_add(table_length as u64)?;
            if table_end > file_len {
                return None;
            }
            name_range = Some((table_offset, table_length));
            break;
        }
    }
    let (table_offset, table_length) = name_range?;
    let table = probe_read_at(file, table_offset, table_length)?;
    Some(parse_font_name_table(&table))
}

/// Bounded sfnt metadata probe used only to decide whether an oversized or
/// symlinked user font entry belongs to a used family. It reads the table
/// directory and `name` table only, never the whole font payload.
fn probe_font_families_path(path: &Path) -> Option<Vec<String>> {
    let mut file = fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < 12 {
        return None;
    }
    let header = probe_read_at(&mut file, 0, 12)?;
    let mut offsets = Vec::new();
    if header.get(0..4) == Some(b"ttcf".as_slice()) {
        let num_fonts = probe_u32(&header, 8)? as usize;
        if num_fonts == 0 || num_fonts > MAX_FONT_PROBE_FACES {
            return None;
        }
        let entries = probe_read_at(&mut file, 12, num_fonts.checked_mul(4)?)?;
        for index in 0..num_fonts {
            offsets.push(u64::from(probe_u32(&entries, index * 4)?));
        }
    } else {
        offsets.push(0);
    }
    let mut families = BTreeSet::new();
    for offset in offsets {
        if let Some(face) = probe_sfnt_face(&mut file, file_len, offset) {
            families.extend(face);
        }
    }
    if families.is_empty() {
        None
    } else {
        Some(families.into_iter().collect())
    }
}

fn read_preregular_font_bytes(path: &Path, label: &str, max_bytes: u64) -> Result<Vec<u8>, ErrorInfo> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| ErrorInfo::io(&format!("inspect {label}"), error))?;
    if metadata.file_type().is_symlink() {
        return Err(invalid_state(
            format!("{label} path contains a symlink: {}", path.display()),
            "unsafe_font_path",
        ));
    }
    if !metadata.is_file() {
        return Err(invalid_state(
            format!("{label} is not a regular file: {}", path.display()),
            "unsafe_font_path",
        ));
    }
    if metadata.len() > max_bytes {
        return Err(invalid_argument(
            format!(
                "{label} is {} bytes, above the {max_bytes} byte limit",
                metadata.len()
            ),
            "package_limit",
        ));
    }
    let file = fs::File::open(path)
        .map_err(|error| ErrorInfo::io(&format!("open {label}"), error))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| ErrorInfo::io(&format!("read {label}"), error))?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid_argument(
            format!("{label} exceeds the {max_bytes} byte package limit"),
            "package_limit",
        ));
    }
    Ok(bytes)
}

fn load_font_families_for_probe(
    label: &str,
    bytes: Vec<u8>,
) -> Result<(Vec<u8>, Vec<String>), ()> {
    let mut probe = ninocut_text::FontBook::empty();
    let loaded = probe
        .load_bytes(&format!("user-font:{label}"), bytes.clone())
        .map_err(|_| ())?;
    let mut families = loaded.families;
    families.sort();
    families.dedup();
    if families.is_empty() {
        return Err(());
    }
    Ok((bytes, families))
}

fn collect_user_font_files(
    used: &BTreeSet<String>,
    store: &mut EntryStore,
    skipped: &mut Vec<ResolutionNote>,
    family_files: &mut BTreeMap<String, Vec<String>>,
    bundled_files: &mut Vec<FontFileSummary>,
) -> Result<(), ErrorInfo> {
    if crate::fonts_override_dir().is_some() {
        return Ok(());
    }
    let mut used_by_fold: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for family in used {
        used_by_fold
            .entry(fold_font_family(family))
            .or_default()
            .insert(family.clone());
    }
    if used_by_fold.is_empty() {
        return Ok(());
    }
    let user_dir = crate::user_fonts_dir();
    let metadata = match fs::symlink_metadata(&user_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(ErrorInfo::io("inspect user fonts directory", error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(invalid_state(
            format!("user fonts directory must not be a symlink: {}", user_dir.display()),
            "unsafe_font_path",
        ));
    }
    if !metadata.is_dir() {
        return Err(invalid_argument(
            format!("user fonts path is not a directory: {}", user_dir.display()),
            "user_fonts_not_directory",
        ));
    }
    let canonical_dir = fs::canonicalize(&user_dir)
        .map_err(|error| ErrorInfo::io("resolve user fonts directory", error))?;
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(&canonical_dir)
        .map_err(|error| ErrorInfo::io("read user fonts directory", error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ErrorInfo::io("read user fonts directory", error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if crate::supported_font_extension(&path).is_none() {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(ErrorInfo::io("inspect user font file", error)),
        };
        let is_symlink = metadata.file_type().is_symlink();
        if !is_symlink && !metadata.is_file() {
            continue;
        }
        let file_name_os = entry.file_name();
        let filename_utf8 = file_name_os.to_str().map(str::to_owned);
        let display_name = filename_utf8
            .clone()
            .unwrap_or_else(|| file_name_os.to_string_lossy().into_owned());
        let label = format!("user font file `{display_name}`");
        let oversized = metadata.len() > crate::MAX_USER_FONT_BYTES;

        let (bytes, families) = if is_symlink || oversized {
            let Some(families) = probe_font_families_path(&path) else {
                continue;
            };
            (None, families)
        } else {
            let bytes = match read_preregular_font_bytes(
                &path,
                &label,
                crate::MAX_USER_FONT_BYTES,
            ) {
                Ok(bytes) => bytes,
                Err(error) if error.code == ErrorCode::InvalidState => continue,
                Err(error) => return Err(error),
            };
            match load_font_families_for_probe(&display_name, bytes) {
                Ok((bytes, families)) => (Some(bytes), families),
                Err(()) => {
                    skipped.push(note("font_file", display_name, "invalid_font_file"));
                    continue;
                }
            }
        };
        let mut needed: BTreeSet<String> = BTreeSet::new();
        for family in &families {
            if let Some(matches) = used_by_fold.get(&fold_font_family(family)) {
                needed.extend(matches.iter().cloned());
            }
        }
        if needed.is_empty() {
            continue;
        }
        // Safety and archive-path checks run only after the entry is known to
        // satisfy a used family; unrelated entries are skipped without
        // aborting collection.
        if is_symlink {
            return Err(invalid_state(
                format!("user font file must not be a symlink: {}", path.display()),
                "unsafe_font_path",
            ));
        }
        let filename = match filename_utf8 {
            Some(name) => name,
            None => {
                return Err(invalid_argument(
                    format!("user font file name is not valid UTF-8: {}", path.display()),
                    "unsafe_font_path",
                ));
            }
        };
        let archive_path = format!("fonts/{filename}");
        validate_archive_path(&archive_path)?;
        if oversized {
            return Err(invalid_argument(
                format!(
                    "user font file `{filename}` is {} bytes, above the {} byte limit",
                    metadata.len(),
                    crate::MAX_USER_FONT_BYTES
                ),
                "package_limit",
            ));
        }
        let bytes = match bytes {
            Some(bytes) => bytes,
            None => read_relative_regular_file(
                &canonical_dir,
                &filename,
                crate::MAX_USER_FONT_BYTES,
                &format!("user font file `{filename}`"),
            )?,
        };
        let meta = store.insert(&archive_path, "font", bytes)?;
        for family in needed {
            family_files
                .entry(family)
                .or_default()
                .push(archive_path.clone());
        }
        bundled_files.push(FontFileSummary {
            archive_path,
            filename,
            sha256: meta.sha256,
            size: meta.size,
            families,
        });
    }
    Ok(())
}

fn collect_fonts(
    project: &Project,
    store: &mut EntryStore,
    skipped: &mut Vec<ResolutionNote>,
    unresolved: &mut Vec<ResolutionNote>,
) -> Result<FontsSection, ErrorInfo> {
    let mut used: BTreeMap<String, BTreeSet<(String, Option<String>, &'static str)>> =
        BTreeMap::new();
    for id in project.scene.preorder() {
        if let Some(node) = project.scene.node(&id) {
            add_node_font_uses(&id.to_string(), None, node, &mut used);
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        let precomp_text = precomp_id.to_string();
        for id in definition.preorder() {
            if let Some(node) = definition.node(&id) {
                add_node_font_uses(&id.to_string(), Some(precomp_text.as_str()), node, &mut used);
            }
        }
    }

    let (book, status) = match crate::load_fonts_result() {
        Ok((book, status)) => (
            Some(book),
            FontStatusSummary {
                loaded: true,
                source: Some(status.source),
                face_count: status.face_count,
                family_count: status.family_count,
                error: None,
            },
        ),
        Err(error) => (
            None,
            FontStatusSummary {
                loaded: false,
                source: None,
                face_count: 0,
                family_count: 0,
                error: Some(error.message),
            },
        ),
    };
    let status_source = status.source.clone();
    let used_families: BTreeSet<String> = used.keys().cloned().collect();
    let mut family_files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut bundled_files = Vec::new();
    if !used_families.is_empty() {
        collect_user_font_files(
            &used_families,
            store,
            skipped,
            &mut family_files,
            &mut bundled_files,
        )?;
    }
    bundled_files.sort_by(|left, right| left.archive_path.cmp(&right.archive_path));
    for paths in family_files.values_mut() {
        paths.sort();
        paths.dedup();
    }

    let mut items = Vec::new();
    for (family, refs) in &used {
        let archive_paths = family_files.get(family).cloned().unwrap_or_default();
        let (available, source) = if !archive_paths.is_empty() {
            (Some(true), "user".to_string())
        } else if let Some(book) = &book {
            if book.has_family(family) {
                if is_generic_font_family(family) {
                    (Some(true), "generic".to_string())
                } else {
                    (
                        Some(true),
                        status_source
                            .clone()
                            .unwrap_or_else(|| "unknown".to_string()),
                    )
                }
            } else {
                (Some(false), "missing".to_string())
            }
        } else {
            (None, "unknown".to_string())
        };
        if archive_paths.is_empty() {
            match available {
                Some(false) => unresolved.push(note("font", family.clone(), "missing_font")),
                None => unresolved.push(note(
                    "font",
                    family.clone(),
                    "font_status_unavailable",
                )),
                Some(true) => {
                    let reason = if source == "generic" {
                        "generic_font_family_not_bundled"
                    } else if source == "NINOCUT_FONTS" {
                        "override_font_not_bundled"
                    } else {
                        "system_or_bundled_font_not_bundled"
                    };
                    skipped.push(note("font", family.clone(), reason));
                }
            }
        }
        let references = refs
            .iter()
            .map(|(node, precomp, kind)| FontReference {
                node: node.clone(),
                precomp: precomp.clone(),
                kind: (*kind).to_string(),
            })
            .collect();
        items.push(FontFamilySummary {
            family: family.clone(),
            available,
            source,
            archive_paths,
            references,
        });
    }
    let unresolved_families: Vec<String> = items
        .iter()
        .filter(|item| item.available != Some(true))
        .map(|item| item.family.clone())
        .collect();
    Ok(FontsSection {
        status,
        used_count: items.len(),
        items,
        bundled_files,
        unresolved: unresolved_families,
    })
}

enum RegistryAccess {
    Missing,
    Present {
        registry: PluginRegistry,
        canonical_plugins: PathBuf,
    },
}

fn plugin_collect_error(id: &str, error: PluginError) -> ErrorInfo {
    match error {
        PluginError::Io(error) => ErrorInfo::io(&format!("plugin `{id}` registry"), error),
        PluginError::UnsafePath(message) => invalid_state(
            format!("installed plugin `{id}` uses an unsafe path: {message}"),
            "plugin_registry_unsafe",
        ),
        PluginError::NotFound(message) => not_found(
            format!("plugin `{id}` was not found: {message}"),
            "missing_plugin",
        ),
        other => invalid_state(
            format!("installed plugin `{id}` could not be collected: {other}"),
            "plugin_registry_invalid",
        ),
    }
}

fn missing_plugin_summary(id: String, references: Vec<PluginReference>) -> PluginSummary {
    PluginSummary {
        id,
        installed: false,
        enabled: None,
        status: "missing".to_string(),
        version: None,
        plugin_schema: None,
        effect_name: None,
        effect_media: None,
        manifest_archive_path: None,
        manifest_sha256: None,
        manifest_size: None,
        wasm_archive_path: None,
        wasm_sha256: None,
        wasm_size: None,
        references,
    }
}

fn collect_plugins(
    project: &Project,
    store: &mut EntryStore,
    unresolved: &mut Vec<ResolutionNote>,
) -> Result<PluginsSection, ErrorInfo> {
    let mut uses: BTreeMap<String, BTreeSet<(String, Option<String>, usize, bool)>> =
        BTreeMap::new();
    for id in project.scene.preorder() {
        if let Some(node) = project.scene.node(&id) {
            for (index, effect) in node.plugin_effects.iter().enumerate() {
                uses.entry(effect.plugin.clone()).or_default().insert((
                    id.to_string(),
                    None,
                    index,
                    effect.enabled,
                ));
            }
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        let precomp_text = precomp_id.to_string();
        for id in definition.preorder() {
            if let Some(node) = definition.node(&id) {
                for (index, effect) in node.plugin_effects.iter().enumerate() {
                    uses.entry(effect.plugin.clone()).or_default().insert((
                        id.to_string(),
                        Some(precomp_text.clone()),
                        index,
                        effect.enabled,
                    ));
                }
            }
        }
    }
    if uses.is_empty() {
        return Ok(PluginsSection {
            used_count: 0,
            included_count: 0,
            items: Vec::new(),
            unresolved: Vec::new(),
        });
    }
    let root = crate::plugin_root();
    let plugins_dir = root.join(ninocut_plugins::PLUGINS_DIR);
    let access = match fs::symlink_metadata(&plugins_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(invalid_state(
                format!(
                    "plugin registry plugins directory must not be a symlink: {}",
                    plugins_dir.display()
                ),
                "plugin_registry_unsafe",
            ));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(invalid_state(
                format!(
                    "plugin registry plugins path is not a directory: {}",
                    plugins_dir.display()
                ),
                "plugin_registry_invalid",
            ));
        }
        Ok(_) => {
            let canonical_plugins = fs::canonicalize(&plugins_dir)
                .map_err(|error| ErrorInfo::io("resolve plugin registry", error))?;
            let registry = PluginRegistry::new(root.clone())
                .map_err(|error| plugin_collect_error("<registry>", error))?;
            RegistryAccess::Present {
                registry,
                canonical_plugins,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RegistryAccess::Missing,
        Err(error) => return Err(ErrorInfo::io("inspect plugin registry", error)),
    };

    let mut items = Vec::new();
    let mut included_count = 0usize;
    for (id, refs) in uses {
        let references: Vec<PluginReference> = refs
            .into_iter()
            .map(|(node, precomp, attachment_index, enabled)| PluginReference {
                node,
                precomp,
                attachment_index,
                enabled,
            })
            .collect();
        let RegistryAccess::Present {
            registry,
            canonical_plugins,
        } = &access
        else {
            unresolved.push(note("plugin", id.clone(), "missing_plugin"));
            items.push(missing_plugin_summary(id, references));
            continue;
        };
        match registry.get(&id) {
            Err(PluginError::NotFound(_)) => {
                unresolved.push(note("plugin", id.clone(), "missing_plugin"));
                items.push(missing_plugin_summary(id, references));
            }
            Err(error) => return Err(plugin_collect_error(&id, error)),
            Ok(plugin) => {
                let plugin_dir = fs::canonicalize(&plugin.path)
                    .map_err(|error| ErrorInfo::io("resolve installed plugin directory", error))?;
                if plugin_dir == *canonical_plugins
                    || !crate::session::is_within(canonical_plugins, &plugin_dir)
                {
                    return Err(invalid_state(
                        format!("installed plugin `{id}` resolves outside the plugin registry"),
                        "plugin_registry_escape",
                    ));
                }
                let (metadata_archive, wasm_archive) = plugin_archive_paths(&id)?;
                let manifest_bytes = read_relative_regular_file(
                    &plugin_dir,
                    "marketplace.json",
                    ninocut_plugins::MAX_METADATA_BYTES,
                    &format!("installed plugin `{id}` metadata"),
                )?;
                let wasm_bytes = read_relative_regular_file(
                    &plugin_dir,
                    "plugin.wasm",
                    ninocut_plugins::MAX_PLUGIN_WASM_BYTES,
                    &format!("installed plugin `{id}` plugin.wasm"),
                )?;
                let manifest_meta =
                    store.insert(&metadata_archive, "plugin_manifest", manifest_bytes)?;
                let wasm_meta = store.insert(&wasm_archive, "plugin_wasm", wasm_bytes)?;
                included_count += 1;
                let status = if plugin.record.enabled {
                    "installed"
                } else {
                    "disabled"
                };
                items.push(PluginSummary {
                    id: id.clone(),
                    installed: true,
                    enabled: Some(plugin.record.enabled),
                    status: status.to_string(),
                    version: Some(plugin.record.version.clone()),
                    plugin_schema: Some(plugin.manifest.schema.clone()),
                    effect_name: Some(plugin.manifest.effect.name.clone()),
                    effect_media: Some(plugin.manifest.effect.media.as_str().to_string()),
                    manifest_archive_path: Some(metadata_archive),
                    manifest_sha256: Some(manifest_meta.sha256),
                    manifest_size: Some(manifest_meta.size),
                    wasm_archive_path: Some(wasm_archive),
                    wasm_sha256: Some(wasm_meta.sha256),
                    wasm_size: Some(wasm_meta.size),
                    references,
                });
            }
        }
    }
    let unresolved_plugins: Vec<String> = items
        .iter()
        .filter(|item| item.status == "missing")
        .map(|item| item.id.clone())
        .collect();
    Ok(PluginsSection {
        used_count: items.len(),
        included_count,
        items,
        unresolved: unresolved_plugins,
    })
}

fn is_deflated_kind(kind: &str) -> bool {
    matches!(kind, "project" | "memory" | "plugin_manifest")
}

fn build_archive(store: &EntryStore, manifest_bytes: &[u8]) -> Result<Vec<u8>, ErrorInfo> {
    let mut paths: Vec<&str> = store.entries.keys().map(String::as_str).collect();
    paths.push(MANIFEST_FILE);
    paths.sort_unstable();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for path in &paths {
        let (data, method) = if *path == MANIFEST_FILE {
            (manifest_bytes, zip::CompressionMethod::Deflated)
        } else {
            let entry = store.entries.get(*path).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("package entry `{path}` disappeared during archive build"),
                )
            })?;
            (
                entry.data.as_slice(),
                if is_deflated_kind(entry.kind) {
                    zip::CompressionMethod::Deflated
                } else {
                    zip::CompressionMethod::Stored
                },
            )
        };
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        writer.start_file(*path, options).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("build package archive entry `{path}`: {error}"),
            )
        })?;
        writer.write_all(data).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("write package archive entry `{path}`: {error}"),
            )
        })?;
    }
    let cursor = writer.finish().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("finish package archive: {error}"),
        )
    })?;
    Ok(cursor.into_inner())
}

fn verify_archive(
    bytes: &[u8],
    manifest_bytes: &[u8],
    entries: &[ManifestEntry],
) -> Result<(), ErrorInfo> {
    let internal = |message: String| ErrorInfo::new(ErrorCode::Internal, message);
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| internal(format!("verify package archive: {error}")))?;
    if archive.len() != entries.len() + 1 {
        return Err(internal(format!(
            "package archive has {} entries, expected {}",
            archive.len(),
            entries.len() + 1
        )));
    }
    let mut expected_by_path: BTreeMap<&str, &ManifestEntry> = BTreeMap::new();
    for entry in entries {
        expected_by_path.insert(entry.path.as_str(), entry);
    }
    let mut expected_names: Vec<String> = entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    expected_names.push(MANIFEST_FILE.to_string());
    expected_names.sort();
    let mut names = Vec::with_capacity(archive.len());
    let mut buffer = [0u8; 64 * 1024];
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|error| {
            internal(format!("read package archive entry {index}: {error}"))
        })?;
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|error| internal(format!("package archive entry name is not UTF-8: {error}")))?
            .to_string();
        validate_archive_path(&name)
            .map_err(|error| internal(format!("invalid generated package entry: {}", error.message)))?;
        if entry.is_dir() || entry.is_symlink() || entry.encrypted() {
            return Err(internal(format!(
                "package archive entry `{name}` is not a regular unencrypted file"
            )));
        }
        let declared = entry.size();
        if declared > MAX_PACKAGE_FILE_BYTES {
            return Err(internal(format!(
                "package archive entry `{name}` exceeds the per-file limit"
            )));
        }
        let mut limited = entry.take(declared.saturating_add(1));
        let mut total = 0u64;
        let mut manifest_matches = true;
        let mut hasher = Sha256::new();
        loop {
            let read = limited.read(&mut buffer).map_err(|error| {
                internal(format!("read package archive entry `{name}`: {error}"))
            })?;
            if read == 0 {
                break;
            }
            let offset = total as usize;
            total = total.saturating_add(read as u64);
            if total > MAX_PACKAGE_FILE_BYTES {
                return Err(internal(format!(
                    "package archive entry `{name}` exceeds the per-file limit"
                )));
            }
            if name == MANIFEST_FILE {
                let end = offset.saturating_add(read);
                if end > manifest_bytes.len()
                    || manifest_bytes.get(offset..end) != Some(&buffer[..read])
                {
                    manifest_matches = false;
                }
            } else {
                hasher.update(&buffer[..read]);
            }
        }
        if name == MANIFEST_FILE {
            if !manifest_matches || total as usize != manifest_bytes.len() {
                return Err(internal(
                    "package archive manifest.json does not match generated manifest bytes"
                        .to_string(),
                ));
            }
        } else {
            let expected = expected_by_path.get(name.as_str()).ok_or_else(|| {
                internal(format!("package archive contains unexpected entry `{name}`"))
            })?;
            let digest = hasher.finalize();
            let actual: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            if total != expected.size || actual != expected.sha256 {
                return Err(internal(format!(
                    "package archive entry `{name}` does not match its manifest hash/size"
                )));
            }
        }
        names.push(name);
    }
    if names != expected_names {
        return Err(internal(
            "package archive entries are missing, duplicated, or not sorted".to_string(),
        ));
    }
    Ok(())
}

fn check_destination_metadata(destination: &Path) -> Result<(), ErrorInfo> {
    match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(invalid_state(
                    format!(
                        "package output path must not be a symlink: {}",
                        destination.display()
                    ),
                    "unsafe_output_path",
                ));
            }
            if !metadata.is_file() {
                return Err(invalid_state(
                    format!(
                        "package output path is not a regular file: {}",
                        destination.display()
                    ),
                    "output_not_file",
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ErrorInfo::io("inspect package output path", error)),
    }
}

/// Compare a file against expected bytes in fixed-size chunks without loading
/// the whole file into memory. Missing/unreadable files keep the caller's IO
/// error context; a short, long, or differing file returns `Ok(false)`.
fn file_matches_bytes(
    path: &Path,
    expected: &[u8],
    context: &str,
) -> Result<bool, ErrorInfo> {
    let mut file = fs::File::open(path).map_err(|error| ErrorInfo::io(context, error))?;
    let mut buffer = [0u8; 64 * 1024];
    let mut offset = 0usize;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| ErrorInfo::io(context, error))?;
        if read == 0 {
            break;
        }
        let end = offset.saturating_add(read);
        if end > expected.len() || expected.get(offset..end) != Some(&buffer[..read]) {
            return Ok(false);
        }
        offset = end;
    }
    Ok(offset == expected.len())
}

fn write_package_atomic(
    folder: &Path,
    destination: &Path,
    bytes: &[u8],
) -> Result<PathBuf, ErrorInfo> {
    let destination = crate::session::ensure_within(folder, destination)?;
    check_destination_metadata(&destination)?;
    let parent = destination.parent().ok_or_else(|| {
        invalid_argument(
            "package output path has no parent directory",
            "invalid_output",
        )
    })?;
    fs::create_dir_all(parent)
        .map_err(|error| ErrorInfo::io("create package output directory", error))?;
    let destination = crate::session::ensure_within(folder, &destination)?;
    check_destination_metadata(&destination)?;
    let parent = destination.parent().ok_or_else(|| {
        invalid_argument(
            "package output path has no parent directory",
            "invalid_output",
        )
    })?;
    let name = destination
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| invalid_argument("package output file name is not valid UTF-8", "invalid_output"))?;
    for _ in 0..16 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(
            ".{name}.tmp-{}-{counter}",
            std::process::id()
        ));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(ErrorInfo::io("create temporary package file", error));
            }
        };
        let written = (|| -> Result<(), ErrorInfo> {
            file.write_all(bytes)
                .map_err(|error| ErrorInfo::io("write temporary package file", error))?;
            file.flush()
                .map_err(|error| ErrorInfo::io("flush temporary package file", error))?;
            file.sync_all()
                .map_err(|error| ErrorInfo::io("sync temporary package file", error))
        })();
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        match file_matches_bytes(&temporary, bytes, "read temporary package file") {
            Ok(true) => {}
            Ok(false) => {
                let _ = fs::remove_file(&temporary);
                return Err(ErrorInfo::new(
                    ErrorCode::Internal,
                    "temporary package readback does not match generated bytes",
                ));
            }
            Err(error) => {
                let _ = fs::remove_file(&temporary);
                return Err(error);
            }
        }
        if let Err(error) = fs::rename(&temporary, &destination) {
            let _ = fs::remove_file(&temporary);
            return Err(ErrorInfo::io("finish package write", error));
        }
        if !file_matches_bytes(&destination, bytes, "read back package output")? {
            return Err(ErrorInfo::new(
                ErrorCode::Internal,
                "package output readback does not match written bytes",
            ));
        }
        return Ok(destination);
    }
    Err(ErrorInfo::new(
        ErrorCode::Io,
        "could not allocate a unique temporary package file",
    ))
}

/// Collect a project and its referenced dependencies into a deterministic
/// `.ncpkg` archive.
pub fn collect(
    output_path: PathBuf,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let record = crate::active_session(session_id)?;
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    match fs::symlink_metadata(&output_path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(invalid_state(
                format!(
                    "package output path must not be a symlink: {}",
                    output_path.display()
                ),
                "unsafe_output_path",
            ));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(invalid_state(
                format!(
                    "package output path is not a regular file: {}",
                    output_path.display()
                ),
                "output_not_file",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("inspect package output path", error)),
    }
    let destination = crate::session::ensure_within(&record.folder, &output_path)?;
    let extension_ok = destination
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(PACKAGE_EXTENSION));
    if !extension_ok {
        return Err(invalid_argument(
            format!(
                "package --output must use the .{PACKAGE_EXTENSION} extension: {}",
                destination.display()
            ),
            "invalid_output_extension",
        ));
    }
    if destination == project_file {
        return Err(invalid_state(
            "package output must not overwrite the project file",
            "unsafe_output_path",
        ));
    }

    let raw = read_project_json_bytes(&project_file)?;
    let project = {
        let raw_text = std::str::from_utf8(&raw).map_err(|_| {
            invalid_argument(
                format!("project file is not valid UTF-8: {}", project_file.display()),
                "invalid_project",
            )
        })?;
        Project::from_json(raw_text).map_err(engine_error)?
    };
    let project_dir = project_file.parent().ok_or_else(|| {
        invalid_state("project file has no parent directory", "invalid_project")
    })?;
    let scene_hash = project.scene.content_hash_hex().map_err(scene_error)?;

    let mut store = EntryStore::new();
    let project_entry = store.insert(PROJECT_FILE, "project", raw)?;
    let project_sha256 = project_entry.sha256.clone();
    let project_summary = ProjectSummary {
        id: format!("sha256:{project_sha256}"),
        name: project.name.clone(),
        resolution: ResolutionSummary {
            width: project.scene.width(),
            height: project.scene.height(),
        },
        fps: project.fps,
        fps_text: format!("{}/{}", project.fps.numerator, project.fps.denominator),
        duration: project_duration(&project),
        scene_hash,
        project_sha256,
        project_size_bytes: project_entry.size,
        project_entry: PROJECT_FILE.to_string(),
    };

    let mut skipped = Vec::new();
    let mut unresolved = Vec::new();
    let (assets, asset_skipped) = collect_assets(&project, project_dir, &mut store)?;
    skipped.extend(asset_skipped);
    let fonts = collect_fonts(&project, &mut store, &mut skipped, &mut unresolved)?;
    let plugins = collect_plugins(&project, &mut store, &mut unresolved)?;

    let memory_state = memory::load_for_project(&project_file);
    let memory_summary = match &memory_state {
        MemoryFile::Absent { .. } => MemorySummary {
            present: false,
            included: false,
            status: "absent".to_string(),
            archive_path: None,
            sha256: None,
            size: None,
            schema: None,
        },
        MemoryFile::Valid {
            size_bytes,
            memory: agent,
            ..
        } => {
            let raw_bytes = memory_state.raw_bytes().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    "valid project memory did not expose raw bytes",
                )
            })?;
            let meta = store.insert(MEMORY_ARCHIVE_PATH, "memory", raw_bytes.to_vec())?;
            MemorySummary {
                present: true,
                included: true,
                status: "included".to_string(),
                archive_path: Some(MEMORY_ARCHIVE_PATH.to_string()),
                sha256: Some(meta.sha256),
                size: Some(*size_bytes),
                schema: Some(agent.schema.clone()),
            }
        }
        MemoryFile::Invalid { issues, .. } => {
            let code = issues
                .first()
                .map(|issue| issue.code)
                .unwrap_or("memory_invalid");
            let message = issues
                .iter()
                .take(4)
                .map(|issue| issue.message.clone())
                .collect::<Vec<_>>()
                .join("; ");
            let error_code = if code == "memory_unsafe_path" {
                ErrorCode::InvalidState
            } else {
                ErrorCode::InvalidArgument
            };
            return Err(
                ErrorInfo::new(error_code, format!("invalid project memory .ninocut/agent.json: {message}"))
                    .with_context("kind", code),
            );
        }
    };

    let skipped = normalize_notes(skipped);
    let unresolved = normalize_notes(unresolved);
    let manifest_entries: Vec<ManifestEntry> = store
        .entries
        .iter()
        .map(|(path, entry)| ManifestEntry {
            path: path.clone(),
            sha256: entry.sha256.clone(),
            size: entry.size,
            kind: entry.kind.to_string(),
        })
        .collect();
    let dependencies = Dependencies {
        assets: assets.items.iter().map(|item| item.id.clone()).collect(),
        fonts: fonts.items.iter().map(|item| item.family.clone()).collect(),
        plugins: plugins.items.iter().map(|item| item.id.clone()).collect(),
        memory: memory_summary.present,
    };
    let limits = LimitsSummary {
        max_entries: MAX_PACKAGE_ENTRIES,
        max_file_bytes: MAX_PACKAGE_FILE_BYTES,
        max_total_bytes: MAX_PACKAGE_TOTAL_BYTES,
        max_path_len: MAX_PACKAGE_PATH_LEN,
        max_path_segment_len: MAX_PACKAGE_PATH_SEGMENT_LEN,
        max_project_json_bytes: MAX_PROJECT_JSON_BYTES,
        max_memory_bytes: memory::MAX_AGENT_MEMORY_BYTES,
        max_user_font_bytes: crate::MAX_USER_FONT_BYTES,
        max_plugin_wasm_bytes: ninocut_plugins::MAX_PLUGIN_WASM_BYTES,
    };
    let capabilities = PackageCapabilities {
        restore_command: false,
        import_command: false,
        bundles_user_fonts: true,
        bundles_system_fonts: false,
        bundles_bundled_fonts: false,
        bundles_installed_plugin_binaries: true,
        bundles_missing_plugins: false,
        timestamps: false,
        signatures: false,
        encryption: false,
        network: false,
        note: "Collect-only package; no restore/import command yet. Used user font files are bundled under fonts/; system, bundled, generic, and NINOCUT_FONTS override font files are never bundled. Installed referenced plugin metadata and plugin.wasm are bundled when available; missing plugins are recorded in unresolved. Deterministic archive without timestamps, signatures, or encryption; no network access.",
    };
    let manifest = PackageManifest {
        schema: PROJECT_PACKAGE_SCHEMA,
        format: PROJECT_PACKAGE_FORMAT,
        artifact: "ncpkg",
        archive: "zip",
        created_by: CreatedBy {
            name: "NinoCut",
            version: VERSION,
        },
        project: project_summary,
        dependencies,
        assets,
        fonts,
        plugins,
        memory: memory_summary,
        entries: manifest_entries,
        skipped,
        unresolved,
        limits,
        capabilities,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize package manifest: {error}"),
        )
    })?;
    manifest_bytes.push(b'\n');
    if manifest_bytes.len() as u64 > MAX_PACKAGE_FILE_BYTES {
        return Err(invalid_argument(
            format!(
                "package manifest.json is {} bytes, above the {MAX_PACKAGE_FILE_BYTES} byte per-file limit",
                manifest_bytes.len()
            ),
            "package_limit",
        ));
    }
    let total_with_manifest = store
        .total_bytes
        .checked_add(manifest_bytes.len() as u64)
        .ok_or_else(|| invalid_argument("package size overflow", "package_limit"))?;
    if total_with_manifest > MAX_PACKAGE_TOTAL_BYTES {
        return Err(invalid_argument(
            format!(
                "package payload including manifest.json exceeds the {MAX_PACKAGE_TOTAL_BYTES} byte total limit"
            ),
            "package_limit",
        ));
    }
    if store.entries.len() + 1 > MAX_PACKAGE_ENTRIES {
        return Err(invalid_argument(
            format!("package exceeds the {MAX_PACKAGE_ENTRIES} entry limit"),
            "package_limit",
        ));
    }
    let package_bytes = build_archive(&store, &manifest_bytes)?;
    // The raw entry payloads are no longer needed once the ZIP bytes exist.
    drop(store);
    verify_archive(&package_bytes, &manifest_bytes, &manifest.entries)?;
    let destination = write_package_atomic(&record.folder, &destination, &package_bytes)?;
    let package_sha256 = sha256_hex(&package_bytes);
    let report = CollectReport {
        schema: PROJECT_PACKAGE_SCHEMA,
        format: PROJECT_PACKAGE_FORMAT,
        project: project_file.display().to_string(),
        output: destination.display().to_string(),
        bytes: package_bytes.len() as u64,
        sha256: package_sha256.clone(),
        entry_count: manifest.entries.len() + 1,
        manifest_entry_count: manifest.entries.len(),
        assets: &manifest.assets,
        fonts: &manifest.fonts,
        plugins: &manifest.plugins,
        memory: &manifest.memory,
        entries: &manifest.entries,
        skipped: &manifest.skipped,
        unresolved: &manifest.unresolved,
        verified: true,
        limits: &manifest.limits,
        capabilities: &manifest.capabilities,
    };
    let mut payload = serde_json::to_value(&report).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize collect result: {error}"),
        )
    })?;
    crate::attach_session(&mut payload, session_id);
    let human = format!(
        "collected project `{}` into {} ({} bytes, {} entries, {} asset(s), {} font(s), {} plugin(s), {} unresolved, sha256 {}, verified)",
        project.name,
        destination.display(),
        package_bytes.len(),
        manifest.entries.len() + 1,
        manifest.assets.count,
        manifest.fonts.used_count,
        manifest.plugins.used_count,
        manifest.unresolved.len(),
        package_sha256
    );
    finish(output, "project.collect", payload, human)
}

#[derive(Debug, Serialize)]
struct PackageManifest {
    schema: &'static str,
    format: &'static str,
    artifact: &'static str,
    archive: &'static str,
    created_by: CreatedBy,
    project: ProjectSummary,
    dependencies: Dependencies,
    assets: AssetsSection,
    fonts: FontsSection,
    plugins: PluginsSection,
    memory: MemorySummary,
    entries: Vec<ManifestEntry>,
    skipped: Vec<ResolutionNote>,
    unresolved: Vec<ResolutionNote>,
    limits: LimitsSummary,
    capabilities: PackageCapabilities,
}

#[derive(Debug, Serialize)]
struct CreatedBy {
    name: &'static str,
    version: &'static str,
}

#[derive(Debug, Serialize)]
struct ProjectSummary {
    id: String,
    name: String,
    resolution: ResolutionSummary,
    fps: FrameRate,
    fps_text: String,
    duration: Value,
    scene_hash: String,
    project_sha256: String,
    project_size_bytes: u64,
    project_entry: String,
}

#[derive(Debug, Serialize)]
struct ResolutionSummary {
    width: f32,
    height: f32,
}

#[derive(Debug, Serialize)]
struct Dependencies {
    assets: Vec<String>,
    fonts: Vec<String>,
    plugins: Vec<String>,
    memory: bool,
}

#[derive(Debug, Serialize)]
struct AssetsSection {
    count: usize,
    files: usize,
    items: Vec<AssetSummary>,
}

#[derive(Debug, Serialize)]
struct AssetSummary {
    id: String,
    path: String,
    archive_path: String,
    kind: String,
    sha256: String,
    size: u64,
    references: Vec<Value>,
}

#[derive(Debug, Serialize)]
struct FontsSection {
    status: FontStatusSummary,
    used_count: usize,
    items: Vec<FontFamilySummary>,
    bundled_files: Vec<FontFileSummary>,
    unresolved: Vec<String>,
}

#[derive(Debug, Serialize)]
struct FontStatusSummary {
    loaded: bool,
    source: Option<String>,
    face_count: usize,
    family_count: usize,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct FontFamilySummary {
    family: String,
    available: Option<bool>,
    source: String,
    archive_paths: Vec<String>,
    references: Vec<FontReference>,
}

#[derive(Debug, Serialize)]
struct FontReference {
    node: String,
    precomp: Option<String>,
    kind: String,
}

#[derive(Debug, Serialize)]
struct FontFileSummary {
    archive_path: String,
    filename: String,
    sha256: String,
    size: u64,
    families: Vec<String>,
}

#[derive(Debug, Serialize)]
struct PluginsSection {
    used_count: usize,
    included_count: usize,
    items: Vec<PluginSummary>,
    unresolved: Vec<String>,
}

#[derive(Debug, Serialize)]
struct PluginSummary {
    id: String,
    installed: bool,
    enabled: Option<bool>,
    status: String,
    version: Option<String>,
    plugin_schema: Option<String>,
    effect_name: Option<String>,
    effect_media: Option<String>,
    manifest_archive_path: Option<String>,
    manifest_sha256: Option<String>,
    manifest_size: Option<u64>,
    wasm_archive_path: Option<String>,
    wasm_sha256: Option<String>,
    wasm_size: Option<u64>,
    references: Vec<PluginReference>,
}

#[derive(Debug, Serialize)]
struct PluginReference {
    node: String,
    precomp: Option<String>,
    attachment_index: usize,
    enabled: bool,
}

#[derive(Debug, Serialize)]
struct MemorySummary {
    present: bool,
    included: bool,
    status: String,
    archive_path: Option<String>,
    sha256: Option<String>,
    size: Option<u64>,
    schema: Option<String>,
}

#[derive(Debug, Serialize)]
struct ManifestEntry {
    path: String,
    sha256: String,
    size: u64,
    kind: String,
}

#[derive(Debug, Clone, Serialize)]
struct ResolutionNote {
    kind: String,
    id: String,
    reason: String,
}

#[derive(Debug, Serialize)]
struct LimitsSummary {
    max_entries: usize,
    max_file_bytes: u64,
    max_total_bytes: u64,
    max_path_len: usize,
    max_path_segment_len: usize,
    max_project_json_bytes: u64,
    max_memory_bytes: u64,
    max_user_font_bytes: u64,
    max_plugin_wasm_bytes: u64,
}

#[derive(Debug, Serialize)]
struct PackageCapabilities {
    restore_command: bool,
    import_command: bool,
    bundles_user_fonts: bool,
    bundles_system_fonts: bool,
    bundles_bundled_fonts: bool,
    bundles_installed_plugin_binaries: bool,
    bundles_missing_plugins: bool,
    timestamps: bool,
    signatures: bool,
    encryption: bool,
    network: bool,
    note: &'static str,
}

#[derive(Debug, Serialize)]
struct CollectReport<'a> {
    schema: &'static str,
    format: &'static str,
    project: String,
    output: String,
    bytes: u64,
    sha256: String,
    entry_count: usize,
    manifest_entry_count: usize,
    assets: &'a AssetsSection,
    fonts: &'a FontsSection,
    plugins: &'a PluginsSection,
    memory: &'a MemorySummary,
    entries: &'a [ManifestEntry],
    skipped: &'a [ResolutionNote],
    unresolved: &'a [ResolutionNote],
    verified: bool,
    limits: &'a LimitsSummary,
    capabilities: &'a PackageCapabilities,
}

#[cfg(test)]
mod tests {
    use super::{
        build_archive, file_matches_bytes, html_font_families, plugin_archive_paths,
        validate_archive_path, verify_archive, EntryStore, ManifestEntry,
    };

    #[test]
    fn archive_paths_reject_traversal_absolute_backslash_and_reserved_names() {
        assert!(validate_archive_path("manifest.json").is_ok());
        assert!(validate_archive_path("assets/logo.png").is_ok());
        assert!(validate_archive_path("fonts/NinoTest-Regular.ttf").is_ok());
        for bad in [
            "",
            "/abs",
            "a/../b",
            "a//b",
            "a\\b",
            "C:/x",
            "a/.hidden",
            "assets/CON.png",
            "assets/trailing.",
            "assets/ leading.png",
        ] {
            assert!(validate_archive_path(bad).is_err(), "should reject {bad:?}");
        }
        let long_segment = format!("assets/{}.png", "a".repeat(129));
        assert!(validate_archive_path(&long_segment).is_err());
    }

    #[test]
    fn plugin_archive_paths_encode_unsafe_ids_deterministically() {
        let (metadata, wasm) = plugin_archive_paths("com.example.tint").unwrap();
        assert_eq!(metadata, "plugins/com.example.tint/marketplace.json");
        assert_eq!(wasm, "plugins/com.example.tint/plugin.wasm");
        let (metadata, wasm) = plugin_archive_paths("acme:glow").unwrap();
        assert_eq!(metadata, "plugins/%acme%3Aglow/marketplace.json");
        assert_eq!(wasm, "plugins/%acme%3Aglow/plugin.wasm");
        assert!(validate_archive_path(&metadata).is_ok());
        assert!(validate_archive_path(&wasm).is_ok());
        let mut seen = std::collections::BTreeSet::new();
        let mut ids: Vec<String> = [
            "acme:glow",
            "p-con",
            "con",
            ".hidden",
            "trailing.",
            "Acme:Glow",
            "acme:Glow",
            "com.example.tint",
        ]
        .iter()
        .map(|id| (*id).to_owned())
        .collect();
        ids.push(format!("acme:{}", "x".repeat(123)));
        for id in &ids {
            let (metadata, wasm) = plugin_archive_paths(id).unwrap();
            assert!(validate_archive_path(&metadata).is_ok(), "invalid path for {id}: {metadata}");
            assert!(validate_archive_path(&wasm).is_ok(), "invalid path for {id}: {wasm}");
            assert!(!metadata.contains(':'), "colon must be encoded for {id}");
            assert!(seen.insert(metadata), "archive path collision for {id}");
        }
    }

    #[test]
    fn html_font_inventory_reads_inline_and_style_declarations() {
        let families = html_font_families(
            r#"<style>.a { font-family: "Times New Roman", serif; }</style><div style="font-family: Georgia, sans-serif">Hi</div>"#,
        );
        assert_eq!(families, vec!["Georgia", "Times New Roman", "sans-serif", "serif"]);
        assert_eq!(html_font_families("<p>plain</p>"), vec!["sans-serif"]);
    }

    #[test]
    fn streamed_archive_verification_accepts_generated_and_rejects_mismatch() {
        let mut store = EntryStore::new();
        let data = b"{\"schema\":\"demo\"}".to_vec();
        let meta = store
            .insert("project.json", "project", data.clone())
            .unwrap();
        let entries = vec![ManifestEntry {
            path: "project.json".to_string(),
            sha256: meta.sha256.clone(),
            size: meta.size,
            kind: "project".to_string(),
        }];
        let manifest_bytes = b"{\"entries\":[]}\n";
        let archive = build_archive(&store, manifest_bytes).unwrap();
        verify_archive(&archive, manifest_bytes, &entries).unwrap();
        let wrong = vec![ManifestEntry {
            path: entries[0].path.clone(),
            sha256: "0".repeat(64),
            size: entries[0].size,
            kind: entries[0].kind.clone(),
        }];
        let error = verify_archive(&archive, manifest_bytes, &wrong).unwrap_err();
        assert!(error.message.contains("does not match its manifest hash/size"));
        let error = verify_archive(&archive, b"other", &entries).unwrap_err();
        assert!(error.message.contains("manifest.json does not match"));
    }

    #[test]
    fn streamed_file_compare_handles_equal_short_long_and_missing() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-collect-compare-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("payload.bin");
        let bytes = vec![7u8; 70_000];
        std::fs::write(&path, &bytes).unwrap();
        assert!(file_matches_bytes(&path, &bytes, "read temp").unwrap());
        assert!(!file_matches_bytes(&path, &bytes[..69_999], "read temp").unwrap());
        let mut longer = bytes.clone();
        longer.push(1);
        assert!(!file_matches_bytes(&path, &longer, "read temp").unwrap());
        assert!(!file_matches_bytes(&path, &[8u8; 70_000], "read temp").unwrap());
        let missing = root.join("missing.bin");
        let error = file_matches_bytes(&missing, &bytes, "read temp").unwrap_err();
        assert!(error.message.starts_with("read temp:"));
        let _ = std::fs::remove_dir_all(root);
    }
}
