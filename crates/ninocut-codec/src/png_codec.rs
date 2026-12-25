//! Pure-Rust PNG/APNG support via the `png` 0.18 crate.
//!
//! - `encode_png`/`decode_png` preserve the original RGBA8 still and
//!   sequence behavior. Decoding normalizes every PNG to RGBA8 with the png
//!   crate's `EXPAND | STRIP_16` transformations: indexed and low-bit-depth
//!   images expand, tRNS becomes alpha, interlaced Adam7 images deinterlace,
//!   and 16-bit samples are reduced to their high byte (precision-losing, not
//!   rounded). `decode_apng`/read/write sequences remain RGBA8.
//! - `Png16Frame` plus `decode_png16`/`encode_png16` provide bounded raw
//!   16-bit straight-alpha RGBA samples. Supported 16-bit PNG inputs are
//!   grayscale, grayscale+alpha, RGB, and RGBA (non-interlaced or Adam7
//!   interlaced); 1/2/4/8-bit and indexed inputs return typed
//!   `CodecError::Unsupported`. Encoding writes deterministic 16-bit RGBA
//!   PNGs (color type 6, bit depth 16) and preserves every sample exactly.
//! - PNG 16-bit samples are interpreted as sRGB-encoded sRGB primaries with
//!   straight alpha; embedded color-profile chunks (iCCP/sRGB/gAMA/cHRM) are
//!   not applied (no color-management conversion). `decode_png_hdr` converts
//!   16-bit sRGB samples with the standard sRGB EOTF into linear f32 RGBA
//!   `HdrFrame` pixels (alpha is linear `a/65535`, no premultiplication).
//!   `encode_png_hdr` converts linear `HdrFrame` pixels back with the
//!   standard sRGB OETF, clamping linear RGB to [0, 1] (NaN/negative -> 0,
//!   >= 1 and +infinity -> 65535) and alpha linearly to [0, 1]; highlights
//!   above linear 1.0 clip to white (no compressive tone mapping). 16-bit PNG
//!   is display-referred sRGB-encoded data, not scene-linear HDR storage.
//!
//! Bounds: input files <= 256 MiB, side <= 16,384 px, pixels <= 64 Mi, decoded
//! /converted/encoded output buffers <= 256 MiB, and png-crate intermediate
//! buffers <= 64 MiB. Because the output buffer is 8 bytes/pixel for RGBA16,
//! 16 bytes/pixel for linear `HdrFrame`, and 4 bytes/pixel for RGBA8, the
//! 256 MiB output bound caps decoded RGBA16 at 33,554,432 pixels, linear HDR
//! at 16,777,216 pixels, and RGBA8 at 64 Mi pixels. Malformed/truncated input
//! returns typed `CodecError::Decode`; unsupported bit depths/color layouts
//! and resource limits return `CodecError::Unsupported`; no input may panic.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{CodecError, Frame, HdrFrame};

/// Maximum supported PNG side length in pixels.
pub const MAX_PNG_DIMENSION: u32 = 16_384;
/// Maximum supported PNG pixel count.
pub const MAX_PNG_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted PNG input size in bytes.
pub const MAX_PNG_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded/converted/encoded PNG output buffer size in bytes.
pub const MAX_PNG_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Intermediate buffer limit passed to the png decoder (64 MiB).
pub const MAX_PNG_INTERMEDIATE_BYTES: usize = 64 * 1024 * 1024;

/// Number of entries in the 16-bit sRGB to linear f32 lookup table.
const SRGB16_LINEAR_LUT_LEN: usize = 65_536;

/// Straight-alpha RGBA16 frame in row-major order (16-bit sRGB-encoded
/// samples, 4 u16 values per pixel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Png16Frame {
    width: u32,
    height: u32,
    pixels: Vec<u16>,
}

