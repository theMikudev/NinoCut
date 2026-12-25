//! Native OpenEXR (HDR) decoder and deterministic RGBA8/linear encoder.
//!
//! Decoding uses the pure-Rust `exr` crate (BSD-3-Clause,
//! `default-features = false`, no rayon/unsafe) in single-part mode for
//! scanline images and single-level tiled images. Half (F16) and float (F32)
//! RGB channels with optional A, or a single luminance Y channel, are decoded
//! into linear f32 RGBA pixels (alpha defaults to 1.0 and grayscale expands to
//! R=G=B). Supported compressions are uncompressed, RLE, ZIP1, ZIP16, and PIZ;
//! other compressions, U32 channels, subsampled channels, multi-resolution
//! tiled images, multipart/multi-layer files, deep data, and unsupported
//! channel layouts return typed `CodecError::Unsupported` errors. Malformed or
//! truncated files return `CodecError::Decode`.
//!
//! Decoding is bounded to 256 MiB input, 16,384 pixels per side, 64 Mi pixels,
//! and 256 MiB decoded buffers/output (the linear RGBA f32 working buffer is
//! 16 bytes per pixel, so the 256 MiB output bound caps HDR decode at
//! 16,777,216 pixels in addition to the pixel ceiling).
//!
//! RGBA8 conversion is deterministic: linear RGB channels are clamped to
//! [0, 1] (NaN and negative values map to 0, values >= 1 including +infinity
//! map to 255), encoded with the standard sRGB OETF, and rounded to the
//! nearest 8-bit value; alpha is clamped to [0, 1] linearly (no sRGB transfer
//! and no premultiplication) and rounded to nearest. HDR-to-RGBA8 conversion
//! therefore clips highlights above linear 1.0 rather than applying a
//! compressive tone curve.
//!
//! Encoding writes a deterministic single-part uncompressed scanline EXR with
//! 32-bit float R, G, B, A channels (straight alpha). `encode_exr` encodes
//! linear `HdrFrame` pixels directly; `encode_exr_rgba8` linearizes sRGB RGB8
//! with the standard sRGB EOTF and stores alpha as linear coverage `a / 255`.

use std::io::Cursor;

use ::exr::prelude::{
    AnyChannels, Compression as ExrCompression, Encoding, FlatSamples, Image, Layer, MetaData,
    ReadChannels, ReadLayers, SampleType, SpecificChannels, Vec2, WritableImage, read,
};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported OpenEXR side length in pixels.
pub const MAX_EXR_DIMENSION: u32 = 16_384;
/// Maximum supported OpenEXR pixel count.
pub const MAX_EXR_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted OpenEXR input size in bytes.
pub const MAX_EXR_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced OpenEXR RGBA8/HDR output buffer size in bytes.
pub const MAX_EXR_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const EXR_MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];
const EXR_VERSION: u32 = 2;
const EXR_FLAG_DEEP_DATA: u32 = 1 << 11;
const EXR_FLAG_MULTIPART: u32 = 1 << 12;

/// Linear HDR RGBA f32 frame in row-major order (straight alpha).
#[derive(Clone, Debug, PartialEq)]
pub struct HdrFrame {
    width: u32,
    height: u32,
    pixels: Vec<f32>,
}

