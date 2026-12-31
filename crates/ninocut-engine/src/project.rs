//! Portable project documents wrapping a scene, frame rate, and asset map.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::{AssetId, Color, FrameRate, NodeId};
use ninocut_html::{ForcedStates, InteractionState};
use ninocut_scene::{NodeKind, Scene};
use serde::{Deserialize, Serialize};

use crate::assets::AssetMap;
use crate::{EngineError, EngineResult};

pub const PROJECT_SCHEMA: &str = "ninocut.project/v1";

/// Maximum serialized project JSON document size, including the trailing newline.
pub const MAX_PROJECT_JSON_BYTES: usize = 64 * 1024 * 1024;

static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub schema: String,
    pub name: String,
    pub fps: FrameRate,
    pub scene: Scene,
    #[serde(default)]
    pub assets: BTreeMap<AssetId, String>,
    /// Forced CSS interaction states for HTML nodes, keyed by HTML scene node
    /// id and then by DOM element id. Omitted from JSON when empty.
    ///
    /// Rendering honors the map through
    /// [`SceneRenderer::render_with_states`](crate::SceneRenderer::render_with_states).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub html_states: BTreeMap<NodeId, ForcedStates>,
    /// Optional media timeline layered on top of the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<ninocut_anim::Timeline>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectAssetWarning {
    pub asset: String,
    pub message: String,
}

