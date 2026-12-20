//! Deterministic Ogg FLAC mapping version 1.0 muxer/demuxer.
//!
//! The mapping follows the official FLAC-to-Ogg mapping version 1.0: the
//! first packet is the 51-byte identification header (`0x7F "FLAC"` major 1,
//! minor 0, big-endian header-packet count, `"fLaC"` and the STREAMINFO
//! metadata block including its 4-byte block header) alone on a 79-byte BOS
//! page with granule 0. Subsequent header packets each carry one native FLAC
//! metadata block (the first must be `VORBIS_COMMENT`); audio packets each
//! carry one native FLAC frame. Granules are cumulative decoded sample counts.
//!
//! Decoding validates the mapping header and version, metadata packet
//! structure, STREAMINFO format and totals, one complete frame per audio
//! packet, final granule and EOS state, and delegates sample decoding to the
//! existing bounded FLAC decoder by reconstructing a native FLAC stream.
//! All limits (Ogg bytes/pages/packets/packet size/samples/duration and FLAC
//! coded bytes/PCM samples) are enforced with typed errors.

use crate::flac::{
    FlacAudio, MAX_FLAC_CODED_BYTES, MAX_FLAC_PCM_SAMPLES, validate_extended_format_decode,
    validate_wrapper_format,
};
use crate::ogg::{
    MAX_OGG_DURATION_SECONDS, MAX_OGG_PACKET_BYTES, MAX_OGG_PACKETS, MAX_OGG_PCM_SAMPLES,
    OGG_DEFAULT_SERIAL, OggPageWriter, OggStream, demux_ogg, frames_to_ms, inspect_ogg,
    single_ogg_stream,
};
use crate::{AudioBuffer, CodecError, MediaInfo};

const OGG_FLAC_PACKET_TYPE: u8 = 0x7f;
const OGG_FLAC_MAPPING_MAJOR: u8 = 1;
const OGG_FLAC_MAPPING_MINOR: u8 = 0;
const OGG_FLAC_IDENT_HEADER_BYTES: usize = 51;
const OGG_FLAC_FIRST_PAGE_BYTES: usize = 79;
const OGG_FLAC_STREAMINFO_BYTES: usize = 34;
const OGG_FLAC_VENDOR: &[u8] = b"NinoCut";
const FLAC_BLOCK_STREAMINFO: u8 = 0;
const FLAC_BLOCK_VORBIS_COMMENT: u8 = 4;
const FLAC_BLOCK_INVALID: u8 = 127;
const OGG_FLAC_FIRST_AUDIO_PACKET_INDEX: usize = 2; // identification + VORBIS_COMMENT

/// Returns true when an Ogg BOS packet carries the Ogg FLAC mapping signature.
pub(crate) fn looks_like_ogg_flac_packet(packet: &[u8]) -> bool {
    packet.len() >= 5
        && packet[0] == OGG_FLAC_PACKET_TYPE
        && packet.get(1..5) == Some(&b"FLAC"[..])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OggFlacStreamInfo {
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
    pub(crate) bits_per_sample: u8,
    pub(crate) total_samples: u64,
}

#[derive(Clone, Debug)]
struct OggFlacIdentification {
    header_packets: u16,
    streaminfo: OggFlacStreamInfo,
    streaminfo_payload: [u8; OGG_FLAC_STREAMINFO_BYTES],
}

pub(crate) fn read_u24_be(bytes: &[u8]) -> Option<u32> {
    let slice = bytes.get(..3)?;
    Some((u32::from(slice[0]) << 16) | (u32::from(slice[1]) << 8) | u32::from(slice[2]))
}

pub(crate) fn parse_streaminfo_payload(
    payload: &[u8; OGG_FLAC_STREAMINFO_BYTES],
) -> Result<OggFlacStreamInfo, CodecError> {
    let min_block_size = u16::from_be_bytes([payload[0], payload[1]]);
    let max_block_size = u16::from_be_bytes([payload[2], payload[3]]);
    let min_frame_size =
        (u32::from(payload[4]) << 16) | (u32::from(payload[5]) << 8) | u32::from(payload[6]);
    let max_frame_size =
        (u32::from(payload[7]) << 16) | (u32::from(payload[8]) << 8) | u32::from(payload[9]);
    if min_block_size < 16 || max_block_size < 16 || min_block_size > max_block_size {
        return Err(CodecError::Decode(format!(
            "FLAC STREAMINFO block size range {min_block_size}..={max_block_size} is invalid"
        )));
    }
    if min_frame_size != 0 && max_frame_size != 0 && min_frame_size > max_frame_size {
        return Err(CodecError::Decode(format!(
            "FLAC STREAMINFO frame size range {min_frame_size}..={max_frame_size} is invalid"
        )));
    }
    let packed = u64::from_be_bytes([
        payload[10], payload[11], payload[12], payload[13], payload[14], payload[15], payload[16],
        payload[17],
    ]);
    let sample_rate = u32::try_from(packed >> 44)
        .map_err(|_| CodecError::Decode("FLAC STREAMINFO sample rate overflows".to_string()))?;
    let channels_raw = u16::try_from((packed >> 41) & 0x07)
        .map_err(|_| CodecError::Decode("FLAC STREAMINFO channels overflow".to_string()))?;
    let channels = channels_raw
        .checked_add(1)
        .ok_or_else(|| CodecError::Decode("FLAC STREAMINFO channels overflow".to_string()))?;
    let bits_raw = u8::try_from((packed >> 36) & 0x1f)
        .map_err(|_| CodecError::Decode("FLAC STREAMINFO bit depth overflows".to_string()))?;
    let bits_per_sample = bits_raw
        .checked_add(1)
        .ok_or_else(|| CodecError::Decode("FLAC STREAMINFO bit depth overflows".to_string()))?;
    let total_samples = packed & 0x0000_000f_ffff_ffff;
    let (channels, bits_per_sample) =
        validate_extended_format_decode(sample_rate, u32::from(channels), u32::from(bits_per_sample))?;
    Ok(OggFlacStreamInfo {
        sample_rate,
        channels,
        bits_per_sample,
        total_samples,
    })
}

fn parse_ogg_flac_identification(packet: &[u8]) -> Result<OggFlacIdentification, CodecError> {
    if packet.is_empty() {
        return Err(CodecError::Decode(
            "Ogg FLAC identification header is empty".to_string(),
        ));
    }
    if !looks_like_ogg_flac_packet(packet) {
        return Err(CodecError::Unsupported(
            "Ogg stream is not Ogg FLAC".to_string(),
        ));
    }
    if packet.len() != OGG_FLAC_IDENT_HEADER_BYTES {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC identification header must be {OGG_FLAC_IDENT_HEADER_BYTES} bytes, got {}",
            packet.len()
        )));
    }
    let major = packet[5];
    if major != OGG_FLAC_MAPPING_MAJOR {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC mapping major version {major} is not supported"
        )));
    }
    let minor = packet[6];
    if minor != OGG_FLAC_MAPPING_MINOR {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC mapping version 1.{minor} is not supported"
        )));
    }
    let header_packets = u16::from_be_bytes([packet[7], packet[8]]);
    if packet.get(9..13) != Some(&b"fLaC"[..]) {
        return Err(CodecError::Decode(
            "Ogg FLAC identification header is missing the native fLaC signature".to_string(),
        ));
    }
    let block_header = packet[13];
    let last_metadata_block = block_header & 0x80 != 0;
    let block_type = block_header & 0x7f;
    let block_length = read_u24_be(&packet[14..17])
        .ok_or_else(|| CodecError::Decode("truncated Ogg FLAC STREAMINFO header".to_string()))?
        as usize;
    if block_type != FLAC_BLOCK_STREAMINFO {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC identification header block type {block_type} is not STREAMINFO"
        )));
    }
    if block_length != OGG_FLAC_STREAMINFO_BYTES {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC STREAMINFO block must be {OGG_FLAC_STREAMINFO_BYTES} bytes, got {block_length}"
        )));
    }
    if last_metadata_block {
        return Err(CodecError::Decode(
            "Ogg FLAC STREAMINFO block must not set the last-metadata-block flag because metadata packets must follow".to_string(),
        ));
    }
    let payload_slice = packet
        .get(17..OGG_FLAC_IDENT_HEADER_BYTES)
        .ok_or_else(|| CodecError::Decode("truncated Ogg FLAC STREAMINFO payload".to_string()))?;
    let mut streaminfo_payload = [0u8; OGG_FLAC_STREAMINFO_BYTES];
    streaminfo_payload.copy_from_slice(payload_slice);
    let streaminfo = parse_streaminfo_payload(&streaminfo_payload)?;
    Ok(OggFlacIdentification {
        header_packets,
        streaminfo,
        streaminfo_payload,
    })
}

fn decode_utf8_number(bytes: &[u8]) -> Result<(u64, usize), String> {
    let first = *bytes
        .first()
        .ok_or_else(|| "truncated FLAC frame sequence number".to_string())?;
    let (mut value, extra) = match first {
        0x00..=0x7f => (u64::from(first), 0usize),
        0xc0..=0xdf => (u64::from(first & 0x1f), 1usize),
        0xe0..=0xef => (u64::from(first & 0x0f), 2usize),
        0xf0..=0xf7 => (u64::from(first & 0x07), 3usize),
        0xf8..=0xfb => (u64::from(first & 0x03), 4usize),
        0xfc..=0xfd => (u64::from(first & 0x01), 5usize),
        0xfe => (0u64, 6usize),
        _ => return Err("FLAC frame sequence number has invalid UTF-8 prefix".to_string()),
    };
    let total_len = 1usize
        .checked_add(extra)
        .ok_or_else(|| "FLAC frame sequence number length overflows".to_string())?;
    if bytes.len() < total_len {
        return Err("truncated FLAC frame sequence number".to_string());
    }
    for offset in 1..total_len {
        let byte = bytes[offset];
        if byte & 0xc0 != 0x80 {
            return Err("FLAC frame sequence number has invalid continuation byte".to_string());
        }
        value = value
            .checked_shl(6)
            .ok_or_else(|| "FLAC frame sequence number overflows".to_string())?
            | u64::from(byte & 0x3f);
    }
    Ok((value, total_len))
}

fn read_header_byte(bytes: &[u8], offset: &mut usize) -> Result<u8, String> {
    let byte = *bytes
        .get(*offset)
        .ok_or_else(|| "truncated FLAC frame header".to_string())?;
    *offset = (*offset)
        .checked_add(1)
        .ok_or_else(|| "FLAC frame header offset overflows".to_string())?;
    Ok(byte)
}

