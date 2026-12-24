//! Read-only project doctor diagnostics and conservative safe repairs.
//!
//! `project doctor` reuses the shared static diagnostics from
//! `project validate`/`project context` and adds deterministic checks for
//! scene/timeline validation, precomps, unused/empty timeline tracks, asset
//! kinds, session state, and canonical project JSON formatting.
//!
//! `--apply-safe` is deliberately conservative. Only two repairs are ever
//! applied automatically, both deterministically, atomically, and without
//! changing rendered output or deleting user files:
//! 1. Canonical project JSON formatting when the document is semantically
//!    identical to the canonical serialization.
//! 2. Normalization of safe relative asset paths (for example
//!    `./assets/a.png` or `assets//a.png` to `assets/a.png`) that resolve to
//!    the same project-relative file.
//!
//! Destructive or behavior-changing suggestions (unused asset removal, font
//! or plugin installation/changes, node/timeline content edits) are never
//! applied automatically.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ninocut_anim::{AnimError, Timeline};
use ninocut_core::{ErrorCode, ErrorInfo, PrecompId};
use ninocut_engine::{EngineError, Project};
use ninocut_plugins::{PluginError, PluginRegistry};
use ninocut_scene::{ContentHash, NodeKind, SceneError};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::editor::asset::asset_kind;
use crate::editor::common::{
    engine_error, project_payload, read_project_json_bytes, read_project_json_string,
    save_project_prepared, ProjectArg, MAX_PROJECT_JSON_BYTES,
};
use crate::editor::context::shared_static_diagnostics;
use crate::editor::memory::{self, AgentMemory, MemoryFile};
use crate::editor::template;
use crate::output::Output;

/// Schema identifier of the project doctor payload.
pub(crate) const PROJECT_DOCTOR_SCHEMA: &str = "ninocut.project.doctor/v1";

const MAX_DOCTOR_LIST_ITEMS: usize = 500;

