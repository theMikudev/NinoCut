//! Standard IVF container mux/demux shared by the native VP8 and AV1 codecs.
//!
//! The IVF file format is a 32-byte little-endian header starting with the
//! ASCII signature `DKIF`, version 0, a header length of 32, a FourCC
//! (`VP80` for VP8, `AV01` for AV1), 16-bit width and height, a 32-bit
//! timebase denominator, a 32-bit timebase numerator, a 32-bit frame count,
//! and 32 reserved bits. Each frame is preceded by a 12-byte header containing
//! the little-endian payload size and a 64-bit presentation timestamp in
//! timebase units.
//!
//! This module validates magic bytes, header fields, truncation, frame counts,
//! dimensions, and size budgets. All parsing is total and bounded; malformed
//! input produces typed errors and never panics.

use crate::media::{reduce_rate, ticks_to_ms};
use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum number of frames/packets accepted in one native video stream.
pub(crate) const MAX_FRAMES: usize = 100_000;
/// Maximum coded or declared width/height in pixels.
pub(crate) const MAX_DIMENSION: u32 = 16_384;
/// Maximum pixels per frame (64 megapixels).
pub(crate) const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum encoded stream size (512 MiB).
pub(crate) const MAX_ENCODED_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum total decoded RGBA output size (8 GiB, shared native video budget).
pub(crate) const MAX_DECODED_BYTES: u64 = crate::MAX_NATIVE_DECODED_BYTES;

/// IVF FourCC for VP8 bitstreams.
pub(crate) const IVF_FOURCC_VP8: [u8; 4] = *b"VP80";
/// IVF FourCC for AV1 bitstreams.
pub(crate) const IVF_FOURCC_AV1: [u8; 4] = *b"AV01";

const IVF_HEADER_LEN: usize = 32;
const IVF_FRAME_HEADER_LEN: usize = 12;
const IVF_SIGNATURE: [u8; 4] = *b"DKIF";

/// Parsed IVF header metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IvfHeader {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps_numerator: u32,
    pub(crate) fps_denominator: u32,
}

/// One IVF frame referencing the input buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IvfFrame<'a> {
    pub(crate) pts: u64,
    pub(crate) data: &'a [u8],
}

/// Parsed IVF stream with its header and validated frame table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IvfFile<'a> {
    pub(crate) header: IvfHeader,
    pub(crate) frames: Vec<IvfFrame<'a>>,
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn format_fourcc(fourcc: [u8; 4]) -> String {
    String::from_utf8_lossy(&fourcc).into_owned()
}

/// Validate visible frame dimensions shared by encoders and the IVF parser.
pub(crate) fn validate_dimensions(width: u32, height: u32, codec: &str) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} frame is empty"
        )));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "{codec} dimensions exceed the {MAX_DIMENSION} pixel limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    if pixels > MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "{codec} frame exceeds the {MAX_PIXELS} pixel budget"
        )));
    }
    Ok(())
}

/// Compute even, at-least-16 padded dimensions for 4:2:0 codecs.
///
/// Odd visible dimensions are edge-replicated to even dimensions by
/// `yuv::rgba_to_yuv420` and cropped back on decode using the IVF header's
/// visible width/height.
pub(crate) fn padded_dimensions(
    width: u32,
    height: u32,
    codec: &str,
) -> Result<(usize, usize), CodecError> {
    let widen = |value: u32| -> Result<usize, CodecError> {
        let even = value
            .checked_add(value & 1)
            .ok_or_else(|| CodecError::Unsupported(format!("{codec} width or height overflows")))?;
        Ok((even as usize).max(16))
    };
    let padded_width = widen(width)?;
    let padded_height = widen(height)?;
    if padded_width > MAX_DIMENSION as usize || padded_height > MAX_DIMENSION as usize {
        return Err(CodecError::Unsupported(format!(
            "{codec} dimensions exceed the {MAX_DIMENSION} pixel limit"
        )));
    }
    let pixels = (padded_width as u64)
        .checked_mul(padded_height as u64)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    if pixels > MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "{codec} frame exceeds the {MAX_PIXELS} pixel budget"
        )));
    }
    Ok((padded_width, padded_height))
}

/// Validate shared encode arguments and return the consistent visible size.
///
/// Quality is a documented 1..=100 scale for both codecs; 0 and values above
/// 100 are rejected with `CodecError::Encode`.
pub(crate) fn validate_encode_request(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    codec: &str,
) -> Result<(u32, u32), CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} IVF stream needs at least one frame"
        )));
    }
    if frames.len() > MAX_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "{codec} video has more than {MAX_FRAMES} frames"
        )));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} frame rate must be greater than zero"
        )));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(format!(
            "{codec} quality must be between 1 and 100"
        )));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    validate_dimensions(width, height, codec)?;
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "{codec} frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    Ok((width, height))
}

