//! Read-only project context snapshots for AI agents.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use ninocut_anim::{AnimationClip, TrackKind};
use ninocut_core::{AssetId, ErrorCode, ErrorInfo, NodeId, PrecompId, Time};
use ninocut_engine::{AssetMap, Project};
use ninocut_plugins::{InstalledPlugin, PluginRegistry};
use ninocut_scene::{Node, NodeKind, PrecompDefinition, Scene};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::editor::asset::asset_kind;
use crate::editor::common::{load_project, parse_node_id, scene_error, ProjectArg};
use crate::editor::project::{color_hex, diagnostic, static_project_diagnostics};
use crate::output::Output;

/// Schema identifier of the project context payload.
pub(crate) const PROJECT_CONTEXT_SCHEMA: &str = "ninocut.project.context/v1";

const MAX_CONTEXT_NODES: usize = 500;
const MAX_CONTEXT_PRECOMPS: usize = 100;
const MAX_CONTEXT_CHILDREN: usize = 500;
const MAX_CONTEXT_ASSETS: usize = 500;
const MAX_CONTEXT_FONTS: usize = 256;
const MAX_CONTEXT_ANIMATION_NODES: usize = 200;
const MAX_CONTEXT_CHANNELS_PER_CLIP: usize = 64;
const MAX_CONTEXT_TRACKS: usize = 100;
const MAX_CONTEXT_CLIPS_PER_TRACK: usize = 200;
const MAX_CONTEXT_MARKERS: usize = 500;
const MAX_CONTEXT_PLUGINS: usize = 256;
const MAX_CONTEXT_DIAGNOSTICS: usize = 500;
const MAX_CONTEXT_HASH_BYTES: u64 = 64 * 1024 * 1024;

fn serialize_error(context: &str, error: impl std::fmt::Display) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::Internal, format!("{context}: {error}"))
}

fn time_value(time: Time) -> Value {
    json!({
        "numerator": time.numerator,
        "denominator": time.denominator,
        "seconds": time.as_seconds(),
    })
}

fn compare_time(left: Time, right: Time) -> Ordering {
    (i128::from(left.numerator) * i128::from(right.denominator))
        .cmp(&(i128::from(right.numerator) * i128::from(left.denominator)))
}

fn limits_value() -> Value {
    json!({
        "max_nodes": MAX_CONTEXT_NODES,
        "max_precomps": MAX_CONTEXT_PRECOMPS,
        "max_node_children": MAX_CONTEXT_CHILDREN,
        "max_assets": MAX_CONTEXT_ASSETS,
        "max_font_families": MAX_CONTEXT_FONTS,
        "max_animation_nodes": MAX_CONTEXT_ANIMATION_NODES,
        "max_channels_per_clip": MAX_CONTEXT_CHANNELS_PER_CLIP,
        "max_timeline_tracks": MAX_CONTEXT_TRACKS,
        "max_clips_per_track": MAX_CONTEXT_CLIPS_PER_TRACK,
        "max_markers": MAX_CONTEXT_MARKERS,
        "max_plugins": MAX_CONTEXT_PLUGINS,
        "max_diagnostics": MAX_CONTEXT_DIAGNOSTICS,
        "max_asset_hash_bytes": MAX_CONTEXT_HASH_BYTES,
        "note": "Static read-only context. Lists are truncated at these limits with truncated flags; asset SHA-256 hashes are skipped above max_asset_hash_bytes; media dimensions/durations and render-time warnings are not probed.",
    })
}

fn checkpoint_summary(project_file: &Path) -> (Value, Option<Value>) {
    let directory = project_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("checkpoints");
    if !directory.is_dir() {
        return (
            json!({
                "directory": directory.display().to_string(),
                "count": 0,
                "latest": Value::Null,
            }),
            None,
        );
    }
    match crate::list_checkpoints(&directory) {
        Ok(checkpoints) => {
            let count = checkpoints.len();
            let latest = checkpoints
                .first()
                .map(|entry| {
                    json!({
                        "id": &entry["id"],
                        "label": &entry["label"],
                        "scene_hash": &entry["scene_hash"],
                        "nodes": &entry["nodes"],
                    })
                })
                .unwrap_or(Value::Null);
            (
                json!({
                    "directory": directory.display().to_string(),
                    "count": count,
                    "latest": latest,
                }),
                None,
            )
        }
        Err(error) => {
            let message = error.message;
            (
                json!({
                    "directory": directory.display().to_string(),
                    "count": Value::Null,
                    "latest": Value::Null,
                    "error": message.clone(),
                }),
                Some(diagnostic(
                    "warning",
                    "checkpoint_scan_failed",
                    format!(
                        "checkpoint directory {} could not be scanned: {message}",
                        directory.display()
                    ),
                    &[("path", json!(directory.display().to_string()))],
                )),
            )
        }
    }
}

fn max_clip_end(max_end: &mut Option<Time>, clips: &[AnimationClip]) {
    for clip in clips {
        if let Ok(end) = clip.end() {
            if max_end.map_or(true, |current| compare_time(end, current) == Ordering::Greater) {
                *max_end = Some(end);
            }
        }
    }
}

fn project_duration(project: &Project) -> Value {
    if let Some(timeline) = &project.timeline {
        return json!({
            "frames": timeline.duration_frames(),
            "seconds": timeline.duration.as_seconds(),
            "time": {
                "numerator": timeline.duration.numerator,
                "denominator": timeline.duration.denominator,
            },
            "frame_rate": timeline.frame_rate,
            "source": "timeline",
        });
    }
    let mut extent: Option<Time> = None;
    for id in project.scene.preorder() {
        max_clip_end(&mut extent, project.scene.animations_for(&id));
    }
    for (_precomp_id, definition) in project.scene.precomps() {
        for id in definition.preorder() {
            max_clip_end(&mut extent, definition.animations_for(&id));
        }
    }
    match extent {
        Some(end) => json!({
            "frames": project.fps.frames_in(end),
            "seconds": end.as_seconds(),
            "time": {
                "numerator": end.numerator,
                "denominator": end.denominator,
            },
            "frame_rate": project.fps,
            "source": "animation",
        }),
        None => json!({
            "frames": 0,
            "seconds": 0.0,
            "time": { "numerator": 0, "denominator": 1 },
            "frame_rate": project.fps,
            "source": "none",
        }),
    }
}