fn invalid_argument(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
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

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn suggested_action(code: &str, issue: &Value) -> String {
    let asset = text(issue, "asset");
    let node = text(issue, "node");
    let precomp = text(issue, "precomp");
    let plugin = text(issue, "plugin");
    let font = text(issue, "font");
    let track = text(issue, "track");
    let clip = text(issue, "clip");
    let session = text(issue, "session");
    match code {
        "missing_asset_mapping" => format!(
            "Map asset `{asset}` to an existing project file (for example `ninocut asset relink {asset} <file>`) or remove the scene/timeline reference."
        ),
        "missing_asset_file" => format!(
            "Restore or relink the missing asset file with `ninocut asset relink {asset} <file>`, or remove the asset/reference after review."
        ),
        "asset_not_file" => format!(
            "Point asset `{asset}` at a regular file with `ninocut asset relink {asset} <file>`, or remove it after review."
        ),
        "unsupported_asset_extension" => format!(
            "Replace asset `{asset}` with a supported media format and relink it."
        ),
        "invalid_asset_path" => {
            if issue.get("safe_fix").and_then(Value::as_bool) == Some(true) {
                "Run `ninocut project doctor --apply-safe` to normalize this safe relative asset path.".to_owned()
            } else {
                format!(
                    "Use a safe relative asset path inside the project directory with `ninocut asset relink {asset} <file>`."
                )
            }
        }
        "asset_path_escapes_project" => format!(
            "Replace the symlinked asset path for asset `{asset}` with a regular file inside the project directory (or relink it with `ninocut asset relink {asset} <file>`)."
        ),
        "invalid_asset_content" => format!(
            "Re-export or repair asset `{asset}` so it decodes statically, then re-import or relink it."
        ),
        "shared_asset_path" => {
            "Review multiple asset ids mapping to the same file; keep separate files or one canonical asset id.".to_owned()
        }
        "unused_asset" => format!(
            "Review whether asset `{asset}` is still needed; if not, remove it explicitly with `ninocut asset remove {asset} --delete-file` (destructive, never automatic)."
        ),
        "missing_font" => format!(
            "Import or install font family `{font}`, or change the text node font family to an available family."
        ),
        "font_status_unavailable" => {
            "Check the font environment (`NINOCUT_FONTS`, bundled fonts, user fonts) and rerun `ninocut font list`.".to_owned()
        }
        "plugin_missing" => format!(
            "Install plugin `{plugin}` (`ninocut plugin install ...`) or remove the plugin effect attachment after review."
        ),
        "plugin_disabled" => format!(
            "Enable plugin `{plugin}` or its attachment if it should apply, or remove the disabled attachment (not applied automatically)."
        ),
        "plugin_unsupported_media" => {
            "Replace the audio-only plugin with an image effect plugin or remove the attachment.".to_owned()
        }
        "plugin_invalid_params" => {
            "Fix the plugin effect params to match the installed plugin manifest or remove the attachment.".to_owned()
        }
        "plugin_registry_error" => {
            "Check plugin registry permissions/manifests and rerun `ninocut plugin list`.".to_owned()
        }
        "checkpoint_scan_failed" => {
            "Check the project `checkpoints` directory and back up or remove unreadable checkpoint files.".to_owned()
        }
        "project_json_not_canonical" => {
            "Run `ninocut project doctor --apply-safe` to rewrite canonical project JSON formatting without changing project data.".to_owned()
        }
        "unused_precomp" => format!(
            "Review whether precomp `{precomp}` is still used; if not, remove it explicitly with `ninocut precomp remove {precomp}` (destructive, never automatic)."
        ),
        "empty_precomp" => format!(
            "Add nodes to precomp `{precomp}` or remove it explicitly after review."
        ),
        "timeline_empty" => {
            "Add tracks/clips with `timeline track add`/`timeline clip add`, or explicitly remove the empty timeline.".to_owned()
        }
        "timeline_track_empty" => format!(
            "Add clips to track `{track}` with `timeline clip add`, or remove the empty track after review."
        ),
        "timeline_zero_duration" => {
            "Increase timeline duration with `ninocut timeline set-duration`.".to_owned()
        }
        "timeline_clip_asset_kind_mismatch" => {
            "Relink the clip to a compatible media asset or change the clip kind with `ninocut timeline clip update`.".to_owned()
        }
        "timeline_frame_rate_mismatch" => {
            "Review the timeline frame rate versus project fps; update it only if this is unintended.".to_owned()
        }
        "session_project_file_mismatch" => {
            "Run `ninocut project open <file>` for the active session to refresh session project state.".to_owned()
        }
        "session_project_missing" => {
            "Restore the session's project file or reopen the intended project with `ninocut project open <file>`.".to_owned()
        }
        "session_open_project_differs" => format!(
            "Run `ninocut project open <file>` if this project should be tracked by session `{session}`; --project analysis is unaffected."
        ),
        "invalid_html_states" => {
            "Clear or repair invalid forced HTML states via `ninocut project state --clear` or project.json, then rerun `project validate`.".to_owned()
        }
        "invalid_project_name" => {
            "Set a non-empty project name with `ninocut project update --name <name>`.".to_owned()
        }
        "invalid_project_fps" => {
            "Set a positive project frame rate with `ninocut project update --fps <rate>`.".to_owned()
        }
        "invalid_project" => {
            "Repair the invalid project document (or restore a checkpoint), then rerun `ninocut project validate --stats`.".to_owned()
        }
        "memory_unsafe_path" => {
            "Replace the symlinked or non-regular `.ninocut` project memory path with a regular directory/file inside the project folder, or rewrite memory with `ninocut project memory set --file <FILE> --project <FILE>`.".to_owned()
        }
        "memory_oversized" => {
            "Rewrite `.ninocut/agent.json` within the 256 KiB limit using `ninocut project memory set --file <FILE> --project <FILE>`.".to_owned()
        }
        "memory_invalid_json"
        | "memory_invalid_utf8"
        | "memory_invalid_schema"
        | "memory_invalid_field"
        | "memory_invalid_resolution"
        | "memory_invalid_fps"
        | "memory_invalid_rule"
        | "memory_invalid_plugin"
        | "memory_unknown_field"
        | "memory_unreadable" => {
            "Fix `.ninocut/agent.json` or rewrite it with `ninocut project memory set --file <FILE> --project <FILE>`, then rerun `ninocut project doctor --json`.".to_owned()
        }
        "memory_plugin_missing" => format!(
            "Install preferred plugin `{plugin}` (`ninocut plugin install ...`) or update `.ninocut/agent.json` with `ninocut project memory set --file <FILE> --project <FILE>`."
        ),
        "memory_plugin_disabled" => format!(
            "Enable preferred plugin `{plugin}` or update `.ninocut/agent.json` with `ninocut project memory set --file <FILE> --project <FILE>`."
        ),
        "memory_plugin_registry_error" => {
            "Check plugin registry permissions/manifests and rerun `ninocut project doctor --json`.".to_owned()
        }
        "memory_resolution_mismatch" => {
            "Update `.ninocut/agent.json` with `ninocut project memory set --file <FILE> --project <FILE>` or run `ninocut project update --width/--height` if the project should match memory.".to_owned()
        }
        "memory_fps_mismatch" => {
            "Update `.ninocut/agent.json` with `ninocut project memory set --file <FILE> --project <FILE>` or run `ninocut project update --fps <rate>` if the project should match memory.".to_owned()
        }
        code if code.starts_with("template_") || code.starts_with("slot_") || code.starts_with("lock_") => {
            "Fix `.ninocut/template.json` (schema, slots, targets, locks) and rerun `ninocut project template validate --json`.".to_owned()
        }
        "missing_node"
        | "missing_parent"
        | "root_has_parent"
        | "duplicate_root"
        | "duplicate_child"
        | "parent_mismatch"
        | "unlisted_child"
        | "node_not_root"
        | "cycle"
        | "node_id_mismatch"
        | "invalid_node"
        | "track_matte_missing"
        | "track_matte_self"
        | "track_matte_not_sibling"
        | "track_matte_cycle"
        | "duplicate_animation"
        | "unknown_animation"
        | "animation"
        | "invalid_dimension"
        | "invalid_color"
        | "invalid_schema" => {
            let target = if !node.is_empty() { format!("node `{node}`") } else { "the scene".to_owned() };
            format!(
                "Repair the invalid scene structure or reference involving {target} in project.json (or restore a checkpoint), then rerun `ninocut project validate --stats`."
            )
        }
        "missing_precomp"
        | "duplicate_precomp"
        | "precomp_in_use"
        | "precomp_cycle"
        | "precomp_depth_exceeded"
        | "invalid_precomp" => {
            let target = if !precomp.is_empty() { format!("precomp `{precomp}`") } else { "a precomp definition".to_owned() };
            format!(
                "Repair the invalid precomp reference/cycle involving {target} (or restore a checkpoint), then rerun `ninocut project validate --stats`."
            )
        }
        "invalid_id"
        | "invalid_frame_rate"
        | "invalid_time"
        | "empty_keyframes"
        | "duplicate_channel"
        | "duplicate_keyframe_time"
        | "unsorted_keyframes"
        | "keyframe_out_of_range"
        | "invalid_channel_modifier"
        | "value_type_mismatch"
        | "inconsistent_value_type"
        | "non_finite_value"
        | "invalid_clip"
        | "invalid_asset_id"
        | "duplicate_track"
        | "duplicate_clip"
        | "unknown_track"
        | "unknown_clip"
        | "unsorted_clips"
        | "overlapping_clips"
        | "clip_out_of_bounds"
        | "invalid_speed"
        | "invalid_source_range"
        | "invalid_transition"
        | "invalid_track_kind"
        | "invalid_marker"
        | "invalid_in_out"
        | "invalid_timeline" => {
            let mut target = String::new();
            if !track.is_empty() {
                target.push_str(&format!("track `{track}`"));
            }
            if !clip.is_empty() {
                if !target.is_empty() {
                    target.push(' ');
                }
                target.push_str(&format!("clip `{clip}`"));
            }
            if target.is_empty() {
                target = "the timeline".to_owned();
            } else {
                target = format!("{target} in the timeline");
            }
            format!(
                "Repair {target} using `ninocut timeline ...` commands or restore a checkpoint, then rerun `ninocut project validate --stats`."
            )
        }
        _ => "Review the issue and repair the project, then rerun `ninocut project doctor --json`.".to_owned(),
    }
}

fn issue(
    code: &str,
    severity: &str,
    message: impl Into<String>,
    targets: &[(&str, Value)],
    safe_fix: bool,
) -> Value {
    let message = message.into();
    let mut object = Map::new();
    object.insert("code".to_owned(), json!(code));
    object.insert("severity".to_owned(), json!(severity));
    object.insert("message".to_owned(), json!(message));
    for (key, value) in targets {
        if !value.is_null() {
            object.insert((*key).to_owned(), value.clone());
        }
    }
    object.insert("safe_fix".to_owned(), json!(safe_fix));
    let partial = Value::Object(object.clone());
    object.insert(
        "suggested_action".to_owned(),
        json!(suggested_action(code, &partial)),
    );
    Value::Object(object)
}

fn issue_from_diagnostic(entry: &Value, safe_fixable_assets: &BTreeSet<String>) -> Value {
    let code = entry.get("code").and_then(Value::as_str).unwrap_or("unknown");
    let severity = match entry.get("severity").and_then(Value::as_str) {
        Some("error") => "error",
        Some("warning") => "warning",
        Some("info") => "info",
        _ => "warning",
    };
    let message = entry.get("message").and_then(Value::as_str).unwrap_or("").to_owned();
    let mut targets: Vec<(&str, Value)> = Vec::new();
    for key in [
        "node",
        "asset",
        "precomp",
        "plugin",
        "track",
        "clip",
        "path",
        "attachment_index",
        "requested",
        "schema",
    ] {
        if let Some(value) = entry.get(key) {
            if !value.is_null() {
                targets.push((key, value.clone()));
            }
        }
    }
    if let Some(font) = entry.get("family") {
        if font.is_string() {
            targets.push(("font", font.clone()));
        }
    }
    if let Some(assets) = entry.get("assets") {
        if assets.is_array() {
            targets.push(("assets", assets.clone()));
        }
    }
    let safe_fix = code == "invalid_asset_path"
        && entry
            .get("asset")
            .and_then(Value::as_str)
            .is_some_and(|asset| safe_fixable_assets.contains(asset));
    issue(code, severity, message, &targets, safe_fix)
}

fn scene_error_issue(error: &SceneError) -> Value {
    if let SceneError::Animation(anim_error) = error {
        return anim_error_issue(anim_error, None);
    }
    let code = error.code();
    let message = error.to_string();
    let mut targets: Vec<(&str, Value)> = Vec::new();
    match error {
        SceneError::NodeIdMismatch { key, node } => {
            targets.push(("node", json!(node.to_string())));
            targets.push(("expected_node", json!(key.to_string())));
        }
        SceneError::InvalidNode { id, .. }
        | SceneError::MissingNode { id }
        | SceneError::Cycle { id }
        | SceneError::TrackMatteSelf { id }
        | SceneError::TrackMatteCycle { id }
        | SceneError::DuplicateRoot { id }
        | SceneError::NodeNotRoot { id } => {
            targets.push(("node", json!(id.to_string())));
        }
        SceneError::MissingParent { id, parent }
        | SceneError::RootHasParent { id, parent }
        | SceneError::DuplicateChild { id, parent }
        | SceneError::UnlistedChild { id, parent } => {
            targets.push(("node", json!(id.to_string())));
            targets.push(("parent", json!(parent.to_string())));
        }
        SceneError::ParentMismatch { id, .. } => {
            targets.push(("node", json!(id.to_string())));
        }
        SceneError::TrackMatteMissing { id, layer }
        | SceneError::TrackMatteNotSibling { id, layer } => {
            targets.push(("node", json!(id.to_string())));
            targets.push(("layer", json!(layer.to_string())));
        }
        SceneError::MissingPrecomp { id }
        | SceneError::DuplicatePrecomp { id }
        | SceneError::PrecompInUse { id }
        | SceneError::PrecompCycle { id }
        | SceneError::PrecompDepthExceeded { id, .. }
        | SceneError::InvalidPrecomp { id, .. } => {
            targets.push(("precomp", json!(id.to_string())));
        }
        SceneError::DuplicateAnimation { node, clip }
        | SceneError::UnknownAnimation { node, clip } => {
            targets.push(("node", json!(node.to_string())));
            targets.push(("clip", json!(clip.to_string())));
        }
        _ => {}
    }
    issue(code, "error", message, &targets, false)
}

fn clip_kind_label(kind: ninocut_anim::ClipKind) -> &'static str {
    match kind {
        ninocut_anim::ClipKind::Video => "video",
        ninocut_anim::ClipKind::Audio => "audio",
        ninocut_anim::ClipKind::Text => "text",
        ninocut_anim::ClipKind::Group => "group",
        ninocut_anim::ClipKind::Image => "image",
    }
}