/// Round a positive rational frame rate to the nearest integer (at least 1)
/// for codec rate-control APIs that only accept an integer frame rate.
pub(crate) fn rounded_frame_rate(fps_numerator: u32, fps_denominator: u32) -> u32 {
    let denominator = u128::from(fps_denominator.max(1));
    let rounded = (u128::from(fps_numerator) + denominator / 2) / denominator;
    rounded.clamp(1, u128::from(u32::MAX)) as u32
}

/// Mux raw codec packets into an IVF byte stream.
///
/// Presentation timestamps are assigned sequentially starting at zero.
pub(crate) fn write_ivf(
    fourcc: [u8; 4],
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    packets: &[&[u8]],
) -> Result<Vec<u8>, CodecError> {
    validate_dimensions(width, height, "IVF")?;
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(CodecError::Unsupported(
            "IVF dimensions exceed the 16-bit header field".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "IVF frame rate must be greater than zero".to_string(),
        ));
    }
    if packets.len() > MAX_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "IVF stream has more than {MAX_FRAMES} frames"
        )));
    }
    let frame_count = u32::try_from(packets.len())
        .map_err(|_| CodecError::Unsupported("IVF frame count overflows".to_string()))?;
    let mut total_bytes = IVF_HEADER_LEN as u64;
    for packet in packets {
        if packet.is_empty() {
            return Err(CodecError::Encode(
                "IVF encoder produced an empty frame packet".to_string(),
            ));
        }
        u32::try_from(packet.len())
            .map_err(|_| CodecError::Unsupported("IVF frame packet is too large".to_string()))?;
        total_bytes = total_bytes
            .checked_add(IVF_FRAME_HEADER_LEN as u64)
            .and_then(|value| value.checked_add(packet.len() as u64))
            .ok_or_else(|| CodecError::Unsupported("IVF stream size overflows".to_string()))?;
        if total_bytes > MAX_ENCODED_BYTES {
            return Err(CodecError::Unsupported(
                "encoded IVF stream exceeds the native 512 MiB size budget".to_string(),
            ));
        }
    }
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("IVF stream size overflows usize".to_string()))?;
    let mut output = Vec::with_capacity(total_usize);
    output.extend_from_slice(&IVF_SIGNATURE);
    output.extend_from_slice(&0u16.to_le_bytes());
    output.extend_from_slice(&(IVF_HEADER_LEN as u16).to_le_bytes());
    output.extend_from_slice(&fourcc);
    output.extend_from_slice(&(width as u16).to_le_bytes());
    output.extend_from_slice(&(height as u16).to_le_bytes());
    output.extend_from_slice(&fps_numerator.to_le_bytes());
    output.extend_from_slice(&fps_denominator.to_le_bytes());
    output.extend_from_slice(&frame_count.to_le_bytes());
    output.extend_from_slice(&0u32.to_le_bytes());
    for (index, packet) in packets.iter().enumerate() {
        output.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        output.extend_from_slice(&(index as u64).to_le_bytes());
        output.extend_from_slice(packet);
    }
    Ok(output)
}

