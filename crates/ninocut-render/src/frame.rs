//! RGBA8 frame buffers and PNG I/O.

use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::Path;

use ninocut_core::{Color, Rect};

use crate::{RenderError, RenderResult};

/// An integer pixel rectangle inside a render target.
///
/// Regions are produced by clamping a floating-point [`Rect`] to the pixel
/// grid: the left and top edges are rounded down, the right and bottom edges
/// are rounded up, so every pixel whose centre is covered by the rectangle is
/// included. A region that does not intersect the target is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// A region covering the whole target.
    #[must_use]
    pub const fn full(width: u32, height: u32) -> Self {
        Self::new(0, 0, width, height)
    }

    /// Clamp a floating-point rectangle to integer pixels of a target.
    ///
    /// Returns an error when the target is empty, the rectangle is not finite
    /// or not positive, or the clamped intersection is empty.
    pub fn from_rect(rect: Rect, target_width: u32, target_height: u32) -> RenderResult<Self> {
        if target_width == 0 || target_height == 0 {
            return Err(RenderError::invalid("render target must not be empty"));
        }
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
        {
            return Err(RenderError::invalid(
                "render region coordinates must be finite",
            ));
        }
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Err(RenderError::invalid(
                "render region must have a positive size",
            ));
        }
        let max_x = target_width as f32;
        let max_y = target_height as f32;
        let start_x = rect.x.floor().clamp(0.0, max_x) as u32;
        let start_y = rect.y.floor().clamp(0.0, max_y) as u32;
        let end_x = (rect.x + rect.width).ceil().clamp(0.0, max_x) as u32;
        let end_y = (rect.y + rect.height).ceil().clamp(0.0, max_y) as u32;
        if start_x >= end_x || start_y >= end_y {
            return Err(RenderError::invalid(
                "render region does not intersect the render target",
            ));
        }
        Ok(Self::new(
            start_x,
            start_y,
            end_x - start_x,
            end_y - start_y,
        ))
    }

    #[must_use]
    pub const fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    #[must_use]
    pub const fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether this region covers the complete `target_width` x
    /// `target_height` target.
    #[must_use]
    pub const fn is_full(self, target_width: u32, target_height: u32) -> bool {
        self.x == 0 && self.y == 0 && self.width == target_width && self.height == target_height
    }
}

