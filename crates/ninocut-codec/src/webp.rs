//! WebP still lossless/lossy and animated encoding/decoding.
//!
//! Existing lossless still encoding and first-frame decoding stay on the
//! pure-Rust `image-webp` crate for compatibility. Lossy still encoding and
//! all-frame/animated WebP decode use pure-Rust `webp-rust`; animated WebP
//! containers are assembled locally around `webp-rust` frame payloads.

use std::io::Cursor;

use crate::{CodecError, Frame};

const MAX_WEBP_DIMENSION: u32 = 16_384;
const MAX_WEBP_PIXELS: u64 = 16_777_216;
const MAX_WEBP_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_WEBP_INPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_WEBP_ANIMATION_FRAMES: usize = 4096;
const MAX_WEBP_FRAME_MS: u32 = 0x00ff_ffff;

/// Decoded WebP animation including per-frame display delays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebpAnimation {
    /// Canvas width in pixels.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
    /// Container loop count. `0` means loop forever.
    pub loop_count: u16,
    /// Composited RGBA8 frames in display order.
    pub frames: Vec<Frame>,
    /// Display duration of each frame in milliseconds.
    pub delays_ms: Vec<u32>,
}

fn map_decode_error(error: image_webp::DecodingError) -> CodecError {
    CodecError::Decode(format!("WebP decode failed: {error}"))
}

fn map_webp_decode_error(error: webp_rust::DecoderError) -> CodecError {
    match error {
        webp_rust::DecoderError::Unsupported(message) => {
            CodecError::Unsupported(format!("WebP feature is not supported: {message}"))
        }
        webp_rust::DecoderError::Bitstream(message) if message.contains("too large") => {
            CodecError::Unsupported(format!("WebP decode resource limit: {message}"))
        }
        other => CodecError::Decode(format!("WebP decode failed: {other}")),
    }
}

fn map_webp_encode_error(error: webp_rust::EncoderError) -> CodecError {
    CodecError::Encode(format!("WebP encode failed: {error}"))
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

fn validate_decode_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    validate_dimensions(width, height).map_err(|error| match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    })
}

fn validate_quality(quality: u8) -> Result<(), CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "WebP quality must be between 1 and 100".to_string(),
        ));
    }
    Ok(())
}

fn validate_input_len(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("WebP input is empty".to_string()));
    }
    if bytes.len() > MAX_WEBP_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP input exceeds the {MAX_WEBP_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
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

/// Encode an RGBA8 frame as a lossy WebP still.
///
/// `quality` must be in `1..=100`. Dimensions, output bytes and input bytes are
/// bounded, the alpha plane is encoded losslessly, and the deterministic
/// pure-Rust encoder is used without metadata overrides.
pub fn encode_webp_lossy(frame: &Frame, quality: u8) -> Result<Vec<u8>, CodecError> {
    validate_quality(quality)?;
    validate_dimensions(frame.width(), frame.height())?;
    let width = usize::try_from(frame.width())
        .map_err(|_| CodecError::Unsupported("WebP width exceeds memory".to_string()))?;
    let height = usize::try_from(frame.height())
        .map_err(|_| CodecError::Unsupported("WebP height exceeds memory".to_string()))?;
    let image = webp_rust::ImageBuffer {
        width,
        height,
        rgba: frame.rgba().to_vec(),
    };
    let mut config = webp_rust::LossyEncodingConfig::default();
    config.quality = f32::from(quality);
    config.exact = true;
    let output = webp_rust::encode_lossy_with_config(&image, &config, None)
        .map_err(map_webp_encode_error)?;
    if output.len() > MAX_WEBP_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(output)
}

fn encode_lossless_payload(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = usize::try_from(frame.width())
        .map_err(|_| CodecError::Unsupported("WebP width exceeds memory".to_string()))?;
    let height = usize::try_from(frame.height())
        .map_err(|_| CodecError::Unsupported("WebP height exceeds memory".to_string()))?;
    let config = webp_rust::LosslessEncodingConfig::default();
    webp_rust::encoder::encode_lossless_rgba_to_vp8l_with_config(
        width,
        height,
        frame.rgba(),
        &config,
    )
    .map_err(map_webp_encode_error)
}

fn extract_still_chunks(
    bytes: &[u8],
) -> Result<(Option<Vec<u8>>, [u8; 4], Vec<u8>), CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(CodecError::Encode(
            "WebP encoder returned an invalid container".to_string(),
        ));
    }
    let mut offset = 12usize;
    let mut alpha = None;
    let mut image = None;
    while offset + 8 <= bytes.len() {
        let tag = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start.checked_add(size).ok_or_else(|| {
            CodecError::Encode("WebP encoder chunk size overflows".to_string())
        })?;
        if data_end > bytes.len() {
            return Err(CodecError::Encode(
                "WebP encoder returned a truncated chunk".to_string(),
            ));
        }
        let payload = &bytes[data_start..data_end];
        if tag == b"ALPH" {
            alpha = Some(payload.to_vec());
        } else if tag == b"VP8 " {
            image = Some((*b"VP8 ", payload.to_vec()));
        } else if tag == b"VP8L" {
            image = Some((*b"VP8L", payload.to_vec()));
        }
        let padded = size + (size & 1);
        offset = data_start.checked_add(padded).ok_or_else(|| {
            CodecError::Encode("WebP encoder chunk size overflows".to_string())
        })?;
    }
    let (fourcc, payload) = image.ok_or_else(|| {
        CodecError::Encode("WebP encoder did not produce an image chunk".to_string())
    })?;
    Ok((alpha, fourcc, payload))
}

