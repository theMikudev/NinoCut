//! Resolved assets available to a scene render.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ninocut_3d::Scene3D;
use ninocut_core::{AssetId, Time};
use ninocut_render::Frame;

use crate::{EngineError, EngineResult};

/// Upper bound for decoded/read image asset files (256 MiB).
const MAX_IMAGE_ASSET_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum decoded frames in one animated image (matches codec limits).
const MAX_ANIMATED_IMAGE_FRAMES: usize = 4096;
/// Maximum rendered pixels per animated image frame (matches codec limits).
const MAX_ANIMATED_IMAGE_PIXELS: u64 = 16_777_216;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const KTX2_MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

fn skip_ascii_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn looks_like_xbm_prefix(prefix: &[u8]) -> bool {
    let rest = skip_ascii_ws(prefix);
    let Some(rest) = rest.strip_prefix(b"#") else {
        return false;
    };
    let rest = skip_ascii_ws(rest);
    rest.starts_with(b"define")
}

fn looks_like_xpm_prefix(prefix: &[u8]) -> bool {
    if prefix.windows(9).any(|window| window == b"/* XPM */") {
        return true;
    }
    let rest = skip_ascii_ws(prefix);
    let Some(rest) = rest.strip_prefix(b"static") else {
        return false;
    };
    let rest = skip_ascii_ws(rest);
    let rest = match rest.strip_prefix(b"const") {
        Some(after) => skip_ascii_ws(after),
        None => rest,
    };
    rest.starts_with(b"char")
}

fn looks_like_xwd_prefix(prefix: &[u8]) -> bool {
    if prefix.len() < 100 {
        return false;
    }
    let byte_order = [prefix[28], prefix[29], prefix[30], prefix[31]];
    let big_endian = if byte_order == [0, 0, 0, 0] {
        false
    } else if byte_order == [0, 0, 0, 1] {
        true
    } else {
        return false;
    };
    let field = |index: usize| -> u32 {
        let offset = index * 4;
        let raw = [
            prefix[offset],
            prefix[offset + 1],
            prefix[offset + 2],
            prefix[offset + 3],
        ];
        if big_endian {
            u32::from_be_bytes(raw)
        } else {
            u32::from_le_bytes(raw)
        }
    };
    field(1) == 7
        && field(0) >= 100
        && field(2) <= 2
        && (1..=32).contains(&field(3))
        && field(4) >= 1
        && field(4) <= 16_384
        && field(5) >= 1
        && field(5) <= 16_384
        && field(13) <= 5
        && matches!(field(11), 1 | 8 | 16 | 24 | 32)
}

fn looks_like_tga_prefix(prefix: &[u8]) -> bool {
    if prefix.len() < 18 {
        return false;
    }
    let color_map_type = prefix[1];
    let image_type = prefix[2];
    let map_length = u16::from_le_bytes([prefix[5], prefix[6]]);
    let width = u16::from_le_bytes([prefix[12], prefix[13]]);
    let height = u16::from_le_bytes([prefix[14], prefix[15]]);
    let pixel_depth = prefix[16];
    let descriptor = prefix[17];
    if width == 0 || height == 0 || descriptor & 0xC0 != 0 {
        return false;
    }
    match image_type {
        1 | 9 => color_map_type == 1 && map_length > 0 && pixel_depth == 8,
        2 | 10 => color_map_type == 0 && map_length == 0 && matches!(pixel_depth, 24 | 32),
        3 | 11 => color_map_type == 0 && map_length == 0 && pixel_depth == 8,
        _ => false,
    }
}

/// Decoded animated image with per-frame display timing and loop semantics.
///
/// `frames` and `delays_ms` must be non-empty, have the same length, and all
/// frames must share identical dimensions. `loop_count` follows GIF/WebP
/// metadata semantics: `0` loops forever, `1` plays once, and a finite
/// `n > 0` plays the animation `n` times in total before holding the last
/// frame for all later times. Frame delays are in milliseconds; a zero delay
/// contributes no time and is skipped deterministically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedImage {
    /// Composited RGBA8 frames in display order.
    pub frames: Vec<Arc<Frame>>,
    /// Display duration of each frame in milliseconds.
    pub delays_ms: Vec<u32>,
    /// `0` loops forever; finite values are total play cycles before holding
    /// the last frame.
    pub loop_count: u32,
}

impl AnimatedImage {
    /// Build a validated animated image from owned frames.
    pub fn new(frames: Vec<Frame>, delays_ms: Vec<u32>, loop_count: u32) -> EngineResult<Self> {
        let image = Self {
            frames: frames.into_iter().map(Arc::new).collect(),
            delays_ms,
            loop_count,
        };
        image.validate()?;
        Ok(image)
    }

