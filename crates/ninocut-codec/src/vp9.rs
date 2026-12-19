//! Native VP9 adapter (pure Rust via `rusty_vp9`).
//!
//! Colour policy: RGBA frames are converted to 8-bit 4:2:0 YUV using BT.709
//! limited range and converted back with the inverse matrix. Alpha is ignored
//! (output video is opaque). Odd source dimensions are padded by edge
//! replication to even dimensions for 4:2:0 and cropped back on decode.
//!
//! `rusty_vp9` is built with `default-features = false`: the `env-tuning` and
//! `prometheus-telemetry` features stay off, so environment switches cannot
//! alter encoded output or emit telemetry.

use rusty_vp9::{Error as Vp9Error, Vp9Decoder, Vp9Encoder, Vp9EncoderConfig};

use crate::yuv::{rgba_to_yuv420, yuv420_to_rgba};
use crate::{CodecError, Frame};

pub(crate) const MAX_VP9_FRAMES: usize = 100_000;
const MAX_VP9_DIMENSION: usize = 16_384;
const MAX_VP9_ENCODED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_VP9_DECODED_BYTES: u64 = crate::MAX_NATIVE_DECODED_BYTES;
const VP9_KEYFRAME_INTERVAL: u32 = 250;
const VP9_SPEED: u32 = 4;

/// Encoded VP9 packets and stream metadata for WebM muxing.
#[derive(Debug)]
pub(crate) struct Vp9Encoded {
    /// Raw VP9 packets in display order.
    pub packets: Vec<Vec<u8>>,
    /// Whether each packet starts a key frame.
    pub keyframes: Vec<bool>,
    /// Visible source width in pixels.
    pub width: u32,
    /// Visible source height in pixels.
    pub height: u32,
}

fn encode_error(error: Vp9Error) -> CodecError {
    CodecError::Encode(format!("VP9 encode failed: {error}"))
}

fn decode_error(error: Vp9Error) -> CodecError {
    match &error {
        Vp9Error::Unsupported(message) => {
            CodecError::Unsupported(format!("VP9 decode failed: {message}"))
        }
        _ => CodecError::Decode(format!("VP9 decode failed: {error}")),
    }
}

fn drain_packets(
    encoder: &mut Vp9Encoder,
    allow_again: bool,
    packets: &mut Vec<Vec<u8>>,
    keyframes: &mut Vec<bool>,
    total_bytes: &mut u64,
) -> Result<(), CodecError> {
    loop {
        match encoder.next_packet() {
            Ok(packet) => {
                if packet.data.is_empty() {
                    return Err(CodecError::Encode(
                        "VP9 encoder emitted an empty packet".to_string(),
                    ));
                }
                if packets.len() >= MAX_VP9_FRAMES {
                    return Err(CodecError::Unsupported(
                        "VP9 encoder emitted more than 100000 packets".to_string(),
                    ));
                }
                let bytes = packet.data.len() as u64;
                *total_bytes = total_bytes
                    .checked_add(bytes)
                    .ok_or_else(|| CodecError::Unsupported("encoded VP9 size overflows".to_string()))?;
                if *total_bytes > MAX_VP9_ENCODED_BYTES {
                    return Err(CodecError::Unsupported(
                        "encoded VP9 stream exceeds the native size budget".to_string(),
                    ));
                }
                keyframes.push(packet.keyframe);
                packets.push(packet.data);
            }
            Err(Vp9Error::Again) => {
                if allow_again {
                    break;
                }
                return Err(CodecError::Encode(
                    "VP9 encoder requested more input while flushing".to_string(),
                ));
            }
            Err(Vp9Error::Eof) => break,
            Err(error) => return Err(encode_error(error)),
        }
    }
    Ok(())
}

