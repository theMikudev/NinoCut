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
    EncoderStatus, FrameType, MatrixCoefficients, PixelRange, Rational,
    TransferCharacteristics,
};

use crate::av1_ffi::{Av1Data, Av1Decoder, Av1Picture, SendOutcome};
use crate::ivf::{
    IVF_FOURCC_AV1, MAX_DECODED_BYTES, MAX_ENCODED_BYTES, MAX_FRAMES, parse_ivf,
    padded_dimensions, validate_dimensions, validate_encode_request, write_ivf,
};
use crate::yuv::{YuvMatrix, rgba_to_yuv420, rgba_to_yuv420_exact};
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

/// Encoded AV1 video packets and sequence metadata shared by IVF and WebM
/// muxers.
pub(crate) struct Av1EncodedVideo {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) packets: Vec<Vec<u8>>,
    pub(crate) keyframes: Vec<bool>,
    pub(crate) sequence: Av1SequenceInfo,
}

/// Encode RGBA frames into raw AV1 OBU packets.
pub(crate) fn encode_av1_video(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Av1EncodedVideo, CodecError> {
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
    let mut keyframes: Vec<bool> = Vec::with_capacity(frames.len());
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
                keyframes.push(packet.frame_type == FrameType::KEY);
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
    if keyframes.first() != Some(&true) {
        return Err(CodecError::Encode(
            "AV1 encoder did not emit a keyframe first".to_string(),
        ));
    }
    let mut sequence: Option<Av1SequenceInfo> = None;
    for packet in &packets {
        let info = inspect_obu_stream(packet).map_err(|error| {
            CodecError::Encode(format!("AV1 encoder emitted an invalid OBU stream: {error}"))
        })?;
        if info.sequence_header_count == 0 {
            continue;
        }
        if info.sequence_header_count > 1 {
            return Err(CodecError::Encode(
                "AV1 encoder emitted multiple sequence header OBUs in one packet".to_string(),
            ));
        }
        let Some(payload) = info.sequence_header else {
            continue;
        };
        let parsed = parse_sequence_header(payload).ok_or_else(|| {
            CodecError::Encode("AV1 encoder emitted an unsupported sequence header".to_string())
        })?;
        sequence = Some(parsed);
        break;
    }
    let sequence = sequence.ok_or_else(|| {
        CodecError::Encode("AV1 encoder emitted no sequence header OBU".to_string())
    })?;
    if sequence.width != padded_width as u32
        || sequence.height != padded_height as u32
        || sequence.profile != 0
        || sequence.high_bitdepth
        || sequence.twelve_bit
        || sequence.monochrome
        || !sequence.subsampling_x
        || !sequence.subsampling_y
        || sequence.full_range
        || (sequence.level_idx_0 > 23 && sequence.level_idx_0 != 31)
    {
        return Err(CodecError::Encode(
            "AV1 encoder sequence header does not match 8-bit 4:2:0 limited Main-profile output"
                .to_string(),
        ));
    }
    Ok(Av1EncodedVideo {
        width,
        height,
        packets,
        keyframes,
        sequence,
    })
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
    let video = encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
    let packet_refs: Vec<&[u8]> = video.packets.iter().map(Vec::as_slice).collect();
    write_ivf(
        IVF_FOURCC_AV1,
        video.width,
        video.height,
        fps_numerator,
        fps_denominator,
        &packet_refs,
    )
}

/// Decode raw AV1 OBU packets into RGBA frames cropped to the visible size.
pub(crate) fn decode_av1_packets(
    packets: &[&[u8]],
    width: u32,
    height: u32,
) -> Result<Vec<Frame>, CodecError> {
    if packets.is_empty() {
        return Err(CodecError::Decode(
            "AV1 stream contains no frames".to_string(),
        ));
    }
    let mut decoder = Av1Decoder::new()?;
    let mut frames = Vec::new();
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut total_output_bytes = 0u64;
    for packet in packets {
        let mut data = Av1Data::from_bytes(packet)?;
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

/// Decode an AV1 IVF stream to RGBA frames at the IVF header's visible size.
pub fn decode_av1_ivf(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let file = parse_ivf(bytes, IVF_FOURCC_AV1)?;
    if file.frames.is_empty() {
        return Err(CodecError::Decode(
            "AV1 IVF stream contains no frames".to_string(),
        ));
    }
    let packets: Vec<&[u8]> = file.frames.iter().map(|frame| frame.data).collect();
    decode_av1_packets(&packets, file.header.width, file.header.height)
}

/// Parsed fields from an AV1 reduced still-picture Sequence Header OBU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Av1SequenceInfo {
    pub(crate) profile: u8,
    pub(crate) level_idx_0: u8,
    pub(crate) tier_0: u8,
    pub(crate) high_bitdepth: bool,
    pub(crate) twelve_bit: bool,
    pub(crate) monochrome: bool,
    pub(crate) subsampling_x: bool,
    pub(crate) subsampling_y: bool,
    pub(crate) chroma_sample_position: u8,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) full_range: bool,
    pub(crate) primaries: u8,
    pub(crate) transfer: u8,
    pub(crate) matrix: u8,
}

impl Av1SequenceInfo {
    /// Encode the 4-byte AV1CodecConfigurationRecord prefix matching this
    /// sequence header (configOBUs left empty, as AVIF recommends).
    pub(crate) const fn av1c_record(&self) -> [u8; 4] {
        let byte0 = 0x81;
        let byte1 = ((self.profile & 0x07) << 5) | (self.level_idx_0 & 0x1F);
        let byte2 = ((self.tier_0 & 0x01) << 7)
            | ((self.high_bitdepth as u8) << 6)
            | ((self.twelve_bit as u8) << 5)
            | ((self.monochrome as u8) << 4)
            | ((self.subsampling_x as u8) << 3)
            | ((self.subsampling_y as u8) << 2)
            | (self.chroma_sample_position & 0x03);
        [byte0, byte1, byte2, 0]
    }
}

/// One raw OBU stream produced by rav1e for a single still image.
pub(crate) struct Av1StillPacket {
    pub(crate) data: Vec<u8>,
    pub(crate) sequence: Av1SequenceInfo,
}

/// Summary of an AV1 OBU stream (each OBU must have a size field when more
/// than one OBU is present; a legacy trailing no-size OBU consumes the rest).
pub(crate) struct ObuStreamInfo<'a> {
    pub(crate) sequence_header: Option<&'a [u8]>,
    pub(crate) sequence_header_count: usize,
}