fn read_header_u16(bytes: &[u8], offset: &mut usize) -> Result<u16, String> {
    let high = read_header_byte(bytes, offset)?;
    let low = read_header_byte(bytes, offset)?;
    Ok(u16::from_be_bytes([high, low]))
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8], byte_offset: usize) -> Result<Self, String> {
        let bit_pos = byte_offset
            .checked_mul(8)
            .ok_or_else(|| "FLAC bit offset overflows".to_string())?;
        if bit_pos > bytes.len().saturating_mul(8) {
            return Err("FLAC frame is truncated".to_string());
        }
        Ok(Self { bytes, bit_pos })
    }

    fn remaining_bits(&self) -> usize {
        self.bytes.len().saturating_mul(8).saturating_sub(self.bit_pos)
    }

    fn read_bit(&mut self) -> Result<u32, String> {
        let byte_index = self.bit_pos / 8;
        let bit_index = 7 - (self.bit_pos % 8);
        let byte = *self
            .bytes
            .get(byte_index)
            .ok_or_else(|| "FLAC frame is truncated".to_string())?;
        self.bit_pos = self
            .bit_pos
            .checked_add(1)
            .ok_or_else(|| "FLAC bit offset overflows".to_string())?;
        Ok(u32::from((byte >> bit_index) & 1))
    }

    fn read_bits(&mut self, count: u32) -> Result<u64, String> {
        if count > 64 {
            return Err("FLAC bit field is wider than 64 bits".to_string());
        }
        if self.remaining_bits() < count as usize {
            return Err("FLAC frame is truncated".to_string());
        }
        let mut value = 0u64;
        for _ in 0..count {
            value = (value << 1) | u64::from(self.read_bit()?);
        }
        Ok(value)
    }

    fn skip_bits(&mut self, count: usize) -> Result<(), String> {
        let end = self
            .bit_pos
            .checked_add(count)
            .ok_or_else(|| "FLAC bit offset overflows".to_string())?;
        let total_bits = self
            .bytes
            .len()
            .checked_mul(8)
            .ok_or_else(|| "FLAC frame size overflows".to_string())?;
        if end > total_bits {
            return Err("FLAC frame is truncated".to_string());
        }
        self.bit_pos = end;
        Ok(())
    }

    fn read_unary_zeros(&mut self) -> Result<u64, String> {
        let mut zeros = 0u64;
        loop {
            if self.bit_pos % 8 == 0 {
                let byte_index = self.bit_pos / 8;
                let byte = *self
                    .bytes
                    .get(byte_index)
                    .ok_or_else(|| "FLAC frame is truncated".to_string())?;
                if byte == 0 {
                    zeros = zeros
                        .checked_add(8)
                        .ok_or_else(|| "FLAC unary value overflows".to_string())?;
                    self.bit_pos = self
                        .bit_pos
                        .checked_add(8)
                        .ok_or_else(|| "FLAC bit offset overflows".to_string())?;
                    continue;
                }
            }
            let bit = self.read_bit()?;
            if bit == 1 {
                return Ok(zeros);
            }
            zeros = zeros
                .checked_add(1)
                .ok_or_else(|| "FLAC unary value overflows".to_string())?;
        }
    }

    fn align_zero(&mut self) -> Result<(), String> {
        let remainder = self.bit_pos % 8;
        if remainder != 0 {
            let padding = 8 - remainder;
            let value = self.read_bits(padding as u32)?;
            if value != 0 {
                return Err("FLAC subframe padding bits are not zero".to_string());
            }
        }
        Ok(())
    }

    fn byte_position(&self) -> usize {
        self.bit_pos / 8
    }
}

