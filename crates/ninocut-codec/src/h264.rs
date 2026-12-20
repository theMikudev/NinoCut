//! Native H.264 codec adapter (pure Rust via `rusty_h264`).
//!
//! Colour policy: RGBA frames are converted to 8-bit 4:2:0 YUV using BT.709
//! limited range and converted back with the inverse matrix. Alpha is ignored
//! (output video is opaque). Odd source dimensions are padded by edge
//! replication to even dimensions for the 4:2:0 encoder and cropped back on
//! decode.
//!
//! Annex-B output from the encoder is converted to 4-byte length-prefixed AVCC
//! NAL units for MP4 storage; the decoder converts AVCC samples back to an
//! Annex-B stream with the `avcC` SPS/PPS prepended.
//!
//! Raw H.264 Annex-B elementary streams are exposed through
//! [`encode_h264_annexb`] and [`decode_h264_annexb`]. Odd visible dimensions
//! are padded to the next even size for 4:2:0 encoding and carried in a NinoCut
//! prefix SEI user_data_unregistered message (`NINOCUT-H264DIM1`) so the
//! decoder and probe can crop back to the original size. The encoder injects
//! VUI timing info into the SPS so raw streams carry their rational frame rate.

use rusty_h264::{Decoder, Encoder, EncoderConfig, YuvFrame};

use crate::{
    CodecError, ContainerFormat, Frame, MediaInfo, MAX_NATIVE_DECODED_BYTES,
};

const MAX_H264_FRAMES: usize = 100_000;
const MAX_H264_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_H264_DIMENSION: u32 = 16_384;
const MAX_H264_NALS: usize = 2_000_000;
const H264_DIMENSION_SEI_MAGIC: [u8; 16] = *b"NINOCUT-H264DIM1";
const AVCC_LENGTH_SIZE: usize = 4;

/// Encoded H.264 samples ready for MP4 muxing.
pub(crate) struct H264Encoded {
    /// 4-byte length-prefixed AVCC samples in decode/display order.
    pub samples: Vec<Vec<u8>>,
    /// 1-based sample indices of IDR frames.
    pub sync_samples: Vec<u32>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub profile: u8,
    pub compatibility: u8,
    pub level: u8,
    pub padded_width: usize,
    pub padded_height: usize,
}

/// Parsed `avcC` configuration.
pub(crate) struct AvcConfig {
    pub length_size: usize,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

fn find_start_code(data: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 2 < data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// Split an Annex-B byte stream into raw NAL units (without start codes).
pub(crate) fn split_annex_b(stream: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut previous: Option<usize> = None;
    let mut index = 0usize;
    while let Some(position) = find_start_code(stream, index) {
        if let Some(start) = previous {
            let mut end = position;
            if end > start && stream.get(end - 1) == Some(&0) {
                end -= 1;
            }
            if end > start {
                units.push(&stream[start..end]);
            }
        }
        previous = Some(position + 3);
        index = position + 3;
    }
    if let Some(start) = previous {
        if stream.len() > start {
            units.push(&stream[start..]);
        }
    }
    units
}

fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |byte| byte & 0x1f)
}

/// Parse an `avcC` payload with strict length and count bounds.
pub(crate) fn parse_avc_config(payload: &[u8]) -> Result<AvcConfig, CodecError> {
    Ok(parse_avc_config_inner(payload)?.0)
}

fn parse_avc_config_inner(payload: &[u8]) -> Result<(AvcConfig, usize), CodecError> {
    if payload.len() < 7 {
        return Err(CodecError::Decode("short MP4 avcC box".to_string()));
    }
    let length_size = usize::from(payload[4] & 0x03) + 1;
    if length_size == 3 {
        return Err(CodecError::Decode(
            "MP4 avcC uses unsupported 3-byte NAL lengths".to_string(),
        ));
    }
    let sps_count = usize::from(payload[5] & 0x1f);
    if sps_count == 0 || sps_count > 32 {
        return Err(CodecError::Decode(
            "MP4 avcC has an invalid SPS count".to_string(),
        ));
    }
    let mut offset = 6usize;
    let mut sps = Vec::with_capacity(sps_count);
    for _ in 0..sps_count {
        let length_end = offset
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 avcC offset overflows".to_string()))?;
        let length = payload
            .get(offset..length_end)
            .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
            .ok_or_else(|| CodecError::Decode("truncated MP4 avcC SPS length".to_string()))?;
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("MP4 avcC SPS overflows".to_string()))?;
        let body = payload
            .get(length_end..body_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 avcC SPS".to_string()))?;
        if body.is_empty() {
            return Err(CodecError::Decode("empty MP4 avcC SPS".to_string()));
        }
        sps.push(body.to_vec());
        offset = body_end;
    }
    let pps_count = *payload
        .get(offset)
        .ok_or_else(|| CodecError::Decode("truncated MP4 avcC PPS count".to_string()))?;
    let pps_count = usize::from(pps_count);
    if pps_count == 0 || pps_count > 256 {
        return Err(CodecError::Decode(
            "MP4 avcC has an invalid PPS count".to_string(),
        ));
    }
    offset += 1;
    let mut pps = Vec::with_capacity(pps_count);
    for _ in 0..pps_count {
        let length_end = offset
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 avcC offset overflows".to_string()))?;
        let length = payload
            .get(offset..length_end)
            .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
            .ok_or_else(|| CodecError::Decode("truncated MP4 avcC PPS length".to_string()))?;
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("MP4 avcC PPS overflows".to_string()))?;
        let body = payload
            .get(length_end..body_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 avcC PPS".to_string()))?;
        if body.is_empty() {
            return Err(CodecError::Decode("empty MP4 avcC PPS".to_string()));
        }
        pps.push(body.to_vec());
        offset = body_end;
    }
    Ok((
        AvcConfig {
            length_size,
            sps,
            pps,
        },
        offset,
    ))
}

/// Strictly validate a Matroska `avcC` CodecPrivate record (version 1,
/// reserved bits, bounded SPS/PPS counts, no trailing bytes).
pub(crate) fn parse_avc_config_strict(payload: &[u8]) -> Result<AvcConfig, CodecError> {
    if payload.len() < 7 {
        return Err(CodecError::Decode(
            "short Matroska H.264 avcC CodecPrivate".to_string(),
        ));
    }
    if payload[0] != 1 {
        return Err(CodecError::Decode(format!(
            "unsupported Matroska H.264 avcC configuration version {}",
            payload[0]
        )));
    }
    if payload[4] & 0xfc != 0xfc {
        return Err(CodecError::Decode(
            "Matroska H.264 avcC reserved bits are set".to_string(),
        ));
    }
    if payload[5] & 0xe0 != 0xe0 {
        return Err(CodecError::Decode(
            "Matroska H.264 avcC reserved SPS bits are set".to_string(),
        ));
    }
    let (config, consumed) = parse_avc_config_inner(payload)?;
    if consumed != payload.len() {
        return Err(CodecError::Decode(
            "Matroska H.264 avcC has trailing bytes".to_string(),
        ));
    }
    Ok(config)
}

/// Validate a supported H.264 SPS NAL unit and return its display dimensions.
pub(crate) fn validate_h264_sps_nal(nal: &[u8]) -> Result<(u32, u32), CodecError> {
    if nal_type(nal) != 7 {
        return Err(CodecError::Decode(
            "H.264 parameter set is not an SPS".to_string(),
        ));
    }
    let sps = parse_h264_sps(nal)?;
    validate_h264_sps_supported(&sps)?;
    Ok((sps.width, sps.height))
}