impl Png16Frame {
    /// Create a 16-bit RGBA frame from row-major straight-alpha samples.
    pub fn new(width: u32, height: u32, pixels: Vec<u16>) -> Result<Self, CodecError> {
        if width == 0 || height == 0 {
            return Err(CodecError::InvalidFrame(
                "width and height must be greater than zero".to_string(),
            ));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| {
                CodecError::InvalidFrame("16-bit PNG frame size overflows usize".to_string())
            })?;
        if pixels.len() != expected {
            return Err(CodecError::InvalidFrame(format!(
                "expected {expected} RGBA16 samples, got {}",
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Frame width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Row-major RGBA16 samples (4 u16 values per pixel, straight alpha).
    #[must_use]
    pub fn pixels(&self) -> &[u16] {
        &self.pixels
    }

    /// Consume the frame and return its RGBA16 samples.
    #[must_use]
    pub fn into_pixels(self) -> Vec<u16> {
        self.pixels
    }
}

fn map_png_decoding_error(error: png::DecodingError) -> CodecError {
    match error {
        png::DecodingError::LimitsExceeded => CodecError::Unsupported(format!(
            "PNG decoder intermediate buffer limit ({MAX_PNG_INTERMEDIATE_BYTES} bytes) exceeded"
        )),
        other => CodecError::Decode(other.to_string()),
    }
}

fn new_png_decoder(bytes: &[u8]) -> png::Decoder<Cursor<&[u8]>> {
    png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: MAX_PNG_INTERMEDIATE_BYTES,
        },
    )
}

fn validate_png_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() > MAX_PNG_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PNG input exceeds the {MAX_PNG_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_png_dimensions(width: u32, height: u32) -> Result<(usize, usize, u64), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "PNG dimensions must be greater than zero".to_string(),
        ));
    }
    if width > MAX_PNG_DIMENSION || height > MAX_PNG_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "PNG dimensions exceed the {MAX_PNG_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PNG_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PNG dimensions exceed the {MAX_PNG_PIXELS}-pixel limit"
        )));
    }
    let width = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("PNG width exceeds platform limits".to_string()))?;
    let height = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("PNG height exceeds platform limits".to_string()))?;
    Ok((width, height, pixels))
}

fn validate_png_buffer_bytes(
    pixels: u64,
    bytes_per_pixel: u64,
    label: &str,
) -> Result<(), CodecError> {
    let bytes = pixels
        .checked_mul(bytes_per_pixel)
        .ok_or_else(|| CodecError::Unsupported(format!("PNG {label} size overflows")))?;
    if bytes > MAX_PNG_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PNG {label} exceeds the {MAX_PNG_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn png_bit_depth_bits(depth: png::BitDepth) -> u8 {
    match depth {
        png::BitDepth::One => 1,
        png::BitDepth::Two => 2,
        png::BitDepth::Four => 4,
        png::BitDepth::Eight => 8,
        png::BitDepth::Sixteen => 16,
    }
}

/// Encode one RGBA8 frame as PNG bytes.
pub fn encode_png(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let (_, _, pixels) = validate_png_dimensions(frame.width(), frame.height())?;
    validate_png_buffer_bytes(pixels, 4, "RGBA8 output")?;
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        let mut writer = encoder
            .write_header()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .write_image_data(frame.rgba())
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
    }
    if bytes.len() > MAX_PNG_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PNG output exceeds the {MAX_PNG_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Decode PNG bytes into an RGBA8 frame.
///
/// Every PNG bit depth is normalized to RGBA8 (16-bit samples take their high
/// byte, low-bit-depth/indexed images expand, tRNS becomes alpha, Adam7
/// deinterlaces). Use `decode_png16`/`decode_png_hdr` for 16-bit precision.
pub fn decode_png(bytes: &[u8]) -> Result<Frame, CodecError> {
    validate_png_input_size(bytes)?;
    let mut decoder = new_png_decoder(bytes);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(map_png_decoding_error)?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    let _ = validate_png_dimensions(width, height)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| CodecError::Decode("output buffer size is not representable".to_string()))?;
    if size as u64 > MAX_PNG_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PNG frame exceeds {MAX_PNG_OUTPUT_BYTES} bytes"
        )));
    }
    let mut buffer = vec![0u8; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(map_png_decoding_error)?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(CodecError::Unsupported(format!(
            "only 8-bit PNG output is supported, got {:?}",
            info.bit_depth
        )));
    }
    let decoded_len = validate_decoded_output_len(info.buffer_size(), buffer.len())?;
    if info.color_type == png::ColorType::Rgba {
        let expected_row = usize::try_from(info.width)
            .ok()
            .and_then(|width| width.checked_mul(4));
        if expected_row == Some(info.line_size) {
            let length = png_frame_length(info.width, info.height)?;
            if decoded_len < length {
                return Err(CodecError::Decode("truncated PNG scan line".to_string()));
            }
            buffer.truncate(length);
            return Frame::new(info.width, info.height, buffer);
        }
    }
    buffer.truncate(decoded_len);
    convert_frame(
        info.width,
        info.height,
        info.color_type,
        info.line_size,
        &buffer,
    )
}

