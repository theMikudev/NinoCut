//! Native AV1 IVF encoder/decoder adapter.
//!
//! Encoding uses `rav1e` (pure Rust, built without assembly, binaries, or
//! threading features) in single-threaded low-latency constant-quantizer mode.
//! Decoding uses `rav1d` (pure-Rust port of dav1d, built without assembly and
//! with 8-bit output only) through the isolated FFI-boundary adapter in
//! `av1_ffi.rs`. Both encode and decode are deterministic for identical input,
//! parameters, and build.
//!
//! Colour policy: RGBA frames are converted to 8-bit 4:2:0 YUV using BT.709
//! limited range and converted back with the inverse matrix from `yuv.rs`.
//! Alpha is ignored (output video is opaque). Odd source dimensions are
//! edge-replicated to even, at-least-16 padded dimensions before encoding
//! (rav1e requires at least 16x16 for video); the IVF header stores the visible
//! width/height and decoding crops back to those dimensions.
//!
//! Quality is a documented 1..=100 scale (0 and values above 100 are rejected
//! with `CodecError::Encode`) mapped linearly onto rav1e's 0..=255 quantizer
//! range without using the lossless endpoint:
//! `quantizer = 255 - quality * 251 / 100` (quality 1 = 253, quality 100 =
//! 4). The exact rational frame rate is written to the IVF header and passed
//! to rav1e as `time_base = fps_denominator / fps_numerator`.
//!
//! Bounds shared with the IVF module: at most 100000 frames, dimensions up to
//! 16384 pixels, at most 64 megapixels per frame, at most 512 MiB encoded,
//! and at most 1 GiB total decoded RGBA output. All malformed input returns
//! typed `CodecError` values.

use rav1e::prelude::{
    ChromaSampling, ColorDescription, ColorPrimaries, Config, Context, EncoderConfig,
    EncoderStatus, MatrixCoefficients, PixelRange, Rational, TransferCharacteristics,
};

use crate::av1_ffi::{Av1Data, Av1Decoder, Av1Picture, SendOutcome};
use crate::ivf::{
    IVF_FOURCC_AV1, MAX_DECODED_BYTES, MAX_ENCODED_BYTES, MAX_FRAMES, parse_ivf,
    padded_dimensions, validate_encode_request, write_ivf,
};
use crate::yuv::rgba_to_yuv420;
use crate::{CodecError, Frame};

const AV1_SPEED_PRESET: u8 = 10;

fn drain_pictures(
    decoder: &mut Av1Decoder,
    visible_width: u32,
    visible_height: u32,
    expected_dims: &mut Option<(u32, u32)>,
    frames: &mut Vec<Frame>,
    total_output_bytes: &mut u64,
) -> Result<(), CodecError> {
    let mut iterations = 0usize;
    loop {
        iterations = iterations.saturating_add(1);
        if iterations > MAX_FRAMES.saturating_add(16) {
            return Err(CodecError::Decode(
                "AV1 decoder did not stop returning frames".to_string(),
            ));
        }
        let mut picture = Av1Picture::new();
        if !decoder.receive(&mut picture)? {
            break;
        }
        let (frame, coded_width, coded_height) =
            picture.decode_picture(visible_width, visible_height)?;
        let dims = (coded_width, coded_height);
        match *expected_dims {
            Some(expected) if expected != dims => {
                return Err(CodecError::Decode(
                    "AV1 frame dimensions changed mid-stream".to_string(),
                ));
            }
            None => *expected_dims = Some(dims),
            _ => {}
        }
        if frames.len() >= MAX_FRAMES {
            return Err(CodecError::Unsupported(
                "AV1 stream decoded more than 100000 frames".to_string(),
            ));
        }
        let frame_bytes = u64::from(visible_width)
            .checked_mul(u64::from(visible_height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| CodecError::Unsupported("AV1 frame dimensions overflow".to_string()))?;
        *total_output_bytes = total_output_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| CodecError::Unsupported("decoded AV1 size overflows".to_string()))?;
        if *total_output_bytes > MAX_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded AV1 video exceeds the native 1 GiB size budget".to_string(),
            ));
        }
        frames.push(frame);
    }
    Ok(())
}

