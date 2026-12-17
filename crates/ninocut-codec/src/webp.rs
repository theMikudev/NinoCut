//! Lossless WebP still encoding/decoding on top of the pure-Rust `image-webp` crate.

use std::io::Cursor;

use crate::{CodecError, Frame};

const MAX_WEBP_DIMENSION: u32 = 16_384;
const MAX_WEBP_PIXELS: u64 = 16_777_216;
const MAX_WEBP_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_WEBP_INPUT_BYTES: usize = 256 * 1024 * 1024;

fn map_decode_error(error: image_webp::DecodingError) -> CodecError {
    CodecError::Decode(format!("WebP decode failed: {error}"))
}

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "WebP dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_WEBP_DIMENSION || height > MAX_WEBP_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "WebP dimensions exceed the {MAX_WEBP_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("WebP pixel count overflows".to_string()))?;
    if pixels > MAX_WEBP_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "WebP dimensions exceed the {MAX_WEBP_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("WebP output size overflows".to_string()))?;
    if output_bytes > MAX_WEBP_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "WebP RGBA output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(pixels)
}

/// Encode an RGBA8 frame as a lossless WebP still.
///
/// The encoder uses the fixed lossless VP8L path with no metadata overrides,
/// so output is deterministic and round-trips RGBA8 exactly.
pub fn encode_webp(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    validate_dimensions(frame.width(), frame.height())?;
    let mut output = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut output);
    let mut params = image_webp::EncoderParams::default();
    params.use_lossy = false;
    encoder.set_params(params);
    encoder
        .encode(
            frame.rgba(),
            frame.width(),
            frame.height(),
            image_webp::ColorType::Rgba8,
        )
        .map_err(|error| CodecError::Encode(format!("WebP encode failed: {error}")))?;
    if output.len() > MAX_WEBP_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(output)
}

/// Decode the first frame of a still or animated WebP into an RGBA8 frame.
///
/// Animated WebP inputs decode their first frame only. Opaque RGB output is
/// expanded to RGBA with alpha 255. Dimensions, output bytes and input bytes
/// are bounded; malformed input returns `CodecError::Decode`, while resource
/// bombs return `CodecError::Unsupported`.
pub fn decode_webp(bytes: &[u8]) -> Result<Frame, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("WebP input is empty".to_string()));
    }
    if bytes.len() > MAX_WEBP_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP input exceeds the {MAX_WEBP_INPUT_BYTES}-byte limit"
        )));
    }
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(map_decode_error)?;
    decoder.set_memory_limit(MAX_WEBP_OUTPUT_BYTES);
    let (width, height) = decoder.dimensions();
    let pixels = validate_dimensions(width, height).map_err(|error| match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    })?;
    let has_alpha = decoder.has_alpha();
    let channels: u64 = if has_alpha { 4 } else { 3 };
    let buffer_len = usize::try_from(
        pixels
            .checked_mul(channels)
            .ok_or_else(|| CodecError::Unsupported("WebP output buffer overflows".to_string()))?,
    )
    .map_err(|_| CodecError::Unsupported("WebP output exceeds addressable memory".to_string()))?;
    if decoder.output_buffer_size() != Some(buffer_len) {
        return Err(CodecError::Decode(
            "WebP output buffer size is inconsistent".to_string(),
        ));
    }
    let mut buffer = vec![0u8; buffer_len];
    decoder.read_image(&mut buffer).map_err(map_decode_error)?;
    if has_alpha {
        Frame::new(width, height, buffer).map_err(|error| CodecError::Decode(error.to_string()))
    } else {
        let pixel_count = usize::try_from(pixels)
            .map_err(|_| CodecError::Unsupported("WebP pixel count exceeds memory".to_string()))?;
        let mut rgba = Vec::with_capacity(pixel_count.saturating_mul(4));
        for rgb in buffer.chunks_exact(3) {
            rgba.push(rgb[0]);
            rgba.push(rgb[1]);
            rgba.push(rgb[2]);
            rgba.push(255);
        }
        Frame::new(width, height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
    }
}

/// Probe a still or animated WebP without decoding pixels.
pub(crate) fn probe_webp(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() > MAX_WEBP_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP input exceeds the {MAX_WEBP_INPUT_BYTES}-byte limit"
        )));
    }
    let decoder =
        image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(map_decode_error)?;
    let (width, height) = decoder.dimensions();
    validate_dimensions(width, height).map_err(|error| match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    })?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Webp);
    info.width = Some(width);
    info.height = Some(height);
    info.has_video = true;
    info.video_codec = Some("webp".to_string());
    if decoder.is_animated() {
        let frames = decoder.num_frames();
        if frames == 0 {
            return Err(CodecError::Decode(
                "animated WebP has no frames".to_string(),
            ));
        }
        info.frame_count = Some(u64::from(frames));
        let duration_ms = decoder.loop_duration();
        if duration_ms > 0 {
            info.duration_ms = Some(duration_ms);
            info.frame_rate = crate::media::reduce_rate(
                u128::from(frames) * 1_000,
                u128::from(duration_ms),
            );
        }
    } else {
        info.frame_count = Some(1);
    }
    Ok(info)
}
