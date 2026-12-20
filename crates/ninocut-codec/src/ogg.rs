//! Deterministic Ogg container muxer/parser plus pure-Rust Ogg Opus encode/decode
//! (including mapping-family-1 multichannel), Ogg Vorbis encode/decode, and
//! multi-logical-stream routing by serial.
//!
//! The Ogg page layer is implemented in this crate: capture pattern, version 0,
//! header flags (continued/BOS/EOS), 64-bit granule position, serial, page
//! sequence, Ogg CRC-32 (polynomial `0x04C11DB7`, non-reflected, init 0, no
//! xorout), lacing tables, and packet reassembly across continued pages.
//! Opus uses the existing `rusty-opus` adapter with deterministic serial and
//! `OpusTags` vendor `NinoCut`. Vorbis decoding uses the pure-Rust Symphonia
//! Ogg/Vorbis crates.

use std::collections::BTreeMap;
use std::io::Cursor;

use symphonia_codec_vorbis::{VorbisDecoder, map_vorbis_channel};
use zvidlib_vorbis_encoder::vorbis_encoder::VorbisEncoder;
use symphonia_core::audio::{AudioBufferRef, Signal};
use symphonia_core::codecs::{CODEC_TYPE_VORBIS, Decoder, DecoderOptions};
use symphonia_core::errors::Error as SymphoniaError;
use symphonia_core::formats::{FormatOptions, FormatReader};
use symphonia_core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia_format_ogg::OggReader;

use crate::{AudioBuffer, CodecError, MediaInfo};

const OGG_VERSION: u8 = 0;
const OGG_FLAG_CONTINUED: u8 = 0x01;
const OGG_FLAG_BOS: u8 = 0x02;
const OGG_FLAG_EOS: u8 = 0x04;
const OGG_ALL_FLAGS: u8 = OGG_FLAG_CONTINUED | OGG_FLAG_BOS | OGG_FLAG_EOS;
pub(crate) const OGG_MAX_SEGMENTS: usize = 255;
const OGG_MAX_PAGE_BYTES: usize = 27 + OGG_MAX_SEGMENTS + OGG_MAX_SEGMENTS * 255;
pub(crate) const OGG_DEFAULT_SERIAL: u32 = 0x4E49_4E4F; // "NINO"
const OPUS_TAGS_VENDOR: &[u8] = b"NinoCut";

pub(crate) const MAX_OGG_BYTES: usize = 256 * 1024 * 1024;
pub(crate) const MAX_OGG_PAGES: usize = 2_000_000;
pub(crate) const MAX_OGG_PACKETS: usize = 1_000_000;
pub(crate) const MAX_OGG_PACKET_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_OGG_PCM_SAMPLES: u64 = 64_000_000;
pub(crate) const MAX_OGG_DURATION_SECONDS: u64 = 3_600;

fn validate_ogg_input_len(len: usize) -> Result<(), CodecError> {
    if len == 0 {
        return Err(CodecError::Decode("Ogg input is empty".to_string()));
    }
    if len > MAX_OGG_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Ogg input exceeds the {MAX_OGG_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn ogg_crc_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub(crate) fn compute_page_crc(page: &[u8]) -> u32 {
    let mut crc = 0;
    if let Some(prefix) = page.get(..22) {
        crc = ogg_crc_update(crc, prefix);
    }
    crc = ogg_crc_update(crc, &[0, 0, 0, 0]);
    if let Some(suffix) = page.get(26..) {
        crc = ogg_crc_update(crc, suffix);
    }
    crc
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("Ogg field offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page field".to_string()))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated Ogg page field".to_string()))?;
    Ok(u32::from_le_bytes(array))
}

fn read_le_i64(bytes: &[u8], offset: usize) -> Result<i64, CodecError> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("Ogg field offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page field".to_string()))?;
    let array: [u8; 8] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated Ogg page field".to_string()))?;
    Ok(i64::from_le_bytes(array))
}

pub(crate) struct ParsedPage<'a> {
    pub(crate) header_type: u8,
    pub(crate) granule_position: i64,
    pub(crate) serial: u32,
    pub(crate) sequence: u32,
    pub(crate) lacing: &'a [u8],
    pub(crate) payload: &'a [u8],
    pub(crate) total_len: usize,
}

