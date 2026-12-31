//! Resolved assets available to a scene render.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ninocut_core::{AssetId, Time, Vec2, Vec3};
use ninocut_3d::{
    Aabb, AlphaMode, Animation, AnimationChannel, AnimationInterpolation, AnimationOutput,
    AnimationProperty, AnimationSampler, AssetInfo, BufferInfo, Camera, CameraProjection,
    Diagnostic, DiagnosticSeverity, Image, ImageFormat, ImageSource, ImportContext, Light,
    LightKind, LocalTransform, MagFilter, Material, Mat4, Mesh, MinFilter, Node, Primitive,
    PrimitiveMode, Quat, Sampler, Scene, Scene3D, Skin, Texture, TextureRef, Trs, WrappingMode,
};
use ninocut_render::Frame;
use ninocut_scene::ContentHash;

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
    // The XWD v7 header is always big-endian; byte_order at offset 28 only
    // selects pixel data word/bit order (0 LSBFirst or 1 MSBFirst).
    let field = |index: usize| -> u32 {
        let offset = index * 4;
        let raw = [
            prefix[offset],
            prefix[offset + 1],
            prefix[offset + 2],
            prefix[offset + 3],
        ];
        u32::from_be_bytes(raw)
    };
    matches!(field(7), 0 | 1)
        && field(1) == 7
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

fn pict_record_at(bytes: &[u8], base: usize) -> bool {
    let end = base.saturating_add(16).min(bytes.len());
    if end < base.saturating_add(12) {
        return false;
    }
    let record = &bytes[base..end];
    let frame = &record[2..10];
    let top = i16::from_be_bytes([frame[0], frame[1]]);
    let left = i16::from_be_bytes([frame[2], frame[3]]);
    let bottom = i16::from_be_bytes([frame[4], frame[5]]);
    let right = i16::from_be_bytes([frame[6], frame[7]]);
    if top < 0 || left < 0 || bottom <= top || right <= left {
        return false;
    }
    let stanza = &record[10..];
    let v1 = stanza.len() >= 2 && stanza[0] == 0x11 && stanza[1] == 0x01;
    let v1_padded = stanza.len() >= 3 && stanza[0] == 0x00 && stanza[1] == 0x11 && stanza[2] == 0x01;
    let v2 = stanza.len() >= 6
        && stanza[..6] == [0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00];
    v1 || v1_padded || v2
}