/// Encode RGBA frames as an AV1 IVF stream.
///
/// `fps_numerator` / `fps_denominator` must be greater than zero and are
/// preserved exactly in the IVF header. `quality` is validated in 1..=100.
pub fn encode_av1_ivf(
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
        "AV1",
    )?;
    let (padded_width, padded_height) = padded_dimensions(width, height, "AV1")?;
    let quantizer = 255usize - (usize::from(quality) * 251 / 100);
    let mut encoder_config = EncoderConfig::with_speed_preset(AV1_SPEED_PRESET);
    encoder_config.width = padded_width;
    encoder_config.height = padded_height;
    encoder_config.bit_depth = 8;
    encoder_config.chroma_sampling = ChromaSampling::Cs420;
    encoder_config.pixel_range = PixelRange::Limited;
    encoder_config.color_description = Some(ColorDescription {
        color_primaries: ColorPrimaries::BT709,
        transfer_characteristics: TransferCharacteristics::BT709,
        matrix_coefficients: MatrixCoefficients::BT709,
    });
    encoder_config.time_base = Rational::new(u64::from(fps_denominator), u64::from(fps_numerator));
    encoder_config.low_latency = true;
    encoder_config.quantizer = quantizer;
    encoder_config.bitrate = 0;
    encoder_config.min_quantizer = 0;
    encoder_config.set_key_frame_interval(0, 0);
    encoder_config.still_picture = false;
    encoder_config.enable_timing_info = false;
    encoder_config.error_resilient = false;
    encoder_config.film_grain_params = None;
    encoder_config.tile_cols = 0;
    encoder_config.tile_rows = 0;
    encoder_config.tiles = 0;
    encoder_config.speed_settings.rdo_lookahead_frames = 1;
    let config = Config::new()
        .with_encoder_config(encoder_config)
        .with_threads(1);
    let mut encoder: Context<u8> = config.new_context().map_err(|error| {
        CodecError::Encode(format!("AV1 encoder configuration failed: {error}"))
    })?;
    for (index, frame) in frames.iter().enumerate() {
        let ([y, u, v], [y_stride, u_stride, v_stride]) =
            rgba_to_yuv420(frame, padded_width, padded_height, "AV1")?;
        let mut rav1e_frame = encoder.new_frame();
        rav1e_frame.planes[0].copy_from_raw_u8(&y, y_stride, 1);
        rav1e_frame.planes[1].copy_from_raw_u8(&u, u_stride, 1);
        rav1e_frame.planes[2].copy_from_raw_u8(&v, v_stride, 1);
        for plane in &mut rav1e_frame.planes {
            plane.pad(padded_width, padded_height);
        }
        encoder.send_frame(rav1e_frame).map_err(|status| {
            CodecError::Encode(format!("AV1 encoder rejected frame {index}: {status}"))
        })?;
    }
    encoder.flush();
    let mut packets: Vec<Vec<u8>> = Vec::with_capacity(frames.len());
    let mut total_payload_bytes = 0u64;
    let max_iterations = frames.len().saturating_mul(4).saturating_add(16);
    let mut iterations = 0usize;
    loop {
        iterations = iterations.saturating_add(1);
        if iterations > max_iterations {
            return Err(CodecError::Encode(
                "AV1 encoder did not finish producing packets after flush".to_string(),
            ));
        }
        match encoder.receive_packet() {
            Ok(packet) => {
                if packet.data.is_empty() {
                    return Err(CodecError::Encode(
                        "AV1 encoder emitted an empty packet".to_string(),
                    ));
                }
                total_payload_bytes = total_payload_bytes
                    .checked_add(packet.data.len() as u64)
                    .ok_or_else(|| {
                        CodecError::Unsupported("encoded AV1 size overflows".to_string())
                    })?;
                if total_payload_bytes > MAX_ENCODED_BYTES {
                    return Err(CodecError::Unsupported(
                        "encoded AV1 stream exceeds the native 512 MiB size budget".to_string(),
                    ));
                }
                packets.push(packet.data);
            }
            Err(EncoderStatus::Encoded) => continue,
            Err(EncoderStatus::LimitReached) => break,
            Err(EncoderStatus::NeedMoreData) => {
                return Err(CodecError::Encode(
                    "AV1 encoder requested more input after flush".to_string(),
                ));
            }
            Err(error) => {
                return Err(CodecError::Encode(format!(
                    "AV1 encode failed: {error}"
                )));
            }
        }
    }
    if packets.len() != frames.len() {
        return Err(CodecError::Encode(format!(
            "AV1 encoder produced {} packet(s) for {} frame(s)",
            packets.len(),
            frames.len()
        )));
    }
    let packet_refs: Vec<&[u8]> = packets.iter().map(Vec::as_slice).collect();
    write_ivf(
        IVF_FOURCC_AV1,
        width,
        height,
        fps_numerator,
        fps_denominator,
        &packet_refs,
    )
}

/// Decode an AV1 IVF stream to RGBA frames at the IVF header's visible size.
pub fn decode_av1_ivf(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let file = parse_ivf(bytes, IVF_FOURCC_AV1)?;
    if file.frames.is_empty() {
        return Err(CodecError::Decode(
            "AV1 IVF stream contains no frames".to_string(),
        ));
    }
    let width = file.header.width;
    let height = file.header.height;
    let mut decoder = Av1Decoder::new()?;
    let mut frames = Vec::new();
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut total_output_bytes = 0u64;
    for packet in &file.frames {
        let mut data = Av1Data::from_bytes(packet.data)?;
        let mut retries = 0usize;
        loop {
            retries = retries.saturating_add(1);
            if retries > MAX_FRAMES.saturating_mul(4).saturating_add(64) {
                return Err(CodecError::Decode(
                    "AV1 decoder stalled while consuming input".to_string(),
                ));
            }
            match decoder.send(&mut data)? {
                SendOutcome::Accepted => {
                    drain_pictures(
                        &mut decoder,
                        width,
                        height,
                        &mut expected_dims,
                        &mut frames,
                        &mut total_output_bytes,
                    )?;
                    break;
                }
                SendOutcome::Again => {
                    drain_pictures(
                        &mut decoder,
                        width,
                        height,
                        &mut expected_dims,
                        &mut frames,
                        &mut total_output_bytes,
                    )?;
                }
            }
        }
    }
    drain_pictures(
        &mut decoder,
        width,
        height,
        &mut expected_dims,
        &mut frames,
        &mut total_output_bytes,
    )?;
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "AV1 stream contains no displayable frames".to_string(),
        ));
    }
    Ok(frames)
}
