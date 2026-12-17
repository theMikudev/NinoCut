//! Native VP8 IVF encoder/decoder adapter.
//!
//! Encoding uses `vp8-encoder` (pure safe Rust, single-threaded, no
//! randomness or look-ahead) and decoding uses `vp8-decoder` (pure Rust
//! RFC 6386 decoder, conformance-tested against the WebM VP8 test vectors).
//! The encoder is deterministic for identical input, parameters, and build.
//!
//! Colour policy: RGBA frames are converted to 8-bit 4:2:0 YUV using BT.709
//! limited range and converted back with the inverse matrix from `yuv.rs`.
//! Alpha is ignored (output video is opaque). Odd source dimensions are
//! edge-replicated to even, at-least-16 padded dimensions for 4:2:0 encoding;
//! the IVF header stores the visible width/height and decoding crops back to
//! those dimensions.
//!
//! Quality is a documented 1..=100 scale (0 and values above 100 are rejected
//! with `CodecError::Encode`). Since `vp8-encoder` exposes rate control
//! rather than a raw quantizer, quality maps monotonically to a target bits
//! per pixel per frame budget: approximately 0.02 bpp at quality 1 up to 0.40
//! bpp at quality 100. The frame-drop ceiling is disabled so every input frame
//! produces exactly one IVF packet. The exact rational frame rate is written
//! to the IVF header; rate control uses the nearest integer fps clamped to at
//! least 1.
//!
//! Bounds shared with the IVF module: at most 100000 frames, dimensions up to
//! 16384 pixels, at most 64 megapixels per frame, at most 512 MiB encoded,
//! and at most 1 GiB total decoded RGBA output. All malformed input returns
//! typed `CodecError` values.

use vp8_decoder::{DecodeError as Vp8DecodeError, Decoder as Vp8Decoder};
use vp8_encoder::{
    EncodeError as Vp8EncodeError, Encoder as Vp8Encoder, EncoderConfig as Vp8EncoderConfig,
    Picture as Vp8Picture,
};

use crate::ivf::{
    IVF_FOURCC_VP8, MAX_DECODED_BYTES, MAX_DIMENSION, MAX_ENCODED_BYTES, MAX_FRAMES, MAX_PIXELS,
    padded_dimensions, parse_ivf, rounded_frame_rate, validate_encode_request, write_ivf,
};
use crate::yuv::{rgba_to_yuv420, yuv420_to_rgba};
use crate::{CodecError, Frame};

const VP8_KEYFRAME_INTERVAL: u32 = 250;

fn map_encode_error(error: Vp8EncodeError) -> CodecError {
    CodecError::Encode(format!("VP8 encode failed: {error}"))
}

fn map_decode_error(error: Vp8DecodeError) -> CodecError {
    match error {
        Vp8DecodeError::Unsupported(message) => {
            CodecError::Unsupported(format!("VP8 decode failed: {message}"))
        }
        other => CodecError::Decode(format!("VP8 decode failed: {other}")),
    }
}

/// Encode RGBA frames as raw VP8 packets inside a standard IVF container.
///
/// `fps_numerator` / `fps_denominator` must be greater than zero and are
/// preserved exactly in the IVF header. `quality` is validated in 1..=100.
pub fn encode_vp8_ivf(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    let (width, height) = validate_encode_request(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        "VP8",
    )?;
    let (padded_width, padded_height) = padded_dimensions(width, height, "VP8")?;
    let pixels = (padded_width as u64)
        .checked_mul(padded_height as u64)
        .ok_or_else(|| CodecError::Unsupported("VP8 frame dimensions overflow".to_string()))?;
    let quality_u64 = u64::from(quality);
    // 0.020 bpp at quality 1 up to 0.400 bpp at quality 100 (in milli-bpp).
    let bits_per_pixel_milli = 20 + (quality_u64 * quality_u64 * 380) / 10_000;
    let bitrate_numerator = u128::from(pixels)
        .checked_mul(u128::from(fps_numerator))
        .and_then(|value| value.checked_mul(u128::from(bits_per_pixel_milli)))
        .ok_or_else(|| CodecError::Unsupported("VP8 bitrate computation overflows".to_string()))?;
    let bitrate_denominator = u128::from(fps_denominator)
        .checked_mul(1000)
        .ok_or_else(|| CodecError::Unsupported("VP8 bitrate computation overflows".to_string()))?;
    let raw_bitrate = bitrate_numerator / bitrate_denominator;
    let clamped_bitrate = raw_bitrate.clamp(1, u128::from(u32::MAX / 2));
    let bitrate_bps = clamped_bitrate as u32;
    let encoder_width = u32::try_from(padded_width)
        .map_err(|_| CodecError::Unsupported("VP8 width overflows".to_string()))?;
    let encoder_height = u32::try_from(padded_height)
        .map_err(|_| CodecError::Unsupported("VP8 height overflows".to_string()))?;
    let encoder_fps = rounded_frame_rate(fps_numerator, fps_denominator);
    let mut config = Vp8EncoderConfig::new(encoder_width, encoder_height, encoder_fps, bitrate_bps);
    // Disable the frame-drop ceiling: rate control still targets the quality
    // bitrate, but every input frame yields exactly one IVF packet.
    config.max_bitrate_bps = u32::MAX;
    config.keyframe_interval = Some(VP8_KEYFRAME_INTERVAL);
    let mut encoder = Vp8Encoder::new(config).map_err(map_encode_error)?;
    let mut packets: Vec<Vec<u8>> = Vec::with_capacity(frames.len());
    let mut total_payload_bytes = 0u64;
    for (index, frame) in frames.iter().enumerate() {
        let ([y, u, v], _strides) = rgba_to_yuv420(frame, padded_width, padded_height, "VP8")?;
        let mut i420 = Vec::with_capacity(y.len() + u.len() + v.len());
        i420.extend_from_slice(&y);
        i420.extend_from_slice(&u);
        i420.extend_from_slice(&v);
        let picture = Vp8Picture::from_i420(&i420, encoder_width, encoder_height).ok_or_else(|| {
            CodecError::Encode(format!(
                "VP8 frame {index} could not be converted to I420"
            ))
        })?;
        let encoded = encoder
            .encode(&picture, false)
            .map_err(map_encode_error)?
            .ok_or_else(|| {
                CodecError::Encode(format!(
                    "VP8 encoder dropped frame {index} due to rate control"
                ))
            })?;
        if encoded.data.is_empty() {
            return Err(CodecError::Encode(format!(
                "VP8 encoder emitted an empty packet for frame {index}"
            )));
        }
        total_payload_bytes = total_payload_bytes
            .checked_add(encoded.data.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("encoded VP8 size overflows".to_string()))?;
        if total_payload_bytes > MAX_ENCODED_BYTES {
            return Err(CodecError::Unsupported(
                "encoded VP8 stream exceeds the native 512 MiB size budget".to_string(),
            ));
        }
        packets.push(encoded.data);
    }
    let packet_refs: Vec<&[u8]> = packets.iter().map(Vec::as_slice).collect();
    write_ivf(
        IVF_FOURCC_VP8,
        width,
        height,
        fps_numerator,
        fps_denominator,
        &packet_refs,
    )
}

