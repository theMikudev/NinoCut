//! Native JPEG still encoder/decoder on top of pure-Rust `jpeg-encoder`,
//! `jpeg-decoder`, and `zune-jpeg`.
//!
//! Decoding returns RGBA8 with alpha 255: 8-bit grayscale (L8) and RGB24 are
//! decoded by `jpeg-decoder`, 16-bit/12-bit grayscale lossless JPEG (L16) is
//! decoded by `jpeg-decoder` and scaled to 8-bit luma, and CMYK/YCCK JPEGs are
//! decoded with `zune-jpeg` (honoring Adobe APP14 inversion and transform) and
//! converted to RGB. JPEG has no alpha channel, so encoding discards the input
//! alpha and produces an opaque image.

use std::io::Cursor;

use jpeg_decoder::PixelFormat;
use jpeg_encoder::{ColorType, Encoder};

use crate::{CodecError, Frame};

pub(crate) const MAX_JPEG_DIMENSION: u32 = 16_384;
pub(crate) const MAX_JPEG_PIXELS: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_JPEG_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
pub(crate) const MAX_JPEG_INPUT_BYTES: usize = 256 * 1024 * 1024;

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "JPEG dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_JPEG_DIMENSION || height > MAX_JPEG_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "JPEG dimensions exceed the {MAX_JPEG_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("JPEG pixel count overflows".to_string()))?;
    if pixels > MAX_JPEG_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "JPEG dimensions exceed the {MAX_JPEG_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("JPEG output size overflows".to_string()))?;
    if output_bytes > MAX_JPEG_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "JPEG RGBA output exceeds the {MAX_JPEG_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(pixels)
}

fn validate_input_len(len: usize) -> Result<(), CodecError> {
    if len == 0 {
        return Err(CodecError::Decode("JPEG input is empty".to_string()));
    }
    if len > MAX_JPEG_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG input exceeds the {MAX_JPEG_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn map_dimension_limit_error(error: CodecError) -> CodecError {
    match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    }
}

/// Encode an RGBA8 frame as a baseline JPEG still.
///
/// `quality` must be in `1..=100`; other values return `CodecError::Encode`.
/// Dimensions are bounded to 16,384 pixels per side, 64 Mi pixels, and 256 MiB
/// of encoded output. The deterministic encoder ignores the alpha channel.
pub fn encode_jpeg(frame: &Frame, quality: u8) -> Result<Vec<u8>, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "JPEG quality must be between 1 and 100".to_string(),
        ));
    }
    validate_dimensions(frame.width(), frame.height())?;
    let width = u16::try_from(frame.width())
        .map_err(|_| CodecError::Unsupported("JPEG width exceeds 65535".to_string()))?;
    let height = u16::try_from(frame.height())
        .map_err(|_| CodecError::Unsupported("JPEG height exceeds 65535".to_string()))?;
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, quality)
        .encode(frame.rgba(), width, height, ColorType::Rgba)
        .map_err(|error| CodecError::Encode(format!("JPEG encode failed: {error}")))?;
    if jpeg.len() > MAX_JPEG_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG output exceeds the {MAX_JPEG_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(jpeg)
}

