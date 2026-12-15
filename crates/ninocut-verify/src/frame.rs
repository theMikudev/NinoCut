//! RGBA8 frame images, PNG I/O, alpha inspection, and frame metadata.

use std::io::Write;
use std::path::Path;

use ninocut_core::FrameIndex;
use serde::{Deserialize, Serialize};

use crate::error::VerifyError;
use crate::metrics;

/// Largest accepted image dimension per axis.
pub const MAX_DIMENSION: u32 = 32_768;
/// Largest accepted pixel count per image (64 Mi pixels, 256 MiB of RGBA8).
pub const MAX_PIXELS: u64 = 64 * 1024 * 1024;

const CHANNELS: usize = 4;

/// Perceptual hash of a frame, serialized as 16 hex characters.
///
/// JSON consumers such as JavaScript cannot represent all 64-bit integers
/// exactly, so the hash is written as a string and never as a bare number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct PerceptualHash(pub u64);

impl PerceptualHash {
    /// Lower-case, zero-padded 16-character hexadecimal form.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    /// Number of differing bits between two hashes.
    #[must_use]
    pub fn distance(self, other: Self) -> u32 {
        (self.0 ^ other.0).count_ones()
    }
}

impl std::fmt::Display for PerceptualHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl std::str::FromStr for PerceptualHash {
    type Err = VerifyError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() != 16 {
            return Err(VerifyError::invalid_argument(format!(
                "perceptual hash must be 16 hex characters, got {}",
                value.len()
            )));
        }
        u64::from_str_radix(value, 16)
            .map(Self)
            .map_err(|error| VerifyError::invalid_argument(format!("invalid perceptual hash: {error}")))
    }
}

impl Serialize for PerceptualHash {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for PerceptualHash {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

/// Distribution of alpha values in a frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlphaStats {
    /// Smallest alpha value in the frame.
    pub min: u8,
    /// Largest alpha value in the frame.
    pub max: u8,
    /// Mean alpha value.
    pub mean: f64,
    /// Pixels with alpha exactly 0.
    pub transparent_pixels: u64,
    /// Pixels with alpha strictly between 0 and 255.
    pub partial_pixels: u64,
    /// Pixels with alpha exactly 255.
    pub opaque_pixels: u64,
    /// Total pixel count.
    pub total_pixels: u64,
}

impl AlphaStats {
    /// True when every pixel is fully transparent.
    #[must_use]
    pub fn is_fully_transparent(&self) -> bool {
        self.total_pixels > 0 && self.transparent_pixels == self.total_pixels
    }

    /// True when every pixel is fully opaque.
    #[must_use]
    pub fn is_fully_opaque(&self) -> bool {
        self.total_pixels > 0 && self.opaque_pixels == self.total_pixels
    }

    /// True when at least one pixel is not fully opaque.
    #[must_use]
    pub fn has_transparency(&self) -> bool {
        self.transparent_pixels > 0 || self.partial_pixels > 0
    }
}

/// Machine-readable facts about one exported frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameMetadata {
    /// Zero-based frame index in the source sequence.
    pub frame_index: FrameIndex,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Alpha distribution.
    pub alpha: AlphaStats,
    /// Mean luma in the 0..255 range using Rec. 709 weights.
    pub mean_luma: f64,
    /// 64-bit perceptual hash (DCT pHash).
    pub phash: PerceptualHash,
}