/// Decode a VP8 IVF stream to RGBA frames at the IVF header's visible size.
pub fn decode_vp8_ivf(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let file = parse_ivf(bytes, IVF_FOURCC_VP8)?;
    if file.frames.is_empty() {
        return Err(CodecError::Decode(
            "VP8 IVF stream contains no frames".to_string(),
        ));
    }
    let width = file.header.width;
    let height = file.header.height;
    let mut decoder = Vp8Decoder::new();
    decoder.set_max_pixels(MAX_PIXELS);
    let mut frames = Vec::new();
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut total_output_bytes = 0u64;
    for (index, packet) in file.frames.iter().enumerate() {
        let Some(picture) = decoder.decode(packet.data).map_err(map_decode_error)? else {
            continue;
        };
        if picture.width == 0 || picture.height == 0 {
            return Err(CodecError::Decode(format!(
                "VP8 frame {index} is empty"
            )));
        }
        if picture.width > MAX_DIMENSION || picture.height > MAX_DIMENSION {
            return Err(CodecError::Unsupported(format!(
                "VP8 decoded dimensions exceed the {MAX_DIMENSION} pixel limit"
            )));
        }
        let coded_pixels = u64::from(picture.width)
            .checked_mul(u64::from(picture.height))
            .ok_or_else(|| CodecError::Unsupported("VP8 frame dimensions overflow".to_string()))?;
        if coded_pixels > MAX_PIXELS {
            return Err(CodecError::Unsupported(format!(
                "VP8 frame exceeds the {MAX_PIXELS} pixel budget"
            )));
        }
        if picture.width < width || picture.height < height {
            return Err(CodecError::Decode(format!(
                "VP8 frame {index} is {}x{}, smaller than declared {width}x{height}",
                picture.width, picture.height
            )));
        }
        let dims = (picture.width, picture.height);
        match expected_dims {
            Some(expected) if expected != dims => {
                return Err(CodecError::Decode(
                    "VP8 frame dimensions changed mid-stream".to_string(),
                ));
            }
            None => expected_dims = Some(dims),
            _ => {}
        }
        if frames.len() >= MAX_FRAMES {
            return Err(CodecError::Unsupported(
                "VP8 stream decoded more than 100000 frames".to_string(),
            ));
        }
        let frame_bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| CodecError::Unsupported("VP8 frame dimensions overflow".to_string()))?;
        total_output_bytes = total_output_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| CodecError::Unsupported("decoded VP8 size overflows".to_string()))?;
        if total_output_bytes > MAX_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded VP8 video exceeds the native 1 GiB size budget".to_string(),
            ));
        }
        let frame = yuv420_to_rgba(
            [picture.y, picture.u, picture.v],
            [picture.y_stride, picture.uv_stride, picture.uv_stride],
            picture.width as usize,
            picture.height as usize,
            width,
            height,
            "VP8",
        )?;
        frames.push(frame);
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "VP8 stream contains no displayable frames".to_string(),
        ));
    }
    Ok(frames)
}