fn encode_lossy_frame_parts(
    frame: &Frame,
    quality: u8,
) -> Result<(Option<Vec<u8>>, [u8; 4], Vec<u8>), CodecError> {
    let width = usize::try_from(frame.width())
        .map_err(|_| CodecError::Unsupported("WebP width exceeds memory".to_string()))?;
    let height = usize::try_from(frame.height())
        .map_err(|_| CodecError::Unsupported("WebP height exceeds memory".to_string()))?;
    let image = webp_rust::ImageBuffer {
        width,
        height,
        rgba: frame.rgba().to_vec(),
    };
    let mut config = webp_rust::LossyEncodingConfig::default();
    config.quality = f32::from(quality);
    config.exact = true;
    let bytes = webp_rust::encode_lossy_with_config(&image, &config, None)
        .map_err(map_webp_encode_error)?;
    extract_still_chunks(&bytes)
}

fn le24(value: u32) -> Result<[u8; 3], CodecError> {
    if value > MAX_WEBP_FRAME_MS {
        return Err(CodecError::Unsupported(
            "WebP 24-bit value exceeds its limit".to_string(),
        ));
    }
    Ok([
        (value & 0xff) as u8,
        ((value >> 8) & 0xff) as u8,
        ((value >> 16) & 0xff) as u8,
    ])
}

fn append_webp_chunk(
    output: &mut Vec<u8>,
    fourcc: &[u8; 4],
    payload: &[u8],
) -> Result<(), CodecError> {
    let size = u32::try_from(payload.len()).map_err(|_| {
        CodecError::Unsupported("WebP chunk exceeds the 32-bit size limit".to_string())
    })?;
    let padded = payload.len() + (payload.len() & 1);
    let needed = padded
        .checked_add(8)
        .ok_or_else(|| CodecError::Unsupported("WebP output size overflows".to_string()))?;
    let new_len = output
        .len()
        .checked_add(needed)
        .ok_or_else(|| CodecError::Unsupported("WebP output size overflows".to_string()))?;
    if new_len > MAX_WEBP_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    output.extend_from_slice(fourcc);
    output.extend_from_slice(&size.to_le_bytes());
    output.extend_from_slice(payload);
    if payload.len() & 1 == 1 {
        output.push(0);
    }
    Ok(())
}