fn anim_error_issue(error: &AnimError, timeline: Option<&Timeline>) -> Value {
    let code = error.code();
    let message = error.to_string();
    let mut targets: Vec<(&str, Value)> = Vec::new();
    match error {
        AnimError::InvalidId { kind, value, .. } => {
            let kind = kind.to_ascii_lowercase();
            if kind.contains("clip") {
                targets.push(("clip", json!(value)));
            } else if kind.contains("track") {
                targets.push(("track", json!(value)));
            } else if kind.contains("asset") {
                targets.push(("asset", json!(value)));
            }
        }
        AnimError::InvalidClip { id, .. } => {
            let is_track = timeline
                .is_some_and(|timeline| timeline.tracks.iter().any(|track| track.id.as_str() == id.as_str()));
            if is_track {
                targets.push(("track", json!(id)));
            } else {
                targets.push(("clip", json!(id)));
            }
        }
        AnimError::InvalidAssetId { value, .. } => {
            targets.push(("asset", json!(value)));
        }
        AnimError::DuplicateTrack { id } | AnimError::UnknownTrack { id } => {
            targets.push(("track", json!(id)));
        }
        AnimError::DuplicateClip { id } | AnimError::UnknownClip { id } => {
            targets.push(("clip", json!(id)));
        }
        AnimError::UnsortedClips { track } => {
            targets.push(("track", json!(track)));
        }
        AnimError::OverlappingClips { track, first, second } => {
            targets.push(("track", json!(track)));
            targets.push(("clip", json!(first)));
            targets.push(("second_clip", json!(second)));
        }
        AnimError::ClipOutOfBounds { track, clip }
        | AnimError::InvalidTrackKind { track, clip } => {
            targets.push(("track", json!(track)));
            targets.push(("clip", json!(clip)));
        }
        AnimError::InvalidSpeed { clip, .. }
        | AnimError::InvalidSourceRange { clip }
        | AnimError::InvalidTransition { clip, .. } => {
            targets.push(("clip", json!(clip)));
        }
        _ => {}
    }
    issue(code, "error", message, &targets, false)
}

fn extract_backtick_value(message: &str) -> Option<String> {
    let start = message.find('`')? + 1;
    let rest = &message[start..];
    let end = rest.find('`')?;
    Some(rest[..end].to_owned())
}

fn normalize_asset_relative_path(value: &str) -> Option<String> {
    if value.is_empty()
        || value.ends_with('/')
        || value.starts_with('/')
        || value.starts_with('\\')
    {
        return None;
    }
    let mut parts = Vec::new();
    for part in value.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') || part.contains('\\') {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    let normalized = parts.join("/");
    if normalized == value {
        None
    } else {
        Some(normalized)
    }
}

fn semantic_json_equal_to_project(raw: &str, project: &Project) -> bool {
    let Ok(left) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    let Ok(right) = serde_json::to_value(project) else {
        return false;
    };
    left == right
}