fn crc8_flac(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16_flac(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn parse_flac_residual(
    bits: &mut BitReader<'_>,
    block_size: u32,
    predictor_order: u32,
) -> Result<(), String> {
    let method = bits.read_bits(2)? as u32;
    let param_bits = match method {
        0 => 4u32,
        1 => 5u32,
        _ => return Err("FLAC residual coding method is reserved".to_string()),
    };
    let partition_order = bits.read_bits(4)? as u32;
    let partitions = 1usize
        .checked_shl(partition_order)
        .ok_or_else(|| "FLAC residual partition count overflows".to_string())?;
    let block_size_usize =
        usize::try_from(block_size).map_err(|_| "FLAC block size overflows".to_string())?;
    if partitions == 0 || block_size_usize % partitions != 0 {
        return Err("FLAC residual partition order does not divide the block size".to_string());
    }
    let partition_samples = block_size_usize / partitions;
    let predictor_order_usize = usize::try_from(predictor_order)
        .map_err(|_| "FLAC predictor order overflows".to_string())?;
    if predictor_order_usize > partition_samples {
        return Err("FLAC residual partition is smaller than the predictor order".to_string());
    }
    let escape = (1u32 << param_bits) - 1;
    for partition in 0..partitions {
        let sample_count = if partition == 0 {
            partition_samples - predictor_order_usize
        } else {
            partition_samples
        };
        let rice_param = u32::try_from(bits.read_bits(param_bits)?)
            .map_err(|_| "FLAC Rice parameter overflows".to_string())?;
        if rice_param == escape {
            let raw_bits = u32::try_from(bits.read_bits(5)?)
                .map_err(|_| "FLAC escape sample width overflows".to_string())?;
            let total_bits = u64::try_from(sample_count)
                .ok()
                .and_then(|count| count.checked_mul(u64::from(raw_bits)))
                .ok_or_else(|| "FLAC residual bit count overflows".to_string())?;
            let total_bits_usize = usize::try_from(total_bits)
                .map_err(|_| "FLAC residual bit count overflows".to_string())?;
            bits.skip_bits(total_bits_usize)?;
        } else {
            for _ in 0..sample_count {
                let _quotient = bits.read_unary_zeros()?;
                if rice_param > 0 {
                    bits.skip_bits(rice_param as usize)?;
                }
            }
        }
    }
    Ok(())
}

fn parse_flac_subframe(
    bits: &mut BitReader<'_>,
    block_size: u32,
    channel_bits_per_sample: u32,
) -> Result<(), String> {
    if bits.read_bit()? != 0 {
        return Err("FLAC subframe padding bit is set".to_string());
    }
    let subframe_type = u32::try_from(bits.read_bits(6)?)
        .map_err(|_| "FLAC subframe type overflows".to_string())?;
    let wasted_bits = if bits.read_bit()? != 0 {
        let zeros = bits.read_unary_zeros()?;
        let wasted = zeros
            .checked_add(1)
            .ok_or_else(|| "FLAC wasted-bits count overflows".to_string())?;
        if wasted >= u64::from(channel_bits_per_sample) {
            return Err("FLAC wasted-bits count exceeds the channel bit depth".to_string());
        }
        u32::try_from(wasted).map_err(|_| "FLAC wasted-bits count overflows".to_string())?
    } else {
        0
    };
    let bits_per_sample = channel_bits_per_sample
        .checked_sub(wasted_bits)
        .ok_or_else(|| "FLAC wasted-bits count exceeds the channel bit depth".to_string())?;
    if bits_per_sample == 0 {
        return Err("FLAC subframe has zero effective bit depth".to_string());
    }
    match subframe_type {
        0 => {
            bits.skip_bits(bits_per_sample as usize)?;
        }
        1 => {
            let sample_bits = u64::from(block_size)
                .checked_mul(u64::from(bits_per_sample))
                .ok_or_else(|| "FLAC verbatim subframe size overflows".to_string())?;
            let sample_bits_usize = usize::try_from(sample_bits)
                .map_err(|_| "FLAC verbatim subframe size overflows".to_string())?;
            bits.skip_bits(sample_bits_usize)?;
        }
        8..=15 => {
            let order = subframe_type & 0x07;
            if order > 4 {
                return Err("FLAC fixed predictor order exceeds 4".to_string());
            }
            if order > block_size {
                return Err("FLAC fixed predictor order exceeds the block size".to_string());
            }
            if order > 0 {
                let warmup_bits = u64::from(order)
                    .checked_mul(u64::from(bits_per_sample))
                    .ok_or_else(|| "FLAC warm-up sample size overflows".to_string())?;
                bits.skip_bits(
                    usize::try_from(warmup_bits)
                        .map_err(|_| "FLAC warm-up sample size overflows".to_string())?,
                )?;
            }
            parse_flac_residual(bits, block_size, order)?;
        }
        32..=63 => {
            let order = (subframe_type & 0x1f)
                .checked_add(1)
                .ok_or_else(|| "FLAC LPC order overflows".to_string())?;
            if order > block_size {
                return Err("FLAC LPC order exceeds the block size".to_string());
            }
            let warmup_bits = u64::from(order)
                .checked_mul(u64::from(bits_per_sample))
                .ok_or_else(|| "FLAC LPC warm-up sample size overflows".to_string())?;
            bits.skip_bits(
                usize::try_from(warmup_bits)
                    .map_err(|_| "FLAC LPC warm-up sample size overflows".to_string())?,
            )?;
            let precision_code = u32::try_from(bits.read_bits(4)?)
                .map_err(|_| "FLAC LPC precision overflows".to_string())?;
            let precision = precision_code
                .checked_add(1)
                .ok_or_else(|| "FLAC LPC precision overflows".to_string())?;
            if precision > 15 {
                return Err("FLAC LPC coefficient precision is reserved".to_string());
            }
            let _shift = bits.read_bits(5)?;
            let coefficient_bits = u64::from(order)
                .checked_mul(u64::from(precision))
                .ok_or_else(|| "FLAC LPC coefficient size overflows".to_string())?;
            bits.skip_bits(
                usize::try_from(coefficient_bits)
                    .map_err(|_| "FLAC LPC coefficient size overflows".to_string())?,
            )?;
            parse_flac_residual(bits, block_size, order)?;
        }
        _ => return Err("FLAC subframe type is reserved".to_string()),
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct FrameSequenceState {
    pub(crate) frames_parsed: u64,
    pub(crate) samples_encoded: u64,
}

pub(crate) struct ParsedFlacFrame {
    pub(crate) frame_len: usize,
    pub(crate) block_size: u32,
}

pub(crate) fn parse_flac_frame(
    bytes: &[u8],
    offset: usize,
    streaminfo: &OggFlacStreamInfo,
    state: &mut FrameSequenceState,
) -> Result<ParsedFlacFrame, String> {
    let frame = bytes
        .get(offset..)
        .ok_or_else(|| "FLAC frame offset is out of bounds".to_string())?;
    if frame.len() < 6 {
        return Err("truncated FLAC frame header".to_string());
    }
    if frame[0] != 0xff || (frame[1] & 0xfe) != 0xf8 {
        return Err("FLAC frame sync code is invalid".to_string());
    }
    let variable_blocking = frame[1] & 1 != 0;
    let mut pos = 2usize;
    let descriptor_a = read_header_byte(frame, &mut pos)?;
    let descriptor_b = read_header_byte(frame, &mut pos)?;
    let block_size_code = u32::from(descriptor_a >> 4);
    let sample_rate_code = descriptor_a & 0x0f;
    let channel_assignment = descriptor_b >> 4;
    let sample_size_code = (descriptor_b >> 1) & 0x07;
    let reserved_bit = descriptor_b & 1;
    if reserved_bit != 0 {
        return Err("FLAC frame header reserved bit is set".to_string());
    }
    if block_size_code == 0 {
        return Err("FLAC frame header uses the reserved block size code".to_string());
    }
    if sample_rate_code == 0x0f {
        return Err("FLAC frame header uses the reserved sample rate code".to_string());
    }
    if channel_assignment > 10 {
        return Err("FLAC frame header uses a reserved channel assignment".to_string());
    }
    if sample_size_code == 3 {
        return Err("FLAC frame header uses the reserved sample size code".to_string());
    }
    let (sequence_number, number_len) = decode_utf8_number(&frame[pos..])?;
    pos = pos
        .checked_add(number_len)
        .ok_or_else(|| "FLAC frame header offset overflows".to_string())?;
    if variable_blocking {
        if sequence_number > 0x000f_ffff_ffff {
            return Err("FLAC frame sample number exceeds 36 bits".to_string());
        }
    } else if sequence_number > 0x7fff_ffff {
        return Err("FLAC frame number exceeds 31 bits".to_string());
    }
    let block_size = match block_size_code {
        1 => 192u32,
        2..=5 => 576u32
            .checked_shl(block_size_code - 2)
            .ok_or_else(|| "FLAC block size overflows".to_string())?,
        6 => u32::from(read_header_byte(frame, &mut pos)?)
            .checked_add(1)
            .ok_or_else(|| "FLAC block size overflows".to_string())?,
        7 => {
            let raw = u32::from(read_header_u16(frame, &mut pos)?);
            if raw == 0xffff {
                return Err("FLAC block size exceeds 65535 samples".to_string());
            }
            raw.checked_add(1)
                .ok_or_else(|| "FLAC block size overflows".to_string())?
        }
        8..=15 => 256u32
            .checked_shl(block_size_code - 8)
            .ok_or_else(|| "FLAC block size overflows".to_string())?,
        _ => return Err("FLAC frame header uses the reserved block size code".to_string()),
    };
    let header_sample_rate = match sample_rate_code {
        0 => None,
        1 => Some(88_200u32),
        2 => Some(176_400u32),
        3 => Some(192_000u32),
        4 => Some(8_000u32),
        5 => Some(16_000u32),
        6 => Some(22_050u32),
        7 => Some(24_000u32),
        8 => Some(32_000u32),
        9 => Some(44_100u32),
        10 => Some(48_000u32),
        11 => Some(96_000u32),
        12 => {
            let khz = u32::from(read_header_byte(frame, &mut pos)?);
            Some(
                khz.checked_mul(1_000)
                    .ok_or_else(|| "FLAC sample rate overflows".to_string())?,
            )
        }
        13 => Some(u32::from(read_header_u16(frame, &mut pos)?)),
        14 => Some(
            u32::from(read_header_u16(frame, &mut pos)?)
                .checked_mul(10)
                .ok_or_else(|| "FLAC sample rate overflows".to_string())?,
        ),
        _ => return Err("FLAC frame header uses the reserved sample rate code".to_string()),
    };
    if let Some(rate) = header_sample_rate {
        if rate == 0 || rate != streaminfo.sample_rate {
            return Err("FLAC frame sample rate disagrees with STREAMINFO".to_string());
        }
    }
    let frame_bits_per_sample = match sample_size_code {
        0 => streaminfo.bits_per_sample,
        1 => 8u8,
        2 => 12u8,
        4 => 16u8,
        5 => 20u8,
        6 => 24u8,
        7 => 32u8,
        _ => return Err("FLAC frame header uses the reserved sample size code".to_string()),
    };
    if frame_bits_per_sample != streaminfo.bits_per_sample {
        return Err("FLAC frame bit depth disagrees with STREAMINFO".to_string());
    }
    let channels = match channel_assignment {
        0..=7 => u16::from(channel_assignment)
            .checked_add(1)
            .ok_or_else(|| "FLAC channel count overflows".to_string())?,
        8..=10 => 2u16,
        _ => return Err("FLAC frame header uses a reserved channel assignment".to_string()),
    };
    if channels != streaminfo.channels {
        return Err("FLAC frame channel count disagrees with STREAMINFO".to_string());
    }
    let crc8_index = pos;
    let stored_crc8 = *frame
        .get(crc8_index)
        .ok_or_else(|| "truncated FLAC frame header CRC-8".to_string())?;
    if crc8_flac(&frame[..crc8_index]) != stored_crc8 {
        return Err("FLAC frame header CRC-8 mismatch".to_string());
    }
    pos = crc8_index
        .checked_add(1)
        .ok_or_else(|| "FLAC frame header offset overflows".to_string())?;
    let mut bits = BitReader::new(frame, pos)?;
    let frame_bits_u32 = u32::from(frame_bits_per_sample);
    for channel_index in 0..channels {
        let channel_bits = match channel_assignment {
            8 | 10 => {
                if channel_index == 0 {
                    frame_bits_u32
                } else {
                    frame_bits_u32
                        .checked_add(1)
                        .ok_or_else(|| "FLAC side-channel bit depth overflows".to_string())?
                }
            }
            9 => {
                if channel_index == 0 {
                    frame_bits_u32
                        .checked_add(1)
                        .ok_or_else(|| "FLAC side-channel bit depth overflows".to_string())?
                } else {
                    frame_bits_u32
                }
            }
            _ => frame_bits_u32,
        };
        parse_flac_subframe(&mut bits, block_size, channel_bits)?;
    }
    bits.align_zero()?;
    let crc16_index = bits.byte_position();
    let crc16_end = crc16_index
        .checked_add(2)
        .ok_or_else(|| "FLAC frame CRC-16 offset overflows".to_string())?;
    if crc16_end > frame.len() {
        return Err("truncated FLAC frame CRC-16".to_string());
    }
    let stored_crc16 = u16::from_be_bytes([frame[crc16_index], frame[crc16_index + 1]]);
    if crc16_flac(&frame[..crc16_index]) != stored_crc16 {
        return Err("FLAC frame CRC-16 mismatch".to_string());
    }
    if variable_blocking {
        if sequence_number != state.samples_encoded {
            return Err(
                "FLAC variable-block frame sample number is not sequential".to_string(),
            );
        }
    } else if sequence_number != state.frames_parsed {
        return Err("FLAC fixed-block frame number is not sequential".to_string());
    }
    state.frames_parsed = state
        .frames_parsed
        .checked_add(1)
        .ok_or_else(|| "FLAC frame count overflows".to_string())?;
    state.samples_encoded = state
        .samples_encoded
        .checked_add(u64::from(block_size))
        .ok_or_else(|| "FLAC sample count overflows".to_string())?;
    Ok(ParsedFlacFrame {
        frame_len: crc16_end,
        block_size,
    })
}

pub(crate) struct NativeFlacParts {
    pub(crate) streaminfo_payload: [u8; OGG_FLAC_STREAMINFO_BYTES],
    pub(crate) audio_start: usize,
}

pub(crate) fn parse_native_flac_metadata(bytes: &[u8]) -> Result<NativeFlacParts, String> {
    if !bytes.starts_with(b"fLaC") {
        return Err("native FLAC stream is missing the fLaC signature".to_string());
    }
    let mut offset = 4usize;
    let mut streaminfo_payload: Option<[u8; OGG_FLAC_STREAMINFO_BYTES]> = None;
    let mut first_block = true;
    let mut block_count = 0usize;
    loop {
        if block_count >= MAX_OGG_PACKETS {
            return Err("FLAC metadata block count exceeds the packet limit".to_string());
        }
        let header_end = offset
            .checked_add(4)
            .ok_or_else(|| "FLAC metadata offset overflows".to_string())?;
        let header = bytes
            .get(offset..header_end)
            .ok_or_else(|| "truncated FLAC metadata block header".to_string())?;
        let last = header[0] & 0x80 != 0;
        let block_type = header[0] & 0x7f;
        let block_length = read_u24_be(&header[1..4])
            .ok_or_else(|| "truncated FLAC metadata block length".to_string())?
            as usize;
        let payload_end = header_end
            .checked_add(block_length)
            .ok_or_else(|| "FLAC metadata block length overflows".to_string())?;
        if payload_end > bytes.len() {
            return Err("truncated FLAC metadata block payload".to_string());
        }
        if first_block {
            if block_type != FLAC_BLOCK_STREAMINFO {
                return Err("first FLAC metadata block is not STREAMINFO".to_string());
            }
            if block_length != OGG_FLAC_STREAMINFO_BYTES {
                return Err("FLAC STREAMINFO block must be 34 bytes".to_string());
            }
            let payload = bytes
                .get(header_end..payload_end)
                .ok_or_else(|| "truncated FLAC STREAMINFO payload".to_string())?;
            let mut copy = [0u8; OGG_FLAC_STREAMINFO_BYTES];
            copy.copy_from_slice(payload);
            streaminfo_payload = Some(copy);
        } else if block_type == FLAC_BLOCK_STREAMINFO {
            return Err("FLAC stream contains multiple STREAMINFO blocks".to_string());
        } else if block_type == FLAC_BLOCK_INVALID {
            return Err("FLAC metadata block type 127 is invalid".to_string());
        }
        offset = payload_end;
        first_block = false;
        block_count = block_count
            .checked_add(1)
            .ok_or_else(|| "FLAC metadata block count overflows".to_string())?;
        if last {
            break;
        }
    }
    let streaminfo_payload = streaminfo_payload
        .ok_or_else(|| "FLAC stream is missing STREAMINFO metadata".to_string())?;
    if offset >= bytes.len() {
        return Err("FLAC stream contains no audio frames".to_string());
    }
    Ok(NativeFlacParts {
        streaminfo_payload,
        audio_start: offset,
    })
}

fn split_flac_frames<'a>(
    audio: &'a [u8],
    streaminfo: &OggFlacStreamInfo,
) -> Result<(Vec<(&'a [u8], u32)>, u64), String> {
    let mut state = FrameSequenceState::default();
    let mut frames: Vec<(&'a [u8], u32)> = Vec::new();
    let mut offset = 0usize;
    while offset < audio.len() {
        if frames.len() >= MAX_OGG_PACKETS {
            return Err("FLAC frame count exceeds the Ogg packet limit".to_string());
        }
        let parsed = parse_flac_frame(audio, offset, streaminfo, &mut state)?;
        if parsed.frame_len == 0 {
            return Err("FLAC frame has zero length".to_string());
        }
        let end = offset
            .checked_add(parsed.frame_len)
            .ok_or_else(|| "FLAC frame offset overflows".to_string())?;
        let frame = audio
            .get(offset..end)
            .ok_or_else(|| "FLAC frame extends past the end of the stream".to_string())?;
        if frame.len() > MAX_OGG_PACKET_BYTES {
            return Err(format!(
                "FLAC frame exceeds the {MAX_OGG_PACKET_BYTES}-byte Ogg packet limit"
            ));
        }
        frames.push((frame, parsed.block_size));
        offset = end;
    }
    if frames.is_empty() {
        return Err("FLAC stream contains no audio frames".to_string());
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != state.samples_encoded {
        return Err(format!(
            "STREAMINFO total samples {} disagrees with FLAC frame total {}",
            streaminfo.total_samples, state.samples_encoded
        ));
    }
    Ok((frames, state.samples_encoded))
}

fn mux_ogg_flac(
    native: &[u8],
    expected_samples: usize,
    expected_sample_rate: u32,
    expected_channels: u16,
    expected_bits_per_sample: u8,
) -> Result<Vec<u8>, CodecError> {
    if expected_channels == 0 {
        return Err(CodecError::Encode(
            "FLAC encoder produced zero channels".to_string(),
        ));
    }
    let channels_usize = usize::from(expected_channels);
    if expected_samples % channels_usize != 0 {
        return Err(CodecError::Encode(
            "FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    let expected_frames = u64::try_from(expected_samples / channels_usize)
        .map_err(|_| CodecError::Unsupported("Ogg FLAC frame count overflows".to_string()))?;
    if expected_frames == 0 {
        return Err(CodecError::InvalidFrame(
            "Ogg FLAC encoding requires at least one sample".to_string(),
        ));
    }
    if expected_frames > 0x0000_000f_ffff_ffff {
        return Err(CodecError::Unsupported(
            "Ogg FLAC input exceeds the 36-bit FLAC sample-count field".to_string(),
        ));
    }
    let interleaved_samples = expected_frames
        .checked_mul(u64::from(expected_channels))
        .ok_or_else(|| CodecError::Unsupported("Ogg FLAC sample count overflows".to_string()))?;
    if interleaved_samples > MAX_OGG_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC input exceeds the {MAX_OGG_PCM_SAMPLES}-sample limit"
        )));
    }
    let parts = parse_native_flac_metadata(native)
        .map_err(|message| CodecError::Encode(format!("FLAC encoder output is invalid: {message}")))?;
    let mut streaminfo = parse_streaminfo_payload(&parts.streaminfo_payload)
        .map_err(|error| CodecError::Encode(format!("FLAC encoder STREAMINFO is invalid: {error}")))?;
    if streaminfo.sample_rate != expected_sample_rate
        || streaminfo.channels != expected_channels
        || streaminfo.bits_per_sample != expected_bits_per_sample
    {
        return Err(CodecError::Encode(format!(
            "FLAC encoder output format {} Hz/{} ch/{}-bit disagrees with input {} Hz/{} ch/{}-bit",
            streaminfo.sample_rate,
            streaminfo.channels,
            streaminfo.bits_per_sample,
            expected_sample_rate,
            expected_channels,
            expected_bits_per_sample
        )));
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != expected_frames {
        return Err(CodecError::Encode(format!(
            "FLAC encoder STREAMINFO total samples {} disagrees with input frame count {expected_frames}",
            streaminfo.total_samples
        )));
    }
    let max_duration_frames = u64::from(streaminfo.sample_rate)
        .checked_mul(MAX_OGG_DURATION_SECONDS)
        .ok_or_else(|| CodecError::Unsupported("Ogg FLAC duration limit overflows".to_string()))?;
    if expected_frames > max_duration_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC input exceeds the {MAX_OGG_DURATION_SECONDS}-second limit"
        )));
    }
    let max_flac_frames = u64::try_from(MAX_FLAC_PCM_SAMPLES / channels_usize)
        .map_err(|_| CodecError::Unsupported("FLAC sample limit overflows".to_string()))?;
    if expected_frames > max_flac_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC input exceeds the {MAX_FLAC_PCM_SAMPLES}-sample FLAC limit"
        )));
    }
    // Store the known total sample count in STREAMINFO (the Ogg mapping allows
    // zero, but a concrete value makes probing and validation unambiguous).
    let mut streaminfo_payload = parts.streaminfo_payload;
    let mut packed = u64::from_be_bytes([
        streaminfo_payload[10],
        streaminfo_payload[11],
        streaminfo_payload[12],
        streaminfo_payload[13],
        streaminfo_payload[14],
        streaminfo_payload[15],
        streaminfo_payload[16],
        streaminfo_payload[17],
    ]);
    packed = (packed & !0x0000_000f_ffff_ffff) | expected_frames;
    streaminfo_payload[10..18].copy_from_slice(&packed.to_be_bytes());
    streaminfo.total_samples = expected_frames;
    let audio = native
        .get(parts.audio_start..)
        .ok_or_else(|| CodecError::Encode("FLAC encoder output has no audio frames".to_string()))?;
    let (frames, total_frames) = split_flac_frames(audio, &streaminfo)
        .map_err(|message| CodecError::Encode(format!("FLAC encoder output is invalid: {message}")))?;
    if total_frames != expected_frames {
        return Err(CodecError::Encode(format!(
            "FLAC encoder wrote {total_frames} samples, expected {expected_frames}"
        )));
    }
    let total_packets = frames
        .len()
        .checked_add(OGG_FLAC_FIRST_AUDIO_PACKET_INDEX)
        .ok_or_else(|| CodecError::Unsupported("Ogg FLAC packet count overflows".to_string()))?;
    if total_packets > MAX_OGG_PACKETS {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC packet count exceeds the {MAX_OGG_PACKETS}-packet limit"
        )));
    }

    let mut identification = Vec::with_capacity(OGG_FLAC_IDENT_HEADER_BYTES);
    identification.push(OGG_FLAC_PACKET_TYPE);
    identification.extend_from_slice(b"FLAC");
    identification.push(OGG_FLAC_MAPPING_MAJOR);
    identification.push(OGG_FLAC_MAPPING_MINOR);
    identification.extend_from_slice(&1u16.to_be_bytes());
    identification.extend_from_slice(b"fLaC");
    identification.push(0x00); // STREAMINFO, last-metadata-block flag clear
    identification.extend_from_slice(&[0x00, 0x00, OGG_FLAC_STREAMINFO_BYTES as u8]);
    identification.extend_from_slice(&streaminfo_payload);
    if identification.len() != OGG_FLAC_IDENT_HEADER_BYTES {
        return Err(CodecError::Encode(
            "Ogg FLAC identification header size is invalid".to_string(),
        ));
    }

    let comment_payload_len = 4usize + OGG_FLAC_VENDOR.len() + 4;
    let mut vorbis_comment = Vec::with_capacity(4 + comment_payload_len);
    vorbis_comment.push(0x80 | FLAC_BLOCK_VORBIS_COMMENT);
    vorbis_comment.push(((comment_payload_len >> 16) & 0xff) as u8);
    vorbis_comment.push(((comment_payload_len >> 8) & 0xff) as u8);
    vorbis_comment.push((comment_payload_len & 0xff) as u8);
    vorbis_comment.extend_from_slice(&(OGG_FLAC_VENDOR.len() as u32).to_le_bytes());
    vorbis_comment.extend_from_slice(OGG_FLAC_VENDOR);
    vorbis_comment.extend_from_slice(&0u32.to_le_bytes());

    let mut writer = OggPageWriter::new(OGG_DEFAULT_SERIAL);
    writer.write_packet(&identification, 0, true, false)?;
    writer.write_packet(&vorbis_comment, 0, false, false)?;
    let frame_count = frames.len();
    let mut cumulative = 0u64;
    for (index, (frame, block_size)) in frames.iter().enumerate() {
        cumulative = cumulative
            .checked_add(u64::from(*block_size))
            .ok_or_else(|| CodecError::Unsupported("Ogg FLAC granule position overflows".to_string()))?;
        let granule = i64::try_from(cumulative)
            .map_err(|_| CodecError::Unsupported("Ogg FLAC granule position overflows".to_string()))?;
        let is_last = index + 1 == frame_count;
        writer.write_packet(frame, granule, false, is_last)?;
    }
    if cumulative != expected_frames {
        return Err(CodecError::Encode(
            "Ogg FLAC granule total disagrees with input frames".to_string(),
        ));
    }
    Ok(writer.into_bytes())
}