/// Encode a deterministic 16-bit RGBA PNG (bit depth 16, color type RGBA)
/// preserving every 16-bit sRGB-encoded sample and straight alpha exactly.
pub fn encode_png16(frame: &Png16Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let (_, _, pixels) = validate_png_dimensions(width, height)?;
    validate_png_buffer_bytes(pixels, 8, "16-bit RGBA output")?;
    let mut data = Vec::with_capacity(frame.pixels().len().saturating_mul(2));
    for sample in frame.pixels() {
        data.extend_from_slice(&sample.to_be_bytes());
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Sixteen);
        encoder.set_compression(png::Compression::Balanced);
        let mut writer = encoder
            .write_header()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .write_image_data(&data)
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
    }
    if bytes.len() > MAX_PNG_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PNG output exceeds the {MAX_PNG_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Decode a 16-bit PNG into raw straight-alpha sRGB-encoded RGBA16 samples.
///
/// Supported inputs: 16-bit grayscale, grayscale+alpha, RGB, and RGBA
/// (non-interlaced and Adam7 interlaced; first frame only). Grayscale expands
/// to R=G=B and missing alpha becomes 65535. Bit depths 1/2/4/8 and indexed
/// color return typed `Unsupported`; malformed/truncated input returns
/// `Decode`. Embedded color-profile chunks are not applied.
pub fn decode_png16(bytes: &[u8]) -> Result<Png16Frame, CodecError> {
    decode_png16_bounded(bytes, 8, "RGBA16 output")
}

fn decode_png16_bounded(
    bytes: &[u8],
    output_bytes_per_pixel: u64,
    output_label: &str,
) -> Result<Png16Frame, CodecError> {
    validate_png_input_size(bytes)?;
    let mut decoder = new_png_decoder(bytes);
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder
        .read_info()
        .map_err(map_png_decoding_error)?;
    let (width, height, bit_depth, color_type) = {
        let info = reader.info();
        (info.width, info.height, info.bit_depth, info.color_type)
    };
    let (_, _, pixels) = validate_png_dimensions(width, height)?;
    if bit_depth != png::BitDepth::Sixteen {
        return Err(CodecError::Unsupported(format!(
            "only 16-bit PNG input is supported by the 16-bit PNG APIs, got {}-bit samples",
            png_bit_depth_bits(bit_depth)
        )));
    }
    match color_type {
        png::ColorType::Grayscale
        | png::ColorType::GrayscaleAlpha
        | png::ColorType::Rgb
        | png::ColorType::Rgba => {}
        png::ColorType::Indexed => {
            return Err(CodecError::Unsupported(
                "indexed PNG cannot carry 16-bit samples; expected 16-bit grayscale, grayscale_alpha, rgb, or rgba"
                    .to_string(),
            ));
        }
    }
    validate_png_buffer_bytes(pixels, output_bytes_per_pixel, output_label)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| CodecError::Decode("output buffer size is not representable".to_string()))?;
    if size as u64 > MAX_PNG_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PNG decoded channel buffer exceeds the {MAX_PNG_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut buffer = vec![0u8; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(map_png_decoding_error)?;
    if info.width != width || info.height != height {
        return Err(CodecError::Unsupported(
            "sub-frame APNG requires compositing and is not supported by 16-bit PNG decode"
                .to_string(),
        ));
    }
    if info.bit_depth != png::BitDepth::Sixteen || info.color_type != color_type {
        return Err(CodecError::Decode(
            "PNG decoded header disagrees with decoded channel layout".to_string(),
        ));
    }
    convert_frame16(
        info.width,
        info.height,
        info.color_type,
        info.line_size,
        &buffer[..info.buffer_size()],
    )
}

fn read_be_u16(row: &[u8], sample: usize) -> Result<u16, CodecError> {
    let byte = sample
        .checked_mul(2)
        .ok_or_else(|| CodecError::Unsupported("PNG sample index overflows".to_string()))?;
    let pair = row
        .get(byte..byte + 2)
        .ok_or_else(|| CodecError::Decode("truncated PNG 16-bit scan line".to_string()))?;
    Ok(u16::from_be_bytes([pair[0], pair[1]]))
}

fn convert_frame16(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    line_size: usize,
    source: &[u8],
) -> Result<Png16Frame, CodecError> {
    let channels = match color_type {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::Rgba => 4usize,
        png::ColorType::Indexed => {
            return Err(CodecError::Unsupported(
                "indexed PNG cannot carry 16-bit samples".to_string(),
            ));
        }
    };
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Decode("PNG width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Decode("PNG height overflows usize".to_string()))?;
    let row_bytes = line_size;
    let expected_row = width_usize
        .checked_mul(channels)
        .and_then(|samples| samples.checked_mul(2))
        .ok_or_else(|| CodecError::Unsupported("PNG scan line size overflows".to_string()))?;
    if row_bytes != expected_row {
        return Err(CodecError::Decode(format!(
            "PNG scan line size {row_bytes} does not match expected {expected_row}"
        )));
    }
    let source_len = row_bytes
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("PNG decoded size overflows".to_string()))?;
    if source.len() < source_len {
        return Err(CodecError::Decode(
            "truncated PNG 16-bit scan line data".to_string(),
        ));
    }
    let pixel_count = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("PNG pixel count overflows".to_string()))?;
    let mut pixels = Vec::with_capacity(
        pixel_count
            .checked_mul(4)
            .ok_or_else(|| CodecError::Unsupported("PNG RGBA16 size overflows".to_string()))?,
    );
    for y in 0..height_usize {
        let start = y
            .checked_mul(row_bytes)
            .ok_or_else(|| CodecError::Unsupported("PNG row offset overflows".to_string()))?;
        let row = source
            .get(start..start + row_bytes)
            .ok_or_else(|| CodecError::Decode("truncated PNG scan line".to_string()))?;
        for x in 0..width_usize {
            let base = x * channels;
            let (red, green, blue, alpha) = match color_type {
                png::ColorType::Grayscale => {
                    let value = read_be_u16(row, base)?;
                    (value, value, value, 65535)
                }
                png::ColorType::GrayscaleAlpha => {
                    let value = read_be_u16(row, base)?;
                    let alpha = read_be_u16(row, base + 1)?;
                    (value, value, value, alpha)
                }
                png::ColorType::Rgb => (
                    read_be_u16(row, base)?,
                    read_be_u16(row, base + 1)?,
                    read_be_u16(row, base + 2)?,
                    65535,
                ),
                png::ColorType::Rgba => (
                    read_be_u16(row, base)?,
                    read_be_u16(row, base + 1)?,
                    read_be_u16(row, base + 2)?,
                    read_be_u16(row, base + 3)?,
                ),
                png::ColorType::Indexed => unreachable!("indexed color is rejected above"),
            };
            pixels.extend_from_slice(&[red, green, blue, alpha]);
        }
    }
    Png16Frame::new(width, height, pixels)
}

fn srgb16_to_linear(value: u16) -> f32 {
    let encoded = f64::from(value) / 65535.0;
    let linear = if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    };
    linear as f32
}