impl Project {
    pub fn new(name: impl Into<String>, width: f32, height: f32) -> EngineResult<Self> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(EngineError::invalid("project name must not be empty"));
        }
        Ok(Self {
            schema: PROJECT_SCHEMA.to_string(),
            name,
            fps: FrameRate::new(30, 1)?,
            scene: Scene::new(width, height, Color::BLACK)?,
            assets: BTreeMap::new(),
            html_states: BTreeMap::new(),
            timeline: None,
        })
    }

    pub fn load(path: &Path) -> EngineResult<Self> {
        let raw = std::fs::read_to_string(path)?;
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &str) -> EngineResult<Self> {
        let project: Self = serde_json::from_str(raw).map_err(|error| {
            EngineError::invalid(format!("invalid project JSON: {error}"))
        })?;
        project.validate()?;
        Ok(project)
    }

    pub fn validate(&self) -> EngineResult<()> {
        if self.schema != PROJECT_SCHEMA {
            return Err(EngineError::invalid(format!(
                "unsupported project schema `{}`",
                self.schema
            )));
        }
        if self.name.trim().is_empty() {
            return Err(EngineError::invalid("project name must not be empty"));
        }
        if self.fps.numerator == 0 || self.fps.denominator == 0 {
            return Err(EngineError::invalid("project frame rate must be positive"));
        }
        self.scene.validate()?;
        if let Some(timeline) = &self.timeline {
            timeline
                .validate()
                .map_err(|error| EngineError::invalid(format!("invalid project timeline: {error}")))?;
        }
        for (asset, path) in &self.assets {
            if !valid_relative_asset_path(path) {
                return Err(EngineError::invalid(format!(
                    "asset `{asset}` must use a relative path inside the project"
                )));
            }
        }
        for (node, forced) in &self.html_states {
            let Some(scene_node) = self.scene.node(node) else {
                return Err(EngineError::invalid(format!(
                    "html_states references missing scene node `{node}`"
                )));
            };
            if !matches!(scene_node.kind, NodeKind::Html { .. }) {
                return Err(EngineError::invalid(format!(
                    "html_states node `{node}` is not an HTML node"
                )));
            }
            for (element, states) in forced.iter() {
                if element.trim().is_empty() {
                    return Err(EngineError::invalid(format!(
                        "html_states for `{node}` contains an empty element id"
                    )));
                }
                if states.is_empty() {
                    return Err(EngineError::invalid(format!(
                        "html_states for `{node}` element `{element}` has no states"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Forced CSS interaction states declared for one HTML node.
    #[must_use]
    pub fn html_states_for(&self, node: &NodeId) -> Option<&ForcedStates> {
        self.html_states.get(node)
    }

    /// Force one CSS interaction state on an element inside an HTML node.
    ///
    /// The node must exist and be an HTML node. The element id is the DOM `id`
    /// attribute or the `html:` scene id; callers validate existence with
    /// [`crate::html_node_has_element`]. Returns whether the state was newly
    /// added.
    pub fn force_html_state(
        &mut self,
        node: &NodeId,
        element: impl Into<String>,
        state: InteractionState,
    ) -> EngineResult<bool> {
        let element = element.into();
        if element.trim().is_empty() {
            return Err(EngineError::invalid("element id must not be empty"));
        }
        let scene_node = self
            .scene
            .node(node)
            .ok_or_else(|| EngineError::invalid(format!("missing HTML node `{node}`")))?;
        if !matches!(scene_node.kind, NodeKind::Html { .. }) {
            return Err(EngineError::invalid(format!(
                "node `{node}` is not an HTML node"
            )));
        }
        Ok(self
            .html_states
            .entry(node.clone())
            .or_default()
            .insert_state(element, state))
    }

    /// Clear a forced state, or every forced state for the element when
    /// `state` is `None`.
    ///
    /// Empty maps are dropped, so a cleared project serializes without
    /// `html_states`. Returns whether anything changed.
    pub fn clear_html_state(
        &mut self,
        node: &NodeId,
        element: &str,
        state: Option<InteractionState>,
    ) -> bool {
        let Some(node_states) = self.html_states.get_mut(node) else {
            return false;
        };
        let changed = match state {
            Some(state) => node_states.remove_state(element, state),
            None => node_states.remove(element).is_some(),
        };
        let empty = node_states.is_empty();
        if empty {
            self.html_states.remove(node);
        }
        changed
    }

    /// Drop forced HTML-state entries that no longer target a valid HTML
    /// scene node or contain empty element/state keys. Valid entries for
    /// unrelated nodes are preserved. Returns whether anything changed.
    pub fn reconcile_html_states(&mut self) -> bool {
        let mut changed = false;
        let node_ids: Vec<NodeId> = self.html_states.keys().cloned().collect();
        for node_id in node_ids {
            let valid_node = self
                .scene
                .node(&node_id)
                .is_some_and(|node| matches!(node.kind, NodeKind::Html { .. }));
            if !valid_node {
                self.html_states.remove(&node_id);
                changed = true;
                continue;
            }
            let needs_cleanup = self.html_states.get(&node_id).is_some_and(|forced| {
                forced.is_empty()
                    || forced
                        .iter()
                        .any(|(element, states)| element.trim().is_empty() || states.is_empty())
            });
            if needs_cleanup {
                let mut cleaned = ForcedStates::new();
                if let Some(forced) = self.html_states.get(&node_id) {
                    for (element, states) in forced.iter() {
                        if element.trim().is_empty() || states.is_empty() {
                            continue;
                        }
                        cleaned.insert(element.to_string(), states.clone());
                    }
                }
                if cleaned.is_empty() {
                    self.html_states.remove(&node_id);
                } else {
                    self.html_states.insert(node_id, cleaned);
                }
                changed = true;
            }
        }
        changed
    }

    pub fn to_json_pretty(&self) -> EngineResult<String> {
        serde_json::to_string_pretty(self)
            .map_err(|error| EngineError::invalid(format!("serialize project: {error}")))
    }

    /// Write the project atomically: serialize, write a unique sibling
    /// temporary file, sync it, and rename it over the destination.
    pub fn save(&self, path: &Path) -> EngineResult<()> {
        let raw = self.to_json_pretty()?;
        Self::save_pretty_json(path, &raw)
    }

    /// Atomically write an already-serialized pretty project document (the
    /// newline terminator is appended as in [`Project::save`]).
    ///
    /// The complete document including the trailing newline must stay within
    /// [`MAX_PROJECT_JSON_BYTES`]; oversized projects fail before any file is
    /// created or replaced. A uniquely named `create_new` sibling temporary
    /// file is written, synced, read back, and renamed over the destination.
    pub fn save_pretty_json(path: &Path, raw: &str) -> EngineResult<()> {
        let total_bytes = raw.len().saturating_add(1);
        if total_bytes > MAX_PROJECT_JSON_BYTES {
            return Err(EngineError::invalid(format!(
                "project JSON is {total_bytes} bytes, above the {MAX_PROJECT_JSON_BYTES}-byte (64 MiB) save limit"
            )));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("project.json");
        let mut last_error = None;
        for _ in 0..32 {
            let counter = SAVE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let temporary = path.with_file_name(format!(
                ".{name}.tmp-{}-{counter}",
                std::process::id()
            ));
            let mut file = match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&temporary)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_error = Some(error);
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let written = (|| -> std::io::Result<()> {
                file.write_all(raw.as_bytes())?;
                file.write_all(b"\n")?;
                file.sync_all()?;
                file.seek(SeekFrom::Start(0))?;
                let mut readback = Vec::with_capacity(total_bytes);
                file.read_to_end(&mut readback)?;
                if readback.len() != total_bytes
                    || &readback[..raw.len()] != raw.as_bytes()
                    || readback.last() != Some(&b'\n')
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "temporary project readback did not match written bytes",
                    ));
                }
                drop(file);
                std::fs::rename(&temporary, path)
            })();
            if let Err(error) = written {
                let _ = std::fs::remove_file(&temporary);
                return Err(error.into());
            }
            return Ok(());
        }
        Err(last_error
            .unwrap_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "could not allocate a unique temporary file",
                )
            })
            .into())
    }

    #[must_use]
    pub fn project_file(directory: &Path) -> PathBuf {
        directory.join("project.json")
    }

    pub fn load_assets(&self, project_directory: &Path) -> (AssetMap, Vec<ProjectAssetWarning>) {
        let mut asset_map = AssetMap::new();
        let mut warnings = Vec::new();
        let mut by_canonical_path: BTreeMap<PathBuf, AssetId> = BTreeMap::new();
        for (asset, relative) in &self.assets {
            if let Err(warning) = load_project_asset(
                project_directory,
                asset,
                relative,
                &mut asset_map,
                &mut by_canonical_path,
            ) {
                warnings.push(warning);
            }
        }
        (asset_map, warnings)
    }

    /// Load one project asset, mapping it into a fresh asset map. Returns the
    /// same warning a full `load_assets` pass would emit for this asset.
    pub fn load_asset(
        &self,
        asset: &AssetId,
        project_directory: &Path,
    ) -> (AssetMap, Option<ProjectAssetWarning>) {
        let mut asset_map = AssetMap::new();
        let mut by_canonical_path: BTreeMap<PathBuf, AssetId> = BTreeMap::new();
        let warning = self.assets.get(asset).and_then(|relative| {
            load_project_asset(
                project_directory,
                asset,
                relative,
                &mut asset_map,
                &mut by_canonical_path,
            )
            .err()
        });
        (asset_map, warning)
    }
}