pub(crate) fn parse_ogg_page<'a>(bytes: &'a [u8], offset: usize) -> Result<ParsedPage<'a>, CodecError> {
    let remaining = bytes
        .len()
        .checked_sub(offset)
        .ok_or_else(|| CodecError::Decode("Ogg page offset is out of bounds".to_string()))?;
    if remaining < 27 {
        return Err(CodecError::Decode(
            "truncated Ogg page header".to_string(),
        ));
    }
    let header_end = offset
        .checked_add(27)
        .ok_or_else(|| CodecError::Decode("Ogg page offset overflows".to_string()))?;
    let header = bytes
        .get(offset..header_end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page header".to_string()))?;
    if header.get(..4) != Some(&b"OggS"[..]) {
        return Err(CodecError::Decode(
            "Ogg page is missing the OggS capture pattern".to_string(),
        ));
    }
    let version = *header
        .get(4)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page header".to_string()))?;
    if version != OGG_VERSION {
        return Err(CodecError::Unsupported(format!(
            "Ogg stream structure version {version} is not supported"
        )));
    }
    let header_type = *header
        .get(5)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page header".to_string()))?;
    if header_type & !OGG_ALL_FLAGS != 0 {
        return Err(CodecError::Decode(
            "Ogg page uses reserved header type bits".to_string(),
        ));
    }
    let granule_position = read_le_i64(header, 6)?;
    if granule_position < -1 {
        return Err(CodecError::Decode(
            "Ogg page has an invalid negative granule position".to_string(),
        ));
    }
    let serial = read_le_u32(header, 14)?;
    let sequence = read_le_u32(header, 18)?;
    let stored_crc = read_le_u32(header, 22)?;
    let segment_count = usize::from(
        *header
            .get(26)
            .ok_or_else(|| CodecError::Decode("truncated Ogg page header".to_string()))?,
    );
    let lacing_end = header_end
        .checked_add(segment_count)
        .ok_or_else(|| CodecError::Decode("Ogg lacing table size overflows".to_string()))?;
    if lacing_end > bytes.len() {
        return Err(CodecError::Decode(
            "truncated Ogg lacing table".to_string(),
        ));
    }
    let lacing = bytes
        .get(header_end..lacing_end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg lacing table".to_string()))?;
    let body_len = lacing.iter().try_fold(0usize, |total, &segment| {
        total.checked_add(usize::from(segment))
    }).ok_or_else(|| CodecError::Decode("Ogg page body length overflows".to_string()))?;
    if body_len > OGG_MAX_SEGMENTS * 255 {
        return Err(CodecError::Decode(
            "Ogg page body exceeds the maximum page payload".to_string(),
        ));
    }
    let page_end = lacing_end
        .checked_add(body_len)
        .ok_or_else(|| CodecError::Decode("Ogg page body size overflows".to_string()))?;
    if page_end > bytes.len() {
        return Err(CodecError::Decode(
            "truncated Ogg page body".to_string(),
        ));
    }
    let payload = bytes
        .get(lacing_end..page_end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page body".to_string()))?;
    let page_slice = bytes
        .get(offset..page_end)
        .ok_or_else(|| CodecError::Decode("truncated Ogg page".to_string()))?;
    if page_slice.len() > OGG_MAX_PAGE_BYTES {
        return Err(CodecError::Decode(
            "Ogg page exceeds the maximum page size".to_string(),
        ));
    }
    let computed_crc = compute_page_crc(page_slice);
    if computed_crc != stored_crc {
        return Err(CodecError::Decode(format!(
            "Ogg page CRC mismatch (stored {stored_crc:08x}, computed {computed_crc:08x})"
        )));
    }
    let total_len = page_end
        .checked_sub(offset)
        .ok_or_else(|| CodecError::Decode("Ogg page length underflows".to_string()))?;
    Ok(ParsedPage {
        header_type,
        granule_position,
        serial,
        sequence,
        lacing,
        payload,
        total_len,
    })
}

pub(crate) struct OggPageWriter {
    serial: u32,
    next_sequence: u32,
    output: Vec<u8>,
    page_count: usize,
}

impl OggPageWriter {
    pub(crate) fn new(serial: u32) -> Self {
        Self {
            serial,
            next_sequence: 0,
            output: Vec::new(),
            page_count: 0,
        }
    }

    pub(crate) fn write_page(
        &mut self,
        header_type: u8,
        granule_position: i64,
        lacing: &[u8],
        payload: &[u8],
    ) -> Result<(), CodecError> {
        if header_type & !OGG_ALL_FLAGS != 0 {
            return Err(CodecError::Encode(
                "Ogg page uses reserved header type bits".to_string(),
            ));
        }
        if granule_position < -1 {
            return Err(CodecError::Encode(
                "Ogg granule position must be -1 or non-negative".to_string(),
            ));
        }
        if lacing.len() > OGG_MAX_SEGMENTS {
            return Err(CodecError::Encode(
                "Ogg page cannot contain more than 255 lacing values".to_string(),
            ));
        }
        let body_len = lacing.iter().try_fold(0usize, |total, &segment| {
            total.checked_add(usize::from(segment))
        }).ok_or_else(|| CodecError::Encode("Ogg page body length overflows".to_string()))?;
        if body_len != payload.len() {
            return Err(CodecError::Encode(
                "Ogg lacing table does not match the page payload".to_string(),
            ));
        }
        if body_len > OGG_MAX_SEGMENTS * 255 {
            return Err(CodecError::Encode(
                "Ogg page body exceeds the maximum page payload".to_string(),
            ));
        }
        if self.page_count >= MAX_OGG_PAGES {
            return Err(CodecError::Unsupported(format!(
                "Ogg page count exceeds the {MAX_OGG_PAGES}-page limit"
            )));
        }
        let page_len = 27usize
            .checked_add(lacing.len())
            .and_then(|value| value.checked_add(payload.len()))
            .ok_or_else(|| CodecError::Encode("Ogg page size overflows".to_string()))?;
        let next_output_len = self
            .output
            .len()
            .checked_add(page_len)
            .ok_or_else(|| CodecError::Encode("Ogg output size overflows".to_string()))?;
        if next_output_len > MAX_OGG_BYTES {
            return Err(CodecError::Unsupported(format!(
                "Ogg output exceeds the {MAX_OGG_BYTES}-byte limit"
            )));
        }
        let next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("Ogg page sequence overflows".to_string()))?;
        let segment_count = u8::try_from(lacing.len())
            .map_err(|_| CodecError::Encode("Ogg lacing table exceeds 255 entries".to_string()))?;
        let mut page = Vec::with_capacity(page_len);
        page.extend_from_slice(b"OggS");
        page.push(OGG_VERSION);
        page.push(header_type);
        page.extend_from_slice(&granule_position.to_le_bytes());
        page.extend_from_slice(&self.serial.to_le_bytes());
        page.extend_from_slice(&self.next_sequence.to_le_bytes());
        page.extend_from_slice(&[0, 0, 0, 0]);
        page.push(segment_count);
        page.extend_from_slice(lacing);
        page.extend_from_slice(payload);
        let crc = compute_page_crc(&page);
        if let Some(slot) = page.get_mut(22..26) {
            slot.copy_from_slice(&crc.to_le_bytes());
        } else {
            return Err(CodecError::Encode(
                "Ogg page checksum field is missing".to_string(),
            ));
        }
        self.output.extend_from_slice(&page);
        self.next_sequence = next_sequence;
        self.page_count += 1;
        Ok(())
    }

    pub(crate) fn write_packet(
        &mut self,
        packet: &[u8],
        granule_position: i64,
        bos: bool,
        eos: bool,
    ) -> Result<(), CodecError> {
        let full_segments = packet.len() / 255;
        let remainder = packet.len() % 255;
        let total_segments = full_segments
            .checked_add(1)
            .ok_or_else(|| CodecError::Encode("Ogg packet lacing overflows".to_string()))?;
        let mut lacing = Vec::with_capacity(total_segments);
        lacing.extend(std::iter::repeat(255u8).take(full_segments));
        lacing.push(
            u8::try_from(remainder)
                .map_err(|_| CodecError::Encode("Ogg lacing value overflows".to_string()))?,
        );
        let mut segment_index = 0usize;
        let mut payload_offset = 0usize;
        let mut first_page = true;
        while segment_index < lacing.len() {
            let chunk_end = segment_index
                .saturating_add(OGG_MAX_SEGMENTS)
                .min(lacing.len());
            let chunk = lacing
                .get(segment_index..chunk_end)
                .ok_or_else(|| CodecError::Encode("Ogg lacing chunk is invalid".to_string()))?;
            let mut chunk_bytes = 0usize;
            for &segment in chunk {
                chunk_bytes = chunk_bytes
                    .checked_add(usize::from(segment))
                    .ok_or_else(|| CodecError::Encode("Ogg page payload size overflows".to_string()))?;
            }
            let payload_end = payload_offset
                .checked_add(chunk_bytes)
                .ok_or_else(|| CodecError::Encode("Ogg packet offset overflows".to_string()))?;
            let body = packet
                .get(payload_offset..payload_end)
                .ok_or_else(|| CodecError::Encode("Ogg packet payload is truncated".to_string()))?;
            let is_last_chunk = chunk_end == lacing.len();
            let mut header_type = 0u8;
            if !first_page {
                header_type |= OGG_FLAG_CONTINUED;
            }
            if first_page && bos {
                header_type |= OGG_FLAG_BOS;
            }
            if is_last_chunk && eos {
                header_type |= OGG_FLAG_EOS;
            }
            let page_granule = if is_last_chunk {
                granule_position
            } else {
                -1
            };
            self.write_page(header_type, page_granule, chunk, body)?;
            payload_offset = payload_end;
            segment_index = chunk_end;
            first_page = false;
        }
        if payload_offset != packet.len() {
            return Err(CodecError::Encode(
                "Ogg packet was not fully segmented".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.output
    }
}

struct StreamState {
    serial: u32,
    next_sequence: u32,
    packets: Vec<Vec<u8>>,
    first_packet: Option<Vec<u8>>,
    partial: Vec<u8>,
    partial_len: usize,
    capture_current: bool,
    in_progress: bool,
    ended: bool,
    final_granule: i64,
    first_page_len: usize,
    first_page_granule: i64,
    first_page_packets: usize,
    pages: usize,
}

impl StreamState {
    fn new(serial: u32) -> Self {
        Self {
            serial,
            next_sequence: 0,
            packets: Vec::new(),
            first_packet: None,
            partial: Vec::new(),
            partial_len: 0,
            capture_current: false,
            in_progress: false,
            ended: false,
            final_granule: -1,
            first_page_len: 0,
            first_page_granule: -1,
            first_page_packets: 0,
            pages: 0,
        }
    }
}

#[derive(Debug)]
pub(crate) struct OggStream {
    pub serial: u32,
    pub packets: Vec<Vec<u8>>,
    first_packet: Option<Vec<u8>>,
    pub eos: bool,
    pub final_granule: i64,
    pub(crate) first_page_len: usize,
    pub(crate) first_page_granule: i64,
    pub(crate) first_page_packets: usize,
}

impl OggStream {
    pub(crate) fn bos_packet(&self) -> Option<&[u8]> {
        if !self.packets.is_empty() {
            self.packets.first().map(Vec::as_slice)
        } else {
            self.first_packet.as_deref()
        }
    }
}

#[derive(Debug)]
pub(crate) struct OggFile {
    pub streams: Vec<OggStream>,
}

pub(crate) fn parse_ogg(bytes: &[u8], collect_packets: bool) -> Result<OggFile, CodecError> {
    validate_ogg_input_len(bytes.len())?;
    let mut states: BTreeMap<u32, StreamState> = BTreeMap::new();
    let mut order: Vec<u32> = Vec::new();
    let mut offset = 0usize;
    let mut pages = 0usize;
    let mut total_packets = 0usize;
    while offset < bytes.len() {
        if pages >= MAX_OGG_PAGES {
            return Err(CodecError::Unsupported(format!(
                "Ogg page count exceeds the {MAX_OGG_PAGES}-page limit"
            )));
        }
        let page = parse_ogg_page(bytes, offset)?;
        let is_continued = page.header_type & OGG_FLAG_CONTINUED != 0;
        let is_bos = page.header_type & OGG_FLAG_BOS != 0;
        let is_eos = page.header_type & OGG_FLAG_EOS != 0;
        if !states.contains_key(&page.serial) {
            if !is_bos {
                return Err(CodecError::Decode(
                    "first Ogg page for a logical stream is not marked BOS".to_string(),
                ));
            }
            if page.sequence != 0 {
                return Err(CodecError::Decode(format!(
                    "first Ogg page sequence is {}, expected 0",
                    page.sequence
                )));
            }
            states.insert(page.serial, StreamState::new(page.serial));
            order.push(page.serial);
        } else if is_bos {
            return Err(CodecError::Decode(
                "Ogg logical stream repeats the BOS flag".to_string(),
            ));
        }
        let state = states
            .get_mut(&page.serial)
            .ok_or_else(|| CodecError::Decode("Ogg logical stream state is missing".to_string()))?;
        if state.ended {
            return Err(CodecError::Decode(
                "Ogg logical stream has pages after EOS".to_string(),
            ));
        }
        if page.sequence != state.next_sequence {
            return Err(CodecError::Decode(format!(
                "Ogg page sequence is {}, expected {}",
                page.sequence, state.next_sequence
            )));
        }
        state.next_sequence = page
            .sequence
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("Ogg page sequence overflows".to_string()))?;
        if is_continued != state.in_progress {
            return Err(CodecError::Decode(
                "Ogg continued-page flag disagrees with the preceding page lacing".to_string(),
            ));
        }
        let mut payload_offset = 0usize;
        for &segment in page.lacing {
            let length = usize::from(segment);
            let segment_end = payload_offset
                .checked_add(length)
                .ok_or_else(|| CodecError::Decode("Ogg segment offset overflows".to_string()))?;
            let chunk = page
                .payload
                .get(payload_offset..segment_end)
                .ok_or_else(|| CodecError::Decode("Ogg segment payload is truncated".to_string()))?;
            if !state.in_progress {
                state.partial_len = 0;
                state.partial.clear();
                state.capture_current = collect_packets || state.first_packet.is_none();
            }
            state.partial_len = state
                .partial_len
                .checked_add(length)
                .ok_or_else(|| CodecError::Decode("Ogg packet length overflows".to_string()))?;
            if state.partial_len > MAX_OGG_PACKET_BYTES {
                return Err(CodecError::Unsupported(format!(
                    "Ogg packet exceeds the {MAX_OGG_PACKET_BYTES}-byte limit"
                )));
            }
            if state.capture_current {
                state.partial.extend_from_slice(chunk);
            }
            payload_offset = segment_end;
            if length < 255 {
                state.in_progress = false;
                if state.pages == 0 {
                    state.first_page_packets = state.first_page_packets.saturating_add(1);
                }
                total_packets = total_packets
                    .checked_add(1)
                    .ok_or_else(|| CodecError::Unsupported("Ogg packet count overflows".to_string()))?;
                if total_packets > MAX_OGG_PACKETS {
                    return Err(CodecError::Unsupported(format!(
                        "Ogg packet count exceeds the {MAX_OGG_PACKETS}-packet limit"
                    )));
                }
                if state.capture_current {
                    let packet = std::mem::take(&mut state.partial);
                    if collect_packets {
                        state.packets.push(packet);
                    } else if state.first_packet.is_none() {
                        state.first_packet = Some(packet);
                    }
                }
            } else {
                state.in_progress = true;
            }
        }
        if payload_offset != page.payload.len() {
            return Err(CodecError::Decode(
                "Ogg lacing table does not cover the page payload".to_string(),
            ));
        }
        if state.pages == 0 {
            state.first_page_len = page.total_len;
            state.first_page_granule = page.granule_position;
        }
        state.pages += 1;
        if is_eos {
            if state.in_progress {
                return Err(CodecError::Decode(
                    "Ogg EOS page ends with an incomplete packet".to_string(),
                ));
            }
            state.ended = true;
            state.final_granule = page.granule_position;
        }
        pages += 1;
        offset = offset
            .checked_add(page.total_len)
            .ok_or_else(|| CodecError::Decode("Ogg page offset overflows".to_string()))?;
    }
    if pages == 0 {
        return Err(CodecError::Decode("Ogg input has no pages".to_string()));
    }
    let mut streams = Vec::with_capacity(order.len());
    for serial in order {
        let state = states
            .remove(&serial)
            .ok_or_else(|| CodecError::Decode("Ogg logical stream state is missing".to_string()))?;
        if state.in_progress {
            return Err(CodecError::Decode(
                "Ogg stream ends with an incomplete packet".to_string(),
            ));
        }
        if !state.ended {
            return Err(CodecError::Decode(
                "Ogg logical stream is missing an EOS page".to_string(),
            ));
        }
        if state.pages == 0 {
            return Err(CodecError::Decode(
                "Ogg logical stream has no pages".to_string(),
            ));
        }
        streams.push(OggStream {
            serial: state.serial,
            packets: state.packets,
            first_packet: state.first_packet,
            eos: state.ended,
            final_granule: state.final_granule,
            first_page_len: state.first_page_len,
            first_page_granule: state.first_page_granule,
            first_page_packets: state.first_page_packets,
        });
    }
    Ok(OggFile { streams })
}

pub(crate) fn demux_ogg(bytes: &[u8]) -> Result<OggFile, CodecError> {
    parse_ogg(bytes, true)
}

pub(crate) fn inspect_ogg(bytes: &[u8]) -> Result<OggFile, CodecError> {
    parse_ogg(bytes, false)
}

pub(crate) fn single_ogg_stream(ogg: &OggFile) -> Result<&OggStream, CodecError> {
    if ogg.streams.len() != 1 {
        return Err(CodecError::Unsupported(format!(
            "Ogg file has {} logical streams; native decoding supports exactly one audio stream",
            ogg.streams.len()
        )));
    }
    ogg.streams
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg file has no logical streams".to_string()))
}

pub(crate) fn frames_to_ms(frames: u64, sample_rate: u32) -> Option<u64> {
    if sample_rate == 0 {
        return None;
    }
    let milliseconds = u128::from(frames).checked_mul(1_000)? / u128::from(sample_rate);
    u64::try_from(milliseconds).ok()
}

fn build_opus_tags() -> Vec<u8> {
    let mut packet = Vec::with_capacity(8 + 4 + OPUS_TAGS_VENDOR.len() + 4);
    packet.extend_from_slice(b"OpusTags");
    let vendor_len = OPUS_TAGS_VENDOR.len() as u32;
    packet.extend_from_slice(&vendor_len.to_le_bytes());
    packet.extend_from_slice(OPUS_TAGS_VENDOR);
    packet.extend_from_slice(&0u32.to_le_bytes());
    packet
}

fn validate_opus_tags(packet: &[u8]) -> Result<(), CodecError> {
    if packet.len() < 16 || packet.get(..8) != Some(&b"OpusTags"[..]) {
        return Err(CodecError::Decode(
            "invalid OpusTags header".to_string(),
        ));
    }
    let vendor_len = read_le_u32(packet, 8)
        .map_err(|_| CodecError::Decode("truncated OpusTags vendor length".to_string()))? as usize;
    let vendor_start = 12usize;
    let vendor_end = vendor_start
        .checked_add(vendor_len)
        .ok_or_else(|| CodecError::Decode("OpusTags vendor length overflows".to_string()))?;
    if vendor_end > packet.len() {
        return Err(CodecError::Decode(
            "OpusTags vendor string is truncated".to_string(),
        ));
    }
    let count_offset = vendor_end;
    let comment_count = read_le_u32(packet, count_offset)
        .map_err(|_| CodecError::Decode("truncated OpusTags comment count".to_string()))?;
    if comment_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "OpusTags comment count exceeds the native limit".to_string(),
        ));
    }
    let mut offset = count_offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("OpusTags offset overflows".to_string()))?;
    for _ in 0..comment_count {
        let length = read_le_u32(packet, offset)
            .map_err(|_| CodecError::Decode("truncated OpusTags comment length".to_string()))? as usize;
        offset = offset
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("OpusTags offset overflows".to_string()))?;
        let end = offset
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("OpusTags comment length overflows".to_string()))?;
        if end > packet.len() {
            return Err(CodecError::Decode(
                "OpusTags comment is truncated".to_string(),
            ));
        }
        offset = end;
    }
    Ok(())
}