fn walk_obu_stream<'a>(
    data: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8]) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    if data.is_empty() {
        return Err(CodecError::Decode("AV1 OBU stream is empty".to_string()));
    }
    let mut position = 0usize;
    while position < data.len() {
        let header = data[position];
        position += 1;
        if header & 0x80 != 0 {
            return Err(CodecError::Decode(
                "AV1 OBU forbidden header bit is set".to_string(),
            ));
        }
        let obu_type = (header >> 3) & 0x0F;
        if obu_type == 0 {
            return Err(CodecError::Decode(
                "AV1 OBU type 0 is reserved".to_string(),
            ));
        }
        let extension = (header >> 2) & 1;
        let has_size_field = (header >> 1) & 1;
        if header & 1 != 0 {
            return Err(CodecError::Decode(
                "AV1 OBU reserved header bit is set".to_string(),
            ));
        }
        if extension != 0 {
            let extension_byte = *data.get(position).ok_or_else(|| {
                CodecError::Decode("truncated AV1 OBU extension header".to_string())
            })?;
            position += 1;
            if extension_byte & 0x07 != 0 {
                return Err(CodecError::Decode(
                    "AV1 OBU extension reserved bits are set".to_string(),
                ));
            }
        }
        let payload_len = if has_size_field != 0 {
            let mut value: u64 = 0;
            let mut shift = 0u32;
            let mut count = 0usize;
            loop {
                let byte = *data.get(position).ok_or_else(|| {
                    CodecError::Decode("truncated AV1 OBU size field".to_string())
                })?;
                position += 1;
                count += 1;
                if count > 8 || shift >= 64 {
                    return Err(CodecError::Decode(
                        "AV1 OBU size field overflows".to_string(),
                    ));
                }
                value |= u64::from(byte & 0x7F) << shift;
                if byte & 0x80 == 0 {
                    break;
                }
                shift += 7;
            }
            usize::try_from(value)
                .map_err(|_| CodecError::Unsupported("AV1 OBU payload is too large".to_string()))?
        } else {
            data.len().saturating_sub(position)
        };
        let end = position
            .checked_add(payload_len)
            .ok_or_else(|| CodecError::Decode("AV1 OBU payload length overflows".to_string()))?;
        if end > data.len() {
            return Err(CodecError::Decode(
                "truncated AV1 OBU payload".to_string(),
            ));
        }
        let payload = &data[position..end];
        visit(obu_type, payload)?;
        position = end;
    }
    Ok(())
}

