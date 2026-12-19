//! Native Ogg Theora (`.ogv`) encode/decode via pure-Rust codec crates.
//!
//! Theora packets are encoded and decoded with the pure-Rust `oxideav-theora`
//! implementation (MIT). This module owns a dedicated, bounded Ogg page
//! muxer/demuxer for Theora so the generic audio `Ogg` path is untouched:
//! it writes standard Ogg pages with the Ogg CRC-32, lacing/continuation,
//! granule positions, and BOS/EOS flags, and re-validates pages on read.
//!
//! Colour policy: RGBA frames are converted to 8-bit BT.709 limited-range
//! 4:2:0 YUV through [`crate::yuv`] at the picture dimensions (Theora carries
//! arbitrary picture sizes inside 16-pixel-aligned coded frames), and decoded
//! pictures convert back with the inverse matrix. Alpha is ignored (Theora
//! output is opaque). Only 4:2:0 streams are decoded to RGBA; other Theora
//! pixel formats return a typed unsupported error.

use oxideav_core::frame::VideoPlane;
use oxideav_core::{
    CodecId, Decoder as _, Encoder as _, Frame as CoreFrame, Packet, TimeBase, VideoFrame,
};
use oxideav_theora::{
    decode_identification_header, GranulePositionTracker, PixelFormat, TheoraDecoder, TheoraEncoder,
    TheoraIdentHeader, IDENTIFICATION_HEADER_MAGIC, THEORA_CODEC_ID,
};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

const MAX_THEORA_DIMENSION: u32 = 16_384;
const MAX_THEORA_FRAMES: usize = 100_000;
const MAX_THEORA_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_OGG_PAGES: usize = 2_000_000;
const MAX_OGG_PACKETS: usize = MAX_THEORA_FRAMES + 64;
const THEORA_KEYFRAME_INTERVAL: u32 = 30;
const OGG_SERIAL: u32 = 0x4e49_4e4f; // deterministic fixed serial ("NINO")