fn effective_opacity(scene: &Scene, id: &NodeId) -> f32 {
    let mut value = 1.0f32;
    let mut current = Some(id.clone());
    let mut guard = 0usize;
    while let Some(candidate) = current {
        if guard > scene.node_count() {
            break;
        }
        guard += 1;
        let Some(node) = scene.node(&candidate) else {
            break;
        };
        value *= node.opacity;
        current = node.parent.clone();
    }
    value
}

fn ancestors(scene: &Scene, id: &NodeId) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = scene.node(id).and_then(|node| node.parent.clone());
    let mut guard = 0usize;
    while let Some(candidate) = current {
        if guard > scene.node_count() {
            break;
        }
        guard += 1;
        result.push(candidate.to_string());
        current = scene
            .node(&candidate)
            .and_then(|node| node.parent.clone());
    }
    result.reverse();
    result
}

fn node_overview(scene: &Scene, id: &NodeId) -> Result<Value, ErrorInfo> {
    let node = scene.node(id).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{id}` does not exist"),
        )
    })?;
    let local = scene.node_local_bounds(node);
    let world = scene.world_bounds(id).map_err(scene_error)?;
    let visible_world = scene.visible_world_bounds(id).map_err(scene_error)?;
    let effective_visible = scene.is_effectively_visible(id).map_err(scene_error)?;
    let mut value = json!({
        "id": id.to_string(),
        "kind": node.kind.kind_name(),
        "name": &node.name,
        "parent": node.parent.as_ref().map(ToString::to_string),
        "children_count": node.children.len(),
        "visible": node.visible,
        "opacity": node.opacity,
        "effective_visible": effective_visible,
        "effective_opacity": effective_opacity(scene, id),
        "animated": !scene.animations_for(id).is_empty(),
        "builtin_effects": node.effects.len(),
        "plugin_effects": node.plugin_effects.len(),
        "mask_count": node.masks.len(),
        "bounds": {
            "local": local,
            "world": world,
            "visible_world": visible_world,
        },
    });
    if node.adjustment {
        value["adjustment"] = json!(true);
    }
    if !node.tags.is_empty() {
        value["tags"] = json!(&node.tags);
    }
    if let Some(asset) = node.kind.asset() {
        value["asset"] = json!(asset.to_string());
    }
    if let NodeKind::Precomp { precomp, .. } = &node.kind {
        value["precomp"] = json!(precomp.to_string());
    }
    Ok(value)
}

fn scene_max_depth(scene: &Scene) -> usize {
    let mut max_depth = 0usize;
    let mut stack: Vec<(NodeId, usize)> = scene
        .roots()
        .iter()
        .cloned()
        .map(|id| (id, 1))
        .collect();
    let mut visited = 0usize;
    while let Some((id, depth)) = stack.pop() {
        if visited > scene.node_count() {
            break;
        }
        visited += 1;
        max_depth = max_depth.max(depth);
        if let Some(children) = scene.children(&id) {
            for child in children {
                stack.push((child.clone(), depth + 1));
            }
        }
    }
    max_depth
}

fn precomp_summary(scene: &Scene, id: &PrecompId, definition: &PrecompDefinition) -> Value {
    let mut instances = Vec::new();
    for node_id in scene.preorder() {
        if let Some(node) = scene.node(&node_id) {
            if matches!(&node.kind, NodeKind::Precomp { precomp, .. } if precomp == id) {
                instances.push(node_id.to_string());
            }
        }
    }
    let mut definition_refs = Vec::new();
    for (other, other_definition) in scene.precomps() {
        if other != id
            && other_definition.nodes.values().any(|node| {
                matches!(&node.kind, NodeKind::Precomp { precomp, .. } if precomp == id)
            })
        {
            definition_refs.push(other.to_string());
        }
    }
    let animated_nodes = definition
        .preorder()
        .iter()
        .filter(|node_id| !definition.animations_for(node_id).is_empty())
        .count();
    json!({
        "id": id.to_string(),
        "name": &definition.name,
        "width": definition.width,
        "height": definition.height,
        "background": definition.background,
        "background_hex": color_hex(definition.background),
        "node_count": definition.node_count(),
        "root_count": definition.roots().len(),
        "animated_nodes": animated_nodes,
        "instances": instances,
        "referenced_by_precomps": definition_refs,
    })
}

fn scene_section(project: &Project) -> Result<Value, ErrorInfo> {
    let scene = &project.scene;
    let preorder = scene.preorder();
    let mut nodes = Vec::new();
    let mut nodes_truncated = false;
    for id in &preorder {
        if nodes.len() >= MAX_CONTEXT_NODES {
            nodes_truncated = true;
            break;
        }
        nodes.push(node_overview(scene, id)?);
    }
    let mut precomps = Vec::new();
    let mut precomps_truncated = false;
    for (id, definition) in scene.precomps() {
        if precomps.len() >= MAX_CONTEXT_PRECOMPS {
            precomps_truncated = true;
            break;
        }
        precomps.push(precomp_summary(scene, id, definition));
    }
    let roots: Vec<String> = scene
        .roots()
        .iter()
        .take(MAX_CONTEXT_NODES)
        .map(ToString::to_string)
        .collect();
    let roots_truncated = scene.roots().len() > MAX_CONTEXT_NODES;
    Ok(json!({
        "schema": scene.schema(),
        "width": scene.width(),
        "height": scene.height(),
        "background": scene.background(),
        "background_hex": color_hex(scene.background()),
        "node_count": scene.node_count(),
        "root_count": scene.roots().len(),
        "max_depth": scene_max_depth(scene),
        "precomp_count": scene.precomp_count(),
        "roots": roots,
        "roots_truncated": roots_truncated,
        "nodes": nodes,
        "nodes_truncated": nodes_truncated,
        "precomps": precomps,
        "precomps_truncated": precomps_truncated,
    }))
}

fn sha256_file_bounded(path: &Path, max_bytes: u64) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Some(hex)
}

fn asset_reference_map(project: &Project) -> BTreeMap<String, Vec<Value>> {
    let mut references: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for reference in project.scene.asset_references() {
        let mut entry = json!({
            "kind": if reference.precomp.is_some() { "precomp_node" } else { "node" },
            "node": reference.node.to_string(),
            "usage": reference.usage,
        });
        if let Some(precomp) = &reference.precomp {
            entry["precomp"] = json!(precomp.to_string());
        }
        references
            .entry(reference.asset.to_string())
            .or_default()
            .push(entry);
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    references
                        .entry(asset.to_string())
                        .or_default()
                        .push(json!({
                            "kind": "timeline_clip",
                            "track": track.id.to_string(),
                            "clip": clip.id.to_string(),
                        }));
                }
            }
        }
    }
    references
}

fn asset_entry_json(
    project_dir: &Path,
    asset_map: &AssetMap,
    asset: &AssetId,
    relative: &str,
    references: &BTreeMap<String, Vec<Value>>,
) -> Value {
    let path = project_dir.join(relative);
    let metadata = std::fs::metadata(&path).ok();
    let exists = metadata
        .as_ref()
        .map(|meta| meta.is_file())
        .unwrap_or(false);
    let size_bytes = if exists {
        metadata.as_ref().map(|meta| meta.len())
    } else {
        None
    };
    let sha256 = if exists
        && size_bytes.is_some_and(|size| size <= MAX_CONTEXT_HASH_BYTES)
    {
        sha256_file_bounded(&path, MAX_CONTEXT_HASH_BYTES)
    } else {
        None
    };
    let hash_skipped =
        exists && size_bytes.is_some_and(|size| size > MAX_CONTEXT_HASH_BYTES);
    let dimensions = asset_map.image(asset).map(|frame| {
        json!({
            "width": frame.width(),
            "height": frame.height(),
        })
    });
    let animation = asset_map.animated_image(asset).map(|animation| {
        json!({
            "frames": animation.frames.len(),
            "delay_count": animation.delays_ms.len(),
            "total_duration_ms": animation.total_duration_ms(),
            "loop_count": animation.loop_count,
        })
    });
    let asset_references = references
        .get(asset.as_str())
        .cloned()
        .unwrap_or_default();
    let referenced = !asset_references.is_empty();
    let mut entry = json!({
        "id": asset.to_string(),
        "kind": asset_kind(relative),
        "path": relative,
        "exists": exists,
        "referenced": referenced,
        "size_bytes": size_bytes,
        "sha256": sha256,
        "dimensions": dimensions,
        "animated": animation.is_some(),
        "references": asset_references,
    });
    if let Some(animation) = animation {
        entry["animation"] = animation;
    }
    if hash_skipped {
        entry["sha256_skipped_size_limit"] = json!(true);
    }
    entry
}

fn assets_section(project: &Project, project_file: &Path, asset_map: &AssetMap) -> Value {
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let references = asset_reference_map(project);
    let mut missing = Vec::new();
    for reference in project.scene.asset_references() {
        if !project.assets.contains_key(&reference.asset) {
            let mut entry = json!({
                "asset": reference.asset.to_string(),
                "reason": "missing_asset_mapping",
                "usage": reference.usage,
                "node": reference.node.to_string(),
            });
            if let Some(precomp) = &reference.precomp {
                entry["precomp"] = json!(precomp.to_string());
            }
            missing.push(entry);
        }
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    if !project.assets.contains_key(asset) {
                        missing.push(json!({
                            "asset": asset.to_string(),
                            "reason": "missing_asset_mapping",
                            "track": track.id.to_string(),
                            "clip": clip.id.to_string(),
                        }));
                    }
                }
            }
        }
    }
    let mut items = Vec::new();
    let mut truncated = false;
    let mut unused = Vec::new();
    for (asset, relative) in &project.assets {
        let path = project_dir.join(relative);
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => missing.push(json!({
                "asset": asset.to_string(),
                "path": relative,
                "reason": "asset_not_file",
            })),
            Err(_) => missing.push(json!({
                "asset": asset.to_string(),
                "path": relative,
                "reason": "missing_asset_file",
            })),
        }
        if references
            .get(asset.as_str())
            .map_or(true, Vec::is_empty)
        {
            unused.push(asset.to_string());
        }
        if items.len() < MAX_CONTEXT_ASSETS {
            items.push(asset_entry_json(
                project_dir,
                asset_map,
                asset,
                relative,
                &references,
            ));
        } else {
            truncated = true;
        }
    }
    let referenced_count = project
        .assets
        .keys()
        .filter(|asset| {
            references
                .get(asset.as_str())
                .is_some_and(|entries| !entries.is_empty())
        })
        .count();
    json!({
        "count": project.assets.len(),
        "referenced_count": referenced_count,
        "unused": unused,
        "missing_count": missing.len(),
        "missing": missing,
        "items": items,
        "truncated": truncated,
        "note": "SHA-256 is reported for existing files up to max_asset_hash_bytes; larger files report null. Image dimensions come from static validation decoding; video/audio/model dimensions and durations are not probed.",
    })
}

struct FontUse {
    family: String,
    available: Option<bool>,
    node: String,
    precomp: Option<String>,
}

struct FontReport {
    status: Value,
    text_nodes: usize,
    uses: Vec<FontUse>,
}

fn strip_matching_quotes(value: &str) -> &str {
    for quote in ["\"", "'"] {
        if let Some(rest) = value.strip_prefix(quote) {
            if let Some(inner) = rest.strip_suffix(quote) {
                return inner;
            }
        }
    }
    value
}

fn parse_font_families(raw: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for part in raw.split(',') {
        let label = strip_matching_quotes(part.trim()).trim();
        if !label.is_empty() && seen.insert(label.to_owned()) {
            entries.push(label.to_owned());
        }
    }
    if entries.is_empty() {
        entries.push("sans-serif".to_owned());
    }
    entries
}

pub(crate) fn collect_fonts(project: &Project, diagnostics: &mut Vec<Value>) -> FontReport {
    let loaded = crate::load_fonts_result();
    let (book, status) = match loaded {
        Ok((book, status)) => {
            let value = json!({
                "loaded": true,
                "source": status.source,
                "face_count": status.face_count,
                "family_count": status.family_count,
                "error": Value::Null,
            });
            (Some(book), value)
        }
        Err(error) => {
            let message = error.message;
            diagnostics.push(diagnostic(
                "warning",
                "font_status_unavailable",
                format!("font database could not be loaded: {message}"),
                &[],
            ));
            (
                None,
                json!({
                    "loaded": false,
                    "source": Value::Null,
                    "face_count": 0,
                    "family_count": 0,
                    "error": message,
                }),
            )
        }
    };
    let mut text_nodes = 0usize;
    let mut uses = Vec::new();
    {
        let mut collect = |node_id: &NodeId, precomp: Option<&PrecompId>, node: &Node| {
            let NodeKind::Text { style, .. } = &node.kind else {
                return;
            };
            text_nodes += 1;
            let families = parse_font_families(&style.font_family);
            let mut first_available = None;
            for (index, family) in families.iter().enumerate() {
                let available = book.as_ref().map(|book| book.has_family(family));
                if index == 0 {
                    first_available = available;
                }
                uses.push(FontUse {
                    family: family.clone(),
                    available,
                    node: node_id.to_string(),
                    precomp: precomp.map(ToString::to_string),
                });
            }
            if first_available == Some(false) {
                let first = &families[0];
                let mut fields = vec![
                    ("node", json!(node_id.to_string())),
                    ("family", json!(first)),
                    ("requested", json!(&style.font_family)),
                ];
                if let Some(precomp) = precomp {
                    fields.push(("precomp", json!(precomp.to_string())));
                }
                diagnostics.push(diagnostic(
                    "warning",
                    "missing_font",
                    format!(
                        "text node `{node_id}` requests font family `{first}` which is not available; rendering uses fallback fonts"
                    ),
                    &fields,
                ));
            }
        };
        for id in project.scene.preorder() {
            if let Some(node) = project.scene.node(&id) {
                collect(&id, None, node);
            }
        }
        for (precomp_id, definition) in project.scene.precomps() {
            for id in definition.preorder() {
                if let Some(node) = definition.node(&id) {
                    collect(&id, Some(precomp_id), node);
                }
            }
        }
    }
    FontReport {
        status,
        text_nodes,
        uses,
    }
}

fn font_section(report: &FontReport, focus: Option<&str>) -> Value {
    let mut families: BTreeMap<String, (Option<bool>, Vec<Value>)> = BTreeMap::new();
    let mut focus_nodes = BTreeSet::new();
    for usage in &report.uses {
        if let Some(focus_id) = focus {
            if usage.node != focus_id {
                continue;
            }
            focus_nodes.insert(usage.node.clone());
        }
        let entry = families
            .entry(usage.family.clone())
            .or_insert_with(|| (usage.available, Vec::new()));
        let mut node_ref = json!({ "node": &usage.node });
        if let Some(precomp) = &usage.precomp {
            node_ref["precomp"] = json!(precomp);
        }
        if !entry.1.contains(&node_ref) {
            entry.1.push(node_ref);
        }
    }
    let total_families = families.len();
    let mut family_values = Vec::new();
    let mut missing = Vec::new();
    for (family, (available, nodes)) in families.into_iter().take(MAX_CONTEXT_FONTS) {
        if available == Some(false) {
            missing.push(family.clone());
        }
        family_values.push(json!({
            "family": family,
            "available": available,
            "nodes": nodes,
        }));
    }
    let text_nodes = match focus {
        Some(_) => focus_nodes.len(),
        None => report.text_nodes,
    };
    json!({
        "status": &report.status,
        "text_nodes": text_nodes,
        "family_count_used": total_families,
        "families": family_values,
        "missing": missing,
        "truncated": total_families > MAX_CONTEXT_FONTS,
    })
}

struct RawPluginUse<'a> {
    node: String,
    precomp: Option<String>,
    attachment_index: usize,
    enabled: bool,
    padding: f32,
    plugin: String,
    params: &'a Value,
}

struct PluginReport {
    registry_root: String,
    registry_present: bool,
    scan_error: Option<String>,
    installed_count: usize,
    installed_truncated: bool,
    installed: Vec<Value>,
    used: Vec<Value>,
}

pub(crate) fn collect_plugins(project: &Project, diagnostics: &mut Vec<Value>) -> PluginReport {
    let mut raw_uses: Vec<RawPluginUse<'_>> = Vec::new();
    for id in project.scene.preorder() {
        let Some(node) = project.scene.node(&id) else {
            continue;
        };
        for (attachment_index, effect) in node.plugin_effects.iter().enumerate() {
            raw_uses.push(RawPluginUse {
                node: id.to_string(),
                precomp: None,
                attachment_index,
                enabled: effect.enabled,
                padding: effect.padding,
                plugin: effect.plugin.clone(),
                params: &effect.params,
            });
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        for id in definition.preorder() {
            let Some(node) = definition.node(&id) else {
                continue;
            };
            for (attachment_index, effect) in node.plugin_effects.iter().enumerate() {
                raw_uses.push(RawPluginUse {
                    node: id.to_string(),
                    precomp: Some(precomp_id.to_string()),
                    attachment_index,
                    enabled: effect.enabled,
                    padding: effect.padding,
                    plugin: effect.plugin.clone(),
                    params: &effect.params,
                });
            }
        }
    }

    let root = crate::plugin_root();
    let plugins_dir = root.join("plugins");
    let registry_present = plugins_dir.is_dir();
    let mut registry: Option<PluginRegistry> = None;
    let mut scan_error: Option<String> = None;
    if registry_present {
        match PluginRegistry::new(root.clone()) {
            Ok(active) => registry = Some(active),
            Err(error) => scan_error = Some(error.to_string()),
        }
    }
    let mut installed_map: BTreeMap<String, InstalledPlugin> = BTreeMap::new();
    if let Some(active) = &registry {
        match active.list() {
            Ok(plugins) => {
                for plugin in plugins {
                    installed_map.insert(plugin.record.id.clone(), plugin);
                }
            }
            Err(error) => scan_error = Some(error.to_string()),
        }
    }
    if let Some(error) = &scan_error {
        diagnostics.push(diagnostic(
            "warning",
            "plugin_registry_error",
            format!(
                "plugin registry {} could not be scanned: {error}",
                root.display()
            ),
            &[("path", json!(root.display().to_string()))],
        ));
        if let Some(active) = &registry {
            let mut ids = BTreeSet::new();
            for usage in &raw_uses {
                ids.insert(usage.plugin.clone());
            }
            for id in ids {
                if !installed_map.contains_key(&id) {
                    if let Ok(plugin) = active.get(&id) {
                        installed_map.insert(id, plugin);
                    }
                }
            }
        }
    }

    let installed_count = installed_map.len();
    let mut installed = Vec::new();
    let mut installed_truncated = false;
    for plugin in installed_map.values() {
        if installed.len() >= MAX_CONTEXT_PLUGINS {
            installed_truncated = true;
            break;
        }
        installed.push(json!({
            "id": &plugin.record.id,
            "version": &plugin.record.version,
            "enabled": plugin.record.enabled,
            "name": &plugin.manifest.name,
            "plugin_schema": &plugin.manifest.schema,
            "effect_name": &plugin.manifest.effect.name,
            "effect_media": plugin.manifest.effect.media.as_str(),
        }));
    }

    let mut used = Vec::new();
    for usage in &raw_uses {
        let found = installed_map.get(&usage.plugin);
        let mut status = "available";
        let mut error_message: Option<String> = None;
        if !usage.enabled {
            status = "attachment_disabled";
        } else if found.is_none() {
            status = "missing";
        } else if let Some(found) = found {
            if !found.record.enabled {
                status = "disabled";
            } else if found.manifest.effect.media.is_audio() {
                status = "unsupported_media";
                error_message =
                    Some("audio effect plugins cannot be attached as node plugin effects".to_owned());
            } else {
                let raw_params = match usage.params {
                    Value::Null => "{}".to_owned(),
                    value => serde_json::to_string(value)
                        .unwrap_or_else(|_| "{}".to_owned()),
                };
                match found.manifest.compile_params(&raw_params, None) {
                    Err(error) => {
                        status = "invalid_params";
                        error_message = Some(error.to_string());
                    }
                    Ok(compiled) if compiled.is_animated() => {
                        status = "invalid_params";
                        error_message = Some(
                            "node plugin effect params must be static; keyframe animation is not supported"
                                .to_owned(),
                        );
                    }
                    Ok(_) => {}
                }
            }
        }
        let mut entry = json!({
            "plugin": &usage.plugin,
            "node": &usage.node,
            "attachment_index": usage.attachment_index,
            "enabled": usage.enabled,
            "padding": usage.padding,
            "installed": found.is_some(),
            "available": status == "available",
            "status": status,
        });
        if let Some(precomp) = &usage.precomp {
            entry["precomp"] = json!(precomp);
        }
        match found {
            Some(plugin) => {
                entry["installed_enabled"] = json!(plugin.record.enabled);
                entry["version"] = json!(&plugin.record.version);
                entry["plugin_schema"] = json!(&plugin.manifest.schema);
                entry["manifest_id"] = json!(&plugin.manifest.id);
                entry["manifest_name"] = json!(&plugin.manifest.name);
                entry["effect_name"] = json!(&plugin.manifest.effect.name);
                entry["effect_media"] = json!(plugin.manifest.effect.media.as_str());
            }
            None => {
                entry["installed_enabled"] = Value::Null;
                entry["version"] = Value::Null;
                entry["plugin_schema"] = Value::Null;
                entry["manifest_id"] = Value::Null;
                entry["manifest_name"] = Value::Null;
                entry["effect_name"] = Value::Null;
                entry["effect_media"] = Value::Null;
            }
        }
        if let Some(message) = &error_message {
            entry["error"] = json!(message);
        }
        let mut fields: Vec<(&str, Value)> = vec![
            ("plugin", json!(&usage.plugin)),
            ("node", json!(&usage.node)),
            ("attachment_index", json!(usage.attachment_index)),
        ];
        if let Some(precomp) = &usage.precomp {
            fields.push(("precomp", json!(precomp)));
        }
        match status {
            "attachment_disabled" => {
                fields.push(("reason", json!("attachment_disabled")));
                diagnostics.push(diagnostic(
                    "warning",
                    "plugin_disabled",
                    format!(
                        "node `{}` plugin effect `{}` is disabled and will not be applied",
                        usage.node, usage.plugin
                    ),
                    &fields,
                ));
            }
            "missing" => {
                diagnostics.push(diagnostic(
                    "error",
                    "plugin_missing",
                    format!(
                        "node `{}` plugin effect `{}` is not installed",
                        usage.node, usage.plugin
                    ),
                    &fields,
                ));
            }
            "disabled" => {
                fields.push(("reason", json!("installed_disabled")));
                diagnostics.push(diagnostic(
                    "error",
                    "plugin_disabled",
                    format!(
                        "node `{}` plugin effect `{}` is installed but disabled",
                        usage.node, usage.plugin
                    ),
                    &fields,
                ));
            }
            "unsupported_media" => {
                diagnostics.push(diagnostic(
                    "error",
                    "plugin_unsupported_media",
                    format!(
                        "node `{}` plugin effect `{}` is an audio effect; node plugin effects require an image effect",
                        usage.node, usage.plugin
                    ),
                    &fields,
                ));
            }
            "invalid_params" => {
                let message = error_message
                    .as_deref()
                    .unwrap_or("plugin params could not be compiled");
                diagnostics.push(diagnostic(
                    "error",
                    "plugin_invalid_params",
                    format!(
                        "node `{}` plugin effect `{}` params are invalid: {message}",
                        usage.node, usage.plugin
                    ),
                    &fields,
                ));
            }
            _ => {}
        }
        used.push(entry);
    }

    PluginReport {
        registry_root: root.display().to_string(),
        registry_present,
        scan_error,
        installed_count,
        installed_truncated,
        installed,
        used,
    }
}

fn plugins_section(report: &PluginReport, builtin_effect_attachments: usize) -> Value {
    let collect_ids = |statuses: &[&str]| -> Vec<String> {
        let mut ids = BTreeSet::new();
        for entry in &report.used {
            if let Some(status) = entry["status"].as_str() {
                if statuses.contains(&status) {
                    if let Some(plugin) = entry["plugin"].as_str() {
                        ids.insert(plugin.to_owned());
                    }
                }
            }
        }
        ids.into_iter().collect()
    };
    let missing = collect_ids(&["missing"]);
    let disabled = collect_ids(&["disabled", "attachment_disabled"]);
    json!({
        "registry_root": &report.registry_root,
        "registry_present": report.registry_present,
        "scan_error": &report.scan_error,
        "installed_count": report.installed_count,
        "installed_truncated": report.installed_truncated,
        "installed": &report.installed,
        "used_count": report.used.len(),
        "used": &report.used,
        "missing": missing,
        "disabled": disabled,
        "builtin_effect_attachments": builtin_effect_attachments,
    })
}

fn builtin_effect_count(project: &Project) -> usize {
    let mut count = 0usize;
    for id in project.scene.preorder() {
        if let Some(node) = project.scene.node(&id) {
            count += node.effects.len();
        }
    }
    for (_id, definition) in project.scene.precomps() {
        for node in definition.nodes() {
            count += node.effects.len();
        }
    }
    count
}

fn clip_summary(clip: &AnimationClip) -> Result<Value, ErrorInfo> {
    let end = clip.end().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("animation clip `{}`: {error}", clip.id),
        )
    })?;
    let mut channels = Vec::new();
    let mut total_keyframes = 0usize;
    let mut total_modifiers = 0usize;
    for (index, channel) in clip.channels.iter().enumerate() {
        total_keyframes += channel.keyframes.len();
        total_modifiers += channel.modifiers.len();
        if index >= MAX_CONTEXT_CHANNELS_PER_CLIP {
            continue;
        }
        let first_keyframe = channel.keyframes.first().map(|keyframe| keyframe.time);
        let last_keyframe = channel.keyframes.last().map(|keyframe| keyframe.time);
        let modifiers = serde_json::to_value(&channel.modifiers)
            .map_err(|error| serialize_error("serialize channel modifiers", error))?;
        channels.push(json!({
            "path": channel.path.to_string(),
            "keyframes": channel.keyframes.len(),
            "first_keyframe": first_keyframe.map(time_value),
            "last_keyframe": last_keyframe.map(time_value),
            "modifiers": modifiers,
        }));
    }
    Ok(json!({
        "id": clip.id.to_string(),
        "name": &clip.name,
        "start": time_value(clip.start),
        "duration": time_value(clip.duration),
        "end": time_value(end),
        "channel_count": clip.channels.len(),
        "keyframe_count": total_keyframes,
        "modifier_count": total_modifiers,
        "channels": channels,
        "channels_truncated": clip.channels.len() > MAX_CONTEXT_CHANNELS_PER_CLIP,
    }))
}

fn node_animation_entry(
    node: &str,
    precomp: Option<&str>,
    clips: &[AnimationClip],
) -> Result<Value, ErrorInfo> {
    let mut entries = Vec::with_capacity(clips.len());
    for clip in clips {
        entries.push(clip_summary(clip)?);
    }
    let mut value = json!({
        "node": node,
        "clips": entries,
    });
    if let Some(precomp) = precomp {
        value["precomp"] = json!(precomp);
    }
    Ok(value)
}

struct AnimationAccumulator {
    nodes: Vec<Value>,
    truncated: bool,
    animated_nodes: usize,
    clips: usize,
    channels: usize,
    keyframes: usize,
    modifiers: usize,
    range_start: Option<Time>,
    range_end: Option<Time>,
}

fn add_animation_node(
    accumulator: &mut AnimationAccumulator,
    node: &str,
    precomp: Option<&str>,
    clips: &[AnimationClip],
) -> Result<(), ErrorInfo> {
    if clips.is_empty() {
        return Ok(());
    }
    accumulator.animated_nodes += 1;
    for clip in clips {
        accumulator.clips += 1;
        accumulator.channels += clip.channels.len();
        for channel in &clip.channels {
            accumulator.keyframes += channel.keyframes.len();
            accumulator.modifiers += channel.modifiers.len();
        }
        let end = clip.end().map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("animation clip `{}`: {error}", clip.id),
            )
        })?;
        if accumulator
            .range_start
            .map_or(true, |current| compare_time(clip.start, current) == Ordering::Less)
        {
            accumulator.range_start = Some(clip.start);
        }
        if accumulator
            .range_end
            .map_or(true, |current| compare_time(end, current) == Ordering::Greater)
        {
            accumulator.range_end = Some(end);
        }
    }
    if accumulator.nodes.len() < MAX_CONTEXT_ANIMATION_NODES {
        accumulator
            .nodes
            .push(node_animation_entry(node, precomp, clips)?);
    } else {
        accumulator.truncated = true;
    }
    Ok(())
}

fn animation_report(project: &Project) -> Result<Value, ErrorInfo> {
    let mut accumulator = AnimationAccumulator {
        nodes: Vec::new(),
        truncated: false,
        animated_nodes: 0,
        clips: 0,
        channels: 0,
        keyframes: 0,
        modifiers: 0,
        range_start: None,
        range_end: None,
    };
    for id in project.scene.preorder() {
        if project.scene.node(&id).is_some() {
            add_animation_node(
                &mut accumulator,
                &id.to_string(),
                None,
                project.scene.animations_for(&id),
            )?;
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        let label = precomp_id.to_string();
        for id in definition.preorder() {
            if definition.node(&id).is_some() {
                add_animation_node(
                    &mut accumulator,
                    &id.to_string(),
                    Some(label.as_str()),
                    definition.animations_for(&id),
                )?;
            }
        }
    }
    let range = match (accumulator.range_start, accumulator.range_end) {
        (Some(start), Some(end)) => json!({
            "start": time_value(start),
            "end": time_value(end),
        }),
        _ => Value::Null,
    };
    Ok(json!({
        "animated_nodes": accumulator.animated_nodes,
        "clip_count": accumulator.clips,
        "channel_count": accumulator.channels,
        "keyframe_count": accumulator.keyframes,
        "modifier_count": accumulator.modifiers,
        "range": range,
        "nodes": accumulator.nodes,
        "truncated": accumulator.truncated,
    }))
}

fn timeline_section(project: &Project) -> Value {
    let Some(timeline) = &project.timeline else {
        return json!({ "exists": false });
    };
    let mut tracks = Vec::new();
    let mut tracks_truncated = false;
    let mut all_clip_count = 0usize;
    let mut clips_truncated = false;
    let mut audio_track_count = 0usize;
    let mut audio_clip_count = 0usize;
    let mut muted_audio_tracks = 0usize;
    let mut audio_assets = BTreeSet::new();
    for (track_index, track) in timeline.tracks.iter().enumerate() {
        all_clip_count += track.clips.len();
        if track.kind == TrackKind::Audio {
            audio_track_count += 1;
            if track.muted {
                muted_audio_tracks += 1;
            }
            audio_clip_count += track.clips.len();
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    audio_assets.insert(asset.to_string());
                }
            }
        }
        if track_index >= MAX_CONTEXT_TRACKS {
            tracks_truncated = true;
            continue;
        }
        let mut clips = Vec::new();
        let mut track_clips_truncated = false;
        for (clip_index, clip) in track.clips.iter().enumerate() {
            if clip_index >= MAX_CONTEXT_CLIPS_PER_TRACK {
                track_clips_truncated = true;
                clips_truncated = true;
                continue;
            }
            clips.push(json!({
                "id": clip.id.to_string(),
                "name": &clip.name,
                "kind": clip.kind,
                "asset": clip.asset.as_ref().map(ToString::to_string),
                "start": time_value(clip.start),
                "duration": time_value(clip.duration),
                "source_in": time_value(clip.source_in),
                "source_out": clip.source_out.map(time_value),
                "speed": clip.speed,
                "gain": clip.gain,
                "fade_in": time_value(clip.fade_in),
                "fade_out": time_value(clip.fade_out),
                "transition_in": &clip.transition_in,
                "transition_out": &clip.transition_out,
            }));
        }
        tracks.push(json!({
            "id": track.id.to_string(),
            "name": &track.name,
            "kind": track.kind,
            "muted": track.muted,
            "locked": track.locked,
            "solo": track.solo,
            "gain": track.gain,
            "pan": track.pan,
            "clip_count": track.clips.len(),
            "clips": clips,
            "clips_truncated": track_clips_truncated,
        }));
    }
    let markers_truncated = timeline.markers.len() > MAX_CONTEXT_MARKERS;
    let markers: Vec<Value> = timeline
        .markers
        .iter()
        .take(MAX_CONTEXT_MARKERS)
        .map(|marker| {
            json!({
                "name": &marker.name,
                "time": time_value(marker.time),
            })
        })
        .collect();
    let truncated = tracks_truncated || clips_truncated || markers_truncated;
    json!({
        "exists": true,
        "frame_rate": timeline.frame_rate,
        "duration": time_value(timeline.duration),
        "duration_frames": timeline.duration_frames(),
        "seconds": timeline.duration.as_seconds(),
        "in_point": timeline.in_point.map(time_value),
        "out_point": timeline.out_point.map(time_value),
        "track_count": timeline.tracks.len(),
        "clip_count": all_clip_count,
        "marker_count": timeline.markers.len(),
        "tracks": tracks,
        "tracks_truncated": tracks_truncated,
        "markers": markers,
        "markers_truncated": markers_truncated,
        "audio": {
            "track_count": audio_track_count,
            "clip_count": audio_clip_count,
            "muted_track_count": muted_audio_tracks,
            "assets": audio_assets.into_iter().collect::<Vec<_>>(),
            "note": "Timeline audio is mixed at render time; codec/duration details are not decoded statically.",
        },
        "truncated": truncated,
    })
}

fn focused_node_value(scene: &Scene, id: &NodeId) -> Result<Value, ErrorInfo> {
    let node = scene.node(id).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{id}` does not exist"),
        )
    })?;
    let mut value = node_overview(scene, id)?;
    let children: Vec<String> = node
        .children
        .iter()
        .take(MAX_CONTEXT_CHILDREN)
        .map(ToString::to_string)
        .collect();
    value["children"] = json!(children);
    value["children_truncated"] = json!(node.children.len() > MAX_CONTEXT_CHILDREN);
    value["ancestors"] = json!(ancestors(scene, id));
    value["anchor_mode"] = json!(&node.anchor_mode);
    value["track_matte"] = match &node.track_matte {
        Some(matte) => {
            serde_json::to_value(matte).map_err(|error| serialize_error("serialize track matte", error))?
        }
        None => Value::Null,
    };
    Ok(value)
}