/// Convert one AVCC sample into Annex-B NAL units.
pub(crate) fn avcc_sample_to_annex_b(
    sample: &[u8],
    length_size: usize,
    out: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut offset = 0usize;
    while offset < sample.len() {
        let length_end = offset
            .checked_add(length_size)
            .ok_or_else(|| CodecError::Decode("MP4 H.264 sample length overflows".to_string()))?;
        let length_bytes = sample
            .get(offset..length_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 H.264 NAL length".to_string()))?;
        let mut length = 0u32;
        for byte in length_bytes {
            length = (length << 8) | u32::from(*byte);
        }
        let length = usize::try_from(length)
            .map_err(|_| CodecError::Decode("MP4 H.264 NAL length overflows".to_string()))?;
        if length == 0 {
            return Err(CodecError::Decode(
                "MP4 H.264 sample contains an empty NAL".to_string(),
            ));
        }
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("MP4 H.264 NAL overflows".to_string()))?;
        let body = sample
            .get(length_end..body_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 H.264 NAL".to_string()))?;
        write_annex_b_nal(out, body);
        offset = body_end;
    }
    Ok(())
}

fn write_annex_b_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
}

/// Decode an Annex-B stream to RGBA frames at `width` x `height`.
pub(crate) fn decode_stream_to_frames(
    annex_b: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Frame>, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "MP4 H.264 dimensions must be positive".to_string(),
        ));
    }
    if annex_b.len() as u64 > MAX_H264_BYTES {
        return Err(CodecError::Unsupported(
            "MP4 H.264 bitstream exceeds the native size budget".to_string(),
        ));
    }
    if let Some(result) = crate::hardware::try_hardware_decode(
        crate::hardware::HardwareCodec::H264Decode,
        annex_b,
        Some(width),
        Some(height),
    ) {
        if let Ok(frames) = result {
            if !frames.is_empty() {
                return Ok(frames);
            }
        }
    }
    let mut decoder = Decoder::new();
    let yuv_frames = decoder
        .decode_stream_threaded(annex_b, 1)
        .map_err(|error| CodecError::Decode(format!("H.264 decode failed: {error}")))?;
    if yuv_frames.is_empty() {
        return Err(CodecError::Decode(
            "MP4 H.264 stream contains no frames".to_string(),
        ));
    }
    if yuv_frames.len() > MAX_H264_FRAMES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 100000 frames".to_string(),
        ));
    }
    let frame_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("H.264 dimensions overflow".to_string()))?;
    let total = frame_bytes
        .checked_mul(yuv_frames.len() as u64)
        .ok_or_else(|| CodecError::Unsupported("decoded MP4 size overflows".to_string()))?;
    if total > MAX_NATIVE_DECODED_BYTES {
        return Err(CodecError::Unsupported(
            "decoded MP4 exceeds the native size budget".to_string(),
        ));
    }
    let mut frames = Vec::with_capacity(yuv_frames.len());
    for yuv in &yuv_frames {
        frames.push(yuv_to_rgba(yuv, width, height)?);
    }
    Ok(frames)
}

/// Convert one RGBA frame to a 4:2:0 YUV frame at the padded even size.
fn rgba_to_yuv(frame: &Frame, padded_width: usize, padded_height: usize) -> Result<YuvFrame, CodecError> {
    let ([y, u, v], _strides) =
        crate::yuv::rgba_to_yuv420(frame, padded_width, padded_height, "H.264")?;
    Ok(YuvFrame {
        width: padded_width,
        height: padded_height,
        y,
        u,
        v,
    })
}

fn yuv_to_rgba(yuv: &YuvFrame, width: u32, height: u32) -> Result<Frame, CodecError> {
    let chroma_stride = yuv.width / 2;
    crate::yuv::yuv420_to_rgba(
        [yuv.y.as_slice(), yuv.u.as_slice(), yuv.v.as_slice()],
        [yuv.width, chroma_stride, chroma_stride],
        yuv.width,
        yuv.height,
        width,
        height,
        "H.264",
    )
}

