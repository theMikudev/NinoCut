//! Native TIFF still-image decoder and deterministic RGBA8 encoder.
//!
//! Decoding uses the pure-Rust `tiff` crate (MIT, `default-features = false`
//! with only `deflate` and `lzw` enabled) and supports the first page of
//! common baseline TIFF/BigTIFF files: 8-bit grayscale (WhiteIsZero or
//! BlackIsZero), 8-bit RGB, and 8-bit RGBA with chunky samples and
//! uncompressed, Deflate (tags 8/0x80B2), or LZW compression. Conversion to
//! RGBA8 expands grayscale to R=G=B with alpha 255 and RGB to alpha 255;
//! RGBA alpha is preserved as stored (no premultiplication). Multi-page files
//! decode deterministically to their first page only.
//!
//! Encoding writes a deterministic single-page little-endian baseline TIFF
//! with one uncompressed RGBA8 strip preserving all four channels exactly.
//!
//! Decoding is bounded to 256 MiB input, 16,384 pixels per side, 64 Mi pixels,
//! and 256 MiB RGBA output (the `tiff` decoder is also given matching
//! buffer/IFD limits). Malformed or truncated input returns
//! `CodecError::Decode`; unsupported compression, sample formats, color
//! layouts, planar storage, or resource limits return
//! `CodecError::Unsupported`.

use std::io::Cursor;

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported TIFF side length in pixels.
pub const MAX_TIFF_DIMENSION: u32 = 16_384;
/// Maximum supported TIFF pixel count.
pub const MAX_TIFF_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted TIFF input size in bytes.
pub const MAX_TIFF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced TIFF RGBA output size in bytes.
pub const MAX_TIFF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const COMPRESSION_NONE: u16 = 1;
const COMPRESSION_LZW: u16 = 5;
const COMPRESSION_DEFLATE: u16 = 8;
const COMPRESSION_OLD_DEFLATE: u16 = 0x80B2;
const PLANAR_CONFIGURATION_CHUNKY: u16 = 1;
const INTERMEDIATE_BUFFER_BYTES: usize = 128 * 1024 * 1024;
const IFD_VALUE_BYTES: usize = 1024 * 1024;

fn map_tiff_decode_error(error: ::tiff::TiffError) -> CodecError {
    use ::tiff::TiffError;
    match error {
        TiffError::UnsupportedError(inner) => CodecError::Unsupported(format!("TIFF: {inner}")),
        TiffError::LimitsExceeded => CodecError::Unsupported(format!(
            "TIFF decode exceeds the {MAX_TIFF_OUTPUT_BYTES}-byte decoding buffer limit"
        )),
        TiffError::IntSizeError => {
            CodecError::Decode("TIFF size exceeds platform address limits".to_string())
        }
        TiffError::FormatError(inner) => CodecError::Decode(format!("malformed TIFF: {inner}")),
        TiffError::IoError(inner) => {
            CodecError::Decode(format!("truncated or unreadable TIFF: {inner}"))
        }
        TiffError::UsageError(inner) => CodecError::Decode(format!("invalid TIFF: {inner}")),
    }
}

fn map_tiff_encode_error(error: ::tiff::TiffError) -> CodecError {
    use ::tiff::TiffError;
    match error {
        TiffError::UnsupportedError(inner) => {
            CodecError::Unsupported(format!("TIFF encode: {inner}"))
        }
        TiffError::LimitsExceeded => {
            CodecError::Encode("TIFF encoder limits exceeded".to_string())
        }
        TiffError::IntSizeError => {
            CodecError::Encode("TIFF output size exceeds platform limits".to_string())
        }
        TiffError::FormatError(inner) => {
            CodecError::Encode(format!("TIFF encode format error: {inner}"))
        }
        TiffError::IoError(inner) => CodecError::Encode(format!("TIFF encode I/O error: {inner}")),
        TiffError::UsageError(inner) => {
            CodecError::Encode(format!("TIFF encode usage error: {inner}"))
        }
    }
}

fn tiff_limits() -> ::tiff::decoder::Limits {
    let mut limits = ::tiff::decoder::Limits::default();
    limits.decoding_buffer_size = MAX_TIFF_OUTPUT_BYTES;
    limits.intermediate_buffer_size = INTERMEDIATE_BUFFER_BYTES;
    limits.ifd_value_size = IFD_VALUE_BYTES;
    limits
}

fn validate_decode_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "TIFF dimensions must be greater than zero".to_string(),
        ));
    }
    if width > MAX_TIFF_DIMENSION || height > MAX_TIFF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "TIFF dimensions exceed the {MAX_TIFF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_TIFF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "TIFF dimensions exceed the {MAX_TIFF_PIXELS}-pixel limit"
        )));
    }
    Ok(pixels)
}

fn validate_encode_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "TIFF frame dimensions must be greater than zero".to_string(),
        ));
    }
    if width > MAX_TIFF_DIMENSION || height > MAX_TIFF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "TIFF dimensions exceed the {MAX_TIFF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_TIFF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "TIFF dimensions exceed the {MAX_TIFF_PIXELS}-pixel limit"
        )));
    }
    Ok(pixels)
}

fn validate_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() > MAX_TIFF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "TIFF input exceeds the {MAX_TIFF_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