/// Walk an AV1 OBU stream with strict framing checks.
pub(crate) fn inspect_obu_stream(data: &[u8]) -> Result<ObuStreamInfo<'_>, CodecError> {
    let mut sequence_header: Option<&[u8]> = None;
    let mut sequence_header_count = 0usize;
    walk_obu_stream(data, |obu_type, payload| {
        if obu_type == 1 {
            sequence_header_count = sequence_header_count.saturating_add(1);
            if sequence_header.is_none() {
                sequence_header = Some(payload);
            }
        }
        Ok(())
    })?;
    Ok(ObuStreamInfo {
        sequence_header,
        sequence_header_count,
    })
}

/// Validate AV1CodecConfigurationRecord configOBUs and return the sequence
/// header payload when one is present.
pub(crate) fn validate_config_obus(data: &[u8]) -> Result<Option<&[u8]>, CodecError> {
    if data.is_empty() {
        return Ok(None);
    }
    let mut sequence_header: Option<&[u8]> = None;
    walk_obu_stream(data, |obu_type, payload| {
        match obu_type {
            1 => {
                if sequence_header.is_some() {
                    return Err(CodecError::Decode(
                        "AV1 configOBUs contain multiple sequence header OBUs".to_string(),
                    ));
                }
                sequence_header = Some(payload);
            }
            5 | 15 => {}
            other => {
                return Err(CodecError::Unsupported(format!(
                    "AV1 configOBUs OBU type {other} is not allowed"
                )));
            }
        }
        Ok(())
    })?;
    Ok(sequence_header)
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_position: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_position: 0,
        }
    }

    fn read_bits(&mut self, bits: u32) -> Option<u32> {
        if bits > 32 {
            return None;
        }
        let total_bits = self.data.len().checked_mul(8)?;
        let end = self.bit_position.checked_add(bits as usize)?;
        if end > total_bits {
            return None;
        }
        let mut value = 0u32;
        for _ in 0..bits {
            let byte = self.data[self.bit_position / 8];
            let bit = (byte >> (7 - (self.bit_position % 8))) & 1;
            value = (value << 1) | u32::from(bit);
            self.bit_position += 1;
        }
        Some(value)
    }

    fn skip_uvlc(&mut self) -> Option<()> {
        let mut leading_zeros = 0u32;
        loop {
            if self.read_bits(1)? == 1 {
                break;
            }
            leading_zeros += 1;
            if leading_zeros > 31 {
                return None;
            }
        }
        if leading_zeros > 0 {
            self.read_bits(leading_zeros)?;
        }
        Some(())
    }
}

/// Parse an AV1 Sequence Header OBU payload (reduced or full) into the
/// fields needed for av1C configuration and validation.
pub(crate) fn parse_sequence_header(payload: &[u8]) -> Option<Av1SequenceInfo> {
    parse_sequence_header_impl(payload, false)
}

fn parse_reduced_sequence_header(payload: &[u8]) -> Option<Av1SequenceInfo> {
    parse_sequence_header_impl(payload, true)
}