/// Parse and validate an IVF byte stream for the expected FourCC.
pub(crate) fn parse_ivf<'a>(
    bytes: &'a [u8],
    expected_fourcc: [u8; 4],
) -> Result<IvfFile<'a>, CodecError> {
    if bytes.len() as u64 > MAX_ENCODED_BYTES {
        return Err(CodecError::Unsupported(
            "IVF input exceeds the native 512 MiB size budget".to_string(),
        ));
    }
    if bytes.len() < IVF_HEADER_LEN {
        return Err(CodecError::Decode(
            "truncated IVF header: fewer than 32 bytes".to_string(),
        ));
    }
    if bytes[0..4] != IVF_SIGNATURE {
        return Err(CodecError::Decode(
            "missing DKIF IVF signature".to_string(),
        ));
    }
    let version = read_u16(bytes, 4);
    if version != 0 {
        return Err(CodecError::Decode(format!(
            "unsupported IVF header version {version}"
        )));
    }
    let header_len = usize::from(read_u16(bytes, 6));
    if header_len < IVF_HEADER_LEN || header_len > bytes.len() {
        return Err(CodecError::Decode(format!(
            "invalid IVF header length {header_len}"
        )));
    }
    let fourcc = [bytes[8], bytes[9], bytes[10], bytes[11]];
    if fourcc != expected_fourcc {
        return Err(CodecError::Unsupported(format!(
            "IVF FourCC {} does not match expected codec {}",
            format_fourcc(fourcc),
            format_fourcc(expected_fourcc)
        )));
    }
    let width = u32::from(read_u16(bytes, 12));
    let height = u32::from(read_u16(bytes, 14));
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "IVF dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "IVF dimensions exceed the {MAX_DIMENSION} pixel limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("IVF dimensions overflow".to_string()))?;
    if pixels > MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "IVF frame exceeds the {MAX_PIXELS} pixel budget"
        )));
    }
    let fps_numerator = read_u32(bytes, 16);
    let fps_denominator = read_u32(bytes, 20);
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::Decode(
            "IVF timebase must be positive".to_string(),
        ));
    }
    let declared_frame_count = read_u32(bytes, 24);
    if declared_frame_count as usize > MAX_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "IVF header declares more than {MAX_FRAMES} frames"
        )));
    }
    let mut frames = Vec::new();
    let mut position = header_len;
    let mut payload_bytes = 0u64;
    while position < bytes.len() {
        if frames.len() >= MAX_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "IVF stream has more than {MAX_FRAMES} frames"
            )));
        }
        if bytes.len() - position < IVF_FRAME_HEADER_LEN {
            return Err(CodecError::Decode(
                "truncated IVF frame header".to_string(),
            ));
        }
        let frame_size = read_u32(bytes, position) as usize;
        let pts = read_u64(bytes, position + 4);
        if frame_size == 0 {
            return Err(CodecError::Decode(
                "IVF frame payload is empty".to_string(),
            ));
        }
        let data_start = position
            .checked_add(IVF_FRAME_HEADER_LEN)
            .ok_or_else(|| CodecError::Decode("IVF frame offset overflows".to_string()))?;
        let data_end = data_start
            .checked_add(frame_size)
            .ok_or_else(|| CodecError::Decode("IVF frame size overflows".to_string()))?;
        if data_end > bytes.len() {
            return Err(CodecError::Decode(
                "truncated IVF frame payload".to_string(),
            ));
        }
        payload_bytes = payload_bytes
            .checked_add(frame_size as u64)
            .ok_or_else(|| CodecError::Unsupported("IVF payload size overflows".to_string()))?;
        if payload_bytes > MAX_ENCODED_BYTES {
            return Err(CodecError::Unsupported(
                "IVF payload exceeds the native 512 MiB size budget".to_string(),
            ));
        }
        frames.push(IvfFrame {
            pts,
            data: &bytes[data_start..data_end],
        });
        position = data_end;
    }
    if declared_frame_count != 0 && declared_frame_count as usize != frames.len() {
        return Err(CodecError::Decode(format!(
            "IVF header frame count {declared_frame_count} does not match {} frame(s)",
            frames.len()
        )));
    }
    Ok(IvfFile {
        header: IvfHeader {
            width,
            height,
            fps_numerator,
            fps_denominator,
        },
        frames,
    })
}