/// Encode frames with `rusty_vp9` and return raw VP9 packets plus metadata.
pub(crate) fn encode_vp9(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vp9Encoded, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a VP9 WebM needs at least one frame".to_string(),
        ));
    }
    if frames.len() > MAX_VP9_FRAMES {
        return Err(CodecError::Unsupported(
            "VP9 video has more than 100000 frames".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "VP9 frame rate must be greater than zero".to_string(),
        ));
    }
    if quality > 100 {
        return Err(CodecError::Encode(
            "VP9 quality must be between 0 and 100".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame("VP9 frame is empty".to_string()));
    }
    let padded_width = (width as usize)
        .checked_add(width as usize & 1)
        .ok_or_else(|| CodecError::Unsupported("VP9 width overflows".to_string()))?;
    let padded_height = (height as usize)
        .checked_add(height as usize & 1)
        .ok_or_else(|| CodecError::Unsupported("VP9 height overflows".to_string()))?;
    if padded_width > MAX_VP9_DIMENSION || padded_height > MAX_VP9_DIMENSION {
        return Err(CodecError::Unsupported(
            "VP9 dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "VP9 frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    // Map 0..=100 quality onto the VP9 qindex range, keeping it away from the
    // lossless qindex 0 so encoding stays deterministic and well-formed.
    let qindex = 255u32 - (u32::from(quality) * 251 / 100);
    let config = Vp9EncoderConfig {
        qindex: Some(qindex),
        fps: Some(f64::from(fps_numerator) / f64::from(fps_denominator)),
        lag: Some(0),
        speed: Some(VP9_SPEED),
        keyframe_interval: Some(VP9_KEYFRAME_INTERVAL),
        two_pass: false,
        chain: Some(false),
        ..Vp9EncoderConfig::default()
    };
    let mut encoder = Vp9Encoder::default();
    encoder.configure(&config).map_err(encode_error)?;
    let mut packets = Vec::with_capacity(frames.len());
    let mut keyframes = Vec::with_capacity(frames.len());
    let mut total_bytes = 0u64;
    for frame in frames {
        let ([y, u, v], [y_stride, u_stride, v_stride]) =
            rgba_to_yuv420(frame, padded_width, padded_height, "VP9")?;
        encoder
            .push_frame(
                [y.as_slice(), u.as_slice(), v.as_slice()],
                [y_stride, u_stride, v_stride],
                padded_width as u32,
                padded_height as u32,
            )
            .map_err(encode_error)?;
        drain_packets(
            &mut encoder,
            true,
            &mut packets,
            &mut keyframes,
            &mut total_bytes,
        )?;
    }
    encoder.flush();
    drain_packets(
        &mut encoder,
        false,
        &mut packets,
        &mut keyframes,
        &mut total_bytes,
    )?;
    if packets.len() != frames.len() {
        return Err(CodecError::Encode(format!(
            "VP9 encoder produced {} packet(s) for {} frame(s)",
            packets.len(),
            frames.len()
        )));
    }
    if !keyframes.iter().any(|keyframe| *keyframe) {
        return Err(CodecError::Encode(
            "VP9 encoder emitted no keyframe".to_string(),
        ));
    }
    Ok(Vp9Encoded {
        packets,
        keyframes,
        width,
        height,
    })
}

fn convert_decoded_frame(
    decoded: &rusty_vp9::DecodedFrame,
    visible_width: u32,
    visible_height: u32,
    expected_dims: &mut Option<(u32, u32)>,
    total_output_bytes: &mut u64,
) -> Result<Frame, CodecError> {
    if decoded.bit_depth != 8 {
        return Err(CodecError::Unsupported(format!(
            "VP9 bit depth {} is not supported (only 8-bit)",
            decoded.bit_depth
        )));
    }
    if decoded.subsampling_x != 1 || decoded.subsampling_y != 1 {
        return Err(CodecError::Unsupported(format!(
            "VP9 chroma subsampling {}/{} is not supported (only 4:2:0)",
            decoded.subsampling_x, decoded.subsampling_y
        )));
    }
    if decoded.width == 0 || decoded.height == 0 {
        return Err(CodecError::Decode(
            "VP9 decoder returned an empty frame".to_string(),
        ));
    }
    let dims = (decoded.width, decoded.height);
    match *expected_dims {
        Some(expected) if expected != dims => {
            return Err(CodecError::Decode(
                "VP9 frame dimensions changed mid-stream".to_string(),
            ));
        }
        None => {
            if decoded.width < visible_width || decoded.height < visible_height {
                return Err(CodecError::Decode(format!(
                    "VP9 frame is {}x{}, smaller than declared {visible_width}x{visible_height}",
                    decoded.width, decoded.height
                )));
            }
            if decoded.width as usize > MAX_VP9_DIMENSION
                || decoded.height as usize > MAX_VP9_DIMENSION
            {
                return Err(CodecError::Unsupported(
                    "VP9 decoded dimensions exceed the 16384 pixel limit".to_string(),
                ));
            }
            *expected_dims = Some(dims);
        }
        _ => {}
    }
    if decoded.planes.len() != 3 || decoded.strides.len() != 3 {
        return Err(CodecError::Decode(
            "VP9 decoder returned an invalid plane layout".to_string(),
        ));
    }
    let frame_bytes = u64::from(decoded.width)
        .checked_mul(u64::from(decoded.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("VP9 frame dimensions overflow".to_string()))?;
    *total_output_bytes = total_output_bytes
        .checked_add(frame_bytes)
        .ok_or_else(|| CodecError::Unsupported("decoded VP9 size overflows".to_string()))?;
    if *total_output_bytes > MAX_VP9_DECODED_BYTES {
        return Err(CodecError::Unsupported(
            "decoded VP9 video exceeds the native size budget".to_string(),
        ));
    }
    yuv420_to_rgba(
        [
            decoded.planes[0].as_slice(),
            decoded.planes[1].as_slice(),
            decoded.planes[2].as_slice(),
        ],
        [decoded.strides[0], decoded.strides[1], decoded.strides[2]],
        decoded.width as usize,
        decoded.height as usize,
        visible_width,
        visible_height,
        "VP9",
    )
}

/// Decode raw VP9 packets to RGBA frames at the visible display dimensions.
///
/// `pts` must contain one timestamp per packet and is passed through to the
/// decoder. Only 8-bit 4:2:0 streams are accepted.
pub(crate) fn decode_vp9(
    packets: &[&[u8]],
    pts: &[i64],
    width: u32,
    height: u32,
) -> Result<Vec<Frame>, CodecError> {
    if packets.is_empty() {
        return Err(CodecError::Decode(
            "VP9 stream contains no packets".to_string(),
        ));
    }
    if packets.len() > MAX_VP9_FRAMES {
        return Err(CodecError::Unsupported(
            "VP9 stream has more than 100000 packets".to_string(),
        ));
    }
    if pts.len() != packets.len() {
        return Err(CodecError::Decode(
            "VP9 packet timestamp count does not match packet count".to_string(),
        ));
    }
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "VP9 dimensions must be positive".to_string(),
        ));
    }
    if width as usize > MAX_VP9_DIMENSION || height as usize > MAX_VP9_DIMENSION {
        return Err(CodecError::Unsupported(
            "VP9 dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    let mut total_input_bytes = 0u64;
    for packet in packets {
        if packet.is_empty() {
            return Err(CodecError::Decode(
                "VP9 stream contains an empty packet".to_string(),
            ));
        }
        total_input_bytes = total_input_bytes
            .checked_add(packet.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("VP9 packet size overflows".to_string()))?;
    }
    if total_input_bytes > MAX_VP9_ENCODED_BYTES {
        return Err(CodecError::Unsupported(
            "VP9 bitstream exceeds the native size budget".to_string(),
        ));
    }
    let mut decoder = Vp9Decoder::new();
    let mut frames = Vec::new();
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut total_output_bytes = 0u64;
    for (index, packet) in packets.iter().enumerate() {
        decoder
            .push(*packet, Some(pts[index]))
            .map_err(decode_error)?;
        loop {
            match decoder.next_frame() {
                Ok(frame) => {
                    if frames.len() >= MAX_VP9_FRAMES {
                        return Err(CodecError::Unsupported(
                            "VP9 stream decoded more than 100000 frames".to_string(),
                        ));
                    }
                    frames.push(convert_decoded_frame(
                        &frame,
                        width,
                        height,
                        &mut expected_dims,
                        &mut total_output_bytes,
                    )?);
                }
                Err(Vp9Error::Again) | Err(Vp9Error::Eof) => break,
                Err(error) => return Err(decode_error(error)),
            }
        }
    }
    decoder.flush();
    let mut flush_iterations = 0usize;
    loop {
        flush_iterations = flush_iterations.saturating_add(1);
        if flush_iterations > MAX_VP9_FRAMES.saturating_mul(8) {
            return Err(CodecError::Decode(
                "VP9 decoder did not drain after flush".to_string(),
            ));
        }
        match decoder.next_frame() {
            Ok(frame) => {
                if frames.len() >= MAX_VP9_FRAMES {
                    return Err(CodecError::Unsupported(
                        "VP9 stream decoded more than 100000 frames".to_string(),
                    ));
                }
                frames.push(convert_decoded_frame(
                    &frame,
                    width,
                    height,
                    &mut expected_dims,
                    &mut total_output_bytes,
                )?);
            }
            Err(Vp9Error::Eof) => break,
            Err(Vp9Error::Again) => continue,
            Err(error) => return Err(decode_error(error)),
        }
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "VP9 stream contains no displayable frames".to_string(),
        ));
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::{decode_vp9, encode_vp9};
    use crate::CodecError;
    use crate::Frame;

    fn test_frame(width: u32, height: u32) -> Frame {
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let width_usize = width as usize;
        let height_usize = height as usize;
        for y in 0..height_usize {
            for x in 0..width_usize {
                let index = (y * width_usize + x) * 4;
                let block_x = usize::from(x >= width_usize / 2);
                let block_y = usize::from(y >= height_usize / 2);
                pixels[index] = if block_x == 0 { 40 } else { 200 };
                pixels[index + 1] = if block_y == 0 { 48 } else { 192 };
                pixels[index + 2] = if block_x == block_y { 208 } else { 56 };
                pixels[index + 3] = 255;
            }
        }
        Frame::new(width, height, pixels).unwrap()
    }

    fn solid_frame(width: u32, height: u32, color: [u8; 3]) -> Frame {
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for chunk in pixels.chunks_exact_mut(4) {
            chunk[0] = color[0];
            chunk[1] = color[1];
            chunk[2] = color[2];
            chunk[3] = 255;
        }
        Frame::new(width, height, pixels).unwrap()
    }

    fn assert_frames_close(original: &Frame, decoded: &Frame, tolerance: i32) {
        assert_eq!(original.width(), decoded.width());
        assert_eq!(original.height(), decoded.height());
        for (left, right) in original.rgba().chunks_exact(4).zip(decoded.rgba().chunks_exact(4)) {
            for channel in 0..3 {
                let difference = (i32::from(left[channel]) - i32::from(right[channel])).abs();
                assert!(
                    difference <= tolerance,
                    "channel mismatch: {left:?} vs {right:?} (difference {difference})"
                );
            }
            assert_eq!(right[3], 255);
        }
    }

    #[test]
    fn vp9_round_trips_frames_within_color_tolerance() {
        let frame = test_frame(16, 16);
        let encoded = encode_vp9(&[frame.clone(), frame.clone()], 30, 1, 95).unwrap();
        assert_eq!(encoded.packets.len(), 2);
        assert_eq!(encoded.keyframes, vec![true, false]);
        assert_eq!(encoded.width, 16);
        assert_eq!(encoded.height, 16);
        let refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded = decode_vp9(&refs, &[0, 33], 16, 16).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_frames_close(&frame, &decoded[0], 32);
        assert_frames_close(&frame, &decoded[1], 32);
    }

    #[test]
    fn vp9_round_trips_odd_dimensions_with_padding() {
        // A solid frame avoids 4:2:0 chroma bleeding across an odd-width edge
        // while still exercising padding and cropping back to 15x17.
        let frame = solid_frame(15, 17, [40, 120, 200]);
        let encoded = encode_vp9(&[frame.clone()], 24, 1, 95).unwrap();
        assert_eq!(encoded.width, 15);
        assert_eq!(encoded.height, 17);
        let refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded = decode_vp9(&refs, &[0], 15, 17).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_frames_close(&frame, &decoded[0], 32);
    }

    #[test]
    fn vp9_encoding_is_deterministic() {
        let frame = test_frame(32, 32);
        let frames = [frame.clone(), frame];
        let first = encode_vp9(&frames, 30000, 1001, 80).unwrap();
        let second = encode_vp9(&frames, 30000, 1001, 80).unwrap();
        assert_eq!(first.packets, second.packets);
        assert_eq!(first.keyframes, second.keyframes);
    }

    #[test]
    fn vp9_rejects_invalid_inputs() {
        let frame = test_frame(16, 16);
        let empty = encode_vp9(&[], 30, 1, 80).unwrap_err();
        assert!(matches!(empty, CodecError::InvalidFrame(_)));
        let mismatched = encode_vp9(&[frame.clone(), test_frame(16, 14)], 30, 1, 80).unwrap_err();
        assert!(matches!(mismatched, CodecError::InvalidFrame(_)));
        let bad_quality = encode_vp9(&[frame.clone()], 30, 1, 101).unwrap_err();
        assert!(matches!(bad_quality, CodecError::Encode(_)));
        let bad_fps = encode_vp9(&[frame.clone()], 0, 1, 80).unwrap_err();
        assert!(matches!(bad_fps, CodecError::InvalidFrame(_)));
    }

    #[test]
    fn vp9_rejects_empty_and_truncated_packets() {
        let empty_packet: &[u8] = &[];
        let empty = decode_vp9(&[empty_packet], &[0], 16, 16).unwrap_err();
        assert!(matches!(empty, CodecError::Decode(_)));
        let no_packets = decode_vp9(&[], &[], 16, 16).unwrap_err();
        assert!(matches!(no_packets, CodecError::Decode(_)));

        let frame = test_frame(16, 16);
        let encoded = encode_vp9(&[frame], 30, 1, 80).unwrap();
        let truncated = &encoded.packets[0][..1];
        let result = decode_vp9(&[truncated], &[0], 16, 16);
        assert!(result.is_err(), "truncated VP9 packet must be rejected");

        let mut garbage = vec![0u8; 64];
        garbage[0] = 0xFF;
        let result = decode_vp9(&[garbage.as_slice()], &[0], 16, 16);
        assert!(result.is_err(), "malformed VP9 packet must be rejected");
    }
}
