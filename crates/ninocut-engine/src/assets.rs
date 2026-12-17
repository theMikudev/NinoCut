//! Resolved assets available to a scene render.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ninocut_3d::Scene3D;
use ninocut_core::AssetId;
use ninocut_render::Frame;

use crate::{EngineError, EngineResult};

/// Upper bound for decoded/read image asset files (256 MiB).
const MAX_IMAGE_ASSET_BYTES: u64 = 256 * 1024 * 1024;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn codec_frame_to_render(frame: ninocut_codec::Frame, format: &str, path: &Path) -> EngineResult<Frame> {
    let width = frame.width();
    let height = frame.height();
    Frame::from_rgba8(width, height, frame.into_rgba()).map_err(|error| {
        EngineError::invalid(format!("{format} image {}: {error}", path.display()))
    })
}

fn read_image_bytes_bounded(path: &Path) -> EngineResult<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(EngineError::invalid(format!(
            "image asset is not a regular file: {}",
            path.display()
        )));
    }
    if metadata.len() > MAX_IMAGE_ASSET_BYTES {
        return Err(EngineError::invalid(format!(
            "image asset {} exceeds the 256 MiB limit",
            path.display()
        )));
    }
    std::fs::read(path).map_err(EngineError::from)
}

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

    /// Decode an image asset into the asset map.
    ///
    /// PNG files use the existing PNG decoder. GIF, WebP, and JPEG files are
    /// decoded through `ninocut-codec`: animated GIF and animated WebP images
    /// use their first composited frame only, JPEG is a still image, and all
    /// are deterministic. Inputs are bounded to 256 MiB and codec failures map
    /// to `EngineError::Invalid`.
    pub fn load_image(&mut self, id: AssetId, path: &Path) -> EngineResult<Arc<Frame>> {
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(EngineError::invalid(format!(
                "image asset is not a regular file: {}",
                path.display()
            )));
        }
        if metadata.len() > MAX_IMAGE_ASSET_BYTES {
            return Err(EngineError::invalid(format!(
                "image asset {} exceeds the 256 MiB limit",
                path.display()
            )));
        }
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut prefix = [0u8; 12];
        let mut read = 0usize;
        {
            let mut file = std::fs::File::open(path)?;
            while read < prefix.len() {
                match file.read(&mut prefix[read..]) {
                    Ok(0) => break,
                    Ok(count) => read += count,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        let prefix = &prefix[..read];
        let png_magic = prefix.starts_with(&PNG_MAGIC);
        let gif_magic = prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a");
        let webp_magic = prefix.len() >= 12
            && &prefix[0..4] == b"RIFF"
            && &prefix[8..12] == b"WEBP";
        let jpeg_magic = prefix.starts_with(&[0xff, 0xd8, 0xff]);
        let frame = if png_magic
            || (!gif_magic && !webp_magic && !jpeg_magic && extension == "png")
        {
            Frame::load_png(path)?
        } else if gif_magic
            || (!png_magic && !webp_magic && !jpeg_magic && extension == "gif")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let frames = ninocut_codec::decode_gif(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode GIF image {}: {error}", path.display()))
            })?;
            let first = frames.into_iter().next().ok_or_else(|| {
                EngineError::invalid(format!(
                    "decode GIF image {}: no frames",
                    path.display()
                ))
            })?;
            codec_frame_to_render(first, "GIF", path)?
        } else if webp_magic
            || (!png_magic && !gif_magic && !jpeg_magic && extension == "webp")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_webp(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode WebP image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "WebP", path)?
        } else if jpeg_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && matches!(extension.as_str(), "jpg" | "jpeg"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_jpeg(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode JPEG image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "JPEG", path)?
        } else {
            return Err(EngineError::invalid(format!(
                "unsupported image asset format {}; expected PNG, GIF, WebP, or JPEG",
                path.display()
            )));
        };
        let frame = Arc::new(frame);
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

    #[test]
    fn gif_and_webp_assets_decode_their_first_frame() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-engine-images-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let gif_frames = vec![
            ninocut_codec::Frame::new(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 255]).unwrap(),
            ninocut_codec::Frame::new(2, 1, vec![255, 255, 255, 255, 255, 255, 255, 255]).unwrap(),
        ];
        let gif_bytes = ninocut_codec::encode_gif(&gif_frames, 30, 1, true).unwrap();
        let gif_path = root.join("animation.gif");
        std::fs::write(&gif_path, gif_bytes).unwrap();

        let webp_frame = ninocut_codec::Frame::new(
            2,
            2,
            vec![
                10, 20, 30, 255, 40, 50, 60, 128, 70, 80, 90, 255, 100, 110, 120, 0,
            ],
        )
        .unwrap();
        let webp_bytes = ninocut_codec::encode_webp(&webp_frame).unwrap();
        let webp_path = root.join("still.webp");
        std::fs::write(&webp_path, webp_bytes).unwrap();

        let mut assets = AssetMap::new();
        let gif = assets
            .load_image(AssetId::new("gif").unwrap(), &gif_path)
            .unwrap();
        assert_eq!(gif.width(), 2);
        assert_eq!(gif.height(), 1);
        assert_eq!(gif.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(gif.pixel(1, 0), Some([0, 0, 0, 255]));

        let webp = assets
            .load_image(AssetId::new("webp").unwrap(), &webp_path)
            .unwrap();
        assert_eq!(webp.width(), 2);
        assert_eq!(webp.height(), 2);
        assert_eq!(webp.pixel(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(webp.pixel(1, 0), Some([40, 50, 60, 128]));

        let jpeg_frame = ninocut_codec::Frame::new(
            3,
            2,
            vec![200, 100, 50, 255, 10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255, 130, 140, 150, 255],
        )
        .unwrap();
        let jpeg_bytes = ninocut_codec::encode_jpeg(&jpeg_frame, 90).unwrap();
        let jpeg_path = root.join("still.jpeg");
        std::fs::write(&jpeg_path, jpeg_bytes).unwrap();
        let jpeg = assets
            .load_image(AssetId::new("jpeg").unwrap(), &jpeg_path)
            .unwrap();
        assert_eq!(jpeg.width(), 3);
        assert_eq!(jpeg.height(), 2);
        for y in 0..2 {
            for x in 0..3 {
                let pixel = jpeg.pixel(x, y).expect("JPEG pixel");
                assert_eq!(pixel[3], 255, "JPEG decodes opaque RGBA8");
            }
        }
        let _ = jpeg.pixel(0, 0).expect("JPEG pixel");

        let broken_jpeg_path = root.join("broken.jpg");
        std::fs::write(&broken_jpeg_path, b"\xff\xd8\xff not a jpeg").unwrap();
        let error = match assets.load_image(AssetId::new("broken-jpeg").unwrap(), &broken_jpeg_path) {
            Ok(_) => panic!("broken JPEG must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, crate::EngineError::Invalid(_)));

        let broken_path = root.join("broken.gif");
        std::fs::write(&broken_path, b"GIF89a not a gif").unwrap();
        let error = match assets.load_image(AssetId::new("broken").unwrap(), &broken_path) {
            Ok(_) => panic!("broken GIF must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, crate::EngineError::Invalid(_)));

        let unsupported_path = root.join("image.bmp");
        std::fs::write(&unsupported_path, b"BM").unwrap();
        let error = match assets.load_image(AssetId::new("bmp").unwrap(), &unsupported_path) {
            Ok(_) => panic!("unsupported image format must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, crate::EngineError::Invalid(_)));

        let _ = std::fs::remove_dir_all(root);
    }
}