struct VorbisIdent {
    channels: u16,
    sample_rate: u32,
}

fn parse_vorbis_ident(packet: &[u8]) -> Result<VorbisIdent, CodecError> {
    if packet.len() != 30 {
        return Err(CodecError::Decode(format!(
            "Vorbis identification header must be 30 bytes, got {}",
            packet.len()
        )));
    }
    if packet[0] != 1 || packet.get(1..7) != Some(&b"vorbis"[..]) {
        return Err(CodecError::Decode(
            "invalid Vorbis identification header signature".to_string(),
        ));
    }
    let version = read_le_u32(packet, 7)
        .map_err(|_| CodecError::Decode("truncated Vorbis version".to_string()))?;
    if version != 0 {
        return Err(CodecError::Unsupported(format!(
            "Vorbis version {version} is not supported"
        )));
    }
    let channels = u16::from(packet[11]);
    if channels == 0 {
        return Err(CodecError::Decode(
            "Vorbis channel count must be positive".to_string(),
        ));
    }
    let sample_rate = read_le_u32(packet, 12)
        .map_err(|_| CodecError::Decode("truncated Vorbis sample rate".to_string()))?;
    if sample_rate == 0 {
        return Err(CodecError::Decode(
            "Vorbis sample rate must be positive".to_string(),
        ));
    }
    let _bitrate_max = read_le_u32(packet, 16)
        .map_err(|_| CodecError::Decode("truncated Vorbis maximum bitrate".to_string()))?;
    let _bitrate_nominal = read_le_u32(packet, 20)
        .map_err(|_| CodecError::Decode("truncated Vorbis nominal bitrate".to_string()))?;
    let _bitrate_min = read_le_u32(packet, 24)
        .map_err(|_| CodecError::Decode("truncated Vorbis minimum bitrate".to_string()))?;
    let blocksize = packet[28];
    let bs0 = blocksize & 0x0f;
    let bs1 = (blocksize >> 4) & 0x0f;
    if !(6..=13).contains(&bs0) || !(6..=13).contains(&bs1) || bs0 > bs1 {
        return Err(CodecError::Decode(
            "Vorbis block sizes are invalid".to_string(),
        ));
    }
    if packet[29] != 1 {
        return Err(CodecError::Decode(
            "Vorbis identification framing flag is not set".to_string(),
        ));
    }
    Ok(VorbisIdent {
        channels,
        sample_rate,
    })
}

fn vorbis_max_frames(ident: &VorbisIdent) -> u64 {
    let by_samples = MAX_OGG_PCM_SAMPLES / u64::from(ident.channels);
    let by_duration = u64::from(ident.sample_rate).saturating_mul(MAX_OGG_DURATION_SECONDS);
    by_samples.min(by_duration)
}

fn is_symphonia_eof(error: &SymphoniaError) -> bool {
    matches!(
        error,
        SymphoniaError::IoError(io_error)
            if io_error.kind() == std::io::ErrorKind::UnexpectedEof
    )
}

fn map_symphonia_error(error: SymphoniaError) -> CodecError {
    match error {
        SymphoniaError::DecodeError(message) => {
            CodecError::Decode(format!("Vorbis decode failed: {message}"))
        }
        SymphoniaError::Unsupported(message) => {
            CodecError::Unsupported(format!("Vorbis feature is not supported: {message}"))
        }
        SymphoniaError::LimitError(message) => {
            CodecError::Unsupported(format!("Vorbis decoder limit reached: {message}"))
        }
        SymphoniaError::ResetRequired => CodecError::Decode(
            "Vorbis decoder requires a reset after a stream discontinuity".to_string(),
        ),
        SymphoniaError::SeekError(kind) => {
            CodecError::Decode(format!("Vorbis seek error: {kind:?}"))
        }
        SymphoniaError::IoError(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            CodecError::Decode("truncated Vorbis stream".to_string())
        }
        SymphoniaError::IoError(error) => {
            CodecError::Decode(format!("Vorbis input read failed: {error}"))
        }
    }
}