impl HdrFrame {
    /// Create an HDR frame from linear RGBA f32 pixels (4 floats per pixel).
    pub fn new(width: u32, height: u32, pixels: Vec<f32>) -> Result<Self, CodecError> {
        if width == 0 || height == 0 {
            return Err(CodecError::InvalidFrame(
                "width and height must be greater than zero".to_string(),
            ));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().map(|height| width * height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| {
                CodecError::InvalidFrame("HDR frame size overflows usize".to_string())
            })?;
        if pixels.len() != expected {
            return Err(CodecError::InvalidFrame(format!(
                "expected {expected} linear RGBA floats, got {}",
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

    /// Linear RGBA f32 pixels in row-major order.
    #[must_use]
    pub fn pixels(&self) -> &[f32] {
        &self.pixels
    }

    /// Consume the frame and return its linear RGBA f32 pixels.
    #[must_use]
    pub fn into_pixels(self) -> Vec<f32> {
        self.pixels
    }
}

fn map_exr_error(error: ::exr::error::Error) -> CodecError {
    use ::exr::error::Error;
    match error {
        Error::NotSupported(message) => CodecError::Unsupported(format!("EXR: {message}")),
        Error::Invalid(message) => CodecError::Decode(format!("malformed EXR: {message}")),
        Error::Io(inner) => {
            CodecError::Decode(format!("truncated or unreadable EXR: {inner}"))
        }
        Error::Aborted => CodecError::Decode("EXR decode aborted".to_string()),
    }
}

fn validate_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() > MAX_EXR_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "EXR input exceeds the {MAX_EXR_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_exr_prefix(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() < 8 {
        return Err(CodecError::Decode("truncated EXR header".to_string()));
    }
    if bytes[0..4] != EXR_MAGIC {
        return Err(CodecError::Decode(
            "missing OpenEXR magic bytes 76 2f 31 01".to_string(),
        ));
    }
    let flags = u32::from_le_bytes(
        bytes[4..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated EXR version field".to_string()))?,
    );
    let version = flags & 0xFF;
    if version != EXR_VERSION {
        return Err(CodecError::Unsupported(format!(
            "EXR file format version {version} is not supported; expected version 2"
        )));
    }
    if flags & EXR_FLAG_DEEP_DATA != 0 {
        return Err(CodecError::Unsupported(
            "EXR deep data is not supported".to_string(),
        ));
    }
    if flags & EXR_FLAG_MULTIPART != 0 {
        return Err(CodecError::Unsupported(
            "multipart/multi-layer EXR is not supported; expected one part".to_string(),
        ));
    }
    if flags >> 13 != 0 {
        return Err(CodecError::Unsupported(
            "EXR file uses unsupported feature flags".to_string(),
        ));
    }
    Ok(())
}

fn validate_decode_channel_layout(
    header: &::exr::meta::header::Header,
) -> Result<(), CodecError> {
    let mut has_red = false;
    let mut has_green = false;
    let mut has_blue = false;
    let mut has_alpha = false;
    let mut has_luminance = false;
    for channel in &header.channels.list {
        if channel.sampling != Vec2(1, 1) {
            return Err(CodecError::Unsupported(format!(
                "EXR channel subsampling {}x{} is not supported",
                channel.sampling.x(),
                channel.sampling.y()
            )));
        }
        if channel.sample_type == SampleType::U32 {
            return Err(CodecError::Unsupported(format!(
                "EXR channel `{}` uses U32 samples; only F16 half and F32 float channels are supported",
                channel.name
            )));
        }
        let name = channel.name.to_string();
        let slot = match name.as_str() {
            "R" => &mut has_red,
            "G" => &mut has_green,
            "B" => &mut has_blue,
            "A" => &mut has_alpha,
            "Y" => &mut has_luminance,
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "EXR channel layout includes unsupported channel `{name}`; expected R/G/B with optional A, or Y"
                )));
            }
        };
        if *slot {
            return Err(CodecError::Unsupported(format!(
                "EXR channel layout contains duplicate channel `{name}`"
            )));
        }
        *slot = true;
    }
    if has_luminance {
        if has_red || has_green || has_blue || has_alpha {
            return Err(CodecError::Unsupported(
                "EXR channel layout mixes luminance Y with RGB/RGBA channels; expected R/G/B with optional A, or Y alone"
                    .to_string(),
            ));
        }
        return Ok(());
    }
    if !(has_red && has_green && has_blue) {
        return Err(CodecError::Unsupported(
            "EXR channel layout must contain R, G, and B (with optional A) or a single Y channel"
                .to_string(),
        ));
    }
    Ok(())
}

fn validate_decode_header(
    header: &::exr::meta::header::Header,
) -> Result<(u32, u32, usize), CodecError> {
    if header.deep {
        return Err(CodecError::Unsupported(
            "EXR deep data is not supported".to_string(),
        ));
    }
    match header.blocks {
        ::exr::meta::BlockDescription::ScanLines => {}
        ::exr::meta::BlockDescription::Tiles(tile) => {
            if tile.level_mode != ::exr::meta::attribute::LevelMode::Singular {
                return Err(CodecError::Unsupported(
                    "EXR tiled multi-resolution (mip/rip map) images are not supported; expected a single resolution level"
                        .to_string(),
                ));
            }
        }
    }
    match header.compression {
        ExrCompression::Uncompressed
        | ExrCompression::RLE
        | ExrCompression::ZIP1
        | ExrCompression::ZIP16
        | ExrCompression::PIZ => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "EXR compression {other} is not supported; expected uncompressed, RLE, ZIP1, ZIP16, or PIZ"
            )));
        }
    }
    validate_decode_channel_layout(header)?;

    let width_usize = header.layer_size.width();
    let height_usize = header.layer_size.height();
    if width_usize == 0 || height_usize == 0 {
        return Err(CodecError::Decode(
            "EXR dimensions must be greater than zero".to_string(),
        ));
    }
    if width_usize > MAX_EXR_DIMENSION as usize || height_usize > MAX_EXR_DIMENSION as usize {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_DIMENSION}-pixel side limit"
        )));
    }
    let width = u32::try_from(width_usize)
        .map_err(|_| CodecError::Unsupported("EXR width exceeds u32".to_string()))?;
    let height = u32::try_from(height_usize)
        .map_err(|_| CodecError::Unsupported("EXR height exceeds u32".to_string()))?;
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_EXR_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_PIXELS}-pixel limit"
        )));
    }
    let hdr_bytes = pixels
        .checked_mul(16)
        .ok_or_else(|| CodecError::Unsupported("EXR HDR output size overflows".to_string()))?;
    if hdr_bytes > MAX_EXR_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "EXR HDR RGBA output exceeds the {MAX_EXR_OUTPUT_BYTES}-byte limit"
        )));
    }
    let channel_bytes = u64::try_from(header.channels.bytes_per_pixel)
        .ok()
        .and_then(|bytes| bytes.checked_mul(pixels))
        .ok_or_else(|| CodecError::Unsupported("EXR channel buffer size overflows".to_string()))?;
    if channel_bytes > MAX_EXR_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "EXR decoded channel buffers exceed the {MAX_EXR_OUTPUT_BYTES}-byte limit"
        )));
    }
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Decode("EXR pixel count exceeds platform limits".to_string()))?;
    Ok((width, height, pixel_count))
}