/// An 8-bit sRGB RGBA frame. This is the interchange format between renderers,
/// verification, and file/video export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> RenderResult<Self> {
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("frame dimensions must be positive"));
        }
        let length = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().and_then(|height| width.checked_mul(height)))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| RenderError::invalid("frame dimensions are too large"))?;
        Ok(Self {
            width,
            height,
            pixels: vec![0; length],
        })
    }

    pub fn filled(width: u32, height: u32, color: Color) -> RenderResult<Self> {
        let mut frame = Self::new(width, height)?;
        let rgba = color.to_srgba8();
        for pixel in frame.pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&rgba);
        }
        Ok(frame)
    }

    /// Build a frame from existing RGBA8 bytes.
    pub fn from_rgba8(width: u32, height: u32, pixels: Vec<u8>) -> RenderResult<Self> {
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().and_then(|height| width.checked_mul(height)))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| RenderError::invalid("frame dimensions are too large"))?;
        if pixels.len() != expected {
            return Err(RenderError::invalid(format!(
                "expected {expected} RGBA bytes, got {}",
                pixels.len()
            )));
        }
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("frame dimensions must be positive"));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    #[must_use]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = ((y as usize * self.width as usize) + x as usize) * 4;
        Some([
            self.pixels[index],
            self.pixels[index + 1],
            self.pixels[index + 2],
            self.pixels[index + 3],
        ])
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let index = ((y as usize * self.width as usize) + x as usize) * 4;
        self.pixels[index..index + 4].copy_from_slice(&rgba);
    }

    /// Copy a pixel-aligned region out of this frame.
    ///
    /// The region must lie completely inside the frame. The returned frame is
    /// exactly the bytes of that rectangle, row by row.
    pub fn crop(&self, region: PixelRect) -> RenderResult<Self> {
        if region.is_empty() {
            return Err(RenderError::invalid("crop region must not be empty"));
        }
        if region.right() > self.width || region.bottom() > self.height {
            return Err(RenderError::invalid(format!(
                "crop region {}x{}+{}+{} exceeds the {}x{} frame",
                region.width, region.height, region.x, region.y, self.width, self.height
            )));
        }
        let row_bytes = region.width as usize * 4;
        let mut pixels = Vec::with_capacity(row_bytes * region.height as usize);
        for row in 0..region.height {
            let y = region.y + row;
            let start = ((y as usize * self.width as usize) + region.x as usize) * 4;
            pixels.extend_from_slice(&self.pixels[start..start + row_bytes]);
        }
        Self::from_rgba8(region.width, region.height, pixels)
    }

    /// Blit another frame into this frame at pixel offset `(x, y)`.
    ///
    /// The source must fit completely inside this frame. Pixels outside the
    /// source rectangle are left untouched.
    pub fn blit_from(&mut self, source: &Frame, x: u32, y: u32) -> RenderResult<()> {
        if source.width == 0 || source.height == 0 {
            return Err(RenderError::invalid("source frame must not be empty"));
        }
        let end_x = x
            .checked_add(source.width)
            .ok_or_else(|| RenderError::invalid("blit offset is too large"))?;
        let end_y = y
            .checked_add(source.height)
            .ok_or_else(|| RenderError::invalid("blit offset is too large"))?;
        if end_x > self.width || end_y > self.height {
            return Err(RenderError::invalid(format!(
                "source {}x{} at {x},{y} does not fit the {}x{} frame",
                source.width, source.height, self.width, self.height
            )));
        }
        let row_bytes = source.width as usize * 4;
        for row in 0..source.height {
            let source_start = row as usize * row_bytes;
            let destination_start =
                (((y + row) as usize * self.width as usize) + x as usize) * 4;
            self.pixels[destination_start..destination_start + row_bytes]
                .copy_from_slice(&source.pixels[source_start..source_start + row_bytes]);
        }
        Ok(())
    }

    #[must_use]
    pub fn content_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.width.to_le_bytes());
        hasher.update(&self.height.to_le_bytes());
        hasher.update(&self.pixels);
        *hasher.finalize().as_bytes()
    }

    /// Encode the frame as RGBA8 PNG bytes.
    pub fn encode_png(&self) -> RenderResult<Vec<u8>> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|error| RenderError::png(error.to_string()))?;
            writer
                .write_image_data(&self.pixels)
                .map_err(|error| RenderError::png(error.to_string()))?;
            writer
                .finish()
                .map_err(|error| RenderError::png(error.to_string()))?;
        }
        Ok(bytes)
    }

    pub fn save_png(&self, path: &Path) -> RenderResult<()> {
        std::fs::write(path, self.encode_png()?)?;
        Ok(())
    }

    pub fn load_png(path: &Path) -> RenderResult<Self> {
        let file = File::open(path)?;
        decode_png(png::Decoder::new(BufReader::new(file)))
    }

    pub fn from_png_bytes(bytes: &[u8]) -> RenderResult<Self> {
        decode_png(png::Decoder::new(Cursor::new(bytes)))
    }
}

fn decode_png<R: Read>(mut decoder: png::Decoder<R>) -> RenderResult<Frame> {
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|error| RenderError::png(error.to_string()))?;
    let mut buffer = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| RenderError::png(error.to_string()))?;
    let source = &buffer[..info.buffer_size()];
    let pixels = match info.color_type {
        png::ColorType::Rgba => source.to_vec(),
        png::ColorType::Rgb => {
            let mut pixels = Vec::with_capacity(info.width as usize * info.height as usize * 4);
            for chunk in source.chunks_exact(3) {
                pixels.extend_from_slice(chunk);
                pixels.push(255);
            }
            pixels
        }
        png::ColorType::Grayscale => {
            let mut pixels = Vec::with_capacity(info.width as usize * info.height as usize * 4);
            for value in source {
                pixels.extend_from_slice(&[*value, *value, *value, 255]);
            }
            pixels
        }
        png::ColorType::GrayscaleAlpha => {
            let mut pixels = Vec::with_capacity(info.width as usize * info.height as usize * 4);
            for chunk in source.chunks_exact(2) {
                pixels.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            pixels
        }
        png::ColorType::Indexed => {
            return Err(RenderError::png("indexed PNG was not expanded"));
        }
    };
    Frame::from_rgba8(info.width, info.height, pixels)
}

