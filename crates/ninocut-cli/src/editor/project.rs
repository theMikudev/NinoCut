//! Project inspection, update, validation, save, and HTML state commands.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use ninocut_anim::{AnimValue, AnimationSample, PropertyPath};
use ninocut_core::{AssetId, Color, ErrorCode, ErrorInfo, NodeId};
use ninocut_engine::{
    html_node_has_element, AssetMap, InteractionState, Project, ProjectAssetWarning,
};
use ninocut_scene::{NodeKind, Scene};
use serde_json::{json, Map, Value};

use crate::editor::common::{
    engine_error, finish, load_project, parse_color_arg, parse_frame_rate_arg, parse_node_id,
    project_payload, read_session_text_file, save_project, scene_error, ProjectArg,
};
use crate::editor_cli::ProjectEditArgs;
use crate::output::Output;

const MAX_METADATA_BYTES: u64 = 1024 * 1024;
const SUPPORTED_ASSET_EXTENSIONS: &[&str] = &[
    "png", "gif", "webp", "jpg", "jpeg", "bmp", "dds", "ktx2", "tga", "ico", "cur", "xbm", "xpm", "pcx", "pict", "pct", "dpx", "cin", "emf", "wmf", "xwd", "ras", "sun", "sgi", "rgb", "bw", "rgba", "tif", "tiff", "exr", "hdr", "pic",
    "icns", "avif", "heic", "heif", "qoi", "jxl", "jp2", "j2k", "j2c", "jph", "pnm", "ppm", "pgm", "pbm", "pam", "psd", "glb", "gltf", "mp4", "mkv", "webm", "avi", "mov", "mxf", "apv", "m2v", "mpv", "m1v", "ogv", "ivf", "h264", "hevc", "h265", "ts", "flv",
    "wav", "aiff", "aif", "aifc", "caf", "mp3", "ac3", "ec3", "wv", "flac", "ogg", "oga", "opus", "m4a",
];

pub(crate) fn color_hex(color: Color) -> String {
    let [r, g, b, a] = color.to_srgba8();
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn project_info_value(
    project_file: &Path,
    project: &Project,
) -> Result<Value, ErrorInfo> {
    let animated_nodes = project
        .scene
        .preorder()
        .iter()
        .filter(|id| !project.scene.animations_for(id).is_empty())
        .count();
    let mut clips = 0usize;
    let mut channels = 0usize;
    let mut keyframes = 0usize;
    for id in project.scene.preorder() {
        for clip in project.scene.animations_for(&id) {
            clips += 1;
            channels += clip.channels.len();
            for channel in &clip.channels {
                keyframes += channel.keyframes.len();
            }
        }
    }
    let html_state_nodes = project.html_states.len();
    let html_state_elements = project
        .html_states
        .values()
        .map(|states| states.iter().count())
        .sum::<usize>();
    let html_state_values = project
        .html_states
        .values()
        .flat_map(|states| states.iter())
        .map(|(_, state_set)| state_set.len())
        .sum::<usize>();
    let file_size = std::fs::metadata(project_file).map(|meta| meta.len()).unwrap_or(0);
    let timeline = match &project.timeline {
        Some(timeline) => {
            let timeline_clips: usize = timeline
                .tracks
                .iter()
                .map(|track| track.clips.len())
                .sum();
            json!({
                "exists": true,
                "frame_rate": timeline.frame_rate,
                "duration": timeline.duration,
                "duration_frames": timeline.duration_frames(),
                "in_point": timeline.in_point,
                "out_point": timeline.out_point,
                "tracks": timeline.tracks.len(),
                "clips": timeline_clips,
                "markers": timeline.markers.len(),
            })
        }
        None => json!({ "exists": false }),
    };
    Ok(json!({
        "project": project_file.display().to_string(),
        "name": project.name,
        "schema": project.schema,
        "fps": project.fps,
        "fps_text": format!("{}/{}", project.fps.numerator, project.fps.denominator),
        "width": project.scene.width(),
        "height": project.scene.height(),
        "background": project.scene.background(),
        "background_hex": color_hex(project.scene.background()),
        "metadata": project.scene.metadata(),
        "nodes": project.scene.node_count(),
        "precomps": project.scene.precomp_count(),
        "roots": project.scene.roots().iter().map(ToString::to_string).collect::<Vec<_>>(),
        "masks": project.scene.nodes().map(|node| node.masks.len()).sum::<usize>(),
        "assets": project.assets.len(),
        "animations": {
            "nodes": animated_nodes,
            "clips": clips,
            "channels": channels,
            "keyframes": keyframes,
        },
        "html_states": {
            "nodes": html_state_nodes,
            "elements": html_state_elements,
            "states": html_state_values,
        },
        "timeline": timeline,
        "scene_hash": project.scene.content_hash_hex().map_err(scene_error)?,
        "file_size_bytes": file_size,
    }))
}

fn parse_metadata_object(raw: &str, label: &str) -> Result<BTreeMap<String, Value>, ErrorInfo> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be valid JSON: {error}"),
        )
    })?;
    let Value::Object(object) = value else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be a JSON object"),
        ));
    };
    Ok(object.into_iter().collect())
}