    /// Validate frame/delay counts, dimensions, and resource bounds.
    pub fn validate(&self) -> EngineResult<()> {
        if self.frames.is_empty() {
            return Err(EngineError::invalid("animated image has no frames"));
        }
        if self.frames.len() > MAX_ANIMATED_IMAGE_FRAMES {
            return Err(EngineError::invalid(format!(
                "animated image frame count {} exceeds the {MAX_ANIMATED_IMAGE_FRAMES}-frame limit",
                self.frames.len()
            )));
        }
        if self.delays_ms.len() != self.frames.len() {
            return Err(EngineError::invalid(format!(
                "animated image has {} frames but {} delays",
                self.frames.len(),
                self.delays_ms.len()
            )));
        }
        let width = self.frames[0].width();
        let height = self.frames[0].height();
        if width == 0 || height == 0 {
            return Err(EngineError::invalid(
                "animated image frames must have positive dimensions",
            ));
        }
        let pixels = u64::from(width)
            .checked_mul(u64::from(height))
            .ok_or_else(|| EngineError::invalid("animated image dimensions overflow"))?;
        if pixels > MAX_ANIMATED_IMAGE_PIXELS {
            return Err(EngineError::invalid(format!(
                "animated image dimensions exceed the {MAX_ANIMATED_IMAGE_PIXELS}-pixel limit"
            )));
        }
        for frame in &self.frames {
            if frame.width() != width || frame.height() != height {
                return Err(EngineError::invalid(
                    "animated image frames must share identical dimensions",
                ));
            }
        }
        let total_bytes = (pixels as u128)
            .checked_mul(4)
            .and_then(|bytes| bytes.checked_mul(self.frames.len() as u128))
            .ok_or_else(|| EngineError::invalid("animated image size overflows"))?;
        if total_bytes > u128::from(MAX_IMAGE_ASSET_BYTES) {
            return Err(EngineError::invalid(format!(
                "animated image frames exceed the {MAX_IMAGE_ASSET_BYTES}-byte RGBA limit"
            )));
        }
        Ok(())
    }

    /// Total duration of one animation cycle in milliseconds.
    #[must_use]
    pub fn total_duration_ms(&self) -> u64 {
        self.delays_ms
            .iter()
            .fold(0u64, |total, delay| total.saturating_add(u64::from(*delay)))
    }

    fn frame_index_at_elapsed_ms(&self, elapsed_ms: u64) -> Option<usize> {
        if self.frames.is_empty() {
            return None;
        }
        if self.frames.len() == 1 {
            return Some(0);
        }
        let total_ms = self.total_duration_ms();
        if total_ms == 0 {
            return Some(0);
        }
        let local_ms = if self.loop_count == 0 {
            elapsed_ms % total_ms
        } else {
            let total_cycles_ms = total_ms.saturating_mul(u64::from(self.loop_count));
            if elapsed_ms >= total_cycles_ms {
                return Some(self.frames.len() - 1);
            }
            elapsed_ms % total_ms
        };
        let mut cursor = 0u64;
        for index in 0..self.frames.len() {
            let delay = self.delays_ms.get(index).copied().map_or(0, u64::from);
            let next = cursor.saturating_add(delay);
            if local_ms < next {
                return Some(index);
            }
            cursor = next;
        }
        Some(self.frames.len() - 1)
    }

    /// Select the frame displayed at an elapsed time in milliseconds.
    #[must_use]
    pub fn frame_at_milliseconds(&self, elapsed_ms: u64) -> Option<&Arc<Frame>> {
        let index = self.frame_index_at_elapsed_ms(elapsed_ms)?;
        self.frames.get(index)
    }
}

fn time_to_milliseconds_floor(time: Time) -> u64 {
    if time.numerator <= 0 || time.denominator <= 0 {
        return 0;
    }
    let scaled = i128::from(time.numerator).saturating_mul(1000);
    let milliseconds = scaled / i128::from(time.denominator);
    u64::try_from(milliseconds).unwrap_or(u64::MAX)
}