/// Encode mono or stereo PCM16 audio as a deterministic Ogg Vorbis stream.
///
/// The encoder is a pure-Rust port of libvorbis' VBR mode
/// (`zvidlib-vorbis-encoder`). `quality` maps 0..=100 to the Vorbis quality
/// knob 0.0..=1.0. The stream uses fixed serial `0x4E494E4F`, vendor
/// `NinoCut`, the standard three Vorbis header packets (identification alone
/// on the BOS page, comment and setup together on the second page), and audio
/// packets with the encoder's per-packet granule positions so the EOS granule
/// trims padded samples for gapless decoding. Output is deterministic.
/// Empty input returns `InvalidFrame`; channels other than mono/stereo and
/// unsupported sample rates return `Unsupported`; quality above 100 returns
/// `Encode`.
pub fn encode_ogg_vorbis(audio: &AudioBuffer, quality: u8) -> Result<Vec<u8>, CodecError> {
    if quality > 100 {
        return Err(CodecError::Encode(
            "Ogg Vorbis quality must be between 0 and 100".to_string(),
        ));
    }
    let channels = audio.channels();
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis encoding supports mono or stereo, got {channels} channels"
        )));
    }
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "Ogg Vorbis encoding requires at least one sample".to_string(),
        ));
    }
    if !(8_000..=192_000).contains(&audio.sample_rate()) {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis encoding supports sample rates 8000..=192000 Hz, got {} Hz",
            audio.sample_rate()
        )));
    }
    if audio.samples().len() as u64 > MAX_OGG_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis input exceeds the {MAX_OGG_PCM_SAMPLES}-sample limit"
        )));
    }
    let channels_usize = usize::from(channels);
    let input_frames = (audio.samples().len() / channels_usize) as u64;
    let max_frames = u64::from(audio.sample_rate()).saturating_mul(MAX_OGG_DURATION_SECONDS);
    if input_frames > max_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis input exceeds the {MAX_OGG_DURATION_SECONDS}-second limit"
        )));
    }
    let mut encoder = VorbisEncoder::new(
        audio.sample_rate(),
        channels,
        f32::from(quality) / 100.0,
    )
    .map_err(|error| CodecError::Unsupported(format!("Ogg Vorbis encode: {error}")))?;
    let headers = encoder.headers("NinoCut");
    let mut audio_packets: Vec<(Vec<u8>, u64)> = Vec::new();
    for chunk in audio.samples().chunks(4096 * channels_usize) {
        let pcm_f32: Vec<f32> = chunk.iter().map(|&sample| f32::from(sample) / 32768.0).collect();
        audio_packets.extend(
            encoder
                .encode(&pcm_f32)
                .map_err(|error| CodecError::Encode(format!("Vorbis encode failed: {error}")))?,
        );
    }
    audio_packets.extend(
        encoder
            .finish()
            .map_err(|error| CodecError::Encode(format!("Vorbis encode failed: {error}")))?,
    );
    if audio_packets.is_empty() {
        return Err(CodecError::Encode(
            "Vorbis encoder produced no audio packets".to_string(),
        ));
    }
    let mut writer = OggPageWriter::new(OGG_DEFAULT_SERIAL);
    writer.write_packet(&headers[0], 0, true, false)?;
    // The Vorbis encapsulation requires comment and setup packets together on
    // the second page whenever they fit in one page's lacing table.
    let mut lacing = Vec::new();
    let mut header_payload = Vec::new();
    let mut fits_one_page = true;
    for header in [&headers[1], &headers[2]] {
        let segments = header.len() / 255 + 1;
        if lacing.len() + segments > OGG_MAX_SEGMENTS {
            fits_one_page = false;
            break;
        }
        lacing.extend(std::iter::repeat(255u8).take(header.len() / 255));
        lacing.push((header.len() % 255) as u8);
        header_payload.extend_from_slice(header);
    }
    if fits_one_page {
        writer.write_page(0, 0, &lacing, &header_payload)?;
    } else {
        writer.write_packet(&headers[1], 0, false, false)?;
        writer.write_packet(&headers[2], 0, false, false)?;
    }
    let packet_total = audio_packets.len();
    for (index, (packet, granule)) in audio_packets.iter().enumerate() {
        let granule = i64::try_from(*granule).map_err(|_| {
            CodecError::Unsupported("Ogg Vorbis granule position overflows".to_string())
        })?;
        let is_last = index + 1 == packet_total;
        writer.write_packet(packet, granule, false, is_last)?;
    }
    Ok(writer.into_bytes())
}

/// Encode 48 kHz PCM16 audio as a deterministic Ogg Opus stream.
///
/// Supports 1 to 8 channels: mono/stereo use RFC 7845 mapping family 0, and
/// 3-8 channels use mapping family 1 with the standard Vorbis channel layout
/// (channel order FL, FC, FR, RL, RR, LFE for 5.1). Quality follows the
/// existing native Opus mapping in `0..=100`. The stream uses fixed serial
/// `0x4E494E4F`, RFC 7845 `OpusHead` (version 1, pre-skip 120), `OpusTags`
/// vendor `NinoCut` with no comments, and one 20 ms Opus packet per audio
/// page. The EOS page granule position trims trailing padding, so decoding
/// yields exactly the input sample frames.
pub fn encode_ogg_opus(audio: &AudioBuffer, quality: u8) -> Result<Vec<u8>, CodecError> {
    let input_samples = u64::try_from(audio.samples().len())
        .map_err(|_| CodecError::Unsupported("Ogg Opus input size overflows".to_string()))?;
    if input_samples > MAX_OGG_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "Ogg Opus input exceeds the {MAX_OGG_PCM_SAMPLES}-sample limit"
        )));
    }
    let encoded = crate::opus::encode_opus_ogg(audio, quality)?;
    if encoded.packets.is_empty() {
        return Err(CodecError::Encode(
            "Opus encoder produced no packets".to_string(),
        ));
    }
    let mut writer = OggPageWriter::new(OGG_DEFAULT_SERIAL);
    writer.write_packet(&encoded.opus_head, 0, true, false)?;
    let tags = build_opus_tags();
    writer.write_packet(&tags, 0, false, false)?;
    let frame_samples = u64::try_from(crate::opus::OPUS_FRAME_SAMPLES)
        .map_err(|_| CodecError::Encode("Opus frame size overflows".to_string()))?;
    let final_granule_u64 = encoded
        .input_samples
        .checked_add(u64::from(crate::opus::OPUS_PRE_SKIP))
        .ok_or_else(|| CodecError::Unsupported("Ogg Opus granule position overflows".to_string()))?;
    let packet_count = u64::try_from(encoded.packets.len())
        .map_err(|_| CodecError::Unsupported("Ogg Opus packet count overflows".to_string()))?;
    let decoded_total = packet_count
        .checked_mul(frame_samples)
        .ok_or_else(|| CodecError::Unsupported("Ogg Opus duration overflows".to_string()))?;
    if final_granule_u64 > decoded_total {
        return Err(CodecError::Encode(
            "Opus encoder produced too few samples for the stream duration".to_string(),
        ));
    }
    let final_granule = i64::try_from(final_granule_u64)
        .map_err(|_| CodecError::Unsupported("Ogg Opus granule position overflows".to_string()))?;
    let packet_total = encoded.packets.len();
    for (index, packet) in encoded.packets.iter().enumerate() {
        let is_last = index + 1 == packet_total;
        let granule = if is_last {
            final_granule
        } else {
            let completed = u64::try_from(index + 1)
                .map_err(|_| CodecError::Unsupported("Ogg Opus packet index overflows".to_string()))?
                .checked_mul(frame_samples)
                .ok_or_else(|| CodecError::Unsupported("Ogg Opus granule position overflows".to_string()))?;
            i64::try_from(completed)
                .map_err(|_| CodecError::Unsupported("Ogg Opus granule position overflows".to_string()))?
        };
        writer.write_packet(packet, granule, false, is_last)?;
    }
    Ok(writer.into_bytes())
}

/// Decode an Ogg Opus logical stream into 48 kHz PCM16.
pub(crate) fn decode_opus_stream(stream: &OggStream) -> Result<AudioBuffer, CodecError> {
    let first = stream
        .packets
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg Opus stream has no packets".to_string()))?;
    if !first.starts_with(b"OpusHead") {
        return Err(CodecError::Unsupported(
            "Ogg stream is not Opus".to_string(),
        ));
    }
    let tags = stream
        .packets
        .get(1)
        .ok_or_else(|| CodecError::Decode("Ogg Opus stream is missing OpusTags".to_string()))?;
    if !tags.starts_with(b"OpusTags") {
        return Err(CodecError::Decode(
            "Ogg Opus stream is missing OpusTags".to_string(),
        ));
    }
    validate_opus_tags(tags)?;
    let audio_packets = stream
        .packets
        .get(2..)
        .ok_or_else(|| CodecError::Decode("Ogg Opus stream has no audio packets".to_string()))?;
    if audio_packets.is_empty() {
        return Err(CodecError::Decode(
            "Ogg Opus stream contains no audio packets".to_string(),
        ));
    }
    let final_granule = if stream.eos && stream.final_granule >= 0 {
        u64::try_from(stream.final_granule)
            .map_err(|_| CodecError::Decode("Ogg Opus final granule position overflows".to_string()))?
    } else {
        return Err(CodecError::Decode(
            "Ogg Opus EOS page has no valid granule position".to_string(),
        ));
    };
    let mut audio_refs: Vec<&[u8]> = Vec::with_capacity(audio_packets.len());
    for packet in audio_packets {
        audio_refs.push(packet.as_slice());
    }
    crate::opus::decode_opus_ogg(
        &audio_refs,
        first,
        Some(final_granule),
        MAX_OGG_PCM_SAMPLES,
    )
}