fn parse_sequence_header_impl(
    payload: &[u8],
    require_reduced_still: bool,
) -> Option<Av1SequenceInfo> {
    let mut reader = BitReader::new(payload);
    let profile = reader.read_bits(3)? as u8;
    if profile > 2 {
        return None;
    }
    let still_picture = reader.read_bits(1)? != 0;
    let reduced = reader.read_bits(1)? != 0;
    if require_reduced_still && (!still_picture || !reduced) {
        return None;
    }
    if reduced && !still_picture {
        return None;
    }
    let mut level_idx_0 = 0u8;
    let mut tier_0 = 0u8;
    if reduced {
        level_idx_0 = reader.read_bits(5)? as u8;
    } else {
        let timing_info_present = reader.read_bits(1)? != 0;
        let mut decoder_model_info_present = false;
        let mut buffer_delay_length_minus_1 = 0u32;
        if timing_info_present {
            reader.read_bits(32)?;
            reader.read_bits(32)?;
            let equal_picture_interval = reader.read_bits(1)? != 0;
            if equal_picture_interval {
                reader.skip_uvlc()?;
            }
            decoder_model_info_present = reader.read_bits(1)? != 0;
            if decoder_model_info_present {
                buffer_delay_length_minus_1 = reader.read_bits(5)?;
                reader.read_bits(32)?;
                reader.read_bits(5)?;
                reader.read_bits(5)?;
            }
        }
        let initial_display_delay_present = reader.read_bits(1)? != 0;
        let operating_points_cnt_minus_1 = reader.read_bits(5)?;
        for index in 0..=operating_points_cnt_minus_1 {
            reader.read_bits(12)?;
            let seq_level_idx = reader.read_bits(5)? as u8;
            let seq_tier = if seq_level_idx > 7 {
                reader.read_bits(1)? as u8
            } else {
                0
            };
            if index == 0 {
                level_idx_0 = seq_level_idx;
                tier_0 = seq_tier;
            }
            if decoder_model_info_present {
                let present = reader.read_bits(1)? != 0;
                if present {
                    let delay_bits = buffer_delay_length_minus_1.checked_add(1)?;
                    reader.read_bits(delay_bits)?;
                    reader.read_bits(delay_bits)?;
                    reader.read_bits(1)?;
                }
            }
            if initial_display_delay_present {
                if reader.read_bits(1)? != 0 {
                    reader.read_bits(4)?;
                }
            }
        }
    }
    let width_bits = reader.read_bits(4)? + 1;
    let height_bits = reader.read_bits(4)? + 1;
    let width = reader.read_bits(width_bits)? + 1;
    let height = reader.read_bits(height_bits)? + 1;
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return None;
    }
    if !reduced {
        let frame_id_numbers_present = reader.read_bits(1)? != 0;
        if frame_id_numbers_present {
            reader.read_bits(4)?;
            reader.read_bits(3)?;
        }
    }
    // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter.
    reader.read_bits(1)?;
    reader.read_bits(1)?;
    reader.read_bits(1)?;
    if !reduced {
        // enable_interintra_compound, enable_masked_compound,
        // enable_warped_motion, enable_dual_filter.
        reader.read_bits(1)?;
        reader.read_bits(1)?;
        reader.read_bits(1)?;
        reader.read_bits(1)?;
        let enable_order_hint = reader.read_bits(1)? != 0;
        if enable_order_hint {
            reader.read_bits(1)?;
            reader.read_bits(1)?;
        }
        let seq_choose_screen_content_tools = reader.read_bits(1)? != 0;
        let seq_force_screen_content_tools = if seq_choose_screen_content_tools {
            2
        } else {
            reader.read_bits(1)?
        };
        if seq_force_screen_content_tools > 0 {
            let seq_choose_integer_mv = reader.read_bits(1)? != 0;
            if !seq_choose_integer_mv {
                reader.read_bits(1)?;
            }
        }
        if enable_order_hint {
            reader.read_bits(3)?;
        }
    }
    // enable_superres, enable_cdef, enable_restoration.
    reader.read_bits(1)?;
    reader.read_bits(1)?;
    reader.read_bits(1)?;
    let high_bitdepth = reader.read_bits(1)? != 0;
    let twelve_bit = if profile == 2 && high_bitdepth {
        reader.read_bits(1)? != 0
    } else {
        false
    };
    let monochrome = if profile == 1 {
        false
    } else {
        reader.read_bits(1)? != 0
    };
    let color_description_present = reader.read_bits(1)? != 0;
    let (primaries, transfer, matrix) = if color_description_present {
        (
            reader.read_bits(8)? as u8,
            reader.read_bits(8)? as u8,
            reader.read_bits(8)? as u8,
        )
    } else {
        (2, 2, 2)
    };
    let srgb_triple = primaries == 1 && transfer == 13 && matrix == 0;
    let (full_range, subsampling_x, subsampling_y, chroma_sample_position) = if monochrome {
        let color_range = reader.read_bits(1)? != 0;
        (color_range, true, true, 0)
    } else {
        let (full_range, subsampling_x, subsampling_y, chroma_sample_position) = if srgb_triple
        {
            (true, false, false, 0)
        } else {
            let color_range = reader.read_bits(1)? != 0;
            let (subsampling_x, subsampling_y) = if profile == 0 {
                (true, true)
            } else if profile == 1 {
                (false, false)
            } else if high_bitdepth && twelve_bit {
                let sx = reader.read_bits(1)? != 0;
                let sy = if sx { reader.read_bits(1)? != 0 } else { false };
                (sx, sy)
            } else {
                (true, false)
            };
            let chroma_sample_position = if subsampling_x && subsampling_y {
                reader.read_bits(2)? as u8
            } else {
                0
            };
            (
                color_range,
                subsampling_x,
                subsampling_y,
                chroma_sample_position,
            )
        };
        // separate_uv_delta_q is written for every non-monochrome colour config.
        reader.read_bits(1)?;
        (full_range, subsampling_x, subsampling_y, chroma_sample_position)
    };
    Some(Av1SequenceInfo {
        profile,
        level_idx_0,
        tier_0,
        high_bitdepth,
        twelve_bit,
        monochrome,
        subsampling_x,
        subsampling_y,
        chroma_sample_position,
        width,
        height,
        full_range,
        primaries,
        transfer,
        matrix,
    })
}