fn seconds_to_milliseconds_floor(seconds: f64) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    let scaled = (seconds * 1000.0).floor();
    if scaled >= u64::MAX as f64 {
        u64::MAX
    } else {
        scaled as u64
    }
}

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
    /// Animated image assets keyed by asset. `images` keeps the first frame
    /// for `image()`, `images()`, and presence checks; `image_at()` selects
    /// the timed frame here when present.
    animated_images: BTreeMap<AssetId, AnimatedImage>,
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
        self.animated_images.remove(&id);
        self.images.insert(id, Arc::new(frame))
    }

    /// Insert a validated animated image asset. The first frame is also stored
    /// as the asset's still image so `image()` and `images()` stay compatible.
    pub fn insert_animated_image(
        &mut self,
        id: AssetId,
        animation: AnimatedImage,
    ) -> EngineResult<Option<AnimatedImage>> {
        animation.validate()?;
        let first = Arc::clone(&animation.frames[0]);
        self.images.insert(id.clone(), first);
        Ok(self.animated_images.insert(id, animation))
    }

    /// Alias an already-loaded asset under another id without decoding the
    /// same source file again. Returns false when `source` is not loaded.
    pub fn alias_asset(&mut self, source: &AssetId, target: AssetId) -> bool {
        if let Some(animation) = self.animated_images.get(source).cloned() {
            let Some(first) = self.images.get(source).cloned() else {
                return false;
            };
            self.images.insert(target.clone(), first);
            self.animated_images.insert(target, animation);
            return true;
        }
        if let Some(frame) = self.images.get(source).cloned() {
            self.animated_images.remove(&target);
            self.images.insert(target, frame);
            return true;
        }
        if let Some(model) = self.models.get(source).cloned() {
            if let Some(path) = self.model_paths.get(source).cloned() {
                self.model_paths.insert(target.clone(), path);
            }
            self.models.insert(target, model);
            return true;
        }
        false
    }

    #[must_use]
    pub fn animated_image(&self, id: &AssetId) -> Option<&AnimatedImage> {
        self.animated_images.get(id)
    }

    #[must_use]
    pub fn animated_images(&self) -> impl Iterator<Item = (&AssetId, &AnimatedImage)> {
        self.animated_images.iter()
    }

    /// Select the image frame for `time`. Animated assets use their frame
    /// delays and loop metadata; still assets always return their normal image.
    #[must_use]
    pub fn image_at(&self, id: &AssetId, time: Time) -> Option<&Arc<Frame>> {
        if let Some(animation) = self.animated_images.get(id) {
            return animation.frame_at_milliseconds(time_to_milliseconds_floor(time));
        }
        self.images.get(id)
    }

    /// Seconds-based convenience wrapper around [`Self::image_at`].
    #[must_use]
    pub fn image_at_seconds(&self, id: &AssetId, seconds: f64) -> Option<&Arc<Frame>> {
        if let Some(animation) = self.animated_images.get(id) {
            return animation.frame_at_milliseconds(seconds_to_milliseconds_floor(seconds));
        }
        self.images.get(id)
    }

    fn insert_decoded_image_frames(
        &mut self,
        id: AssetId,
        path: &Path,
        format: &str,
        frames: Vec<ninocut_codec::Frame>,
        delays_ms: Vec<u32>,
        loop_count: u32,
    ) -> EngineResult<Arc<Frame>> {
        let mut converted = Vec::with_capacity(frames.len());
        for frame in frames {
            converted.push(Arc::new(codec_frame_to_render(frame, format, path)?));
        }
        let Some(first) = converted.first().cloned() else {
            return Err(EngineError::invalid(format!(
                "decode {format} image {}: no frames",
                path.display()
            )));
        };
        if converted.len() > 1 {
            let animation = AnimatedImage {
                frames: converted,
                delays_ms,
                loop_count,
            };
            let _ = self.insert_animated_image(id, animation)?;
        } else {
            self.animated_images.remove(&id);
            self.images.insert(id, Arc::clone(&first));
        }
        Ok(first)
    }

    /// Decode an image asset into the asset map.
    ///
    /// PNG files use the bounded native codec PNG decoder (normalizing every
    /// PNG bit depth, including 16-bit gray/GA/RGB/RGBA, to RGBA8 for normal
    /// compositing; 16-bit samples take the high byte), JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, Sun Raster, SGI RGB, XWD, DPX, Cineon, TIFF,
    /// OpenEXR/, Radiance HDR, ICNS, AVIF, HEIC/HEIF, QOI, Netpbm
    /// (pnm/ppm/pgm/pbm/pam), and PSD (flattened composite) are still images,
    /// and GIF and
    /// WebP are decoded through `ninocut-codec`. Multi-frame GIF and WebP files are
    /// stored as animated assets with per-frame delays and loop metadata;
    /// single-frame GIF/WebP files and the still-image codecs are stored as
    /// still images. `image()` returns the
    /// first frame for animated assets and `image_at()` selects the frame at a
    /// render or source time. Inputs are
    /// bounded to 256 MiB, animation frames are bounded by codec limits, and
    /// codec failures map to `EngineError::Invalid`.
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
        let mut prefix = [0u8; 100];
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
        let bmp_magic = prefix.starts_with(b"BM");
        let ico_magic = prefix.len() >= 4
            && prefix[0] == 0
            && prefix[1] == 0
            && prefix[2] == 1
            && prefix[3] == 0;
        let cur_magic = prefix.len() >= 6
            && prefix[0] == 0
            && prefix[1] == 0
            && prefix[2] == 2
            && prefix[3] == 0
            && {
                let count = u16::from_le_bytes([prefix[4], prefix[5]]);
                (1..=256).contains(&count)
            };
        let xbm_magic = looks_like_xbm_prefix(prefix);
        let xpm_magic = looks_like_xpm_prefix(prefix);
        let tiff_magic = prefix.len() >= 4
            && (prefix.starts_with(&[0x49, 0x49, 0x2A, 0x00])
                || prefix.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
                || prefix.starts_with(&[0x49, 0x49, 0x2B, 0x00])
                || prefix.starts_with(&[0x4D, 0x4D, 0x00, 0x2B]));
        let dds_magic = prefix.starts_with(b"DDS ");
        let ktx2_magic = prefix.starts_with(&KTX2_MAGIC);
        let exr_magic = prefix.starts_with(&[0x76, 0x2F, 0x31, 0x01]);
        let hdr_magic = prefix.starts_with(b"#?RADIANCE") || prefix.starts_with(b"#?RGBE");
        let icns_magic = prefix.starts_with(b"icns");
        let avif_magic = prefix.len() >= 12
            && &prefix[4..8] == b"ftyp"
            && {
                let mut matched = &prefix[8..12] == b"avif" || &prefix[8..12] == b"avis";
                let size32 = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
                let end = if size32 >= 16 {
                    (size32 as usize).min(prefix.len())
                } else {
                    prefix.len()
                };
                if end >= 16 {
                    matched = matched
                        || prefix[16..end]
                            .chunks_exact(4)
                            .any(|brand| brand == b"avif" || brand == b"avis");
                }
                matched
            };
        let heif_magic = !avif_magic
            && prefix.len() >= 12
            && &prefix[4..8] == b"ftyp"
            && {
                let mut matched = matches!(
                    &prefix[8..12],
                    b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
                );
                let size32 = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
                let end = if size32 >= 16 {
                    (size32 as usize).min(prefix.len())
                } else {
                    prefix.len()
                };
                if end >= 16 {
                    matched = matched
                        || prefix[16..end].chunks_exact(4).any(|brand| {
                            matches!(
                                brand,
                                b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
                            )
                        });
                }
                matched
            };
        let qoi_magic = prefix.starts_with(b"qoif");
        let tga_magic = looks_like_tga_prefix(prefix);
        // TGA has no fixed magic, and its image ID length byte can be 0x0A,
        // which collides with the single-byte PCX manufacturer magic. Match
        // the codec probe order: a valid TGA header wins over PCX.
        let pcx_magic = prefix.first() == Some(&0x0A) && !tga_magic;
        let sunraster_magic = prefix.starts_with(&[0x59, 0xA6, 0x6A, 0x95]);
        let sgi_magic = prefix.starts_with(&[0x01, 0xDA]);
        let xwd_magic = looks_like_xwd_prefix(prefix);
        let dpx_magic = prefix.starts_with(b"SDPX") || prefix.starts_with(b"XPDS");
        let cineon_magic = prefix.starts_with(&[0x80, 0x2A, 0x5F, 0xD7]);
        let netpbm_magic = prefix.len() >= 3
            && prefix[0] == b'P'
            && (b'1'..=b'7').contains(&prefix[1])
            && (prefix[2].is_ascii_whitespace() || prefix[2] == b'#');
        let psd_magic = prefix.starts_with(b"8BPS");
        let frame = if png_magic
            || (!gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && extension == "png")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_png(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode PNG image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "PNG", path)?
        } else if dds_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && extension == "dds")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_dds(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode DDS image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "DDS", path)?
        } else if ktx2_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && extension == "ktx2")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_ktx2(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode KTX2 image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "KTX2", path)?
        } else if gif_magic
            || (!png_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && extension == "gif")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let animation = ninocut_codec::decode_gif_animation(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode GIF image {}: {error}", path.display()))
            })?;
            let ninocut_codec::GifAnimation {
                frames,
                delays_ms,
                loop_count,
                ..
            } = animation;
            return self.insert_decoded_image_frames(
                id,
                path,
                "GIF",
                frames,
                delays_ms,
                loop_count,
            );
        } else if webp_magic
            || (!png_magic
                && !gif_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && extension == "webp")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let animation = ninocut_codec::decode_webp_animation_with_timing(&bytes)
                .map_err(|error| {
                    EngineError::invalid(format!(
                        "decode WebP image {}: {error}",
                        path.display()
                    ))
                })?;
            let ninocut_codec::WebpAnimation {
                frames,
                delays_ms,
                loop_count,
                ..
            } = animation;
            return self.insert_decoded_image_frames(
                id,
                path,
                "WebP",
                frames,
                delays_ms,
                u32::from(loop_count),
            );
        } else if jpeg_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && matches!(extension.as_str(), "jpg" | "jpeg"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_jpeg(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode JPEG image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "JPEG", path)?
        } else if bmp_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && extension == "bmp")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_bmp(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode BMP image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "BMP", path)?
        } else if ico_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && extension == "ico")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_ico(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode ICO image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "ICO", path)?
        } else if !png_magic
            && !gif_magic
            && !webp_magic
            && !jpeg_magic
            && !bmp_magic
            && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
            && !tiff_magic
            && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
            && extension == "tga"
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_tga(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode TGA image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "TGA", path)?
        } else if tiff_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !netpbm_magic && !psd_magic
                && matches!(extension.as_str(), "tif" | "tiff"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_tiff(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode TIFF image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "TIFF", path)?
        } else if exr_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && extension == "exr")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_exr_rgba8(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode OpenEXR image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "OpenEXR", path)?
        } else if hdr_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && matches!(extension.as_str(), "hdr" | "pic"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_hdr_rgba8(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode HDR image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "HDR", path)?
        } else if icns_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && extension == "icns")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_icns(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode ICNS image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "ICNS", path)?
        } else if avif_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && extension == "avif")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_avif(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode AVIF image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "AVIF", path)?
        } else if heif_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !qoi_magic
                && !netpbm_magic && !psd_magic
                && matches!(extension.as_str(), "heic" | "heif"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_heif(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode HEIF/HEIC image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "HEIF", path)?
        } else if qoi_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !netpbm_magic && !psd_magic
                && extension == "qoi")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_qoi(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode QOI image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "QOI", path)?
        } else if netpbm_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !psd_magic
                && matches!(extension.as_str(), "pnm" | "ppm" | "pgm" | "pbm" | "pam"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_netpbm(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode Netpbm image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "Netpbm", path)?
        } else if psd_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && extension == "psd")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_psd(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode PSD image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "PSD", path)?
        } else if cur_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && extension == "cur")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_cur(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode CUR image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "CUR", path)?
        } else if xbm_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !cur_magic
                && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && extension == "xbm")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_xbm(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode XBM image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "XBM", path)?
        } else if xpm_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !cur_magic
                && !xbm_magic
                && !sunraster_magic && !sgi_magic && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && extension == "xpm")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_xpm(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode XPM image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "XPM", path)?
        } else if pcx_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !sunraster_magic && !sgi_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && extension == "pcx")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_pcx(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode PCX image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "PCX", path)?
        } else if sgi_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && matches!(extension.as_str(), "sgi" | "rgb" | "bw" | "rgba"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_sgi_rgb(&bytes).map_err(|error| {
                EngineError::invalid(format!(
                    "decode SGI RGB image {}: {error}",
                    path.display()
                ))
            })?;
            codec_frame_to_render(decoded, "SGI RGB", path)?
        } else if sunraster_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && matches!(extension.as_str(), "ras" | "sun"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_sunraster(&bytes).map_err(|error| {
                EngineError::invalid(format!(
                    "decode Sun Raster image {}: {error}",
                    path.display()
                ))
            })?;
            codec_frame_to_render(decoded, "Sun Raster", path)?
        } else if xwd_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic
                && !xwd_magic && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && extension == "xwd")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_xwd(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode XWD image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "XWD", path)?
        } else if dpx_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic
                && !xwd_magic
                && !dpx_magic && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && extension == "dpx")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_dpx(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode DPX image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "DPX", path)?
        } else if cineon_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic
                && !xwd_magic
                && !dpx_magic
                && !cineon_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && extension == "cin")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_cineon(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode Cineon image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "Cineon", path)?
        } else {
            return Err(EngineError::invalid(format!(
                "unsupported image asset format {}; expected PNG, GIF, WebP, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), TIFF, OpenEXR, HDR, ICNS, AVIF, HEIC/HEIF, QOI, Netpbm (PNM/PPM/PGM/PBM/PAM), or PSD",
                path.display()
            )));
        };
        let frame = Arc::new(frame);
        self.animated_images.remove(&id);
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
        self.images.is_empty() && self.animated_images.is_empty() && self.video_frames.is_empty()
    }

    pub fn remove(&mut self, id: &AssetId) -> Option<Arc<Frame>> {
        self.animated_images.remove(id);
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


    /// Deterministic content fingerprint over all resolved images, animated
    /// image timing and frames, video frames, and model paths. Used as part of
    /// the render-cache key so swapped or re-decoded assets invalidate frames.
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
        for (id, animation) in &self.animated_images {
            let _ = write!(
                output,
                "animation:{}:{}:{}:",
                id.as_str(),
                animation.loop_count,
                animation.delays_ms.len()
            );
            for delay in &animation.delays_ms {
                let _ = write!(output, "{delay},");
            }
            output.push('|');
            for frame in &animation.frames {
                for byte in frame.content_hash() {
                    let _ = write!(output, "{byte:02x}");
                }
                output.push(',');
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
    use std::sync::Arc;

    use ninocut_core::{AssetId, Color, Time};
    use ninocut_render::Frame;

    use super::{AnimatedImage, AssetMap};

    fn temp_root(label: &str) -> std::path::PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-engine-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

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
            4,
            4,
            vec![
                200, 100, 50, 255, 10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255,
            ]
            .repeat(4),
        )
        .unwrap();
        let jpeg_bytes = ninocut_codec::encode_jpeg(&jpeg_frame, 90).unwrap();
        let jpeg_path = root.join("still.jpeg");
        std::fs::write(&jpeg_path, jpeg_bytes).unwrap();
        let jpeg = assets
            .load_image(AssetId::new("jpeg").unwrap(), &jpeg_path)
            .unwrap();
        assert_eq!(jpeg.width(), 4);
        assert_eq!(jpeg.height(), 4);
        for y in 0..4 {
            for x in 0..4 {
                let pixel = jpeg.pixel(x, y).expect("JPEG pixel");
                assert_eq!(pixel[3], 255, "JPEG decodes opaque RGBA8");
            }
        }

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

    #[test]
    fn loads_tga_with_image_id_and_pcx_assets() {
        let root = temp_root("tga-pcx");
        let mut tga = Vec::with_capacity(31);
        tga.extend_from_slice(&[
            0x0A, // image ID length (also the PCX manufacturer byte)
            0x00, // no color map
            0x02, // uncompressed true-color
            0, 0, 0, 0, 0, // color map origin/length/depth
            0, 0, 0, 0, // x/y origin
            1, 0, // width
            1, 0, // height
            24,   // 24-bit BGR
            0x20, // top-left origin
        ]);
        tga.extend_from_slice(b"IMAGEID010");
        tga.extend_from_slice(&[30, 20, 10]);
        let tga_path = root.join("with-id.tga");
        std::fs::write(&tga_path, tga).unwrap();

        let pcx_frame = ninocut_codec::Frame::new(
            2,
            1,
            vec![10, 20, 30, 255, 40, 50, 60, 255],
        )
        .unwrap();
        let pcx_path = root.join("still.pcx");
        std::fs::write(&pcx_path, ninocut_codec::encode_pcx(&pcx_frame).unwrap()).unwrap();

        let mut assets = AssetMap::new();
        let tga = assets
            .load_image(AssetId::new("tga-id").unwrap(), &tga_path)
            .unwrap();
        assert_eq!((tga.width(), tga.height()), (1, 1));
        assert_eq!(tga.pixel(0, 0), Some([10, 20, 30, 255]));

        let pcx = assets
            .load_image(AssetId::new("pcx").unwrap(), &pcx_path)
            .unwrap();
        assert_eq!((pcx.width(), pcx.height()), (2, 1));
        assert_eq!(pcx.pixel(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(pcx.pixel(1, 0), Some([40, 50, 60, 255]));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loads_animated_gif_and_webp_with_timing_loop_and_still_semantics() {
        let root = temp_root("animated-assets");
        let gif_frames = vec![
            ninocut_codec::Frame::new(2, 2, vec![0, 0, 0, 255].repeat(4)).unwrap(),
            ninocut_codec::Frame::new(2, 2, vec![255, 255, 255, 255].repeat(4)).unwrap(),
        ];
        let gif_path = root.join("loop.gif");
        std::fs::write(&gif_path, ninocut_codec::encode_gif(&gif_frames, 10, 1, true).unwrap())
            .unwrap();
        let gif_once_path = root.join("once.gif");
        std::fs::write(
            &gif_once_path,
            ninocut_codec::encode_gif(&gif_frames, 10, 1, false).unwrap(),
        )
        .unwrap();
        let gif_still_path = root.join("still.gif");
        std::fs::write(
            &gif_still_path,
            ninocut_codec::encode_gif(&gif_frames[..1], 10, 1, true).unwrap(),
        )
        .unwrap();

        let webp_frames = vec![
            ninocut_codec::Frame::new(2, 2, vec![255, 0, 0, 255].repeat(4)).unwrap(),
            ninocut_codec::Frame::new(2, 2, vec![0, 0, 255, 255].repeat(4)).unwrap(),
        ];
        let webp_path = root.join("loop.webp");
        std::fs::write(
            &webp_path,
            ninocut_codec::encode_webp_animation(&webp_frames, 10, 1, true, 80, true).unwrap(),
        )
        .unwrap();
        let webp_once_path = root.join("once.webp");
        std::fs::write(
            &webp_once_path,
            ninocut_codec::encode_webp_animation(&webp_frames, 10, 1, false, 80, true).unwrap(),
        )
        .unwrap();
        let webp_still_path = root.join("still.webp");
        std::fs::write(
            &webp_still_path,
            ninocut_codec::encode_webp(&ninocut_codec::Frame::new(2, 2, vec![0, 255, 0, 255].repeat(4)).unwrap())
                .unwrap(),
        )
        .unwrap();

        let mut assets = AssetMap::new();
        let gif_id = AssetId::new("gif").unwrap();
        let gif_once_id = AssetId::new("gif-once").unwrap();
        let gif_still_id = AssetId::new("gif-still").unwrap();
        let webp_id = AssetId::new("webp").unwrap();
        let webp_once_id = AssetId::new("webp-once").unwrap();
        let webp_still_id = AssetId::new("webp-still").unwrap();
        for (id, path) in [
            (&gif_id, &gif_path),
            (&gif_once_id, &gif_once_path),
            (&gif_still_id, &gif_still_path),
            (&webp_id, &webp_path),
            (&webp_once_id, &webp_once_path),
            (&webp_still_id, &webp_still_path),
        ] {
            let _ = assets.load_image(id.clone(), path).unwrap();
        }
        assert_eq!(assets.images().count(), 6);
        assert_eq!(assets.animated_images().count(), 4);
        assert!(assets.animated_image(&gif_still_id).is_none());
        assert!(assets.animated_image(&webp_still_id).is_none());

        let gif = assets.animated_image(&gif_id).unwrap();
        assert_eq!(gif.delays_ms, vec![100, 100]);
        assert_eq!(gif.loop_count, 0);
        assert_eq!(gif.total_duration_ms(), 200);
        let gif_first = gif.frames[0].pixel(0, 0).unwrap();
        let gif_second = gif.frames[1].pixel(0, 0).unwrap();
        assert_ne!(gif_first, gif_second);
        assert_eq!(assets.image(&gif_id).unwrap().pixel(0, 0), Some(gif_first));
        assert_eq!(
            assets.image_at(&gif_id, Time::ZERO).unwrap().pixel(0, 0),
            Some(gif_first)
        );
        assert_eq!(
            assets
                .image_at(&gif_id, Time::new(99, 1000).unwrap())
                .unwrap()
                .pixel(0, 0),
            Some(gif_first)
        );
        assert_eq!(
            assets
                .image_at(&gif_id, Time::new(1, 10).unwrap())
                .unwrap()
                .pixel(0, 0),
            Some(gif_second)
        );
        assert_eq!(
            assets
                .image_at_seconds(&gif_id, 0.15)
                .unwrap()
                .pixel(0, 0),
            Some(gif_second)
        );
        assert_eq!(
            assets
                .image_at(&gif_id, Time::new(1, 5).unwrap())
                .unwrap()
                .pixel(0, 0),
            Some(gif_first),
            "infinite animations wrap after one cycle"
        );

        let gif_once = assets.animated_image(&gif_once_id).unwrap();
        assert_eq!(gif_once.loop_count, 1);
        assert_eq!(
            assets
                .image_at(&gif_once_id, Time::new(1, 5).unwrap())
                .unwrap()
                .pixel(0, 0),
            Some(gif_second),
            "finite animations hold the last frame after their cycles"
        );
        assert_eq!(
            assets
                .image_at(&gif_once_id, Time::new(10, 1).unwrap())
                .unwrap()
                .pixel(0, 0),
            Some(gif_second)
        );

        for (asset_id, first, second) in [
            (&webp_id, [255, 0, 0, 255], [0, 0, 255, 255]),
            (&webp_once_id, [255, 0, 0, 255], [0, 0, 255, 255]),
        ] {
            let animation = assets.animated_image(asset_id).unwrap();
            assert_eq!(animation.delays_ms, vec![100, 100]);
            assert_eq!(
                assets.image(asset_id).unwrap().pixel(0, 0),
                Some(first)
            );
            assert_eq!(
                assets.image_at_seconds(asset_id, 0.0).unwrap().pixel(0, 0),
                Some(first)
            );
            assert_eq!(
                assets.image_at_seconds(asset_id, 0.099).unwrap().pixel(0, 0),
                Some(first)
            );
            assert_eq!(
                assets.image_at_seconds(asset_id, 0.1).unwrap().pixel(0, 0),
                Some(second)
            );
        }
        assert_eq!(
            assets
                .image_at_seconds(&webp_id, 0.2)
                .unwrap()
                .pixel(0, 0),
            Some([255, 0, 0, 255])
        );
        assert_eq!(
            assets
                .image_at_seconds(&webp_once_id, 0.2)
                .unwrap()
                .pixel(0, 0),
            Some([0, 0, 255, 255])
        );
        assert_eq!(
            assets
                .image_at_seconds(&webp_once_id, 99.0)
                .unwrap()
                .pixel(0, 0),
            Some([0, 0, 255, 255])
        );

        let still_time = Time::new(1234, 1).unwrap();
        assert_eq!(
            assets.image_at(&gif_still_id, still_time).unwrap().pixel(0, 0),
            Some(gif_first)
        );
        assert_eq!(
            assets
                .image_at_seconds(&webp_still_id, 1234.5)
                .unwrap()
                .pixel(0, 0),
            Some([0, 255, 0, 255])
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn animated_image_validation_bounds_and_content_hash_invalidation() {
        let frame = Arc::new(Frame::filled(2, 2, Color::from_srgba8(255, 0, 0, 255)).unwrap());
        let blue = Arc::new(Frame::filled(2, 2, Color::from_srgba8(0, 0, 255, 255)).unwrap());
        let green = Arc::new(Frame::filled(2, 2, Color::from_srgba8(0, 255, 0, 255)).unwrap());

        let mut assets = AssetMap::new();
        let id = AssetId::new("anim").unwrap();
        let empty = AnimatedImage {
            frames: vec![],
            delays_ms: vec![],
            loop_count: 0,
        };
        assert!(matches!(
            assets.insert_animated_image(id.clone(), empty),
            Err(crate::EngineError::Invalid(_))
        ));
        assert!(assets.is_empty());

        let mismatch = AnimatedImage {
            frames: vec![Arc::clone(&frame), Arc::clone(&blue)],
            delays_ms: vec![100],
            loop_count: 0,
        };
        assert!(matches!(
            assets.insert_animated_image(id.clone(), mismatch),
            Err(crate::EngineError::Invalid(_))
        ));

        let different_sizes = AnimatedImage {
            frames: vec![
                Arc::clone(&frame),
                Arc::new(Frame::filled(3, 2, Color::BLACK).unwrap()),
            ],
            delays_ms: vec![10, 10],
            loop_count: 0,
        };
        assert!(matches!(
            assets.insert_animated_image(id.clone(), different_sizes),
            Err(crate::EngineError::Invalid(_))
        ));

        let too_many = AnimatedImage {
            frames: vec![Arc::clone(&frame); 4097],
            delays_ms: vec![10; 4097],
            loop_count: 0,
        };
        assert!(matches!(
            assets.insert_animated_image(id.clone(), too_many),
            Err(crate::EngineError::Invalid(_))
        ));

        let animation = AnimatedImage {
            frames: vec![Arc::clone(&frame), Arc::clone(&blue)],
            delays_ms: vec![100, 100],
            loop_count: 0,
        };
        assert_eq!(animation.total_duration_ms(), 200);
        assert_eq!(
            animation.frame_at_milliseconds(250).unwrap().pixel(0, 0),
            Some([255, 0, 0, 255])
        );
        let previous = assets
            .insert_animated_image(id.clone(), animation.clone())
            .unwrap();
        assert!(previous.is_none());
        let hash = assets.content_hash_hex();
        assert!(assets.animated_image(&id).is_some());

        let same = assets
            .insert_animated_image(id.clone(), animation.clone())
            .unwrap()
            .expect("previous animation returned");
        assert_eq!(same, animation);
        assert_eq!(assets.content_hash_hex(), hash);

        let mut changed_frames = animation.clone();
        changed_frames.frames[1] = Arc::clone(&green);
        let _ = assets
            .insert_animated_image(id.clone(), changed_frames)
            .unwrap();
        let hash_frames = assets.content_hash_hex();
        assert_ne!(hash_frames, hash);

        let mut changed_delays = animation.clone();
        changed_delays.delays_ms = vec![50, 150];
        let _ = assets
            .insert_animated_image(id.clone(), changed_delays)
            .unwrap();
        let hash_delays = assets.content_hash_hex();
        assert_ne!(hash_delays, hash);
        assert_ne!(hash_delays, hash_frames);

        let mut changed_loop = animation.clone();
        changed_loop.loop_count = 1;
        let _ = assets
            .insert_animated_image(id.clone(), changed_loop)
            .unwrap();
        assert_ne!(assets.content_hash_hex(), hash);
        assert_ne!(assets.content_hash_hex(), hash_delays);
        assert_eq!(
            assets
                .animated_image(&id)
                .unwrap()
                .frame_at_milliseconds(200)
                .unwrap()
                .pixel(0, 0),
            Some([0, 0, 255, 255]),
            "finite one-screen animation holds its last frame"
        );

        assert!(assets.remove(&id).is_some());
        assert!(assets.animated_image(&id).is_none());
        assert!(assets.image(&id).is_none());
    }
}