/// Decode an Ogg Opus stream into 48 kHz PCM16.
///
/// Handles `OpusHead` pre-skip, `OpusTags`, mapping family 0 (mono/stereo) and
/// mapping family 1 (1-8 channels with RFC 7845 channel mapping), EOS granule
/// trimming, and bounds on input bytes, pages, packets, packet size, and
/// decoded PCM samples. Exactly one logical stream is accepted; use
/// [`decode_ogg_stream`] to select a stream by serial from a multiplexed Ogg
/// file.
pub fn decode_ogg_opus(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    decode_opus_stream(stream)
}

fn extract_ogg_stream_pages(bytes: &[u8], serial: u32) -> Result<Vec<u8>, CodecError> {
    let mut output = Vec::new();
    let mut offset = 0usize;
    let mut found = false;
    while offset < bytes.len() {
        let page = parse_ogg_page(bytes, offset)?;
        let page_end = offset
            .checked_add(page.total_len)
            .ok_or_else(|| CodecError::Decode("Ogg page offset overflows".to_string()))?;
        if page.serial == serial {
            let next_len = output
                .len()
                .checked_add(page.total_len)
                .ok_or_else(|| CodecError::Unsupported("Ogg stream size overflows".to_string()))?;
            if next_len > MAX_OGG_BYTES {
                return Err(CodecError::Unsupported(format!(
                    "Ogg stream exceeds the {MAX_OGG_BYTES}-byte limit"
                )));
            }
            let page_bytes = bytes
                .get(offset..page_end)
                .ok_or_else(|| CodecError::Decode("Ogg page is truncated".to_string()))?;
            output.extend_from_slice(page_bytes);
            found = true;
        }
        offset = page_end;
    }
    if !found {
        return Err(CodecError::Decode(format!(
            "Ogg logical stream serial {serial} has no pages"
        )));
    }
    Ok(output)
}

/// Decode one parsed Ogg Vorbis logical stream into PCM16 at the stream's
/// source sample rate, supporting 1-8 channels.
pub(crate) fn decode_vorbis_stream(
    bytes: &[u8],
    stream: &OggStream,
) -> Result<AudioBuffer, CodecError> {
    let first = stream
        .bos_packet()
        .ok_or_else(|| CodecError::Decode("Ogg Vorbis stream has no BOS packet".to_string()))?;
    if first.starts_with(b"OpusHead") {
        return Err(CodecError::Unsupported(
            "Ogg stream is Opus, not Vorbis".to_string(),
        ));
    }
    if !(first.len() >= 7 && first.first() == Some(&1) && first.get(1..7) == Some(&b"vorbis"[..])) {
        return Err(CodecError::Decode(
            "Ogg Vorbis stream has an invalid identification header".to_string(),
        ));
    }
    let ident = parse_vorbis_ident(first)?;
    if ident.channels == 0 || ident.channels > 8 {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis channel count {} is not supported (only 1 to 8)",
            ident.channels
        )));
    }
    let final_granule = if stream.eos && stream.final_granule >= 0 {
        u64::try_from(stream.final_granule)
            .map_err(|_| CodecError::Decode("Ogg Vorbis final granule position overflows".to_string()))?
    } else {
        return Err(CodecError::Decode(
            "Ogg Vorbis EOS page has no valid granule position".to_string(),
        ));
    };
    let max_frames = vorbis_max_frames(&ident);
    if final_granule == 0 {
        return Err(CodecError::Decode(
            "Ogg Vorbis stream contains no audio samples".to_string(),
        ));
    }
    if final_granule > max_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg Vorbis stream exceeds the native {max_frames}-frame limit"
        )));
    }
    let stream_bytes = extract_ogg_stream_pages(bytes, stream.serial)?;
    let cursor = Cursor::new(stream_bytes);
    let source = MediaSourceStream::new(Box::new(cursor), MediaSourceStreamOptions::default());
    let format_options = FormatOptions {
        enable_gapless: true,
        ..FormatOptions::default()
    };
    let mut reader = OggReader::try_new(source, &format_options).map_err(map_symphonia_error)?;
    let track = reader
        .tracks()
        .first()
        .cloned()
        .ok_or_else(|| CodecError::Decode("Ogg Vorbis stream has no tracks".to_string()))?;
    if track.codec_params.codec != CODEC_TYPE_VORBIS {
        return Err(CodecError::Unsupported(
            "Ogg stream track is not Vorbis".to_string(),
        ));
    }
    if let Some(sample_rate) = track.codec_params.sample_rate {
        if sample_rate != ident.sample_rate {
            return Err(CodecError::Decode(
                "Vorbis track sample rate disagrees with the identification header".to_string(),
            ));
        }
    }
    if let Some(channels) = track
        .codec_params
        .channels
        .map(|channels| channels.count())
    {
        if channels != usize::from(ident.channels) {
            return Err(CodecError::Decode(
                "Vorbis track channel count disagrees with the identification header".to_string(),
            ));
        }
    }
    let track_id = track.id;
    let params = track.codec_params;
    let mut decoder = VorbisDecoder::try_new(&params, &DecoderOptions::default())
        .map_err(map_symphonia_error)?;
    let channels_usize = usize::from(ident.channels);
    let channels_u8 = u8::try_from(ident.channels)
        .map_err(|_| CodecError::Unsupported("Vorbis channel count overflows".to_string()))?;
    let mut pcm: Vec<i16> = Vec::new();
    let mut total_frames = 0u64;
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(error) if is_symphonia_eof(&error) => break,
            Err(error) => return Err(map_symphonia_error(error)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(map_symphonia_error)?;
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let spec = *decoded.spec();
        let decoded_channels = spec.channels.count();
        if decoded_channels != channels_usize || spec.rate != ident.sample_rate {
            return Err(CodecError::Decode(
                "Vorbis decoder output format disagrees with the identification header".to_string(),
            ));
        }
        let frames_u64 = u64::try_from(frames)
            .map_err(|_| CodecError::Unsupported("decoded Vorbis frame count overflows".to_string()))?;
        let new_total = total_frames
            .checked_add(frames_u64)
            .ok_or_else(|| CodecError::Unsupported("decoded Vorbis sample count overflows".to_string()))?;
        if new_total > max_frames {
            return Err(CodecError::Unsupported(format!(
                "decoded Vorbis audio exceeds the native {max_frames}-frame limit"
            )));
        }
        let buffer = match decoded {
            AudioBufferRef::F32(buffer) => buffer,
            _ => {
                return Err(CodecError::Decode(
                    "Vorbis decoder returned an unexpected sample format".to_string(),
                ));
            }
        };
        let audio_ref: &symphonia_core::audio::AudioBuffer<f32> = &buffer;
        let mut planes: Vec<&[f32]> = Vec::with_capacity(channels_usize);
        for channel_index in 0..channels_usize {
            // Symphonia maps Vorbis channel order into its Channels layout;
            // read back in Vorbis channel order (FL, FC, FR, RL, RR, LFE) so
            // multichannel output matches Opus mapping family 1 order.
            let mapped_index = map_vorbis_channel(channels_u8, channel_index);
            let plane = audio_ref.chan(mapped_index);
            if plane.len() != frames {
                return Err(CodecError::Decode(
                    "Vorbis decoder plane length is inconsistent".to_string(),
                ));
            }
            planes.push(plane);
        }
        for frame_index in 0..frames {
            for plane in &planes {
                let sample = plane
                    .get(frame_index)
                    .copied()
                    .ok_or_else(|| CodecError::Decode("Vorbis planar buffer is undersized".to_string()))?;
                pcm.push(crate::opus::f32_to_i16(sample));
            }
        }
        total_frames = new_total;
    }
    if pcm.is_empty() || total_frames == 0 {
        return Err(CodecError::Decode(
            "Ogg Vorbis stream decoded no audio".to_string(),
        ));
    }
    if total_frames < final_granule {
        return Err(CodecError::Decode(
            "Vorbis stream ended before its EOS granule position".to_string(),
        ));
    }
    if total_frames > final_granule {
        let keep_samples = final_granule
            .checked_mul(u64::from(ident.channels))
            .and_then(|samples| usize::try_from(samples).ok())
            .ok_or_else(|| CodecError::Unsupported("Vorbis output size overflows".to_string()))?;
        if keep_samples > pcm.len() {
            return Err(CodecError::Decode(
                "Vorbis EOS granule trim exceeds decoded audio".to_string(),
            ));
        }
        pcm.truncate(keep_samples);
    }
    AudioBuffer::new(ident.sample_rate, ident.channels, pcm)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Decode an Ogg Vorbis stream into PCM16 (1-8 channels at the stream's source
/// sample rate) using Symphonia's pure-Rust Ogg/Vorbis decoder.
///
/// The stream is bounded to 256 MiB, 64,000,000 PCM samples, and 3,600 seconds.
/// Decoded f32 samples are converted to PCM16 deterministically by multiplying
/// by 32768, rounding to nearest, and clamping to `i16`. Gapless trimming uses
/// Symphonia's Ogg gapless packet trims and the EOS granule position. Output
/// channels are in Vorbis channel order (for 5.1: FL, FC, FR, RL, RR, LFE).
/// Exactly one logical stream is accepted; use [`decode_ogg_stream`] to select
/// a stream by serial from a multiplexed Ogg file.
pub fn decode_ogg_vorbis(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    validate_ogg_input_len(bytes.len())?;
    let ogg = inspect_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    decode_vorbis_stream(bytes, stream)
}

fn decode_ogg_selected(bytes: &[u8], stream: &OggStream) -> Result<AudioBuffer, CodecError> {
    let first = stream
        .bos_packet()
        .ok_or_else(|| CodecError::Decode("Ogg stream has no BOS packet".to_string()))?;
    if first.is_empty() {
        return Err(CodecError::Decode(
            "Ogg stream has an empty BOS packet".to_string(),
        ));
    }
    if first.starts_with(b"OpusHead") {
        decode_opus_stream(stream)
    } else if first.first() == Some(&1) && first.get(1..7) == Some(&b"vorbis"[..]) {
        decode_vorbis_stream(bytes, stream)
    } else if crate::ogg_flac::looks_like_ogg_flac_packet(first) {
        crate::ogg_flac::decode_ogg_flac_stream_audio(stream)
    } else {
        Err(CodecError::Unsupported(
            "Ogg stream codec is not supported natively (only Opus, Vorbis, and FLAC)".to_string(),
        ))
    }
}

/// Decode a multiplexed or chained Ogg file, returning one PCM16 buffer per
/// logical stream in BOS-page order.
///
/// Each logical stream is routed by its serial number and decoded with the
/// Opus or Vorbis decoder. Every stream must use a supported codec. Bounds on
/// input bytes, pages, packets, packet size, PCM samples, and duration apply.
pub fn decode_ogg_streams(bytes: &[u8]) -> Result<Vec<AudioBuffer>, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let mut decoded = Vec::with_capacity(ogg.streams.len());
    for stream in &ogg.streams {
        decoded.push(decode_ogg_selected(bytes, stream)?);
    }
    Ok(decoded)
}

