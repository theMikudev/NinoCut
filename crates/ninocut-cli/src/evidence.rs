//! Adapter from the live scene graph to verification evidence packs.
//!
//! The verifier deliberately knows nothing about `ninocut-scene`. This module
//! builds its view structs from the authoritative scene, then delegates pack
//! construction and file writing to `ninocut-verify`.
//!
//! Bounds come from [`Scene::world_bounds`], falling back to the node's local
//! bounds when a subtree has no area. Asset presence comes from the loaded
//! [`AssetMap`]; videos are not stored there, so a video reference is treated
//! as available and is not reported as missing by this adapter.

use std::path::{Path, PathBuf};

use ninocut_core::Rect;
use ninocut_engine::AssetMap;
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_verify::{
    check_scene, AssetView, EvidenceOptions, EvidencePack, EvidenceSummary, FrameImage,
    SceneObjectView, SceneView, TechnicalIssue, TransformView, VerifyError, VisualComparison,
};

/// Build the verifier's scene snapshot from the live scene graph.
///
/// Objects are emitted in the scene's stable ID order. Bounds are the node's
/// world-space subtree bounds, or its local bounds when the subtree is empty.
#[must_use]
pub fn scene_view(scene: &Scene, assets: &AssetMap, viewport: Rect) -> SceneView {
    let mut view = SceneView::new(viewport);
    for node in scene.nodes() {
        let bounds = scene
            .world_bounds(&node.id)
            .ok()
            .flatten()
            .unwrap_or_else(|| scene.node_local_bounds(node));
        let mut object = SceneObjectView::new(node.id.as_str(), bounds);
        object.name = if node.name.is_empty() {
            None
        } else {
            Some(node.name.clone())
        };
        object.kind = Some(node.kind.kind_name().to_string());
        object.visible = node.visible;
        object.opacity = node.opacity;
        object.transform = TransformView {
            position: node.transform.position,
            rotation: node.transform.rotation,
            scale: node.transform.scale,
            anchor: node.transform.anchor,
        };
        object.assets = asset_views(node, assets);
        object.layer = 0;
        view.objects.push(object);
    }
    view
}

/// Run every technical check against the live scene for a rendered size.
#[must_use]
pub fn scene_issues(
    scene: &Scene,
    assets: &AssetMap,
    width: u32,
    height: u32,
) -> Vec<TechnicalIssue> {
    let viewport = Rect::new(0.0, 0.0, width as f32, height as f32);
    check_scene(&scene_view(scene, assets, viewport))
}

fn asset_views(node: &Node, assets: &AssetMap) -> Vec<AssetView> {
    let Some(asset) = node.kind.asset() else {
        return Vec::new();
    };
    let available = match node.kind {
        NodeKind::Image { .. } => assets.image(asset).is_some(),
        NodeKind::Mesh3D { .. } => assets.model(asset).is_some(),
        // Videos (and any future non-map asset) cannot be resolved through the
        // loaded AssetMap; treat them as present instead of reporting a false
        // missing-asset error.
        _ => true,
    };
    vec![AssetView {
        id: asset.to_string(),
        available,
        kind: Some(node.kind.kind_name().to_string()),
    }]
}

/// One written evidence pack.
#[derive(Debug, Clone)]
pub struct FrameEvidence {
    /// Zero-based frame index.
    pub frame_index: u64,
    /// Manifest path inside the output directory.
    pub manifest: PathBuf,
    /// Summary counts from the manifest.
    pub summary: EvidenceSummary,
}

/// Build and write one evidence pack.
pub fn write_frame(
    directory: &Path,
    frame: &FrameImage,
    issues: &[TechnicalIssue],
    comparison: Option<(&FrameImage, &VisualComparison)>,
    frame_index: u64,
) -> Result<FrameEvidence, VerifyError> {
    let options = EvidenceOptions {
        frame_index,
        ..EvidenceOptions::default()
    };
    let pack = EvidencePack::build(frame, issues, comparison, options)?;
    let manifest = pack.write_to(directory)?;
    let summary = pack.manifest().summary;
    Ok(FrameEvidence {
        frame_index,
        manifest,
        summary,
    })
}

/// Directory used for one timeline frame pack, for example `frame-000000`.
#[must_use]
pub fn frame_directory(root: &Path, frame_index: u64) -> PathBuf {
    root.join(format!("frame-{frame_index:06}"))
}

/// JSON entry describing one written pack.
#[must_use]
pub fn report_json(directory: &Path, written: &FrameEvidence) -> serde_json::Value {
    serde_json::json!({
        "frame_index": written.frame_index,
        "directory": directory.display().to_string(),
        "manifest": written.manifest.display().to_string(),
        "summary": written.summary,
    })
}