/// Encode interleaved PCM16 audio as a deterministic Ogg FLAC stream (Ogg
/// FLAC mapping version 1.0).
///
/// Supports the same legacy FLAC profile as `crate::encode_flac`: mono or
/// stereo PCM16 at 8000 through 96000 Hz. The stream uses fixed serial
/// `0x4E494E4F`, a 51-byte identification header containing STREAMINFO alone
/// on the 79-byte BOS page, a VORBIS_COMMENT metadata packet with vendor
/// `NinoCut`, one native FLAC audio frame per Ogg packet, cumulative sample
/// granule positions, and EOS on the last page. Output is deterministic and
/// preserves every sample exactly. Empty input returns `InvalidFrame`;
/// unsupported formats and size/duration limits return `Unsupported`.
pub fn encode_ogg_flac(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    let native = crate::flac::encode_flac(audio)?;
    mux_ogg_flac(
        &native,
        audio.samples().len(),
        audio.sample_rate(),
        audio.channels(),
        16,
    )
}

/// Encode 8/16/24/32-bit PCM with 1-8 channels at 8000-192000 Hz as a
/// deterministic Ogg FLAC stream using the same extended profiles as
/// `crate::encode_flac_extended`.
///
/// The Ogg mapping itself only transports native FLAC frames; every format
/// accepted by the extended native FLAC encoder is supported here. Empty
/// input, malformed sample counts, out-of-range samples, and unsupported
/// channel counts/bit depths/rates return the same typed errors as the native
/// extended encoder; Ogg size, packet, sample, and duration bounds return
/// `Unsupported`.
pub fn encode_ogg_flac_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    let native = crate::flac::encode_flac_extended(audio)?;
    mux_ogg_flac(
        &native,
        audio.samples_interleaved_i32.len(),
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
    )
}