/// Probe a validated IVF stream and build native media metadata.
pub(crate) fn probe_ivf(
    bytes: &[u8],
    expected_fourcc: [u8; 4],
    container: ContainerFormat,
    video_codec: &str,
) -> Result<MediaInfo, CodecError> {
    let file = parse_ivf(bytes, expected_fourcc)?;
    let frame_count = file.frames.len() as u64;
    let mut info = MediaInfo::empty(container);
    info.width = Some(file.header.width);
    info.height = Some(file.header.height);
    info.has_video = true;
    info.video_codec = Some(video_codec.to_string());
    info.frame_count = Some(frame_count);
    info.frame_rate = reduce_rate(
        u128::from(file.header.fps_numerator),
        u128::from(file.header.fps_denominator),
    );
    info.duration_ms = u128::from(frame_count)
        .checked_mul(u128::from(file.header.fps_denominator))
        .and_then(|ticks| ticks_to_ms(ticks, u64::from(file.header.fps_numerator)));
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::{
        IVF_FOURCC_AV1, IVF_FOURCC_VP8, MAX_FRAMES, MAX_PIXELS, padded_dimensions, parse_ivf,
        write_ivf,
    };
    use crate::CodecError;

    fn header_with_frames(fourcc: [u8; 4], frames: &[(&[u8], u64)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"DKIF");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&fourcc);
        out.extend_from_slice(&33u16.to_le_bytes());
        out.extend_from_slice(&17u16.to_le_bytes());
        out.extend_from_slice(&30u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(frames.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (data, pts) in frames {
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&pts.to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn ivf_mux_demux_preserves_header_frames_and_pts() {
        let packets: [&[u8]; 2] = [b"first-packet", b"second"];
        let bytes = write_ivf(IVF_FOURCC_VP8, 33, 17, 30_000, 1_001, &packets).unwrap();
        assert_eq!(&bytes[0..4], b"DKIF");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 0);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 32);
        assert_eq!(&bytes[8..12], b"VP80");
        assert_eq!(u16::from_le_bytes([bytes[12], bytes[13]]), 33);
        assert_eq!(u16::from_le_bytes([bytes[14], bytes[15]]), 17);
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 30_000);
        assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 1_001);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 2);
        let parsed = parse_ivf(&bytes, IVF_FOURCC_VP8).unwrap();
        assert_eq!(parsed.header.width, 33);
        assert_eq!(parsed.header.height, 17);
        assert_eq!(parsed.header.fps_numerator, 30_000);
        assert_eq!(parsed.header.fps_denominator, 1_001);
        assert_eq!(parsed.frames.len(), 2);
        assert_eq!(parsed.frames[0].pts, 0);
        assert_eq!(parsed.frames[0].data, b"first-packet");
        assert_eq!(parsed.frames[1].pts, 1);
        assert_eq!(parsed.frames[1].data, b"second");
    }

    #[test]
    fn ivf_parser_rejects_invalid_headers_and_truncation() {
        let valid = header_with_frames(IVF_FOURCC_AV1, &[(b"payload", 0)]);
        let parsed = parse_ivf(&valid, IVF_FOURCC_AV1).unwrap();
        assert_eq!(parsed.frames.len(), 1);

        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            parse_ivf(&bad_magic, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut bad_version = valid.clone();
        bad_version[4] = 1;
        assert!(matches!(
            parse_ivf(&bad_version, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut bad_header_len = valid.clone();
        bad_header_len[6..8].copy_from_slice(&31u16.to_le_bytes());
        assert!(matches!(
            parse_ivf(&bad_header_len, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));
        bad_header_len[6..8].copy_from_slice(&1000u16.to_le_bytes());
        assert!(matches!(
            parse_ivf(&bad_header_len, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        assert!(matches!(
            parse_ivf(&valid, IVF_FOURCC_VP8).unwrap_err(),
            CodecError::Unsupported(_)
        ));

        let mut zero_width = valid.clone();
        zero_width[12..14].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(
            parse_ivf(&zero_width, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut zero_timebase = valid.clone();
        zero_timebase[20..24].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            parse_ivf(&zero_timebase, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut mismatched_count = valid.clone();
        mismatched_count[24..28].copy_from_slice(&2u32.to_le_bytes());
        assert!(matches!(
            parse_ivf(&mismatched_count, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut oversize_count = valid.clone();
        oversize_count[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            parse_ivf(&oversize_count, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Unsupported(_)
        ));

        assert!(matches!(
            parse_ivf(&valid[..valid.len() - 1], IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));
        let mut trailing = valid.clone();
        trailing.extend_from_slice(&[0u8; 3]);
        assert!(matches!(
            parse_ivf(&trailing, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut zero_payload = valid.clone();
        zero_payload[32..36].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            parse_ivf(&zero_payload, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let mut huge_payload = valid.clone();
        huge_payload[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            parse_ivf(&huge_payload, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Decode(_)
        ));

        let oversized_dimensions = {
            let mut out = header_with_frames(IVF_FOURCC_AV1, &[(b"payload", 0)]);
            out[12..14].copy_from_slice(&u16::MAX.to_le_bytes());
            out[14..16].copy_from_slice(&u16::MAX.to_le_bytes());
            out
        };
        assert!(matches!(
            parse_ivf(&oversized_dimensions, IVF_FOURCC_AV1).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn ivf_parser_rejects_too_many_frames() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DKIF");
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(&IVF_FOURCC_VP8);
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(&30u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..=MAX_FRAMES {
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.push(0);
        }
        assert!(matches!(
            parse_ivf(&bytes, IVF_FOURCC_VP8).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn dimensions_pad_odd_small_frames_to_even_minimum_sixteen() {
        assert_eq!(padded_dimensions(17, 9, "VP8").unwrap(), (18, 16));
        assert_eq!(padded_dimensions(16, 16, "VP8").unwrap(), (16, 16));
        assert_eq!(padded_dimensions(16_383, 16, "VP8").unwrap(), (16_384, 16));
        assert!(padded_dimensions(16_385, 16, "VP8").is_err());
        assert_eq!(MAX_PIXELS, 64 * 1024 * 1024);
    }
}