/// Decode the first page of a TIFF/BigTIFF stream into an RGBA8 frame.
///
/// Supports 8-bit grayscale (BlackIsZero/WhiteIsZero), 8-bit RGB, and 8-bit
/// RGBA chunky images compressed with none, Deflate (8 or 0x80B2), or LZW.
/// Multi-page inputs deterministically decode the first page only.
pub fn decode_tiff(bytes: &[u8]) -> Result<Frame, CodecError> {
    validate_input_size(bytes)?;
    let mut decoder = ::tiff::decoder::Decoder::new(Cursor::new(bytes))
        .map_err(map_tiff_decode_error)?
        .with_limits(tiff_limits());

    let compression = decoder
        .find_tag_unsigned::<u16>(::tiff::tags::Tag::Compression)
        .map_err(map_tiff_decode_error)?
        .unwrap_or(COMPRESSION_NONE);
    if !matches!(
        compression,
        COMPRESSION_NONE | COMPRESSION_LZW | COMPRESSION_DEFLATE | COMPRESSION_OLD_DEFLATE
    ) {
        return Err(CodecError::Unsupported(format!(
            "TIFF compression method {compression} is not supported; expected uncompressed (1), LZW (5), or Deflate (8/0x80B2)"
        )));
    }

    let planar = decoder
        .find_tag_unsigned::<u16>(::tiff::tags::Tag::PlanarConfiguration)
        .map_err(map_tiff_decode_error)?
        .unwrap_or(PLANAR_CONFIGURATION_CHUNKY);
    if planar != PLANAR_CONFIGURATION_CHUNKY {
        return Err(CodecError::Unsupported(format!(
            "TIFF planar configuration {planar} is not supported; only chunky storage is supported"
        )));
    }

    let (width, height) = decoder
        .dimensions()
        .map_err(map_tiff_decode_error)?;
    let pixels = validate_decode_dimensions(width, height)?;
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("TIFF output size overflows".to_string()))?;
    if output_bytes > MAX_TIFF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "TIFF RGBA output exceeds the {MAX_TIFF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let output_bytes = usize::try_from(output_bytes)
        .map_err(|_| CodecError::Decode("TIFF output size exceeds platform limits".to_string()))?;

    let color_type = decoder.colortype().map_err(map_tiff_decode_error)?;
    let samples_per_pixel: usize = match color_type {
        ::tiff::ColorType::Gray(8) => 1,
        ::tiff::ColorType::RGB(8) => 3,
        ::tiff::ColorType::RGBA(8) => 4,
        other => {
            return Err(CodecError::Unsupported(format!(
                "TIFF color type {other:?} is not supported; expected 8-bit grayscale (Gray(8)), RGB(8), or RGBA(8)"
            )));
        }
    };

    let mut result = ::tiff::decoder::DecodingResult::U8(Vec::new());
    decoder
        .read_image_to_buffer(&mut result)
        .map_err(map_tiff_decode_error)?;
    let data = match result {
        ::tiff::decoder::DecodingResult::U8(data) => data,
        other => {
            return Err(CodecError::Unsupported(format!(
                "TIFF sample layout {other:?} is not supported; expected 8-bit unsigned samples"
            )));
        }
    };
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Decode("TIFF width exceeds platform limits".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Decode("TIFF height exceeds platform limits".to_string()))?;
    let expected_pixels = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("TIFF pixel count overflows".to_string()))?;
    let expected_samples = expected_pixels
        .checked_mul(samples_per_pixel)
        .ok_or_else(|| CodecError::Decode("TIFF sample count overflows".to_string()))?;
    if data.len() != expected_samples {
        return Err(CodecError::Decode(format!(
            "TIFF decoder returned {} samples, expected {expected_samples}",
            data.len()
        )));
    }

    let rgba = match samples_per_pixel {
        4 => data,
        3 => {
            let mut rgba = vec![0u8; output_bytes];
            for (source, destination) in data.chunks_exact(3).zip(rgba.chunks_exact_mut(4)) {
                destination[0] = source[0];
                destination[1] = source[1];
                destination[2] = source[2];
                destination[3] = 255;
            }
            rgba
        }
        1 => {
            let mut rgba = vec![0u8; output_bytes];
            for (&gray, destination) in data.iter().zip(rgba.chunks_exact_mut(4)) {
                destination[0] = gray;
                destination[1] = gray;
                destination[2] = gray;
                destination[3] = 255;
            }
            rgba
        }
        _ => {
            return Err(CodecError::Unsupported(
                "TIFF sample layout is not supported".to_string(),
            ));
        }
    };
    Frame::new(width, height, rgba)
}

/// Encode one RGBA8 frame as a deterministic single-page uncompressed
/// baseline TIFF (little-endian, one RGBA8 strip preserving alpha exactly).
pub fn encode_tiff(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_encode_dimensions(width, height)?;
    let pixel_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("TIFF output size overflows".to_string()))?;
    if pixel_bytes > MAX_TIFF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "TIFF output exceeds the {MAX_TIFF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = ::tiff::encoder::TiffEncoder::new(&mut cursor)
            .map_err(map_tiff_encode_error)?;
        encoder
            .write_image::<::tiff::encoder::colortype::RGBA8>(width, height, frame.rgba())
            .map_err(map_tiff_encode_error)?;
    }
    let bytes = cursor.into_inner();
    if bytes.len() > MAX_TIFF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "TIFF output exceeds the {MAX_TIFF_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Probe TIFF dimensions without decoding pixels.
pub(crate) fn probe_tiff(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    validate_input_size(bytes)?;
    let mut decoder = ::tiff::decoder::Decoder::new(Cursor::new(bytes))
        .map_err(map_tiff_decode_error)?
        .with_limits(tiff_limits());
    let (width, height) = decoder
        .dimensions()
        .map_err(map_tiff_decode_error)?;
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "TIFF dimensions must be greater than zero".to_string(),
        ));
    }
    let mut info = MediaInfo::empty(ContainerFormat::Tiff);
    info.width = Some(width);
    info.height = Some(height);
    info.has_video = true;
    info.video_codec = Some("tiff".to_string());
    Ok(info)
}