fn animation_frame_delays_ms(
    frame_count: usize,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Result<Vec<u32>, CodecError> {
    let mut delays = Vec::with_capacity(frame_count);
    let numerator = u128::from(fps_numerator);
    let denominator = u128::from(fps_denominator);
    let mut previous_ms = 0u128;
    for index in 0..frame_count {
        let frame_index = index as u128 + 1;
        let next_ms = frame_index
            .checked_mul(1_000)
            .and_then(|value| value.checked_mul(denominator))
            .ok_or_else(|| CodecError::Unsupported("WebP duration overflows".to_string()))?
            / numerator;
        let delay = next_ms
            .checked_sub(previous_ms)
            .ok_or_else(|| CodecError::Unsupported("WebP duration overflows".to_string()))?;
        if delay == 0 {
            return Err(CodecError::InvalidFrame(
                "WebP animation frame rate yields a zero-millisecond frame duration".to_string(),
            ));
        }
        if delay > u128::from(MAX_WEBP_FRAME_MS) {
            return Err(CodecError::Unsupported(
                "WebP animation frame duration exceeds the 24-bit millisecond limit".to_string(),
            ));
        }
        delays.push(delay as u32);
        previous_ms = next_ms;
    }
    Ok(delays)
}

/// Encode RGBA8 frames as an animated WebP.
///
/// All frames must share nonzero dimensions within the still WebP bounds and
/// there may be at most 4096 frames. Frame delays are derived exactly from the
/// rational `fps_numerator / fps_denominator` rate and rounded to millisecond
/// boundaries without accumulated error; every frame must be at least 1 ms.
/// `quality` must be in `1..=100` (ignored for lossless frames). `loop_forever`
/// maps to loop count 0, and a single pass maps to loop count 1. Frames are
/// encoded full-canvas without blending/disposal so composited RGBA output
/// preserves each frame's own alpha channel. Output is deterministic.
pub fn encode_webp_animation(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    loop_forever: bool,
    quality: u8,
    lossless: bool,
) -> Result<Vec<u8>, CodecError> {
    validate_quality(quality)?;
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "WebP animation encoding requires at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "WebP animation frame rate must be positive".to_string(),
        ));
    }
    if frames.len() > MAX_WEBP_ANIMATION_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "WebP animation frame count exceeds the {MAX_WEBP_ANIMATION_FRAMES}-frame limit"
        )));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    let pixels = validate_dimensions(width, height)?;
    for frame in frames {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(
                "WebP animation frames must share identical dimensions".to_string(),
            ));
        }
    }
    let total_rgba = (frames.len() as u128)
        .checked_mul(u128::from(pixels))
        .and_then(|value| value.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("WebP animation size overflows".to_string()))?;
    if total_rgba > MAX_WEBP_OUTPUT_BYTES as u128 {
        return Err(CodecError::Unsupported(format!(
            "WebP animation RGBA output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    let delays = animation_frame_delays_ms(
        frames.len(),
        fps_numerator,
        fps_denominator,
    )?;
    let any_alpha = frames
        .iter()
        .any(|frame| frame.rgba().chunks_exact(4).any(|pixel| pixel[3] != 255));

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    let flags = 0x02u32 | if any_alpha { 0x10 } else { 0 };
    let mut vp8x_payload = [0u8; 10];
    vp8x_payload[0..4].copy_from_slice(&flags.to_le_bytes());
    vp8x_payload[4..7].copy_from_slice(&le24(width - 1)?);
    vp8x_payload[7..10].copy_from_slice(&le24(height - 1)?);
    append_webp_chunk(&mut body, b"VP8X", &vp8x_payload)?;

    let loop_count: u16 = if loop_forever { 0 } else { 1 };
    let mut anim_payload = [0u8; 6];
    anim_payload[4..6].copy_from_slice(&loop_count.to_le_bytes());
    append_webp_chunk(&mut body, b"ANIM", &anim_payload)?;

    let width_minus_one = le24(width - 1)?;
    let height_minus_one = le24(height - 1)?;
    for (frame, delay) in frames.iter().zip(delays) {
        let (alpha, fourcc, payload) = if lossless {
            (None, *b"VP8L", encode_lossless_payload(frame)?)
        } else {
            encode_lossy_frame_parts(frame, quality)?
        };
        let mut anmf = Vec::new();
        anmf.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        anmf.extend_from_slice(&width_minus_one);
        anmf.extend_from_slice(&height_minus_one);
        anmf.extend_from_slice(&le24(delay)?);
        // Bit 1 set: do not blend. Bit 0 clear: do not dispose to background.
        anmf.push(0x02);
        if let Some(alpha) = alpha {
            append_webp_chunk(&mut anmf, b"ALPH", &alpha)?;
        }
        append_webp_chunk(&mut anmf, &fourcc, &payload)?;
        append_webp_chunk(&mut body, b"ANMF", &anmf)?;
    }

    let riff_size = u32::try_from(body.len())
        .map_err(|_| CodecError::Unsupported("WebP output exceeds 32-bit RIFF size".to_string()))?;
    let mut output = Vec::with_capacity(
        body.len()
            .checked_add(8)
            .ok_or_else(|| CodecError::Unsupported("WebP output size overflows".to_string()))?,
    );
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&riff_size.to_le_bytes());
    output.extend_from_slice(&body);
    if output.len() > MAX_WEBP_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebP output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(output)
}

/// Decode the first frame of a still or animated WebP into an RGBA8 frame.
///
/// Animated WebP inputs decode their first frame only in this legacy helper;
/// use [`decode_webp_frames`] or [`decode_webp_animation`] for all frames.
/// Opaque RGB output is expanded to RGBA with alpha 255. Dimensions, output
/// bytes and input bytes are bounded; malformed input returns
/// `CodecError::Decode`, while resource bombs return `CodecError::Unsupported`.
pub fn decode_webp(bytes: &[u8]) -> Result<Frame, CodecError> {
    validate_input_len(bytes)?;
    let mut decoder =
        image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(map_decode_error)?;
    decoder.set_memory_limit(MAX_WEBP_OUTPUT_BYTES);
    let (width, height) = decoder.dimensions();
    let pixels = validate_decode_dimensions(width, height)?;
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

/// Decode an animated or still WebP into composited RGBA8 frames with timing.
///
/// Animated WebP returns every composited frame in display order plus the
/// per-frame millisecond delays and container loop count. A still WebP returns
/// one frame with a zero delay and loop count 0. Input, dimensions, frame
/// count (4096), and total RGBA output (256 MiB) are bounded; malformed input
/// returns `CodecError::Decode`, while resource bombs return
/// `CodecError::Unsupported`.
pub fn decode_webp_animation(bytes: &[u8]) -> Result<WebpAnimation, CodecError> {
    validate_input_len(bytes)?;
    let features =
        webp_rust::decoder::get_features(bytes).map_err(map_webp_decode_error)?;
    let width = u32::try_from(features.width)
        .map_err(|_| CodecError::Decode("WebP width exceeds u32".to_string()))?;
    let height = u32::try_from(features.height)
        .map_err(|_| CodecError::Decode("WebP height exceeds u32".to_string()))?;
    let pixels = validate_decode_dimensions(width, height)?;

    if features.has_animation {
        let parsed = webp_rust::decoder::parse_animation_webp(bytes)
            .map_err(map_webp_decode_error)?;
        let frame_count = parsed.frames.len();
        if frame_count == 0 {
            return Err(CodecError::Decode(
                "animated WebP has no frames".to_string(),
            ));
        }
        if frame_count > MAX_WEBP_ANIMATION_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "WebP animation frame count exceeds the {MAX_WEBP_ANIMATION_FRAMES}-frame limit"
            )));
        }
        let total_bytes = (frame_count as u128)
            .checked_mul(u128::from(pixels))
            .and_then(|value| value.checked_mul(4))
            .ok_or_else(|| {
                CodecError::Unsupported("WebP animation output size overflows".to_string())
            })?;
        if total_bytes > MAX_WEBP_OUTPUT_BYTES as u128 {
            return Err(CodecError::Unsupported(format!(
                "WebP animation RGBA output exceeds the {MAX_WEBP_OUTPUT_BYTES}-byte limit"
            )));
        }
        let animation =
            webp_rust::decoder::decode_animation_webp(bytes).map_err(map_webp_decode_error)?;
        if animation.width != features.width || animation.height != features.height {
            return Err(CodecError::Decode(
                "WebP animation dimensions are inconsistent".to_string(),
            ));
        }
        if animation.frames.len() != frame_count {
            return Err(CodecError::Decode(
                "WebP animation frame count is inconsistent".to_string(),
            ));
        }
        let mut frames = Vec::with_capacity(frame_count);
        let mut delays_ms = Vec::with_capacity(frame_count);
        for decoded in animation.frames {
            let delay = u32::try_from(decoded.duration).map_err(|_| {
                CodecError::Decode("WebP frame delay exceeds u32".to_string())
            })?;
            if delay > MAX_WEBP_FRAME_MS {
                return Err(CodecError::Decode(
                    "WebP frame delay exceeds the 24-bit millisecond limit".to_string(),
                ));
            }
            let frame = Frame::new(width, height, decoded.rgba)
                .map_err(|error| CodecError::Decode(error.to_string()))?;
            frames.push(frame);
            delays_ms.push(delay);
        }
        Ok(WebpAnimation {
            width,
            height,
            loop_count: animation.loop_count,
            frames,
            delays_ms,
        })
    } else {
        let image = webp_rust::decode(bytes).map_err(map_webp_decode_error)?;
        if image.width != features.width || image.height != features.height {
            return Err(CodecError::Decode(
                "WebP still dimensions are inconsistent".to_string(),
            ));
        }
        let frame = Frame::new(width, height, image.rgba)
            .map_err(|error| CodecError::Decode(error.to_string()))?;
        Ok(WebpAnimation {
            width,
            height,
            loop_count: 0,
            frames: vec![frame],
            delays_ms: vec![0],
        })
    }
}