pub(crate) fn diagnostic(
    severity: &str,
    code: &str,
    message: impl Into<String>,
    fields: &[(&str, Value)],
) -> Value {
    let mut object = Map::new();
    object.insert("severity".to_owned(), json!(severity));
    object.insert("code".to_owned(), json!(code));
    object.insert("message".to_owned(), json!(message.into()));
    for (key, value) in fields {
        object.insert((*key).to_owned(), value.clone());
    }
    Value::Object(object)
}

pub(crate) fn safe_relative_asset_path(value: &str) -> bool {
    if value.is_empty() || value.starts_with('/') || value.starts_with('\\') {
        return false;
    }
    let normalized = value.replace('\\', "/");
    normalized.split('/').all(|part| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(':')
    }) && {
        let path = Path::new(value);
        !path.is_absolute()
            && !path.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssetFileProblem {
    NotFile,
    Missing,
}

/// Small static asset metadata retained for context reports after decoding one
/// asset at a time; full pixel/model payloads are dropped immediately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct StaticAssetMetadata {
    pub(crate) dimensions: Option<(u32, u32)>,
    pub(crate) animation: Option<StaticAnimationMetadata>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StaticAnimationMetadata {
    pub(crate) frames: usize,
    pub(crate) delay_count: usize,
    pub(crate) total_duration_ms: u64,
    pub(crate) loop_count: u32,
}

impl StaticAssetMetadata {
    fn from_asset_map(asset_map: &AssetMap, asset: &AssetId) -> Self {
        Self {
            dimensions: asset_map
                .image(asset)
                .map(|frame| (frame.width(), frame.height())),
            animation: asset_map
                .animated_image(asset)
                .map(|animation| StaticAnimationMetadata {
                    frames: animation.frames.len(),
                    delay_count: animation.delays_ms.len(),
                    total_duration_ms: animation.total_duration_ms(),
                    loop_count: animation.loop_count,
                }),
        }
    }
}

/// Cached filesystem metadata for one project asset probe.
#[derive(Clone, Debug)]
pub(crate) struct AssetFileState {
    pub(crate) safe_path: bool,
    pub(crate) contained: bool,
    pub(crate) exists: bool,
    pub(crate) size_bytes: Option<u64>,
    pub(crate) problem: Option<AssetFileProblem>,
}

impl AssetFileState {
    pub(crate) fn probe(project_dir: &Path, relative: &str) -> Self {
        let safe_path = safe_relative_asset_path(relative);
        let contained =
            safe_path && ninocut_engine::asset_path_is_contained(project_dir, relative);
        if !contained {
            return Self {
                safe_path,
                contained: false,
                exists: false,
                size_bytes: None,
                problem: None,
            };
        }
        match std::fs::metadata(project_dir.join(relative)) {
            Ok(metadata) if metadata.is_file() => Self {
                safe_path: true,
                contained: true,
                exists: true,
                size_bytes: Some(metadata.len()),
                problem: None,
            },
            Ok(_) => Self {
                safe_path: true,
                contained: true,
                exists: false,
                size_bytes: None,
                problem: Some(AssetFileProblem::NotFile),
            },
            Err(_) => Self {
                safe_path: true,
                contained: true,
                exists: false,
                size_bytes: None,
                problem: Some(AssetFileProblem::Missing),
            },
        }
    }
}

pub fn update(
    edit: ProjectEditArgs,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    if edit.name.is_none()
        && edit.fps.is_none()
        && edit.width.is_none()
        && edit.height.is_none()
        && edit.background.is_none()
        && edit.metadata.is_none()
        && edit.metadata_file.is_none()
        && !edit.clear_metadata
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "project update requires at least one field flag",
        ));
    }
    let (project_file, mut project) = load_project(project_arg.project, session_id)?;
    if let Some(name) = &edit.name {
        if name.trim().is_empty() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "project name must not be empty",
            ));
        }
        project.name = name.clone();
    }
    if let Some(fps) = &edit.fps {
        project.fps = parse_frame_rate_arg(fps, "project frame rate")?;
    }
    if edit.width.is_some() || edit.height.is_some() {
        let width = edit.width.unwrap_or(project.scene.width());
        let height = edit.height.unwrap_or(project.scene.height());
        project
            .scene
            .set_dimensions(width, height)
            .map_err(scene_error)?;
    }
    if let Some(background) = &edit.background {
        let color = parse_color_arg(background, "background")?;
        project.scene.set_background(color).map_err(scene_error)?;
    }
    if edit.clear_metadata {
        project.scene.set_metadata(None);
    } else if let Some(raw) = &edit.metadata {
        let metadata = parse_metadata_object(raw, "--metadata")?;
        project.scene.set_metadata(Some(metadata));
    } else if let Some(path) = &edit.metadata_file {
        let raw = read_session_text_file(path, session_id, "metadata", MAX_METADATA_BYTES)?;
        let metadata = parse_metadata_object(&raw, "--metadata-file")?;
        project.scene.set_metadata(Some(metadata));
    }
    project.validate().map_err(engine_error)?;
    save_project(&project_file, &project, session_id)?;
    let mut payload = project_info_value(&project_file, &project)?;
    payload["updated"] = json!(true);
    crate::attach_session(&mut payload, session_id);
    finish(
        output,
        "project.update",
        payload,
        format!("updated project `{}`", project.name),
    )
}