fn builtin_effects_value(node: &Node) -> Result<Value, ErrorInfo> {
    let mut items = Vec::with_capacity(node.effects.len());
    for effect in &node.effects {
        let mut value = serde_json::to_value(effect)
            .map_err(|error| serialize_error("serialize node effect", error))?;
        value["source"] = json!(effect.source());
        items.push(value);
    }
    Ok(Value::Array(items))
}

fn diagnostic_matches_node(
    entry: &Value,
    id: &NodeId,
    node_asset: Option<&AssetId>,
) -> bool {
    let id_text = id.to_string();
    if entry.get("node").and_then(Value::as_str) == Some(id_text.as_str()) {
        return true;
    }
    if let Some(asset) = node_asset {
        let asset_text = asset.to_string();
        if entry.get("asset").and_then(Value::as_str) == Some(asset_text.as_str()) {
            return true;
        }
    }
    false
}

/// Shared read-only static diagnostics used by project context and project
/// doctor: the same asset diagnostics as `project validate` plus font,
/// plugin, and checkpoint preflight findings. Purely read-only.
pub(crate) fn shared_static_diagnostics(
    project: &Project,
    project_file: &Path,
) -> Vec<Value> {
    let (mut diagnostics, _assets) = static_project_diagnostics(project, project_file);
    let _fonts = collect_fonts(project, &mut diagnostics);
    let _plugins = collect_plugins(project, &mut diagnostics);
    let (_checkpoints, checkpoint_diagnostic) = checkpoint_summary(project_file);
    if let Some(entry) = checkpoint_diagnostic {
        diagnostics.push(entry);
    }
    diagnostics
}