/// Decode one logical Ogg stream selected by its serial number.
///
/// Supports Opus and Vorbis streams inside single-stream, multiplexed, or
/// chained Ogg files. Unknown serial numbers return `CodecError::Decode`.
pub fn decode_ogg_stream(bytes: &[u8], serial: u32) -> Result<AudioBuffer, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = ogg
        .streams
        .iter()
        .find(|stream| stream.serial == serial)
        .ok_or_else(|| {
            CodecError::Decode(format!("Ogg logical stream serial {serial} was not found"))
        })?;
    decode_ogg_selected(bytes, stream)
}

/// Return the serial numbers of all logical Ogg streams in BOS-page order.
pub fn ogg_stream_serials(bytes: &[u8]) -> Result<Vec<u32>, CodecError> {
    let ogg = inspect_ogg(bytes)?;
    Ok(ogg.streams.iter().map(|stream| stream.serial).collect())
}

/// Decode an Ogg Opus or Ogg Vorbis stream by inspecting the BOS identification
/// packet. Unknown Ogg codecs return `CodecError::Unsupported`. Exactly one
/// logical stream is accepted; use [`decode_ogg_streams`] or
/// [`decode_ogg_stream`] for multiplexed files.
pub fn decode_ogg(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    decode_ogg_selected(bytes, stream)
}