fn precomp_extra_issues(project: &Project) -> Vec<Value> {
    let mut issues = Vec::new();
    let mut reachable: BTreeSet<PrecompId> = BTreeSet::new();
    let mut queue: Vec<PrecompId> = Vec::new();
    for id in project.scene.preorder() {
        if let Some(node) = project.scene.node(&id) {
            if let NodeKind::Precomp { precomp, .. } = &node.kind {
                if reachable.insert(precomp.clone()) {
                    queue.push(precomp.clone());
                }
            }
        }
    }
    while let Some(precomp_id) = queue.pop() {
        let Some(definition) = project.scene.precomp(&precomp_id) else {
            continue;
        };
        for node in definition.nodes() {
            if let NodeKind::Precomp { precomp, .. } = &node.kind {
                if reachable.insert(precomp.clone()) {
                    queue.push(precomp.clone());
                }
            }
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        if definition.node_count() == 0 {
            issues.push(issue(
                "empty_precomp",
                "info",
                format!("precomp `{precomp_id}` has no nodes"),
                &[("precomp", json!(precomp_id.to_string()))],
                false,
            ));
        }
        if !reachable.contains(precomp_id) {
            issues.push(issue(
                "unused_precomp",
                "warning",
                format!("precomp `{precomp_id}` is not referenced by any scene node"),
                &[("precomp", json!(precomp_id.to_string()))],
                false,
            ));
        }
    }
    issues
}

fn timeline_extra_issues(project: &Project, timeline: &Timeline) -> Vec<Value> {
    let mut issues = Vec::new();
    if timeline.tracks.is_empty() {
        issues.push(issue(
            "timeline_empty",
            "warning",
            "timeline exists but has no tracks",
            &[],
            false,
        ));
    }
    for track in &timeline.tracks {
        if track.clips.is_empty() {
            issues.push(issue(
                "timeline_track_empty",
                "info",
                format!("timeline track `{}` has no clips", track.id),
                &[("track", json!(track.id.to_string()))],
                false,
            ));
        }
        for clip in &track.clips {
            let Some(asset) = &clip.asset else {
                continue;
            };
            let Some(relative) = project.assets.get(asset) else {
                continue;
            };
            let kind = asset_kind(relative);
            if kind == "unsupported" {
                continue;
            }
            let is_audio_asset = kind.starts_with("audio");
            let is_visual_asset = kind.starts_with("image") || kind.starts_with("video") || kind == "mesh";
            let mismatch = match clip.kind {
                ninocut_anim::ClipKind::Audio => is_visual_asset && !kind.starts_with("video"),
                ninocut_anim::ClipKind::Image | ninocut_anim::ClipKind::Video => is_audio_asset,
                _ => false,
            };
            if mismatch {
                issues.push(issue(
                    "timeline_clip_asset_kind_mismatch",
                    "warning",
                    format!(
                        "timeline clip `{}` on track `{}` has kind `{}` but asset `{asset}` resolves to `{kind}`",
                        clip.id,
                        track.id,
                        clip_kind_label(clip.kind)
                    ),
                    &[
                        ("track", json!(track.id.to_string())),
                        ("clip", json!(clip.id.to_string())),
                        ("asset", json!(asset.to_string())),
                        ("asset_kind", json!(kind)),
                    ],
                    false,
                ));
            }
        }
    }
    if timeline.duration.numerator <= 0 {
        issues.push(issue(
            "timeline_zero_duration",
            "warning",
            "timeline duration is zero",
            &[],
            false,
        ));
    }
    if timeline.frame_rate != project.fps {
        issues.push(issue(
            "timeline_frame_rate_mismatch",
            "info",
            format!(
                "timeline frame rate {}/{} differs from project frame rate {}/{}",
                timeline.frame_rate.numerator,
                timeline.frame_rate.denominator,
                project.fps.numerator,
                project.fps.denominator
            ),
            &[],
            false,
        ));
    }
    issues
}

fn canonical_compare_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn session_issues(project_file: &Path, session_id: Option<&str>) -> Vec<Value> {
    let Ok(record) = crate::active_session(session_id) else {
        return Vec::new();
    };
    let mut issues = Vec::new();
    let target = canonical_compare_path(project_file);
    if let Some(open) = &record.project {
        let open_norm = canonical_compare_path(open);
        match &record.project_file {
            Some(project_file_state)
                if canonical_compare_path(project_file_state) != open_norm =>
            {
                issues.push(issue(
                    "session_project_file_mismatch",
                    "warning",
                    format!(
                        "session `{}` records open project `{}` but project_file `{}`",
                        record.id,
                        open.display(),
                        project_file_state.display()
                    ),
                    &[
                        ("session", json!(&record.id)),
                        ("path", json!(open.display().to_string())),
                    ],
                    false,
                ));
            }
            None => {
                issues.push(issue(
                    "session_project_file_mismatch",
                    "warning",
                    format!(
                        "session `{}` records open project `{}` without a project_file entry",
                        record.id,
                        open.display()
                    ),
                    &[
                        ("session", json!(&record.id)),
                        ("path", json!(open.display().to_string())),
                    ],
                    false,
                ));
            }
            _ => {}
        }
        if open_norm != target {
            issues.push(issue(
                "session_open_project_differs",
                "info",
                format!(
                    "session `{}` has open project `{}` while diagnosing `{}`",
                    record.id,
                    open.display(),
                    project_file.display()
                ),
                &[
                    ("session", json!(&record.id)),
                    ("path", json!(project_file.display().to_string())),
                ],
                false,
            ));
        }
        if !open.is_file() {
            issues.push(issue(
                "session_project_missing",
                "warning",
                format!(
                    "session `{}` open project file does not exist: {}",
                    record.id,
                    open.display()
                ),
                &[
                    ("session", json!(&record.id)),
                    ("path", json!(open.display().to_string())),
                ],
                false,
            ));
        }
    }
    issues
}

fn issue_sort_key(issue: &Value) -> (u8, String, String, String) {
    let severity_rank = match issue.get("severity").and_then(Value::as_str) {
        Some("error") => 0u8,
        Some("warning") => 1u8,
        _ => 2u8,
    };
    let code = issue.get("code").and_then(Value::as_str).unwrap_or("").to_owned();
    let mut targets = Vec::new();
    for key in [
        "asset",
        "node",
        "precomp",
        "plugin",
        "font",
        "track",
        "clip",
        "path",
        "session",
        "schema",
        "parent",
        "layer",
        "second_clip",
        "asset_kind",
        "field",
    ] {
        if let Some(value) = issue.get(key).and_then(Value::as_str) {
            targets.push(format!("{key}={value}"));
        }
    }
    let message = issue.get("message").and_then(Value::as_str).unwrap_or("").to_owned();
    (severity_rank, code, targets.join("\u{1f}"), message)
}

fn sort_and_dedupe_issues(mut issues: Vec<Value>) -> Vec<Value> {
    issues.sort_by_key(issue_sort_key);
    let mut deduped = Vec::with_capacity(issues.len());
    let mut previous: Option<(u8, String, String, String)> = None;
    for issue in issues {
        let key = issue_sort_key(&issue);
        if previous.as_ref() != Some(&key) {
            previous = Some(key);
            deduped.push(issue);
        }
    }
    deduped
}

fn memory_advisory_issues(
    project: &Project,
    state: &MemoryFile,
    memory: &AgentMemory,
) -> Vec<Value> {
    let mut issues = Vec::new();
    let memory_path = state.path().display().to_string();
    if let Some(resolution) = &memory.resolution {
        let project_width = project.scene.width();
        let project_height = project.scene.height();
        if project_width != resolution.width as f32 || project_height != resolution.height as f32 {
            issues.push(issue(
                "memory_resolution_mismatch",
                "info",
                format!(
                    "project memory resolution {}x{} differs from project dimensions {}x{}",
                    resolution.width, resolution.height, project_width, project_height
                ),
                &[
                    ("path", json!(&memory_path)),
                    ("field", json!("resolution")),
                ],
                false,
            ));
        }
    }
    if let Some(fps) = memory.fps {
        if fps != project.fps {
            issues.push(issue(
                "memory_fps_mismatch",
                "info",
                format!(
                    "project memory fps {}/{} differs from project frame rate {}/{}",
                    fps.numerator,
                    fps.denominator,
                    project.fps.numerator,
                    project.fps.denominator
                ),
                &[("path", json!(&memory_path)), ("field", json!("fps"))],
                false,
            ));
        }
    }
    if !memory.preferred_plugins.is_empty() {
        let root = crate::plugin_root();
        let plugins_dir = root.join("plugins");
        let mut installed: Option<BTreeMap<String, Option<bool>>> = None;
        let mut scan_error: Option<String> = None;
        if plugins_dir.is_dir() {
            match PluginRegistry::new(root.clone()) {
                Ok(registry) => {
                    let mut map = BTreeMap::new();
                    for plugin in &memory.preferred_plugins {
                        match registry.get(plugin) {
                            Ok(found) => {
                                map.insert(plugin.clone(), Some(found.record.enabled));
                            }
                            Err(PluginError::NotFound(_)) => {
                                map.insert(plugin.clone(), None);
                            }
                            Err(error) => {
                                scan_error = Some(error.to_string());
                                break;
                            }
                        }
                    }
                    if scan_error.is_none() {
                        installed = Some(map);
                    }
                }
                Err(error) => scan_error = Some(error.to_string()),
            }
        } else {
            installed = Some(BTreeMap::new());
        }
        if let Some(error) = scan_error {
            issues.push(issue(
                "memory_plugin_registry_error",
                "warning",
                format!(
                    "plugin registry {} could not be scanned while checking project memory preferred plugins: {error}",
                    root.display()
                ),
                &[
                    ("path", json!(root.display().to_string())),
                    ("field", json!("preferred_plugins")),
                ],
                false,
            ));
        } else if let Some(installed) = installed {
            for plugin in &memory.preferred_plugins {
                match installed.get(plugin) {
                    None | Some(None) => issues.push(issue(
                        "memory_plugin_missing",
                        "warning",
                        format!(
                            "preferred plugin `{plugin}` from project memory is not installed"
                        ),
                        &[
                            ("plugin", json!(plugin)),
                            ("path", json!(&memory_path)),
                            ("field", json!("preferred_plugins")),
                        ],
                        false,
                    )),
                    Some(Some(false)) => issues.push(issue(
                        "memory_plugin_disabled",
                        "info",
                        format!(
                            "preferred plugin `{plugin}` from project memory is installed but disabled"
                        ),
                        &[
                            ("plugin", json!(plugin)),
                            ("path", json!(&memory_path)),
                            ("field", json!("preferred_plugins")),
                        ],
                        false,
                    )),
                    Some(Some(true)) => {}
                }
            }
        }
    }
    issues
}

struct Analysis {
    name: String,
    raw: String,
    project: Project,
    issues: Vec<Value>,
    safe_fixes: Vec<Value>,
    validation_ok: bool,
    validation_error: Option<ErrorInfo>,
    scene_hash: Option<String>,
    project_sha256: String,
    file_size_bytes: u64,
}

fn parse_project_document(raw: &str) -> Result<Project, ErrorInfo> {
    match serde_json::from_str::<Project>(raw) {
        Ok(project) => {
            if project.schema != ninocut_engine::PROJECT_SCHEMA {
                return Err(invalid_argument(format!(
                    "unsupported project schema `{}`; expected `{}`",
                    project.schema,
                    ninocut_engine::PROJECT_SCHEMA
                )));
            }
            Ok(project)
        }
        Err(project_error) => {
            let value: Value = serde_json::from_str(raw)
                .map_err(|error| invalid_argument(format!("invalid project JSON: {error}")))?;
            let schema = value.get("schema").and_then(Value::as_str).unwrap_or_default();
            if schema != ninocut_engine::PROJECT_SCHEMA {
                return Err(invalid_argument(format!(
                    "unsupported project schema `{schema}`; expected `{}`",
                    ninocut_engine::PROJECT_SCHEMA
                )));
            }
            Err(invalid_argument(format!(
                "invalid project JSON: {project_error}"
            )))
        }
    }
}

fn analyze_project(project_file: &Path, session_id: Option<&str>) -> Result<Analysis, ErrorInfo> {
    let raw = read_project_json_string(project_file)?;
    let project = parse_project_document(&raw)?;
    analyze_parsed_project(project_file, session_id, raw, project, false, None)
}

fn analyze_parsed_project(
    project_file: &Path,
    session_id: Option<&str>,
    raw: String,
    project: Project,
    prevalidated: bool,
    precomputed_canonical_pretty: Option<String>,
) -> Result<Analysis, ErrorInfo> {
    let static_diags = shared_static_diagnostics(&project, project_file);
    let mut issues: Vec<Value> = Vec::new();
    let mut validation_ok = true;
    let mut timeline_valid = true;
    let mut validation_error: Option<ErrorInfo> = None;
    if !prevalidated {
        if let Err(error) = project.validate() {
            validation_ok = false;
            match &error {
                EngineError::Scene(scene_error) => {
                    issues.push(scene_error_issue(scene_error));
                }
                EngineError::Anim(anim_error) => {
                    issues.push(anim_error_issue(anim_error, project.timeline.as_ref()));
                }
                EngineError::Invalid(message) => {
                    if message.starts_with("invalid project timeline:") {
                        // Mapped below with the typed timeline validation error.
                    } else if message.contains("html_states") {
                        let node = extract_backtick_value(message);
                        let targets: Vec<(&str, Value)> = node
                            .map(|node| vec![("node", json!(node))])
                            .unwrap_or_default();
                        issues.push(issue(
                            "invalid_html_states",
                            "error",
                            message.clone(),
                            &targets,
                            false,
                        ));
                    } else if message.starts_with("asset ") {
                        let has_static_path_issue = static_diags.iter().any(|entry| {
                            entry.get("code").and_then(Value::as_str) == Some("invalid_asset_path")
                        });
                        if !has_static_path_issue {
                            issues.push(issue(
                                "invalid_asset_path",
                                "error",
                                message.clone(),
                                &[],
                                false,
                            ));
                        }
                    } else if message == "project name must not be empty" {
                        issues.push(issue(
                            "invalid_project_name",
                            "error",
                            message.clone(),
                            &[],
                            false,
                        ));
                    } else if message == "project frame rate must be positive" {
                        issues.push(issue(
                            "invalid_project_fps",
                            "error",
                            message.clone(),
                            &[],
                            false,
                        ));
                    } else {
                        issues.push(issue(
                            "invalid_project",
                            "error",
                            message.clone(),
                            &[],
                            false,
                        ));
                    }
                }
                other => {
                    issues.push(issue(
                        "invalid_project",
                        "error",
                        other.to_string(),
                        &[],
                        false,
                    ));
                }
            }
            validation_error = Some(engine_error(error));
            if let Some(timeline) = project.timeline.as_ref() {
                if let Err(error) = timeline.validate() {
                    timeline_valid = false;
                    issues.push(anim_error_issue(&error, Some(timeline)));
                }
            }
        }
    }

    let mut normalize_candidates: BTreeMap<String, (String, String)> = BTreeMap::new();
    if validation_ok {
        for (asset, relative) in &project.assets {
            if let Some(normalized) = normalize_asset_relative_path(relative) {
                if normalized.as_str() != relative.as_str() {
                    normalize_candidates.insert(asset.to_string(), (relative.clone(), normalized));
                }
            }
        }
    }
    let mut safe_fixable_assets: BTreeSet<String> = BTreeSet::new();
    for entry in &static_diags {
        if entry.get("code").and_then(Value::as_str) == Some("invalid_asset_path") {
            if let Some(asset) = entry.get("asset").and_then(Value::as_str) {
                if normalize_candidates.contains_key(asset) {
                    safe_fixable_assets.insert(asset.to_owned());
                }
            }
        }
    }
    let mut safe_fixes: Vec<Value> = Vec::new();
    for asset in &safe_fixable_assets {
        if let Some((from, to)) = normalize_candidates.get(asset) {
            safe_fixes.push(json!({
                "code": "normalize_asset_path",
                "asset": asset,
                "from": from,
                "to": to,
                "output_preserving": true,
                "message": format!("normalize asset `{asset}` relative path `{from}` to `{to}`"),
            }));
        }
    }
    let canonical_with_newline = match precomputed_canonical_pretty {
        Some(mut pretty) => {
            pretty.push('\n');
            pretty
        }
        None => {
            let mut pretty = project.to_json_pretty().map_err(engine_error)?;
            pretty.push('\n');
            pretty
        }
    };
    let canonical_fix_available = validation_ok
        && raw != canonical_with_newline
        && semantic_json_equal_to_project(&raw, &project);
    if canonical_fix_available {
        safe_fixes.push(json!({
            "code": "canonicalize_project_json",
            "output_preserving": true,
            "message": "rewrite project JSON in canonical formatting without semantic changes",
        }));
    }
    safe_fixes.sort_by(|left, right| {
        let left_code = left.get("code").and_then(Value::as_str).unwrap_or("");
        let right_code = right.get("code").and_then(Value::as_str).unwrap_or("");
        left_code
            .cmp(right_code)
            .then_with(|| {
                left.get("asset")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(right.get("asset").and_then(Value::as_str).unwrap_or(""))
            })
    });

    if canonical_fix_available {
        issues.push(issue(
            "project_json_not_canonical",
            "info",
            "project JSON is not in canonical formatting; --apply-safe rewrites formatting without changing project data",
            &[],
            true,
        ));
    }
    for entry in &static_diags {
        issues.push(issue_from_diagnostic(entry, &safe_fixable_assets));
    }
    let memory_state = memory::load_for_project(project_file);
    let memory_path = memory_state.path().display().to_string();
    for entry in memory_state.issues() {
        let mut targets: Vec<(&str, Value)> = vec![("path", json!(&memory_path))];
        if let Some(field) = &entry.field {
            targets.push(("field", json!(field)));
        }
        issues.push(issue(
            entry.code,
            entry.severity,
            entry.message.clone(),
            &targets,
            false,
        ));
    }
    if let Some(memory) = memory_state.memory() {
        issues.extend(memory_advisory_issues(&project, &memory_state, memory));
    }
    let template_state = template::load_template_state(project_file, &project);
    let template_path = template_state.path().display().to_string();
    for entry in template_state.issues() {
        let mut targets: Vec<(&str, Value)> = vec![("path", json!(&template_path))];
        if let Some(field) = &entry.field {
            targets.push(("field", json!(field)));
        }
        if let Some(slot) = &entry.slot {
            targets.push(("slot", json!(slot)));
        }
        if let Some(node) = &entry.node {
            targets.push(("node", json!(node)));
        }
        if let Some(property) = &entry.property {
            targets.push(("property", json!(property)));
        }
        issues.push(issue(
            entry.code,
            entry.severity,
            entry.message.clone(),
            &targets,
            false,
        ));
    }
    if validation_ok {
        issues.extend(precomp_extra_issues(&project));
    }
    if timeline_valid {
        if let Some(timeline) = project.timeline.as_ref() {
            issues.extend(timeline_extra_issues(&project, timeline));
        }
    }
    issues.extend(session_issues(project_file, session_id));
    let issues = sort_and_dedupe_issues(issues);

    let scene_hash = if validation_ok {
        serde_json::to_vec(&project.scene)
            .ok()
            .map(|bytes| ContentHash::of(&bytes).to_hex())
    } else {
        project.scene.content_hash_hex().ok()
    };
    let file_size_bytes = std::fs::metadata(project_file)
        .map(|metadata| metadata.len())
        .unwrap_or(raw.len() as u64);
    let project_sha256 = sha256_hex(raw.as_bytes());
    Ok(Analysis {
        name: project.name.clone(),
        project_sha256,
        raw,
        project,
        issues,
        safe_fixes,
        validation_ok,
        validation_error,
        scene_hash,
        file_size_bytes,
    })
}
fn restore_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::session::write_atomic_exact(path, bytes)
}