const fn ogg_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0usize;
    while index < 256 {
        let mut value = (index as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 0x8000_0000 != 0 {
                (value << 1) ^ 0x04c1_1db7
            } else {
                value << 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

static OGG_CRC_TABLE: [u32; 256] = ogg_crc_table();

fn ogg_page_crc(page: &[u8]) -> u32 {
    let mut crc = 0u32;
    for (index, &byte) in page.iter().enumerate() {
        let value = if (22..26).contains(&index) { 0 } else { byte };
        let table_index = ((crc >> 24) as u8 ^ value) as usize;
        crc = (crc << 8) ^ OGG_CRC_TABLE[table_index];
    }
    crc
}

struct OggPage<'a> {
    header_type: u8,
    serial: u32,
    segments: &'a [u8],
    payload: &'a [u8],
}

fn parse_ogg_page(bytes: &[u8], offset: usize) -> Result<(OggPage<'_>, usize), CodecError> {
    if offset + 27 > bytes.len() {
        return Err(CodecError::Decode("truncated Ogg page header".to_string()));
    }
    let header = &bytes[offset..offset + 27];
    if &header[0..4] != b"OggS" {
        return Err(CodecError::Decode(
            "Ogg capture pattern mismatch".to_string(),
        ));
    }
    if header[4] != 0 {
        return Err(CodecError::Decode(format!(
            "unsupported Ogg page version {}",
            header[4]
        )));
    }
    let header_type = header[5];
    if header_type & !0x07 != 0 {
        return Err(CodecError::Decode(
            "Ogg page header type has reserved bits set".to_string(),
        ));
    }
    let serial = u32::from_le_bytes([header[14], header[15], header[16], header[17]]);
    let stored_crc = u32::from_le_bytes([header[22], header[23], header[24], header[25]]);
    let segment_count = header[26] as usize;
    let segment_start = offset + 27;
    let segment_end = segment_start
        .checked_add(segment_count)
        .ok_or_else(|| CodecError::Decode("Ogg segment table overflows".to_string()))?;
    if segment_end > bytes.len() {
        return Err(CodecError::Decode(
            "truncated Ogg segment table".to_string(),
        ));
    }
    let segments = &bytes[segment_start..segment_end];
    let mut payload_len = 0usize;
    for &lacing in segments {
        payload_len = payload_len
            .checked_add(lacing as usize)
            .ok_or_else(|| CodecError::Decode("Ogg page payload overflows".to_string()))?;
    }
    let payload_start = segment_end;
    let page_end = payload_start
        .checked_add(payload_len)
        .ok_or_else(|| CodecError::Decode("Ogg page payload overflows".to_string()))?;
    if page_end > bytes.len() {
        return Err(CodecError::Decode(
            "truncated Ogg page payload".to_string(),
        ));
    }
    let page_slice = &bytes[offset..page_end];
    let computed_crc = ogg_page_crc(page_slice);
    if computed_crc != stored_crc {
        return Err(CodecError::Decode(
            "Ogg page CRC mismatch".to_string(),
        ));
    }
    Ok((
        OggPage {
            header_type,
            serial,
            segments,
            payload: &bytes[payload_start..page_end],
        },
        page_end,
    ))
}

fn page_first_packet_starts_with(page: &OggPage<'_>, magic: &[u8]) -> bool {
    if page.header_type & 0x02 == 0 {
        return false;
    }
    let mut collected = Vec::with_capacity(magic.len());
    let mut cursor = 0usize;
    for &lacing in page.segments {
        if collected.len() >= magic.len() {
            break;
        }
        let lacing = lacing as usize;
        let take = lacing.min(magic.len() - collected.len());
        let Some(chunk) = page.payload.get(cursor..cursor + take) else {
            return false;
        };
        collected.extend_from_slice(chunk);
        cursor += lacing;
        if lacing < 255 {
            break;
        }
    }
    collected.len() == magic.len() && collected.as_slice() == magic
}

fn demux_theora_packets(bytes: &[u8]) -> Result<Vec<Vec<u8>>, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty Ogg stream".to_string()));
    }
    if bytes.len() as u64 > MAX_THEORA_BYTES {
        return Err(CodecError::Unsupported(
            "Ogg Theora stream exceeds the native size budget".to_string(),
        ));
    }
    let mut offset = 0usize;
    let mut pages = 0usize;
    let mut selected: Option<u32> = None;
    while offset < bytes.len() {
        pages += 1;
        if pages > MAX_OGG_PAGES {
            return Err(CodecError::Unsupported(
                "Ogg stream has too many pages".to_string(),
            ));
        }
        let (page, next) = parse_ogg_page(bytes, offset)?;
        if selected.is_none() && page_first_packet_starts_with(&page, &IDENTIFICATION_HEADER_MAGIC) {
            selected = Some(page.serial);
        }
        offset = next;
    }
    let Some(serial) = selected else {
        return Err(CodecError::Decode(
            "Ogg stream does not contain a Theora logical stream".to_string(),
        ));
    };
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut pending_continuation = false;
    let mut total_bytes = 0u64;
    offset = 0;
    pages = 0;
    while offset < bytes.len() {
        pages += 1;
        if pages > MAX_OGG_PAGES {
            return Err(CodecError::Unsupported(
                "Ogg stream has too many pages".to_string(),
            ));
        }
        let (page, next) = parse_ogg_page(bytes, offset)?;
        if page.serial == serial {
            let continued = page.header_type & 0x01 != 0;
            if continued != pending_continuation {
                return Err(CodecError::Decode(
                    "Ogg Theora packet continuation flag is inconsistent".to_string(),
                ));
            }
            let mut cursor = 0usize;
            for &lacing in page.segments {
                let length = lacing as usize;
                let chunk = page
                    .payload
                    .get(cursor..cursor + length)
                    .ok_or_else(|| CodecError::Decode("truncated Ogg packet".to_string()))?;
                cursor += length;
                current.extend_from_slice(chunk);
                if current.len() as u64 > MAX_THEORA_BYTES {
                    return Err(CodecError::Unsupported(
                        "Ogg Theora packet exceeds the native size budget".to_string(),
                    ));
                }
                if lacing < 255 {
                    let packet_len = current.len() as u64;
                    total_bytes = total_bytes.checked_add(packet_len).ok_or_else(|| {
                        CodecError::Unsupported("Ogg Theora packet total overflows".to_string())
                    })?;
                    if total_bytes > MAX_THEORA_BYTES {
                        return Err(CodecError::Unsupported(
                            "Ogg Theora packets exceed the native size budget".to_string(),
                        ));
                    }
                    packets.push(std::mem::take(&mut current));
                    if packets.len() > MAX_OGG_PACKETS {
                        return Err(CodecError::Unsupported(
                            "Ogg Theora stream has too many packets".to_string(),
                        ));
                    }
                    pending_continuation = false;
                } else {
                    pending_continuation = true;
                }
            }
        }
        offset = next;
    }
    if pending_continuation {
        return Err(CodecError::Decode(
            "Ogg Theora stream ends with an incomplete packet".to_string(),
        ));
    }
    if packets.is_empty() {
        return Err(CodecError::Decode(
            "Ogg Theora stream contains no packets".to_string(),
        ));
    }
    Ok(packets)
}