/// Thread-safe lookup table for the exact `srgb16_to_linear` transfer.
fn srgb16_to_linear_lut() -> &'static [f32] {
    static LUT: OnceLock<Vec<f32>> = OnceLock::new();
    LUT.get_or_init(|| {
        (0..SRGB16_LINEAR_LUT_LEN)
            .map(|value| srgb16_to_linear(u16::try_from(value).unwrap_or(u16::MAX)))
            .collect()
    })
    .as_slice()
}

fn linear_to_srgb16(value: f32) -> u16 {
    if value.is_nan() || value <= 0.0 {
        return 0;
    }
    if value >= 1.0 {
        return 65535;
    }
    let linear = f64::from(value);
    let encoded = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    let scaled = (encoded * 65535.0).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        0
    } else if scaled >= 65535.0 {
        65535
    } else {
        scaled as u16
    }
}

fn linear_alpha_to_u16(value: f32) -> u16 {
    if value.is_nan() || value <= 0.0 {
        0
    } else if value >= 1.0 {
        65535
    } else {
        let scaled = (f64::from(value) * 65535.0).round();
        if !scaled.is_finite() || scaled <= 0.0 {
            0
        } else if scaled >= 65535.0 {
            65535
        } else {
            scaled as u16
        }
    }
}

/// Decode a 16-bit PNG into linear HDR RGBA f32 pixels (`HdrFrame`).
///
/// 16-bit PNG samples are interpreted as sRGB-encoded sRGB primaries and
/// converted with the standard sRGB EOTF; alpha is linear `a/65535` (straight,
/// no premultiplication). The 16-bit RGBA value range maps into linear
/// [0, 1]; no tone mapping is applied. The linear working buffer is bounded
/// to 256 MiB (at most 16,777,216 pixels).
pub fn decode_png_hdr(bytes: &[u8]) -> Result<HdrFrame, CodecError> {
    let frame = decode_png16_bounded(bytes, 16, "linear HDR output")?;
    let lut = srgb16_to_linear_lut();
    let mut linear = Vec::with_capacity(frame.pixels().len());
    for pixel in frame.pixels().chunks_exact(4) {
        linear.push(lut[usize::from(pixel[0])]);
        linear.push(lut[usize::from(pixel[1])]);
        linear.push(lut[usize::from(pixel[2])]);
        linear.push(f32::from(pixel[3]) / 65535.0);
    }
    HdrFrame::new(frame.width(), frame.height(), linear).map_err(|error| {
        CodecError::Decode(format!("PNG decoded HDR frame is invalid: {error}"))
    })
}