/// An 8-bit RGBA frame stored top-down, row-major, straight (not premultiplied) alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl FrameImage {
    /// Number of bytes per pixel.
    pub const CHANNELS: usize = CHANNELS;

    /// Allocate a transparent image.
    pub fn new(width: u32, height: u32) -> Result<Self, VerifyError> {
        Self::filled(width, height, [0, 0, 0, 0])
    }

    /// Allocate an image filled with one color.
    pub fn filled(width: u32, height: u32, color: [u8; 4]) -> Result<Self, VerifyError> {
        let length = Self::checked_len(width, height)?;
        let mut rgba = vec![0u8; length];
        for pixel in rgba.chunks_exact_mut(CHANNELS) {
            pixel.copy_from_slice(&color);
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Wrap an existing RGBA8 buffer.
    pub fn from_rgba8(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, VerifyError> {
        let expected = Self::checked_len(width, height)?;
        if rgba.len() != expected {
            return Err(VerifyError::BufferSize {
                expected,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Build an opaque image from an RGB byte buffer.
    pub fn from_rgb8(width: u32, height: u32, rgb: &[u8]) -> Result<Self, VerifyError> {
        let pixels = Self::checked_len(width, height)? / CHANNELS;
        let expected = pixels * 3;
        if rgb.len() != expected {
            return Err(VerifyError::BufferSize {
                expected,
                actual: rgb.len(),
            });
        }
        let mut rgba = Vec::with_capacity(pixels * CHANNELS);
        for pixel in rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
        Self::from_rgba8(width, height, rgba)
    }

    fn checked_len(width: u32, height: u32) -> Result<usize, VerifyError> {
        if width == 0 || height == 0 {
            return Err(VerifyError::InvalidImage {
                width,
                height,
                reason: "width and height must be at least one pixel",
            });
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(VerifyError::InvalidImage {
                width,
                height,
                reason: "dimension exceeds the supported maximum",
            });
        }
        let pixels = u64::from(width) * u64::from(height);
        if pixels > MAX_PIXELS {
            return Err(VerifyError::InvalidImage {
                width,
                height,
                reason: "pixel count exceeds the supported maximum",
            });
        }
        let bytes = pixels
            .checked_mul(CHANNELS as u64)
            .ok_or(VerifyError::InvalidImage {
                width,
                height,
                reason: "pixel buffer size overflows",
            })?;
        usize::try_from(bytes).map_err(|_| VerifyError::InvalidImage {
            width,
            height,
            reason: "pixel buffer does not fit in memory",
        })
    }

    /// Image width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Image height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw RGBA8 bytes.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Mutable raw RGBA8 bytes. Keep the length unchanged.
    pub fn rgba_mut(&mut self) -> &mut [u8] {
        &mut self.rgba
    }

    fn offset(&self, x: u32, y: u32) -> Result<usize, VerifyError> {
        if x >= self.width || y >= self.height {
            return Err(VerifyError::PixelOutOfBounds {
                x,
                y,
                width: self.width,
                height: self.height,
            });
        }
        let row = usize::try_from(y).map_err(|_| VerifyError::invalid_argument("row out of range"))?;
        let column =
            usize::try_from(x).map_err(|_| VerifyError::invalid_argument("column out of range"))?;
        let width = usize::try_from(self.width)
            .map_err(|_| VerifyError::invalid_argument("width out of range"))?;
        Ok((row * width + column) * CHANNELS)
    }

    /// Read one pixel.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let offset = self.offset(x, y).ok()?;
        Some([
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
            self.rgba[offset + 3],
        ])
    }

    /// Write one pixel.
    pub fn set_pixel(&mut self, x: u32, y: u32, color: [u8; 4]) -> Result<(), VerifyError> {
        let offset = self.offset(x, y)?;
        self.rgba[offset..offset + CHANNELS].copy_from_slice(&color);
        Ok(())
    }

    /// Distribution of alpha values.
    #[must_use]
    pub fn alpha_stats(&self) -> AlphaStats {
        let mut transparent_pixels = 0u64;
        let mut partial_pixels = 0u64;
        let mut opaque_pixels = 0u64;
        let mut sum = 0u64;
        let mut min = u8::MAX;
        let mut max = u8::MIN;
        for pixel in self.rgba.chunks_exact(CHANNELS) {
            let alpha = pixel[3];
            sum += u64::from(alpha);
            min = min.min(alpha);
            max = max.max(alpha);
            match alpha {
                0 => transparent_pixels += 1,
                255 => opaque_pixels += 1,
                _ => partial_pixels += 1,
            }
        }
        let total_pixels = u64::from(self.width) * u64::from(self.height);
        let mean = if total_pixels == 0 {
            0.0
        } else {
            sum as f64 / total_pixels as f64
        };
        AlphaStats {
            min,
            max,
            mean,
            transparent_pixels,
            partial_pixels,
            opaque_pixels,
            total_pixels,
        }
    }

    /// True when at least one pixel is not fully opaque.
    #[must_use]
    pub fn has_transparency(&self) -> bool {
        self.alpha_stats().has_transparency()
    }

    /// True when every pixel is fully transparent.
    #[must_use]
    pub fn is_fully_transparent(&self) -> bool {
        self.alpha_stats().is_fully_transparent()
    }

    /// True when every pixel is fully opaque.
    #[must_use]
    pub fn is_fully_opaque(&self) -> bool {
        self.alpha_stats().is_fully_opaque()
    }

    /// Mean Rec. 709 luma in the 0..255 range.
    #[must_use]
    pub fn mean_luma(&self) -> f64 {
        if self.rgba.is_empty() {
            return 0.0;
        }
        let mut sum = 0.0f64;
        for pixel in self.rgba.chunks_exact(CHANNELS) {
            sum += luma(pixel[0], pixel[1], pixel[2]);
        }
        sum / (self.rgba.len() as f64 / CHANNELS as f64)
    }

    /// Metadata for one frame, including its perceptual hash.
    pub fn metadata(&self, frame_index: FrameIndex) -> Result<FrameMetadata, VerifyError> {
        Ok(FrameMetadata {
            frame_index,
            width: self.width,
            height: self.height,
            alpha: self.alpha_stats(),
            mean_luma: self.mean_luma(),
            phash: metrics::perceptual_hash(self)?,
        })
    }

    /// Copy the source image over this image at `(x, y)`, clipping at the edges.
    pub fn blit(&mut self, source: &FrameImage, x: i64, y: i64) {
        let (left, top) = (x.max(0), y.max(0));
        let right = (x + i64::from(source.width)).min(i64::from(self.width));
        let bottom = (y + i64::from(source.height)).min(i64::from(self.height));
        if right <= left || bottom <= top {
            return;
        }
        let width = (right - left) as usize;
        let source_width = source.width as usize;
        let destination_width = self.width as usize;
        for row in top..bottom {
            let source_y = (row - y) as usize;
            let destination_y = row as usize;
            let source_start = (source_y * source_width + (left - x) as usize) * CHANNELS;
            let destination_start = (destination_y * destination_width + left as usize) * CHANNELS;
            self.rgba[destination_start..destination_start + width * CHANNELS]
                .copy_from_slice(&source.rgba[source_start..source_start + width * CHANNELS]);
        }
    }

    /// Nearest-neighbor rescale. Deterministic and dependency-free.
    pub fn resized_nearest(&self, width: u32, height: u32) -> Result<Self, VerifyError> {
        Self::checked_len(width, height)?;
        let mut output = Self::new(width, height)?;
        for y in 0..height {
            let source_y = ((u64::from(y) * u64::from(self.height)) / u64::from(height))
                .min(u64::from(self.height) - 1) as u32;
            for x in 0..width {
                let source_x = ((u64::from(x) * u64::from(self.width)) / u64::from(width))
                    .min(u64::from(self.width) - 1) as u32;
                if let Some(color) = self.pixel(source_x, source_y) {
                    output.set_pixel(x, y, color)?;
                }
            }
        }
        Ok(output)
    }

    /// Bilinear rescale with clamped edges. Deterministic for identical inputs.
    pub fn resized_bilinear(&self, width: u32, height: u32) -> Result<Self, VerifyError> {
        Self::checked_len(width, height)?;
        let mut output = Self::new(width, height)?;
        let scale_x = f64::from(self.width) / f64::from(width);
        let scale_y = f64::from(self.height) / f64::from(height);
        for y in 0..height {
            let source_y = (f64::from(y) + 0.5) * scale_y - 0.5;
            let y0 = source_y.floor().max(0.0) as u32;
            let y1 = (y0 + 1).min(self.height - 1);
            let ty = (source_y - f64::from(y0)).clamp(0.0, 1.0);
            for x in 0..width {
                let source_x = (f64::from(x) + 0.5) * scale_x - 0.5;
                let x0 = source_x.floor().max(0.0) as u32;
                let x1 = (x0 + 1).min(self.width - 1);
                let tx = (source_x - f64::from(x0)).clamp(0.0, 1.0);
                let (Some(p00), Some(p10), Some(p01), Some(p11)) = (
                    self.pixel(x0, y0),
                    self.pixel(x1, y0),
                    self.pixel(x0, y1),
                    self.pixel(x1, y1),
                ) else {
                    continue;
                };
                let mut color = [0u8; 4];
                for channel in 0..CHANNELS {
                    let top = f64::from(p00[channel]) * (1.0 - tx) + f64::from(p10[channel]) * tx;
                    let bottom = f64::from(p01[channel]) * (1.0 - tx) + f64::from(p11[channel]) * tx;
                    let value = (top * (1.0 - ty) + bottom * ty).round().clamp(0.0, 255.0);
                    color[channel] = value as u8;
                }
                output.set_pixel(x, y, color)?;
            }
        }
        Ok(output)
    }

    /// Load a PNG file from disk and convert it to RGBA8.
    pub fn load_png(path: impl AsRef<Path>) -> Result<Self, VerifyError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|error| VerifyError::io(format!("read {}", path.display()), error))?;
        Self::from_png_bytes(&bytes)
    }

    /// Decode PNG bytes. Paletted, gray, and 16-bit inputs are normalized to 8-bit RGBA.
    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, VerifyError> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(VerifyError::decode)?;
        let buffer_size = reader
            .output_buffer_size()
            .ok_or_else(|| VerifyError::decode("decoded frame size is not representable"))?;
        let mut buffer = vec![0u8; buffer_size];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(VerifyError::decode)?;
        if info.bit_depth != png::BitDepth::Eight {
            return Err(VerifyError::decode(format!(
                "unsupported output bit depth {:?}",
                info.bit_depth
            )));
        }
        let width = info.width;
        let height = info.height;
        let mut rgba = vec![0u8; Self::checked_len(width, height)?];
        let line_size = info.line_size;
        let source = &buffer[..info.buffer_size()];
        for y in 0..height as usize {
            let row = source
                .get(y * line_size..y * line_size + line_size)
                .ok_or_else(|| VerifyError::decode("truncated PNG scan line"))?;
            for x in 0..width as usize {
                let destination = (y * width as usize + x) * CHANNELS;
                match info.color_type {
                    png::ColorType::Grayscale => {
                        let value = row[x];
                        rgba[destination..destination + CHANNELS]
                            .copy_from_slice(&[value, value, value, 255]);
                    }
                    png::ColorType::GrayscaleAlpha => {
                        let value = row[x * 2];
                        rgba[destination..destination + CHANNELS]
                            .copy_from_slice(&[value, value, value, row[x * 2 + 1]]);
                    }
                    png::ColorType::Rgb => {
                        rgba[destination..destination + 3]
                            .copy_from_slice(&row[x * 3..x * 3 + 3]);
                        rgba[destination + 3] = 255;
                    }
                    png::ColorType::Rgba => {
                        rgba[destination..destination + CHANNELS]
                            .copy_from_slice(&row[x * CHANNELS..x * CHANNELS + CHANNELS]);
                    }
                    png::ColorType::Indexed => {
                        return Err(VerifyError::decode(
                            "indexed PNG was not expanded to RGB by normalization",
                        ));
                    }
                }
            }
        }
        Self::from_rgba8(width, height, rgba)
    }

    /// Save the frame as an RGBA8 PNG.
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), VerifyError> {
        let path = path.as_ref();
        let file = std::fs::File::create(path)
            .map_err(|error| VerifyError::io(format!("create {}", path.display()), error))?;
        self.write_png(file)
    }

    /// Write an RGBA8 PNG to any writer.
    pub fn write_png<W: Write>(&self, writer: W) -> Result<(), VerifyError> {
        let mut encoder = png::Encoder::new(writer, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        let mut png_writer = encoder.write_header().map_err(VerifyError::encode)?;
        png_writer
            .write_image_data(&self.rgba)
            .map_err(VerifyError::encode)?;
        png_writer.finish().map_err(VerifyError::encode)
    }
}

fn luma(r: u8, g: u8, b: u8) -> f64 {
    0.212_6 * f64::from(r) + 0.715_2 * f64::from(g) + 0.072_2 * f64::from(b)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::FrameImage;

    /// Horizontal gray ramp with an opaque alpha channel.
    pub fn ramp(width: u32, height: u32) -> FrameImage {
        let mut image = FrameImage::new(width, height).expect("frame allocation");
        for y in 0..height {
            for x in 0..width {
                let value = if width <= 1 {
                    0
                } else {
                    ((x * 255) / (width - 1)) as u8
                };
                image
                    .set_pixel(x, y, [value, value, value, 255])
                    .expect("pixel write");
            }
        }
        image
    }

    /// Black and white checkerboard.
    pub fn checkerboard(width: u32, height: u32, cell: u32) -> FrameImage {
        let mut image = FrameImage::new(width, height).expect("frame allocation");
        for y in 0..height {
            for x in 0..width {
                let on = ((x / cell) + (y / cell)) % 2 == 0;
                let value = if on { 255 } else { 0 };
                image
                    .set_pixel(x, y, [value, value, value, 255])
                    .expect("pixel write");
            }
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{checkerboard, ramp};
    use super::{AlphaStats, FrameImage, PerceptualHash};
    use crate::error::VerifyError;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ninocut-verify-{}-{name}.png",
            std::process::id()
        ))
    }

    #[test]
    fn dimensions_are_validated() {
        assert!(FrameImage::new(0, 4).is_err());
        assert!(FrameImage::new(4, 0).is_err());
        assert!(FrameImage::new(4, 4).is_ok());
    }

    #[test]
    fn buffer_length_must_match_dimensions() {
        let error = FrameImage::from_rgba8(2, 2, vec![0; 8]).unwrap_err();
        assert_eq!(
            error,
            VerifyError::BufferSize {
                expected: 16,
                actual: 8
            }
        );
    }

    #[test]
    fn alpha_stats_classify_pixels() {
        let mut image = FrameImage::new(2, 1).unwrap();
        image.set_pixel(0, 0, [0, 0, 0, 0]).unwrap();
        image.set_pixel(1, 0, [0, 0, 0, 128]).unwrap();
        let stats = image.alpha_stats();
        assert_eq!(stats.transparent_pixels, 1);
        assert_eq!(stats.partial_pixels, 1);
        assert_eq!(stats.opaque_pixels, 0);
        assert_eq!(stats.total_pixels, 2);
        assert_eq!(stats.min, 0);
        assert_eq!(stats.max, 128);
        assert_eq!(stats.mean, 64.0);
        assert!(stats.has_transparency());
        assert!(!stats.is_fully_transparent());
    }

    #[test]
    fn alpha_stats_are_serializable() {
        let stats = AlphaStats {
            min: 0,
            max: 255,
            mean: 127.5,
            transparent_pixels: 1,
            partial_pixels: 2,
            opaque_pixels: 3,
            total_pixels: 6,
        };
        let json = serde_json::to_string(&stats).unwrap();
        assert_eq!(serde_json::from_str::<AlphaStats>(&json).unwrap(), stats);
    }

    #[test]
    fn png_round_trips_exactly() {
        let image = checkerboard(13, 7, 2);
        let path = temp_path("round-trip");
        image.save_png(&path).unwrap();
        let loaded = FrameImage::load_png(&path).unwrap();
        assert_eq!(loaded, image);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn png_round_trip_preserves_alpha() {
        let mut image = FrameImage::new(4, 4).unwrap();
        image.set_pixel(1, 2, [10, 20, 30, 0]).unwrap();
        image.set_pixel(2, 2, [40, 50, 60, 64]).unwrap();
        let path = temp_path("alpha");
        image.save_png(&path).unwrap();
        let loaded = FrameImage::load_png(&path).unwrap();
        assert_eq!(loaded.pixel(1, 2), Some([10, 20, 30, 0]));
        assert_eq!(loaded.pixel(2, 2), Some([40, 50, 60, 64]));
        assert_eq!(loaded.pixel(0, 0), Some([0, 0, 0, 0]));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn invalid_png_bytes_are_rejected() {
        let error = FrameImage::from_png_bytes(b"not a png").unwrap_err();
        assert!(matches!(error, VerifyError::Decode(_)));
    }

    #[test]
    fn rgb_input_gains_opaque_alpha() {
        let image = FrameImage::from_rgb8(1, 1, &[1, 2, 3]).unwrap();
        assert_eq!(image.pixel(0, 0), Some([1, 2, 3, 255]));
        assert!(FrameImage::from_rgb8(1, 1, &[1, 2]).is_err());
    }

    #[test]
    fn blit_clips_at_the_edges() {
        let mut canvas = FrameImage::filled(4, 4, [0, 0, 0, 255]).unwrap();
        let patch = FrameImage::filled(2, 2, [255, 0, 0, 255]).unwrap();
        canvas.blit(&patch, 3, 3);
        assert_eq!(canvas.pixel(3, 3), Some([255, 0, 0, 255]));
        assert_eq!(canvas.pixel(2, 3), Some([0, 0, 0, 255]));
        canvas.blit(&patch, -1, -1);
        assert_eq!(canvas.pixel(0, 0), Some([255, 0, 0, 255]));
    }

    #[test]
    fn resizing_keeps_the_corner_colors() {
        let image = ramp(8, 4);
        let small = image.resized_nearest(4, 2).unwrap();
        assert_eq!(small.width(), 4);
        assert_eq!(small.height(), 2);
        let blurred = image.resized_bilinear(16, 8).unwrap();
        assert_eq!(blurred.pixel(0, 0), image.pixel(0, 0));
        assert_eq!(blurred.pixel(15, 0), image.pixel(7, 0));
    }

    #[test]
    fn perceptual_hashes_are_hex_strings() {
        let hash = PerceptualHash(0x0123_4567_89ab_cdef);
        let json = serde_json::to_string(&hash).unwrap();
        assert_eq!(json, "\"0123456789abcdef\"");
        assert_eq!(serde_json::from_str::<PerceptualHash>(&json).unwrap(), hash);
        assert!(serde_json::from_str::<PerceptualHash>("\"abc\"").is_err());
        assert_eq!(PerceptualHash(0b1011).distance(PerceptualHash(0b0010)), 2);
    }

    #[test]
    fn metadata_reports_dimensions_alpha_and_hash() {
        let image = ramp(16, 16);
        let metadata = image.metadata(3).unwrap();
        assert_eq!(metadata.frame_index, 3);
        assert_eq!(metadata.width, 16);
        assert_eq!(metadata.height, 16);
        assert!(metadata.alpha.is_fully_opaque());
        assert_eq!(metadata.alpha.total_pixels, 256);
        let json = serde_json::to_string(&metadata).unwrap();
        assert!(json.contains("\"phash\":"));
        assert_eq!(serde_json::from_str::<super::FrameMetadata>(&json).unwrap(), metadata);
    }
}