fn stale_revision_error(expected: &str, actual: &str, message: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidState,
        format!("stale_revision: {message}: expected {expected}, actual {actual}"),
    )
    .with_context("kind", "stale_revision")
    .with_context("expected", expected)
    .with_context("actual", actual)
}

fn verify_project_revision(project_file: &Path, analysis: &Analysis) -> Result<(), ErrorInfo> {
    let actual = match read_project_json_bytes(project_file) {
        Ok(bytes) => sha256_hex(&bytes),
        Err(error) => {
            if !project_file.exists() {
                return Err(stale_revision_error(
                    &analysis.project_sha256,
                    "missing",
                    "project file disappeared after doctor analysis",
                ));
            }
            if error.code == ErrorCode::InvalidArgument {
                return Err(stale_revision_error(
                    &analysis.project_sha256,
                    "unreadable_or_oversized",
                    "project file changed after doctor analysis",
                ));
            }
            return Err(error);
        }
    };
    if actual != analysis.project_sha256 {
        return Err(stale_revision_error(
            &analysis.project_sha256,
            &actual,
            "project changed after doctor analysis",
        ));
    }
    Ok(())
}

enum RollbackResult {
    NothingToDo,
    Restored { notify_error: Option<ErrorInfo> },
    Skipped(String),
    RestoreFailed(std::io::Error),
}

