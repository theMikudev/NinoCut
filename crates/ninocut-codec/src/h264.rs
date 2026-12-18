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

use rusty_h264::{Decoder, Encoder, EncoderConfig, YuvFrame};

use crate::{CodecError, Frame};

const MAX_H264_FRAMES: usize = 100_000;
const MAX_H264_DECODED_BYTES: u64 = 1024 * 1024 * 1024;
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
    Ok(AvcConfig {
        length_size,
        sps,
        pps,
    })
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
    if annex_b.len() as u64 > MAX_H264_DECODED_BYTES {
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
    if total > MAX_H264_DECODED_BYTES {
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
}