/// Encode a linear `HdrFrame` as a deterministic 16-bit RGBA PNG.
///
/// Linear RGB is clamped to [0, 1] (NaN/negative -> 0, >= 1 and +infinity ->
/// 65535), encoded with the standard sRGB OETF, and rounded to the nearest
/// 16-bit sample; alpha is clamped linearly to [0, 1] without an sRGB
/// transfer or premultiplication and rounded to nearest. Highlights above
/// linear 1.0 clip; no compressive tone mapping is applied. Output is always
/// 16-bit RGBA (color type 6) and deterministic.
pub fn encode_png_hdr(hdr: &HdrFrame) -> Result<Vec<u8>, CodecError> {
    let width = hdr.width();
    let height = hdr.height();
    let (_, _, pixels) = validate_png_dimensions(width, height)?;
    validate_png_buffer_bytes(pixels, 16, "HDR frame input")?;
    let mut rgba = Vec::with_capacity(hdr.pixels().len());
    for pixel in hdr.pixels().chunks_exact(4) {
        rgba.push(linear_to_srgb16(pixel[0]));
        rgba.push(linear_to_srgb16(pixel[1]));
        rgba.push(linear_to_srgb16(pixel[2]));
        rgba.push(linear_alpha_to_u16(pixel[3]));
    }
    let frame = Png16Frame::new(width, height, rgba)?;
    encode_png16(&frame)
}