/// Probe an Ogg stream's audio codec, sample rate, channels, and duration from
/// its BOS identification packet and EOS granule position.
pub(crate) fn probe_ogg(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let ogg = inspect_ogg(bytes)?;
    let stream = ogg
        .streams
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg file has no logical streams".to_string()))?;
    let first = stream
        .bos_packet()
        .ok_or_else(|| CodecError::Decode("Ogg stream has no BOS packet".to_string()))?;
    let mut info = MediaInfo::empty(crate::ContainerFormat::Ogg);
    info.stream_count = u32::try_from(ogg.streams.len()).ok();
    if first.starts_with(b"OpusHead") {
        let head = crate::opus::parse_opus_head_ogg(first)?;
        info.has_audio = true;
        info.audio_sample_rate = Some(crate::opus::OPUS_SAMPLE_RATE);
        info.audio_channels = Some(head.channels);
        info.audio_codec = Some("opus".to_string());
        if stream.eos && stream.final_granule >= 0 {
            if let Ok(granule) = u64::try_from(stream.final_granule) {
                let pre_skip = u64::from(head.pre_skip);
                if granule >= pre_skip {
                    let frames = granule - pre_skip;
                    let duration_ms = frames_to_ms(frames, crate::opus::OPUS_SAMPLE_RATE);
                    info.audio_sample_frames = Some(frames);
                    info.audio_duration_ms = duration_ms;
                    info.duration_ms = duration_ms;
                }
            }
        }
    } else if first.first() == Some(&1) && first.get(1..7) == Some(&b"vorbis"[..]) {
        let ident = parse_vorbis_ident(first)?;
        info.has_audio = true;
        info.audio_sample_rate = Some(ident.sample_rate);
        info.audio_channels = Some(ident.channels);
        info.audio_codec = Some("vorbis".to_string());
        if stream.eos && stream.final_granule >= 0 {
            if let Ok(frames) = u64::try_from(stream.final_granule) {
                let duration_ms = frames_to_ms(frames, ident.sample_rate);
                info.audio_sample_frames = Some(frames);
                info.audio_duration_ms = duration_ms;
                info.duration_ms = duration_ms;
            }
        }
    } else if crate::ogg_flac::looks_like_ogg_flac_packet(first) {
        return crate::ogg_flac::probe_ogg_flac_stream(
            first,
            stream.eos,
            stream.final_granule,
            ogg.streams.len(),
        );
    } else if first.is_empty() {
        return Err(CodecError::Decode(
            "Ogg stream has an empty BOS packet".to_string(),
        ));
    } else {
        return Err(CodecError::Unsupported(
            "Ogg stream codec is not supported natively (only Opus, Vorbis, and FLAC)".to_string(),
        ));
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_OGG_BYTES, MAX_OGG_PACKETS, OGG_DEFAULT_SERIAL, OggPageWriter, compute_page_crc,
        decode_ogg, decode_ogg_opus, decode_ogg_stream, decode_ogg_streams, decode_ogg_vorbis,
        demux_ogg, encode_ogg_opus, encode_ogg_vorbis, inspect_ogg, ogg_stream_serials,
        parse_ogg_page, probe_ogg, validate_ogg_input_len,
    };
    use crate::{AudioBuffer, CodecError, ContainerFormat};

    fn parse_pages(bytes: &[u8]) -> Vec<(u8, i64, u32, u32, usize)> {
        let mut pages = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let page = parse_ogg_page(bytes, offset).unwrap();
            pages.push((
                page.header_type,
                page.granule_position,
                page.serial,
                page.sequence,
                page.total_len,
            ));
            offset += page.total_len;
        }
        pages
    }

    fn tone_audio(channels: u16, frames: usize) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for index in 0..frames {
            let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
            let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
            samples.push((left * 12_000.0).round() as i16);
            if channels == 2 {
                samples.push((right * 12_000.0).round() as i16);
            }
        }
        AudioBuffer::new(48_000, channels, samples).unwrap()
    }

    #[test]
    fn ogg_writer_and_parser_reassemble_packets_over_255_segments() {
        let packet_len = 65_025 + 1_234;
        let packet: Vec<u8> = (0..packet_len)
            .map(|index| ((index * 31 + 7) % 251) as u8)
            .collect();
        let mut writer = OggPageWriter::new(OGG_DEFAULT_SERIAL);
        writer.write_packet(&packet, 12_345, true, true).unwrap();
        let bytes = writer.into_bytes();
        let pages = parse_pages(&bytes);
        assert!(pages.len() >= 2);
        assert_eq!(pages[0].0 & 0x02, 0x02, "first page must be BOS");
        assert_eq!(pages[0].0 & 0x04, 0, "BOS page cannot be EOS for a split packet");
        assert_eq!(pages[0].1, -1);
        assert_eq!(pages.last().unwrap().0 & 0x01, 0x01, "continued page flag");
        assert_eq!(pages.last().unwrap().0 & 0x04, 0x04, "EOS page flag");
        assert_eq!(pages.last().unwrap().1, 12_345);
        for (index, page) in pages.iter().enumerate() {
            assert_eq!(page.2, OGG_DEFAULT_SERIAL);
            assert_eq!(page.3, index as u32);
        }
        let parsed = demux_ogg(&bytes).unwrap();
        assert_eq!(parsed.streams.len(), 1);
        assert_eq!(parsed.streams[0].packets.len(), 1);
        assert_eq!(parsed.streams[0].packets[0], packet);
        assert!(parsed.streams[0].eos);
        assert_eq!(parsed.streams[0].final_granule, 12_345);

        // Exactly 255*255 bytes requires a trailing zero lacing segment on a
        // second continued page.
        let boundary_packet = vec![0x5Au8; 65_025];
        let mut writer = OggPageWriter::new(7);
        writer.write_packet(&boundary_packet, 99, true, true).unwrap();
        let bytes = writer.into_bytes();
        let pages = parse_pages(&bytes);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[1].0 & 0x01, 0x01);
        let parsed = demux_ogg(&bytes).unwrap();
        assert_eq!(parsed.streams[0].packets[0], boundary_packet);
    }

    #[test]
    fn ogg_parser_handles_multiple_packets_per_page_and_empty_packet() {
        let mut writer = OggPageWriter::new(11);
        // One page with two packets: 3 bytes and 2 bytes.
        writer.write_page(0x02, 0, &[3, 2], b"abcde").unwrap();
        // EOS page with an empty packet.
        writer.write_page(0x04, 5, &[0], b"").unwrap();
        let bytes = writer.into_bytes();
        let parsed = demux_ogg(&bytes).unwrap();
        assert_eq!(parsed.streams[0].packets.len(), 3);
        assert_eq!(parsed.streams[0].packets[0], b"abc");
        assert_eq!(parsed.streams[0].packets[1], b"de");
        assert_eq!(parsed.streams[0].packets[2], b"");
    }

    #[test]
    fn ogg_parser_rejects_bad_crc_truncation_sequence_and_limits() {
        let mut writer = OggPageWriter::new(42);
        writer.write_packet(b"hello Ogg", 0, true, false).unwrap();
        writer.write_packet(b"world", 5, false, true).unwrap();
        let valid = writer.into_bytes();
        let pages = parse_pages(&valid);
        assert_eq!(pages.len(), 2);

        let mut bad_crc = valid.clone();
        bad_crc[22] ^= 0x01;
        assert!(matches!(
            demux_ogg(&bad_crc).unwrap_err(),
            CodecError::Decode(_)
        ));
        let mut bad_payload = valid.clone();
        let last = bad_payload.len() - 1;
        bad_payload[last] ^= 0x01;
        assert!(matches!(
            demux_ogg(&bad_payload).unwrap_err(),
            CodecError::Decode(_)
        ));
        assert!(matches!(
            demux_ogg(&valid[..valid.len() - 1]).unwrap_err(),
            CodecError::Decode(_)
        ));
        // Cut at a page boundary so only the non-EOS first page remains.
        let first_page_len = pages[0].4;
        assert!(matches!(
            demux_ogg(&valid[..first_page_len]).unwrap_err(),
            CodecError::Decode(_)
        ));
        let mut bad_version = valid.clone();
        bad_version[4] = 1;
        let crc = compute_page_crc(&bad_version[..first_page_len]);
        bad_version[22..26].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            demux_ogg(&bad_version).unwrap_err(),
            CodecError::Unsupported(_)
        ));

        // Sequence gap on the second page.
        let mut bad_sequence = valid.clone();
        let seq_offset = first_page_len + 18;
        bad_sequence[seq_offset..seq_offset + 4].copy_from_slice(&7u32.to_le_bytes());
        let page2 = &mut bad_sequence[first_page_len..];
        let crc = compute_page_crc(page2);
        page2[22..26].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            demux_ogg(&bad_sequence).unwrap_err(),
            CodecError::Decode(_)
        ));

        // Missing EOS.
        let mut writer = OggPageWriter::new(43);
        writer.write_packet(b"no eos", 0, true, false).unwrap();
        assert!(matches!(
            demux_ogg(&writer.into_bytes()).unwrap_err(),
            CodecError::Decode(_)
        ));

        // Continued flag mismatch: strip the flag from the second page of a
        // split packet and fix its CRC.
        let packet = vec![0x33u8; 65_025];
        let mut writer = OggPageWriter::new(44);
        writer.write_packet(&packet, 10, true, true).unwrap();
        let mut split = writer.into_bytes();
        let pages = parse_pages(&split);
        let second_offset = pages[0].4;
        split[second_offset + 5] &= !0x01;
        let page2 = &mut split[second_offset..];
        let crc = compute_page_crc(page2);
        page2[22..26].copy_from_slice(&crc.to_le_bytes());
        assert!(matches!(
            demux_ogg(&split).unwrap_err(),
            CodecError::Decode(_)
        ));

        assert!(matches!(
            validate_ogg_input_len(MAX_OGG_BYTES + 1).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn ogg_opus_round_trips_mono_stereo_deterministically() {
        for channels in [1u16, 2u16] {
            let audio = tone_audio(channels, 4_800);
            let first = encode_ogg_opus(&audio, 80).unwrap();
            let second = encode_ogg_opus(&audio, 80).unwrap();
            assert_eq!(first, second, "Ogg Opus encoding must be deterministic");
            assert!(first.starts_with(b"OggS"));
            let pages = parse_pages(&first);
            assert_eq!(pages[0].0 & 0x02, 0x02);
            assert_eq!(pages.last().unwrap().0 & 0x04, 0x04);
            assert_eq!(pages[0].2, OGG_DEFAULT_SERIAL);
            assert_eq!(pages[0].1, 0);

            let parsed = demux_ogg(&first).unwrap();
            let stream = &parsed.streams[0];
            assert_eq!(stream.packets.len(), 2 + 6);
            assert!(stream.packets[0].starts_with(b"OpusHead"));
            assert!(stream.packets[1].starts_with(b"OpusTags"));
            assert!(stream.packets[1]
                .windows(b"NinoCut".len())
                .any(|window| window == b"NinoCut"));
            let head = crate::opus::parse_opus_head_ogg(&stream.packets[0]).unwrap();
            assert_eq!(head.channels, channels);
            assert_eq!(head.pre_skip, crate::opus::OPUS_PRE_SKIP);
            assert_eq!(head.input_sample_rate, 48_000);
            assert_eq!(stream.final_granule, 4_800 + i64::from(crate::opus::OPUS_PRE_SKIP));

            let decoded = decode_ogg_opus(&first).unwrap();
            assert_eq!(decoded.sample_rate(), 48_000);
            assert_eq!(decoded.channels(), channels);
            assert_eq!(decoded.samples().len(), audio.samples().len());
            assert!(decoded.samples().iter().any(|sample| *sample != 0));
            let mean_error: f64 = audio
                .samples()
                .iter()
                .zip(decoded.samples())
                .map(|(left, right)| f64::from((i32::from(*left) - i32::from(*right)).abs()))
                .sum::<f64>()
                / audio.samples().len() as f64;
            assert!(mean_error < 4_000.0, "Opus Ogg mean error too high: {mean_error}");

            let via_auto = decode_ogg(&first).unwrap();
            assert_eq!(via_auto, decoded);
            let info = probe_ogg(&first).unwrap();
            assert_eq!(info.container, ContainerFormat::Ogg);
            assert_eq!(info.audio_codec.as_deref(), Some("opus"));
            assert_eq!(info.audio_sample_rate, Some(48_000));
            assert_eq!(info.audio_channels, Some(channels));
            assert_eq!(info.audio_sample_frames, Some(4_800));
            assert_eq!(info.audio_duration_ms, Some(100));
        }
    }

    #[test]
    fn ogg_opus_round_trips_short_audio_after_pre_skip() {
        let audio = tone_audio(2, 649);
        let bytes = encode_ogg_opus(&audio, 60).unwrap();
        let decoded = decode_ogg_opus(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), 2);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        assert!(decoded.samples().iter().any(|sample| *sample != 0));
    }

    #[test]
    fn ogg_opus_mapping_family_one_stereo_decodes() {
        let audio = tone_audio(2, 960);
        let bytes = encode_ogg_opus(&audio, 70).unwrap();
        let parsed = demux_ogg(&bytes).unwrap();
        let mut packets: Vec<Vec<u8>> = parsed.streams[0].packets.clone();
        // Rewrite OpusHead to mapping family 1 stereo (N=1, M=1, mapping 0,1).
        let mut head = packets[0].clone();
        head[18] = 1;
        head.push(1);
        head.push(1);
        head.push(0);
        head.push(1);
        packets[0] = head;
        let audio_refs: Vec<&[u8]> = packets[2..].iter().map(Vec::as_slice).collect();
        let final_granule = 960 + u64::from(crate::opus::OPUS_PRE_SKIP);
        let decoded = crate::opus::decode_opus_ogg(
            &audio_refs,
            &packets[0],
            Some(final_granule),
            super::MAX_OGG_PCM_SAMPLES,
        )
        .unwrap();
        assert_eq!(decoded.channels(), 2);
        assert_eq!(decoded.samples().len(), 960 * 2);
    }

    #[test]
    fn ogg_opus_rejects_invalid_inputs_and_malformed_streams() {
        let audio = tone_audio(1, 960);
        assert!(matches!(
            encode_ogg_opus(&audio, 101).unwrap_err(),
            CodecError::Encode(_)
        ));
        let wrong_rate = AudioBuffer::new(44_100, 1, audio.samples().to_vec()).unwrap();
        assert!(matches!(
            encode_ogg_opus(&wrong_rate, 50).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let empty = AudioBuffer::new(48_000, 1, Vec::new()).unwrap();
        assert!(matches!(
            encode_ogg_opus(&empty, 50).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));

        let valid = encode_ogg_opus(&audio, 70).unwrap();
        let first_page_len = parse_pages(&valid)[0].4;
        assert!(matches!(
            decode_ogg_opus(&valid[..first_page_len]).unwrap_err(),
            CodecError::Decode(_)
        ));
        assert!(matches!(
            decode_ogg_opus(b"not an ogg stream").unwrap_err(),
            CodecError::Decode(_)
        ));

        // Unknown Ogg codec returns typed Unsupported.
        let mut writer = OggPageWriter::new(99);
        writer.write_packet(b"UnknownCodecHeader", 0, true, true).unwrap();
        let unknown = writer.into_bytes();
        assert!(matches!(
            decode_ogg(&unknown).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            probe_ogg(&unknown).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            decode_ogg_opus(&unknown).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            decode_ogg_vorbis(&unknown).unwrap_err(),
            CodecError::Decode(_) | CodecError::Unsupported(_)
        ));

        // Malformed OpusTags is rejected.
        let mut writer = OggPageWriter::new(100);
        writer.write_packet(&build_fake_opus_head(), 0, true, false).unwrap();
        writer.write_packet(b"OpusTags\xff\xff\xff\xff", 0, false, false).unwrap();
        writer.write_packet(&[0x78], 129, false, true).unwrap();
        assert!(matches!(
            decode_ogg_opus(&writer.into_bytes()).unwrap_err(),
            CodecError::Decode(_)
        ));
        assert!(MAX_OGG_PACKETS > 0);
        assert!(inspect_ogg(&unknown).is_ok());
    }

    fn multichannel_tone(channels: u16, frames: usize, sample_rate: u32) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for index in 0..frames {
            for channel in 0..channels {
                let frequency = 220.0 + 110.0 * f32::from(channel);
                let sample = (index as f32 * frequency / sample_rate as f32
                    * std::f32::consts::TAU)
                    .sin()
                    * 9_000.0;
                samples.push(sample.round() as i16);
            }
        }
        AudioBuffer::new(sample_rate, channels, samples).unwrap()
    }

    fn rewrite_serial(bytes: &[u8], serial: u32) -> Vec<u8> {
        let mut output = bytes.to_vec();
        let mut offset = 0usize;
        while offset < output.len() {
            let page = parse_ogg_page(&output, offset).unwrap();
            let len = page.total_len;
            output[offset + 14..offset + 18].copy_from_slice(&serial.to_le_bytes());
            let crc = compute_page_crc(&output[offset..offset + len]);
            output[offset + 22..offset + 26].copy_from_slice(&crc.to_le_bytes());
            offset += len;
        }
        output
    }

    fn split_pages(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut pages = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let page = parse_ogg_page(bytes, offset).unwrap();
            let end = offset + page.total_len;
            pages.push(bytes[offset..end].to_vec());
            offset = end;
        }
        pages
    }

    fn interleave_pages(streams: &[Vec<u8>]) -> Vec<u8> {
        let page_lists: Vec<Vec<Vec<u8>>> = streams.iter().map(|bytes| split_pages(bytes)).collect();
        let max_pages = page_lists.iter().map(Vec::len).max().unwrap_or(0);
        let mut output = Vec::new();
        for index in 0..max_pages {
            for pages in &page_lists {
                if let Some(page) = pages.get(index) {
                    output.extend_from_slice(page);
                }
            }
        }
        output
    }

    #[test]
    fn ogg_vorbis_encoder_round_trips_deterministically() {
        for (channels, rate) in [(1u16, 48_000u32), (2, 44_100), (2, 48_000)] {
            let frames = 12_000usize;
            let audio = multichannel_tone(channels, frames, rate);
            let first = encode_ogg_vorbis(&audio, 50).unwrap();
            let second = encode_ogg_vorbis(&audio, 50).unwrap();
            assert_eq!(first, second, "Ogg Vorbis encoding must be deterministic");
            assert!(first.starts_with(b"OggS"));
            let parsed = demux_ogg(&first).unwrap();
            let stream = &parsed.streams[0];
            assert_eq!(stream.serial, OGG_DEFAULT_SERIAL);
            assert!(stream.packets[0].starts_with(&[1, b'v', b'o', b'r', b'b', b'i', b's']));
            assert!(stream.packets[1].starts_with(&[3, b'v', b'o', b'r', b'b', b'i', b's']));
            assert!(stream.packets[2].starts_with(&[5, b'v', b'o', b'r', b'b', b'i', b's']));
            assert_eq!(stream.final_granule, frames as i64);

            let decoded = decode_ogg_vorbis(&first).unwrap();
            assert_eq!(decoded.sample_rate(), rate);
            assert_eq!(decoded.channels(), channels);
            assert_eq!(decoded.samples().len(), frames * usize::from(channels));
            let energy: i64 = decoded
                .samples()
                .iter()
                .map(|&sample| i64::from(sample) * i64::from(sample))
                .sum();
            assert!(energy > 0, "decoded Vorbis must not be silent");
            let mean_error: f64 = decoded
                .samples()
                .iter()
                .zip(audio.samples())
                .map(|(&left, &right)| f64::from((i32::from(left) - i32::from(right)).abs()))
                .sum::<f64>()
                / decoded.samples().len() as f64;
            assert!(mean_error < 4_000.0, "Vorbis mean error too high: {mean_error}");
            assert_eq!(decode_ogg(&first).unwrap(), decoded);
            let info = probe_ogg(&first).unwrap();
            assert_eq!(info.container, ContainerFormat::Ogg);
            assert_eq!(info.audio_codec.as_deref(), Some("vorbis"));
            assert_eq!(info.audio_sample_rate, Some(rate));
            assert_eq!(info.audio_channels, Some(channels));
            assert_eq!(info.audio_sample_frames, Some(frames as u64));
            assert_eq!(info.audio_duration_ms, Some((frames as u64 * 1_000) / u64::from(rate)));
        }
        let mono = multichannel_tone(1, 480, 48_000);
        assert!(matches!(
            encode_ogg_vorbis(&mono, 101).unwrap_err(),
            CodecError::Encode(_)
        ));
        let empty = AudioBuffer::new(48_000, 1, Vec::new()).unwrap();
        assert!(matches!(
            encode_ogg_vorbis(&empty, 50).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
        let three = multichannel_tone(3, 480, 48_000);
        assert!(matches!(
            encode_ogg_vorbis(&three, 50).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let low_rate = AudioBuffer::new(7_999, 1, mono.samples().to_vec()).unwrap();
        assert!(matches!(
            encode_ogg_vorbis(&low_rate, 50).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let high_rate = AudioBuffer::new(192_001, 1, mono.samples().to_vec()).unwrap();
        assert!(matches!(
            encode_ogg_vorbis(&high_rate, 50).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn ogg_opus_multichannel_mapping_family_one_round_trips() {
        for channels in 3u16..=8 {
            let audio = multichannel_tone(channels, 2_400, 48_000);
            let first = encode_ogg_opus(&audio, 70).unwrap();
            let second = encode_ogg_opus(&audio, 70).unwrap();
            assert_eq!(first, second, "multichannel Ogg Opus must be deterministic");
            let parsed = demux_ogg(&first).unwrap();
            let head = crate::opus::parse_opus_head_ogg(&parsed.streams[0].packets[0]).unwrap();
            assert_eq!(head.channels, channels);
            assert_eq!(head.channel_mapping.as_ref().map(Vec::len), Some(usize::from(channels)));
            assert_eq!(parsed.streams[0].final_granule, 2_400 + i64::from(crate::opus::OPUS_PRE_SKIP));

            let decoded = decode_ogg_opus(&first).unwrap();
            assert_eq!(decoded.sample_rate(), 48_000);
            assert_eq!(decoded.channels(), channels);
            assert_eq!(decoded.samples().len(), audio.samples().len());
            for channel in 0..usize::from(channels) {
                let energy: i64 = decoded
                    .samples()
                    .chunks_exact(usize::from(channels))
                    .map(|frame| i64::from(frame[channel]) * i64::from(frame[channel]))
                    .sum();
                assert!(energy > 0, "channel {channel} of {channels} decoded silent");
            }
            assert_eq!(decode_ogg(&first).unwrap(), decoded);
            let info = probe_ogg(&first).unwrap();
            assert_eq!(info.audio_codec.as_deref(), Some("opus"));
            assert_eq!(info.audio_channels, Some(channels));
            assert_eq!(info.audio_sample_frames, Some(2_400));
        }
    }

    #[test]
    fn ogg_multiplexed_logical_streams_route_by_serial() {
        let mono_audio = multichannel_tone(1, 1_920, 48_000);
        let stereo_audio = multichannel_tone(2, 1_440, 48_000);
        let first_stream = encode_ogg_opus(&mono_audio, 60).unwrap();
        let second_stream = rewrite_serial(
            &encode_ogg_opus(&stereo_audio, 60).unwrap(),
            0x1122_3344,
        );
        let multiplexed = interleave_pages(&[first_stream, second_stream.clone()]);
        assert_eq!(
            ogg_stream_serials(&multiplexed).unwrap(),
            vec![OGG_DEFAULT_SERIAL, 0x1122_3344]
        );
        let decoded = decode_ogg_streams(&multiplexed).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].channels(), 1);
        assert_eq!(decoded[0].samples().len(), 1_920);
        assert_eq!(decoded[1].channels(), 2);
        assert_eq!(decoded[1].samples().len(), 1_440 * 2);
        assert_eq!(
            decode_ogg_stream(&multiplexed, 0x1122_3344).unwrap(),
            decoded[1]
        );
        assert_eq!(
            decode_ogg_stream(&multiplexed, OGG_DEFAULT_SERIAL).unwrap(),
            decoded[0]
        );
        assert!(matches!(
            decode_ogg(&multiplexed).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        assert!(matches!(
            decode_ogg_stream(&multiplexed, 0xdead_beef).unwrap_err(),
            CodecError::Decode(_)
        ));
        let info = probe_ogg(&multiplexed).unwrap();
        assert_eq!(info.stream_count, Some(2));
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));

        // Multiplex an Opus stream with a Vorbis stream.
        let vorbis_stream = rewrite_serial(
            &encode_ogg_vorbis(&stereo_audio, 50).unwrap(),
            0x5566_7788,
        );
        let mixed = interleave_pages(&[second_stream.clone(), vorbis_stream]);
        let decoded = decode_ogg_streams(&mixed).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].channels(), 2);
        assert_eq!(decoded[1].channels(), 2);
        assert_eq!(decoded[1].samples().len(), 1_440 * 2);
    }

    fn build_fake_opus_head() -> Vec<u8> {
        let mut head = Vec::new();
        head.extend_from_slice(b"OpusHead");
        head.push(1);
        head.push(1);
        head.extend_from_slice(&120u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        head
    }
}