fn diagnostics_section(items: &[Value]) -> Value {
    let total = items.len();
    let errors = items
        .iter()
        .filter(|entry| entry["severity"] == "error")
        .count();
    let warnings = items
        .iter()
        .filter(|entry| entry["severity"] == "warning")
        .count();
    let truncated = total > MAX_CONTEXT_DIAGNOSTICS;
    let shown: Vec<Value> = items
        .iter()
        .take(MAX_CONTEXT_DIAGNOSTICS)
        .cloned()
        .collect();
    json!({
        "kind": "static_validation_and_preflight",
        "note": "Static validation and preflight diagnostics only; not a substitute for render/inspect. Render-time warnings (for example GPU/CPU fallback, HTML/CSS compile diagnostics, codecs, audio clipping, glyph coverage) require rendering or inspection.",
        "valid": errors == 0,
        "total": total,
        "errors": errors,
        "warnings": warnings,
        "truncated": truncated,
        "items": shown,
    })
}

fn state_section(
    project: &Project,
    project_file: &Path,
    session_id: Option<&str>,
    checkpoints: &Value,
) -> Result<Value, ErrorInfo> {
    let session = crate::active_session(session_id).ok().map(|record| {
        json!({
            "id": &record.id,
            "label": &record.label,
            "folder": record.folder.display().to_string(),
            "status": &record.status,
            "seq": record.seq,
            "project_hash": &record.project_hash,
        })
    });
    let file_size = std::fs::metadata(project_file)
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(json!({
        "scene_hash": project.scene.content_hash_hex().map_err(scene_error)?,
        "file_size_bytes": file_size,
        "session": session,
        "checkpoints": checkpoints,
    }))
}