fn rollback_if_written(
    project_file: &Path,
    session_id: Option<&str>,
    original_bytes: &[u8],
    written_bytes: &[u8],
) -> RollbackResult {
    let current = match read_project_json_bytes(project_file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return RollbackResult::Skipped(format!(
                "current project bytes could not be read safely: {}",
                error.message
            ))
        }
    };
    if current == original_bytes {
        return RollbackResult::NothingToDo;
    }
    if current != written_bytes {
        return RollbackResult::Skipped(format!(
            "project file was modified externally after save (current sha256 {}, written sha256 {}); external changes preserved",
            sha256_hex(&current),
            sha256_hex(written_bytes)
        ));
    }
    if let Err(error) = restore_file_atomic(project_file, original_bytes) {
        return RollbackResult::RestoreFailed(error);
    }
    let notify_error = session_id.and_then(|id| crate::session::notify_project_changed(id).err());
    RollbackResult::Restored { notify_error }
}

fn save_failure_with_rollback(mut cause: ErrorInfo, outcome: RollbackResult) -> ErrorInfo {
    let detail = match outcome {
        RollbackResult::NothingToDo => return cause,
        RollbackResult::Restored { notify_error: None } => {
            "rollback restored the original project bytes".to_owned()
        }
        RollbackResult::Restored {
            notify_error: Some(notify),
        } => format!(
            "rollback restored the original project bytes, but rollback watcher notification failed: {}",
            notify.message
        ),
        RollbackResult::Skipped(reason) => {
            format!("rollback was not applied: {reason}")
        }
        RollbackResult::RestoreFailed(restore) => {
            format!("additionally failed to restore original project file: {restore}")
        }
    };
    cause.message = format!("{}; {detail}", cause.message);
    cause
}