pub fn info(project_arg: ProjectArg, session_id: Option<&str>, output: Output) -> Result<(), ErrorInfo> {
    let (project_file, project) = load_project(project_arg.project, session_id)?;
    let mut payload = project_info_value(&project_file, &project)?;
    crate::attach_session(&mut payload, session_id);
    if output.is_json() {
        output.success("project.info", &payload)
    } else {
        println!(
            "project `{}` at {}",
            project.name,
            project_file.display()
        );
        println!(
            "  {}x{} @ {}/{} fps, {} node(s), {} asset(s), {} animation clip(s), timeline={}",
            project.scene.width(),
            project.scene.height(),
            project.fps.numerator,
            project.fps.denominator,
            project.scene.node_count(),
            project.assets.len(),
            payload["animations"]["clips"],
            payload["timeline"]["exists"]
        );
        Ok(())
    }
}

pub fn save(project_arg: ProjectArg, session_id: Option<&str>, output: Output) -> Result<(), ErrorInfo> {
    let (project_file, project) = load_project(project_arg.project, session_id)?;
    project.validate().map_err(engine_error)?;
    save_project(&project_file, &project, session_id)?;
    let file_size = std::fs::metadata(&project_file).map(|meta| meta.len()).unwrap_or(0);
    let mut payload = project_payload(&project_file, session_id);
    payload["saved"] = json!(true);
    payload["nodes"] = json!(project.scene.node_count());
    payload["assets"] = json!(project.assets.len());
    payload["scene_hash"] = json!(project.scene.content_hash_hex().map_err(scene_error)?);
    payload["file_size_bytes"] = json!(file_size);
    finish(
        output,
        "project.save",
        payload,
        format!("saved project {} ({} bytes)", project_file.display(), file_size),
    )
}

fn visit_structure(
    scene: &Scene,
    id: &NodeId,
    depth: usize,
    max_depth: &mut usize,
    leaf_count: &mut usize,
) {
    *max_depth = (*max_depth).max(depth);
    let children = scene.children(id).unwrap_or(&[]);
    if children.is_empty() {
        *leaf_count += 1;
        return;
    }
    for child in children {
        visit_structure(scene, child, depth + 1, max_depth, leaf_count);
    }
}

fn count_effective_visible_nodes(
    scene: &Scene,
    samples: &BTreeMap<NodeId, AnimationSample>,
) -> usize {
    fn visit(
        scene: &Scene,
        id: &NodeId,
        parent_visible: bool,
        parent_opacity: f32,
        samples: &BTreeMap<NodeId, AnimationSample>,
    ) -> usize {
        let Some(source) = scene.node(id) else {
            return 0;
        };
        // Only these two sampled channels affect effective visibility; extract
        // them directly instead of cloning and applying the full node per frame.
        let mut opacity = source.opacity;
        let mut visible = source.visible;
        if let Some(sample) = samples.get(id) {
            if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::Opacity) {
                opacity = *value;
            }
            if let Some(AnimValue::Bool { value }) = sample.get(&PropertyPath::Visible) {
                visible = *value;
            }
        }
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let effective_opacity = (parent_opacity * opacity).clamp(0.0, 1.0);
        let effective_visible = parent_visible && visible && effective_opacity > 0.0;
        let mut count = usize::from(effective_visible);
        for child in scene.children(id).unwrap_or(&[]) {
            count += visit(scene, child, effective_visible, effective_opacity, samples);
        }
        count
    }
    let mut total = 0usize;
    for root in scene.roots() {
        total += visit(scene, root, true, 1.0, samples);
    }
    total
}

/// Collect the same static project diagnostics used by `project validate` for
/// an already validated project document, plus the loaded still-image/model
/// asset map used for cheap dimension reporting and cached file probes.
/// Purely read-only.
pub(crate) fn static_project_diagnostics(
    project: &Project,
    project_file: &Path,
) -> (
    Vec<Value>,
    BTreeMap<AssetId, StaticAssetMetadata>,
    BTreeMap<AssetId, AssetFileState>,
) {
    static_project_diagnostics_filtered(project, project_file, None)
}

/// Focused variant that computes only diagnostics relevant to one node/id or
/// its related asset and decodes only that asset.
pub(crate) fn focused_static_project_diagnostics(
    project: &Project,
    project_file: &Path,
    focus_node: &NodeId,
    focus_asset: Option<&AssetId>,
) -> (
    Vec<Value>,
    BTreeMap<AssetId, StaticAssetMetadata>,
    BTreeMap<AssetId, AssetFileState>,
) {
    static_project_diagnostics_filtered(project, project_file, Some((focus_node, focus_asset)))
}