#[allow(clippy::too_many_arguments)]
fn write_ogg_page(
    out: &mut Vec<u8>,
    header_type: u8,
    granule: i64,
    serial: u32,
    sequence: u32,
    segments: &[u8],
    payload: &[u8],
) -> Result<(), CodecError> {
    if segments.len() > 255 {
        return Err(CodecError::Encode(
            "Ogg page cannot hold more than 255 lacing values".to_string(),
        ));
    }
    let expected_payload: usize = segments.iter().map(|&value| value as usize).sum();
    if expected_payload != payload.len() {
        return Err(CodecError::Encode(
            "Ogg page lacing does not match its payload".to_string(),
        ));
    }
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(header_type);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(segments.len() as u8);
    out.extend_from_slice(segments);
    out.extend_from_slice(payload);
    let crc = ogg_page_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
    if out.len() as u64 > MAX_THEORA_BYTES {
        return Err(CodecError::Unsupported(
            "Ogg Theora stream exceeds the native size budget".to_string(),
        ));
    }
    Ok(())
}

fn write_packet_group(
    out: &mut Vec<u8>,
    serial: u32,
    sequence: &mut u32,
    packets: &[&[u8]],
    first_header_type: u8,
    final_granule: i64,
    final_eos: bool,
) -> Result<(), CodecError> {
    let mut laces: Vec<(u8, &[u8])> = Vec::new();
    for packet in packets {
        let mut packet_offset = 0usize;
        loop {
            let remaining = packet.len() - packet_offset;
            if remaining >= 255 {
                laces.push((255, &packet[packet_offset..packet_offset + 255]));
                packet_offset += 255;
                if packet_offset == packet.len() {
                    laces.push((0, &[]));
                    break;
                }
            } else {
                laces.push((remaining as u8, &packet[packet_offset..]));
                break;
            }
        }
    }
    if laces.is_empty() {
        return Err(CodecError::Encode(
            "cannot write an Ogg packet group without packets".to_string(),
        ));
    }
    let mut start = 0usize;
    let mut first_page = true;
    let mut previous_unfinished = false;
    while start < laces.len() {
        let end = (start + 255).min(laces.len());
        let page_laces = &laces[start..end];
        let mut segments = Vec::with_capacity(page_laces.len());
        let mut payload = Vec::new();
        for &(lacing, chunk) in page_laces {
            segments.push(lacing);
            payload.extend_from_slice(chunk);
        }
        let mut header_type = if first_page { first_header_type } else { 0 };
        if !first_page && previous_unfinished {
            header_type |= 0x01;
        }
        let last_page = end == laces.len();
        if last_page && final_eos {
            header_type |= 0x04;
        }
        let granule = if last_page { final_granule } else { -1 };
        write_ogg_page(out, header_type, granule, serial, *sequence, &segments, &payload)?;
        *sequence = sequence
            .checked_add(1)
            .ok_or_else(|| CodecError::Encode("Ogg page sequence overflows".to_string()))?;
        previous_unfinished = page_laces
            .last()
            .is_some_and(|(lacing, _)| *lacing == 255);
        first_page = false;
        start = end;
    }
    Ok(())
}

fn rgba_frame_to_theora_video(frame: &Frame, index: usize) -> Result<VideoFrame, CodecError> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let even_width = width + (width & 1);
    let even_height = height + (height & 1);
    let ([y, u, v], _strides) =
        crate::yuv::rgba_to_yuv420(frame, even_width, even_height, "Theora")?;
    let mut luma = Vec::with_capacity(width * height);
    for row in 0..height {
        luma.extend_from_slice(&y[row * even_width..row * even_width + width]);
    }
    let chroma_width = even_width / 2;
    Ok(VideoFrame {
        pts: Some(index as i64),
        planes: vec![
            VideoPlane {
                stride: width,
                data: luma,
            },
            VideoPlane {
                stride: chroma_width,
                data: u,
            },
            VideoPlane {
                stride: chroma_width,
                data: v,
            },
        ],
    })
}