fn load_project_asset(
    project_directory: &Path,
    asset: &AssetId,
    relative: &str,
    asset_map: &mut AssetMap,
    by_canonical_path: &mut BTreeMap<PathBuf, AssetId>,
) -> Result<(), ProjectAssetWarning> {
    if !valid_relative_asset_path(relative)
        || !asset_path_is_contained(project_directory, relative)
    {
        return Err(ProjectAssetWarning {
            asset: asset.to_string(),
            message: format!(
                "asset `{asset}` path `{relative}` escapes the project directory through a symlink or unsafe relative path"
            ),
        });
    }
    let path = project_directory.join(relative);
    let canonical_key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if let Some(source) = by_canonical_path.get(&canonical_key) {
        if asset_map.alias_asset(source, asset.clone()) {
            return Ok(());
        }
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        extension.as_str(),
        "png" | "gif" | "webp" | "jpg" | "jpeg" | "bmp" | "dds" | "ktx2" | "tga" | "ico" | "cur" | "xbm" | "xpm" | "pcx" | "pict" | "pct" | "xwd" | "dpx" | "cin" | "emf" | "wmf" | "ras" | "sun" | "sgi" | "rgb" | "bw" | "rgba" | "tif" | "tiff" | "exr" | "hdr" | "pic" | "icns" | "avif" | "heic" | "heif" | "qoi" | "jxl" | "jp2" | "j2k" | "j2c" | "jph" | "pnm" | "ppm" | "pgm" | "pbm" | "pam" | "psd"
    ) {
        match asset_map.load_image(asset.clone(), &path) {
            Ok(_) => {
                by_canonical_path.insert(canonical_key, asset.clone());
                Ok(())
            }
            Err(error) => Err(ProjectAssetWarning {
                asset: asset.to_string(),
                message: error.to_string(),
            }),
        }
    } else if matches!(extension.as_str(), "glb" | "gltf") {
        match asset_map.load_model(asset.clone(), &path) {
            Ok(_) => {
                by_canonical_path.insert(canonical_key, asset.clone());
                Ok(())
            }
            Err(error) => Err(ProjectAssetWarning {
                asset: asset.to_string(),
                message: error.to_string(),
            }),
        }
    } else if matches!(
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
        // Media assets are resolved lazily by the render/timeline media context.
        Ok(())
    } else {
        Err(ProjectAssetWarning {
            asset: asset.to_string(),
            message: format!(
                "unsupported asset type `{extension}`; expected PNG, JPEG, GIF, WebP, GLB, GLTF, MP4, MKV, WebM, AVI, MOV, MXF, APV, MPEG-2/MPEG-1 video (.m2v/.mpv/.m1v), OGV, IVF, HEVC, WAV, MP3, AC-3, E-AC-3, WavPack, FLAC, OGG, OGA, OPUS, or M4A (H.264, MPEG-TS .ts and FLV .flv video, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, HDR/PIC, ICNS, AVIF, QOI, JPEG XL, JPEG 2000, Netpbm, PSD, and HEIC/HEIF images, and AIFF/AIFC/CAF audio are also supported)"
            ),
        })
    }
}