fn validate_vorbis_comment_payload(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "Ogg FLAC VORBIS_COMMENT metadata block is too short".to_string(),
        ));
    }
    let vendor_len = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    let vendor_end = 4usize
        .checked_add(vendor_len)
        .ok_or_else(|| CodecError::Decode("Ogg FLAC VORBIS_COMMENT vendor length overflows".to_string()))?;
    if vendor_end > payload.len() {
        return Err(CodecError::Decode(
            "Ogg FLAC VORBIS_COMMENT vendor string is truncated".to_string(),
        ));
    }
    let count_end = vendor_end
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("Ogg FLAC VORBIS_COMMENT offset overflows".to_string()))?;
    if count_end > payload.len() {
        return Err(CodecError::Decode(
            "Ogg FLAC VORBIS_COMMENT is missing its comment count".to_string(),
        ));
    }
    let comment_count = u32::from_le_bytes([
        payload[vendor_end],
        payload[vendor_end + 1],
        payload[vendor_end + 2],
        payload[vendor_end + 3],
    ]);
    if comment_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "Ogg FLAC VORBIS_COMMENT comment count exceeds the native limit".to_string(),
        ));
    }
    let mut offset = count_end;
    for _ in 0..comment_count {
        let length_end = offset
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("Ogg FLAC VORBIS_COMMENT offset overflows".to_string()))?;
        if length_end > payload.len() {
            return Err(CodecError::Decode(
                "Ogg FLAC VORBIS_COMMENT comment length is truncated".to_string(),
            ));
        }
        let comment_len = u32::from_le_bytes([
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
        ]) as usize;
        offset = length_end;
        let comment_end = offset
            .checked_add(comment_len)
            .ok_or_else(|| CodecError::Decode("Ogg FLAC VORBIS_COMMENT comment length overflows".to_string()))?;
        if comment_end > payload.len() {
            return Err(CodecError::Decode(
                "Ogg FLAC VORBIS_COMMENT comment string is truncated".to_string(),
            ));
        }
        offset = comment_end;
    }
    if offset != payload.len() {
        return Err(CodecError::Decode(
            "Ogg FLAC VORBIS_COMMENT has trailing bytes after its comment list".to_string(),
        ));
    }
    Ok(())
}

fn parse_ogg_flac_metadata_packet(
    packet: &[u8],
    first_metadata: bool,
) -> Result<bool, CodecError> {
    let header = *packet
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg FLAC metadata packet is empty".to_string()))?;
    let last = header & 0x80 != 0;
    let block_type = header & 0x7f;
    if block_type == FLAC_BLOCK_STREAMINFO {
        return Err(CodecError::Decode(
            "Ogg FLAC metadata packet repeats STREAMINFO outside the identification header".to_string(),
        ));
    }
    if block_type == FLAC_BLOCK_INVALID {
        return Err(CodecError::Decode(
            "Ogg FLAC metadata packet has invalid block type 127".to_string(),
        ));
    }
    let block_length = read_u24_be(
        packet
            .get(1..4)
            .ok_or_else(|| CodecError::Decode("truncated Ogg FLAC metadata block header".to_string()))?,
    )
    .ok_or_else(|| CodecError::Decode("truncated Ogg FLAC metadata block header".to_string()))?
        as usize;
    let expected_len = 4usize
        .checked_add(block_length)
        .ok_or_else(|| CodecError::Decode("Ogg FLAC metadata block length overflows".to_string()))?;
    if packet.len() != expected_len {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC metadata packet length {} does not match block header length {}",
            packet.len(),
            expected_len
        )));
    }
    if first_metadata && block_type != FLAC_BLOCK_VORBIS_COMMENT {
        return Err(CodecError::Decode(
            "first Ogg FLAC metadata packet must be VORBIS_COMMENT".to_string(),
        ));
    }
    if block_type == FLAC_BLOCK_VORBIS_COMMENT {
        let payload = packet
            .get(4..)
            .ok_or_else(|| CodecError::Decode("truncated Ogg FLAC VORBIS_COMMENT".to_string()))?;
        validate_vorbis_comment_payload(payload)?;
    }
    Ok(last)
}

fn ogg_flac_max_frames(streaminfo: &OggFlacStreamInfo) -> Result<u64, CodecError> {
    let channels = u64::from(streaminfo.channels.max(1));
    let by_flac_samples = u64::try_from(MAX_FLAC_PCM_SAMPLES)
        .map_err(|_| CodecError::Unsupported("FLAC sample limit overflows".to_string()))?
        / channels;
    let by_ogg_samples = MAX_OGG_PCM_SAMPLES / channels;
    let by_duration = u64::from(streaminfo.sample_rate)
        .checked_mul(MAX_OGG_DURATION_SECONDS)
        .ok_or_else(|| CodecError::Unsupported("Ogg FLAC duration limit overflows".to_string()))?;
    Ok(by_flac_samples.min(by_ogg_samples).min(by_duration))
}