fn build_payload(
    project_file: &Path,
    project: &Project,
    session_id: Option<&str>,
    focus: Option<&NodeId>,
) -> Result<Value, ErrorInfo> {
    let (mut diagnostics, asset_map) = static_project_diagnostics(project, project_file);
    let font_report = collect_fonts(project, &mut diagnostics);
    let plugin_report = collect_plugins(project, &mut diagnostics);
    let (checkpoints, checkpoint_diagnostic) = checkpoint_summary(project_file);
    if let Some(entry) = checkpoint_diagnostic {
        diagnostics.push(entry);
    }
    let state = state_section(project, project_file, session_id, &checkpoints)?;
    let mut payload = json!({
        "schema": PROJECT_CONTEXT_SCHEMA,
        "project": project_file.display().to_string(),
        "name": &project.name,
        "project_schema": &project.schema,
        "scene_schema": project.scene.schema(),
        "width": project.scene.width(),
        "height": project.scene.height(),
        "fps": project.fps,
        "fps_text": format!("{}/{}", project.fps.numerator, project.fps.denominator),
        "background": project.scene.background(),
        "background_hex": color_hex(project.scene.background()),
        "metadata": project.scene.metadata(),
        "duration": project_duration(project),
        "state": state,
        "limits": limits_value(),
    });
    if let Some(id) = focus {
        let node = project.scene.node(id).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("scene node `{id}` does not exist"),
            )
        })?;
        let id_text = id.to_string();
        let node_value = focused_node_value(&project.scene, id)?;
        let related_asset = match node.kind.asset() {
            Some(asset) => match project.assets.get(asset) {
                Some(relative) => {
                    let references = asset_reference_map(project);
                    asset_entry_json(
                        project_file.parent().unwrap_or_else(|| Path::new(".")),
                        &asset_map,
                        asset,
                        relative,
                        &references,
                    )
                }
                None => Value::Null,
            },
            None => Value::Null,
        };
        let precomp_info =
            crate::editor::precomp::precomp_instance_info(&project.scene, node, None)
                .unwrap_or(Value::Null);
        let animation = node_animation_entry(
            &id_text,
            None,
            project.scene.animations_for(id),
        )?;
        let effects = builtin_effects_value(node)?;
        let related_plugins: Vec<Value> = plugin_report
            .used
            .iter()
            .filter(|entry| entry["node"].as_str() == Some(id_text.as_str()))
            .cloned()
            .collect();
        let related_fonts = font_section(&font_report, Some(id_text.as_str()));
        let related_diagnostics: Vec<Value> = diagnostics
            .iter()
            .filter(|entry| diagnostic_matches_node(entry, id, node.kind.asset()))
            .cloned()
            .collect();
        let mut related = json!({
            "asset": related_asset,
            "precomp": precomp_info,
            "animation": animation,
            "effects": effects,
            "plugin_effects": related_plugins,
            "fonts": related_fonts,
            "diagnostics": diagnostics_section(&related_diagnostics),
        });
        if let Some(states) = project.html_states.get(id) {
            related["html_states"] = serde_json::to_value(states)
                .map_err(|error| serialize_error("serialize html states", error))?;
        }
        payload["focus"] = json!({ "node": &id_text });
        payload["node"] = node_value;
        payload["related"] = related;
    } else {
        payload["scene"] = scene_section(project)?;
        payload["assets"] = assets_section(project, project_file, &asset_map);
        payload["fonts"] = font_section(&font_report, None);
        payload["animation"] = animation_report(project)?;
        payload["timeline"] = timeline_section(project);
        payload["plugins"] =
            plugins_section(&plugin_report, builtin_effect_count(project));
        payload["diagnostics"] = diagnostics_section(&diagnostics);
    }
    Ok(payload)
}