fn verification_failure(
    project_file: &Path,
    session_id: Option<&str>,
    original_bytes: &[u8],
    written_bytes: &[u8],
    reason: String,
) -> ErrorInfo {
    match rollback_if_written(project_file, session_id, original_bytes, written_bytes) {
        RollbackResult::NothingToDo => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); project file currently matches the original bytes"
            ),
        ),
        RollbackResult::Restored { notify_error: None } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the original project was restored"
            ),
        ),
        RollbackResult::Restored {
            notify_error: Some(notify),
        } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the original project was restored, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        RollbackResult::Skipped(skip_reason) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); rollback was not applied: {skip_reason}"
            ),
        ),
        RollbackResult::RestoreFailed(restore) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); additionally failed to restore original project file: {restore}"
            ),
        ),
    }
}

fn apply_safe_fixes(
    project_file: &Path,
    analysis: &Analysis,
    session_id: Option<&str>,
) -> Result<Option<(Analysis, Vec<Value>)>, ErrorInfo> {
    let original_raw = analysis.raw.clone();
    let mut updated = analysis.project.clone();
    let mut applied: Vec<Value> = Vec::new();
    for fix in &analysis.safe_fixes {
        match fix.get("code").and_then(Value::as_str) {
            Some("normalize_asset_path") => {
                let asset = fix.get("asset").and_then(Value::as_str).unwrap_or_default();
                let to = fix.get("to").and_then(Value::as_str).unwrap_or_default();
                let key = updated
                    .assets
                    .keys()
                    .find(|id| id.as_str() == asset)
                    .cloned();
                if let Some(key) = key {
                    let differs = updated
                        .assets
                        .get(&key)
                        .is_some_and(|current| current.as_str() != to);
                    if differs {
                        updated.assets.insert(key, to.to_owned());
                        applied.push(fix.clone());
                    }
                }
            }
            Some("canonicalize_project_json") => {
                applied.push(fix.clone());
            }
            _ => {}
        }
    }
    if applied.is_empty() {
        return Ok(None);
    }
    if let Err(error) = updated.validate() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "project doctor safe fixes failed validation; no changes were written: {error}"
            ),
        ));
    }
    let expected_pretty = updated.to_json_pretty().map_err(engine_error)?;
    let expected_written = format!("{expected_pretty}\n");
    verify_project_revision(project_file, analysis)?;
    if let Err(error) = save_project_prepared(project_file, &expected_pretty, session_id) {
        let outcome = rollback_if_written(
            project_file,
            session_id,
            original_raw.as_bytes(),
            expected_written.as_bytes(),
        );
        return Err(save_failure_with_rollback(error, outcome));
    }
    let expected_sha = sha256_hex(expected_written.as_bytes());
    let saved_bytes = match read_project_json_bytes(project_file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(verification_failure(
                project_file,
                session_id,
                original_raw.as_bytes(),
                expected_written.as_bytes(),
                format!("read saved project failed: {}", error.message),
            ))
        }
    };
    if saved_bytes != expected_written.as_bytes() {
        let actual = sha256_hex(&saved_bytes);
        return Err(verification_failure(
            project_file,
            session_id,
            original_raw.as_bytes(),
            expected_written.as_bytes(),
            format!(
                "saved bytes do not match expected canonical output (expected {expected_sha}, actual {actual})"
            ),
        ));
    }
    match analyze_parsed_project(
        project_file,
        session_id,
        expected_written.clone(),
        updated,
        true,
        Some(expected_pretty),
    ) {
        Ok(final_analysis) => {
            if final_analysis.project_sha256 != expected_sha {
                let actual = final_analysis.project_sha256.clone();
                return Err(verification_failure(
                    project_file,
                    session_id,
                    original_raw.as_bytes(),
                    expected_written.as_bytes(),
                    format!(
                        "post-save analysis saw different bytes (expected {expected_sha}, actual {actual})"
                    ),
                ));
            }
            Ok(Some((final_analysis, applied)))
        }
        Err(error) => Err(verification_failure(
            project_file,
            session_id,
            original_raw.as_bytes(),
            expected_written.as_bytes(),
            format!("re-analysis failed: {}", error.message),
        )),
    }
}

fn count_severity(issues: &[Value], severity: &str) -> usize {
    issues
        .iter()
        .filter(|issue| issue.get("severity").and_then(Value::as_str) == Some(severity))
        .count()
}

fn report_payload(
    project_file: &Path,
    session_id: Option<&str>,
    analysis: &Analysis,
    apply_safe_requested: bool,
    applied_fixes: &[Value],
    changed: bool,
) -> Value {
    let total = analysis.issues.len();
    let errors = count_severity(&analysis.issues, "error");
    let warnings = count_severity(&analysis.issues, "warning");
    let infos = count_severity(&analysis.issues, "info");
    let returned = total.min(MAX_DOCTOR_LIST_ITEMS);
    let issues_truncated = total > MAX_DOCTOR_LIST_ITEMS;
    let issues_shown: Vec<Value> = analysis
        .issues
        .iter()
        .take(MAX_DOCTOR_LIST_ITEMS)
        .cloned()
        .collect();
    let safe_fixes_available = analysis.safe_fixes.len();
    let safe_fixes_truncated = safe_fixes_available > MAX_DOCTOR_LIST_ITEMS;
    let safe_fixes_shown: Vec<Value> = analysis
        .safe_fixes
        .iter()
        .take(MAX_DOCTOR_LIST_ITEMS)
        .cloned()
        .collect();
    let safe_fixes_applied = applied_fixes.len();
    let applied_fixes_truncated = safe_fixes_applied > MAX_DOCTOR_LIST_ITEMS;
    let applied_shown: Vec<Value> = applied_fixes
        .iter()
        .take(MAX_DOCTOR_LIST_ITEMS)
        .cloned()
        .collect();
    let mut payload = project_payload(project_file, session_id);
    payload["schema"] = json!(PROJECT_DOCTOR_SCHEMA);
    payload["name"] = json!(&analysis.name);
    payload["mode"] = json!(if apply_safe_requested { "apply_safe" } else { "read_only" });
    payload["summary"] = json!({
        "errors": errors,
        "warnings": warnings,
        "infos": infos,
        "total": total,
        "returned": returned,
        "truncated": issues_truncated,
        "safe_fixes_available": safe_fixes_available,
        "safe_fixes_applied": safe_fixes_applied,
        "changed": changed,
    });
    payload["issues"] = json!(issues_shown);
    payload["safe_fixes"] = json!(safe_fixes_shown);
    payload["applied_fixes"] = json!(applied_shown);
    payload["state"] = json!({
        "scene_hash": &analysis.scene_hash,
        "project_sha256": &analysis.project_sha256,
        "file_size_bytes": analysis.file_size_bytes,
        "changed": changed,
    });
    payload["limits"] = json!({
        "max_list_items": MAX_DOCTOR_LIST_ITEMS,
        "max_project_json_bytes": MAX_PROJECT_JSON_BYTES,
        "max_memory_json_bytes": memory::MAX_AGENT_MEMORY_BYTES,
        "max_template_json_bytes": template::MAX_TEMPLATE_JSON_BYTES,
        "template_checked": "Project template .ninocut/template.json schema, bindings, types, locks, and defaults validation (read-only; never modified by --apply-safe).",
        "memory_checked": "Project memory .ninocut/agent.json validation, preferred plugin availability/disabled state (installed registry), and resolution/fps mismatch info; advisory only, never enforced at render and never modified by --apply-safe.",
        "issues_truncated": issues_truncated,
        "safe_fixes_truncated": safe_fixes_truncated,
        "applied_fixes_truncated": applied_fixes_truncated,
        "scope": "static_project_diagnostics_only",
        "not_checked": [
            "render_time_warnings_and_gpu_cpu_fallback",
            "inspect_frame_visual_quality_overlap_and_text_overflow",
            "video_audio_media_decode_and_codec_validation",
            "image_model_pixel_or_geometry_validation_beyond_static_decode",
            "font_glyph_coverage_fallback_layout_and_text_measure",
            "html_css_compile_warnings_and_dom_element_state_references",
            "plugin_wasm_execution_and_runtime_fuel_behavior",
            "unused_installed_plugins_and_global_environment_hygiene",
            "git_or_backup_history_and_concurrent_process_locking"
        ],
        "safe_fix_scope": "Only canonical project JSON formatting with identical semantic JSON and normalization of safe relative asset paths (./ or repeated /) to the same project-relative file are applied by --apply-safe. Unused assets/precomps, missing media/fonts/plugins, and all content or behavior changes are suggestion-only and never automatic.",
        "note": "Static doctor only; not a render or inspect replacement. Lists are truncated to max_list_items with summary counts computed over all issues.",
    });
    payload
}