fn decode_ogg_flac_stream_inner(stream: &OggStream) -> Result<FlacAudio, CodecError> {
    let packets = &stream.packets;
    let first = packets
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg FLAC stream has no packets".to_string()))?;
    let identification = parse_ogg_flac_identification(first)?;
    if stream.first_page_len != OGG_FLAC_FIRST_PAGE_BYTES
        || stream.first_page_granule != 0
        || stream.first_page_packets != 1
    {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC first page must be {OGG_FLAC_FIRST_PAGE_BYTES} bytes with one packet and granule 0 (got {} bytes, {} packet(s), granule {})",
            stream.first_page_len, stream.first_page_packets, stream.first_page_granule
        )));
    }
    let streaminfo = &identification.streaminfo;

    let metadata_end: usize;
    if identification.header_packets != 0 {
        let declared = usize::from(identification.header_packets);
        let min_packets = 1usize
            .checked_add(declared)
            .and_then(|value| value.checked_add(1))
            .ok_or_else(|| CodecError::Decode("Ogg FLAC header packet count overflows".to_string()))?;
        if packets.len() < min_packets {
            return Err(CodecError::Decode(format!(
                "Ogg FLAC stream declares {declared} header packet(s) but has only {} packet(s)",
                packets.len()
            )));
        }
        metadata_end = 1 + declared;
        for index in 1..metadata_end {
            let packet = packets
                .get(index)
                .ok_or_else(|| CodecError::Decode("Ogg FLAC metadata packet is missing".to_string()))?;
            let last = parse_ogg_flac_metadata_packet(packet, index == 1)?;
            let is_final = index + 1 == metadata_end;
            if is_final && !last {
                return Err(CodecError::Decode(
                    "Ogg FLAC final metadata packet is missing the last-metadata-block flag".to_string(),
                ));
            }
            if !is_final && last {
                return Err(CodecError::Decode(
                    "Ogg FLAC metadata packet sets the last-metadata-block flag before the final header packet".to_string(),
                ));
            }
        }
    } else {
        let mut index = 1usize;
        let mut first_metadata = true;
        loop {
            let packet = packets.get(index).ok_or_else(|| {
                CodecError::Decode("Ogg FLAC stream is missing metadata packets".to_string())
            })?;
            let last = parse_ogg_flac_metadata_packet(packet, first_metadata)?;
            first_metadata = false;
            index = index
                .checked_add(1)
                .ok_or_else(|| CodecError::Decode("Ogg FLAC packet index overflows".to_string()))?;
            if last {
                break;
            }
            if index >= packets.len() {
                return Err(CodecError::Decode(
                    "Ogg FLAC metadata packets never set the last-metadata-block flag".to_string(),
                ));
            }
        }
        if index >= packets.len() {
            return Err(CodecError::Decode(
                "Ogg FLAC stream contains no audio packets".to_string(),
            ));
        }
        metadata_end = index;
    }
    let audio_packets = packets
        .get(metadata_end..)
        .ok_or_else(|| CodecError::Decode("Ogg FLAC audio packets are missing".to_string()))?;
    if audio_packets.is_empty() {
        return Err(CodecError::Decode(
            "Ogg FLAC stream contains no audio packets".to_string(),
        ));
    }
    let max_frames = ogg_flac_max_frames(streaminfo)?;
    if streaminfo.total_samples != 0 && streaminfo.total_samples > max_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC stream exceeds the native {max_frames}-frame limit"
        )));
    }
    if !stream.eos || stream.final_granule < 0 {
        return Err(CodecError::Decode(
            "Ogg FLAC EOS page has no valid granule position".to_string(),
        ));
    }
    let final_granule = u64::try_from(stream.final_granule)
        .map_err(|_| CodecError::Decode("Ogg FLAC final granule position overflows".to_string()))?;
    if final_granule > max_frames {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC stream exceeds the native {max_frames}-frame limit"
        )));
    }
    let mut total_audio_bytes = 0usize;
    for packet in audio_packets {
        total_audio_bytes = total_audio_bytes
            .checked_add(packet.len())
            .ok_or_else(|| CodecError::Unsupported("Ogg FLAC stream size overflows".to_string()))?;
    }
    let header_bytes = 4usize + 4 + OGG_FLAC_STREAMINFO_BYTES;
    let total_flac_bytes = header_bytes
        .checked_add(total_audio_bytes)
        .ok_or_else(|| CodecError::Unsupported("Ogg FLAC stream size overflows".to_string()))?;
    if total_flac_bytes > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Ogg FLAC decoded FLAC stream exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut flac_bytes = Vec::with_capacity(total_flac_bytes);
    flac_bytes.extend_from_slice(b"fLaC");
    flac_bytes.push(0x80 | FLAC_BLOCK_STREAMINFO);
    flac_bytes.extend_from_slice(&[
        0x00,
        0x00,
        OGG_FLAC_STREAMINFO_BYTES as u8,
    ]);
    flac_bytes.extend_from_slice(&identification.streaminfo_payload);
    let mut state = FrameSequenceState::default();
    for packet in audio_packets {
        if packet.is_empty() {
            return Err(CodecError::Decode(
                "Ogg FLAC audio packet is empty".to_string(),
            ));
        }
        if packet.first() != Some(&0xff) {
            return Err(CodecError::Decode(
                "Ogg FLAC audio packet does not begin with a FLAC frame sync byte".to_string(),
            ));
        }
        let frame = parse_flac_frame(packet, 0, streaminfo, &mut state)
            .map_err(|message| CodecError::Decode(format!("Ogg FLAC audio frame is invalid: {message}")))?;
        if frame.frame_len != packet.len() {
            return Err(CodecError::Decode(format!(
                "Ogg FLAC audio packet contains {} trailing byte(s) after its FLAC frame",
                packet.len() - frame.frame_len
            )));
        }
        if state.samples_encoded > max_frames {
            return Err(CodecError::Unsupported(format!(
                "Ogg FLAC stream exceeds the native {max_frames}-frame limit"
            )));
        }
        flac_bytes.extend_from_slice(packet);
    }
    let frames_encoded = state.samples_encoded;
    if frames_encoded == 0 {
        return Err(CodecError::Decode(
            "Ogg FLAC stream contains no audio samples".to_string(),
        ));
    }
    if frames_encoded != final_granule {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC final granule position {final_granule} disagrees with the summed frame sample count {frames_encoded}"
        )));
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != frames_encoded {
        return Err(CodecError::Decode(format!(
            "Ogg FLAC STREAMINFO total samples {} disagrees with the summed frame sample count {frames_encoded}",
            streaminfo.total_samples
        )));
    }
    let decoded = crate::flac::decode_flac_extended(&flac_bytes)?;
    if decoded.sample_rate != streaminfo.sample_rate
        || decoded.channels != streaminfo.channels
        || decoded.bits_per_sample != streaminfo.bits_per_sample
    {
        return Err(CodecError::Decode(
            "decoded Ogg FLAC format disagrees with STREAMINFO".to_string(),
        ));
    }
    let channels = usize::from(decoded.channels);
    if channels == 0 || decoded.samples_interleaved_i32.len() % channels != 0 {
        return Err(CodecError::Decode(
            "decoded Ogg FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    let decoded_frames = u64::try_from(decoded.samples_interleaved_i32.len() / channels)
        .map_err(|_| CodecError::Unsupported("decoded Ogg FLAC frame count overflows".to_string()))?;
    if decoded_frames != frames_encoded {
        return Err(CodecError::Decode(format!(
            "decoded Ogg FLAC frame count {decoded_frames} disagrees with encoded frame count {frames_encoded}"
        )));
    }
    Ok(decoded)
}

pub(crate) fn decode_ogg_flac_stream_audio(stream: &OggStream) -> Result<AudioBuffer, CodecError> {
    let decoded = decode_ogg_flac_stream_inner(stream)?;
    validate_wrapper_format(decoded.sample_rate, decoded.channels)?;
    if decoded.bits_per_sample != 16 {
        return Err(CodecError::Unsupported(format!(
            "FLAC bit depth {} is not 16",
            decoded.bits_per_sample
        )));
    }
    let mut samples: Vec<i16> = Vec::with_capacity(decoded.samples_interleaved_i32.len());
    for value in decoded.samples_interleaved_i32 {
        let sample = i16::try_from(value).map_err(|_| {
            CodecError::Decode(format!("FLAC sample {value} does not fit in 16 bits"))
        })?;
        samples.push(sample);
    }
    AudioBuffer::new(decoded.sample_rate, decoded.channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Probe an Ogg FLAC stream's format and duration from its mapping header,
/// STREAMINFO metadata, and EOS granule position.
///
/// Returns `MediaInfo` with container `Ogg`, `audio_codec` `"flac"`, sample
/// rate, channels, sample frames, and duration. The stream must contain
/// exactly one Ogg FLAC logical stream; non-FLAC or multiplexed inputs return
/// typed errors.
pub fn probe_ogg_flac(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let ogg = inspect_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    let first = stream
        .bos_packet()
        .ok_or_else(|| CodecError::Decode("Ogg stream has no BOS packet".to_string()))?;
    if first.is_empty() {
        return Err(CodecError::Decode(
            "Ogg stream has an empty BOS packet".to_string(),
        ));
    }
    if !looks_like_ogg_flac_packet(first) {
        return Err(CodecError::Unsupported(
            "Ogg stream is not Ogg FLAC".to_string(),
        ));
    }
    probe_ogg_flac_stream(
        first,
        stream.eos,
        stream.final_granule,
        ogg.streams.len(),
    )
}

pub(crate) fn probe_ogg_flac_stream(
    first: &[u8],
    eos: bool,
    final_granule: i64,
    stream_count: usize,
) -> Result<MediaInfo, CodecError> {
    let identification = parse_ogg_flac_identification(first)?;
    let streaminfo = &identification.streaminfo;
    let max_frames = ogg_flac_max_frames(streaminfo)?;
    let streaminfo_frames = if streaminfo.total_samples != 0 {
        Some(streaminfo.total_samples)
    } else {
        None
    };
    let eos_frames = if eos && final_granule >= 0 {
        Some(
            u64::try_from(final_granule)
                .map_err(|_| CodecError::Decode("Ogg FLAC final granule position overflows".to_string()))?,
        )
    } else {
        None
    };
    for frames in [streaminfo_frames, eos_frames].into_iter().flatten() {
        if frames > max_frames {
            return Err(CodecError::Unsupported(format!(
                "Ogg FLAC stream exceeds the native {max_frames}-frame limit"
            )));
        }
    }
    let frames = match (streaminfo_frames, eos_frames) {
        (Some(streaminfo_total), Some(granule)) if streaminfo_total != granule => {
            return Err(CodecError::Decode(format!(
                "Ogg FLAC granule position {granule} disagrees with STREAMINFO total samples {streaminfo_total}"
            )));
        }
        (Some(streaminfo_total), _) => Some(streaminfo_total),
        (None, Some(granule)) => Some(granule),
        (None, None) => None,
    };
    if let Some(frames) = frames {
        if frames > max_frames {
            return Err(CodecError::Unsupported(format!(
                "Ogg FLAC stream exceeds the native {max_frames}-frame limit"
            )));
        }
    }
    let mut info = MediaInfo::empty(crate::ContainerFormat::Ogg);
    info.stream_count = u32::try_from(stream_count).ok();
    info.has_audio = true;
    info.audio_codec = Some("flac".to_string());
    info.audio_sample_rate = Some(streaminfo.sample_rate);
    info.audio_channels = Some(streaminfo.channels);
    info.audio_sample_frames = frames;
    if let Some(frames) = frames {
        let duration_ms = frames_to_ms(frames, streaminfo.sample_rate);
        info.audio_duration_ms = duration_ms;
        info.duration_ms = duration_ms;
    }
    Ok(info)
}

/// Decode an Ogg FLAC stream into exact extended PCM (8/16/24/32-bit, 1-8
/// channels, 8-192000 Hz) matching `crate::decode_flac_extended`.
///
/// Validates the mapping header/version, the 79-byte BOS page, metadata packet
/// structure (first metadata packet must be `VORBIS_COMMENT`; other known or
/// unknown metadata blocks are validated/skipped bounded), STREAMINFO format
/// and totals, exactly one complete FLAC frame per audio packet, sequence of
/// frame numbers, EOS and final granule positions, and all Ogg/FLAC bounds.
/// Exactly one logical stream is accepted; use
/// `decode_ogg_flac_stream_extended` to select a stream by serial.
pub fn decode_ogg_flac_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    decode_ogg_flac_stream_inner(stream)
}

/// Decode one logical Ogg FLAC stream selected by serial into exact extended
/// PCM. The serial must exist and must carry an Ogg FLAC mapping stream.
pub fn decode_ogg_flac_stream_extended(
    bytes: &[u8],
    serial: u32,
) -> Result<FlacAudio, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = ogg
        .streams
        .iter()
        .find(|stream| stream.serial == serial)
        .ok_or_else(|| {
            CodecError::Decode(format!("Ogg logical stream serial {serial} was not found"))
        })?;
    let first = stream
        .packets
        .first()
        .ok_or_else(|| CodecError::Decode("Ogg FLAC stream has no packets".to_string()))?;
    if !looks_like_ogg_flac_packet(first) {
        return Err(CodecError::Unsupported(
            "Ogg stream is not Ogg FLAC".to_string(),
        ));
    }
    decode_ogg_flac_stream_inner(stream)
}

/// Decode an Ogg FLAC stream into PCM16 `AudioBuffer` using the same legacy
/// profile as `crate::decode_flac`: mono or stereo 16-bit FLAC at
/// 8000-96000 Hz. Extended Ogg FLAC formats use `decode_ogg_flac_extended` or
/// `decode_ogg_flac_stream_extended`.
pub fn decode_ogg_flac(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let ogg = demux_ogg(bytes)?;
    let stream = single_ogg_stream(&ogg)?;
    decode_ogg_flac_stream_audio(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg::{compute_page_crc, parse_ogg_page};
    use crate::{ContainerFormat, probe_media};

    fn tone_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for frame in 0..frames {
            for channel in 0..usize::from(channels) {
                let index = frame * usize::from(channels) + channel;
                let phase = index as f32 * 0.071 + channel as f32 * 0.31;
                let value = (phase.sin() * 20_000.0).round() as i32
                    + ((frame as i32 * 37 + channel as i32 * 101) % 257) - 128;
                samples.push(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
            }
        }
        AudioBuffer::new(sample_rate, channels, samples).expect("valid tone audio")
    }

    fn extended_audio(
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u8,
        frames: usize,
    ) -> FlacAudio {
        let extent = if bits_per_sample >= 31 {
            1i64 << 30
        } else {
            1i64 << (bits_per_sample - 1)
        };
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for frame in 0..frames {
            for channel in 0..usize::from(channels) {
                let index = frame * usize::from(channels) + channel;
                let phase = index as f64 * 0.061 + channel as f64 * 0.47;
                let value = (phase.sin() * (extent as f64 * 0.7)) as i64
                    + ((frame as i64 * 53 + channel as i64 * 71) % 211) - 105;
                let min = -extent;
                let max = extent - 1;
                samples.push(value.clamp(min, max) as i32);
            }
        }
        FlacAudio {
            sample_rate,
            channels,
            bits_per_sample,
            samples_interleaved_i32: samples,
        }
    }

    fn page_summary(bytes: &[u8]) -> Vec<(u8, i64, u32, usize)> {
        let mut pages = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let page = parse_ogg_page(bytes, offset).expect("valid page");
            pages.push((
                page.header_type,
                page.granule_position,
                page.serial,
                page.total_len,
            ));
            offset += page.total_len;
        }
        pages
    }

    fn rewrite_page_crc(bytes: &mut [u8], page_start: usize, page_len: usize) {
        let crc = compute_page_crc(&bytes[page_start..page_start + page_len]);
        bytes[page_start + 22..page_start + 26].copy_from_slice(&crc.to_le_bytes());
    }

    fn first_page_len(bytes: &[u8]) -> usize {
        let segment_count = usize::from(bytes[26]);
        let mut body = 0usize;
        for &segment in &bytes[27..27 + segment_count] {
            body += usize::from(segment);
        }
        27 + segment_count + body
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum MetadataMode {
        DeclaredOne,
        DeclaredThree,
        UnknownCount,
    }

    fn rebuild_with_metadata(audio: &AudioBuffer, mode: MetadataMode) -> Vec<u8> {
        let native = crate::flac::encode_flac(audio).expect("native flac");
        let parts = parse_native_flac_metadata(&native).expect("native metadata");
        let mut streaminfo_payload = parts.streaminfo_payload;
        let streaminfo = parse_streaminfo_payload(&streaminfo_payload).expect("streaminfo");
        let audio_bytes = &native[parts.audio_start..];
        let frames = {
            let mut state = FrameSequenceState::default();
            let mut slices = Vec::new();
            let mut offset = 0usize;
            while offset < audio_bytes.len() {
                let parsed = parse_flac_frame(audio_bytes, offset, &streaminfo, &mut state)
                    .expect("parse frame");
                slices.push((&audio_bytes[offset..offset + parsed.frame_len], parsed.block_size));
                offset += parsed.frame_len;
            }
            slices
        };
        let expected_frames = frames
            .iter()
            .map(|(_, block)| u64::from(*block))
            .sum::<u64>();
        let mut packed = u64::from_be_bytes([
            streaminfo_payload[10],
            streaminfo_payload[11],
            streaminfo_payload[12],
            streaminfo_payload[13],
            streaminfo_payload[14],
            streaminfo_payload[15],
            streaminfo_payload[16],
            streaminfo_payload[17],
        ]);
        packed = (packed & !0x0000_000f_ffff_ffff) | expected_frames;
        streaminfo_payload[10..18].copy_from_slice(&packed.to_be_bytes());

        let header_packets_field = match mode {
            MetadataMode::DeclaredOne => 1u16,
            MetadataMode::DeclaredThree => 3u16,
            MetadataMode::UnknownCount => 0u16,
        };
        let mut identification = Vec::new();
        identification.push(OGG_FLAC_PACKET_TYPE);
        identification.extend_from_slice(b"FLAC");
        identification.push(1);
        identification.push(0);
        identification.extend_from_slice(&header_packets_field.to_be_bytes());
        identification.extend_from_slice(b"fLaC");
        identification.push(0x00);
        identification.extend_from_slice(&[0x00, 0x00, 34]);
        identification.extend_from_slice(&streaminfo_payload);

        let mut comment = Vec::new();
        comment.push(if mode == MetadataMode::DeclaredThree {
            FLAC_BLOCK_VORBIS_COMMENT
        } else {
            0x80 | FLAC_BLOCK_VORBIS_COMMENT
        });
        let mut comment_payload = Vec::new();
        comment_payload.extend_from_slice(&5u32.to_le_bytes());
        comment_payload.extend_from_slice(b"tests");
        comment_payload.extend_from_slice(&1u32.to_le_bytes());
        comment_payload.extend_from_slice(&11u32.to_le_bytes());
        comment_payload.extend_from_slice(b"TITLE=Hello");
        comment.extend_from_slice(&[
            0,
            0,
            comment_payload.len() as u8,
        ]);
        comment.extend_from_slice(&comment_payload);

        let mut padding_packet = Vec::new();
        padding_packet.push(1); // PADDING, not last
        let padding_len = 70_000usize;
        padding_packet.extend_from_slice(&[
            ((padding_len >> 16) & 0xff) as u8,
            ((padding_len >> 8) & 0xff) as u8,
            (padding_len & 0xff) as u8,
        ]);
        padding_packet.resize(4 + padding_len, 0);

        let mut application = Vec::new();
        application.push(0x80 | 2u8); // APPLICATION, last
        let app_payload = b"TESTapplication-data";
        application.extend_from_slice(&[0, 0, app_payload.len() as u8]);
        application.extend_from_slice(app_payload);

        let mut writer = OggPageWriter::new(0x1234_5678);
        writer
            .write_packet(&identification, 0, true, false)
            .expect("write ident");
        writer
            .write_packet(&comment, 0, false, false)
            .expect("write comment");
        if mode == MetadataMode::DeclaredThree {
            writer
                .write_packet(&padding_packet, 0, false, false)
                .expect("write padding");
            writer
                .write_packet(&application, 0, false, false)
                .expect("write application");
        }
        let mut cumulative = 0u64;
        for (index, (frame, block_size)) in frames.iter().enumerate() {
            cumulative += u64::from(*block_size);
            let is_last = index + 1 == frames.len();
            writer
                .write_packet(frame, cumulative as i64, false, is_last)
                .expect("write audio");
        }
        writer.into_bytes()
    }

    #[test]
    fn ogg_flac_roundtrips_short_and_multipage_pcm16_deterministically() {
        for (sample_rate, channels, frames) in [
            (44_100u32, 1u16, 10usize),
            (44_100, 2, 4_410),
            (48_000, 1, 12_345),
            (48_000, 2, 30_000),
            (8_000, 1, 4_000),
            (96_000, 2, 5_000),
        ] {
            let audio = tone_audio(sample_rate, channels, frames);
            let first = encode_ogg_flac(&audio).expect("encode ogg flac");
            let second = encode_ogg_flac(&audio).expect("encode ogg flac again");
            assert_eq!(first, second, "deterministic bytes");
            assert!(first.starts_with(b"OggS"));
            let pages = page_summary(&first);
            assert!(!pages.is_empty());
            assert_eq!(pages[0].0 & 0x02, 0x02, "BOS on first page");
            assert_eq!(pages[0].1, 0, "header granule on first page");
            assert_eq!(pages[0].3, 79, "first page is exactly 79 bytes");
            let last_page = pages.last().expect("last page");
            assert_eq!(last_page.0 & 0x04, 0x04, "EOS on last page");
            assert_eq!(last_page.1, frames as i64);
            assert_eq!(first[28], 0x7f);
            assert_eq!(&first[29..33], b"FLAC");
            assert_eq!(first[33], 1);
            assert_eq!(first[34], 0);
            assert_eq!(u16::from_be_bytes([first[35], first[36]]), 1);
            assert_eq!(&first[37..41], b"fLaC");
            assert_eq!(&first[41..45], &[0x00, 0x00, 0x00, 34]);
            assert!(pages.len() > 2, "multi-page audio stream");

            let decoded = decode_ogg_flac(&first).expect("decode ogg flac");
            assert_eq!(decoded, audio);
            let extended = crate::decode_ogg_flac_extended(&first).expect("extended decode");
            assert_eq!(extended.sample_rate, sample_rate);
            assert_eq!(extended.channels, channels);
            assert_eq!(extended.bits_per_sample, 16);
            assert_eq!(
                extended
                    .samples_interleaved_i32
                    .iter()
                    .map(|&sample| i16::try_from(sample).expect("i16"))
                    .collect::<Vec<_>>(),
                audio.samples()
            );

            let info = probe_media(&first).expect("probe media");
            assert_eq!(info.container, ContainerFormat::Ogg);
            assert_eq!(info.audio_codec.as_deref(), Some("flac"));
            assert_eq!(info.audio_sample_rate, Some(sample_rate));
            assert_eq!(info.audio_channels, Some(channels));
            assert_eq!(info.audio_sample_frames, Some(frames as u64));
            assert!(info.has_audio);
            assert_eq!(info.has_video, false);
            let by_info = probe_ogg_flac(&first).expect("probe ogg flac");
            assert_eq!(by_info, info);
        }
    }

    #[test]
    fn ogg_flac_extended_roundtrips_all_native_flac_profiles() {
        for (sample_rate, channels, bits, frames) in [
            (8_000u32, 1u16, 8u8, 300usize),
            (44_100, 2, 16, 1_000),
            (48_000, 3, 16, 500),
            (48_000, 3, 24, 700),
            (48_000, 1, 32, 500),
            (96_000, 2, 24, 700),
            (192_000, 2, 24, 600),
        ] {
            let audio = extended_audio(sample_rate, channels, bits, frames);
            let encoded = encode_ogg_flac_extended(&audio).expect("extended ogg flac encode");
            let decoded =
                crate::decode_ogg_flac_extended(&encoded).expect("extended ogg flac decode");
            assert_eq!(decoded, audio, "{sample_rate} Hz {channels} ch {bits}-bit");
            let info = probe_ogg_flac(&encoded).expect("extended probe");
            assert_eq!(info.audio_sample_rate, Some(sample_rate));
            assert_eq!(info.audio_channels, Some(channels));
            assert_eq!(info.audio_sample_frames, Some(frames as u64));
            if bits != 16 || channels > 2 || sample_rate > 96_000 {
                assert!(
                    decode_ogg_flac(&encoded).is_err(),
                    "legacy wrapper must reject extended FLAC profile"
                );
            }
        }
    }

    #[test]
    fn ogg_flac_metadata_variations_and_continued_packets_decode() {
        let audio = tone_audio(48_000, 2, 5_000);
        let stream = rebuild_with_metadata(&audio, MetadataMode::DeclaredThree);
        let decoded = decode_ogg_flac(&stream).expect("metadata variation decode");
        assert_eq!(decoded, audio);
        let pages = page_summary(&stream);
        assert!(pages.iter().any(|page| page.0 & 0x01 != 0), "continued page");
        assert!(
            pages.iter().any(|page| page.1 == 0 && page.3 > 1000),
            "large metadata page"
        );

        let stream = rebuild_with_metadata(&audio, MetadataMode::UnknownCount);
        let decoded = decode_ogg_flac(&stream).expect("unknown header count decode");
        assert_eq!(decoded, audio);
        let info = probe_media(&stream).expect("probe unknown header count");
        assert_eq!(info.audio_sample_frames, Some(5_000));
    }

    fn patch_packed_fields(bytes: &mut [u8], info_offset: usize, transform: impl FnOnce(u64) -> u64) {
        let mut packed = u64::from_be_bytes([
            bytes[info_offset + 10],
            bytes[info_offset + 11],
            bytes[info_offset + 12],
            bytes[info_offset + 13],
            bytes[info_offset + 14],
            bytes[info_offset + 15],
            bytes[info_offset + 16],
            bytes[info_offset + 17],
        ]);
        packed = transform(packed);
        bytes[info_offset + 10..info_offset + 18].copy_from_slice(&packed.to_be_bytes());
    }

    #[test]
    fn ogg_flac_rejects_malformed_mapping_metadata_and_limits() {
        let audio = tone_audio(44_100, 1, 600);
        let good = encode_ogg_flac(&audio).expect("encode");
        assert_eq!(decode_ogg_flac(&[]).unwrap_err().code(), "decode");
        assert_eq!(
            decode_ogg_flac(&good[..good.len() - 1]).unwrap_err().code(),
            "decode"
        );
        assert_eq!(decode_ogg_flac(b"not ogg").unwrap_err().code(), "decode");
        let mut cursor = 1usize;
        while cursor < good.len() {
            assert!(decode_ogg_flac(&good[..cursor]).is_err());
            cursor = cursor.saturating_add(37).min(good.len());
        }

        let mut bad_crc = good.clone();
        bad_crc[28] ^= 0x01;
        assert_eq!(decode_ogg_flac(&bad_crc).unwrap_err().code(), "decode");

        let first_len = first_page_len(&good);
        for (offset, value, expected_code) in [
            (28 + 5, 2u8, "unsupported"),
            (28 + 6, 1u8, "unsupported"),
        ] {
            let mut bad_version = good.clone();
            bad_version[offset] = value;
            rewrite_page_crc(&mut bad_version, 0, first_len);
            assert_eq!(
                decode_ogg_flac(&bad_version).unwrap_err().code(),
                expected_code
            );
            assert_eq!(
                probe_ogg_flac(&bad_version).unwrap_err().code(),
                expected_code
            );
        }
        for (offset, value) in [
            (28 + 9, b'X'),
            (28 + 13, 0x04),
            (28 + 13, 0x80),
            (28 + 14, 0x01),
        ] {
            let mut bad_header = good.clone();
            bad_header[offset] = value;
            rewrite_page_crc(&mut bad_header, 0, first_len);
            assert_eq!(decode_ogg_flac(&bad_header).unwrap_err().code(), "decode");
        }
        assert_eq!(
            parse_ogg_flac_identification(&good[28..28 + 50])
                .unwrap_err()
                .code(),
            "decode"
        );

        let info_offset = 28 + 17;
        let mut bad_streaminfo = good.clone();
        bad_streaminfo[info_offset] = 0;
        bad_streaminfo[info_offset + 1] = 0;
        rewrite_page_crc(&mut bad_streaminfo, 0, first_len);
        assert_eq!(
            decode_ogg_flac(&bad_streaminfo).unwrap_err().code(),
            "decode"
        );

        fn check_streaminfo_patch(
            good: &[u8],
            info_offset: usize,
            first_len: usize,
            transform: impl FnOnce(u64) -> u64,
            expected_code: &str,
        ) {
            let mut bad = good.to_vec();
            patch_packed_fields(&mut bad, info_offset, transform);
            rewrite_page_crc(&mut bad, 0, first_len);
            assert_eq!(
                decode_ogg_flac(&bad).unwrap_err().code(),
                expected_code
            );
            if expected_code == "unsupported" {
                assert_eq!(
                    probe_ogg_flac(&bad).unwrap_err().code(),
                    "unsupported"
                );
            }
        }
        check_streaminfo_patch(
            &good,
            info_offset,
            first_len,
            |packed| packed & !(0xfffff_u64 << 44),
            "decode",
        );
        check_streaminfo_patch(
            &good,
            info_offset,
            first_len,
            |packed| (packed & !(0xfffff_u64 << 44)) | (4_000_u64 << 44),
            "unsupported",
        );
        check_streaminfo_patch(
            &good,
            info_offset,
            first_len,
            |packed| packed & !(0x1f_u64 << 36),
            "unsupported",
        );
        check_streaminfo_patch(
            &good,
            info_offset,
            first_len,
            |packed| (packed & !(0x7_u64 << 41)) | (1_u64 << 41),
            "decode",
        );
        check_streaminfo_patch(
            &good,
            info_offset,
            first_len,
            |packed| (packed & !0x0000_000f_ffff_ffff) | 0x0000_000f_ffff_ffff,
            "unsupported",
        );

        let stream = rebuild_with_metadata(&audio, MetadataMode::DeclaredOne);
        let pages = page_summary(&stream);
        assert!(pages.len() >= 3);
        let page1_start = pages[0].3;
        let page1_len = pages[1].3;
        let page1_segments = usize::from(stream[page1_start + 26]);
        let metadata_offset = page1_start + 27 + page1_segments;
        let mut bad_metadata = stream.clone();
        bad_metadata[metadata_offset] = (bad_metadata[metadata_offset] & 0x80) | 1;
        rewrite_page_crc(&mut bad_metadata, page1_start, page1_len);
        assert_eq!(
            decode_ogg_flac(&bad_metadata).unwrap_err().code(),
            "decode"
        );
        let mut bad_metadata_len = stream.clone();
        bad_metadata_len[metadata_offset + 3] ^= 0x01;
        rewrite_page_crc(&mut bad_metadata_len, page1_start, page1_len);
        assert_eq!(
            decode_ogg_flac(&bad_metadata_len).unwrap_err().code(),
            "decode"
        );

        let pages = page_summary(&good);
        let last = *pages.last().expect("last page");
        let last_start = good.len() - last.3;
        let mut bad_granule = good.clone();
        bad_granule[last_start + 6..last_start + 14]
            .copy_from_slice(&(last.1 + 1).to_le_bytes());
        rewrite_page_crc(&mut bad_granule, last_start, last.3);
        assert_eq!(decode_ogg_flac(&bad_granule).unwrap_err().code(), "decode");
        assert_eq!(probe_ogg_flac(&bad_granule).unwrap_err().code(), "decode");

        let mut bad_frame = good.clone();
        {
            let last_page = &mut bad_frame[last_start..last_start + last.3];
            let last_segments = usize::from(last_page[26]);
            let payload_start = 27 + last_segments;
            let payload_len: usize = last_page[27..27 + last_segments]
                .iter()
                .map(|&value| usize::from(value))
                .sum();
            assert!(payload_len >= 3);
            last_page[payload_start + payload_len - 3] ^= 0x01;
        }
        rewrite_page_crc(&mut bad_frame, last_start, last.3);
        assert_eq!(decode_ogg_flac(&bad_frame).unwrap_err().code(), "decode");

        let mut bad_count = good.clone();
        bad_count[28 + 7..28 + 9].copy_from_slice(&7u16.to_be_bytes());
        rewrite_page_crc(&mut bad_count, 0, first_len);
        assert_eq!(decode_ogg_flac(&bad_count).unwrap_err().code(), "decode");

        let empty = AudioBuffer::new(44_100, 1, Vec::new()).expect("empty buffer");
        assert_eq!(encode_ogg_flac(&empty).unwrap_err().code(), "invalid_frame");
        let bad_format = FlacAudio {
            sample_rate: 44_100,
            channels: 2,
            bits_per_sample: 12,
            samples_interleaved_i32: vec![0; 8],
        };
        assert_eq!(
            encode_ogg_flac_extended(&bad_format).unwrap_err().code(),
            "unsupported"
        );
    }

    #[test]
    fn ogg_flac_multiplexed_stream_selection_and_probe_errors() {
        let first = encode_ogg_flac(&tone_audio(44_100, 1, 300)).expect("first");
        let second = encode_ogg_flac(&tone_audio(48_000, 2, 500)).expect("second");
        let mut first_pages = Vec::new();
        let mut offset = 0usize;
        while offset < first.len() {
            let page = parse_ogg_page(&first, offset).expect("page");
            first_pages.push(first[offset..offset + page.total_len].to_vec());
            offset += page.total_len;
        }
        let mut second_bytes = second.clone();
        let mut offset = 0usize;
        while offset < second_bytes.len() {
            let page_len = parse_ogg_page(&second_bytes, offset).expect("page").total_len;
            second_bytes[offset + 14..offset + 18]
                .copy_from_slice(&0x1234_5678u32.to_le_bytes());
            rewrite_page_crc(&mut second_bytes, offset, page_len);
            offset += page_len;
        }
        let mut second_pages = Vec::new();
        let mut offset = 0usize;
        while offset < second_bytes.len() {
            let page = parse_ogg_page(&second_bytes, offset).expect("page");
            second_pages.push(second_bytes[offset..offset + page.total_len].to_vec());
            offset += page.total_len;
        }
        let mut combined = Vec::new();
        combined.extend_from_slice(&first_pages[0]);
        combined.extend_from_slice(&second_pages[0]);
        let max_len = first_pages.len().max(second_pages.len());
        for index in 1..max_len {
            if let Some(page) = first_pages.get(index) {
                combined.extend_from_slice(page);
            }
            if let Some(page) = second_pages.get(index) {
                combined.extend_from_slice(page);
            }
        }
        let serials = crate::ogg_stream_serials(&combined).expect("serials");
        assert_eq!(serials.len(), 2);
        let decoded_first = crate::decode_ogg_flac_stream_extended(&combined, serials[0])
            .expect("select first");
        assert_eq!(decoded_first.sample_rate, 44_100);
        let decoded_second = crate::decode_ogg_flac_stream_extended(&combined, serials[1])
            .expect("select second");
        assert_eq!(decoded_second.sample_rate, 48_000);
        assert_eq!(decode_ogg_flac(&combined).unwrap_err().code(), "unsupported");
        let info = probe_media(&combined).expect("probe first stream");
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(info.stream_count, Some(2));

        assert_eq!(probe_ogg_flac(b"not ogg").unwrap_err().code(), "decode");
        let opus = crate::encode_ogg_opus(&tone_audio(48_000, 1, 4_800), 60).expect("opus");
        assert_eq!(probe_ogg_flac(&opus).unwrap_err().code(), "unsupported");
        assert_eq!(
            crate::decode_ogg_flac(&opus).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(
            crate::decode_ogg_flac_extended(&opus).unwrap_err().code(),
            "unsupported"
        );
        assert!(crate::decode_ogg(&opus).is_ok());
        let vorbis = crate::encode_ogg_vorbis(&tone_audio(44_100, 2, 4_410), 50).expect("vorbis");
        assert!(crate::decode_ogg(&vorbis).is_ok());
    }

    #[test]
    fn flac_frame_parser_matches_native_roundtrip() {
        let audio = tone_audio(48_000, 2, 3_000);
        let native = crate::flac::encode_flac(&audio).expect("native flac");
        let parts = parse_native_flac_metadata(&native).expect("parts");
        let streaminfo = parse_streaminfo_payload(&parts.streaminfo_payload).expect("streaminfo");
        let (frames, total) = split_flac_frames(&native[parts.audio_start..], &streaminfo)
            .expect("split native frames");
        assert_eq!(total, 3_000);
        assert!(!frames.is_empty());
        let stream = encode_ogg_flac(&audio).expect("ogg flac");
        assert!(decode_ogg_flac(&stream).is_ok());
        assert_eq!(page_summary(&stream)[0].3, 79);
    }
}