/// Decode a single-part OpenEXR stream into linear HDR RGBA f32 pixels.
pub fn decode_exr(bytes: &[u8]) -> Result<HdrFrame, CodecError> {
    validate_input_size(bytes)?;
    validate_exr_prefix(bytes)?;
    let metadata = MetaData::read_from_buffered(Cursor::new(bytes), false).map_err(map_exr_error)?;
    if metadata.requirements.has_deep_data {
        return Err(CodecError::Unsupported(
            "EXR deep data is not supported".to_string(),
        ));
    }
    if metadata.requirements.has_multiple_layers || metadata.headers.len() != 1 {
        return Err(CodecError::Unsupported(
            "multipart/multi-layer EXR is not supported; expected one part".to_string(),
        ));
    }
    let header = metadata
        .headers
        .first()
        .ok_or_else(|| CodecError::Decode("EXR contains no header".to_string()))?;
    let (width, height, pixel_count) = validate_decode_header(header)?;

    let image: Image<Layer<AnyChannels<FlatSamples>>> = read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .non_parallel()
        .from_buffered(Cursor::new(bytes))
        .map_err(map_exr_error)?;
    let layer = image.layer_data;
    if layer.size.width() != width as usize || layer.size.height() != height as usize {
        return Err(CodecError::Decode(
            "EXR decoded dimensions disagree with the header".to_string(),
        ));
    }

    let mut pixels = vec![0.0f32; pixel_count * 4];
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 1.0;
    }
    for channel in &layer.channel_data.list {
        let name = channel.name.to_string();
        let length = match &channel.sample_data {
            FlatSamples::F16(samples) => samples.len(),
            FlatSamples::F32(samples) => samples.len(),
            FlatSamples::U32(_) => {
                return Err(CodecError::Unsupported(format!(
                    "EXR channel `{name}` uses U32 samples; only F16 half and F32 float channels are supported"
                )));
            }
        };
        if length != pixel_count {
            return Err(CodecError::Decode(format!(
                "EXR channel `{name}` has {length} samples, expected {pixel_count}"
            )));
        }
        match &channel.sample_data {
            FlatSamples::F16(samples) => {
                for (index, sample) in samples.iter().enumerate() {
                    assign_exr_sample(&name, &mut pixels, index, sample.to_f32());
                }
            }
            FlatSamples::F32(samples) => {
                for (index, sample) in samples.iter().enumerate() {
                    assign_exr_sample(&name, &mut pixels, index, *sample);
                }
            }
            FlatSamples::U32(_) => unreachable!("U32 channels are rejected above"),
        }
    }
    HdrFrame::new(width, height, pixels).map_err(|error| {
        CodecError::Decode(format!("EXR decoded HDR frame is invalid: {error}"))
    })
}