/// Encode RGBA frames as an Ogg Theora (`.ogv`) stream.
///
/// `quality` is between 1 and 100 (higher is better). Frames must share one
/// set of dimensions; output is bounded to 100000 frames, 16384 pixels per
/// axis, and 1 GiB.
pub fn encode_theora_ogv(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an Ogg Theora stream needs at least one frame".to_string(),
        ));
    }
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(
            "Theora frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "Theora quality must be between 1 and 100".to_string(),
        ));
    }
    if frames.len() > MAX_THEORA_FRAMES {
        return Err(CodecError::Unsupported(
            "Ogg Theora stream has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0
        || height == 0
        || width > MAX_THEORA_DIMENSION
        || height > MAX_THEORA_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "Theora dimensions must be between 1 and {MAX_THEORA_DIMENSION}"
        )));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "Theora frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let mut ident = TheoraIdentHeader::for_picture(
        width,
        height,
        PixelFormat::Yuv420,
        fps_num,
        fps_den,
    )
    .map_err(|error| CodecError::Encode(format!("Theora identification header: {error}")))?;
    let quality_63 = u32::from(quality) * 63 / 100;
    ident.qual = quality_63 as u8;
    let qi = (63 - quality_63) as u8;
    let mut encoder = TheoraEncoder::with_default_setup_keyframe_interval(
        CodecId::new(THEORA_CODEC_ID),
        ident.clone(),
        qi,
        THEORA_KEYFRAME_INTERVAL,
    )
    .map_err(|error| CodecError::Encode(format!("Theora encoder: {error}")))?;
    encoder.set_threads(1);
    for (index, frame) in frames.iter().enumerate() {
        let video = rgba_frame_to_theora_video(frame, index)?;
        encoder
            .send_frame(&CoreFrame::Video(video))
            .map_err(|error| CodecError::Encode(format!("Theora encode failed: {error}")))?;
    }
    encoder
        .flush()
        .map_err(|error| CodecError::Encode(format!("Theora flush failed: {error}")))?;
    let mut packets = Vec::new();
    loop {
        match encoder.receive_packet() {
            Ok(packet) => packets.push(packet),
            Err(oxideav_core::Error::NeedMore) => break,
            Err(error) => {
                return Err(CodecError::Encode(format!(
                    "Theora packet drain failed: {error}"
                )));
            }
        }
    }
    if packets.len() < 3 {
        return Err(CodecError::Encode(
            "Theora encoder did not emit the three header packets".to_string(),
        ));
    }
    for (index, expected) in [0x80u8, 0x81, 0x82].into_iter().enumerate() {
        if packets[index].data.first() != Some(&expected) {
            return Err(CodecError::Encode(format!(
                "Theora encoder header packet {index} has an unexpected type"
            )));
        }
    }
    let data_packets = &packets[3..];
    if data_packets.len() != frames.len() {
        return Err(CodecError::Encode(format!(
            "Theora encoder emitted {} data packets for {} frames",
            data_packets.len(),
            frames.len()
        )));
    }
    let mut out = Vec::new();
    let mut sequence = 0u32;
    write_packet_group(
        &mut out,
        OGG_SERIAL,
        &mut sequence,
        &[packets[0].data.as_slice()],
        0x02,
        0,
        false,
    )?;
    write_packet_group(
        &mut out,
        OGG_SERIAL,
        &mut sequence,
        &[packets[1].data.as_slice(), packets[2].data.as_slice()],
        0,
        0,
        false,
    )?;
    let mut tracker = GranulePositionTracker::new(ident.kfgshift)
        .map_err(|error| CodecError::Encode(format!("Theora granule tracker: {error}")))?;
    let last_index = data_packets.len() - 1;
    for (index, packet) in data_packets.iter().enumerate() {
        let granule_u64 = tracker
            .push_frame(packet.flags.keyframe)
            .map_err(|error| CodecError::Encode(format!("Theora granule position: {error}")))?;
        let granule = i64::try_from(granule_u64)
            .map_err(|_| CodecError::Encode("Theora granule position overflows".to_string()))?;
        write_packet_group(
            &mut out,
            OGG_SERIAL,
            &mut sequence,
            &[packet.data.as_slice()],
            0,
            granule,
            index == last_index,
        )?;
    }
    Ok(out)
}