#[cfg(test)]
mod tests {
    use super::Frame;
    use ninocut_core::Color;

    #[test]
    fn fills_pixels_with_srgb() {
        let frame = Frame::filled(2, 2, Color::from_srgba8(255, 0, 0, 255)).unwrap();
        assert_eq!(frame.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(frame.pixel(2, 0), None);
    }

    #[test]
    fn png_round_trips() {
        let frame = Frame::filled(3, 2, Color::from_srgba8(10, 20, 30, 200)).unwrap();
        let bytes = encode_to_vec(&frame);
        let decoded = Frame::from_png_bytes(&bytes).unwrap();
        assert_eq!(frame, decoded);
    }

    #[test]
    fn content_hash_changes_with_pixels() {
        let mut left = Frame::filled(2, 2, Color::WHITE).unwrap();
        let right = Frame::filled(2, 2, Color::WHITE).unwrap();
        assert_eq!(left.content_hash(), right.content_hash());
        left.set_pixel(0, 0, [0, 0, 0, 255]);
        assert_ne!(left.content_hash(), right.content_hash());
    }

    #[test]
    fn pixel_rects_clamp_to_the_target() {
        let region = crate::PixelRect::from_rect(
            ninocut_core::Rect::new(-2.5, 1.25, 5.0, 3.0),
            10,
            10,
        )
        .unwrap();
        assert_eq!(region, crate::PixelRect::new(0, 1, 3, 4));
        let edge = crate::PixelRect::from_rect(
            ninocut_core::Rect::new(7.5, 8.5, 10.0, 10.0),
            10,
            10,
        )
        .unwrap();
        assert_eq!(edge, crate::PixelRect::new(7, 8, 3, 2));
        assert!(
            crate::PixelRect::from_rect(
                ninocut_core::Rect::new(20.0, 0.0, 4.0, 4.0),
                10,
                10
            )
            .is_err()
        );
        assert!(
            crate::PixelRect::from_rect(
                ninocut_core::Rect::new(f32::NAN, 0.0, 4.0, 4.0),
                10,
                10
            )
            .is_err()
        );
    }

    #[test]
    fn crop_and_blit_round_trip_exact_bytes() {
        let mut frame = Frame::new(4, 3).unwrap();
        for y in 0..3 {
            for x in 0..4 {
                frame.set_pixel(x, y, [x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        let region = crate::PixelRect::new(1, 1, 2, 2);
        let cropped = frame.crop(region).unwrap();
        assert_eq!(cropped.width(), 2);
        assert_eq!(cropped.height(), 2);
        assert_eq!(cropped.pixel(0, 0), Some([1, 1, 2, 255]));
        assert_eq!(cropped.pixel(1, 1), Some([2, 2, 4, 255]));

        let mut restored = Frame::filled(4, 3, Color::BLACK).unwrap();
        restored.blit_from(&cropped, 1, 1).unwrap();
        for y in 1..3 {
            for x in 1..3 {
                assert_eq!(restored.pixel(x, y), frame.pixel(x, y));
            }
        }
        assert_eq!(restored.pixel(0, 0), Some([0, 0, 0, 255]));
        assert!(restored.blit_from(&cropped, 3, 2).is_err());
        assert!(frame.crop(crate::PixelRect::new(3, 2, 2, 2)).is_err());
    }

    fn encode_to_vec(frame: &Frame) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        {
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(frame.pixels()).unwrap();
            writer.finish().unwrap();
        }
        bytes
    }
}