fn assign_exr_sample(name: &str, pixels: &mut [f32], index: usize, value: f32) {
    let base = index * 4;
    match name {
        "R" => pixels[base] = value,
        "G" => pixels[base + 1] = value,
        "B" => pixels[base + 2] = value,
        "A" => pixels[base + 3] = value,
        "Y" => {
            pixels[base] = value;
            pixels[base + 1] = value;
            pixels[base + 2] = value;
        }
        _ => {}
    }
}

static SRGB8_TO_LINEAR_LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();

fn srgb8_to_linear_lut() -> &'static [f32; 256] {
    SRGB8_TO_LINEAR_LUT.get_or_init(|| {
        let mut table = [0.0f32; 256];
        for byte in 0..=u8::MAX {
            let encoded = f64::from(byte) / 255.0;
            let linear = if encoded <= 0.04045 {
                encoded / 12.92
            } else {
                ((encoded + 0.055) / 1.055).powf(2.4)
            };
            table[usize::from(byte)] = linear as f32;
        }
        table
    })
}

pub(crate) fn srgb8_to_linear(byte: u8) -> f32 {
    srgb8_to_linear_lut()[usize::from(byte)]
}

pub(crate) fn linear_to_srgb8(value: f32) -> u8 {
    if value.is_nan() || value <= 0.0 {
        return 0;
    }
    if value >= 1.0 {
        return 255;
    }
    let linear = f64::from(value);
    let encoded = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    let scaled = (encoded * 255.0).round();
    if !scaled.is_finite() || scaled <= 0.0 {
        0
    } else if scaled >= 255.0 {
        255
    } else {
        scaled as u8
    }
}

fn linear_alpha_to_u8(value: f32) -> u8 {
    if value.is_nan() || value <= 0.0 {
        0
    } else if value >= 1.0 {
        255
    } else {
        let scaled = (f64::from(value) * 255.0).round();
        if !scaled.is_finite() || scaled <= 0.0 {
            0
        } else if scaled >= 255.0 {
            255
        } else {
            scaled as u8
        }
    }
}

fn validate_rgba8_output_dimensions(hdr: &HdrFrame) -> Result<(usize, usize), CodecError> {
    let width = hdr.width();
    let height = hdr.height();
    if width > MAX_EXR_DIMENSION || height > MAX_EXR_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_EXR_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("EXR RGBA8 output size overflows".to_string()))?;
    if output_bytes > MAX_EXR_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "EXR RGBA8 output exceeds the {MAX_EXR_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("EXR width exceeds platform limits".to_string()))?;
    let height = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("EXR height exceeds platform limits".to_string()))?;
    Ok((width, height))
}

/// Convert linear HDR RGBA f32 pixels to an RGBA8 frame.
///
/// Linear RGB channels are clamped to [0, 1] (NaN/negative -> 0, >= 1 and
/// +infinity -> 255), encoded with the standard sRGB OETF, and rounded to the
/// nearest 8-bit value. Alpha is clamped to [0, 1] linearly without an sRGB
/// transfer and rounded to nearest. No additional tone mapping is applied, so
/// HDR highlights above linear 1.0 clip to white.
pub fn hdr_to_frame(hdr: &HdrFrame) -> Result<Frame, CodecError> {
    validate_rgba8_output_dimensions(hdr)?;
    let mut rgba = vec![0u8; hdr.pixels().len()];
    for (source, destination) in hdr.pixels().chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        destination[0] = linear_to_srgb8(source[0]);
        destination[1] = linear_to_srgb8(source[1]);
        destination[2] = linear_to_srgb8(source[2]);
        destination[3] = linear_alpha_to_u8(source[3]);
    }
    Frame::new(hdr.width(), hdr.height(), rgba).map_err(|error| {
        CodecError::Decode(format!("EXR converted RGBA8 frame is invalid: {error}"))
    })
}

/// Decode an OpenEXR stream and convert it to an RGBA8 frame using the
/// documented clamp + sRGB OETF + linear alpha rule.
pub fn decode_exr_rgba8(bytes: &[u8]) -> Result<Frame, CodecError> {
    let hdr = decode_exr(bytes)?;
    hdr_to_frame(&hdr)
}