fn validate_theora_headers(packets: &[Vec<u8>]) -> Result<TheoraIdentHeader, CodecError> {
    if packets.len() < 3 {
        return Err(CodecError::Decode(
            "Ogg Theora stream is missing its header packets".to_string(),
        ));
    }
    if !packets[0].starts_with(&IDENTIFICATION_HEADER_MAGIC) {
        return Err(CodecError::Decode(
            "Ogg Theora identification header has the wrong signature".to_string(),
        ));
    }
    if packets[1].first() != Some(&0x81) || packets[2].first() != Some(&0x82) {
        return Err(CodecError::Decode(
            "Ogg Theora comment/setup header order is invalid".to_string(),
        ));
    }
    let ident = decode_identification_header(&packets[0])
        .map_err(|error| CodecError::Decode(format!("invalid Theora identification header: {error}")))?;
    if ident.picw == 0
        || ident.pich == 0
        || ident.picw > MAX_THEORA_DIMENSION
        || ident.pich > MAX_THEORA_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "Theora dimensions must be between 1 and {MAX_THEORA_DIMENSION}"
        )));
    }
    Ok(ident)
}

fn theora_video_to_rgba(video: &VideoFrame, ident: &TheoraIdentHeader) -> Result<Frame, CodecError> {
    if video.planes.len() != 3 {
        return Err(CodecError::Decode(
            "Theora decoder returned an unexpected plane count".to_string(),
        ));
    }
    let (luma_dims, chroma_dims) = ident.picture_plane_dims();
    let width = luma_dims.width as usize;
    let height = luma_dims.height as usize;
    if width == 0
        || height == 0
        || width != ident.picw as usize
        || height != ident.pich as usize
    {
        return Err(CodecError::Decode(
            "Theora picture dimensions are inconsistent".to_string(),
        ));
    }
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    if chroma_dims.width as usize != chroma_width || chroma_dims.height as usize != chroma_height {
        return Err(CodecError::Decode(
            "Theora chroma dimensions are inconsistent".to_string(),
        ));
    }
    let y = &video.planes[0];
    let u = &video.planes[1];
    let v = &video.planes[2];
    crate::yuv::yuv420_to_rgba(
        [y.data.as_slice(), u.data.as_slice(), v.data.as_slice()],
        [y.stride, u.stride, v.stride],
        width,
        height,
        ident.picw,
        ident.pich,
        "Theora",
    )
}

fn map_decoder_error(error: oxideav_core::Error) -> CodecError {
    match error {
        oxideav_core::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("Theora decode: {message}"))
        }
        other => CodecError::Decode(format!("Theora decode failed: {other}")),
    }
}

fn map_theora_decode_error(error: oxideav_theora::Error) -> CodecError {
    CodecError::Decode(format!("Theora decode failed: {error}"))
}

