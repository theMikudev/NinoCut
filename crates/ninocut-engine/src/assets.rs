//! Resolved assets available to a scene render.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ninocut_3d::Scene3D;
use ninocut_core::AssetId;
use ninocut_render::Frame;

use crate::EngineResult;

#[derive(Debug, Clone, Default)]
pub struct AssetMap {
    images: BTreeMap<AssetId, Arc<Frame>>,
    /// Decoded frames for scene video nodes, keyed by asset. A scene render
    /// decodes the source frame for the current playhead and stores it here;
    /// the renderer draws it exactly like an image layer.
    video_frames: BTreeMap<AssetId, Arc<Frame>>,
    models: BTreeMap<AssetId, Arc<Scene3D>>,
    model_paths: BTreeMap<AssetId, PathBuf>,
}

impl AssetMap {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_image(&mut self, id: AssetId, frame: Frame) -> Option<Arc<Frame>> {
        self.images.insert(id, Arc::new(frame))
    }

    pub fn load_image(&mut self, id: AssetId, path: &Path) -> EngineResult<Arc<Frame>> {
        let frame = Arc::new(Frame::load_png(path)?);
        self.images.insert(id, Arc::clone(&frame));
        Ok(frame)
    }

    #[must_use]
    pub fn image(&self, id: &AssetId) -> Option<&Arc<Frame>> {
        self.images.get(id)
    }

    #[must_use]
    pub fn images(&self) -> impl Iterator<Item = (&AssetId, &Arc<Frame>)> {
        self.images.iter()
    }

    /// Insert a decoded video frame for a scene video node. Returns the frame
    /// that was previously stored for the asset, if any.
    pub fn insert_video_frame(&mut self, id: AssetId, frame: Frame) -> Option<Arc<Frame>> {
        self.video_frames.insert(id, Arc::new(frame))
    }

    #[must_use]
    pub fn video_frame(&self, id: &AssetId) -> Option<&Arc<Frame>> {
        self.video_frames.get(id)
    }

    #[must_use]
    pub fn video_frames(&self) -> impl Iterator<Item = (&AssetId, &Arc<Frame>)> {
        self.video_frames.iter()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.images.is_empty() && self.video_frames.is_empty()
    }

    pub fn remove(&mut self, id: &AssetId) -> Option<Arc<Frame>> {
        self.images.remove(id)
    }

    pub fn load_model(&mut self, id: AssetId, path: &Path) -> EngineResult<Arc<Scene3D>> {
        let model = Arc::new(
            ninocut_3d::import_path(path)
                .map_err(|error| crate::EngineError::invalid(format!("3D import: {error}")))?,
        );
        self.model_paths.insert(id.clone(), path.to_path_buf());
        self.models.insert(id, Arc::clone(&model));
        Ok(model)
    }

    pub fn insert_model(&mut self, id: AssetId, model: Scene3D) -> Option<Arc<Scene3D>> {
        self.model_paths.remove(&id);
        self.models.insert(id, Arc::new(model))
    }

    #[must_use]
    pub fn model(&self, id: &AssetId) -> Option<&Arc<Scene3D>> {
        self.models.get(id)
    }

    #[must_use]
    pub fn models(&self) -> impl Iterator<Item = (&AssetId, &Arc<Scene3D>)> {
        self.models.iter()
    }


    /// Deterministic content fingerprint over all resolved images, video
    /// frames, and model paths. Used as part of the render-cache key so
    /// swapped or re-decoded assets invalidate frames.
    #[must_use]
    pub fn content_hash_hex(&self) -> String {
        use std::fmt::Write;
        let mut output = String::new();
        for (id, frame) in &self.images {
            let _ = write!(output, "{}:", id.as_str());
            for byte in frame.content_hash() {
                let _ = write!(output, "{byte:02x}");
            }
            output.push(';');
        }
        for (id, frame) in &self.video_frames {
            let _ = write!(output, "video:{}:", id.as_str());
            for byte in frame.content_hash() {
                let _ = write!(output, "{byte:02x}");
            }
            output.push(';');
        }
        for (id, path) in &self.model_paths {
            let _ = write!(output, "{}@{};", id.as_str(), path.display());
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{AssetId, Color};
    use ninocut_render::Frame;

    use super::AssetMap;

    #[test]
    fn video_frames_participate_in_emptiness_and_the_content_hash() {
        let mut assets = AssetMap::new();
        assert!(assets.is_empty());
        let empty_hash = assets.content_hash_hex();

        let id = AssetId::new("clip").unwrap();
        assets.insert_video_frame(id.clone(), Frame::filled(1, 1, Color::BLACK).unwrap());
        assert!(!assets.is_empty());
        assert!(assets.video_frame(&id).is_some());
        assert_eq!(assets.video_frames().count(), 1);
        assert_ne!(assets.content_hash_hex(), empty_hash);
    }
}