fn valid_relative_asset_path(value: &str) -> bool {
    let path = Path::new(value);
    if path.as_os_str().is_empty() || path.is_absolute() {
        return false;
    }
    !path.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    })
}

/// Check that a project-relative asset path stays inside the project directory
/// after resolving every existing component (including symlinks and junctions).
/// Missing trailing components are lexically contained and treated as contained
/// so callers can report missing assets normally.
#[must_use]
pub fn asset_path_is_contained(project_directory: &Path, relative: &str) -> bool {
    if !valid_relative_asset_path(relative) {
        return false;
    }
    let Ok(root) = std::fs::canonicalize(project_directory) else {
        return false;
    };
    let mut current = root.clone();
    for component in Path::new(relative).components() {
        let Component::Normal(part) = component else {
            return false;
        };
        current.push(part);
        match std::fs::canonicalize(&current) {
            Ok(resolved) => {
                if !resolved.starts_with(&root) {
                    return false;
                }
                current = resolved;
            }
            Err(_) => {
                // A missing ordinary component cannot escape lexically. A broken
                // symlink or reparse point is rejected instead of followed.
                return !std::fs::symlink_metadata(&current)
                    .map(|metadata| metadata.file_type().is_symlink())
                    .unwrap_or(false);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{AssetId, Color};
    use ninocut_render::Frame;

    use super::{Project, MAX_PROJECT_JSON_BYTES};

    #[test]
    fn project_round_trips_and_loads_assets() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let asset = AssetId::new("logo").unwrap();
        let image = Frame::filled(2, 2, Color::from_srgba8(10, 20, 30, 255)).unwrap();
        image.save_png(&root.join("logo.png")).unwrap();

        let mut project = Project::new("Demo", 320.0, 180.0).unwrap();
        project
            .assets
            .insert(asset.clone(), "logo.png".to_string());
        project.save(&root.join("project.json")).unwrap();
        let loaded = Project::load(&root.join("project.json")).unwrap();
        assert_eq!(loaded.name, "Demo");
        assert_eq!(loaded.scene.width(), 320.0);

        let (assets, warnings) = loaded.load_assets(&root);
        assert!(warnings.is_empty());
        assert!(assets.image(&asset).is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn html_states_round_trip_and_clear() {
        use ninocut_core::{NodeId, Vec2};
        use ninocut_html::InteractionState;
        use ninocut_scene::{Node, NodeKind};

        let mut project = Project::new("States", 320.0, 180.0).unwrap();
        let node_id = NodeId::new("hero").unwrap();
        project
            .scene
            .add_node(Node::new(
                node_id.clone(),
                NodeKind::html("<div id=\"card\"></div>", Vec2::new(320.0, 180.0)),
            ))
            .unwrap();
        assert!(project
            .force_html_state(&node_id, "card", InteractionState::Hover)
            .unwrap());
        assert!(!project
            .force_html_state(&node_id, "card", InteractionState::Hover)
            .unwrap());

        let json = project.to_json_pretty().unwrap();
        assert!(json.contains("html_states"), "states must persist: {json}");
        let mut loaded = Project::from_json(&json).unwrap();
        assert!(loaded
            .html_states_for(&node_id)
            .and_then(|states| states.get("card"))
            .is_some_and(|states| states.contains(InteractionState::Hover)));

        assert!(loaded.clear_html_state(&node_id, "card", None));
        assert!(!loaded.clear_html_state(&node_id, "card", None));
        assert!(loaded.html_states.is_empty());
        let cleared = loaded.to_json_pretty().unwrap();
        assert!(!cleared.contains("html_states"));

        let rect_id = NodeId::new("rect").unwrap();
        project
            .scene
            .add_node(Node::rect(rect_id.clone(), Vec2::new(10.0, 10.0)))
            .unwrap();
        assert!(project
            .force_html_state(&rect_id, "card", InteractionState::Focus)
            .is_err());
    }

    #[test]
    fn reconcile_html_states_drops_stale_and_invalid_entries_only() {
        use ninocut_core::{NodeId, Vec2};
        use ninocut_html::{ForcedStates, InteractionState, StateSet};
        use ninocut_scene::{Node, NodeKind};

        let mut project = Project::new("Reconcile", 320.0, 180.0).unwrap();
        let hero = NodeId::new("hero").unwrap();
        let child = NodeId::new("hero-child").unwrap();
        let alive = NodeId::new("alive").unwrap();
        let shape = NodeId::new("shape").unwrap();
        project
            .scene
            .add_node(Node::new(
                hero.clone(),
                NodeKind::html("<div id=\"root\"></div>", Vec2::new(320.0, 180.0)),
            ))
            .unwrap();
        project
            .scene
            .add_node(Node::new(
                child.clone(),
                NodeKind::html("<div id=\"inside\"></div>", Vec2::new(10.0, 10.0)),
            ))
            .unwrap();
        project
            .scene
            .reparent(&child, Some(&hero), None)
            .unwrap();
        project
            .scene
            .add_node(Node::new(
                alive.clone(),
                NodeKind::html("<div id=\"ok\"></div>", Vec2::new(20.0, 20.0)),
            ))
            .unwrap();
        project
            .scene
            .add_node(Node::rect(shape.clone(), Vec2::new(4.0, 4.0)))
            .unwrap();
        assert!(project
            .force_html_state(&hero, "root", InteractionState::Hover)
            .unwrap());
        assert!(project
            .force_html_state(&child, "inside", InteractionState::Focus)
            .unwrap());
        assert!(project
            .force_html_state(&alive, "ok", InteractionState::Active)
            .unwrap());
        let mut invalid_shape = ForcedStates::new();
        invalid_shape.insert_state("x", InteractionState::Hover);
        project.html_states.insert(shape, invalid_shape);

        project.scene.remove_subtree(&hero).unwrap();
        assert!(project.reconcile_html_states());
        assert!(!project.reconcile_html_states());
        project.validate().unwrap();
        assert!(!project.html_states.contains_key(&hero));
        assert!(!project.html_states.contains_key(&child));
        assert!(!project.html_states.contains_key(&NodeId::new("shape").unwrap()));
        let alive_states = project.html_states_for(&alive).expect("unrelated states kept");
        assert!(alive_states
            .get("ok")
            .is_some_and(|states| states.contains(InteractionState::Active)));

        let alive_states = project.html_states.get_mut(&alive).unwrap();
        alive_states.insert("", StateSet::default());
        alive_states.insert("empty_states", StateSet::default());
        assert!(project.reconcile_html_states());
        project.validate().unwrap();
        let alive_states = project.html_states_for(&alive).unwrap();
        assert!(alive_states.get("ok").is_some());
        assert!(alive_states.get("").is_none());
        assert!(alive_states.get("empty_states").is_none());
    }

    #[test]
    fn save_is_atomic_and_survives_concurrent_writers() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-atomic-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.json");
        let project = Project::new("Atomic", 64.0, 64.0).unwrap();
        project.save(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.name, "Atomic");
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "atomic save must not leave temp files");

        let mut handles = Vec::new();
        for index in 0..4 {
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                let mut project = Project::new(format!("Writer {index}"), 64.0, 64.0).unwrap();
                for _ in 0..20 {
                    project.save(&path).unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let final_project = Project::load(&path).expect("concurrent writes leave valid JSON");
        assert!(final_project.name.starts_with("Writer "));
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "concurrent saves must not leave temp files");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_saving_project_json_above_size_limit_without_mutation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-cap-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.json");
        std::fs::write(&path, b"original bytes").unwrap();
        let oversized = "x".repeat(MAX_PROJECT_JSON_BYTES + 1);
        let error = Project::save_pretty_json(&path, &oversized)
            .expect_err("oversized project must fail typed before writing");
        assert!(
            matches!(&error, crate::EngineError::Invalid(message) if message.contains("save limit")),
            "{error}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"original bytes");
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "oversized save must not create temp files");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn save_does_not_follow_precreated_temp_symlinks() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-symlink-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.json");
        let victim = root.join("victim.txt");
        std::fs::write(&victim, b"victim untouched").unwrap();
        let legacy_temporary = root.join(format!(
            ".project.json.tmp-{}-0",
            std::process::id()
        ));
        std::os::unix::fs::symlink(&victim, &legacy_temporary).unwrap();
        let project = Project::new("Safe", 64.0, 64.0).unwrap();
        project.save(&path).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"victim untouched");
        assert_eq!(
            std::fs::symlink_metadata(&legacy_temporary)
                .unwrap()
                .file_type()
                .is_symlink(),
            true
        );
        assert_eq!(Project::load(&path).unwrap().name, "Safe");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_escaping_asset_paths() {
        let mut project = Project::new("Demo", 320.0, 180.0).unwrap();
        project.assets.insert(
            AssetId::new("escape").unwrap(),
            "../outside.png".to_string(),
        );
        assert!(project.validate().is_err());
    }

    #[test]
    fn load_assets_decodes_gif_webp_and_handles_media_lazily() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-project-m24-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let gif_frames = vec![
            ninocut_codec::Frame::new(1, 1, vec![0, 0, 0, 255]).unwrap(),
            ninocut_codec::Frame::new(1, 1, vec![255, 255, 255, 255]).unwrap(),
        ];
        std::fs::write(
            root.join("anim.gif"),
            ninocut_codec::encode_gif(&gif_frames, 30, 1, true).unwrap(),
        )
        .unwrap();
        let webp_frame = ninocut_codec::Frame::new(1, 1, vec![12, 34, 56, 200]).unwrap();
        std::fs::write(
            root.join("still.webp"),
            ninocut_codec::encode_webp(&webp_frame).unwrap(),
        )
        .unwrap();
        let jpeg_frame = ninocut_codec::Frame::new(
            4,
            4,
            vec![
                200, 100, 50, 255, 10, 20, 30, 255, 200, 100, 50, 255, 10, 20, 30, 255,
            ]
            .repeat(4),
        )
        .unwrap();
        let jpeg_bytes = ninocut_codec::encode_jpeg(&jpeg_frame, 90).unwrap();
        std::fs::write(root.join("still.jpg"), &jpeg_bytes).unwrap();
        std::fs::write(root.join("still.jpeg"), &jpeg_bytes).unwrap();
        for name in [
            "clip.mp4",
            "clip.mkv",
            "clip.webm",
            "clip.avi",
            "clip.mxf",
            "clip.apv",
            "clip.m2v",
            "clip.mpv",
            "clip.m1v",
            "tone.wav",
            "tone.mp3",
            "tone.flac",
            "tone.ogg",
            "tone.opus",
            "tone.m4a",
        ] {
            std::fs::write(root.join(name), b"placeholder").unwrap();
        }
        std::fs::write(root.join("font.ttf"), b"font").unwrap();

        let mut project = Project::new("Media", 320.0, 180.0).unwrap();
        for (id, name) in [
            ("gif", "anim.gif"),
            ("webp", "still.webp"),
            ("jpg", "still.jpg"),
            ("jpeg", "still.jpeg"),
            ("mp4", "clip.mp4"),
            ("mkv", "clip.mkv"),
            ("webm", "clip.webm"),
            ("avi", "clip.avi"),
            ("mxf", "clip.mxf"),
            ("apv", "clip.apv"),
            ("m2v", "clip.m2v"),
            ("mpv", "clip.mpv"),
            ("m1v", "clip.m1v"),
            ("wav", "tone.wav"),
            ("mp3", "tone.mp3"),
            ("flac", "tone.flac"),
            ("ogg", "tone.ogg"),
            ("opus", "tone.opus"),
            ("m4a", "tone.m4a"),
            ("font", "font.ttf"),
        ] {
            project
                .assets
                .insert(AssetId::new(id).unwrap(), name.to_string());
        }

        let (assets, warnings) = project.load_assets(&root);
        assert_eq!(assets.images().count(), 4);
        assert_eq!(warnings.len(), 1, "unexpected warnings: {warnings:?}");
        assert_eq!(warnings[0].asset, "font");
        assert!(!warnings[0].message.contains("unsupported asset type `mp4`"));
        assert!(!warnings[0].message.contains("unsupported asset type `mkv`"));
        assert!(!warnings[0].message.contains("unsupported asset type `ogg`"));
        assert!(!warnings[0].message.contains("unsupported asset type `opus`"));
        assert!(!warnings[0].message.contains("unsupported asset type `m4a`"));
        assert!(!warnings[0].message.contains("unsupported asset type `mxf`"));
        assert!(!warnings[0].message.contains("unsupported asset type `apv`"));
        assert!(!warnings[0].message.contains("unsupported asset type `m2v`"));
        assert!(!warnings[0].message.contains("unsupported asset type `mpv`"));
        assert!(!warnings[0].message.contains("unsupported asset type `m1v`"));
        assert!(warnings[0].message.contains(
            "expected PNG, JPEG, GIF, WebP, GLB, GLTF, MP4, MKV, WebM, AVI, MOV, MXF, APV, MPEG-2/MPEG-1 video (.m2v/.mpv/.m1v), OGV, IVF, HEVC, WAV, MP3, AC-3, E-AC-3, WavPack, FLAC, OGG, OGA, OPUS, or M4A"
        ));
        let gif = assets.image(&AssetId::new("gif").unwrap()).unwrap();
        assert_eq!(gif.pixel(0, 0), Some([0, 0, 0, 255]));
        let webp = assets.image(&AssetId::new("webp").unwrap()).unwrap();
        assert_eq!(webp.pixel(0, 0), Some([12, 34, 56, 200]));
        let jpg = assets.image(&AssetId::new("jpg").unwrap()).unwrap();
        assert_eq!((jpg.width(), jpg.height()), (4, 4));
        assert_eq!(jpg.pixel(0, 0).unwrap()[3], 255);
        let jpeg = assets.image(&AssetId::new("jpeg").unwrap()).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (4, 4));
        assert_eq!(jpeg.pixel(0, 0).unwrap()[3], 255);
        let _ = std::fs::remove_dir_all(root);
    }
}