/// Decode full-canvas APNG frames. A still PNG returns one frame. Sub-frame
/// APNGs are rejected instead of returning uncomposited tiles.
pub fn decode_apng(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    validate_png_input_size(bytes)?;
    let mut decoder = new_png_decoder(bytes);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(map_png_decoding_error)?;
    let (canvas_width, canvas_height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    let _ = validate_png_dimensions(canvas_width, canvas_height)?;
    let frame_count = reader
        .info()
        .animation_control
        .as_ref()
        .map_or(1, |control| control.num_frames);
    if frame_count == 0 || frame_count > 1_000_000 {
        return Err(CodecError::Unsupported(format!(
            "APNG frame count {frame_count} is not supported"
        )));
    }
    let mut frames = Vec::with_capacity(frame_count.min(1024) as usize);
    for _ in 0..frame_count {
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| CodecError::Decode("output buffer size is not representable".to_string()))?;
        if size as u64 > MAX_PNG_OUTPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "APNG frame exceeds {MAX_PNG_OUTPUT_BYTES} bytes"
            )));
        }
        let mut buffer = vec![0u8; size];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(map_png_decoding_error)?;
        if info.bit_depth != png::BitDepth::Eight {
            return Err(CodecError::Unsupported(format!(
                "only 8-bit APNG output is supported, got {:?}",
                info.bit_depth
            )));
        }
        if info.width != canvas_width || info.height != canvas_height {
            return Err(CodecError::Unsupported(
                "sub-frame APNG requires compositing and is not supported".to_string(),
            ));
        }
        let decoded_len = validate_decoded_output_len(info.buffer_size(), buffer.len())?;
        frames.push(convert_frame(
            info.width,
            info.height,
            info.color_type,
            info.line_size,
            &buffer[..decoded_len],
        )?);
    }
    Ok(frames)
}

fn png_frame_length(width: u32, height: u32) -> Result<usize, CodecError> {
    let length = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("PNG dimensions overflow".to_string()))?;
    if length as u64 > MAX_PNG_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PNG frame exceeds {MAX_PNG_OUTPUT_BYTES} bytes"
        )));
    }
    Ok(length)
}

fn validate_decoded_output_len(
    decoded_len: usize,
    buffer_len: usize,
) -> Result<usize, CodecError> {
    if decoded_len > buffer_len {
        return Err(CodecError::Decode(format!(
            "PNG decoder reported {decoded_len} output bytes for a {buffer_len}-byte buffer"
        )));
    }
    Ok(decoded_len)
}