fn print_human(payload: &Value, focused: bool) {
    if focused {
        let node = &payload["node"];
        println!(
            "project context for node `{}` in project `{}` at {}",
            node["id"].as_str().unwrap_or("?"),
            payload["name"].as_str().unwrap_or("?"),
            payload["project"].as_str().unwrap_or("?")
        );
        println!(
            "  kind={} parent={} visible={} animated={} (static bounds; use node bounds or inspect for evaluated frames)",
            node["kind"].as_str().unwrap_or("?"),
            node["parent"].as_str().unwrap_or("-"),
            node["visible"],
            node["animated"]
        );
        let related = &payload["related"];
        println!(
            "  animations={} effects={} plugin_effects={} diagnostics={} error(s)/{} warning(s)",
            related["animation"]["clips"].as_array().map_or(0, Vec::len),
            related["effects"].as_array().map_or(0, Vec::len),
            related["plugin_effects"].as_array().map_or(0, Vec::len),
            related["diagnostics"]["errors"].as_u64().unwrap_or(0),
            related["diagnostics"]["warnings"].as_u64().unwrap_or(0),
        );
        if let Some(items) = related["diagnostics"]["items"].as_array() {
            for entry in items.iter().take(20) {
                println!(
                    "  [{}] {}: {}",
                    entry["severity"].as_str().unwrap_or("?"),
                    entry["code"].as_str().unwrap_or("?"),
                    entry["message"].as_str().unwrap_or("")
                );
            }
        }
        return;
    }
    println!(
        "project context for `{}` at {}",
        payload["name"].as_str().unwrap_or("?"),
        payload["project"].as_str().unwrap_or("?")
    );
    println!(
        "  {}x{} @ {}/{} fps, duration {} frame(s) ({:.3} s, source={}), {} node(s), {} asset(s), timeline={}",
        payload["width"],
        payload["height"],
        payload["fps"]["numerator"],
        payload["fps"]["denominator"],
        payload["duration"]["frames"],
        payload["duration"]["seconds"].as_f64().unwrap_or(0.0),
        payload["duration"]["source"].as_str().unwrap_or("?"),
        payload["scene"]["node_count"],
        payload["assets"]["count"],
        payload["timeline"]["exists"]
    );
    println!(
        "  diagnostics: {} error(s), {} warning(s) (static validation/preflight; use render/inspect for render-time warnings)",
        payload["diagnostics"]["errors"], payload["diagnostics"]["warnings"]
    );
    if let Some(nodes) = payload["scene"]["nodes"].as_array() {
        for node in nodes.iter().take(20) {
            println!(
                "  node {} [{}] {} parent={}",
                node["id"].as_str().unwrap_or("?"),
                node["kind"].as_str().unwrap_or("?"),
                node["name"].as_str().unwrap_or(""),
                node["parent"].as_str().unwrap_or("-")
            );
        }
        if nodes.len() > 20 {
            println!("  ... {} more node(s)", nodes.len() - 20);
        }
    }
}

pub fn context(
    node: Option<String>,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let (project_file, project) = load_project(project_arg.project, session_id)?;
    let focus = node.as_deref().map(parse_node_id).transpose()?;
    if let Some(id) = &focus {
        if project.scene.node(id).is_none() {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!("scene node `{id}` does not exist"),
            ));
        }
    }
    let mut payload = build_payload(&project_file, &project, session_id, focus.as_ref())?;
    crate::attach_session(&mut payload, session_id);
    if output.is_json() {
        output.success("project.context", &payload)
    } else {
        print_human(&payload, focus.is_some());
        Ok(())
    }
}