fn new_still_encoder(
    width: u32,
    height: u32,
    quality: u8,
    chroma_sampling: ChromaSampling,
    pixel_range: PixelRange,
    color_description: Option<ColorDescription>,
) -> Result<Context<u8>, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "AV1 quality must be between 1 and 100".to_string(),
        ));
    }
    let quantizer = 255usize - (usize::from(quality) * 251 / 100);
    let mut encoder_config = EncoderConfig::with_speed_preset(AV1_SPEED_PRESET);
    encoder_config.width = width as usize;
    encoder_config.height = height as usize;
    encoder_config.bit_depth = 8;
    encoder_config.chroma_sampling = chroma_sampling;
    encoder_config.pixel_range = pixel_range;
    encoder_config.color_description = color_description;
    encoder_config.time_base = Rational::new(1, 1);
    encoder_config.low_latency = true;
    encoder_config.quantizer = quantizer;
    encoder_config.bitrate = 0;
    encoder_config.min_quantizer = 0;
    encoder_config.set_key_frame_interval(0, 0);
    encoder_config.still_picture = true;
    encoder_config.enable_timing_info = false;
    encoder_config.error_resilient = false;
    encoder_config.film_grain_params = None;
    encoder_config.tile_cols = 0;
    encoder_config.tile_rows = 0;
    encoder_config.tiles = 0;
    encoder_config.level_idx = Some(31);
    encoder_config.speed_settings.rdo_lookahead_frames = 1;
    let config = Config::new()
        .with_encoder_config(encoder_config)
        .with_threads(1);
    config
        .new_context::<u8>()
        .map_err(|error| CodecError::Encode(format!("AVIF AV1 encoder configuration failed: {error}")))
}