/// Decode all frames of an animated or still WebP into composited RGBA8 frames.
///
/// This is the timing-free view over [`decode_webp_animation`]; animated WebP
/// files are never truncated to their first frame.
pub fn decode_webp_frames(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    decode_webp_animation(bytes).map(|animation| animation.frames)
}

/// Alias for [`decode_webp_animation`] that makes the timing fields explicit.
pub fn decode_webp_animation_with_timing(
    bytes: &[u8],
) -> Result<WebpAnimation, CodecError> {
    decode_webp_animation(bytes)
}

/// Probe a still or animated WebP without decoding pixels.
pub(crate) fn probe_webp(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    validate_input_len(bytes)?;
    let features =
        webp_rust::decoder::get_features(bytes).map_err(map_webp_decode_error)?;
    let width = u32::try_from(features.width)
        .map_err(|_| CodecError::Decode("WebP width exceeds u32".to_string()))?;
    let height = u32::try_from(features.height)
        .map_err(|_| CodecError::Decode("WebP height exceeds u32".to_string()))?;
    validate_decode_dimensions(width, height)?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Webp);
    info.width = Some(width);
    info.height = Some(height);
    info.has_video = true;
    info.video_codec = Some("webp".to_string());
    if features.has_animation {
        let parsed = webp_rust::decoder::parse_animation_webp(bytes)
            .map_err(map_webp_decode_error)?;
        let frames = parsed.frames.len();
        if frames == 0 {
            return Err(CodecError::Decode(
                "animated WebP has no frames".to_string(),
            ));
        }
        info.frame_count = Some(frames as u64);
        let mut duration_ms = 0u64;
        for frame in &parsed.frames {
            duration_ms = duration_ms
                .checked_add(frame.duration as u64)
                .ok_or_else(|| CodecError::Unsupported("WebP duration overflows".to_string()))?;
        }
        if duration_ms > 0 {
            info.duration_ms = Some(duration_ms);
            info.frame_rate = crate::media::reduce_rate(
                u128::from(frames as u64) * 1_000,
                u128::from(duration_ms),
            );
        }
    } else {
        info.frame_count = Some(1);
    }
    Ok(info)
}