fn static_project_diagnostics_filtered(
    project: &Project,
    project_file: &Path,
    focus: Option<(&NodeId, Option<&AssetId>)>,
) -> (
    Vec<Value>,
    BTreeMap<AssetId, StaticAssetMetadata>,
    BTreeMap<AssetId, AssetFileState>,
) {
    let mut diagnostics = Vec::new();
    let project_dir = project_file.parent().unwrap_or_else(|| Path::new("."));
    let focus_node_text = focus.map(|(node, _)| node.to_string());
    let focus_asset = focus.and_then(|(_, asset)| asset);
    let focus_asset_text = focus_asset.map(ToString::to_string);
    let matches_focus = |entry: &Value| -> bool {
        if focus.is_none() {
            return true;
        }
        if let (Some(node), Some(entry_node)) = (
            focus_node_text.as_deref(),
            entry.get("node").and_then(Value::as_str),
        ) {
            if node == entry_node {
                return true;
            }
        }
        if let (Some(asset), Some(entry_asset)) = (
            focus_asset_text.as_deref(),
            entry.get("asset").and_then(Value::as_str),
        ) {
            if asset == entry_asset {
                return true;
            }
        }
        false
    };
    let mut referenced = if focus.is_none() {
        project.scene.asset_ids()
    } else {
        BTreeSet::new()
    };
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    if focus.is_none() {
                        referenced.insert(asset.clone());
                    }
                    if !project.assets.contains_key(asset) {
                        let entry = diagnostic(
                            "error",
                            "missing_asset_mapping",
                            format!(
                                "timeline clip `{}` on track `{}` references unmapped asset `{asset}`",
                                clip.id, track.id
                            ),
                            &[
                                ("asset", json!(asset.to_string())),
                                ("track", json!(track.id.to_string())),
                                ("clip", json!(clip.id.to_string())),
                            ],
                        );
                        if matches_focus(&entry) {
                            diagnostics.push(entry);
                        }
                    }
                }
            }
        }
    }
    for reference in project.scene.asset_references() {
        if !project.assets.contains_key(&reference.asset) {
            let mut data = vec![
                ("asset", json!(reference.asset.to_string())),
                ("node", json!(reference.node.to_string())),
                ("usage", json!(reference.usage)),
            ];
            if let Some(precomp) = &reference.precomp {
                data.push(("precomp", json!(precomp.to_string())));
            }
            let message = match &reference.precomp {
                Some(precomp) => format!(
                    "precomp `{precomp}` node `{}` references unmapped asset `{}`",
                    reference.node, reference.asset
                ),
                None => format!(
                    "node `{}` references unmapped asset `{}`",
                    reference.node, reference.asset
                ),
            };
            let entry = diagnostic("error", "missing_asset_mapping", message, &data);
            if matches_focus(&entry) {
                diagnostics.push(entry);
            }
        }
    }
    let asset_entries: Vec<(&AssetId, &String)> = match focus_asset {
        Some(asset) => project.assets.get_key_value(asset).into_iter().collect(),
        None if focus.is_none() => project.assets.iter().collect(),
        None => Vec::new(),
    };
    let mut missing_assets = BTreeSet::new();
    let mut rejected_assets = BTreeSet::new();
    let mut probes: BTreeMap<AssetId, AssetFileState> = BTreeMap::new();
    let mut probe_cache: BTreeMap<String, AssetFileState> = BTreeMap::new();
    for (asset, relative) in asset_entries {
        let state = probe_cache
            .entry(relative.clone())
            .or_insert_with(|| AssetFileState::probe(project_dir, relative))
            .clone();
        probes.insert(asset.clone(), state.clone());
        if !state.safe_path {
            rejected_assets.insert(asset.to_string());
            let entry = diagnostic(
                "error",
                "invalid_asset_path",
                format!("asset `{asset}` uses an unsafe relative path `{relative}`"),
                &[("asset", json!(asset.to_string())), ("path", json!(relative))],
            );
            if matches_focus(&entry) {
                diagnostics.push(entry);
            }
            continue;
        }
        if !state.contained {
            rejected_assets.insert(asset.to_string());
            let entry = diagnostic(
                "error",
                "asset_path_escapes_project",
                format!(
                    "asset `{asset}` resolves through a symlink outside the project directory: {relative}"
                ),
                &[("asset", json!(asset.to_string())), ("path", json!(relative))],
            );
            if matches_focus(&entry) {
                diagnostics.push(entry);
            }
            continue;
        }
        let extension = Path::new(relative)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !SUPPORTED_ASSET_EXTENSIONS.contains(&extension.as_str()) {
            let entry = diagnostic(
                "error",
                "unsupported_asset_extension",
                format!(
                    "asset `{asset}` has unsupported extension `{extension}`; expected png, gif, webp, jpg, jpeg, bmp, dds, ktx2, tga, ico, cur, xbm, xpm, pcx, pict, pct, dpx, cin, emf, wmf, xwd, ras, sun, sgi, rgb, bw, rgba, tif, tiff, exr, hdr, pic, icns, avif, heic, heif, qoi, jxl, jp2, j2k, j2c, jph, pnm, ppm, pgm, pbm, pam, psd, glb, gltf, mp4, mkv, webm, avi, mov, mxf, apv, m2v, mpv, m1v, ogv, ivf, h264, hevc, h265, ts, flv, wav, aiff, aif, aifc, caf, mp3, ac3, ec3, wv, flac, ogg, oga, opus, or m4a"
                ),
                &[("asset", json!(asset.to_string())), ("path", json!(relative))],
            );
            if matches_focus(&entry) {
                diagnostics.push(entry);
            }
        }
        let path = project_dir.join(relative);
        match state.problem {
            Some(AssetFileProblem::NotFile) => {
                missing_assets.insert(asset.to_string());
                let entry = diagnostic(
                    "error",
                    "asset_not_file",
                    format!("asset `{asset}` path is not a regular file: {}", path.display()),
                    &[("asset", json!(asset.to_string())), ("path", json!(relative))],
                );
                if matches_focus(&entry) {
                    diagnostics.push(entry);
                }
            }
            Some(AssetFileProblem::Missing) => {
                missing_assets.insert(asset.to_string());
                let entry = diagnostic(
                    "error",
                    "missing_asset_file",
                    format!("asset `{asset}` file does not exist: {}", path.display()),
                    &[("asset", json!(asset.to_string())), ("path", json!(relative))],
                );
                if matches_focus(&entry) {
                    diagnostics.push(entry);
                }
            }
            None => {}
        }
    }
    // Decode one asset at a time and retain only the tiny metadata summary.
    // The full image/model map is dropped before moving to the next asset so
    // large projects do not hold every decoded payload simultaneously.
    let mut assets: BTreeMap<AssetId, StaticAssetMetadata> = BTreeMap::new();
    let mut asset_warnings: Vec<ProjectAssetWarning> = Vec::new();
    let mut metadata_cache: BTreeMap<PathBuf, StaticAssetMetadata> = BTreeMap::new();
    for (asset, relative) in &project.assets {
        if let Some(focused) = focus_asset {
            if focused != asset {
                continue;
            }
        } else if focus.is_some() {
            continue;
        }
        let Some(state) = probes.get(asset) else {
            continue;
        };
        if !state.safe_path || !state.contained || !state.exists {
            continue;
        }
        let extension = Path::new(relative)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !SUPPORTED_ASSET_EXTENSIONS.contains(&extension.as_str()) {
            continue;
        }
        if matches!(
            extension.as_str(),
            "mp4"
                | "mkv"
                | "webm"
                | "avi"
                | "mov"
                | "mxf"
                | "apv"
                | "m1v"
                | "m2v"
                | "mpv"
                | "ogv"
                | "ivf"
                | "h264"
                | "hevc"
                | "h265"
                | "ts"
                | "flv"
                | "wav"
                | "aiff"
                | "aif"
                | "aifc"
                | "caf"
                | "mp3"
                | "ac3"
                | "ec3"
                | "wv"
                | "flac"
                | "ogg"
                | "oga"
                | "opus"
                | "m4a"
        ) {
            // Media is resolved lazily during rendering; no static decode.
            continue;
        }
        let path = project_dir.join(relative);
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if let Some(cached) = metadata_cache.get(&canonical) {
            assets.insert(asset.clone(), cached.clone());
            continue;
        }
        let (asset_map, warning) = project.load_asset(asset, project_dir);
        if let Some(warning) = warning {
            asset_warnings.push(warning);
            continue;
        }
        let metadata = StaticAssetMetadata::from_asset_map(&asset_map, asset);
        metadata_cache.insert(canonical, metadata.clone());
        assets.insert(asset.clone(), metadata);
    }
    for warning in asset_warnings {
        if missing_assets.contains(&warning.asset) || rejected_assets.contains(&warning.asset) {
            continue;
        }
        let Some(_relative) = project
            .assets
            .iter()
            .find(|(asset, _)| asset.as_str() == warning.asset)
            .map(|(_, relative)| relative)
        else {
            continue;
        };
        if warning.message.contains("unsupported asset type") {
            continue;
        }
        let entry = diagnostic(
            "error",
            "invalid_asset_content",
            warning.message,
            &[("asset", json!(warning.asset))],
        );
        if matches_focus(&entry) {
            diagnostics.push(entry);
        }
    }
    if focus.is_none() {
        let mut paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (asset, relative) in &project.assets {
            paths
                .entry(relative.clone())
                .or_default()
                .push(asset.to_string());
        }
        for (relative, assets) in paths {
            if assets.len() > 1 {
                diagnostics.push(diagnostic(
                    "warning",
                    "shared_asset_path",
                    format!("multiple asset ids map to `{relative}`"),
                    &[("path", json!(relative)), ("assets", json!(assets))],
                ));
            }
        }
        for (asset, relative) in &project.assets {
            if !referenced.contains(asset) {
                diagnostics.push(diagnostic(
                    "warning",
                    "unused_asset",
                    format!("asset `{asset}` is not referenced by scene nodes or timeline clips"),
                    &[("asset", json!(asset.to_string())), ("path", json!(relative))],
                ));
            }
        }
    }
    (diagnostics, assets, probes)
}
fn read_project_text_for_validate(path: &Path) -> Result<String, ErrorInfo> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| ErrorInfo::io("read project file", error))?;
    let max = ninocut_engine::MAX_PROJECT_JSON_BYTES as u64;
    if metadata.len() > max {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("project file is larger than {max} bytes: {}", path.display()),
        ));
    }
    let file = std::fs::File::open(path)
        .map_err(|error| ErrorInfo::io("read project file", error))?;
    let mut text = String::new();
    file.take(max.saturating_add(1))
        .read_to_string(&mut text)
        .map_err(|error| ErrorInfo::io("read project file", error))?;
    if text.len() as u64 > max {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("project file is larger than {max} bytes: {}", path.display()),
        ));
    }
    Ok(text)
}