fn encode_single_still_packet(
    mut encoder: Context<u8>,
    frame: rav1e::Frame<u8>,
) -> Result<Vec<u8>, CodecError> {
    encoder.send_frame(frame).map_err(|status| {
        CodecError::Encode(format!("AVIF AV1 encoder rejected the still frame: {status}"))
    })?;
    encoder.flush();
    let mut packet_data: Option<Vec<u8>> = None;
    let mut iterations = 0usize;
    loop {
        iterations = iterations.saturating_add(1);
        if iterations > 64 {
            return Err(CodecError::Encode(
                "AVIF AV1 encoder did not finish producing its still packet after flush"
                    .to_string(),
            ));
        }
        match encoder.receive_packet() {
            Ok(packet) => {
                if packet.data.is_empty() {
                    return Err(CodecError::Encode(
                        "AVIF AV1 encoder emitted an empty packet".to_string(),
                    ));
                }
                if packet_data.is_some() {
                    return Err(CodecError::Encode(
                        "AVIF AV1 encoder emitted more than one packet for one still frame"
                            .to_string(),
                    ));
                }
                if packet.data.len() as u64 > MAX_ENCODED_BYTES {
                    return Err(CodecError::Unsupported(
                        "encoded AV1 still packet exceeds the native 512 MiB size budget"
                            .to_string(),
                    ));
                }
                packet_data = Some(packet.data);
            }
            Err(EncoderStatus::Encoded) => continue,
            Err(EncoderStatus::LimitReached) => break,
            Err(EncoderStatus::NeedMoreData) => {
                return Err(CodecError::Encode(
                    "AVIF AV1 encoder requested more input after flush".to_string(),
                ));
            }
            Err(error) => {
                return Err(CodecError::Encode(format!(
                    "AVIF AV1 encode failed: {error}"
                )));
            }
        }
    }
    let Some(data) = packet_data else {
        return Err(CodecError::Encode(
            "AVIF AV1 encoder produced no packet for the still frame".to_string(),
        ));
    };
    Ok(data)
}

/// Encode one RGBA8 frame as a raw OBU AV1 still-image packet (exact
/// dimensions, still_picture + reduced header, BT.709 limited 4:2:0).
pub(crate) fn encode_av1_still_color(
    frame: &Frame,
    quality: u8,
) -> Result<Av1StillPacket, CodecError> {
    let width = frame.width();
    let height = frame.height();
    validate_dimensions(width, height, "AVIF")?;
    let ([y, u, v], [y_stride, u_stride, v_stride]) =
        rgba_to_yuv420_exact(frame, "AVIF")?;
    let color_description = Some(ColorDescription {
        color_primaries: ColorPrimaries::BT709,
        transfer_characteristics: TransferCharacteristics::BT709,
        matrix_coefficients: MatrixCoefficients::BT709,
    });
    let encoder = new_still_encoder(
        width,
        height,
        quality,
        ChromaSampling::Cs420,
        PixelRange::Limited,
        color_description,
    )?;
    let mut rav1e_frame = encoder.new_frame();
    rav1e_frame.planes[0].copy_from_raw_u8(&y, y_stride, 1);
    rav1e_frame.planes[1].copy_from_raw_u8(&u, u_stride, 1);
    rav1e_frame.planes[2].copy_from_raw_u8(&v, v_stride, 1);
    for plane in &mut rav1e_frame.planes {
        plane.pad(width as usize, height as usize);
    }
    let data = encode_single_still_packet(encoder, rav1e_frame)?;
    let info = inspect_obu_stream(&data)?;
    if info.sequence_header_count != 1 {
        return Err(CodecError::Encode(format!(
            "AVIF AV1 encoder emitted {} sequence header OBUs, expected 1",
            info.sequence_header_count
        )));
    }
    let Some(sequence_payload) = info.sequence_header else {
        return Err(CodecError::Encode(
            "AVIF AV1 encoder emitted no sequence header OBU".to_string(),
        ));
    };
    let sequence = parse_reduced_sequence_header(sequence_payload).ok_or_else(|| {
        CodecError::Encode(
            "AVIF AV1 encoder emitted an unsupported sequence header".to_string(),
        )
    })?;
    if sequence.width != width
        || sequence.height != height
        || sequence.profile != 0
        || sequence.high_bitdepth
        || sequence.twelve_bit
        || sequence.monochrome
        || !sequence.subsampling_x
        || !sequence.subsampling_y
        || sequence.full_range
    {
        return Err(CodecError::Encode(
            "AVIF AV1 encoder sequence header does not match 8-bit 4:2:0 limited BT.709 still output"
                .to_string(),
        ));
    }
    Ok(Av1StillPacket { data, sequence })
}