/// Encode frames with `rusty_h264` and return AVCC samples plus stream config.
pub(crate) fn encode_h264(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<H264Encoded, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an H.264 MP4 needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "H.264 frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "H.264 quality must be between 1 and 100".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame("H.264 frame is empty".to_string()));
    }
    let padded_width = (width as usize)
        .checked_add(width as usize & 1)
        .ok_or_else(|| CodecError::Unsupported("H.264 width overflows".to_string()))?;
    let padded_height = (height as usize)
        .checked_add(height as usize & 1)
        .ok_or_else(|| CodecError::Unsupported("H.264 height overflows".to_string()))?;
    if padded_width > 16_384 || padded_height > 16_384 {
        return Err(CodecError::Unsupported(
            "H.264 dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "H.264 frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    if let Some(result) = crate::hardware::try_hardware_encode(
        crate::hardware::HardwareCodec::H264Encode,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    ) {
        if let Ok(bytes) = result {
            if !bytes.is_empty() {
                if let Ok(encoded) = h264_encoded_from_annexb(
                    &bytes,
                    frames.len(),
                    padded_width,
                    padded_height,
                ) {
                    return Ok(encoded);
                }
            }
        }
    }
    let qp = (51 - (u32::from(quality) * 50 / 100)) as u8;
    let mut config = EncoderConfig::baseline(padded_width, padded_height);
    config.qp = qp;
    config.gop_size = 250;
    config.min_keyint = 25;
    config.framerate = fps_numerator as f32 / fps_denominator as f32;
    let mut encoder = Encoder::new(config).map_err(|error| CodecError::Encode(error.to_string()))?;
    let mut samples = Vec::with_capacity(frames.len());
    let mut sync_samples = Vec::new();
    let mut sps: Option<Vec<u8>> = None;
    let mut pps: Option<Vec<u8>> = None;
    let process = |bytes: &[u8],
                   samples: &mut Vec<Vec<u8>>,
                   sync_samples: &mut Vec<u32>,
                   sps: &mut Option<Vec<u8>>,
                   pps: &mut Option<Vec<u8>>|
     -> Result<(), CodecError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut sample = Vec::new();
        let mut is_idr = false;
        for nal in split_annex_b(bytes) {
            match nal_type(nal) {
                7 => {
                    if sps.is_none() {
                        *sps = Some(nal.to_vec());
                    }
                }
                8 => {
                    if pps.is_none() {
                        *pps = Some(nal.to_vec());
                    }
                }
                5 => {
                    is_idr = true;
                    write_avcc_nal(&mut sample, nal)?;
                }
                1 | 6 => write_avcc_nal(&mut sample, nal)?,
                9 => {}
                _ => write_avcc_nal(&mut sample, nal)?,
            }
        }
        if sample.is_empty() {
            return Ok(());
        }
        if is_idr {
            let index = u32::try_from(samples.len() + 1)
                .map_err(|_| CodecError::Unsupported("too many H.264 frames".to_string()))?;
            sync_samples.push(index);
        }
        samples.push(sample);
        Ok(())
    };
    for frame in frames {
        let yuv = rgba_to_yuv(frame, padded_width, padded_height)?;
        let bytes = encoder
            .try_encode(&yuv)
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        process(
            &bytes,
            &mut samples,
            &mut sync_samples,
            &mut sps,
            &mut pps,
        )?;
    }
    let flushed = encoder
        .try_flush()
        .map_err(|error| CodecError::Encode(error.to_string()))?;
    process(
        &flushed,
        &mut samples,
        &mut sync_samples,
        &mut sps,
        &mut pps,
    )?;
    if samples.len() != frames.len() {
        return Err(CodecError::Encode(format!(
            "H.264 encoder produced {} sample(s) for {} frame(s)",
            samples.len(),
            frames.len()
        )));
    }
    let sps = sps.ok_or_else(|| CodecError::Encode("H.264 encoder emitted no SPS".to_string()))?;
    let pps = pps.ok_or_else(|| CodecError::Encode("H.264 encoder emitted no PPS".to_string()))?;
    if sps.len() < 4 {
        return Err(CodecError::Encode("H.264 SPS is too short".to_string()));
    }
    if sync_samples.is_empty() {
        return Err(CodecError::Encode(
            "H.264 encoder emitted no IDR frame".to_string(),
        ));
    }
    Ok(H264Encoded {
        samples,
        sync_samples,
        profile: sps[1],
        compatibility: sps[2],
        level: sps[3],
        sps,
        pps,
        padded_width,
        padded_height,
    })
}

/// Convert an Annex-B H.264 access-unit stream from a hardware backend into
/// AVCC samples plus stream configuration. Non-VCL units prefix the next
/// slice so each input frame stays one AVCC sample.
fn h264_encoded_from_annexb(
    annex_b: &[u8],
    expected_frames: usize,
    padded_width: usize,
    padded_height: usize,
) -> Result<H264Encoded, CodecError> {
    let mut samples: Vec<Vec<u8>> = Vec::with_capacity(expected_frames);
    let mut sync_samples = Vec::new();
    let mut sps: Option<Vec<u8>> = None;
    let mut pps: Option<Vec<u8>> = None;
    let mut pending: Vec<&[u8]> = Vec::new();
    let mut current: Option<(Vec<u8>, bool)> = None;
    fn flush_sample(
        current: &mut Option<(Vec<u8>, bool)>,
        samples: &mut Vec<Vec<u8>>,
        sync_samples: &mut Vec<u32>,
    ) -> Result<(), CodecError> {
        if let Some((sample, is_idr)) = current.take() {
            if sample.is_empty() {
                return Err(CodecError::Decode(
                    "hardware H.264 sample is empty".to_string(),
                ));
            }
            if is_idr {
                let index = u32::try_from(samples.len() + 1)
                    .map_err(|_| CodecError::Unsupported("too many H.264 frames".to_string()))?;
                sync_samples.push(index);
            }
            if samples.len() >= MAX_H264_FRAMES {
                return Err(CodecError::Unsupported(
                    "H.264 video has more than 100000 frames".to_string(),
                ));
            }
            samples.push(sample);
        }
        Ok(())
    }
    for nal in split_annex_b(annex_b) {
        match nal_type(nal) {
            7 => {
                if sps.is_none() {
                    sps = Some(nal.to_vec());
                }
            }
            8 => {
                if pps.is_none() {
                    pps = Some(nal.to_vec());
                }
            }
            5 | 1 => {
                flush_sample(&mut current, &mut samples, &mut sync_samples)?;
                let mut sample = Vec::new();
                for prefix in pending.drain(..) {
                    write_avcc_nal(&mut sample, prefix)?;
                }
                write_avcc_nal(&mut sample, nal)?;
                current = Some((sample, nal_type(nal) == 5));
            }
            _ => pending.push(nal),
        }
    }
    flush_sample(&mut current, &mut samples, &mut sync_samples)?;
    if samples.len() != expected_frames {
        return Err(CodecError::Decode(format!(
            "hardware H.264 encoder produced {} sample(s) for {expected_frames} frame(s)",
            samples.len()
        )));
    }
    let sps = sps.ok_or_else(|| CodecError::Decode("hardware H.264 stream has no SPS".to_string()))?;
    let pps = pps.ok_or_else(|| CodecError::Decode("hardware H.264 stream has no PPS".to_string()))?;
    if sps.len() < 4 {
        return Err(CodecError::Decode("hardware H.264 SPS is too short".to_string()));
    }
    if sync_samples.is_empty() {
        return Err(CodecError::Decode(
            "hardware H.264 stream has no IDR frame".to_string(),
        ));
    }
    Ok(H264Encoded {
        samples,
        sync_samples,
        profile: sps[1],
        compatibility: sps[2],
        level: sps[3],
        sps,
        pps,
        padded_width,
        padded_height,
    })
}

fn write_avcc_nal(out: &mut Vec<u8>, nal: &[u8]) -> Result<(), CodecError> {
    let length = u32::try_from(nal.len())
        .map_err(|_| CodecError::Encode("H.264 NAL exceeds 4 GiB".to_string()))?;
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(nal);
    Ok(())
}

/// Build an `avcC` box payload from SPS/PPS and 4-byte sample lengths.
pub(crate) fn build_avcc(encoded: &H264Encoded) -> Result<Vec<u8>, CodecError> {
    let sps_len = u16::try_from(encoded.sps.len())
        .map_err(|_| CodecError::Unsupported("H.264 SPS exceeds 65535 bytes".to_string()))?;
    let pps_len = u16::try_from(encoded.pps.len())
        .map_err(|_| CodecError::Unsupported("H.264 PPS exceeds 65535 bytes".to_string()))?;
    let mut payload = Vec::new();
    payload.push(1);
    payload.push(encoded.profile);
    payload.push(encoded.compatibility);
    payload.push(encoded.level);
    payload.push(0xFC | (AVCC_LENGTH_SIZE as u8 - 1));
    payload.push(0xE0 | 1);
    payload.extend_from_slice(&sps_len.to_be_bytes());
    payload.extend_from_slice(&encoded.sps);
    payload.push(1);
    payload.extend_from_slice(&pps_len.to_be_bytes());
    payload.extend_from_slice(&encoded.pps);
    Ok(payload)
}

/// Split an Annex-B stream into NAL units with strict framing checks.
pub(crate) fn split_annex_b_strict(stream: &[u8]) -> Result<Vec<&[u8]>, CodecError> {
    if stream.is_empty() {
        return Err(CodecError::Decode(
            "empty H.264 Annex-B stream".to_string(),
        ));
    }
    let first = (0..stream.len().saturating_sub(2)).find(|&index| {
        stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1
    });
    let Some(first) = first else {
        return Err(CodecError::Decode(
            "H.264 Annex-B stream has no start codes".to_string(),
        ));
    };
    if stream[..first].iter().any(|&byte| byte != 0) {
        return Err(CodecError::Decode(
            "H.264 Annex-B stream does not begin with a start code".to_string(),
        ));
    }
    let mut nals = Vec::new();
    let mut previous: Option<usize> = None;
    let mut index = first;
    while index + 2 < stream.len() {
        if stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1 {
            if let Some(start) = previous {
                let mut end = index;
                while end > start && stream[end - 1] == 0 {
                    end -= 1;
                }
                if end <= start {
                    return Err(CodecError::Decode(
                        "H.264 Annex-B stream contains an empty NAL unit".to_string(),
                    ));
                }
                nals.push(&stream[start..end]);
                if nals.len() > MAX_H264_NALS {
                    return Err(CodecError::Unsupported(
                        "H.264 stream has too many NAL units".to_string(),
                    ));
                }
            }
            previous = Some(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    if let Some(start) = previous {
        let mut end = stream.len();
        while end > start && stream[end - 1] == 0 {
            end -= 1;
        }
        if end <= start {
            return Err(CodecError::Decode(
                "H.264 Annex-B stream contains an empty NAL unit".to_string(),
            ));
        }
        nals.push(&stream[start..end]);
        if nals.len() > MAX_H264_NALS {
            return Err(CodecError::Unsupported(
                "H.264 stream has too many NAL units".to_string(),
            ));
        }
    }
    if nals.is_empty() {
        return Err(CodecError::Decode(
            "H.264 Annex-B stream contains no NAL units".to_string(),
        ));
    }
    for nal in &nals {
        let forbidden = nal[0] & 0x80 != 0;
        let nal_type = nal[0] & 0x1f;
        if forbidden || nal_type == 0 || nal_type > 23 {
            return Err(CodecError::Decode(
                "H.264 NAL unit header is invalid".to_string(),
            ));
        }
    }
    Ok(nals)
}

fn rbsp_unescape(ebsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ebsp.len());
    let mut zeros = 0usize;
    for &byte in ebsp {
        if zeros >= 2 && byte == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

fn escape_rbsp(rbsp: &[u8], out: &mut Vec<u8>) {
    let mut zeros = 0usize;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 0x03 {
            out.push(0x03);
            zeros = 0;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
}

struct SpsBitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> SpsBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn bit_pos(&self) -> usize {
        self.bit_pos
    }

    fn read_bit(&mut self) -> Result<u32, CodecError> {
        let byte = self
            .data
            .get(self.bit_pos / 8)
            .copied()
            .ok_or_else(|| CodecError::Decode("truncated H.264 SPS".to_string()))?;
        let shift = 7 - (self.bit_pos % 8);
        self.bit_pos += 1;
        Ok(u32::from((byte >> shift) & 1))
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, CodecError> {
        if count > 32 {
            return Err(CodecError::Decode(
                "H.264 SPS bit field is too wide".to_string(),
            ));
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.read_bit()?;
        }
        Ok(value)
    }

    fn read_ue(&mut self) -> Result<u32, CodecError> {
        let mut zeros = 0u32;
        loop {
            let bit = self.read_bit()?;
            if bit == 1 {
                break;
            }
            zeros += 1;
            if zeros > 31 {
                return Err(CodecError::Decode(
                    "invalid H.264 SPS Exp-Golomb code".to_string(),
                ));
            }
        }
        let suffix = if zeros == 0 {
            0u64
        } else {
            u64::from(self.read_bits(zeros)?)
        };
        let value = ((1u64 << zeros) - 1) + suffix;
        u32::try_from(value)
            .map_err(|_| CodecError::Decode("H.264 SPS value overflows".to_string()))
    }

    fn read_se(&mut self) -> Result<i32, CodecError> {
        let code = self.read_ue()?;
        let value = if code % 2 == 1 {
            (i64::from(code) + 1) / 2
        } else {
            -(i64::from(code) / 2)
        };
        i32::try_from(value)
            .map_err(|_| CodecError::Decode("H.264 SPS signed value overflows".to_string()))
    }
}

const H264_HIGH_PROFILE_IDCS: [u8; 13] = [
    100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135,
];

fn skip_scaling_list(reader: &mut SpsBitReader<'_>, size: usize) -> Result<(), CodecError> {
    let mut last_scale: i64 = 8;
    let mut next_scale: i64 = 8;
    for _ in 0..size {
        if next_scale != 0 {
            let delta_scale = i64::from(reader.read_se()?);
            next_scale = (last_scale + delta_scale + 256) % 256;
        }
        if next_scale != 0 {
            last_scale = next_scale;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct H264Sps {
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<(u32, u32)>,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub bit_depth_luma_minus8: u32,
    pub bit_depth_chroma_minus8: u32,
    pub transform_bypass: bool,
    pub mbaff: bool,
    pub vui_present: bool,
    pub vui_flag_bit_pos: usize,
}

pub(crate) fn parse_h264_sps(nal: &[u8]) -> Result<H264Sps, CodecError> {
    if nal.len() < 2 || nal[0] & 0x80 != 0 || nal[0] & 0x1f != 7 {
        return Err(CodecError::Decode(
            "invalid H.264 SPS NAL unit".to_string(),
        ));
    }
    let rbsp = rbsp_unescape(&nal[1..]);
    let mut reader = SpsBitReader::new(&rbsp);
    let profile_idc = reader.read_bits(8)? as u8;
    let _constraints = reader.read_bits(8)?;
    let _level_idc = reader.read_bits(8)?;
    let sps_id = reader.read_ue()?;
    if sps_id > 31 {
        return Err(CodecError::Decode("invalid H.264 SPS id".to_string()));
    }
    let mut chroma_format_idc = 1u32;
    let mut separate_colour_plane = false;
    let mut bit_depth_luma_minus8 = 0u32;
    let mut bit_depth_chroma_minus8 = 0u32;
    let mut transform_bypass = false;
    if H264_HIGH_PROFILE_IDCS.contains(&profile_idc) {
        chroma_format_idc = reader.read_ue()?;
        if chroma_format_idc > 3 {
            return Err(CodecError::Decode(
                "invalid H.264 chroma_format_idc".to_string(),
            ));
        }
        if chroma_format_idc == 3 {
            separate_colour_plane = reader.read_bit()? != 0;
        }
        bit_depth_luma_minus8 = reader.read_ue()?;
        bit_depth_chroma_minus8 = reader.read_ue()?;
        if bit_depth_luma_minus8 > 8 || bit_depth_chroma_minus8 > 8 {
            return Err(CodecError::Decode(
                "invalid H.264 bit depth in SPS".to_string(),
            ));
        }
        transform_bypass = reader.read_bit()? != 0;
        if reader.read_bit()? != 0 {
            let lists = if chroma_format_idc != 3 { 8 } else { 12 };
            for list in 0..lists {
                if reader.read_bit()? != 0 {
                    let size = if list < 6 { 16 } else { 64 };
                    skip_scaling_list(&mut reader, size)?;
                }
            }
        }
    }
    let log2_max_frame_num_minus4 = reader.read_ue()?;
    if log2_max_frame_num_minus4 > 12 {
        return Err(CodecError::Decode(
            "invalid H.264 log2_max_frame_num".to_string(),
        ));
    }
    match reader.read_ue()? {
        0 => {
            if reader.read_ue()? > 12 {
                return Err(CodecError::Decode(
                    "invalid H.264 log2_max_pic_order_cnt_lsb".to_string(),
                ));
            }
        }
        1 => {
            let _delta_pic_order_always_zero = reader.read_bit()?;
            let _offset_for_non_ref_pic = reader.read_se()?;
            let _offset_for_top_to_bottom = reader.read_se()?;
            let cycle = reader.read_ue()?;
            if cycle > 255 {
                return Err(CodecError::Decode(
                    "invalid H.264 POC cycle".to_string(),
                ));
            }
            for _ in 0..cycle {
                let _ = reader.read_se()?;
            }
        }
        2 => {}
        _ => {
            return Err(CodecError::Decode(
                "invalid H.264 pic_order_cnt_type".to_string(),
            ));
        }
    }
    let max_num_ref_frames = reader.read_ue()?;
    if max_num_ref_frames > 64 {
        return Err(CodecError::Decode(
            "invalid H.264 max_num_ref_frames".to_string(),
        ));
    }
    let _gaps_in_frame_num_allowed = reader.read_bit()?;
    let pic_width_in_mbs_minus1 = reader.read_ue()?;
    let pic_height_in_map_units_minus1 = reader.read_ue()?;
    let frame_mbs_only = reader.read_bit()? != 0;
    let mut mbaff = false;
    if !frame_mbs_only {
        mbaff = reader.read_bit()? != 0;
    }
    let _direct_8x8_inference = reader.read_bit()?;
    let (crop_left, crop_right, crop_top, crop_bottom) = if reader.read_bit()? != 0 {
        (
            u64::from(reader.read_ue()?),
            u64::from(reader.read_ue()?),
            u64::from(reader.read_ue()?),
            u64::from(reader.read_ue()?),
        )
    } else {
        (0, 0, 0, 0)
    };
    let width_mbs = u64::from(pic_width_in_mbs_minus1) + 1;
    let map_units = u64::from(pic_height_in_map_units_minus1) + 1;
    let height_mbs = if frame_mbs_only {
        map_units
    } else {
        map_units.checked_mul(2).ok_or_else(|| {
            CodecError::Unsupported("H.264 dimensions overflow".to_string())
        })?
    };
    let coded_width = width_mbs
        .checked_mul(16)
        .ok_or_else(|| CodecError::Unsupported("H.264 dimensions overflow".to_string()))?;
    let coded_height = height_mbs
        .checked_mul(16)
        .ok_or_else(|| CodecError::Unsupported("H.264 dimensions overflow".to_string()))?;
    if coded_width == 0
        || coded_height == 0
        || coded_width > u64::from(MAX_H264_DIMENSION)
        || coded_height > u64::from(MAX_H264_DIMENSION)
    {
        return Err(CodecError::Unsupported(format!(
            "H.264 dimensions exceed the {MAX_H264_DIMENSION} pixel limit"
        )));
    }
    let (crop_unit_x, crop_unit_y) = match chroma_format_idc {
        0 => (1u64, if frame_mbs_only { 1 } else { 2 }),
        1 => (2u64, if frame_mbs_only { 2 } else { 4 }),
        2 => (2u64, if frame_mbs_only { 1 } else { 2 }),
        _ => (1u64, if frame_mbs_only { 1 } else { 2 }),
    };
    let crop_x = crop_left
        .checked_add(crop_right)
        .and_then(|total| total.checked_mul(crop_unit_x))
        .ok_or_else(|| CodecError::Decode("H.264 SPS crop window overflows".to_string()))?;
    let crop_y = crop_top
        .checked_add(crop_bottom)
        .and_then(|total| total.checked_mul(crop_unit_y))
        .ok_or_else(|| CodecError::Decode("H.264 SPS crop window overflows".to_string()))?;
    if crop_x >= coded_width || crop_y >= coded_height {
        return Err(CodecError::Decode(
            "H.264 SPS crop window is invalid".to_string(),
        ));
    }
    let width = u32::try_from(coded_width - crop_x)
        .map_err(|_| CodecError::Unsupported("H.264 width overflows".to_string()))?;
    let height = u32::try_from(coded_height - crop_y)
        .map_err(|_| CodecError::Unsupported("H.264 height overflows".to_string()))?;
    if width == 0 || height == 0 || width > MAX_H264_DIMENSION || height > MAX_H264_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "H.264 dimensions exceed the {MAX_H264_DIMENSION} pixel limit"
        )));
    }
    let vui_flag_bit_pos = reader.bit_pos();
    let vui_present = reader.read_bit()? != 0;
    let mut frame_rate = None;
    if vui_present {
        if reader.read_bit()? != 0 {
            let aspect_ratio_idc = reader.read_bits(8)?;
            if aspect_ratio_idc == 255 {
                let _ = reader.read_bits(16)?;
                let _ = reader.read_bits(16)?;
            }
        }
        if reader.read_bit()? != 0 {
            let _ = reader.read_bit()?;
        }
        if reader.read_bit()? != 0 {
            let _ = reader.read_bits(3)?;
            let _ = reader.read_bit()?;
            if reader.read_bit()? != 0 {
                let _ = reader.read_bits(24)?;
            }
        }
        if reader.read_bit()? != 0 {
            let _ = reader.read_ue()?;
            let _ = reader.read_ue()?;
        }
        if reader.read_bit()? != 0 {
            let num_units_in_tick = reader.read_bits(32)?;
            let time_scale = reader.read_bits(32)?;
            let _fixed_frame_rate = reader.read_bit()?;
            if num_units_in_tick != 0 && time_scale != 0 {
                frame_rate = crate::media::reduce_rate(
                    u128::from(time_scale),
                    u128::from(num_units_in_tick) * 2,
                );
            }
        }
    }
    Ok(H264Sps {
        width,
        height,
        frame_rate,
        chroma_format_idc,
        separate_colour_plane,
        bit_depth_luma_minus8,
        bit_depth_chroma_minus8,
        transform_bypass,
        mbaff,
        vui_present,
        vui_flag_bit_pos,
    })
}

fn validate_h264_sps_supported(sps: &H264Sps) -> Result<(), CodecError> {
    if sps.chroma_format_idc != 1 || sps.separate_colour_plane {
        return Err(CodecError::Unsupported(format!(
            "H.264 chroma_format_idc {} is not supported for RGBA output",
            sps.chroma_format_idc
        )));
    }
    if sps.bit_depth_luma_minus8 != 0 || sps.bit_depth_chroma_minus8 != 0 {
        return Err(CodecError::Unsupported(format!(
            "H.264 bit depth {} is not supported for RGBA output",
            8 + sps.bit_depth_luma_minus8.max(sps.bit_depth_chroma_minus8)
        )));
    }
    if sps.transform_bypass {
        return Err(CodecError::Unsupported(
            "H.264 transform bypass is not supported for RGBA output".to_string(),
        ));
    }
    if sps.mbaff {
        return Err(CodecError::Unsupported(
            "H.264 MBAFF interlaced streams are not supported".to_string(),
        ));
    }
    Ok(())
}

fn parse_first_sps(nals: &[&[u8]]) -> Result<H264Sps, CodecError> {
    for nal in nals {
        if nal_type(nal) == 7 {
            return parse_h264_sps(nal);
        }
    }
    Err(CodecError::Decode(
        "H.264 stream is missing its SPS".to_string(),
    ))
}

fn require_h264_pps(nals: &[&[u8]]) -> Result<(), CodecError> {
    let mut found = false;
    for nal in nals {
        if nal_type(nal) == 8 {
            if nal.len() < 2 {
                return Err(CodecError::Decode(
                    "H.264 PPS NAL is truncated".to_string(),
                ));
            }
            found = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(CodecError::Decode(
            "H.264 stream is missing its PPS".to_string(),
        ))
    }
}

pub(crate) fn build_dimension_sei(width: u32, height: u32) -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(&H264_DIMENSION_SEI_MAGIC);
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    let mut rbsp = Vec::with_capacity(2 + payload.len() + 1);
    rbsp.push(0x05);
    rbsp.push(payload.len() as u8);
    rbsp.extend_from_slice(&payload);
    rbsp.push(0x80);
    let mut nal = Vec::with_capacity(rbsp.len() + 2);
    nal.push(0x06);
    escape_rbsp(&rbsp, &mut nal);
    nal
}

fn parse_dimension_sei(nals: &[&[u8]]) -> Result<Option<(u32, u32)>, CodecError> {
    let mut found = None;
    for nal in nals {
        if nal_type(nal) != 6 {
            continue;
        }
        let rbsp = rbsp_unescape(&nal[1..]);
        let mut offset = 0usize;
        while offset < rbsp.len() {
            let mut payload_type = 0usize;
            loop {
                let Some(&byte) = rbsp.get(offset) else {
                    return Err(CodecError::Decode(
                        "truncated H.264 SEI payload type".to_string(),
                    ));
                };
                offset += 1;
                payload_type = payload_type
                    .checked_add(usize::from(byte))
                    .ok_or_else(|| {
                        CodecError::Decode("H.264 SEI payload type overflows".to_string())
                    })?;
                if byte != 0xff {
                    break;
                }
            }
            let mut payload_size = 0usize;
            loop {
                let Some(&byte) = rbsp.get(offset) else {
                    return Err(CodecError::Decode(
                        "truncated H.264 SEI payload size".to_string(),
                    ));
                };
                offset += 1;
                payload_size = payload_size
                    .checked_add(usize::from(byte))
                    .ok_or_else(|| {
                        CodecError::Decode("H.264 SEI payload size overflows".to_string())
                    })?;
                if byte != 0xff {
                    break;
                }
            }
            let payload_end = offset.checked_add(payload_size).ok_or_else(|| {
                CodecError::Decode("H.264 SEI payload overflows".to_string())
            })?;
            let payload = rbsp.get(offset..payload_end).ok_or_else(|| {
                CodecError::Decode("truncated H.264 SEI payload".to_string())
            })?;
            if payload_type == 5 && payload.starts_with(&H264_DIMENSION_SEI_MAGIC) {
                if payload.len() != H264_DIMENSION_SEI_MAGIC.len() + 8 {
                    return Err(CodecError::Decode(
                        "invalid NinoCut H.264 dimension SEI payload".to_string(),
                    ));
                }
                let width =
                    u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
                let height =
                    u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
                if width == 0
                    || height == 0
                    || width > MAX_H264_DIMENSION
                    || height > MAX_H264_DIMENSION
                {
                    return Err(CodecError::Decode(
                        "NinoCut H.264 dimension SEI has invalid dimensions".to_string(),
                    ));
                }
                found = Some((width, height));
            }
            offset = payload_end;
            if offset >= rbsp.len() {
                break;
            }
            if (rbsp[offset] == 0x80 || rbsp[offset] == 0)
                && rbsp
                    .get(offset + 1..)
                    .is_some_and(|rest| rest.iter().all(|&byte| byte == 0))
            {
                break;
            }
        }
    }
    Ok(found)
}

fn h264_visible_dimensions(
    nals: &[&[u8]],
    sps: &H264Sps,
) -> Result<(u32, u32), CodecError> {
    match parse_dimension_sei(nals)? {
        Some((width, height)) => {
            if width > sps.width || height > sps.height {
                return Err(CodecError::Decode(
                    "NinoCut H.264 dimension SEI exceeds the visible SPS dimensions"
                        .to_string(),
                ));
            }
            Ok((width, height))
        }
        None => Ok((sps.width, sps.height)),
    }
}

fn count_h264_pictures(nals: &[&[u8]]) -> Result<u64, CodecError> {
    let mut count = 0u64;
    for nal in nals {
        let nal_type = nal_type(nal);
        if nal_type == 1 || nal_type == 5 {
            if nal.len() < 2 {
                return Err(CodecError::Decode(
                    "H.264 slice NAL is truncated".to_string(),
                ));
            }
            if nal[1] & 0x80 != 0 {
                count += 1;
                if count > MAX_H264_FRAMES as u64 {
                    return Err(CodecError::Unsupported(
                        "H.264 stream has more than 100000 pictures".to_string(),
                    ));
                }
            }
        }
    }
    Ok(count)
}

struct BitWriterLite {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriterLite {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
        }
    }

    fn push_bit(&mut self, bit: bool) {
        if self.bit_len % 8 == 0 {
            self.bytes.push(0);
        }
        if bit {
            let index = self.bit_len / 8;
            self.bytes[index] |= 0x80 >> (self.bit_len % 8);
        }
        self.bit_len += 1;
    }

    fn push_bits(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            self.push_bit(((value >> shift) & 1) != 0);
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub(crate) fn inject_vui_timing(sps_nal: &[u8], fps_num: u32, fps_den: u32) -> Result<Vec<u8>, CodecError> {
    let sps = parse_h264_sps(sps_nal)?;
    if sps.vui_present {
        return Ok(sps_nal.to_vec());
    }
    let Some((frame_num, frame_den)) =
        crate::media::reduce_rate(u128::from(fps_num), u128::from(fps_den))
    else {
        return Err(CodecError::Encode(
            "H.264 frame rate must be greater than zero".to_string(),
        ));
    };
    let Some(time_scale) = frame_num.checked_mul(2) else {
        return Err(CodecError::Unsupported(
            "H.264 frame rate is too large for VUI timing".to_string(),
        ));
    };
    let rbsp = rbsp_unescape(&sps_nal[1..]);
    let total_bits = rbsp
        .len()
        .checked_mul(8)
        .ok_or_else(|| CodecError::Unsupported("H.264 SPS size overflows".to_string()))?;
    if sps.vui_flag_bit_pos >= total_bits {
        return Err(CodecError::Decode("H.264 SPS is truncated".to_string()));
    }
    let mut writer = BitWriterLite::new();
    for bit_index in 0..sps.vui_flag_bit_pos {
        let bit = (rbsp[bit_index / 8] >> (7 - (bit_index % 8))) & 1 != 0;
        writer.push_bit(bit);
    }
    writer.push_bit(true);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(true);
    writer.push_bits(frame_den, 32);
    writer.push_bits(time_scale, 32);
    writer.push_bit(true);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(false);
    writer.push_bit(true);
    while writer.bit_len % 8 != 0 {
        writer.push_bit(false);
    }
    let new_rbsp = writer.finish();
    let mut nal = Vec::with_capacity(new_rbsp.len() + 2);
    nal.push(sps_nal[0]);
    escape_rbsp(&new_rbsp, &mut nal);
    let reparsed = parse_h264_sps(&nal)?;
    if reparsed.width != sps.width
        || reparsed.height != sps.height
        || reparsed.frame_rate != Some((frame_num, frame_den))
    {
        return Err(CodecError::Encode(
            "injected H.264 VUI timing did not round-trip".to_string(),
        ));
    }
    Ok(nal)
}

fn append_start_code_nal(
    out: &mut Vec<u8>,
    nal: &[u8],
    total: &mut u64,
) -> Result<(), CodecError> {
    let added = (4 + nal.len()) as u64;
    *total = total
        .checked_add(added)
        .ok_or_else(|| CodecError::Unsupported("H.264 output size overflows".to_string()))?;
    if *total > MAX_H264_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 stream exceeds the native size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn append_avcc_sample_annexb(
    out: &mut Vec<u8>,
    sample: &[u8],
    length_size: usize,
    total: &mut u64,
) -> Result<(), CodecError> {
    let mut offset = 0usize;
    while offset < sample.len() {
        let length_end = offset
            .checked_add(length_size)
            .ok_or_else(|| CodecError::Encode("H.264 sample length overflows".to_string()))?;
        let length_bytes = sample.get(offset..length_end).ok_or_else(|| {
            CodecError::Encode("truncated H.264 sample NAL length".to_string())
        })?;
        let mut length = 0u32;
        for byte in length_bytes {
            length = (length << 8) | u32::from(*byte);
        }
        let length = length as usize;
        if length == 0 {
            return Err(CodecError::Encode(
                "H.264 sample contains an empty NAL".to_string(),
            ));
        }
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Encode("H.264 NAL length overflows".to_string()))?;
        let body = sample.get(length_end..body_end).ok_or_else(|| {
            CodecError::Encode("truncated H.264 sample NAL".to_string())
        })?;
        append_start_code_nal(out, body, total)?;
        offset = body_end;
    }
    Ok(())
}

fn validate_hardware_h264_frames(frames: &[Frame]) -> Result<(), CodecError> {
    if frames.len() > MAX_H264_FRAMES {
        return Err(CodecError::Unsupported(
            "H.264 stream has more than 100000 frames".to_string(),
        ));
    }
    let mut total = 0u64;
    for frame in frames {
        if frame.width() > MAX_H264_DIMENSION || frame.height() > MAX_H264_DIMENSION {
            return Err(CodecError::Unsupported(
                "H.264 frame dimensions exceed the 16384 pixel limit".to_string(),
            ));
        }
        total = total
            .checked_add(frame.rgba().len() as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded H.264 size overflows".to_string()))?;
        if total > MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded H.264 exceeds the native size budget".to_string(),
            ));
        }
    }
    Ok(())
}

fn map_h264_decode_error(error: rusty_h264::DecodeError) -> CodecError {
    match error {
        rusty_h264::DecodeError::Unsupported(message) => CodecError::Unsupported(format!(
            "H.264 decode: unsupported coding tool: {message}"
        )),
        other => CodecError::Decode(format!("H.264 decode failed: {other}")),
    }
}

/// Heuristic prefix detection for an H.264 Annex-B stream: start codes with
/// valid NAL headers, a parseable baseline/high 4:2:0 SPS, and a PPS NAL.
pub(crate) fn looks_like_h264_annexb(prefix: &[u8]) -> bool {
    if prefix.len() < 5 {
        return false;
    }
    let Some(first) = (0..prefix.len().saturating_sub(2)).find(|&index| {
        prefix[index] == 0 && prefix[index + 1] == 0 && prefix[index + 2] == 1
    }) else {
        return false;
    };
    if prefix[..first].iter().any(|&byte| byte != 0) {
        return false;
    }
    let mut nals: Vec<&[u8]> = Vec::new();
    let mut previous: Option<usize> = None;
    let mut index = first;
    while index + 2 < prefix.len() {
        if prefix[index] == 0 && prefix[index + 1] == 0 && prefix[index + 2] == 1 {
            if let Some(start) = previous {
                let mut end = index;
                while end > start && prefix[end - 1] == 0 {
                    end -= 1;
                }
                if end <= start {
                    return false;
                }
                nals.push(&prefix[start..end]);
            }
            previous = Some(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    if let Some(start) = previous {
        let mut end = prefix.len();
        while end > start && prefix[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            nals.push(&prefix[start..end]);
        }
    }
    if nals.is_empty() {
        return false;
    }
    let mut has_sps = false;
    let mut has_pps = false;
    for nal in nals {
        let forbidden = nal[0] & 0x80 != 0;
        let nal_type = nal[0] & 0x1f;
        if forbidden || nal_type == 0 || nal_type > 23 {
            return false;
        }
        if nal_type == 7 {
            if parse_h264_sps(nal).is_err() {
                return false;
            }
            has_sps = true;
        } else if nal_type == 8 {
            if nal.len() < 2 {
                return false;
            }
            has_pps = true;
        }
    }
    has_sps && has_pps
}

/// Probe H.264 Annex-B metadata without decoding picture data.
pub(crate) fn probe_h264(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty H.264 stream".to_string()));
    }
    if bytes.len() as u64 > MAX_H264_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 bitstream exceeds the native size budget".to_string(),
        ));
    }
    let nals = split_annex_b_strict(bytes)?;
    let sps = parse_first_sps(&nals)?;
    validate_h264_sps_supported(&sps)?;
    require_h264_pps(&nals)?;
    let (width, height) = h264_visible_dimensions(&nals, &sps)?;
    let frame_count = count_h264_pictures(&nals)?;
    let frame_rate = sps.frame_rate;
    let duration_ms = frame_rate.and_then(|(num, den)| {
        if num == 0 || frame_count == 0 {
            return None;
        }
        let ticks = u128::from(frame_count).checked_mul(u128::from(den))?;
        crate::media::ticks_to_ms(ticks, u64::from(num))
    });
    let mut info = MediaInfo::empty(ContainerFormat::H264);
    info.width = Some(width);
    info.height = Some(height);
    info.frame_rate = frame_rate;
    info.frame_count = Some(frame_count);
    info.duration_ms = duration_ms;
    info.has_video = true;
    info.video_codec = Some("h264".to_string());
    Ok(info)
}

/// Encode RGBA frames as a deterministic H.264 Constrained Baseline Annex-B
/// elementary stream (SPS/PPS prepended, 4-byte start codes, IDR/non-IDR
/// access units).
///
/// `quality` is between 1 and 100 (higher is better). Frames must all share
/// the same dimensions; output is bounded to 100000 frames, 16384 pixels per
/// axis, and 1 GiB. Odd dimensions are padded to even for 4:2:0 encoding and
/// carried in a NinoCut dimension SEI so decoding crops back to the original
/// size.
pub fn encode_h264_annexb(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    let access_units = encode_h264_access_units(frames, fps_num, fps_den, quality)?;
    let mut out = access_units.parameter_sets;
    let mut total = out.len() as u64;
    for access_unit in &access_units.access_units {
        let added = access_unit.len() as u64;
        total = total
            .checked_add(added)
            .ok_or_else(|| CodecError::Unsupported("H.264 output size overflows".to_string()))?;
        if total > MAX_H264_BYTES {
            return Err(CodecError::Unsupported(
                "H.264 stream exceeds the native size budget".to_string(),
            ));
        }
        out.extend_from_slice(access_unit);
    }
    Ok(out)
}

/// Encoded Annex-B parameter sets and one Annex-B access unit per frame,
/// used by container muxers such as MPEG-TS.
pub(crate) struct H264AccessUnits {
    /// Annex-B SPS, PPS, and optional odd-dimension SEI.
    pub parameter_sets: Vec<u8>,
    /// Annex-B access units in decode/display order (no parameter sets).
    pub access_units: Vec<Vec<u8>>,
    /// 1-based indices of IDR access units.
    pub sync_samples: Vec<u32>,
}

pub(crate) fn encode_h264_access_units(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    quality: u8,
) -> Result<H264AccessUnits, CodecError> {
    if frames.len() > MAX_H264_FRAMES {
        return Err(CodecError::Unsupported(
            "H.264 stream has more than 100000 frames".to_string(),
        ));
    }
    let encoded = encode_h264(frames, fps_num, fps_den, quality)?;
    let width = frames
        .first()
        .ok_or_else(|| {
            CodecError::InvalidFrame("an H.264 stream needs at least one frame".to_string())
        })?
        .width();
    let height = frames[0].height();
    let sps = inject_vui_timing(&encoded.sps, fps_num, fps_den)
        .unwrap_or_else(|_| encoded.sps.clone());
    let mut parameter_sets = Vec::new();
    let mut total = 0u64;
    append_start_code_nal(&mut parameter_sets, &sps, &mut total)?;
    append_start_code_nal(&mut parameter_sets, &encoded.pps, &mut total)?;
    if width != encoded.padded_width as u32 || height != encoded.padded_height as u32 {
        let sei = build_dimension_sei(width, height);
        append_start_code_nal(&mut parameter_sets, &sei, &mut total)?;
    }
    let mut access_units = Vec::with_capacity(encoded.samples.len());
    for sample in &encoded.samples {
        let mut access_unit = Vec::new();
        append_avcc_sample_annexb(&mut access_unit, sample, AVCC_LENGTH_SIZE, &mut total)?;
        access_units.push(access_unit);
    }
    Ok(H264AccessUnits {
        parameter_sets,
        access_units,
        sync_samples: encoded.sync_samples,
    })
}

/// Decode an H.264 Annex-B elementary stream to RGBA frames.
pub fn decode_h264_annexb(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode(
            "empty H.264 Annex-B stream".to_string(),
        ));
    }
    if bytes.len() as u64 > MAX_H264_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 bitstream exceeds the native size budget".to_string(),
        ));
    }
    let nals = split_annex_b_strict(bytes)?;
    let sps = parse_first_sps(&nals)?;
    validate_h264_sps_supported(&sps)?;
    require_h264_pps(&nals)?;
    let (width, height) = h264_visible_dimensions(&nals, &sps)?;
    let _ = count_h264_pictures(&nals)?;
    if let Some(result) = crate::hardware::try_hardware_decode(
        crate::hardware::HardwareCodec::H264Decode,
        bytes,
        Some(width),
        Some(height),
    ) {
        if let Ok(frames) = result {
            if !frames.is_empty() && validate_hardware_h264_frames(&frames).is_ok() {
                return Ok(frames);
            }
        }
    }
    let mut decoder = Decoder::new();
    let yuv_frames = decoder
        .decode_stream_threaded(bytes, 1)
        .map_err(map_h264_decode_error)?;
    if yuv_frames.is_empty() {
        return Err(CodecError::Decode(
            "H.264 stream contains no frames".to_string(),
        ));
    }
    if yuv_frames.len() > MAX_H264_FRAMES {
        return Err(CodecError::Unsupported(
            "H.264 stream has more than 100000 frames".to_string(),
        ));
    }
    let frame_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("H.264 dimensions overflow".to_string()))?;
    let total = frame_bytes
        .checked_mul(yuv_frames.len() as u64)
        .ok_or_else(|| CodecError::Unsupported("decoded H.264 size overflows".to_string()))?;
    if total > MAX_NATIVE_DECODED_BYTES {
        return Err(CodecError::Unsupported(
            "decoded H.264 exceeds the native size budget".to_string(),
        ));
    }
    let mut expected_dims: Option<(usize, usize)> = None;
    let mut frames = Vec::with_capacity(yuv_frames.len());
    for yuv in &yuv_frames {
        if yuv.width == 0
            || yuv.height == 0
            || yuv.width > MAX_H264_DIMENSION as usize
            || yuv.height > MAX_H264_DIMENSION as usize
            || yuv.width % 2 != 0
            || yuv.height % 2 != 0
        {
            return Err(CodecError::Decode(
                "H.264 decoder returned invalid frame dimensions".to_string(),
            ));
        }
        let dims = (yuv.width, yuv.height);
        if let Some(expected) = expected_dims {
            if expected != dims {
                return Err(CodecError::Decode(
                    "H.264 stream changed dimensions mid-stream".to_string(),
                ));
            }
        } else {
            expected_dims = Some(dims);
        }
        frames.push(yuv_to_rgba(yuv, width, height)?);
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::{decode_stream_to_frames, encode_h264, parse_avc_config};
    use crate::Frame;

    #[test]
    fn h264_round_trips_frames_within_color_tolerance() {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..16usize {
            for x in 0..16usize {
                let index = (y * 16 + x) * 4;
                let block_x = x / 2;
                let block_y = y / 2;
                pixels[index] = (block_x * 32) as u8;
                pixels[index + 1] = (block_y * 32) as u8;
                pixels[index + 2] = if (block_x + block_y) % 2 == 0 { 224 } else { 32 };
                pixels[index + 3] = 255;
            }
        }
        let frame = Frame::new(16, 16, pixels).unwrap();
        let encoded = encode_h264(&[frame.clone(), frame.clone()], 30, 1, 85).unwrap();
        assert_eq!(encoded.samples.len(), 2);
        assert_eq!(encoded.sync_samples, vec![1]);
        let config = parse_avc_config(&build_avcc_for_test(&encoded)).unwrap();
        assert_eq!(config.length_size, 4);
        assert_eq!(config.sps.len(), 1);
        let mut annex_b = Vec::new();
        for sps in &config.sps {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(sps);
        }
        for pps in &config.pps {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(pps);
        }
        for sample in &encoded.samples {
            super::avcc_sample_to_annex_b(sample, 4, &mut annex_b).unwrap();
        }
        let decoded = decode_stream_to_frames(&annex_b, 16, 16).unwrap();
        assert_eq!(decoded.len(), 2);
        let original = frame.rgba();
        let output = decoded[0].rgba();
        for (left, right) in original.chunks_exact(4).zip(output.chunks_exact(4)) {
            for channel in 0..3 {
                assert!(
                    (i32::from(left[channel]) - i32::from(right[channel])).abs() <= 12,
                    "channel mismatch: {left:?} vs {right:?}"
                );
            }
        }
    }

    fn build_avcc_for_test(encoded: &super::H264Encoded) -> Vec<u8> {
        super::build_avcc(encoded).unwrap()
    }

    #[test]
    fn h264_rejects_malformed_avcc() {
        assert!(parse_avc_config(&[]).is_err());
        assert!(parse_avc_config(&[1, 0x42, 0, 30, 0xFF, 0xE0]).is_err());
    }

    #[test]
    fn h264_hardware_dispatch_uses_mock_and_falls_back_cleanly() {
        use crate::hardware::test_support::{
            reset_mock, set_mock_encode_bytes, set_mock_frames, set_mock_mode, MockMode,
        };
        reset_mock();
        let frame = Frame::new(16, 16, vec![40u8; 16 * 16 * 4]).unwrap();
        let frames = vec![frame.clone(), frame];
        let software = encode_h264(&frames, 30, 1, 85).unwrap();
        let mut annex_b = Vec::new();
        for nal in [&software.sps, &software.pps] {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(nal);
        }
        for sample in &software.samples {
            super::avcc_sample_to_annex_b(sample, 4, &mut annex_b).unwrap();
        }
        let software_decoded = decode_stream_to_frames(&annex_b, 16, 16).unwrap();

        set_mock_mode(MockMode::Failure);
        let fallback_encoded = encode_h264(&frames, 30, 1, 85).unwrap();
        assert_eq!(fallback_encoded.samples, software.samples);
        assert_eq!(fallback_encoded.sps, software.sps);
        assert_eq!(fallback_encoded.pps, software.pps);
        assert_eq!(
            decode_stream_to_frames(&annex_b, 16, 16).unwrap(),
            software_decoded,
            "hardware failure must fall back to byte-identical software output"
        );

        let mock_frame = Frame::new(2, 2, vec![9u8; 16]).unwrap();
        set_mock_mode(MockMode::Success);
        set_mock_frames(Some(vec![mock_frame.clone()]));
        assert_eq!(
            decode_stream_to_frames(&annex_b, 16, 16).unwrap(),
            vec![mock_frame],
            "mock hardware decode must take the dispatch path"
        );
        set_mock_encode_bytes(Some(annex_b.clone()));
        let hardware_encoded = encode_h264(&frames, 30, 1, 85).unwrap();
        assert_eq!(hardware_encoded.samples, software.samples);
        assert_eq!(hardware_encoded.sps, software.sps);
        assert_eq!(hardware_encoded.pps, software.pps);
        assert_eq!(hardware_encoded.sync_samples, software.sync_samples);
        reset_mock();
    }

    #[test]
    fn raw_h264_hardware_dispatch_uses_mock_and_falls_back_cleanly() {
        use crate::hardware::test_support::{
            reset_mock, set_mock_encode_bytes, set_mock_frames, set_mock_mode, MockMode,
        };
        reset_mock();
        let frame = Frame::new(16, 16, vec![80u8; 16 * 16 * 4]).unwrap();
        let frames = vec![frame.clone(), frame];
        let software = super::encode_h264_annexb(&frames, 30, 1, 80).unwrap();
        let software_decoded = super::decode_h264_annexb(&software).unwrap();

        set_mock_mode(MockMode::Failure);
        assert_eq!(
            super::encode_h264_annexb(&frames, 30, 1, 80).unwrap(),
            software,
            "hardware encode failure must fall back to byte-identical software output"
        );
        assert_eq!(
            super::decode_h264_annexb(&software).unwrap(),
            software_decoded,
            "hardware decode failure must fall back to software output"
        );

        let mock_frame = Frame::new(2, 2, vec![13u8; 16]).unwrap();
        set_mock_mode(MockMode::Success);
        set_mock_frames(Some(vec![mock_frame.clone()]));
        assert_eq!(
            super::decode_h264_annexb(&software).unwrap(),
            vec![mock_frame],
            "mock hardware decode must take the dispatch path"
        );
        set_mock_encode_bytes(Some(software.clone()));
        assert_eq!(
            super::encode_h264_annexb(&frames, 30, 1, 80).unwrap(),
            software,
            "mock hardware encode must normalize to the same Annex-B stream"
        );
        reset_mock();
        assert_eq!(super::encode_h264_annexb(&frames, 30, 1, 80).unwrap(), software);
    }
}