pub fn validate(
    project_arg: ProjectArg,
    stats: bool,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw = read_project_text_for_validate(&project_file)?;
    let mut diagnostics = Vec::new();
    // Happy path parses the project exactly once. Only failure paths re-read
    // the raw JSON value to reproduce the detailed malformed/schema diagnostics.
    let project = match Project::from_json(&raw) {
        Ok(project) => {
            for (asset, relative) in &project.assets {
                if !safe_relative_asset_path(relative) {
                    diagnostics.push(diagnostic(
                        "error",
                        "invalid_asset_path",
                        format!("asset `{asset}` must use a relative path inside the project"),
                        &[("asset", json!(asset)), ("path", json!(relative))],
                    ));
                }
            }
            Some(project)
        }
        Err(direct_error) => {
            let parsed: Result<Value, _> = serde_json::from_str(&raw);
            match parsed {
                Err(error) => {
                    diagnostics.push(diagnostic(
                        "error",
                        "invalid_json",
                        format!("invalid project JSON: {error}"),
                        &[],
                    ));
                    None
                }
                Ok(value) => {
                    let schema = value
                        .get("schema")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if schema != ninocut_engine::PROJECT_SCHEMA {
                        diagnostics.push(diagnostic(
                            "error",
                            "unsupported_schema",
                            format!(
                                "unsupported project schema `{schema}`; expected `{}`",
                                ninocut_engine::PROJECT_SCHEMA
                            ),
                            &[("schema", json!(schema))],
                        ));
                        None
                    } else {
                        if let Some(assets) = value.get("assets").and_then(Value::as_object) {
                            for (asset, relative) in assets {
                                if let Some(relative) = relative.as_str() {
                                    if !safe_relative_asset_path(relative) {
                                        diagnostics.push(diagnostic(
                                            "error",
                                            "invalid_asset_path",
                                            format!(
                                                "asset `{asset}` must use a relative path inside the project"
                                            ),
                                            &[
                                                ("asset", json!(asset)),
                                                ("path", json!(relative)),
                                            ],
                                        ));
                                    }
                                }
                            }
                        }
                        let message = direct_error.to_string();
                        let code = if message.contains("scene error") {
                            "invalid_scene"
                        } else if message.contains("timeline") {
                            "invalid_timeline"
                        } else {
                            "invalid_project"
                        };
                        diagnostics.push(diagnostic("error", code, message, &[]));
                        None
                    }
                }
            }
        }
    };
    let mut stats_payload: Option<Value> = None;
    if let Some(project) = project {
        let (project_diagnostics, _assets, _probes) =
            static_project_diagnostics(&project, &project_file);
        diagnostics.extend(project_diagnostics);
        if stats {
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
            let mut root_count = 0usize;
            let mut leaf_count = 0usize;
            let mut max_depth = 0usize;
            for root in project.scene.roots() {
                root_count += 1;
                visit_structure(&project.scene, root, 1, &mut max_depth, &mut leaf_count);
            }
            let mut invisible_nodes = 0usize;
            let mut animated_nodes = 0usize;
            let mut effect_count = 0usize;
            let mut mask_count = 0usize;
            let mut clips = 0usize;
            let mut channels = 0usize;
            let mut keyframes = 0usize;
            let mut modifiers = 0usize;
            for node_id in project.scene.preorder() {
                let Some(node) = project.scene.node(&node_id) else {
                    continue;
                };
                if !node.visible {
                    invisible_nodes += 1;
                }
                effect_count += node.effects.len();
                mask_count += node.masks.len();
                let animations = project.scene.animations_for(&node_id);
                if !animations.is_empty() {
                    animated_nodes += 1;
                }
                for clip in animations {
                    clips += 1;
                    for channel in &clip.channels {
                        channels += 1;
                        keyframes += channel.keyframes.len();
                        modifiers += channel.modifiers.len();
                    }
                }
            }
            let referenced_assets = referenced
                .iter()
                .filter(|asset| project.assets.contains_key(*asset))
                .count();
            let unused_assets: Vec<String> = project
                .assets
                .keys()
                .filter(|asset| !referenced.contains(*asset))
                .map(|asset| asset.to_string())
                .collect();
            let mut missing_from_diagnostics = BTreeSet::new();
            for entry in &diagnostics {
                let code = entry["code"].as_str().unwrap_or_default();
                if matches!(
                    code,
                    "missing_asset_file" | "asset_not_file" | "missing_asset_mapping"
                ) {
                    if let Some(asset) = entry["asset"].as_str() {
                        missing_from_diagnostics.insert(asset.to_string());
                    }
                }
            }
            let mut stats_value = json!({
                "node_count": project.scene.node_count(),
                "root_count": root_count,
                "max_depth": max_depth,
                "leaf_count": leaf_count,
                "invisible_nodes": invisible_nodes,
                "animated_nodes": animated_nodes,
                "clips": clips,
                "channels": channels,
                "keyframes": keyframes,
                "modifiers": modifiers,
                "effect_count": effect_count,
                "mask_count": mask_count,
                "asset_count": project.assets.len(),
                "referenced_assets": referenced_assets,
                "unused_assets": unused_assets,
                "missing_assets": missing_from_diagnostics.into_iter().collect::<Vec<_>>(),
            });
            if let Some(timeline) = &project.timeline {
                let total_frames = timeline.duration_frames();
                const MAX_ACTIVE_FRAMES: u64 = 100_000;
                let sample_frames = total_frames.min(MAX_ACTIVE_FRAMES);
                let mut active_nodes_per_frame = Vec::with_capacity(sample_frames as usize);
                for frame in 0..sample_frames {
                    let time = ninocut_core::Time::from_frames(frame, timeline.frame_rate);
                    let samples = project
                        .scene
                        .evaluate_scene_animations(time)
                        .map_err(scene_error)?;
                    active_nodes_per_frame
                        .push(count_effective_visible_nodes(&project.scene, &samples));
                }
                stats_value["timeline_frames"] = json!(total_frames);
                stats_value["active_nodes_per_frame"] = json!(active_nodes_per_frame);
                stats_value["active_nodes_truncated"] = json!(total_frames > MAX_ACTIVE_FRAMES);
            }
            stats_payload = Some(stats_value);
        }
    }
    let errors = diagnostics
        .iter()
        .filter(|entry| entry["severity"] == "error")
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|entry| entry["severity"] == "warning")
        .count();
    let valid = errors == 0;
    let mut payload = project_payload(&project_file, session_id);
    payload["valid"] = json!(valid);
    payload["errors"] = json!(errors);
    payload["warnings"] = json!(warnings);
    payload["diagnostics"] = json!(diagnostics);
    if stats {
        payload["stats"] = stats_payload.unwrap_or(Value::Null);
    }
    if output.is_json() {
        output.success("project.validate", &payload)
    } else if diagnostics.is_empty() {
        println!("project is valid: {}", project_file.display());
        Ok(())
    } else {
        println!(
            "project {} ({} error(s), {} warning(s))",
            if valid { "valid" } else { "invalid" },
            errors,
            warnings
        );
        for entry in diagnostics {
            println!(
                "  [{}] {}: {}",
                entry["severity"].as_str().unwrap_or("?"),
                entry["code"].as_str().unwrap_or("?"),
                entry["message"].as_str().unwrap_or("")
            );
        }
        Ok(())
    }
}