fn validate_encode_dimensions(hdr: &HdrFrame) -> Result<(usize, usize), CodecError> {
    let width = hdr.width();
    let height = hdr.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "HDR frame dimensions must be greater than zero".to_string(),
        ));
    }
    if width > MAX_EXR_DIMENSION || height > MAX_EXR_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_EXR_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "EXR dimensions exceed the {MAX_EXR_PIXELS}-pixel limit"
        )));
    }
    let hdr_bytes = pixels
        .checked_mul(16)
        .ok_or_else(|| CodecError::Unsupported("EXR HDR input size overflows".to_string()))?;
    if hdr_bytes > MAX_EXR_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "EXR HDR input exceeds the {MAX_EXR_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("EXR width exceeds platform limits".to_string()))?;
    let height = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("EXR height exceeds platform limits".to_string()))?;
    Ok((width, height))
}

/// Encode linear HDR RGBA f32 pixels as a deterministic single-part
/// uncompressed scanline OpenEXR with 32-bit float R, G, B, A channels.
pub fn encode_exr(hdr: &HdrFrame) -> Result<Vec<u8>, CodecError> {
    let (width, height) = validate_encode_dimensions(hdr)?;
    let pixels = hdr.pixels();
    let channels = SpecificChannels::rgba(move |position: Vec2<usize>| {
        let index = (position.y() * width + position.x()) * 4;
        (
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        )
    });
    let image: Image<Layer<SpecificChannels<_, _>>> =
        Image::from_encoded_channels((width, height), Encoding::UNCOMPRESSED, channels);
    let mut cursor = Cursor::new(Vec::new());
    image
        .write()
        .non_parallel()
        .to_buffered(&mut cursor)
        .map_err(map_exr_error)?;
    let bytes = cursor.into_inner();
    if bytes.len() > MAX_EXR_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "EXR output exceeds the {MAX_EXR_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Encode an sRGB RGBA8 frame as a deterministic OpenEXR by linearizing RGB
/// with the standard sRGB EOTF and storing alpha as linear coverage a/255.
pub fn encode_exr_rgba8(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let rgba = frame.rgba();
    let mut linear = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        linear.push(srgb8_to_linear(pixel[0]));
        linear.push(srgb8_to_linear(pixel[1]));
        linear.push(srgb8_to_linear(pixel[2]));
        linear.push(f32::from(pixel[3]) / 255.0);
    }
    let hdr = HdrFrame::new(frame.width(), frame.height(), linear)?;
    encode_exr(&hdr)
}

/// Probe OpenEXR dimensions without decoding pixels.
pub(crate) fn probe_exr(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    validate_input_size(bytes)?;
    validate_exr_prefix(bytes)?;
    let metadata = MetaData::read_from_buffered(Cursor::new(bytes), false).map_err(map_exr_error)?;
    if metadata.requirements.has_deep_data {
        return Err(CodecError::Unsupported(
            "EXR deep data is not supported".to_string(),
        ));
    }
    if metadata.requirements.has_multiple_layers || metadata.headers.len() != 1 {
        return Err(CodecError::Unsupported(
            "multipart/multi-layer EXR is not supported; expected one part".to_string(),
        ));
    }
    let header = metadata
        .headers
        .first()
        .ok_or_else(|| CodecError::Decode("EXR contains no header".to_string()))?;
    let width = u32::try_from(header.layer_size.width())
        .map_err(|_| CodecError::Unsupported("EXR width exceeds u32".to_string()))?;
    let height = u32::try_from(header.layer_size.height())
        .map_err(|_| CodecError::Unsupported("EXR height exceeds u32".to_string()))?;
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "EXR dimensions must be greater than zero".to_string(),
        ));
    }
    let mut info = MediaInfo::empty(ContainerFormat::Exr);
    info.width = Some(width);
    info.height = Some(height);
    info.has_video = true;
    info.video_codec = Some("exr".to_string());
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::srgb8_to_linear;

    fn reference_srgb8_to_linear(byte: u8) -> f32 {
        let encoded = f64::from(byte) / 255.0;
        let linear = if encoded <= 0.04045 {
            encoded / 12.92
        } else {
            ((encoded + 0.055) / 1.055).powf(2.4)
        };
        linear as f32
    }

    #[test]
    fn srgb8_to_linear_lut_is_bit_identical_for_all_bytes() {
        for byte in 0..=u8::MAX {
            assert_eq!(
                srgb8_to_linear(byte).to_bits(),
                reference_srgb8_to_linear(byte).to_bits(),
                "sRGB byte {byte}"
            );
        }
    }
}