/// Encode one 8-bit monochrome luma plane as a raw OBU AV1 still-image packet
/// (exact dimensions, still_picture + reduced header, full range) for AVIF
/// alpha auxiliary items.
pub(crate) fn encode_av1_still_monochrome(
    samples: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Av1StillPacket, CodecError> {
    validate_dimensions(width, height, "AVIF")?;
    let expected = usize::try_from(width)
        .ok()
        .and_then(|w| {
            usize::try_from(height)
                .ok()
                .and_then(|h| w.checked_mul(h))
        })
        .ok_or_else(|| CodecError::Unsupported("AVIF alpha plane dimensions overflow".to_string()))?;
    if samples.len() != expected {
        return Err(CodecError::InvalidFrame(format!(
            "AVIF alpha plane has {} bytes, expected {expected}",
            samples.len()
        )));
    }
    let encoder = new_still_encoder(
        width,
        height,
        quality,
        ChromaSampling::Cs400,
        PixelRange::Full,
        None,
    )?;
    let mut rav1e_frame = encoder.new_frame();
    rav1e_frame.planes[0].copy_from_raw_u8(samples, width as usize, 1);
    rav1e_frame.planes[0].pad(width as usize, height as usize);
    let data = encode_single_still_packet(encoder, rav1e_frame)?;
    let info = inspect_obu_stream(&data)?;
    if info.sequence_header_count != 1 {
        return Err(CodecError::Encode(format!(
            "AVIF AV1 encoder emitted {} alpha sequence header OBUs, expected 1",
            info.sequence_header_count
        )));
    }
    let Some(sequence_payload) = info.sequence_header else {
        return Err(CodecError::Encode(
            "AVIF AV1 encoder emitted no alpha sequence header OBU".to_string(),
        ));
    };
    let sequence = parse_reduced_sequence_header(sequence_payload).ok_or_else(|| {
        CodecError::Encode(
            "AVIF AV1 encoder emitted an unsupported alpha sequence header".to_string(),
        )
    })?;
    if sequence.width != width
        || sequence.height != height
        || sequence.profile != 0
        || sequence.high_bitdepth
        || sequence.twelve_bit
        || !sequence.monochrome
        || !sequence.full_range
    {
        return Err(CodecError::Encode(
            "AVIF AV1 alpha sequence header does not match 8-bit monochrome full-range output"
                .to_string(),
        ));
    }
    Ok(Av1StillPacket { data, sequence })
}

fn drain_still_color(
    decoder: &mut Av1Decoder,
    visible_width: u32,
    visible_height: u32,
    matrix: YuvMatrix,
    full_range: bool,
    frames: &mut Vec<Frame>,
    expected_dims: &mut Option<(u32, u32)>,
) -> Result<(), CodecError> {
    let mut iterations = 0usize;
    loop {
        iterations = iterations.saturating_add(1);
        if iterations > 64 {
            return Err(CodecError::Decode(
                "AV1 still-picture decoder did not stop returning frames".to_string(),
            ));
        }
        let mut picture = Av1Picture::new();
        if !decoder.receive(&mut picture)? {
            break;
        }
        let (frame, coded_width, coded_height) = picture.decode_picture_with_color(
            visible_width,
            visible_height,
            matrix,
            full_range,
            "AVIF",
        )?;
        let dims = (coded_width, coded_height);
        match *expected_dims {
            Some(expected) if expected != dims => {
                return Err(CodecError::Decode(
                    "AV1 still-picture dimensions changed mid-decode".to_string(),
                ));
            }
            None => *expected_dims = Some(dims),
            _ => {}
        }
        if !frames.is_empty() {
            return Err(CodecError::Decode(
                "AVIF AV1 image item decoded more than one frame".to_string(),
            ));
        }
        frames.push(frame);
    }
    Ok(())
}

fn drain_still_monochrome(
    decoder: &mut Av1Decoder,
    visible_width: u32,
    visible_height: u32,
    output: &mut Option<(Vec<u8>, bool)>,
    expected_dims: &mut Option<(u32, u32)>,
) -> Result<(), CodecError> {
    let mut iterations = 0usize;
    loop {
        iterations = iterations.saturating_add(1);
        if iterations > 64 {
            return Err(CodecError::Decode(
                "AV1 alpha decoder did not stop returning frames".to_string(),
            ));
        }
        let mut picture = Av1Picture::new();
        if !decoder.receive(&mut picture)? {
            break;
        }
        let (luma, coded_width, coded_height, full_range) =
            picture.decode_luma_plane(visible_width, visible_height)?;
        let dims = (coded_width, coded_height);
        match *expected_dims {
            Some(expected) if expected != dims => {
                return Err(CodecError::Decode(
                    "AV1 alpha dimensions changed mid-decode".to_string(),
                ));
            }
            None => *expected_dims = Some(dims),
            _ => {}
        }
        if output.is_some() {
            return Err(CodecError::Decode(
                "AVIF alpha AV1 image item decoded more than one frame".to_string(),
            ));
        }
        *output = Some((luma, full_range));
    }
    Ok(())
}

/// Decode one raw OBU AV1 still-image packet to RGBA8 using the selected YUV
/// matrix and range.
pub(crate) fn decode_av1_still_color(
    bytes: &[u8],
    visible_width: u32,
    visible_height: u32,
    matrix: YuvMatrix,
    full_range: bool,
) -> Result<Frame, CodecError> {
    let mut decoder = Av1Decoder::new()?;
    let mut data = Av1Data::from_bytes(bytes)?;
    let mut frames = Vec::new();
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut retries = 0usize;
    loop {
        retries = retries.saturating_add(1);
        if retries > 64 {
            return Err(CodecError::Decode(
                "AV1 still-picture decoder stalled while consuming input".to_string(),
            ));
        }
        match decoder.send(&mut data)? {
            SendOutcome::Accepted => {
                drain_still_color(
                    &mut decoder,
                    visible_width,
                    visible_height,
                    matrix,
                    full_range,
                    &mut frames,
                    &mut expected_dims,
                )?;
                break;
            }
            SendOutcome::Again => {
                drain_still_color(
                    &mut decoder,
                    visible_width,
                    visible_height,
                    matrix,
                    full_range,
                    &mut frames,
                    &mut expected_dims,
                )?;
            }
        }
    }
    drain_still_color(
        &mut decoder,
        visible_width,
        visible_height,
        matrix,
        full_range,
        &mut frames,
        &mut expected_dims,
    )?;
    if frames.len() != 1 {
        return Err(CodecError::Decode(format!(
            "AVIF AV1 image item decoded {} frame(s), expected exactly 1",
            frames.len()
        )));
    }
    frames.into_iter().next().ok_or_else(|| {
        CodecError::Decode("AVIF AV1 image item produced no frame".to_string())
    })
}

/// Decode one raw OBU monochrome AV1 still-image packet to packed visible luma
/// samples plus whether the sequence header declared full range.
pub(crate) fn decode_av1_still_monochrome(
    bytes: &[u8],
    visible_width: u32,
    visible_height: u32,
) -> Result<(Vec<u8>, bool), CodecError> {
    let mut decoder = Av1Decoder::new()?;
    let mut data = Av1Data::from_bytes(bytes)?;
    let mut output: Option<(Vec<u8>, bool)> = None;
    let mut expected_dims: Option<(u32, u32)> = None;
    let mut retries = 0usize;
    loop {
        retries = retries.saturating_add(1);
        if retries > 64 {
            return Err(CodecError::Decode(
                "AV1 alpha decoder stalled while consuming input".to_string(),
            ));
        }
        match decoder.send(&mut data)? {
            SendOutcome::Accepted => {
                drain_still_monochrome(
                    &mut decoder,
                    visible_width,
                    visible_height,
                    &mut output,
                    &mut expected_dims,
                )?;
                break;
            }
            SendOutcome::Again => {
                drain_still_monochrome(
                    &mut decoder,
                    visible_width,
                    visible_height,
                    &mut output,
                    &mut expected_dims,
                )?;
            }
        }
    }
    drain_still_monochrome(
        &mut decoder,
        visible_width,
        visible_height,
        &mut output,
        &mut expected_dims,
    )?;
    output.ok_or_else(|| {
        CodecError::Decode("AVIF alpha AV1 image item produced no frame".to_string())
    })
}