/// Decode an Ogg Theora (`.ogv`) stream to RGBA frames.
pub fn decode_theora_ogv(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let packets = demux_theora_packets(bytes)?;
    let ident = validate_theora_headers(&packets)?;
    if ident.pf != PixelFormat::Yuv420 {
        return Err(CodecError::Unsupported(format!(
            "Theora pixel format {:?} is not supported for RGBA output",
            ident.pf
        )));
    }
    let mut decoder = TheoraDecoder::with_headers(
        CodecId::new(THEORA_CODEC_ID),
        &[
            packets[0].as_slice(),
            packets[1].as_slice(),
            packets[2].as_slice(),
        ],
    )
    .map_err(map_theora_decode_error)?;
    decoder.set_threads(1);
    let mut frames = Vec::new();
    let mut total_bytes = 0u64;
    for packet_data in packets.into_iter().skip(3) {
        if packet_data
            .first()
            .is_some_and(|byte| byte & 0x80 != 0)
        {
            continue;
        }
        let packet = Packet::new(0, TimeBase::from_rate(1), packet_data);
        decoder
            .send_packet(&packet)
            .map_err(map_decoder_error)?;
        loop {
            match decoder.receive_frame() {
                Ok(CoreFrame::Video(video)) => {
                    if frames.len() >= MAX_THEORA_FRAMES {
                        return Err(CodecError::Unsupported(
                            "Ogg Theora stream has more than 100000 frames".to_string(),
                        ));
                    }
                    let frame = theora_video_to_rgba(&video, &ident)?;
                    total_bytes = total_bytes
                        .checked_add(frame.rgba().len() as u64)
                        .ok_or_else(|| {
                            CodecError::Unsupported("decoded Theora size overflows".to_string())
                        })?;
                    if total_bytes > crate::MAX_NATIVE_DECODED_BYTES {
                        return Err(CodecError::Unsupported(
                            "decoded Theora exceeds the native size budget".to_string(),
                        ));
                    }
                    frames.push(frame);
                }
                Ok(_) => {
                    return Err(CodecError::Decode(
                        "Theora decoder returned a non-video frame".to_string(),
                    ));
                }
                Err(oxideav_core::Error::NeedMore) | Err(oxideav_core::Error::Eof) => break,
                Err(error) => return Err(map_decoder_error(error)),
            }
        }
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "Ogg Theora stream contains no video frames".to_string(),
        ));
    }
    Ok(frames)
}

/// Detect an Ogg BOS page whose first packet is a Theora identification
/// header (`0x80` followed by `theora`).
pub(crate) fn looks_like_ogg_theora(prefix: &[u8]) -> bool {
    if prefix.len() < 28 || &prefix[0..4] != b"OggS" || prefix[4] != 0 {
        return false;
    }
    if prefix[5] & 0x02 == 0 {
        return false;
    }
    let segment_count = prefix[26] as usize;
    let segment_start = 27usize;
    let segment_end = segment_start + segment_count;
    if segment_end > prefix.len() {
        return false;
    }
    let mut collected = Vec::with_capacity(IDENTIFICATION_HEADER_MAGIC.len());
    let mut cursor = segment_end;
    for &lacing in &prefix[segment_start..segment_end] {
        if collected.len() >= IDENTIFICATION_HEADER_MAGIC.len() {
            break;
        }
        let lacing = lacing as usize;
        let take = lacing.min(IDENTIFICATION_HEADER_MAGIC.len() - collected.len());
        if cursor + take > prefix.len() {
            return false;
        }
        collected.extend_from_slice(&prefix[cursor..cursor + take]);
        cursor += lacing;
        if lacing < 255 {
            break;
        }
    }
    collected.len() == IDENTIFICATION_HEADER_MAGIC.len()
        && collected.as_slice() == &IDENTIFICATION_HEADER_MAGIC[..]
}

/// Probe Ogg Theora metadata without decoding video frames.
pub(crate) fn probe_theora_ogv(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let packets = demux_theora_packets(bytes)?;
    let ident = validate_theora_headers(&packets)?;
    let mut frame_count = 0u64;
    for packet in packets.iter().skip(3) {
        if packet.first().is_some_and(|byte| byte & 0x80 != 0) {
            continue;
        }
        frame_count += 1;
        if frame_count > MAX_THEORA_FRAMES as u64 {
            return Err(CodecError::Unsupported(
                "Ogg Theora stream has more than 100000 frames".to_string(),
            ));
        }
    }
    let frame_rate = if ident.frn != 0 && ident.frd != 0 {
        crate::media::reduce_rate(u128::from(ident.frn), u128::from(ident.frd))
    } else {
        None
    };
    let duration_ms = frame_rate.and_then(|(num, _den)| {
        if num == 0 || frame_count == 0 || ident.frd == 0 || ident.frn == 0 {
            return None;
        }
        let ticks = u128::from(frame_count).checked_mul(u128::from(ident.frd))?;
        crate::media::ticks_to_ms(ticks, u64::from(ident.frn))
    });
    let mut info = MediaInfo::empty(ContainerFormat::OggTheora);
    info.width = Some(ident.picw);
    info.height = Some(ident.pich);
    info.frame_rate = frame_rate;
    info.frame_count = Some(frame_count);
    info.duration_ms = duration_ms;
    info.has_video = true;
    info.video_codec = Some("theora".to_string());
    Ok(info)
}