pub fn state(
    node: Option<String>,
    element: Option<String>,
    state: Option<String>,
    clear: bool,
    list: bool,
    project: Option<PathBuf>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    if list {
        if clear {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--list conflicts with --clear",
            ));
        }
        let (project_file, project) = load_project(project, session_id)?;
        let node_filter = match &node {
            Some(node) => {
                let id = parse_node_id(node)?;
                let Some(scene_node) = project.scene.node(&id) else {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("scene node `{id}` does not exist"),
                    ));
                };
                if !matches!(scene_node.kind, NodeKind::Html { .. }) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("node `{id}` is not an HTML node"),
                    ));
                }
                Some(id)
            }
            None => None,
        };
        let state_filter = match &state {
            Some(value) => Some(InteractionState::parse(value).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown interaction state `{value}`; use hover, focus, or active"),
                )
            })?),
            None => None,
        };
        let mut entries = Vec::new();
        for (node_id, forced) in &project.html_states {
            if let Some(filter) = &node_filter {
                if node_id != filter {
                    continue;
                }
            }
            for (element_id, states) in forced.iter() {
                if let Some(filter) = &element {
                    if element_id != filter {
                        continue;
                    }
                }
                let mut names = Vec::new();
                for candidate in states.iter() {
                    if let Some(filter) = state_filter {
                        if candidate != filter {
                            continue;
                        }
                    }
                    names.push(candidate.as_str());
                }
                if !names.is_empty() {
                    entries.push(json!({
                        "node": node_id.to_string(),
                        "element": element_id,
                        "states": names,
                    }));
                }
            }
        }
        let count = entries.len();
        let mut payload = project_payload(&project_file, session_id);
        payload["entries"] = json!(entries);
        payload["count"] = json!(count);
        payload["states"] = serde_json::to_value(&project.html_states).map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, format!("serialize html states: {error}"))
        })?;
        if output.is_json() {
            output.success("project.state", &payload)
        } else if entries.is_empty() {
            println!("no forced HTML states");
            Ok(())
        } else {
            for entry in &entries {
                let names: Vec<&str> = entry["states"]
                    .as_array()
                    .map(|items| items.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                println!(
                    "node `{}` element `{}`: {}",
                    entry["node"].as_str().unwrap_or("?"),
                    entry["element"].as_str().unwrap_or("?"),
                    names.join(", ")
                );
            }
            Ok(())
        }
    } else {
        let node_name = node.ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--node is required unless --list is used",
            )
        })?;
        let element = element.ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--element is required unless --list is used",
            )
        })?;
        if !clear && state.is_none() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "a state is required unless --clear or --list is used",
            ));
        }
        let (project_file, mut project) = load_project(project, session_id)?;
        let node_id = parse_node_id(&node_name)?;
        let Some(scene_node) = project.scene.node(&node_id) else {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!("scene node `{node_name}` does not exist"),
            ));
        };
        if !matches!(scene_node.kind, NodeKind::Html { .. }) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("node `{node_name}` is not an HTML node"),
            ));
        }
        let parsed_state = match state {
            Some(value) => Some(InteractionState::parse(&value).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown interaction state `{value}`; use hover, focus, or active"),
                )
            })?),
            None => None,
        };
        let changed = if clear {
            project.clear_html_state(&node_id, &element, parsed_state)
        } else {
            let parsed_state = parsed_state.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "a state is required unless --clear is used",
                )
            })?;
            if !html_node_has_element(&project.scene, &node_id, &element).map_err(engine_error)? {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("element `{element}` was not found in HTML node `{node_name}`"),
                ));
            }
            project
                .force_html_state(&node_id, &element, parsed_state)
                .map_err(engine_error)?
        };
        save_project(&project_file, &project, session_id)?;
        let forced_elements = project
            .html_states
            .values()
            .map(|states| states.len())
            .sum::<usize>();
        let states = serde_json::to_value(&project.html_states).map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, format!("serialize html states: {error}"))
        })?;
        let mut payload = project_payload(&project_file, session_id);
        payload["node"] = json!(node_id.to_string());
        payload["element"] = json!(element);
        payload["state"] = json!(parsed_state.map(InteractionState::as_str));
        payload["cleared"] = json!(clear);
        payload["changed"] = json!(changed);
        payload["elements"] = json!(forced_elements);
        payload["states"] = states;
        if output.is_json() {
            output.success("project.state", &payload)
        } else {
            let action = if clear { "cleared" } else { "forced" };
            let state_text = parsed_state.map_or_else(
                || "all states".to_string(),
                |state| state.as_str().to_string(),
            );
            println!(
                "{} {} on element `{element}` in node `{node_id}` ({} element(s) with forced states)",
                action, state_text, forced_elements
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ninocut_core::Vec2;
    use ninocut_scene::Node;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn visibility_stats_extract_only_animated_opacity_and_visible() {
        let mut scene = Scene::new(64.0, 64.0, Color::BLACK).unwrap();
        let root_id = NodeId::new("root").unwrap();
        let child_id = NodeId::new("child").unwrap();
        scene.add_node(Node::rect(root_id.clone(), Vec2::new(10.0, 10.0))).unwrap();
        let mut child = Node::rect(child_id.clone(), Vec2::new(4.0, 4.0));
        child.parent = Some(root_id.clone());
        scene.add_node(child).unwrap();

        let mut samples = BTreeMap::new();
        assert_eq!(count_effective_visible_nodes(&scene, &samples), 2);

        let mut root_sample = AnimationSample::default();
        root_sample.insert(PropertyPath::Opacity, AnimValue::scalar(0.5));
        samples.insert(root_id.clone(), root_sample);
        assert_eq!(count_effective_visible_nodes(&scene, &samples), 2);

        let mut child_sample = AnimationSample::default();
        child_sample.insert(PropertyPath::Opacity, AnimValue::scalar(0.0));
        samples.insert(child_id, child_sample);
        assert_eq!(count_effective_visible_nodes(&scene, &samples), 1);

        let mut hidden_root = AnimationSample::default();
        hidden_root.insert(PropertyPath::Visible, AnimValue::boolean(false));
        samples.insert(root_id, hidden_root);
        assert_eq!(count_effective_visible_nodes(&scene, &samples), 0);
    }

    #[test]
    fn bounded_project_read_rejects_oversized_before_reading() {
        let root = temp_dir("bounded");
        let path = root.join("project.json");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.set_len(ninocut_engine::MAX_PROJECT_JSON_BYTES as u64 + 1)
            .unwrap();
        drop(file);
        let error = read_project_text_for_validate(&path).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("larger than"));
        let missing = read_project_text_for_validate(&root.join("missing.json")).unwrap_err();
        assert_eq!(missing.code, ErrorCode::Io);
        let _ = std::fs::remove_dir_all(root);
    }
}
