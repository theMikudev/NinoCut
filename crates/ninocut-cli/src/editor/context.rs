//! Read-only project context snapshots for AI agents.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use ninocut_anim::{AnimationClip, TrackKind};
use ninocut_core::{AssetId, ErrorCode, ErrorInfo, NodeId, PrecompId, Rect, Time};
use ninocut_engine::Project;
use ninocut_plugins::{InstalledPlugin, PluginError, PluginRegistry};
use ninocut_scene::{Affine2, Node, NodeKind, PrecompDefinition, Scene};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::editor::asset::asset_kind;
use crate::editor::common::{
    engine_error, parse_node_id, read_project_json_string, scene_error, MAX_PROJECT_JSON_BYTES,
    ProjectArg,
};
use crate::editor::memory;
use crate::editor::template;
use crate::editor::project::{
    color_hex, diagnostic, focused_static_project_diagnostics, static_project_diagnostics,
    AssetFileProblem, AssetFileState, StaticAssetMetadata,
};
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
const MAX_CONTEXT_HASH_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CONTEXT_ASSET_REFERENCES: usize = 100;
const MAX_CONTEXT_FONT_NODES: usize = 100;
const MAX_CONTEXT_PLUGIN_USES: usize = 500;
const MAX_CONTEXT_METADATA_ENTRIES: usize = 64;
const MAX_CONTEXT_METADATA_VALUE_BYTES: usize = 4096;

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
        "max_asset_hash_total_bytes": MAX_CONTEXT_HASH_TOTAL_BYTES,
        "max_asset_references": MAX_CONTEXT_ASSET_REFERENCES,
        "max_unused_assets": MAX_CONTEXT_ASSETS,
        "max_missing_assets": MAX_CONTEXT_ASSETS,
        "max_font_nodes_per_family": MAX_CONTEXT_FONT_NODES,
        "max_plugin_uses": MAX_CONTEXT_PLUGIN_USES,
        "max_metadata_entries": MAX_CONTEXT_METADATA_ENTRIES,
        "max_metadata_value_bytes": MAX_CONTEXT_METADATA_VALUE_BYTES,
        "max_project_json_bytes": MAX_PROJECT_JSON_BYTES,
        "max_checkpoint_files": crate::MAX_CHECKPOINT_FILES,
        "max_checkpoint_json_bytes": crate::MAX_CHECKPOINT_JSON_BYTES,
        "max_checkpoint_total_bytes": crate::MAX_CHECKPOINT_TOTAL_BYTES,
        "max_memory_json_bytes": memory::MAX_AGENT_MEMORY_BYTES,
        "max_memory_style_chars": memory::MAX_MEMORY_STYLE_CHARS,
        "max_memory_target_chars": memory::MAX_MEMORY_TARGET_CHARS,
        "max_memory_rules": memory::MAX_MEMORY_RULES,
        "max_memory_rule_chars": memory::MAX_MEMORY_RULE_CHARS,
        "max_memory_preferred_plugins": memory::MAX_MEMORY_PREFERRED_PLUGINS,
        "max_memory_resolution_dimension": memory::MAX_MEMORY_RESOLUTION,
        "max_memory_errors": memory::MAX_MEMORY_ISSUES,
        "max_template_json_bytes": template::MAX_TEMPLATE_JSON_BYTES,
        "max_template_slots": template::MAX_TEMPLATE_SLOTS,
        "max_template_locked_entries": template::MAX_TEMPLATE_LOCK_ENTRIES,
        "max_template_errors": template::MAX_TEMPLATE_ISSUES,
        "note": "Static read-only context. Lists are truncated at these limits with truncated flags; asset SHA-256 hashes are skipped above max_asset_hash_bytes or after the aggregate max_asset_hash_total_bytes budget is exhausted; metadata is summarized; checkpoints are capped; media dimensions/durations and render-time warnings are not probed.",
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
    match crate::summarize_checkpoints(&directory) {
        Ok(listing) => {
            let count = listing.count;
            let latest = listing.latest.unwrap_or(Value::Null);
            (
                json!({
                    "directory": directory.display().to_string(),
                    "count": count,
                    "returned": count,
                    "total_count": listing.total_count,
                    "truncated": listing.truncated,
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

pub(crate) fn project_duration(project: &Project) -> Value {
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

struct SceneOverview {
    world_bounds: BTreeMap<NodeId, Option<Rect>>,
    visible_world_bounds: BTreeMap<NodeId, Option<Rect>>,
    effective_visible: BTreeMap<NodeId, bool>,
}

impl SceneOverview {
    fn compute(scene: &Scene) -> Self {
        let preorder = scene.preorder();
        let mut transforms: BTreeMap<NodeId, Affine2> = BTreeMap::new();
        for id in &preorder {
            if let Some(node) = scene.node(id) {
                let local = Affine2::from_transform(&node.transform);
                let world = match &node.parent {
                    Some(parent) => transforms
                        .get(parent)
                        .copied()
                        .unwrap_or(Affine2::IDENTITY)
                        .compose(local),
                    None => local,
                };
                transforms.insert(id.clone(), world);
            }
        }
        let mut effective_visible: BTreeMap<NodeId, bool> = BTreeMap::new();
        for id in &preorder {
            if let Some(node) = scene.node(id) {
                let parent_visible = node
                    .parent
                    .as_ref()
                    .map(|parent| effective_visible.get(parent).copied().unwrap_or(false))
                    .unwrap_or(true);
                let visible = parent_visible && node.visible && node.opacity > 0.0;
                effective_visible.insert(id.clone(), visible);
            }
        }
        let mut world_bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        let mut visible_world_bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        for node_id in preorder.iter().rev() {
            let Some(node) = scene.node(node_id) else {
                continue;
            };
            let world = transforms
                .get(node_id)
                .copied()
                .unwrap_or(Affine2::IDENTITY);
            let local = scene.node_local_bounds(node);
            let mut current = if local.is_empty() {
                None
            } else {
                Some(world.transform_rect(local))
            };
            let visible = effective_visible
                .get(node_id)
                .copied()
                .unwrap_or(false);
            let mut visible_current = if visible && !local.is_empty() {
                Some(world.transform_rect(local))
            } else {
                None
            };
            for child in &node.children {
                if let Some(Some(child_bounds)) = world_bounds.get(child) {
                    current = Some(match current {
                        Some(existing) => existing.union(*child_bounds),
                        None => *child_bounds,
                    });
                }
                if let Some(Some(child_bounds)) = visible_world_bounds.get(child) {
                    visible_current = Some(match visible_current {
                        Some(existing) => existing.union(*child_bounds),
                        None => *child_bounds,
                    });
                }
            }
            world_bounds.insert(node_id.clone(), current);
            visible_world_bounds.insert(node_id.clone(), visible_current);
        }
        Self {
            world_bounds,
            visible_world_bounds,
            effective_visible,
        }
    }
}

fn node_overview(
    scene: &Scene,
    overview: &SceneOverview,
    id: &NodeId,
) -> Result<Value, ErrorInfo> {
    let node = scene.node(id).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{id}` does not exist"),
        )
    })?;
    let local = scene.node_local_bounds(node);
    let world = overview.world_bounds.get(id).copied().flatten();
    let visible_world = overview.visible_world_bounds.get(id).copied().flatten();
    let effective_visible = overview
        .effective_visible
        .get(id)
        .copied()
        .unwrap_or(false);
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
    let overview = SceneOverview::compute(scene);
    let mut nodes = Vec::new();
    let mut nodes_truncated = false;
    for id in &preorder {
        if nodes.len() >= MAX_CONTEXT_NODES {
            nodes_truncated = true;
            break;
        }
        nodes.push(node_overview(scene, &overview, id)?);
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

fn sha256_file_capped(path: &Path, max_bytes: u64) -> Option<(String, u64)> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = file.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > max_bytes {
            return None;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Some((hex, total))
}

#[derive(Clone)]
enum AssetHashOutcome {
    Hashed(String),
    SkippedSize,
    SkippedBudget,
    Unreadable,
}

struct AssetHashCache {
    remaining: u64,
    cache: BTreeMap<PathBuf, AssetHashOutcome>,
    canonical_paths: BTreeMap<PathBuf, PathBuf>,
}

impl AssetHashCache {
    fn new() -> Self {
        Self {
            remaining: MAX_CONTEXT_HASH_TOTAL_BYTES,
            cache: BTreeMap::new(),
            canonical_paths: BTreeMap::new(),
        }
    }

    fn hash(&mut self, path: &Path, size: u64) -> AssetHashOutcome {
        let key = if let Some(cached) = self.canonical_paths.get(path) {
            cached.clone()
        } else {
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            self.canonical_paths
                .insert(path.to_path_buf(), canonical.clone());
            canonical
        };
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let outcome = if size > MAX_CONTEXT_HASH_BYTES {
            AssetHashOutcome::SkippedSize
        } else if size > self.remaining {
            AssetHashOutcome::SkippedBudget
        } else {
            let cap = self.remaining.min(MAX_CONTEXT_HASH_BYTES);
            match sha256_file_capped(path, cap) {
                Some((hash, bytes)) => {
                    self.remaining = self.remaining.saturating_sub(bytes);
                    AssetHashOutcome::Hashed(hash)
                }
                None => AssetHashOutcome::Unreadable,
            }
        };
        self.cache.insert(key, outcome.clone());
        outcome
    }
}

#[derive(Clone, Default)]
struct AssetReferences {
    entries: Vec<Value>,
    total: usize,
}

fn push_asset_reference(
    references: &mut BTreeMap<String, AssetReferences>,
    asset: String,
    entry: Value,
) {
    let bucket = references.entry(asset).or_default();
    bucket.total += 1;
    if bucket.entries.len() < MAX_CONTEXT_ASSET_REFERENCES {
        bucket.entries.push(entry);
    }
}

fn asset_reference_map_filtered(
    project: &Project,
    filter: Option<&AssetId>,
) -> BTreeMap<String, AssetReferences> {
    let mut references: BTreeMap<String, AssetReferences> = BTreeMap::new();
    for reference in project.scene.asset_references() {
        if filter.is_some_and(|asset| asset != &reference.asset) {
            continue;
        }
        let mut entry = json!({
            "kind": if reference.precomp.is_some() { "precomp_node" } else { "node" },
            "node": reference.node.to_string(),
            "usage": reference.usage,
        });
        if let Some(precomp) = &reference.precomp {
            entry["precomp"] = json!(precomp.to_string());
        }
        push_asset_reference(&mut references, reference.asset.to_string(), entry);
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    if filter.is_some_and(|filtered| filtered != asset) {
                        continue;
                    }
                    push_asset_reference(
                        &mut references,
                        asset.to_string(),
                        json!({
                            "kind": "timeline_clip",
                            "track": track.id.to_string(),
                            "clip": clip.id.to_string(),
                        }),
                    );
                }
            }
        }
    }
    references
}

fn asset_entry_json(
    project_dir: &Path,
    assets: &BTreeMap<AssetId, StaticAssetMetadata>,
    asset: &AssetId,
    relative: &str,
    state: &AssetFileState,
    references: &BTreeMap<String, AssetReferences>,
    hash_cache: &mut AssetHashCache,
) -> Value {
    let reference_bucket = references.get(asset.as_str());
    let asset_references = reference_bucket
        .map(|bucket| bucket.entries.clone())
        .unwrap_or_default();
    let references_total = reference_bucket.map_or(0, |bucket| bucket.total);
    let referenced = references_total > 0;
    let safe_path = state.safe_path;
    let contained = state.contained;
    if !contained {
        let rejection = if safe_path {
            "asset_path_escapes_project"
        } else {
            "invalid_asset_path"
        };
        return json!({
            "id": asset.to_string(),
            "kind": asset_kind(relative),
            "path": relative,
            "exists": false,
            "rejected": true,
            "rejection_code": rejection,
            "referenced": referenced,
            "size_bytes": Value::Null,
            "sha256": Value::Null,
            "dimensions": Value::Null,
            "animated": false,
            "references": asset_references,
            "references_total": references_total,
            "references_truncated": references_total > asset_references.len(),
        });
    }
    let path = project_dir.join(relative);
    let exists = state.exists;
    let size_bytes = if exists { state.size_bytes } else { None };
    let mut hash_skipped_size = false;
    let mut hash_skipped_budget = false;
    let sha256 = if exists {
        match hash_cache.hash(&path, size_bytes.unwrap_or(0)) {
            AssetHashOutcome::Hashed(hash) => Some(hash),
            AssetHashOutcome::SkippedSize => {
                hash_skipped_size = true;
                None
            }
            AssetHashOutcome::SkippedBudget => {
                hash_skipped_budget = true;
                None
            }
            AssetHashOutcome::Unreadable => None,
        }
    } else {
        None
    };
    let metadata = assets.get(asset);
    let dimensions = metadata.and_then(|metadata| metadata.dimensions).map(|(width, height)| {
        json!({
            "width": width,
            "height": height,
        })
    });
    let animation = metadata
        .and_then(|metadata| metadata.animation.as_ref())
        .map(|animation| {
            json!({
                "frames": animation.frames,
                "delay_count": animation.delay_count,
                "total_duration_ms": animation.total_duration_ms,
                "loop_count": animation.loop_count,
            })
        });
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
        "references_total": references_total,
        "references_truncated": references_total > asset_references.len(),
    });
    if let Some(animation) = animation {
        entry["animation"] = animation;
    }
    if hash_skipped_size {
        entry["sha256_skipped_size_limit"] = json!(true);
    }
    if hash_skipped_budget {
        entry["sha256_skipped_byte_budget"] = json!(true);
    }
    entry
}

fn push_limited(list: &mut Vec<Value>, total: &mut usize, limit: usize, value: Value) {
    *total += 1;
    if list.len() < limit {
        list.push(value);
    }
}

fn assets_section(
    project: &Project,
    project_file: &Path,
    asset_metadata: &BTreeMap<AssetId, StaticAssetMetadata>,
    probes: &BTreeMap<AssetId, AssetFileState>,
    hash_cache: &mut AssetHashCache,
) -> Value {
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let references = asset_reference_map_filtered(project, None);
    let mut missing = Vec::new();
    let mut missing_total = 0usize;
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
            push_limited(
                &mut missing,
                &mut missing_total,
                MAX_CONTEXT_ASSETS,
                entry,
            );
        }
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    if !project.assets.contains_key(asset) {
                        push_limited(
                            &mut missing,
                            &mut missing_total,
                            MAX_CONTEXT_ASSETS,
                            json!({
                                "asset": asset.to_string(),
                                "reason": "missing_asset_mapping",
                                "track": track.id.to_string(),
                                "clip": clip.id.to_string(),
                            }),
                        );
                    }
                }
            }
        }
    }
    let mut items = Vec::new();
    let mut unused = Vec::new();
    let mut unused_total = 0usize;
    for (asset, relative) in &project.assets {
        let state = probes
            .get(asset)
            .cloned()
            .unwrap_or_else(|| AssetFileState::probe(project_dir, relative));
        if !state.safe_path {
            push_limited(
                &mut missing,
                &mut missing_total,
                MAX_CONTEXT_ASSETS,
                json!({
                    "asset": asset.to_string(),
                    "path": relative,
                    "reason": "invalid_asset_path",
                }),
            );
        } else if !state.contained {
            push_limited(
                &mut missing,
                &mut missing_total,
                MAX_CONTEXT_ASSETS,
                json!({
                    "asset": asset.to_string(),
                    "path": relative,
                    "reason": "asset_path_escapes_project",
                }),
            );
        } else {
            match state.problem {
                Some(AssetFileProblem::NotFile) => push_limited(
                    &mut missing,
                    &mut missing_total,
                    MAX_CONTEXT_ASSETS,
                    json!({
                        "asset": asset.to_string(),
                        "path": relative,
                        "reason": "asset_not_file",
                    }),
                ),
                Some(AssetFileProblem::Missing) => push_limited(
                    &mut missing,
                    &mut missing_total,
                    MAX_CONTEXT_ASSETS,
                    json!({
                        "asset": asset.to_string(),
                        "path": relative,
                        "reason": "missing_asset_file",
                    }),
                ),
                None => {}
            }
        }
        let referenced = references
            .get(asset.as_str())
            .is_some_and(|bucket| bucket.total > 0);
        if !referenced {
            unused_total += 1;
            if unused.len() < MAX_CONTEXT_ASSETS {
                unused.push(asset.to_string());
            }
        }
        if items.len() < MAX_CONTEXT_ASSETS {
            items.push(asset_entry_json(
                project_dir,
                asset_metadata,
                asset,
                relative,
                &state,
                &references,
                hash_cache,
            ));
        }
    }
    let items_truncated = items.len() < project.assets.len();
    let unused_truncated = unused.len() < unused_total;
    let missing_truncated = missing.len() < missing_total;
    let referenced_count = project
        .assets
        .keys()
        .filter(|asset| {
            references
                .get(asset.as_str())
                .is_some_and(|bucket| bucket.total > 0)
        })
        .count();
    json!({
        "count": project.assets.len(),
        "referenced_count": referenced_count,
        "unused": unused,
        "unused_count": unused_total,
        "unused_truncated": unused_truncated,
        "missing_count": missing_total,
        "missing": missing,
        "missing_returned": missing.len(),
        "missing_truncated": missing_truncated,
        "items": items,
        "items_returned": items.len(),
        "items_truncated": items_truncated,
        "truncated": items_truncated || unused_truncated || missing_truncated,
        "note": "SHA-256 is reported for existing files up to max_asset_hash_bytes and within the aggregate max_asset_hash_total_bytes budget, deduplicated by canonical file; larger or over-budget files report null with skip flags. Paths resolving through symlinks outside the project are rejected without probing or hashing the target. Image dimensions come from static validation decoding; video/audio/model dimensions and durations are not probed.",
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

pub(crate) fn parse_font_families(raw: &str) -> Vec<String> {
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

fn font_status_payload(status: &crate::FontStatus) -> Value {
    json!({
        "loaded": true,
        "source": &status.source,
        "face_count": status.face_count,
        "family_count": status.family_count,
        "error": Value::Null,
    })
}

fn font_load_error_status(error: ErrorInfo, diagnostics: &mut Vec<Value>) -> Value {
    let message = error.message;
    diagnostics.push(diagnostic(
        "warning",
        "font_status_unavailable",
        format!("font database could not be loaded: {message}"),
        &[],
    ));
    json!({
        "loaded": false,
        "source": Value::Null,
        "face_count": 0,
        "family_count": 0,
        "error": message,
    })
}

fn collect_fonts_filtered(
    project: &Project,
    focus: Option<&NodeId>,
    diagnostics: &mut Vec<Value>,
) -> FontReport {
    let mut text_nodes_raw: Vec<(NodeId, Option<PrecompId>, String)> = Vec::new();
    let mut has_any_text_nodes = false;
    for id in project.scene.preorder() {
        let Some(node) = project.scene.node(&id) else {
            continue;
        };
        if let NodeKind::Text { style, .. } = &node.kind {
            has_any_text_nodes = true;
            if focus.is_none() || focus == Some(&id) {
                text_nodes_raw.push((id, None, style.font_family.clone()));
            }
        }
    }
    for (precomp_id, definition) in project.scene.precomps() {
        for id in definition.preorder() {
            let Some(node) = definition.node(&id) else {
                continue;
            };
            if let NodeKind::Text { style, .. } = &node.kind {
                has_any_text_nodes = true;
                if focus.is_none() || focus == Some(&id) {
                    text_nodes_raw.push((
                        id,
                        Some(precomp_id.clone()),
                        style.font_family.clone(),
                    ));
                }
            }
        }
    }
    let text_nodes = text_nodes_raw.len();
    let (book, status) = if !has_any_text_nodes {
        match crate::lightweight_font_status_result() {
            Ok(status) => (None, font_status_payload(&status)),
            Err(error) => (None, font_load_error_status(error, diagnostics)),
        }
    } else {
        match crate::load_fonts_result() {
            Ok((book, status)) => (Some(book), font_status_payload(&status)),
            Err(error) => (None, font_load_error_status(error, diagnostics)),
        }
    };
    let mut uses = Vec::new();
    for (node_id, precomp, requested) in &text_nodes_raw {
        let families = parse_font_families(requested);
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
                precomp: precomp.as_ref().map(ToString::to_string),
            });
        }
        if first_available == Some(false) {
            let first = &families[0];
            let mut fields = vec![
                ("node", json!(node_id.to_string())),
                ("family", json!(first)),
                ("requested", json!(requested)),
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
    }
    FontReport {
        status,
        text_nodes,
        uses,
    }
}

fn collect_fonts(project: &Project, diagnostics: &mut Vec<Value>) -> FontReport {
    collect_fonts_filtered(project, None, diagnostics)
}
fn font_section(report: &FontReport, focus: Option<&str>) -> Value {
    let mut families: BTreeMap<String, (Option<bool>, Vec<Value>, usize)> = BTreeMap::new();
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
            .or_insert_with(|| (usage.available, Vec::new(), 0));
        let mut node_ref = json!({ "node": &usage.node });
        if let Some(precomp) = &usage.precomp {
            node_ref["precomp"] = json!(precomp);
        }
        if !entry.1.contains(&node_ref) {
            entry.2 += 1;
            if entry.1.len() < MAX_CONTEXT_FONT_NODES {
                entry.1.push(node_ref);
            }
        }
    }
    let total_families = families.len();
    let families_truncated = total_families > MAX_CONTEXT_FONTS;
    let mut any_nodes_truncated = false;
    let mut family_values = Vec::new();
    let mut missing = Vec::new();
    for (family, (available, nodes, node_count)) in families.into_iter().take(MAX_CONTEXT_FONTS) {
        if available == Some(false) {
            missing.push(family.clone());
        }
        let nodes_truncated = nodes.len() < node_count;
        any_nodes_truncated |= nodes_truncated;
        family_values.push(json!({
            "family": family,
            "available": available,
            "nodes": nodes,
            "node_count": node_count,
            "nodes_truncated": nodes_truncated,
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
        "families_truncated": families_truncated,
        "nodes_truncated": any_nodes_truncated,
        "truncated": families_truncated || any_nodes_truncated,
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

fn collect_plugins_impl(
    project: &Project,
    focus: Option<&NodeId>,
    diagnostics: &mut Vec<Value>,
    include_installed: bool,
) -> PluginReport {
    let mut raw_uses: Vec<RawPluginUse<'_>> = Vec::new();
    for id in project.scene.preorder() {
        if focus.is_some_and(|focus_id| focus_id != &id) {
            continue;
        }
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
            if focus.is_some_and(|focus_id| focus_id != &id) {
                continue;
            }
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
        if include_installed {
            match active.list() {
                Ok(plugins) => {
                    for plugin in plugins {
                        installed_map.insert(plugin.record.id.clone(), plugin);
                    }
                }
                Err(error) => scan_error = Some(error.to_string()),
            }
        } else {
            let mut ids = BTreeSet::new();
            for usage in &raw_uses {
                ids.insert(usage.plugin.clone());
            }
            for id in ids {
                match active.get(&id) {
                    Ok(plugin) => {
                        installed_map.insert(id, plugin);
                    }
                    Err(PluginError::NotFound(_)) => {}
                    Err(error) => {
                        if scan_error.is_none() {
                            scan_error = Some(error.to_string());
                        }
                    }
                }
            }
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
        if include_installed {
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

fn collect_plugins(project: &Project, diagnostics: &mut Vec<Value>) -> PluginReport {
    collect_plugins_impl(project, None, diagnostics, true)
}

fn plugins_section(report: &PluginReport, builtin_effect_attachments: usize) -> Value {
    let collect_ids = |statuses: &[&str]| -> (Vec<String>, usize) {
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
        let total = ids.len();
        let shown = ids.into_iter().take(MAX_CONTEXT_PLUGINS).collect();
        (shown, total)
    };
    let (missing, missing_count) = collect_ids(&["missing"]);
    let (disabled, disabled_count) = collect_ids(&["disabled", "attachment_disabled"]);
    let used_total = report.used.len();
    let used_truncated = used_total > MAX_CONTEXT_PLUGIN_USES;
    let used: Vec<Value> = report
        .used
        .iter()
        .take(MAX_CONTEXT_PLUGIN_USES)
        .cloned()
        .collect();
    json!({
        "registry_root": &report.registry_root,
        "registry_present": report.registry_present,
        "scan_error": &report.scan_error,
        "installed_count": report.installed_count,
        "installed_truncated": report.installed_truncated,
        "installed": &report.installed,
        "used_count": used_total,
        "used_returned": used.len(),
        "used_truncated": used_truncated,
        "used": used,
        "missing": missing,
        "missing_count": missing_count,
        "missing_truncated": missing_count > MAX_CONTEXT_PLUGINS,
        "disabled": disabled,
        "disabled_count": disabled_count,
        "disabled_truncated": disabled_count > MAX_CONTEXT_PLUGINS,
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
    let overview = SceneOverview::compute(scene);
    let mut value = node_overview(scene, &overview, id)?;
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
    let (mut diagnostics, _assets, _probes) = static_project_diagnostics(project, project_file);
    let _fonts = collect_fonts(project, &mut diagnostics);
    let _plugins = collect_plugins_impl(project, None, &mut diagnostics, false);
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
        "scene_hash": scene_hash_unchecked(&project.scene)?,
        "file_size_bytes": file_size,
        "session": session,
        "checkpoints": checkpoints,
    }))
}

/// Content hash for a scene already validated while loading the project.
fn scene_hash_unchecked(scene: &Scene) -> Result<String, ErrorInfo> {
    let bytes = serde_json::to_vec(scene).map_err(|error| {
        scene_error(ninocut_scene::SceneError::Serialization {
            message: error.to_string(),
        })
    })?;
    Ok(ninocut_scene::ContentHash::of(&bytes).to_hex())
}

fn metadata_value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn metadata_summary(metadata: Option<&BTreeMap<String, Value>>) -> Value {
    let Some(metadata) = metadata else {
        return Value::Null;
    };
    let total = metadata.len();
    let mut entries = Vec::new();
    let mut truncated = false;
    for (key, value) in metadata {
        if entries.len() >= MAX_CONTEXT_METADATA_ENTRIES {
            truncated = true;
            break;
        }
        let size_bytes = serde_json::to_vec(value)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        if size_bytes > MAX_CONTEXT_METADATA_VALUE_BYTES {
            truncated = true;
            entries.push(json!({
                "key": key,
                "value_type": metadata_value_type(value),
                "size_bytes": size_bytes,
                "truncated": true,
            }));
        } else {
            entries.push(json!({
                "key": key,
                "value_type": metadata_value_type(value),
                "size_bytes": size_bytes,
                "value": value,
            }));
        }
    }
    json!({
        "entry_count": total,
        "returned": entries.len(),
        "truncated": truncated,
        "entries": entries,
    })
}

fn build_payload(
    project_file: &Path,
    project: &Project,
    session_id: Option<&str>,
    focus: Option<&NodeId>,
) -> Result<Value, ErrorInfo> {
    let mut hash_cache = AssetHashCache::new();
    let (mut diagnostics, asset_metadata, probes) = match focus {
        Some(id) => {
            let node = project.scene.node(id).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                )
            })?;
            focused_static_project_diagnostics(project, project_file, id, node.kind.asset())
        }
        None => static_project_diagnostics(project, project_file),
    };
    let font_report = match focus {
        Some(id) => collect_fonts_filtered(project, Some(id), &mut diagnostics),
        None => collect_fonts(project, &mut diagnostics),
    };
    let plugin_report = match focus {
        Some(id) => collect_plugins_impl(project, Some(id), &mut diagnostics, false),
        None => collect_plugins(project, &mut diagnostics),
    };
    let (checkpoints, checkpoint_diagnostic) = checkpoint_summary(project_file);
    if let Some(entry) = checkpoint_diagnostic {
        diagnostics.push(entry);
    }
    let memory_state = memory::load_for_project(project_file);
    for entry in memory::diagnostic_entries(&memory_state) {
        diagnostics.push(entry);
    }
    let template_state = template::load_template_state(project_file, project);
    for entry in template::diagnostic_entries(&template_state) {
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
        "metadata": metadata_summary(project.scene.metadata()),
        "duration": project_duration(project),
        "memory": memory::context_section(&memory_state),
        "template": template::context_section(&template_state),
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
                    let project_dir =
                        project_file.parent().unwrap_or_else(|| Path::new("."));
                    let state = probes
                        .get(asset)
                        .cloned()
                        .unwrap_or_else(|| AssetFileState::probe(project_dir, relative));
                    let references = asset_reference_map_filtered(project, Some(asset));
                    asset_entry_json(
                        project_dir,
                        &asset_metadata,
                        asset,
                        relative,
                        &state,
                        &references,
                        &mut hash_cache,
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
        let related_plugin_entries: Vec<&Value> = plugin_report
            .used
            .iter()
            .filter(|entry| entry["node"].as_str() == Some(id_text.as_str()))
            .collect();
        let related_plugins_total = related_plugin_entries.len();
        let related_plugins: Vec<Value> = related_plugin_entries
            .into_iter()
            .take(MAX_CONTEXT_PLUGIN_USES)
            .cloned()
            .collect();
        let related_plugins_truncated = related_plugins_total > related_plugins.len();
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
            "plugin_effects_total": related_plugins_total,
            "plugin_effects_truncated": related_plugins_truncated,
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
        payload["assets"] = assets_section(
            project,
            project_file,
            &asset_metadata,
            &probes,
            &mut hash_cache,
        );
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
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&raw).map_err(engine_error)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use ninocut_core::{Color, Vec2, Vec3};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn node_id(value: &str) -> NodeId {
        NodeId::new(value).unwrap()
    }

    #[test]
    fn scene_overview_matches_scene_bounds_and_visibility() {
        let mut scene = Scene::new(100.0, 100.0, Color::BLACK).unwrap();
        let mut root = Node::group(node_id("root"));
        root.opacity = 0.8;
        scene.add_node(root).unwrap();
        let mut child = Node::rect(node_id("child"), Vec2::new(10.0, 20.0));
        child.parent = Some(node_id("root"));
        child.transform.position = Vec3::new(5.0, 7.0, 0.0);
        child.opacity = 0.5;
        scene.add_node(child).unwrap();
        let mut hidden = Node::rect(node_id("hidden"), Vec2::new(4.0, 6.0));
        hidden.parent = Some(node_id("child"));
        hidden.visible = false;
        scene.add_node(hidden).unwrap();
        let mut grandchild = Node::rect(node_id("grandchild"), Vec2::new(3.0, 2.0));
        grandchild.parent = Some(node_id("child"));
        grandchild.transform.rotation = Vec3::new(0.0, 0.0, 45.0);
        scene.add_node(grandchild).unwrap();

        let overview = SceneOverview::compute(&scene);
        for id in scene.preorder() {
            let value = node_overview(&scene, &overview, &id).unwrap();
            let world = scene.world_bounds(&id).unwrap();
            let visible_world = scene.visible_world_bounds(&id).unwrap();
            let effective = scene.is_effectively_visible(&id).unwrap();
            assert_eq!(
                value["bounds"]["world"],
                serde_json::to_value(world).unwrap(),
                "world bounds mismatch for {id}"
            );
            assert_eq!(
                value["bounds"]["visible_world"],
                serde_json::to_value(visible_world).unwrap(),
                "visible world bounds mismatch for {id}"
            );
            assert_eq!(value["effective_visible"], json!(effective));
        }
    }

    #[test]
    fn focused_static_diagnostics_match_filtered_full_diagnostics() {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-context-focus-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/bad.png"), b"not a png").unwrap();
        let project_file = root.join("project.json");
        let bad = AssetId::new("bad").unwrap();
        let ghost = AssetId::new("ghost").unwrap();
        let mut project = Project::new("FocusDiag", 64.0, 64.0).unwrap();
        project.assets.insert(bad.clone(), "assets/bad.png".to_string());
        project.assets.insert(ghost, "assets/ghost.png".to_string());
        project
            .scene
            .add_node(Node::rect(node_id("bg"), Vec2::new(10.0, 10.0)))
            .unwrap();
        let picture_id = node_id("picture");
        project
            .scene
            .add_node(Node::new(
                picture_id.clone(),
                NodeKind::image(bad.clone(), Vec2::new(5.0, 5.0)),
            ))
            .unwrap();
        let (full, _, _) = static_project_diagnostics(&project, &project_file);
        let (focused, _, probes) =
            focused_static_project_diagnostics(&project, &project_file, &picture_id, Some(&bad));
        let expected: Vec<Value> = full
            .into_iter()
            .filter(|entry| diagnostic_matches_node(entry, &picture_id, Some(&bad)))
            .collect();
        assert_eq!(focused, expected);
        assert!(probes.contains_key(&bad));
        assert_eq!(probes.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }
}