/// Decode a JPEG still into an RGBA8 frame.
///
/// Inputs are bounded to 256 MiB and decoded dimensions to 16,384 pixels per
/// side, 64 Mi pixels, and 256 MiB RGBA output. Malformed input returns
/// `CodecError::Decode` and resource-limit violations return
/// `CodecError::Unsupported`. Grayscale (L8), RGB24, CMYK/YCCK (converted to
/// RGB with Adobe APP14 handling), and 12/16-bit lossless grayscale (L16,
/// scaled to 8-bit) are decoded with alpha 255.
pub fn decode_jpeg(bytes: &[u8]) -> Result<Frame, CodecError> {
    validate_input_len(bytes.len())?;
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder
        .read_info()
        .map_err(|error| CodecError::Decode(format!("JPEG decode failed: {error}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| CodecError::Decode("JPEG has no image info".to_string()))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    let pixels = validate_dimensions(width, height).map_err(map_dimension_limit_error)?;
    let pixel_format = info.pixel_format;
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("JPEG pixel count exceeds memory".to_string()))?;
    let output_bytes = pixel_count
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("JPEG output size overflows".to_string()))?;

    if pixel_format == PixelFormat::CMYK32 {
        return decode_cmyk_jpeg(bytes, width, height);
    }

    let decoded = decoder
        .decode()
        .map_err(|error| CodecError::Decode(format!("JPEG decode failed: {error}")))?;
    if pixel_format == PixelFormat::L16 {
        let precision = jpeg_sof_precision(bytes)?;
        if !(9..=16).contains(&precision) {
            return Err(CodecError::Decode(format!(
                "JPEG L16 frame has invalid sample precision {precision}"
            )));
        }
        let expected = pixel_count
            .checked_mul(2)
            .ok_or_else(|| CodecError::Unsupported("JPEG L16 size overflows".to_string()))?;
        if decoded.len() != expected {
            return Err(CodecError::Decode(
                "JPEG L16 buffer size is inconsistent".to_string(),
            ));
        }
        let mut rgba = Vec::with_capacity(output_bytes);
        for sample in decoded.chunks_exact(2) {
            let value = u16::from_ne_bytes([sample[0], sample[1]]);
            let gray = scale_lossless_sample(value, precision);
            rgba.extend_from_slice(&[gray, gray, gray, 255]);
        }
        return Frame::new(width, height, rgba)
            .map_err(|error| CodecError::Decode(error.to_string()));
    }

    let mut rgba = Vec::with_capacity(output_bytes);
    match pixel_format {
        PixelFormat::L8 => {
            if decoded.len() != pixel_count {
                return Err(CodecError::Decode(
                    "JPEG grayscale buffer size is inconsistent".to_string(),
                ));
            }
            for value in decoded {
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        PixelFormat::RGB24 => {
            let expected = pixel_count
                .checked_mul(3)
                .ok_or_else(|| CodecError::Unsupported("JPEG RGB size overflows".to_string()))?;
            if decoded.len() != expected {
                return Err(CodecError::Decode(
                    "JPEG RGB buffer size is inconsistent".to_string(),
                ));
            }
            for pixel in decoded.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        PixelFormat::L16 | PixelFormat::CMYK32 => {
            return Err(CodecError::Decode(format!(
                "JPEG pixel format {pixel_format:?} was handled inconsistently"
            )));
        }
    }
    Frame::new(width, height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

fn decode_cmyk_jpeg(bytes: &[u8], width: u32, height: u32) -> Result<Frame, CodecError> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    use zune_jpeg::JpegDecoder;

    let max_side = usize::try_from(MAX_JPEG_DIMENSION)
        .map_err(|_| CodecError::Unsupported("JPEG side limit exceeds memory".to_string()))?;
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_strict_mode(true)
        .set_use_unsafe(false)
        .set_max_width(max_side)
        .set_max_height(max_side);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|error| CodecError::Decode(format!("JPEG decode failed: {error}")))?;
    let dimensions = decoder
        .dimensions()
        .ok_or_else(|| CodecError::Decode("JPEG CMYK has no dimensions".to_string()))?;
    if dimensions != (width as usize, height as usize) {
        return Err(CodecError::Decode(
            "JPEG CMYK dimensions are inconsistent".to_string(),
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
        .ok_or_else(|| CodecError::Unsupported("JPEG CMYK size overflows".to_string()))?;
    if decoder.output_buffer_size() != Some(expected) {
        return Err(CodecError::Decode(
            "JPEG CMYK output buffer size is inconsistent".to_string(),
        ));
    }
    let mut rgba = vec![0u8; expected];
    decoder
        .decode_into(&mut rgba)
        .map_err(|error| CodecError::Decode(format!("JPEG decode failed: {error}")))?;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Frame::new(width, height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

fn jpeg_sof_precision(bytes: &[u8]) -> Result<u8, CodecError> {
    if bytes.len() < 2 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return Err(CodecError::Decode(
            "JPEG SOF precision requires a JPEG stream".to_string(),
        ));
    }
    let mut offset = 2usize;
    while offset < bytes.len() {
        if bytes[offset] != 0xff {
            return Err(CodecError::Decode(
                "JPEG marker stream is malformed".to_string(),
            ));
        }
        while offset < bytes.len() && bytes[offset] == 0xff {
            offset += 1;
        }
        if offset >= bytes.len() {
            return Err(CodecError::Decode(
                "JPEG marker stream is truncated".to_string(),
            ));
        }
        let marker = bytes[offset];
        offset += 1;
        if marker == 0xd9 {
            return Err(CodecError::Decode(
                "JPEG ended before its frame header".to_string(),
            ));
        }
        if marker == 0xd8
            || marker == 0x01
            || (0xd0..=0xd7).contains(&marker)
        {
            continue;
        }
        if offset + 2 > bytes.len() {
            return Err(CodecError::Decode(
                "JPEG segment length is truncated".to_string(),
            ));
        }
        let length = usize::from(u16::from_be_bytes([bytes[offset], bytes[offset + 1]]));
        if length < 2 || offset + length > bytes.len() {
            return Err(CodecError::Decode(
                "JPEG segment length is invalid".to_string(),
            ));
        }
        let is_sof = (0xc0..=0xcf).contains(&marker)
            && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if is_sof {
            if length < 3 {
                return Err(CodecError::Decode(
                    "JPEG frame header is too short".to_string(),
                ));
            }
            return Ok(bytes[offset + 2]);
        }
        if marker == 0xda {
            return Err(CodecError::Decode(
                "JPEG scan appeared before its frame header".to_string(),
            ));
        }
        offset += length;
    }
    Err(CodecError::Decode(
        "JPEG has no frame header".to_string(),
    ))
}

fn scale_lossless_sample(value: u16, precision: u8) -> u8 {
    let maximum = (1u32 << precision) - 1;
    // Lossless difference reconstruction is modulo 2^precision. The decoder
    // widens that arithmetic to 16 bits, so mask back to the sample precision
    // before scaling to 8 bits.
    let sample = u32::from(value) & maximum;
    ((sample * 255 + maximum / 2) / maximum) as u8
}

/// Probe JPEG metadata without decoding the pixel buffer.
pub(crate) fn probe_jpeg(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    validate_input_len(bytes.len())?;
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder
        .read_info()
        .map_err(|error| CodecError::Decode(format!("JPEG decode failed: {error}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| CodecError::Decode("JPEG has no image info".to_string()))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    validate_dimensions(width, height).map_err(map_dimension_limit_error)?;
    let mut media = crate::MediaInfo::empty(crate::ContainerFormat::Jpeg);
    media.width = Some(width);
    media.height = Some(height);
    media.frame_count = Some(1);
    media.has_video = true;
    media.video_codec = Some("jpeg".to_string());
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_JPEG_INPUT_BYTES, decode_jpeg, encode_jpeg, probe_jpeg, validate_dimensions,
        validate_input_len,
    };
    use crate::{CodecError, ContainerFormat, Frame};
    use jpeg_encoder::{ColorType, Encoder};

    fn gradient_frame(width: u32, height: u32) -> Frame {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let r = (x * 255 / width.max(1)) as u8;
                let g = (y * 255 / height.max(1)) as u8;
                let b = ((x + y) * 127 / (width + height).max(1)) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        Frame::new(width, height, rgba).unwrap()
    }

    #[test]
    fn jpeg_round_trips_gradient_within_tolerance() {
        let frame = gradient_frame(64, 48);
        let first = encode_jpeg(&frame, 85).unwrap();
        let second = encode_jpeg(&frame, 85).unwrap();
        assert_eq!(first, second, "JPEG encoding must be deterministic");
        assert!(first.starts_with(&[0xff, 0xd8, 0xff]));

        let decoded = decode_jpeg(&first).unwrap();
        assert_eq!(decoded.width(), 64);
        assert_eq!(decoded.height(), 48);
        assert_eq!(decoded.rgba().len(), frame.rgba().len());
        assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

        let mut total_error = 0u64;
        let mut source_energy = 0u64;
        for (source, target) in frame.rgba().chunks_exact(4).zip(decoded.rgba().chunks_exact(4)) {
            for channel in 0..3 {
                let difference = i32::from(source[channel]) - i32::from(target[channel]);
                total_error += difference.unsigned_abs() as u64;
                source_energy += u64::from(source[channel]) * u64::from(source[channel]);
            }
        }
        let mean_error = total_error as f64 / (64.0 * 48.0 * 3.0);
        assert!(source_energy > 0);
        assert!(mean_error < 18.0, "JPEG mean error too high: {mean_error}");
        let target_energy: u64 = decoded
            .rgba()
            .chunks_exact(4)
            .map(|pixel| {
                u64::from(pixel[0]) * u64::from(pixel[0])
                    + u64::from(pixel[1]) * u64::from(pixel[1])
                    + u64::from(pixel[2]) * u64::from(pixel[2])
            })
            .sum();
        assert!(target_energy > 0);
    }

    #[test]
    fn jpeg_rejects_invalid_quality_and_limits() {
        let frame = Frame::black(8, 8).unwrap();
        assert!(matches!(
            encode_jpeg(&frame, 0).unwrap_err(),
            CodecError::Encode(_)
        ));
        assert!(matches!(
            encode_jpeg(&frame, 101).unwrap_err(),
            CodecError::Encode(_)
        ));
        assert!(matches!(
            validate_dimensions(0, 8).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
        assert!(matches!(
            validate_dimensions(16_385, 1).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            validate_dimensions(8192, 8193).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            validate_input_len(MAX_JPEG_INPUT_BYTES + 1).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let wide = Frame::black(16_385, 1).unwrap();
        assert!(matches!(
            encode_jpeg(&wide, 80).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn jpeg_decodes_grayscale_luma_to_rgba() {
        let width = 16u16;
        let height = 8u16;
        let mut luma = Vec::new();
        for y in 0..height {
            for x in 0..width {
                luma.push(((u32::from(x) * 13 + u32::from(y) * 7) % 256) as u8);
            }
        }
        let mut jpeg = Vec::new();
        Encoder::new(&mut jpeg, 95)
            .encode(&luma, width, height, ColorType::Luma)
            .unwrap();
        let decoded = decode_jpeg(&jpeg).unwrap();
        assert_eq!(decoded.width(), u32::from(width));
        assert_eq!(decoded.height(), u32::from(height));
        for (source, pixel) in luma
            .iter()
            .zip(decoded.rgba().chunks_exact(4))
        {
            assert_eq!(pixel[3], 255);
            assert_eq!(pixel[0], pixel[1]);
            assert_eq!(pixel[1], pixel[2]);
            let difference = i32::from(*source) - i32::from(pixel[0]);
            assert!(difference.abs() <= 12, "grayscale sample drifted: {difference}");
        }
    }

    #[test]
    fn jpeg_rejects_malformed_and_oversized_dimensions() {
        assert!(matches!(
            decode_jpeg(&[]).unwrap_err(),
            CodecError::Decode(_)
        ));
        let frame = gradient_frame(16, 16);
        let bytes = encode_jpeg(&frame, 80).unwrap();
        assert!(matches!(
            decode_jpeg(&bytes[..bytes.len() / 2]).unwrap_err(),
            CodecError::Decode(_)
        ));
        // A valid JPEG whose width exceeds the native side limit is rejected
        // before decoding pixels.
        let width = 16_385u16;
        let luma = vec![0u8; usize::from(width)];
        let mut wide = Vec::new();
        Encoder::new(&mut wide, 80)
            .encode(&luma, width, 1, ColorType::Luma)
            .unwrap();
        assert!(matches!(
            decode_jpeg(&wide).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            probe_jpeg(&wide).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn jpeg_probe_reports_dimensions_and_codec() {
        let frame = gradient_frame(20, 12);
        let bytes = encode_jpeg(&frame, 70).unwrap();
        let info = probe_jpeg(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Jpeg);
        assert_eq!((info.width, info.height), (Some(20), Some(12)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("jpeg"));
    }
}