fn print_human(payload: &Value) {
    println!(
        "project doctor for `{}` at {}",
        payload["name"].as_str().unwrap_or("?"),
        payload["project"].as_str().unwrap_or("?")
    );
    let summary = &payload["summary"];
    println!(
        "  mode={} errors={} warnings={} infos={} total={} safe_fixes_available={} safe_fixes_applied={} changed={}",
        payload["mode"].as_str().unwrap_or("?"),
        summary["errors"],
        summary["warnings"],
        summary["infos"],
        summary["total"],
        summary["safe_fixes_available"],
        summary["safe_fixes_applied"],
        summary["changed"]
    );
    if let Some(issues) = payload["issues"].as_array() {
        for entry in issues {
            let mut target = String::new();
            for key in ["asset", "node", "precomp", "plugin", "font", "track", "clip", "path", "session", "field"] {
                if let Some(value) = entry.get(key).and_then(Value::as_str) {
                    if !target.is_empty() {
                        target.push(' ');
                    }
                    target.push_str(&format!("{key}={value}"));
                }
            }
            let target = if target.is_empty() { String::new() } else { format!(" ({target})") };
            println!(
                "  [{}] {}{}: {} -> {}",
                entry["severity"].as_str().unwrap_or("?"),
                entry["code"].as_str().unwrap_or("?"),
                target,
                entry["message"].as_str().unwrap_or(""),
                entry["suggested_action"].as_str().unwrap_or("")
            );
        }
        if summary["truncated"].as_bool() == Some(true) {
            println!(
                "  ... {} issue(s) omitted",
                summary["total"].as_u64().unwrap_or(0) - summary["returned"].as_u64().unwrap_or(0)
            );
        }
    }
    if let Some(applied) = payload["applied_fixes"].as_array() {
        if !applied.is_empty() {
            println!("  applied safe fixes:");
            for fix in applied {
                println!(
                    "    {}: {}",
                    fix["code"].as_str().unwrap_or("?"),
                    fix["message"].as_str().unwrap_or("")
                );
            }
        }
    }
}

pub fn doctor(
    apply_safe: bool,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let analysis = analyze_project(&project_file, session_id)?;
    if apply_safe && !analysis.validation_ok {
        if let Some(error) = &analysis.validation_error {
            return Err(error.clone());
        }
    }
    let mut applied_fixes: Vec<Value> = Vec::new();
    let mut changed = false;
    let mut final_analysis: Option<Analysis> = None;
    if apply_safe && analysis.validation_ok && !analysis.safe_fixes.is_empty() {
        if let Some((updated_analysis, applied)) =
            apply_safe_fixes(&project_file, &analysis, session_id)?
        {
            applied_fixes = applied;
            changed = true;
            final_analysis = Some(updated_analysis);
        }
    }
    let report_analysis = final_analysis.as_ref().unwrap_or(&analysis);
    let payload = report_payload(
        &project_file,
        session_id,
        report_analysis,
        apply_safe,
        &applied_fixes,
        changed,
    );
    if output.is_json() {
        output.success("project.doctor", &payload)
    } else {
        print_human(&payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-doctor-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn stale_revision_is_rejected_before_saving_safe_fixes() {
        let root = temp_dir("stale");
        let project_file = root.join("project.json");
        let project = Project::new("Doctor", 64.0, 64.0).unwrap();
        let compact = serde_json::to_string(&project).unwrap();
        assert!(!compact.ends_with('\n'));
        std::fs::write(&project_file, &compact).unwrap();
        let analysis = analyze_project(&project_file, None).unwrap();
        assert!(!analysis.safe_fixes.is_empty());
        let external = serde_json::to_string_pretty(&project).unwrap();
        std::fs::write(&project_file, &external).unwrap();
        let error = match apply_safe_fixes(&project_file, &analysis, None) {
            Err(error) => error,
            Ok(_) => panic!("expected stale_revision error"),
        };
        assert_eq!(error.code, ErrorCode::InvalidState);
        assert_eq!(
            error.context.as_ref().and_then(|context| context.get("kind")).map(String::as_str),
            Some("stale_revision")
        );
        assert_eq!(
            error.context.as_ref().and_then(|context| context.get("expected")).map(String::as_str),
            Some(analysis.project_sha256.as_str())
        );
        assert_eq!(std::fs::read_to_string(&project_file).unwrap(), external);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_restores_exact_bytes_and_preserves_external_edits() {
        let root = temp_dir("rollback");
        let project_file = root.join("project.json");
        let original = b"{\"a\":1}";
        let written = b"{\"a\":2}\n";
        std::fs::write(&project_file, original).unwrap();
        restore_file_atomic(&project_file, written).unwrap();
        assert_eq!(std::fs::read(&project_file).unwrap(), written);
        let outcome = rollback_if_written(&project_file, None, original, written);
        assert!(matches!(
            outcome,
            RollbackResult::Restored { notify_error: None }
        ));
        assert_eq!(std::fs::read(&project_file).unwrap(), original);

        std::fs::write(&project_file, written).unwrap();
        let external = b"external concurrent edit";
        std::fs::write(&project_file, external).unwrap();
        let outcome = rollback_if_written(&project_file, None, original, written);
        assert!(matches!(outcome, RollbackResult::Skipped(_)));
        assert_eq!(std::fs::read(&project_file).unwrap(), external);

        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != "project.json")
            .collect();
        assert!(leftovers.is_empty(), "temporary files left behind: {leftovers:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}