fn looks_like_pict_prefix(prefix: &[u8]) -> bool {
    if prefix.starts_with(b"PICT") {
        return pict_record_at(prefix, 4);
    }
    if pict_record_at(prefix, 512) {
        return true;
    }
    pict_record_at(prefix, 0)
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
    /// Canonical content digests for models inserted via [`AssetMap::insert_model`].
    /// Path-loaded models keep the legacy `id@path;` key and do not need this.
    model_content_hashes: BTreeMap<AssetId, String>,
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
            } else {
                self.model_paths.remove(&target);
            }
            if let Some(hash) = self.model_content_hashes.get(source).cloned() {
                self.model_content_hashes.insert(target.clone(), hash);
            } else {
                self.model_content_hashes.remove(&target);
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
    /// compositing; 16-bit samples take the high byte), JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT, Sun Raster, SGI RGB, XWD, DPX, Cineon, EMF, WMF, TIFF,
    /// OpenEXR/, Radiance HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm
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
        let mut prefix = [0u8; 1024];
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
        let pict_magic = looks_like_pict_prefix(prefix);
        // TGA has no fixed magic, and its image ID length byte can be 0x0A,
        // which collides with the single-byte PCX manufacturer magic. Match
        // the codec probe order: a valid TGA header wins over PCX, and a
        // validated PICT record wins over a coincidental 0x0A leading byte.
        let pcx_magic = prefix.first() == Some(&0x0A) && !tga_magic && !pict_magic;
        let sunraster_magic = prefix.starts_with(&[0x59, 0xA6, 0x6A, 0x95]);
        let sgi_magic = prefix.starts_with(&[0x01, 0xDA]);
        let xwd_magic = looks_like_xwd_prefix(prefix);
        let dpx_magic = prefix.starts_with(b"SDPX") || prefix.starts_with(b"XPDS");
        let cineon_magic = prefix.starts_with(&[0x80, 0x2A, 0x5F, 0xD7]);
        let emf_magic = prefix.len() >= 48
            && u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) == 1
            && {
                let size = u32::from_le_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
                size >= 88 && size % 4 == 0
            }
            && u32::from_le_bytes([prefix[40], prefix[41], prefix[42], prefix[43]]) == 0x464D_4520
            && u32::from_le_bytes([prefix[44], prefix[45], prefix[46], prefix[47]]) == 0x0001_0000;
        let wmf_magic = (prefix.len() >= 4
            && u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) == 0x9AC6_CDD7)
            || (prefix.len() >= 18
                && {
                    let mt_type = u16::from_le_bytes([prefix[0], prefix[1]]);
                    let header_words = u16::from_le_bytes([prefix[2], prefix[3]]);
                    let version = u16::from_le_bytes([prefix[4], prefix[5]]);
                    let size_low = u32::from(u16::from_le_bytes([prefix[6], prefix[7]]));
                    let size_high = u32::from(u16::from_le_bytes([prefix[8], prefix[9]]));
                    let size_words = size_low | (size_high << 16);
                    let max_record =
                        u32::from_le_bytes([prefix[12], prefix[13], prefix[14], prefix[15]]);
                    (mt_type == 1 || mt_type == 2)
                        && header_words == 9
                        && (version == 0x0300 || version == 0x0100)
                        && size_words >= 12
                        && max_record >= 3
                });
        let netpbm_magic = prefix.len() >= 3
            && prefix[0] == b'P'
            && (b'1'..=b'7').contains(&prefix[1])
            && (prefix[2].is_ascii_whitespace() || prefix[2] == b'#');
        let psd_magic = prefix.starts_with(b"8BPS");
        const JXL_CONTAINER_SIGNATURE: [u8; 12] = [
            0x00, 0x00, 0x00, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a,
        ];
        let jxl_magic = prefix.starts_with(&[0xff, 0x0a])
            || prefix.starts_with(&JXL_CONTAINER_SIGNATURE)
            || (prefix.len() >= 4
                && prefix.len() < JXL_CONTAINER_SIGNATURE.len()
                && JXL_CONTAINER_SIGNATURE.starts_with(prefix));
        const JPEG2000_JP2_SIGNATURE: [u8; 12] = [
            0x00, 0x00, 0x00, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a,
        ];
        const JPEG2000_J2K_SIGNATURE: [u8; 4] = [0xff, 0x4f, 0xff, 0x51];
        let jpeg2000_magic = prefix.starts_with(&JPEG2000_JP2_SIGNATURE)
            || prefix.starts_with(&JPEG2000_J2K_SIGNATURE)
            || (prefix.len() >= 4
                && prefix.len() < JPEG2000_JP2_SIGNATURE.len()
                && JPEG2000_JP2_SIGNATURE.starts_with(prefix))
            || (prefix.len() >= 2
                && prefix.len() < JPEG2000_J2K_SIGNATURE.len()
                && JPEG2000_J2K_SIGNATURE.starts_with(prefix));
        let frame = if png_magic
            || (!gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
                && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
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
            && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
            && !tiff_magic
            && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !exr_magic && !hdr_magic && !icns_magic && !avif_magic && !heif_magic && !qoi_magic && !jxl_magic && !jpeg2000_magic && !netpbm_magic && !psd_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !netpbm_magic && !psd_magic
                && !jxl_magic && !jpeg2000_magic
                && extension == "qoi")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_qoi(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode QOI image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "QOI", path)?
        } else if jxl_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !jpeg2000_magic
                && !netpbm_magic && !psd_magic
                && extension == "jxl")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_jxl(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode JPEG XL image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "JPEG XL", path)?
        } else if jpeg2000_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic
                && !jxl_magic
                && !netpbm_magic && !psd_magic
                && matches!(extension.as_str(), "jp2" | "j2k" | "j2c" | "jph"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_jpeg2000(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode JPEG 2000 image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "JPEG 2000", path)?
        } else if netpbm_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !ico_magic && !cur_magic && !xbm_magic && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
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
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !cur_magic
                && !xpm_magic && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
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
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !cur_magic
                && !xbm_magic
                && !sunraster_magic && !sgi_magic && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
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
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !emf_magic
                && !wmf_magic
                && extension == "pcx")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_pcx(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode PCX image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "PCX", path)?
        } else if pict_magic
            || (!png_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && !pcx_magic
                && !xwd_magic
                && !dpx_magic
                && !cineon_magic
                && !emf_magic
                && !wmf_magic
                && (extension == "pict" || extension == "pct"))
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_pict(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode PICT image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "PICT", path)?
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
                && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !pcx_magic && !pict_magic && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !pcx_magic && !pict_magic
                && !xwd_magic && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !pcx_magic && !pict_magic
                && !xwd_magic
                && !dpx_magic && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
                && !pcx_magic && !pict_magic
                && !xwd_magic
                && !dpx_magic
                && !cineon_magic && !emf_magic && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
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
        } else if emf_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic && !pict_magic
                && !xwd_magic
                && !dpx_magic
                && !cineon_magic
                && !emf_magic
                && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && extension == "emf")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_emf(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode EMF image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "EMF", path)?
        } else if wmf_magic
            || (!png_magic
                && !gif_magic
                && !webp_magic
                && !jpeg_magic
                && !bmp_magic
                && !ico_magic
                && !cur_magic
                && !pcx_magic && !pict_magic
                && !xwd_magic
                && !dpx_magic
                && !cineon_magic
                && !emf_magic
                && !wmf_magic
                && !dds_magic
                && !ktx2_magic
                && !tiff_magic
                && !exr_magic
                && !hdr_magic
                && !icns_magic
                && !avif_magic
                && !heif_magic
                && !qoi_magic && !jxl_magic && !jpeg2000_magic
                && !netpbm_magic
                && !psd_magic
                && !xbm_magic
                && !xpm_magic
                && !sunraster_magic
                && !sgi_magic
                && extension == "wmf")
        {
            let bytes = read_image_bytes_bounded(path)?;
            let decoded = ninocut_codec::decode_wmf(&bytes).map_err(|error| {
                EngineError::invalid(format!("decode WMF image {}: {error}", path.display()))
            })?;
            codec_frame_to_render(decoded, "WMF", path)?
        } else {
            return Err(EngineError::invalid(format!(
                "unsupported image asset format {}; expected PNG, GIF, WebP, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm (PNM/PPM/PGM/PBM/PAM), or PSD",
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
        self.images.is_empty()
            && self.animated_images.is_empty()
            && self.video_frames.is_empty()
            && self.models.is_empty()
            && self.model_paths.is_empty()
            && self.model_content_hashes.is_empty()
    }

    /// Remove every cached asset stored under `id` (still/animated image,
    /// video frame, model, and model source path/content digest). Returns the
    /// removed still image for compatibility with the previous behavior.
    pub fn remove(&mut self, id: &AssetId) -> Option<Arc<Frame>> {
        self.animated_images.remove(id);
        self.video_frames.remove(id);
        self.models.remove(id);
        self.model_paths.remove(id);
        self.model_content_hashes.remove(id);
        self.images.remove(id)
    }

    pub fn load_model(&mut self, id: AssetId, path: &Path) -> EngineResult<Arc<Scene3D>> {
        let model = Arc::new(
            ninocut_3d::import_path(path)
                .map_err(|error| crate::EngineError::invalid(format!("3D import: {error}")))?,
        );
        self.model_paths.insert(id.clone(), path.to_path_buf());
        self.model_content_hashes.remove(&id);
        self.models.insert(id, Arc::clone(&model));
        Ok(model)
    }

    pub fn insert_model(&mut self, id: AssetId, model: Scene3D) -> Option<Arc<Scene3D>> {
        self.model_paths.remove(&id);
        let digest = model_content_hash_hex(&model);
        self.model_content_hashes.insert(id.clone(), digest);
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
    /// image timing and frames, video frames, model paths, and inserted model
    /// content. Used as part of the render-cache key so swapped or re-decoded
    /// assets invalidate frames.
    ///
    /// Path-loaded models keep the legacy `{id}@{path};` entry unchanged.
    /// Models inserted directly via [`AssetMap::insert_model`] have no source
    /// path and contribute `model:{id}:{digest};`, where `digest` is a
    /// stable BLAKE3 fingerprint of the canonical binary `Scene3D` data.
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
        for (id, model) in &self.models {
            if self.model_paths.contains_key(id) {
                continue;
            }
            if let Some(digest) = self.model_content_hashes.get(id) {
                let _ = write!(output, "model:{}:{digest};", id.as_str());
            } else {
                let digest = model_content_hash_hex(model);
                let _ = write!(output, "model:{}:{digest};", id.as_str());
            }
        }
        output
    }
}

#[derive(Default)]
struct CanonicalModelWriter {
    bytes: Vec<u8>,
}

impl CanonicalModelWriter {
    fn tag(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn boolean(&mut self, value: bool) {
        self.tag(u8::from(value));
    }

    fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn usize(&mut self, value: usize) {
        self.u64(u64::try_from(value).unwrap_or(u64::MAX));
    }

    fn f32(&mut self, value: f32) {
        self.u32(value.to_bits());
    }

    fn f64(&mut self, value: f64) {
        self.u64(value.to_bits());
    }

    fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    fn str(&mut self, value: &str) {
        self.usize(value.len());
        self.raw(value.as_bytes());
    }

    fn opt_str(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.tag(1);
                self.str(value);
            }
            None => self.tag(0),
        }
    }

    fn opt_usize(&mut self, value: Option<usize>) {
        match value {
            Some(value) => {
                self.tag(1);
                self.usize(value);
            }
            None => self.tag(0),
        }
    }

    fn opt_f32(&mut self, value: Option<f32>) {
        match value {
            Some(value) => {
                self.tag(1);
                self.f32(value);
            }
            None => self.tag(0),
        }
    }

    fn opt<T>(&mut self, value: Option<&T>, mut encode: impl FnMut(&mut Self, &T)) {
        match value {
            Some(value) => {
                self.tag(1);
                encode(self, value);
            }
            None => self.tag(0),
        }
    }

    fn slice<T>(&mut self, values: &[T], mut encode: impl FnMut(&mut Self, &T)) {
        self.usize(values.len());
        for value in values {
            encode(self, value);
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.usize(bytes.len());
        self.raw(bytes);
    }
}

fn encode_vec2(writer: &mut CanonicalModelWriter, value: &Vec2) {
    writer.f32(value.x);
    writer.f32(value.y);
}

fn encode_vec3(writer: &mut CanonicalModelWriter, value: &Vec3) {
    writer.f32(value.x);
    writer.f32(value.y);
    writer.f32(value.z);
}

fn encode_quat(writer: &mut CanonicalModelWriter, value: &Quat) {
    writer.f32(value.x);
    writer.f32(value.y);
    writer.f32(value.z);
    writer.f32(value.w);
}

fn encode_matrix(writer: &mut CanonicalModelWriter, value: &Mat4) {
    for column in &value.cols {
        for component in column {
            writer.f32(*component);
        }
    }
}

fn encode_local_transform(writer: &mut CanonicalModelWriter, value: &LocalTransform) {
    match value {
        LocalTransform::Matrix { cols } => {
            writer.tag(0);
            for column in cols {
                for component in column {
                    writer.f32(*component);
                }
            }
        }
        LocalTransform::Trs(Trs {
            translation,
            rotation,
            scale,
        }) => {
            writer.tag(1);
            encode_vec3(writer, translation);
            encode_quat(writer, rotation);
            encode_vec3(writer, scale);
        }
    }
}

fn encode_aabb(writer: &mut CanonicalModelWriter, value: &Aabb) {
    encode_vec3(writer, &value.min);
    encode_vec3(writer, &value.max);
}

fn encode_import_context(writer: &mut CanonicalModelWriter, value: &ImportContext) {
    writer.opt_usize(value.node);
    writer.opt_usize(value.scene);
    writer.opt_usize(value.mesh);
    writer.opt_usize(value.primitive);
    writer.opt_usize(value.accessor);
    writer.opt_usize(value.buffer);
    writer.opt_usize(value.buffer_view);
    writer.opt_usize(value.image);
    writer.opt_usize(value.texture);
    writer.opt_usize(value.material);
    writer.opt_usize(value.camera);
    writer.opt_usize(value.skin);
    writer.opt_usize(value.animation);
    writer.opt_usize(value.channel);
    writer.opt_usize(value.sampler);
}

fn encode_primitive_mode(writer: &mut CanonicalModelWriter, value: PrimitiveMode) {
    let tag = match value {
        PrimitiveMode::Points => 0,
        PrimitiveMode::Lines => 1,
        PrimitiveMode::LineLoop => 2,
        PrimitiveMode::LineStrip => 3,
        PrimitiveMode::Triangles => 4,
        PrimitiveMode::TriangleStrip => 5,
        PrimitiveMode::TriangleFan => 6,
    };
    writer.tag(tag);
}

fn encode_alpha_mode(writer: &mut CanonicalModelWriter, value: AlphaMode) {
    let tag = match value {
        AlphaMode::Opaque => 0,
        AlphaMode::Mask => 1,
        AlphaMode::Blend => 2,
    };
    writer.tag(tag);
}

fn encode_image_format(writer: &mut CanonicalModelWriter, value: ImageFormat) {
    let tag = match value {
        ImageFormat::Png => 0,
        ImageFormat::Jpeg => 1,
        ImageFormat::WebP => 2,
        ImageFormat::Ktx2 => 3,
        ImageFormat::Unknown => 4,
    };
    writer.tag(tag);
}

fn encode_image_source(writer: &mut CanonicalModelWriter, value: &ImageSource) {
    match value {
        ImageSource::BufferView { buffer_view } => {
            writer.tag(0);
            writer.usize(*buffer_view);
        }
        ImageSource::Uri(uri) => {
            writer.tag(1);
            writer.str(uri);
        }
    }
}

fn encode_mag_filter(writer: &mut CanonicalModelWriter, value: MagFilter) {
    let tag = match value {
        MagFilter::Nearest => 0,
        MagFilter::Linear => 1,
    };
    writer.tag(tag);
}

fn encode_min_filter(writer: &mut CanonicalModelWriter, value: MinFilter) {
    let tag = match value {
        MinFilter::Nearest => 0,
        MinFilter::Linear => 1,
        MinFilter::NearestMipmapNearest => 2,
        MinFilter::LinearMipmapNearest => 3,
        MinFilter::NearestMipmapLinear => 4,
        MinFilter::LinearMipmapLinear => 5,
    };
    writer.tag(tag);
}

fn encode_wrapping_mode(writer: &mut CanonicalModelWriter, value: WrappingMode) {
    let tag = match value {
        WrappingMode::ClampToEdge => 0,
        WrappingMode::MirroredRepeat => 1,
        WrappingMode::Repeat => 2,
    };
    writer.tag(tag);
}

fn encode_camera_projection(writer: &mut CanonicalModelWriter, value: &CameraProjection) {
    match value {
        CameraProjection::Perspective {
            aspect_ratio,
            yfov,
            zfar,
            znear,
        } => {
            writer.tag(0);
            writer.opt_f32(*aspect_ratio);
            writer.f32(*yfov);
            writer.opt_f32(*zfar);
            writer.f32(*znear);
        }
        CameraProjection::Orthographic {
            xmag,
            ymag,
            zfar,
            znear,
        } => {
            writer.tag(1);
            writer.f32(*xmag);
            writer.f32(*ymag);
            writer.f32(*zfar);
            writer.f32(*znear);
        }
    }
}

fn encode_light_kind(writer: &mut CanonicalModelWriter, value: &LightKind) {
    match value {
        LightKind::Directional => writer.tag(0),
        LightKind::Point => writer.tag(1),
        LightKind::Spot {
            inner_cone_angle,
            outer_cone_angle,
        } => {
            writer.tag(2);
            writer.f32(*inner_cone_angle);
            writer.f32(*outer_cone_angle);
        }
    }
}

fn encode_animation_property(writer: &mut CanonicalModelWriter, value: AnimationProperty) {
    let tag = match value {
        AnimationProperty::Translation => 0,
        AnimationProperty::Rotation => 1,
        AnimationProperty::Scale => 2,
        AnimationProperty::Weights => 3,
    };
    writer.tag(tag);
}

fn encode_animation_interpolation(
    writer: &mut CanonicalModelWriter,
    value: AnimationInterpolation,
) {
    let tag = match value {
        AnimationInterpolation::Linear => 0,
        AnimationInterpolation::Step => 1,
        AnimationInterpolation::CubicSpline => 2,
    };
    writer.tag(tag);
}

fn encode_animation_output(writer: &mut CanonicalModelWriter, value: &AnimationOutput) {
    match value {
        AnimationOutput::Translations { values } => {
            writer.tag(0);
            writer.slice(values, |writer, value| encode_vec3(writer, value));
        }
        AnimationOutput::Rotations { values } => {
            writer.tag(1);
            writer.slice(values, |writer, value| encode_quat(writer, value));
        }
        AnimationOutput::Scales { values } => {
            writer.tag(2);
            writer.slice(values, |writer, value| encode_vec3(writer, value));
        }
        AnimationOutput::Weights {
            values,
            values_per_keyframe,
        } => {
            writer.tag(3);
            writer.slice(values, |writer, value| writer.f32(*value));
            writer.usize(*values_per_keyframe);
        }
    }
}

fn encode_primitive(writer: &mut CanonicalModelWriter, value: &Primitive) {
    writer.slice(&value.positions, |writer, value| {
        encode_vec3(writer, value);
    });
    writer.slice(&value.normals, |writer, value| {
        encode_vec3(writer, value);
    });
    writer.slice(&value.tex_coords, |writer, tex_coords| {
        writer.slice(tex_coords, |writer, value| encode_vec2(writer, value));
    });
    writer.opt(value.joints_0.as_ref(), |writer, joints| {
        writer.slice(joints, |writer, joint| {
            for value in joint {
                writer.u16(*value);
            }
        });
    });
    writer.opt(value.weights_0.as_ref(), |writer, weights| {
        writer.slice(weights, |writer, weight| {
            for value in weight {
                writer.f32(*value);
            }
        });
    });
    writer.slice(&value.indices, |writer, value| writer.u32(*value));
    writer.boolean(value.indexed);
    encode_primitive_mode(writer, value.mode);
    writer.opt_usize(value.material);
    encode_aabb(writer, &value.bounds);
    writer.usize(value.morph_target_count);
}

fn encode_scene(writer: &mut CanonicalModelWriter, value: &Scene) {
    writer.opt_str(value.name.as_deref());
    writer.slice(&value.nodes, |writer, value| writer.usize(*value));
}

fn encode_node(writer: &mut CanonicalModelWriter, value: &Node) {
    writer.opt_str(value.name.as_deref());
    writer.opt_usize(value.parent);
    writer.slice(&value.children, |writer, value| writer.usize(*value));
    encode_local_transform(writer, &value.local_transform);
    writer.opt_usize(value.mesh);
    writer.opt_usize(value.skin);
    writer.opt_usize(value.camera);
    writer.opt_usize(value.light);
    writer.opt(value.weights.as_ref(), |writer, weights| {
        writer.slice(weights, |writer, value| writer.f32(*value));
    });
}

fn encode_mesh(writer: &mut CanonicalModelWriter, value: &Mesh) {
    writer.opt_str(value.name.as_deref());
    writer.slice(&value.primitives, encode_primitive);
    writer.opt(value.weights.as_ref(), |writer, weights| {
        writer.slice(weights, |writer, value| writer.f32(*value));
    });
}

fn encode_texture_ref(writer: &mut CanonicalModelWriter, value: &TextureRef) {
    writer.usize(value.texture);
    writer.u32(value.tex_coord);
    writer.opt_f32(value.scale);
    writer.opt_f32(value.strength);
}

fn encode_material(writer: &mut CanonicalModelWriter, value: &Material) {
    writer.opt_str(value.name.as_deref());
    for component in value.base_color_factor {
        writer.f32(component);
    }
    writer.f32(value.metallic_factor);
    writer.f32(value.roughness_factor);
    encode_vec3(writer, &value.emissive_factor);
    encode_alpha_mode(writer, value.alpha_mode);
    writer.opt_f32(value.alpha_cutoff);
    writer.boolean(value.double_sided);
    writer.opt(value.base_color_texture.as_ref(), encode_texture_ref);
    writer.opt(
        value.metallic_roughness_texture.as_ref(),
        encode_texture_ref,
    );
    writer.opt(value.normal_texture.as_ref(), encode_texture_ref);
    writer.opt(value.occlusion_texture.as_ref(), encode_texture_ref);
    writer.opt(value.emissive_texture.as_ref(), encode_texture_ref);
}

fn encode_image(writer: &mut CanonicalModelWriter, value: &Image) {
    writer.opt_str(value.name.as_deref());
    writer.opt_str(value.mime_type.as_deref());
    encode_image_format(writer, value.format);
    writer.opt(value.bytes.as_ref(), |writer, bytes| {
        writer.bytes(bytes);
    });
    encode_image_source(writer, &value.source);
}

fn encode_texture(writer: &mut CanonicalModelWriter, value: &Texture) {
    writer.opt_str(value.name.as_deref());
    writer.opt_usize(value.sampler);
    writer.opt_usize(value.source);
}

fn encode_sampler(writer: &mut CanonicalModelWriter, value: &Sampler) {
    writer.opt_str(value.name.as_deref());
    writer.opt(value.mag_filter.as_ref(), |writer, value| {
        encode_mag_filter(writer, *value);
    });
    writer.opt(value.min_filter.as_ref(), |writer, value| {
        encode_min_filter(writer, *value);
    });
    encode_wrapping_mode(writer, value.wrap_s);
    encode_wrapping_mode(writer, value.wrap_t);
}

fn encode_camera(writer: &mut CanonicalModelWriter, value: &Camera) {
    writer.opt_str(value.name.as_deref());
    encode_camera_projection(writer, &value.projection);
}

fn encode_light(writer: &mut CanonicalModelWriter, value: &Light) {
    writer.opt_str(value.name.as_deref());
    encode_vec3(writer, &value.color);
    writer.f32(value.intensity);
    writer.opt_f32(value.range);
    encode_light_kind(writer, &value.kind);
}

fn encode_skin(writer: &mut CanonicalModelWriter, value: &Skin) {
    writer.opt_str(value.name.as_deref());
    writer.slice(&value.joints, |writer, value| writer.usize(*value));
    writer.slice(&value.inverse_bind_matrices, encode_matrix);
    writer.opt_usize(value.skeleton);
}

fn encode_animation_channel(writer: &mut CanonicalModelWriter, value: &AnimationChannel) {
    writer.usize(value.node);
    encode_animation_property(writer, value.property);
    writer.usize(value.sampler);
}

fn encode_animation_sampler(writer: &mut CanonicalModelWriter, value: &AnimationSampler) {
    writer.slice(&value.input, |writer, value| writer.f64(*value));
    encode_animation_output(writer, &value.output);
    encode_animation_interpolation(writer, value.interpolation);
}

fn encode_animation(writer: &mut CanonicalModelWriter, value: &Animation) {
    writer.opt_str(value.name.as_deref());
    writer.slice(&value.channels, encode_animation_channel);
    writer.slice(&value.samplers, encode_animation_sampler);
}

fn encode_buffer_info(writer: &mut CanonicalModelWriter, value: &BufferInfo) {
    writer.opt_str(value.name.as_deref());
    writer.usize(value.byte_length);
    writer.opt_str(value.uri.as_deref());
}

fn encode_diagnostic_severity(writer: &mut CanonicalModelWriter, value: DiagnosticSeverity) {
    let tag = match value {
        DiagnosticSeverity::Info => 0,
        DiagnosticSeverity::Warning => 1,
        DiagnosticSeverity::Error => 2,
    };
    writer.tag(tag);
}

fn encode_diagnostic(writer: &mut CanonicalModelWriter, value: &Diagnostic) {
    encode_diagnostic_severity(writer, value.severity);
    writer.str(&value.code);
    writer.str(&value.message);
    writer.opt(value.context.as_ref(), encode_import_context);
}

fn encode_scene3d(writer: &mut CanonicalModelWriter, value: &Scene3D) {
    encode_asset_info(writer, &value.asset);
    writer.slice(&value.scenes, encode_scene);
    writer.opt_usize(value.default_scene);
    writer.slice(&value.nodes, encode_node);
    writer.slice(&value.meshes, encode_mesh);
    writer.slice(&value.materials, encode_material);
    writer.slice(&value.images, encode_image);
    writer.slice(&value.textures, encode_texture);
    writer.slice(&value.samplers, encode_sampler);
    writer.slice(&value.cameras, encode_camera);
    writer.slice(&value.lights, encode_light);
    writer.slice(&value.skins, encode_skin);
    writer.slice(&value.animations, encode_animation);
    writer.slice(&value.buffers, encode_buffer_info);
    writer.slice(&value.extensions_used, |writer, value| writer.str(value));
    writer.slice(&value.extensions_required, |writer, value| {
        writer.str(value);
    });
    writer.slice(&value.diagnostics, encode_diagnostic);
}

fn encode_asset_info(writer: &mut CanonicalModelWriter, value: &AssetInfo) {
    writer.str(&value.version);
    writer.opt_str(value.generator.as_deref());
    writer.opt_str(value.copyright.as_deref());
}

fn model_content_hash_hex(model: &Scene3D) -> String {
    let mut writer = CanonicalModelWriter::default();
    encode_scene3d(&mut writer, model);
    ContentHash::of(&writer.bytes).to_hex()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ninocut_3d::{Material, Scene3D};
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

        let pict_path = root.join("still.pict");
        std::fs::write(&pict_path, ninocut_codec::encode_pict(&pcx_frame).unwrap()).unwrap();
        let pict = assets
            .load_image(AssetId::new("pict").unwrap(), &pict_path)
            .unwrap();
        assert_eq!((pict.width(), pict.height()), (2, 1));
        assert_eq!(pict.pixel(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(pict.pixel(1, 0), Some([40, 50, 60, 255]));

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

    #[test]
    fn remove_clears_every_asset_cache_including_video_and_models() {
        let root = temp_root("remove-caches");
        let gltf_path = root.join("minimal.gltf");
        std::fs::write(&gltf_path, br#"{"asset":{"version":"2.0"}}"#).unwrap();

        let mut assets = AssetMap::new();
        let empty_hash = assets.content_hash_hex();
        let id = AssetId::new("shared").unwrap();
        assets.insert_image(id.clone(), Frame::filled(1, 1, Color::BLACK).unwrap());
        let animation_frame = Arc::new(Frame::filled(1, 1, Color::BLACK).unwrap());
        assets
            .insert_animated_image(
                id.clone(),
                AnimatedImage {
                    frames: vec![animation_frame],
                    delays_ms: vec![10],
                    loop_count: 0,
                },
            )
            .unwrap();
        assets.insert_video_frame(id.clone(), Frame::filled(1, 1, Color::BLACK).unwrap());
        assets.load_model(id.clone(), &gltf_path).unwrap();

        assert!(assets.image(&id).is_some());
        assert!(assets.animated_image(&id).is_some());
        assert!(assets.video_frame(&id).is_some());
        assert!(assets.model(&id).is_some());
        assert!(assets.model_paths.contains_key(&id));
        assert!(!assets.is_empty());

        assert!(assets.remove(&id).is_some());
        assert!(assets.image(&id).is_none());
        assert!(assets.animated_image(&id).is_none());
        assert!(assets.video_frame(&id).is_none());
        assert!(assets.model(&id).is_none());
        assert!(assets.model_paths.is_empty());
        assert!(assets.model_content_hashes.is_empty());
        assert!(assets.video_frames().count() == 0);
        assert!(assets.models().count() == 0);
        assert!(assets.is_empty());
        assert_eq!(assets.content_hash_hex(), empty_hash);

        let model_id = AssetId::new("inserted").unwrap();
        assets.insert_model(model_id.clone(), Scene3D::default());
        assert!(assets.model_content_hashes.contains_key(&model_id));
        assert!(assets.remove(&model_id).is_none());
        assert!(assets.model(&model_id).is_none());
        assert!(assets.model_content_hashes.is_empty());
        assert!(assets.is_empty());
        assert_eq!(assets.content_hash_hex(), empty_hash);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn inserted_model_content_changes_hash_and_invalidates_cache_key() {
        let mut assets = AssetMap::new();
        let empty_hash = assets.content_hash_hex();
        let id = AssetId::new("mesh").unwrap();

        let mut first = Scene3D::default();
        first.asset.generator = Some("generator-a".to_string());
        let mut second = first.clone();
        second.asset.generator = Some("generator-b".to_string());

        assert!(assets.insert_model(id.clone(), first.clone()).is_none());
        assert!(!assets.is_empty());
        let first_hash = assets.content_hash_hex();
        assert_ne!(first_hash, empty_hash);
        assert!(first_hash.starts_with("model:mesh:"));
        assert!(first_hash.ends_with(';'));
        assert_eq!(
            assets.content_hash_hex(),
            first_hash,
            "same content must hash deterministically"
        );

        let replaced = assets.insert_model(id.clone(), first.clone()).unwrap();
        assert_eq!(replaced.asset.generator.as_deref(), Some("generator-a"));
        assert_eq!(assets.content_hash_hex(), first_hash);

        let previous = assets.insert_model(id.clone(), second).unwrap();
        assert_eq!(previous.asset.generator.as_deref(), Some("generator-a"));
        let second_hash = assets.content_hash_hex();
        assert_ne!(second_hash, first_hash);

        let cube = ninocut_3d::cube(ninocut_core::Vec3::new(1.0, 1.0, 1.0)).unwrap();
        let scaled_cube = ninocut_3d::cube(ninocut_core::Vec3::new(2.0, 1.0, 1.0)).unwrap();
        assets.insert_model(id.clone(), cube);
        let cube_hash = assets.content_hash_hex();
        assets.insert_model(id.clone(), scaled_cube);
        let scaled_hash = assets.content_hash_hex();
        assert_ne!(cube_hash, scaled_hash);
        assert_ne!(cube_hash, second_hash);
        assert_ne!(scaled_hash, second_hash);

        let mut nan_scene = Scene3D::default();
        nan_scene.materials.push(Material {
            emissive_factor: ninocut_core::Vec3::new(f32::NAN, 0.0, 0.0),
            ..Material::default()
        });
        let mut inf_scene = nan_scene.clone();
        inf_scene.materials[0].emissive_factor.x = f32::INFINITY;
        assets.insert_model(id.clone(), nan_scene);
        let nan_hash = assets.content_hash_hex();
        assets.insert_model(id.clone(), inf_scene);
        let inf_hash = assets.content_hash_hex();
        assert_ne!(
            nan_hash, inf_hash,
            "non-finite float bits must remain distinguishable"
        );

        assert!(assets.remove(&id).is_none());
        assert!(assets.model(&id).is_none());
        assert!(assets.model_content_hashes.is_empty());
        assert!(assets.is_empty());
        assert_eq!(assets.content_hash_hex(), empty_hash);
    }

    #[test]
    fn path_loaded_model_hash_stays_compatible_and_alias_copies_content_digest() {
        let root = temp_root("model-path-hash");
        let gltf_path = root.join("minimal.gltf");
        std::fs::write(&gltf_path, br#"{"asset":{"version":"2.0"}}"#).unwrap();

        let mut assets = AssetMap::new();
        let id = AssetId::new("pathmodel").unwrap();
        assets.load_model(id.clone(), &gltf_path).unwrap();
        let path_hash = assets.content_hash_hex();
        assert_eq!(path_hash, format!("{}@{};", id.as_str(), gltf_path.display()));
        assert!(!assets.is_empty());
        assert!(assets.model_content_hashes.is_empty());

        assert!(assets.remove(&id).is_none());
        assert!(assets.model_paths.is_empty());
        assert!(assets.models().count() == 0);
        assert!(assets.is_empty());
        assert_eq!(
            assets.content_hash_hex(),
            AssetMap::new().content_hash_hex()
        );

        assets.load_model(id.clone(), &gltf_path).unwrap();
        assets.insert_model(id.clone(), Scene3D::default());
        assert!(assets.model_paths.is_empty());
        assert_eq!(assets.model_content_hashes.len(), 1);
        let inserted_hash = assets.content_hash_hex();
        assert_ne!(inserted_hash, path_hash);
        assert!(inserted_hash.starts_with("model:pathmodel:"));
        assert!(!inserted_hash.contains(&format!("@{}", gltf_path.display())));

        let source = AssetId::new("source-model").unwrap();
        let target = AssetId::new("aliased-model").unwrap();
        assets.insert_model(source.clone(), Scene3D::default());
        assert!(assets.alias_asset(&source, target.clone()));
        assert!(assets.model(&target).is_some());
        let aliased_hash = assets.content_hash_hex();
        assert!(aliased_hash.contains("model:source-model:"));
        assert!(aliased_hash.contains("model:aliased-model:"));
        let source_digest = assets.model_content_hashes.get(&source).cloned();
        assert_eq!(assets.model_content_hashes.get(&target).cloned(), source_digest);

        let _ = std::fs::remove_dir_all(root);
    }
    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn compressed_dds_4x4(dxgi_format: u32, block: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(164);
        out.extend_from_slice(b"DDS ");
        let fields: [u32; 31] = [
            124, 0x0000_1007, 4, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0x4,
            u32::from_le_bytes(*b"DX10"), 0, 0, 0, 0, 0, 0x1000, 0, 0, 0, 0,
        ];
        for value in fields {
            push_u32(&mut out, value);
        }
        push_u32(&mut out, dxgi_format);
        push_u32(&mut out, 3);
        push_u32(&mut out, 0);
        push_u32(&mut out, 1);
        push_u32(&mut out, 0);
        out.extend_from_slice(block);
        out
    }

    fn compressed_ktx2_4x4(vk_format: u32, color_model: u8, block: &[u8]) -> Vec<u8> {
        const IDENTIFIER: [u8; 12] = [
            0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
        ];
        let mut dfd = Vec::new();
        push_u32(&mut dfd, 44);
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, 2 | (40 << 16));
        push_u32(&mut dfd, u32::from(color_model) | (1 << 8) | (1 << 16));
        push_u32(&mut dfd, 0x0000_0303);
        push_u32(&mut dfd, 16);
        push_u32(&mut dfd, 0);
        let (channel_byte, sample_lower, sample_upper) = match vk_format {
            143 => (0x80u32, 0u32, 0x3F80_0000u32),
            144 => (0xC0, 0xBF80_0000, 0x3F80_0000),
            _ => (0, 0, u32::MAX),
        };
        push_u32(&mut dfd, (127 << 16) | (channel_byte << 24));
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, sample_lower);
        push_u32(&mut dfd, sample_upper);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&IDENTIFIER);
        push_u32(&mut bytes, vk_format);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 4);
        push_u32(&mut bytes, 4);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 1);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 104);
        push_u32(&mut bytes, dfd.len() as u32);
        push_u32(&mut bytes, 0);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&160u64.to_le_bytes());
        bytes.extend_from_slice(&16u64.to_le_bytes());
        bytes.extend_from_slice(&16u64.to_le_bytes());
        bytes.extend_from_slice(&dfd);
        assert_eq!(bytes.len(), 148);
        while bytes.len() < 160 {
            bytes.push(0);
        }
        bytes.extend_from_slice(block);
        bytes
    }

    #[test]
    fn loads_bc7_dds_and_bc6h_ktx2_image_assets() {
        let root = temp_root("bc67-assets");
        let bc7_block: [u8; 16] = [
        0x40, 0x20, 0xf9, 0x5f, 0x60, 0xe0, 0x07, 0x5a, 0x11, 0x32, 0x54, 0x76,
        0x98, 0xba, 0xdc, 0xfe,
      ];
        let bc7_expected: [u8; 64] = [
        0x80, 0xfe, 0x18, 0x06, 0x85, 0xef, 0x26, 0x11, 0x8a, 0xdc, 0x37, 0x1f,
        0x8f, 0xcd, 0x44, 0x2a, 0x93, 0xbd, 0x52, 0x34, 0x98, 0xae, 0x5f, 0x3f,
        0x9e, 0x9b, 0x70, 0x4d, 0xa2, 0x8c, 0x7e, 0x58, 0xa7, 0x7d, 0x8b, 0x63,
        0xab, 0x6e, 0x99, 0x6e, 0xb1, 0x5b, 0xaa, 0x7c, 0xb6, 0x4c, 0xb7, 0x87,
        0xba, 0x3c, 0xc5, 0x91, 0xbf, 0x2d, 0xd2, 0x9c, 0xc4, 0x1a, 0xe3, 0xaa,
        0xc9, 0x0b, 0xf1, 0xb5,
      ];
        let dds_path = root.join("bc7.dds");
        std::fs::write(&dds_path, compressed_dds_4x4(98, &bc7_block)).unwrap();

        let bc6h_block: [u8; 16] = [
        0x03, 0x2d, 0xbe, 0x20, 0xc3, 0x8d, 0x34, 0xe6, 0x7e, 0x77, 0x77, 0x77,
        0x77, 0x77, 0x77, 0x77,
      ];
        let ktx2_path = root.join("bc6h.ktx2");
        std::fs::write(&ktx2_path, compressed_ktx2_4x4(143, 133, &bc6h_block)).unwrap();

        let mut assets = AssetMap::new();
        let dds = assets
            .load_image(AssetId::new("bc7-dds").unwrap(), &dds_path)
            .unwrap();
        assert_eq!((dds.width(), dds.height()), (4, 4));
        for index in 0..16usize {
            let expected = [
                bc7_expected[index * 4],
                bc7_expected[index * 4 + 1],
                bc7_expected[index * 4 + 2],
                bc7_expected[index * 4 + 3],
            ];
            assert_eq!(
                dds.pixel((index % 4) as u32, (index / 4) as u32),
                Some(expected),
                "BC7 pixel {index}"
            );
        }

        let ktx2 = assets
            .load_image(AssetId::new("bc6h-ktx2").unwrap(), &ktx2_path)
            .unwrap();
        assert_eq!((ktx2.width(), ktx2.height()), (4, 4));
        for y in 0..4u32 {
            for x in 0..4u32 {
                assert_eq!(ktx2.pixel(x, y), Some([0x65, 0x67, 0x88, 255]), "BC6H pixel ({x},{y})");
            }
        }

        let _ = std::fs::remove_dir_all(root);
    }
}