fn convert_frame(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    line_size: usize,
    source: &[u8],
) -> Result<Frame, CodecError> {
    let row_bytes = usize::try_from(line_size)
        .map_err(|_| CodecError::Decode("line size overflows usize".to_string()))?;
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Decode("PNG width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Decode("PNG height overflows usize".to_string()))?;
    let channels = match color_type {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::Rgba => 4usize,
        png::ColorType::Indexed => {
            return Err(CodecError::Decode(
                "indexed PNG was not expanded by normalization".to_string(),
            ));
        }
    };
    let expected_row = width_usize
        .checked_mul(channels)
        .ok_or_else(|| CodecError::Unsupported("PNG scan line size overflows".to_string()))?;
    if row_bytes < expected_row {
        return Err(CodecError::Decode("truncated PNG scan line".to_string()));
    }
    let length = png_frame_length(width, height)?;
    let mut rgba = Vec::with_capacity(length);
    for y in 0..height_usize {
        let start = y
            .checked_mul(row_bytes)
            .ok_or_else(|| CodecError::Unsupported("PNG row offset overflows".to_string()))?;
        let row = source
            .get(start..)
            .and_then(|remaining| remaining.get(..row_bytes))
            .ok_or_else(|| CodecError::Decode("truncated PNG scan line".to_string()))?;
        let pixels = &row[..expected_row];
        match color_type {
            png::ColorType::Grayscale => {
                for &value in pixels {
                    rgba.extend_from_slice(&[value, value, value, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for pair in pixels.chunks_exact(2) {
                    rgba.extend_from_slice(&[pair[0], pair[0], pair[0], pair[1]]);
                }
            }
            png::ColorType::Rgb => {
                for rgb in pixels.chunks_exact(3) {
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
            png::ColorType::Rgba => rgba.extend_from_slice(pixels),
            png::ColorType::Indexed => {
                return Err(CodecError::Decode(
                    "indexed PNG was not expanded by normalization".to_string(),
                ));
            }
        }
    }
    Frame::new(width, height, rgba)
}

/// Write a deterministic numbered PNG sequence with frame-000000.png names.
pub fn write_png_sequence(
    frames: &[Frame],
    directory: &Path,
) -> Result<Vec<PathBuf>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a PNG sequence needs at least one frame".to_string(),
        ));
    }
    std::fs::create_dir_all(directory)
        .map_err(|error| CodecError::Io(format!("create {}: {error}", directory.display())))?;
    let mut paths = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        let path = directory.join(format!("frame-{index:06}.png"));
        let bytes = encode_png(frame)?;
        let temporary = directory.join(format!("frame-{index:06}.png.tmp"));
        std::fs::write(&temporary, bytes)
            .map_err(|error| CodecError::Io(format!("write {}: {error}", temporary.display())))?;
        std::fs::rename(&temporary, &path)
            .map_err(|error| CodecError::Io(format!("rename {}: {error}", path.display())))?;
        paths.push(path);
    }
    Ok(paths)
}

/// Read all PNG files in a directory, sorted by file name.
pub fn read_png_sequence(directory: &Path) -> Result<Vec<Frame>, CodecError> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", directory.display())))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("png"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Err(CodecError::Io(format!(
            "no PNG frames in {}",
            directory.display()
        )));
    }
    paths
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path)
                .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
            decode_png(&bytes)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_raw_png(
        width: u32,
        height: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(color);
            encoder.set_depth(depth);
            let mut writer = encoder.write_header().expect("write PNG header");
            writer.write_image_data(data).expect("write PNG data");
            writer.finish().expect("finish PNG");
        }
        bytes
    }

    #[test]
    fn srgb16_linear_lut_matches_direct_formula_for_every_entry() {
        let lut = srgb16_to_linear_lut();
        assert_eq!(lut.len(), SRGB16_LINEAR_LUT_LEN);
        for raw in 0..=u16::MAX {
            let expected = srgb16_to_linear(raw);
            let actual = lut[usize::from(raw)];
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "LUT mismatch at sample {raw}"
            );
        }
        assert_eq!(lut[0].to_bits(), 0.0f32.to_bits());
        assert_eq!(lut[usize::from(u16::MAX)].to_bits(), 1.0f32.to_bits());
    }

    #[test]
    fn decode_png_hdr_uses_lut_bit_identically() {
        let samples: [[u16; 4]; 5] = [
            [0, 1, 0x0404, 0],
            [0x0405, 0x7fff, 0x8000, 0x1234],
            [0xabcd, 0xffff, 0x0f0f, 0x8000],
            [0x3333, 0x6666, 0x9999, 0xcccc],
            [0xffff, 0x0000, 0x0404, 0xffff],
        ];
        let mut pixels = Vec::new();
        for pixel in samples {
            pixels.extend_from_slice(&pixel);
        }
        let frame = Png16Frame::new(5, 1, pixels).expect("valid Png16Frame");
        let bytes = encode_png16(&frame).expect("encode 16-bit PNG");
        let hdr = decode_png_hdr(&bytes).expect("decode HDR PNG");
        assert_eq!(hdr.width(), 5);
        assert_eq!(hdr.height(), 1);
        let mut expected = Vec::new();
        for pixel in samples {
            expected.push(srgb16_to_linear(pixel[0]));
            expected.push(srgb16_to_linear(pixel[1]));
            expected.push(srgb16_to_linear(pixel[2]));
            expected.push(f32::from(pixel[3]) / 65535.0);
        }
        assert_eq!(hdr.pixels().len(), expected.len());
        for (actual, expected) in hdr.pixels().iter().zip(expected.iter()) {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
    }

    #[test]
    fn decode_png_rgba_direct_path_preserves_pixels_and_alpha() {
        let mut pixels = Vec::new();
        for index in 0..35u8 {
            pixels.extend_from_slice(&[
                index.wrapping_mul(7),
                index.wrapping_mul(13),
                index.wrapping_mul(29),
                index.wrapping_mul(37),
            ]);
        }
        let frame = Frame::new(7, 5, pixels).expect("valid frame");
        let bytes = encode_png(&frame).expect("encode RGBA PNG");
        let decoded = decode_png(&bytes).expect("decode RGBA PNG");
        assert_eq!(decoded, frame);
        assert_eq!(decoded.rgba().len(), 7 * 5 * 4);
    }

    #[test]
    fn decode_png_non_rgba_color_types_normalize_to_rgba8() {
        let gray = encode_raw_png(2, 2, png::ColorType::Grayscale, png::BitDepth::Eight, &[0, 64, 128, 255]);
        let frame = decode_png(&gray).expect("decode grayscale");
        assert_eq!(frame.width(), 2);
        assert_eq!(frame.height(), 2);
        assert_eq!(
            frame.rgba(),
            &[0, 0, 0, 255, 64, 64, 64, 255, 128, 128, 128, 255, 255, 255, 255, 255]
        );

        let gray_alpha = encode_raw_png(
            2,
            1,
            png::ColorType::GrayscaleAlpha,
            png::BitDepth::Eight,
            &[10, 20, 30, 40],
        );
        let frame = decode_png(&gray_alpha).expect("decode grayscale alpha");
        assert_eq!(frame.rgba(), &[10, 10, 10, 20, 30, 30, 30, 40]);

        let rgb = encode_raw_png(
            2,
            1,
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &[1, 2, 3, 4, 5, 6],
        );
        let frame = decode_png(&rgb).expect("decode RGB");
        assert_eq!(frame.rgba(), &[1, 2, 3, 255, 4, 5, 6, 255]);

        let mut indexed = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut indexed, 2, 1);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(vec![255, 0, 0, 0, 255, 0, 0, 0, 255]);
            let mut writer = encoder.write_header().expect("write indexed header");
            writer.write_image_data(&[1, 0]).expect("write indexed data");
            writer.finish().expect("finish indexed PNG");
        }
        let frame = decode_png(&indexed).expect("decode indexed");
        assert_eq!(frame.rgba(), &[0, 255, 0, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn decode_png_16_bit_samples_use_high_byte() {
        let data = [0x12u8, 0x34, 0xabu8, 0xcd, 0x00u8, 0xff];
        let rgb16 = encode_raw_png(1, 1, png::ColorType::Rgb, png::BitDepth::Sixteen, &data);
        let frame = decode_png(&rgb16).expect("decode 16-bit RGB");
        assert_eq!(frame.rgba(), &[0x12, 0xab, 0x00, 255]);
    }

    #[test]
    fn decode_png_and_apng_preserve_alpha_frames() {
        let first = Frame::new(2, 2, vec![
            255, 0, 0, 255, 0, 255, 0, 128,
            0, 0, 255, 0, 255, 255, 255, 64,
        ])
        .expect("valid first frame");
        let second = Frame::new(2, 2, vec![
            10, 20, 30, 40, 50, 60, 70, 80,
            90, 100, 110, 120, 130, 140, 150, 160,
        ])
        .expect("valid second frame");
        let apng = crate::encode_apng(&[first.clone(), second.clone()], 1, 30)
            .expect("encode APNG");
        let frames = decode_apng(&apng).expect("decode APNG");
        assert_eq!(frames, vec![first, second.clone()]);

        let still = encode_png(&second).expect("encode still PNG");
        let decoded = decode_png(&still).expect("decode still PNG");
        assert_eq!(decoded, second);
    }

    #[test]
    fn decode_png_rejects_truncated_output_buffers() {
        let error = validate_decoded_output_len(9, 8).expect_err("must reject overflow");
        assert_eq!(error.code(), "decode");
        let frame = Frame::new(2, 2, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16])
            .expect("valid frame");
        let bytes = encode_png(&frame).expect("encode PNG");
        let truncated = &bytes[..bytes.len() / 2];
        let error = decode_png(truncated).expect_err("truncated PNG must fail");
        assert!(matches!(error, CodecError::Decode(_)));
    }
}
