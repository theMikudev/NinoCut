//! Native Matroska (MKV) muxer/demuxer for H.264/HEVC/AV1/VP9 video and
//! optional AAC-LC, HE-AAC v1, Opus, or FLAC audio.
//!
//! This is a deterministic, checked EBML/Matroska subset with no external
//! dependencies:
//!
//! * EBML header (`DocType "matroska"`), one `Segment`, `Info`, `Tracks`,
//!   and `Cluster` elements with `TimecodeScale = 1_000_000` (1 ms ticks).
//! * Video track `V_VP9`, `V_AV1` (validated `av1C` `CodecPrivate`),
//!   `V_MPEG4/ISO/AVC` (validated `avcC` `CodecPrivate`), or
//!   `V_MPEGH/ISO/HEVC` (validated `hvcC` `CodecPrivate`).
//! * Optional audio track `A_OPUS` (`OpusHead`, `CodecDelay`, `SeekPreRoll`,
//!   final `DiscardPadding`), `A_AAC` (raw `AudioSpecificConfig` for AAC-LC
//!   or explicit hierarchical SBR HE-AAC v1), or `A_FLAC` (STREAMINFO
//!   `CodecPrivate`).
//! * `SimpleBlock` for normal packets and `BlockGroup` only when
//!   `DiscardPadding` is needed. One frame per block; lacing is rejected.
//! * No SeekHead/Cues/Tags are emitted; the output is a valid Matroska file.
//!
//! The demuxer accepts known- and unknown-size `Segment` and `Cluster`
//! elements, validates parent CRC-32 elements, skips `SeekHead`/`Cues`/
//! `Tags`/`Chapters`/`Attachments`/`Void` and unknown known-size elements
//! within the element budget, and rejects unsupported features with typed
//! errors. Block lacing, `BlockAdditions`, `CodecState`, `Slices`,
//! `SilentTracks`, invisible/discardable block flags, `ContentEncodings`
//! (encryption/compression), subtitles/other track types, encrypted blocks,
//! multiple video or audio tracks, and unsupported codecs return typed errors.
//! CRC-32 elements in parsed parents (EBML header, Segment, Info, Tracks,
//! TrackEntry, Cluster, BlockGroup) are validated against their parent data.

use crate::aac::{
    AacConfigInfo, AacEncoded, decode_aac_samples, encode_aac, encode_aac_with_bitrate,
    encode_heaac_packets, parse_aac_config,
};
use crate::av1::{
    decode_av1_packets, encode_av1_video, inspect_obu_stream, parse_sequence_header,
    validate_config_obus,
};
use crate::avif::Av1CConfig;
use crate::flac::{decode_flac_extended, encode_flac, wrapper_audio_from_extended};
use crate::h264::{
    AvcConfig, avcc_sample_to_annex_b, build_avcc, decode_stream_to_frames, encode_h264,
    parse_avc_config_strict, validate_h264_sps_nal,
};
use crate::hevc::{
    build_hvcc, decode_hevc_annexb, encode_hevc_for_mp4, hvcc_sample_to_annex_b,
};
use crate::mp4::{HevcMp4Config, parse_hvcc_payload};
use crate::ogg_flac::{
    FrameSequenceState, OggFlacStreamInfo, parse_flac_frame, parse_native_flac_metadata,
    parse_streaminfo_payload, read_u24_be,
};
use crate::opus::{
    OPUS_FRAME_SAMPLES, OPUS_PRE_SKIP, OPUS_SAMPLE_RATE, decode_opus, encode_opus,
    padding_samples_from_ns, parse_opus_head,
};
use crate::vp9::{decode_vp9, encode_vp9};
use crate::{AudioBuffer, CodecError, Frame, MAX_NATIVE_DECODED_BYTES};

const MAX_MKV_BYTES: usize = 512 * 1024 * 1024;
const MAX_MKV_DIMENSION: u32 = 16_384;
const MAX_MKV_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_MKV_ELEMENTS: usize = 4_000_000;
const MAX_CODEC_PRIVATE_BYTES: usize = 65_536;
const MAX_MKV_FRAMES: usize = 100_000;
const MAX_MKV_AUDIO_PACKETS: usize = 1_000_000;
const MAX_MKV_AUDIO_SAMPLES: usize = 64_000_000;
const MAX_MKV_BITSTREAM_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_CLUSTER_SPAN_MS: u64 = 30_000;
const OPUS_CODEC_DELAY_NS: u64 =
    (OPUS_PRE_SKIP as u64 * 1_000_000_000) / OPUS_SAMPLE_RATE as u64;
const SEEK_PRE_ROLL_NS: u64 = 80_000_000;

// EBML element IDs (including their VINT marker bits).
const EBML_HEADER: u32 = 0x1A45_DFA3;
const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
const EBML_VERSION: u32 = 0x4286;
const EBML_READ_VERSION: u32 = 0x42F7;
const EBML_MAX_ID_LENGTH: u32 = 0x42F2;
const EBML_MAX_SIZE_LENGTH: u32 = 0x42F3;
const DOC_TYPE: u32 = 0x4282;
const DOC_TYPE_VERSION: u32 = 0x4287;
const DOC_TYPE_READ_VERSION: u32 = 0x4285;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const INFO: u32 = 0x1549_A966;
const TIMECODE_SCALE: u32 = 0x2AD7_B1;
const MUXING_APP: u32 = 0x4D80;
const WRITING_APP: u32 = 0x5741;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_UID: u32 = 0x73C5;
const TRACK_TYPE: u32 = 0x83;
const FLAG_LACING: u32 = 0x9C;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const CODEC_DELAY: u32 = 0x56AA;
const SEEK_PRE_ROLL: u32 = 0x56BB;
const DEFAULT_DURATION: u32 = 0x23E3_83;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
const AUDIO: u32 = 0xE1;
const SAMPLING_FREQUENCY: u32 = 0xB5;
const CHANNELS: u32 = 0x9F;
const BIT_DEPTH: u32 = 0x6264;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const CLUSTER: u32 = 0x1F43_B675;
const TIMECODE: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const DISCARD_PADDING: u32 = 0x75A2;
const REFERENCE_BLOCK: u32 = 0xFB;
const REFERENCE_PRIORITY: u32 = 0xFA;
const BLOCK_DURATION: u32 = 0x9B;
const BLOCK_ADDITIONS: u32 = 0x75A1;
const BLOCK_VIRTUAL: u32 = 0xA2;
const CODEC_STATE: u32 = 0xA4;
const SLICES: u32 = 0x8E;
const REFERENCE_FRAME: u32 = 0xC8;
const ENCRYPTED_BLOCK: u32 = 0xAF;
const POSITION: u32 = 0xA7;
const PREV_SIZE: u32 = 0xAB;
const SILENT_TRACKS: u32 = 0x5854;
const TRACK_OPERATION: u32 = 0xE2;
const TRACK_TRANSLATE: u32 = 0x6624;
const ALPHA_MODE: u32 = 0x53C0;
const CUES: u32 = 0x1C53_BB6B;
const TAGS: u32 = 0x1254_C367;
const CHAPTERS: u32 = 0x1043_A770;
const ATTACHMENTS: u32 = 0x1941_A469;
const VOID: u32 = 0xEC;
const CRC32: u32 = 0xBF;
const CRC32_LENGTH: usize = 4;

const TRACK_TYPE_VIDEO: u64 = 1;
const TRACK_TYPE_AUDIO: u64 = 2;
const MUXING_APP_NAME: &str = "NinoCut";
const WRITING_APP_NAME: &str = "NinoCut";
const FLAC_METADATA_BLOCKS_LIMIT: usize = 4096;

/// Video codec written by the native Matroska muxer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MkvVideoCodec {
    H264,
    Hevc,
    Av1,
    Vp9,
}

/// Audio codec written by the native Matroska muxer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MkvAudioCodec {
    AacLc,
    HeAacV1,
    Opus,
    Flac,
}

/// Optional PCM16 audio encoded into a Matroska file.
#[derive(Clone, Copy, Debug)]
pub struct MkvAudioConfig<'a> {
    pub audio: &'a AudioBuffer,
    pub codec: MkvAudioCodec,
    /// Audio quality 1..=100: AAC-LC encoder quality (when no bitrate is
    /// given) or Opus quality; ignored for lossless FLAC and HE-AAC v1
    /// (which uses `bitrate_kbps`, default 96).
    pub quality: u8,
    /// Explicit AAC-LC (16..=192 kbps) or HE-AAC v1 (8..=192 kbps) target
    /// bitrate; rejected for Opus and FLAC.
    pub bitrate_kbps: Option<u32>,
}

// ---------------------------------------------------------------------------
// EBML writing
// ---------------------------------------------------------------------------

fn write_id(out: &mut Vec<u8>, id: u32) {
    let bit_len = 32 - id.leading_zeros() as usize;
    let length = bit_len.div_ceil(8);
    let bytes = id.to_be_bytes();
    let start = 4usize.saturating_sub(length);
    out.extend_from_slice(&bytes[start..]);
}

fn write_vint_size(out: &mut Vec<u8>, value: u64) -> Result<(), CodecError> {
    for length in 1..=8usize {
        let bits = 7 * length;
        let max_value = (1u64 << bits) - 2;
        if value <= max_value {
            let marker = 1u64 << bits;
            let encoded = value | marker;
            let bytes = encoded.to_be_bytes();
            let start = 8 - length;
            out.extend_from_slice(&bytes[start..]);
            return Ok(());
        }
    }
    Err(CodecError::Unsupported(
        "Matroska element size exceeds the EBML 56-bit limit".to_string(),
    ))
}

fn write_element(out: &mut Vec<u8>, id: u32, payload: &[u8]) -> Result<(), CodecError> {
    write_id(out, id);
    write_vint_size(out, payload.len() as u64)?;
    out.extend_from_slice(payload);
    Ok(())
}

fn push_uint_bytes(out: &mut Vec<u8>, value: u64) {
    if value == 0 {
        out.push(0);
        return;
    }
    let bytes = value.to_be_bytes();
    let start = bytes.iter().position(|byte| *byte != 0).unwrap_or(7);
    out.extend_from_slice(&bytes[start..]);
}

fn push_signed_bytes(out: &mut Vec<u8>, value: i64) {
    let bytes = value.to_be_bytes();
    let mut start = 0usize;
    while start < 7 {
        let current = bytes[start];
        let next = bytes[start + 1];
        let redundant = (current == 0x00 && (next & 0x80) == 0)
            || (current == 0xFF && (next & 0x80) != 0);
        if !redundant {
            break;
        }
        start += 1;
    }
    out.extend_from_slice(&bytes[start..]);
}

fn push_uint_element(out: &mut Vec<u8>, id: u32, value: u64) -> Result<(), CodecError> {
    let mut payload = Vec::with_capacity(8);
    push_uint_bytes(&mut payload, value);
    write_element(out, id, &payload)
}

fn push_signed_element(out: &mut Vec<u8>, id: u32, value: i64) -> Result<(), CodecError> {
    let mut payload = Vec::with_capacity(8);
    push_signed_bytes(&mut payload, value);
    write_element(out, id, &payload)
}

fn push_float_element(out: &mut Vec<u8>, id: u32, value: f64) -> Result<(), CodecError> {
    write_element(out, id, &value.to_be_bytes())
}

fn push_string_element(out: &mut Vec<u8>, id: u32, value: &str) -> Result<(), CodecError> {
    write_element(out, id, value.as_bytes())
}

fn scale_round(value: u64, multiplier: u64, divisor: u64) -> Result<u64, CodecError> {
    if divisor == 0 {
        return Err(CodecError::Unsupported(
            "Matroska timestamp divisor is zero".to_string(),
        ));
    }
    let numerator = u128::from(value)
        .checked_mul(u128::from(multiplier))
        .ok_or_else(|| CodecError::Unsupported("Matroska timestamp overflows".to_string()))?;
    let denominator = u128::from(divisor);
    let rounded = numerator
        .checked_add(denominator / 2)
        .ok_or_else(|| CodecError::Unsupported("Matroska timestamp overflows".to_string()))?
        / denominator;
    u64::try_from(rounded)
        .map_err(|_| CodecError::Unsupported("Matroska timestamp exceeds 64 bits".to_string()))
}

fn check_output_size(len: usize) -> Result<(), CodecError> {
    if len > MAX_MKV_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Matroska output exceeds the {MAX_MKV_BYTES} byte native size budget"
        )));
    }
    Ok(())
}

fn build_ebml_header() -> Result<Vec<u8>, CodecError> {
    let mut body = Vec::new();
    push_uint_element(&mut body, EBML_VERSION, 1)?;
    push_uint_element(&mut body, EBML_READ_VERSION, 1)?;
    push_uint_element(&mut body, EBML_MAX_ID_LENGTH, 4)?;
    push_uint_element(&mut body, EBML_MAX_SIZE_LENGTH, 8)?;
    push_string_element(&mut body, DOC_TYPE, "matroska")?;
    push_uint_element(&mut body, DOC_TYPE_VERSION, 4)?;
    push_uint_element(&mut body, DOC_TYPE_READ_VERSION, 2)?;
    let mut out = Vec::new();
    write_element(&mut out, EBML_HEADER, &body)?;
    Ok(out)
}

fn build_info(duration_ms: u64) -> Result<Vec<u8>, CodecError> {
    let mut body = Vec::new();
    push_uint_element(&mut body, TIMECODE_SCALE, 1_000_000)?;
    push_string_element(&mut body, MUXING_APP, MUXING_APP_NAME)?;
    push_string_element(&mut body, WRITING_APP, WRITING_APP_NAME)?;
    push_float_element(&mut body, DURATION, duration_ms as f64)?;
    let mut out = Vec::new();
    write_element(&mut out, INFO, &body)?;
    Ok(out)
}

struct EncodedAudioPacket {
    data: Vec<u8>,
    timestamp_ms: u64,
    discard_padding_ns: Option<i64>,
}

struct EncodedMkvAudio {
    codec_id: &'static str,
    codec_private: Vec<u8>,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: Option<u8>,
    codec_delay_ns: Option<u64>,
    seek_pre_roll_ns: Option<u64>,
    duration_ms: u64,
    packets: Vec<EncodedAudioPacket>,
}

fn encode_mkv_audio(config: MkvAudioConfig<'_>) -> Result<EncodedMkvAudio, CodecError> {
    match config.codec {
        MkvAudioCodec::Opus => {
            if config.bitrate_kbps.is_some() {
                return Err(CodecError::Unsupported(
                    "Matroska Opus encoding does not support bitrate_kbps; use audio quality"
                        .to_string(),
                ));
            }
            let encoded = encode_opus(config.audio, config.quality)?;
            let packet_count = encoded.packets.len();
            if packet_count > MAX_MKV_AUDIO_PACKETS {
                return Err(CodecError::Unsupported(
                    "Matroska has too many audio packets".to_string(),
                ));
            }
            let last_index = packet_count.saturating_sub(1);
            let mut packets = Vec::with_capacity(packet_count);
            for (index, packet) in encoded.packets.iter().enumerate() {
                let sample_position = (index as u64)
                    .checked_mul(OPUS_FRAME_SAMPLES as u64)
                    .ok_or_else(|| {
                        CodecError::Unsupported("Matroska audio timestamp overflows".to_string())
                    })?;
                let timestamp_ms = scale_round(sample_position, 1000, u64::from(OPUS_SAMPLE_RATE))?;
                let discard_padding_ns =
                    if index == last_index && encoded.discard_padding_ns > 0 {
                        Some(i64::try_from(encoded.discard_padding_ns).map_err(|_| {
                            CodecError::Unsupported("Matroska DiscardPadding overflows".to_string())
                        })?)
                    } else {
                        None
                    };
                packets.push(EncodedAudioPacket {
                    data: packet.clone(),
                    timestamp_ms,
                    discard_padding_ns,
                });
            }
            let duration_ms = scale_round(encoded.input_samples, 1000, u64::from(OPUS_SAMPLE_RATE))?;
            Ok(EncodedMkvAudio {
                codec_id: "A_OPUS",
                codec_private: encoded.opus_head.clone(),
                sample_rate: OPUS_SAMPLE_RATE,
                channels: encoded.channels,
                bits_per_sample: None,
                codec_delay_ns: Some(OPUS_CODEC_DELAY_NS),
                seek_pre_roll_ns: Some(SEEK_PRE_ROLL_NS),
                duration_ms,
                packets,
            })
        }
        MkvAudioCodec::AacLc => {
            let encoded = match config.bitrate_kbps {
                Some(kbps) => {
                    if !(16..=192).contains(&kbps) {
                        return Err(CodecError::Encode(format!(
                            "AAC bitrate must be between 16 and 192 kbps, got {kbps} kbps"
                        )));
                    }
                    encode_aac_with_bitrate(config.audio, kbps * 1_000)?
                }
                None => encode_aac(config.audio, config.quality)?,
            };
            let AacEncoded {
                packets: raw_packets,
                audio_specific_config,
                sample_rate,
                channels,
                input_samples,
                samples_per_packet,
                ..
            } = encoded;
            if raw_packets.len() > MAX_MKV_AUDIO_PACKETS {
                return Err(CodecError::Unsupported(
                    "Matroska has too many audio packets".to_string(),
                ));
            }
            let mut packets = Vec::with_capacity(raw_packets.len());
            for (index, packet) in raw_packets.into_iter().enumerate() {
                let sample_position = (index as u64)
                    .checked_mul(u64::from(samples_per_packet))
                    .ok_or_else(|| {
                        CodecError::Unsupported("Matroska audio timestamp overflows".to_string())
                    })?;
                let timestamp_ms = scale_round(sample_position, 1000, u64::from(sample_rate))?;
                packets.push(EncodedAudioPacket {
                    data: packet,
                    timestamp_ms,
                    discard_padding_ns: None,
                });
            }
            let duration_ms = scale_round(input_samples, 1000, u64::from(sample_rate))?;
            Ok(EncodedMkvAudio {
                codec_id: "A_AAC",
                codec_private: audio_specific_config,
                sample_rate,
                channels,
                bits_per_sample: None,
                codec_delay_ns: None,
                seek_pre_roll_ns: None,
                duration_ms,
                packets,
            })
        }
        MkvAudioCodec::HeAacV1 => {
            let kbps = config.bitrate_kbps.unwrap_or(96);
            if !(8..=192).contains(&kbps) {
                return Err(CodecError::Encode(format!(
                    "HE-AAC bitrate must be between 8 and 192 kbps, got {kbps} kbps"
                )));
            }
            let encoded = encode_heaac_packets(config.audio, kbps)?;
            let AacEncoded {
                packets: raw_packets,
                audio_specific_config,
                sample_rate,
                channels,
                input_samples,
                samples_per_packet,
                ..
            } = encoded;
            if raw_packets.len() > MAX_MKV_AUDIO_PACKETS {
                return Err(CodecError::Unsupported(
                    "Matroska has too many audio packets".to_string(),
                ));
            }
            let mut packets = Vec::with_capacity(raw_packets.len());
            for (index, packet) in raw_packets.into_iter().enumerate() {
                let sample_position = (index as u64)
                    .checked_mul(u64::from(samples_per_packet))
                    .ok_or_else(|| {
                        CodecError::Unsupported("Matroska audio timestamp overflows".to_string())
                    })?;
                let timestamp_ms = scale_round(sample_position, 1000, u64::from(sample_rate))?;
                packets.push(EncodedAudioPacket {
                    data: packet,
                    timestamp_ms,
                    discard_padding_ns: None,
                });
            }
            let duration_ms = scale_round(input_samples, 1000, u64::from(sample_rate))?;
            Ok(EncodedMkvAudio {
                codec_id: "A_AAC",
                codec_private: audio_specific_config,
                sample_rate,
                channels,
                bits_per_sample: None,
                codec_delay_ns: None,
                seek_pre_roll_ns: None,
                duration_ms,
                packets,
            })
        }
        MkvAudioCodec::Flac => {
            if config.bitrate_kbps.is_some() {
                return Err(CodecError::Unsupported(
                    "Matroska FLAC encoding does not support bitrate_kbps".to_string(),
                ));
            }
            let native = encode_flac(config.audio)?;
            let parts = parse_native_flac_metadata(&native)
                .map_err(|message| CodecError::Encode(format!("FLAC muxing failed: {message}")))?;
            let streaminfo = parse_streaminfo_payload(&parts.streaminfo_payload)?;
            let audio_data = native.get(parts.audio_start..).ok_or_else(|| {
                CodecError::Encode("FLAC muxing failed: invalid audio offset".to_string())
            })?;
            let mut state = FrameSequenceState::default();
            let mut packets = Vec::new();
            let mut offset = 0usize;
            let mut cumulative_samples = 0u64;
            while offset < audio_data.len() {
                if packets.len() >= MAX_MKV_AUDIO_PACKETS {
                    return Err(CodecError::Unsupported(
                        "Matroska has too many audio packets".to_string(),
                    ));
                }
                let parsed = parse_flac_frame(audio_data, offset, &streaminfo, &mut state)
                    .map_err(|message| {
                        CodecError::Encode(format!("FLAC muxing failed: {message}"))
                    })?;
                let end = offset.checked_add(parsed.frame_len).ok_or_else(|| {
                    CodecError::Encode("FLAC muxing failed: frame offset overflows".to_string())
                })?;
                let frame = audio_data.get(offset..end).ok_or_else(|| {
                    CodecError::Encode("FLAC muxing failed: truncated frame".to_string())
                })?;
                let timestamp_ms =
                    scale_round(cumulative_samples, 1000, u64::from(streaminfo.sample_rate))?;
                packets.push(EncodedAudioPacket {
                    data: frame.to_vec(),
                    timestamp_ms,
                    discard_padding_ns: None,
                });
                cumulative_samples = cumulative_samples
                    .checked_add(u64::from(parsed.block_size))
                    .ok_or_else(|| {
                        CodecError::Unsupported("Matroska FLAC sample count overflows".to_string())
                    })?;
                offset = end;
            }
            if packets.is_empty() {
                return Err(CodecError::Encode(
                    "FLAC muxing failed: no audio frames".to_string(),
                ));
            }
            if streaminfo.total_samples != 0 && streaminfo.total_samples != cumulative_samples {
                return Err(CodecError::Encode(
                    "FLAC muxing failed: STREAMINFO total samples mismatch".to_string(),
                ));
            }
            let duration_ms =
                scale_round(cumulative_samples, 1000, u64::from(streaminfo.sample_rate))?;
            Ok(EncodedMkvAudio {
                codec_id: "A_FLAC",
                codec_private: parts.streaminfo_payload.to_vec(),
                sample_rate: streaminfo.sample_rate,
                channels: streaminfo.channels,
                bits_per_sample: Some(streaminfo.bits_per_sample),
                codec_delay_ns: None,
                seek_pre_roll_ns: None,
                duration_ms,
                packets,
            })
        }
    }
}

fn build_tracks(
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    codec_id: &str,
    codec_private: Option<&[u8]>,
    audio: Option<&EncodedMkvAudio>,
) -> Result<Vec<u8>, CodecError> {
    let default_duration_ns = scale_round(
        u64::from(fps_denominator),
        1_000_000_000,
        u64::from(fps_numerator),
    )?;
    if default_duration_ns == 0 {
        return Err(CodecError::Unsupported(
            "Matroska frame rate exceeds DefaultDuration resolution".to_string(),
        ));
    }
    let mut tracks_body = Vec::new();

    let mut video = Vec::new();
    push_uint_element(&mut video, PIXEL_WIDTH, u64::from(width))?;
    push_uint_element(&mut video, PIXEL_HEIGHT, u64::from(height))?;

    let mut video_entry = Vec::new();
    push_uint_element(&mut video_entry, TRACK_NUMBER, 1)?;
    push_uint_element(&mut video_entry, TRACK_UID, 1)?;
    push_uint_element(&mut video_entry, TRACK_TYPE, TRACK_TYPE_VIDEO)?;
    push_uint_element(&mut video_entry, FLAG_LACING, 0)?;
    push_string_element(&mut video_entry, CODEC_ID, codec_id)?;
    if let Some(private) = codec_private {
        write_element(&mut video_entry, CODEC_PRIVATE, private)?;
    }
    push_uint_element(&mut video_entry, DEFAULT_DURATION, default_duration_ns)?;
    write_element(&mut video_entry, VIDEO, &video)?;
    write_element(&mut tracks_body, TRACK_ENTRY, &video_entry)?;

    if let Some(audio) = audio {
        let mut audio_settings = Vec::new();
        push_float_element(
            &mut audio_settings,
            SAMPLING_FREQUENCY,
            f64::from(audio.sample_rate),
        )?;
        push_uint_element(
            &mut audio_settings,
            CHANNELS,
            u64::from(audio.channels),
        )?;
        if let Some(bits) = audio.bits_per_sample {
            push_uint_element(&mut audio_settings, BIT_DEPTH, u64::from(bits))?;
        }

        let mut audio_entry = Vec::new();
        push_uint_element(&mut audio_entry, TRACK_NUMBER, 2)?;
        push_uint_element(&mut audio_entry, TRACK_UID, 2)?;
        push_uint_element(&mut audio_entry, TRACK_TYPE, TRACK_TYPE_AUDIO)?;
        push_uint_element(&mut audio_entry, FLAG_LACING, 0)?;
        push_string_element(&mut audio_entry, CODEC_ID, audio.codec_id)?;
        write_element(&mut audio_entry, CODEC_PRIVATE, &audio.codec_private)?;
        if let Some(delay) = audio.codec_delay_ns {
            push_uint_element(&mut audio_entry, CODEC_DELAY, delay)?;
        }
        if let Some(pre_roll) = audio.seek_pre_roll_ns {
            push_uint_element(&mut audio_entry, SEEK_PRE_ROLL, pre_roll)?;
        }
        write_element(&mut audio_entry, AUDIO, &audio_settings)?;
        write_element(&mut tracks_body, TRACK_ENTRY, &audio_entry)?;
    }

    let mut out = Vec::new();
    write_element(&mut out, TRACKS, &tracks_body)?;
    Ok(out)
}

struct MuxBlock<'a> {
    track_number: u64,
    timestamp_ms: u64,
    keyframe: bool,
    data: &'a [u8],
    discard_padding_ns: Option<i64>,
    order: u8,
    sequence: usize,
}

fn append_block(
    out: &mut Vec<u8>,
    block: &MuxBlock<'_>,
    relative_timecode: i16,
) -> Result<(), CodecError> {
    let mut block_bytes = Vec::with_capacity(block.data.len() + 12);
    write_vint_size(&mut block_bytes, block.track_number)?;
    block_bytes.extend_from_slice(&relative_timecode.to_be_bytes());
    if let Some(padding_ns) = block.discard_padding_ns {
        block_bytes.push(0);
        block_bytes.extend_from_slice(block.data);
        let mut group = Vec::new();
        write_element(&mut group, BLOCK, &block_bytes)?;
        push_signed_element(&mut group, DISCARD_PADDING, padding_ns)?;
        write_element(out, BLOCK_GROUP, &group)
    } else {
        let flags = if block.keyframe { 0x80u8 } else { 0u8 };
        block_bytes.push(flags);
        block_bytes.extend_from_slice(block.data);
        write_element(out, SIMPLE_BLOCK, &block_bytes)
    }
}

/// Encode RGBA frames (and optional PCM16 audio) as a native Matroska file.
///
/// Output bytes are deterministic. The video track uses `V_MPEG4/ISO/AVC`
/// (Constrained Baseline 8-bit 4:2:0 with `avcC`), `V_MPEGH/ISO/HEVC`
/// (Main 8-bit 4:2:0 with `hvcC`), `V_AV1` (8-bit 4:2:0 Main with `av1C`),
/// or `V_VP9` (8-bit 4:2:0). Optional audio uses `A_AAC` (AAC-LC or
/// HE-AAC v1 `AudioSpecificConfig`), `A_OPUS` (48 kHz mono/stereo), or
/// `A_FLAC` (raw 34-byte STREAMINFO `CodecPrivate`).
pub fn encode_mkv(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    video_codec: MkvVideoCodec,
    quality: u8,
    audio: Option<MkvAudioConfig<'_>>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a Matroska file needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "Matroska frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "Matroska video quality must be between 1 and 100".to_string(),
        ));
    }
    if frames.len() > MAX_MKV_FRAMES {
        return Err(CodecError::Unsupported(
            "Matroska has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "Matroska frame is empty".to_string(),
        ));
    }
    if width > MAX_MKV_DIMENSION || height > MAX_MKV_DIMENSION {
        return Err(CodecError::Unsupported(
            "Matroska video dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_MKV_PIXELS {
        return Err(CodecError::Unsupported(
            "Matroska video dimensions exceed the 64 Mi pixel limit".to_string(),
        ));
    }
    let (packets, keyframes, codec_id, codec_private, track_width, track_height) =
        match video_codec {
            MkvVideoCodec::H264 => {
                let encoded = encode_h264(frames, fps_numerator, fps_denominator, quality)?;
                let mut keyframes = vec![false; encoded.samples.len()];
                for &index in &encoded.sync_samples {
                    if let Some(slot) = usize::try_from(index.saturating_sub(1))
                        .ok()
                        .and_then(|slot| keyframes.get_mut(slot))
                    {
                        *slot = true;
                    }
                }
                let codec_private = build_avcc(&encoded)?;
                (
                    encoded.samples,
                    keyframes,
                    "V_MPEG4/ISO/AVC",
                    Some(codec_private),
                    width,
                    height,
                )
            }
            MkvVideoCodec::Hevc => {
                let encoded = encode_hevc_for_mp4(frames, fps_numerator, fps_denominator, quality)?;
                let mut keyframes = vec![false; encoded.samples.len()];
                for &index in &encoded.sync_samples {
                    if let Some(slot) = usize::try_from(index.saturating_sub(1))
                        .ok()
                        .and_then(|slot| keyframes.get_mut(slot))
                    {
                        *slot = true;
                    }
                }
                let codec_private = build_hvcc(&encoded)?;
                (
                    encoded.samples,
                    keyframes,
                    "V_MPEGH/ISO/HEVC",
                    Some(codec_private),
                    width,
                    height,
                )
            }
            MkvVideoCodec::Av1 => {
                let encoded = encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
                let codec_private = encoded.sequence.av1c_record().to_vec();
                (
                    encoded.packets,
                    encoded.keyframes,
                    "V_AV1",
                    Some(codec_private),
                    encoded.width,
                    encoded.height,
                )
            }
            MkvVideoCodec::Vp9 => {
                let encoded = encode_vp9(frames, fps_numerator, fps_denominator, quality)?;
                (
                    encoded.packets,
                    encoded.keyframes,
                    "V_VP9",
                    None,
                    encoded.width,
                    encoded.height,
                )
            }
        };
    if packets.len() > MAX_MKV_FRAMES {
        return Err(CodecError::Unsupported(
            "Matroska has more than 100000 video packets".to_string(),
        ));
    }
    if packets.len() != frames.len() || keyframes.len() != packets.len() {
        return Err(CodecError::Encode(
            "Matroska video encoder packet/keyframe count mismatch".to_string(),
        ));
    }
    let encoded_audio = match audio {
        Some(config) => Some(encode_mkv_audio(config)?),
        None => None,
    };
    let frame_count = frames.len();
    let mut blocks: Vec<MuxBlock<'_>> = Vec::with_capacity(
        frame_count + encoded_audio.as_ref().map_or(0, |item| item.packets.len()),
    );
    let denominator_ms = u64::from(fps_denominator)
        .checked_mul(1000)
        .ok_or_else(|| CodecError::Unsupported("Matroska frame rate overflows".to_string()))?;
    for index in 0..frame_count {
        let packet = packets.get(index).ok_or_else(|| {
            CodecError::Encode("Matroska video packet count mismatch".to_string())
        })?;
        let keyframe = *keyframes.get(index).ok_or_else(|| {
            CodecError::Encode("Matroska video keyframe count mismatch".to_string())
        })?;
        let timestamp_ms = scale_round(index as u64, denominator_ms, u64::from(fps_numerator))?;
        blocks.push(MuxBlock {
            track_number: 1,
            timestamp_ms,
            keyframe,
            data: packet.as_slice(),
            discard_padding_ns: None,
            order: 0,
            sequence: index,
        });
    }
    if let Some(audio) = &encoded_audio {
        for (index, packet) in audio.packets.iter().enumerate() {
            blocks.push(MuxBlock {
                track_number: 2,
                timestamp_ms: packet.timestamp_ms,
                keyframe: true,
                data: packet.data.as_slice(),
                discard_padding_ns: packet.discard_padding_ns,
                order: 1,
                sequence: index,
            });
        }
    }
    blocks.sort_by_key(|block| (block.timestamp_ms, block.order, block.sequence));

    let mut clusters = Vec::new();
    let mut index = 0usize;
    while index < blocks.len() {
        let cluster_time = blocks[index].timestamp_ms;
        let mut payload = Vec::new();
        push_uint_element(&mut payload, TIMECODE, cluster_time)?;
        let mut next = index;
        while next < blocks.len() {
            let block = &blocks[next];
            if next > index {
                let span = block.timestamp_ms.saturating_sub(cluster_time);
                if span > MAX_CLUSTER_SPAN_MS {
                    break;
                }
                if block.track_number == 1
                    && block.keyframe
                    && block.timestamp_ms > cluster_time
                {
                    break;
                }
            }
            let relative = block.timestamp_ms.checked_sub(cluster_time).ok_or_else(|| {
                CodecError::Encode("Matroska block timestamp is out of order".to_string())
            })?;
            let relative = i16::try_from(relative).map_err(|_| {
                CodecError::Encode("Matroska block timestamp offset exceeds 16 bits".to_string())
            })?;
            append_block(&mut payload, block, relative)?;
            next += 1;
        }
        write_element(&mut clusters, CLUSTER, &payload)?;
        check_output_size(clusters.len())?;
        index = next;
    }

    let video_duration_ms = scale_round(
        frame_count as u64,
        denominator_ms,
        u64::from(fps_numerator),
    )?;
    let audio_duration_ms = encoded_audio.as_ref().map_or(0, |item| item.duration_ms);
    let duration_ms = video_duration_ms.max(audio_duration_ms);

    let header = build_ebml_header()?;
    let info = build_info(duration_ms)?;
    let tracks = build_tracks(
        track_width,
        track_height,
        fps_numerator,
        fps_denominator,
        codec_id,
        codec_private.as_deref(),
        encoded_audio.as_ref(),
    )?;
    let mut segment_body = Vec::with_capacity(info.len() + tracks.len() + clusters.len());
    segment_body.extend_from_slice(&info);
    segment_body.extend_from_slice(&tracks);
    segment_body.extend_from_slice(&clusters);
    check_output_size(
        header
            .len()
            .checked_add(segment_body.len())
            .and_then(|value| value.checked_add(16))
            .ok_or_else(|| CodecError::Unsupported("Matroska output size overflows".to_string()))?,
    )?;
    let mut out = Vec::with_capacity(header.len() + segment_body.len() + 16);
    out.extend_from_slice(&header);
    write_element(&mut out, SEGMENT, &segment_body)?;
    check_output_size(out.len())?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// EBML reading
// ---------------------------------------------------------------------------

struct ParseBudget {
    elements: usize,
}

impl ParseBudget {
    fn new() -> Self {
        Self { elements: 0 }
    }

    fn tick(&mut self) -> Result<(), CodecError> {
        self.elements = self
            .elements
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("Matroska element count overflows".to_string()))?;
        if self.elements > MAX_MKV_ELEMENTS {
            return Err(CodecError::Unsupported(
                "Matroska element count exceeds the native limit".to_string(),
            ));
        }
        Ok(())
    }
}

struct ElementHeader {
    id: u32,
    body_start: usize,
    end: Option<usize>,
}

fn read_byte(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    context: &str,
) -> Result<u8, CodecError> {
    if *pos >= limit {
        return Err(CodecError::Decode(format!("truncated Matroska {context}")));
    }
    let value = *bytes
        .get(*pos)
        .ok_or_else(|| CodecError::Decode(format!("truncated Matroska {context}")))?;
    *pos += 1;
    Ok(value)
}

fn read_vint_id(bytes: &[u8], pos: &mut usize, limit: usize) -> Result<u32, CodecError> {
    let first = read_byte(bytes, pos, limit, "element ID")?;
    if first == 0 {
        return Err(CodecError::Decode(
            "invalid zero byte in EBML element ID".to_string(),
        ));
    }
    let length = (first.leading_zeros() as usize) + 1;
    if length > 4 {
        return Err(CodecError::Decode(
            "EBML element ID exceeds 4 bytes".to_string(),
        ));
    }
    let mut value = u32::from(first);
    for _ in 1..length {
        let next = read_byte(bytes, pos, limit, "element ID")?;
        value = (value << 8) | u32::from(next);
    }
    Ok(value)
}

fn read_vint_size(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    max_length: usize,
) -> Result<Option<u64>, CodecError> {
    let first = read_byte(bytes, pos, limit, "element size")?;
    if first == 0 {
        return Err(CodecError::Decode(
            "invalid zero byte in EBML element size".to_string(),
        ));
    }
    let length = (first.leading_zeros() as usize) + 1;
    if length > 8 || length > max_length {
        return Err(CodecError::Decode(
            "EBML element size uses too many bytes".to_string(),
        ));
    }
    let marker = 1u8 << (8 - length);
    let mask = marker.wrapping_sub(1);
    let mut value = u64::from(first & mask);
    for _ in 1..length {
        let next = u64::from(read_byte(bytes, pos, limit, "element size")?);
        value = (value << 8) | next;
    }
    let unknown = (1u64 << (7 * length)) - 1;
    if value == unknown {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

fn read_element_header(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    max_size_length: usize,
) -> Result<ElementHeader, CodecError> {
    let id = read_vint_id(bytes, pos, limit)?;
    let size = read_vint_size(bytes, pos, limit, max_size_length)?;
    let body_start = *pos;
    let end = match size {
        Some(size) => {
            let size_usize = usize::try_from(size)
                .map_err(|_| CodecError::Decode("EBML element size overflows usize".to_string()))?;
            let end = body_start
                .checked_add(size_usize)
                .ok_or_else(|| CodecError::Decode("EBML element size overflows".to_string()))?;
            if end > limit {
                return Err(CodecError::Decode(
                    "EBML element extends beyond its parent or the file".to_string(),
                ));
            }
            Some(end)
        }
        None => None,
    };
    Ok(ElementHeader {
        id,
        body_start,
        end,
    })
}

fn slice_range<'a>(bytes: &'a [u8], start: usize, end: usize) -> Result<&'a [u8], CodecError> {
    if start > end {
        return Err(CodecError::Decode(
            "invalid Matroska slice range".to_string(),
        ));
    }
    bytes
        .get(start..end)
        .ok_or_else(|| CodecError::Decode("Matroska element extends beyond the file".to_string()))
}

fn parse_uint(payload: &[u8], context: &str) -> Result<u64, CodecError> {
    if payload.len() > 8 {
        return Err(CodecError::Decode(format!(
            "Matroska {context} unsigned integer is wider than 8 bytes"
        )));
    }
    let mut value = 0u64;
    for byte in payload {
        value = (value << 8) | u64::from(*byte);
    }
    Ok(value)
}

fn parse_signed(payload: &[u8], context: &str) -> Result<i64, CodecError> {
    if payload.len() > 8 {
        return Err(CodecError::Decode(format!(
            "Matroska {context} signed integer is wider than 8 bytes"
        )));
    }
    let mut raw = 0u64;
    for byte in payload {
        raw = (raw << 8) | u64::from(*byte);
    }
    let bits = payload.len() * 8;
    if bits < 64 && payload.first().is_some_and(|byte| byte & 0x80 != 0) {
        raw |= u64::MAX << bits;
    }
    Ok(raw as i64)
}

fn parse_float(payload: &[u8], context: &str) -> Result<f64, CodecError> {
    match payload.len() {
        0 => Ok(0.0),
        4 => {
            let bytes: [u8; 4] = payload
                .try_into()
                .map_err(|_| CodecError::Decode(format!("truncated Matroska {context} float")))?;
            Ok(f64::from(f32::from_be_bytes(bytes)))
        }
        8 => {
            let bytes: [u8; 8] = payload
                .try_into()
                .map_err(|_| CodecError::Decode(format!("truncated Matroska {context} float")))?;
            Ok(f64::from_be_bytes(bytes))
        }
        other => Err(CodecError::Decode(format!(
            "Matroska {context} float has invalid width {other}"
        ))),
    }
}

fn parse_string<'a>(payload: &'a [u8], context: &str) -> Result<&'a str, CodecError> {
    std::str::from_utf8(payload)
        .map_err(|_| CodecError::Decode(format!("invalid UTF-8 in Matroska {context}")))
}

#[derive(Clone, Copy)]
struct Crc32Element {
    start: usize,
    end: usize,
    stored: u32,
}

fn check_crc32_length(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() != CRC32_LENGTH {
        return Err(CodecError::Decode(format!(
            "Matroska CRC-32 element must be {CRC32_LENGTH} bytes, got {}",
            payload.len()
        )));
    }
    Ok(())
}

fn record_crc32(
    payload: &[u8],
    element_start: usize,
    element_end: usize,
    checks: &mut Vec<Crc32Element>,
) -> Result<(), CodecError> {
    check_crc32_length(payload)?;
    if !checks.is_empty() {
        return Err(CodecError::Decode(
            "Matroska parent element has multiple CRC-32 elements".to_string(),
        ));
    }
    let stored = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    checks.push(Crc32Element {
        start: element_start,
        end: element_end,
        stored,
    });
    Ok(())
}

struct Crc32Hasher {
    state: u32,
}

impl Crc32Hasher {
    fn new() -> Self {
        Self { state: 0xFFFF_FFFF }
    }

    fn update(&mut self, data: &[u8]) {
        for &byte in data {
            self.state ^= u32::from(byte);
            for _ in 0..8 {
                self.state = if self.state & 1 != 0 {
                    (self.state >> 1) ^ 0xEDB8_8320
                } else {
                    self.state >> 1
                };
            }
        }
    }

    fn finish(self) -> u32 {
        !self.state
    }
}

fn validate_parent_crc32(
    bytes: &[u8],
    parent_body_start: usize,
    parent_body_end: usize,
    checks: &[Crc32Element],
    context: &str,
) -> Result<(), CodecError> {
    let Some(check) = checks.first() else {
        return Ok(());
    };
    if check.start < parent_body_start || check.end > parent_body_end || check.start > check.end {
        return Err(CodecError::Decode(format!(
            "Matroska {context} CRC-32 element range is invalid"
        )));
    }
    let mut hasher = Crc32Hasher::new();
    hasher.update(slice_range(bytes, parent_body_start, check.start)?);
    hasher.update(slice_range(bytes, check.end, parent_body_end)?);
    if hasher.finish() != check.stored {
        return Err(CodecError::Decode(format!(
            "Matroska {context} CRC-32 mismatch"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EbmlDocType {
    Webm,
    Matroska,
}

fn parse_ebml_header(bytes: &[u8], budget: &mut ParseBudget) -> Result<(usize, EbmlDocType), CodecError> {
    if !bytes.starts_with(&EBML_MAGIC) {
        return Err(CodecError::Decode("not an EBML/Matroska stream".to_string()));
    }
    let mut pos = 0usize;
    let header = read_element_header(bytes, &mut pos, bytes.len(), 8)?;
    if header.id != EBML_HEADER {
        return Err(CodecError::Decode(
            "Matroska does not start with an EBML header".to_string(),
        ));
    }
    budget.tick()?;
    let end = header
        .end
        .ok_or_else(|| CodecError::Decode("Matroska EBML header has unknown size".to_string()))?;
    let mut body_pos = header.body_start;
    let mut doc_type: Option<EbmlDocType> = None;
    let mut crcs = Vec::new();
    while body_pos < end {
        let child_start = body_pos;
        let child = read_element_header(bytes, &mut body_pos, end, 8)?;
        budget.tick()?;
        let child_end = child.end.ok_or_else(|| {
            CodecError::Decode("Matroska EBML header child has unknown size".to_string())
        })?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            DOC_TYPE => {
                if doc_type.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska DocType".to_string(),
                    ));
                }
                let text = parse_string(payload, "DocType")?;
                if text.eq_ignore_ascii_case("matroska") {
                    doc_type = Some(EbmlDocType::Matroska);
                } else if text.eq_ignore_ascii_case("webm") {
                    doc_type = Some(EbmlDocType::Webm);
                } else {
                    return Err(CodecError::Unsupported(format!(
                        "EBML DocType '{text}' is not supported (expected matroska or webm)"
                    )));
                }
            }
            EBML_VERSION => {
                let version = parse_uint(payload, "EBMLVersion")?;
                if version > 1 {
                    return Err(CodecError::Unsupported(format!(
                        "EBML version {version} is not supported"
                    )));
                }
            }
            EBML_READ_VERSION => {
                let version = parse_uint(payload, "EBMLReadVersion")?;
                if version > 1 {
                    return Err(CodecError::Unsupported(format!(
                        "EBML read version {version} is not supported"
                    )));
                }
            }
            EBML_MAX_ID_LENGTH => {
                let length = parse_uint(payload, "EBMLMaxIDLength")?;
                if length == 0 || length > 4 {
                    return Err(CodecError::Unsupported(format!(
                        "EBML max ID length {length} is not supported"
                    )));
                }
            }
            EBML_MAX_SIZE_LENGTH => {
                let length = parse_uint(payload, "EBMLMaxSizeLength")?;
                if length == 0 || length > 8 {
                    return Err(CodecError::Unsupported(format!(
                        "EBML max size length {length} is not supported"
                    )));
                }
            }
            DOC_TYPE_READ_VERSION => {
                let version = parse_uint(payload, "DocTypeReadVersion")?;
                if version > 4 {
                    return Err(CodecError::Unsupported(format!(
                        "Matroska DocType read version {version} is not supported"
                    )));
                }
            }
            DOC_TYPE_VERSION => {
                let _ = parse_uint(payload, "DocTypeVersion")?;
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            _ => {}
        }
        body_pos = child_end;
    }
    validate_parent_crc32(bytes, header.body_start, end, &crcs, "EBML header")?;
    let doc_type = doc_type.ok_or_else(|| CodecError::Decode("EBML header has no DocType".to_string()))?;
    Ok((end, doc_type))
}

struct MkvInfo {
    timecode_scale: u64,
    duration_ticks: Option<f64>,
}

impl MkvInfo {
    fn new() -> Self {
        Self {
            timecode_scale: 1_000_000,
            duration_ticks: None,
        }
    }
}

fn parse_info(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
    info: &mut MkvInfo,
) -> Result<(), CodecError> {
    let mut pos = start;
    let mut crcs = Vec::new();
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Info child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            TIMECODE_SCALE => {
                let scale = parse_uint(payload, "TimecodeScale")?;
                if scale == 0 {
                    return Err(CodecError::Decode(
                        "Matroska TimecodeScale must be greater than zero".to_string(),
                    ));
                }
                info.timecode_scale = scale;
            }
            DURATION => {
                let duration = parse_float(payload, "Duration")?;
                if !duration.is_finite() || duration < 0.0 {
                    return Err(CodecError::Decode("invalid Matroska Duration".to_string()));
                }
                info.duration_ticks = Some(duration);
            }
            MUXING_APP | WRITING_APP => {
                let _ = parse_string(payload, "Info string")?;
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            _ => {}
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Info")?;
    Ok(())
}

fn parse_video_settings(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<(u32, u32), CodecError> {
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut crcs = Vec::new();
    let mut pos = start;
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Video child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            ALPHA_MODE => {
                let mode = parse_uint(payload, "AlphaMode")?;
                if mode != 0 {
                    return Err(CodecError::Unsupported(
                        "Matroska video AlphaMode is not supported".to_string(),
                    ));
                }
            }
            PIXEL_WIDTH => {
                if width.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska PixelWidth".to_string(),
                    ));
                }
                let value = parse_uint(payload, "PixelWidth")?;
                let value = u32::try_from(value)
                    .map_err(|_| CodecError::Decode("Matroska PixelWidth overflows".to_string()))?;
                if value == 0 {
                    return Err(CodecError::Decode(
                        "Matroska PixelWidth must be positive".to_string(),
                    ));
                }
                if value > MAX_MKV_DIMENSION {
                    return Err(CodecError::Unsupported(
                        "Matroska video dimensions exceed the 16384 pixel limit".to_string(),
                    ));
                }
                width = Some(value);
            }
            PIXEL_HEIGHT => {
                if height.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska PixelHeight".to_string(),
                    ));
                }
                let value = parse_uint(payload, "PixelHeight")?;
                let value = u32::try_from(value)
                    .map_err(|_| CodecError::Decode("Matroska PixelHeight overflows".to_string()))?;
                if value == 0 {
                    return Err(CodecError::Decode(
                        "Matroska PixelHeight must be positive".to_string(),
                    ));
                }
                if value > MAX_MKV_DIMENSION {
                    return Err(CodecError::Unsupported(
                        "Matroska video dimensions exceed the 16384 pixel limit".to_string(),
                    ));
                }
                height = Some(value);
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            _ => {}
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Video")?;
    let width = width.ok_or_else(|| CodecError::Decode("Matroska video track has no PixelWidth".to_string()))?;
    let height = height.ok_or_else(|| CodecError::Decode("Matroska video track has no PixelHeight".to_string()))?;
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_MKV_PIXELS {
        return Err(CodecError::Unsupported(
            "Matroska video dimensions exceed the 64 Mi pixel limit".to_string(),
        ));
    }
    Ok((width, height))
}

struct ParsedAudioSettings {
    channels: u16,
    sampling_frequency: f64,
    bit_depth: Option<u8>,
}

fn parse_audio_settings(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedAudioSettings, CodecError> {
    let mut channels: Option<u16> = None;
    let mut sampling_frequency: Option<f64> = None;
    let mut bit_depth: Option<u8> = None;
    let mut crcs = Vec::new();
    let mut pos = start;
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Audio child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            CHANNELS => {
                if channels.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska Channels".to_string(),
                    ));
                }
                let value = parse_uint(payload, "Channels")?;
                let value = u16::try_from(value)
                    .map_err(|_| CodecError::Decode("Matroska Channels overflows".to_string()))?;
                if value == 0 || value > 8 {
                    return Err(CodecError::Unsupported(format!(
                        "Matroska audio channel count {value} is not supported (only 1 to 8)"
                    )));
                }
                channels = Some(value);
            }
            SAMPLING_FREQUENCY => {
                if sampling_frequency.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska SamplingFrequency".to_string(),
                    ));
                }
                let value = parse_float(payload, "SamplingFrequency")?;
                if !value.is_finite() || value <= 0.0 {
                    return Err(CodecError::Decode(
                        "invalid Matroska SamplingFrequency".to_string(),
                    ));
                }
                sampling_frequency = Some(value);
            }
            BIT_DEPTH => {
                if bit_depth.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska BitDepth".to_string(),
                    ));
                }
                let value = parse_uint(payload, "BitDepth")?;
                let value = u8::try_from(value)
                    .map_err(|_| CodecError::Decode("Matroska BitDepth overflows".to_string()))?;
                if value == 0 || value > 32 {
                    return Err(CodecError::Unsupported(format!(
                        "Matroska audio BitDepth {value} is not supported"
                    )));
                }
                bit_depth = Some(value);
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            _ => {}
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Audio")?;
    let channels = channels
        .ok_or_else(|| CodecError::Decode("Matroska audio track has no Channels".to_string()))?;
    let sampling_frequency = sampling_frequency.ok_or_else(|| {
        CodecError::Decode("Matroska audio track has no SamplingFrequency".to_string())
    })?;
    Ok(ParsedAudioSettings {
        channels,
        sampling_frequency,
        bit_depth,
    })
}

fn parse_flac_metadata_blocks(blocks: &[u8]) -> Result<[u8; 34], CodecError> {
    if blocks.is_empty() {
        return Err(CodecError::Decode(
            "Matroska FLAC CodecPrivate is empty".to_string(),
        ));
    }
    let mut pos = 0usize;
    let mut streaminfo: Option<[u8; 34]> = None;
    let mut count = 0usize;
    loop {
        if count >= FLAC_METADATA_BLOCKS_LIMIT {
            return Err(CodecError::Unsupported(
                "Matroska FLAC CodecPrivate has too many metadata blocks".to_string(),
            ));
        }
        let header_end = pos.checked_add(4).ok_or_else(|| {
            CodecError::Decode("Matroska FLAC metadata offset overflows".to_string())
        })?;
        let header = blocks.get(pos..header_end).ok_or_else(|| {
            CodecError::Decode("truncated Matroska FLAC metadata block header".to_string())
        })?;
        let last = header[0] & 0x80 != 0;
        let block_type = header[0] & 0x7f;
        let block_length = read_u24_be(&header[1..4]).ok_or_else(|| {
            CodecError::Decode("truncated Matroska FLAC metadata block length".to_string())
        })? as usize;
        let payload_end = header_end.checked_add(block_length).ok_or_else(|| {
            CodecError::Decode("Matroska FLAC metadata block length overflows".to_string())
        })?;
        let payload = blocks.get(header_end..payload_end).ok_or_else(|| {
            CodecError::Decode("truncated Matroska FLAC metadata block payload".to_string())
        })?;
        if count == 0 {
            if block_type != 0 {
                return Err(CodecError::Decode(
                    "first Matroska FLAC metadata block must be STREAMINFO".to_string(),
                ));
            }
            if block_length != 34 {
                return Err(CodecError::Decode(format!(
                    "Matroska FLAC STREAMINFO block must be 34 bytes, got {block_length}"
                )));
            }
            let mut copy = [0u8; 34];
            copy.copy_from_slice(payload);
            streaminfo = Some(copy);
        } else if block_type == 0 {
            return Err(CodecError::Decode(
                "Matroska FLAC CodecPrivate contains multiple STREAMINFO blocks".to_string(),
            ));
        } else if block_type == 127 {
            return Err(CodecError::Decode(
                "Matroska FLAC metadata block type 127 is invalid".to_string(),
            ));
        }
        pos = payload_end;
        count += 1;
        if last {
            break;
        }
    }
    if pos != blocks.len() {
        return Err(CodecError::Decode(
            "Matroska FLAC CodecPrivate has trailing bytes".to_string(),
        ));
    }
    streaminfo.ok_or_else(|| {
        CodecError::Decode("Matroska FLAC CodecPrivate is missing STREAMINFO".to_string())
    })
}

fn parse_flac_codec_private(
    payload: &[u8],
) -> Result<([u8; 34], OggFlacStreamInfo), CodecError> {
    if payload.len() == 34 {
        let mut raw = [0u8; 34];
        raw.copy_from_slice(payload);
        let info = parse_streaminfo_payload(&raw)?;
        return Ok((raw, info));
    }
    let blocks = if let Some(rest) = payload.strip_prefix(b"fLaC") {
        rest
    } else if let Some(rest) = payload.strip_prefix(b"dfLa") {
        if rest.starts_with(&[0, 0, 0, 0]) {
            &rest[4..]
        } else {
            rest
        }
    } else if payload.starts_with(&[0, 0, 0, 0]) {
        &payload[4..]
    } else {
        payload
    };
    let raw = parse_flac_metadata_blocks(blocks)?;
    let info = parse_streaminfo_payload(&raw)?;
    Ok((raw, info))
}

enum MkvVideoCodecParsed {
    Vp9,
    Av1 { config: Av1CConfig },
    H264 { config: AvcConfig },
    Hevc {
        config: HevcMp4Config,
        nals: Vec<(u8, Vec<u8>)>,
    },
}

impl MkvVideoCodecParsed {
    const fn label(&self) -> &'static str {
        match self {
            Self::Vp9 => "vp9",
            Self::Av1 { .. } => "av1",
            Self::H264 { .. } => "h264",
            Self::Hevc { .. } => "hevc",
        }
    }
}

enum ParsedAudioCodec {
    Opus { opus_head: Vec<u8> },
    Aac { audio_specific_config: Vec<u8> },
    Flac {
        streaminfo_payload: [u8; 34],
        streaminfo: OggFlacStreamInfo,
    },
}

struct VideoTrackConfig {
    number: u64,
    width: u32,
    height: u32,
    default_duration_ns: Option<u64>,
    codec: MkvVideoCodecParsed,
}

struct AudioTrackConfig {
    number: u64,
    codec: ParsedAudioCodec,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: Option<u8>,
    codec_label: &'static str,
    profile: Option<&'static str>,
}

struct ParsedTracks {
    video: Option<VideoTrackConfig>,
    audio: Option<AudioTrackConfig>,
}

enum ParsedTrack {
    Video(VideoTrackConfig),
    Audio(AudioTrackConfig),
}

fn validate_mkv_av1c(
    config: &Av1CConfig,
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    if config.high_bitdepth || config.twelve_bit {
        let bit_depth = if config.twelve_bit { 12 } else { 10 };
        return Err(CodecError::Unsupported(format!(
            "Matroska AV1 {bit_depth}-bit video is not supported (only 8-bit)"
        )));
    }
    if config.profile != 0 {
        return Err(CodecError::Unsupported(format!(
            "Matroska AV1 profile {} is not supported (only Main profile 0 8-bit 4:2:0)",
            config.profile
        )));
    }
    if config.monochrome {
        return Err(CodecError::Unsupported(
            "monochrome AV1 video in Matroska is not supported".to_string(),
        ));
    }
    if !config.subsampling_x || !config.subsampling_y {
        return Err(CodecError::Unsupported(
            "Matroska AV1 chroma subsampling other than 4:2:0 is not supported".to_string(),
        ));
    }
    if config.chroma_sample_position > 2 {
        return Err(CodecError::Decode(
            "Matroska av1C chroma_sample_position is reserved".to_string(),
        ));
    }
    if (24..=30).contains(&config.level_idx_0) {
        return Err(CodecError::Decode(format!(
            "Matroska av1C seq_level_idx_0 {} is reserved",
            config.level_idx_0
        )));
    }
    if config.tier_0 != 0 && config.level_idx_0 <= 7 {
        return Err(CodecError::Decode(
            "Matroska av1C seq_tier_0 must be zero for levels below 4.0".to_string(),
        ));
    }
    if let Some(sequence_payload) = validate_config_obus(&config.config_obus)? {
        let sequence = parse_sequence_header(sequence_payload).ok_or_else(|| {
            CodecError::Decode(
                "Matroska av1C configOBUs contain an invalid AV1 sequence header".to_string(),
            )
        })?;
        if sequence.profile != config.profile
            || sequence.level_idx_0 != config.level_idx_0
            || sequence.tier_0 != config.tier_0
            || sequence.high_bitdepth != config.high_bitdepth
            || sequence.twelve_bit != config.twelve_bit
            || sequence.monochrome != config.monochrome
            || sequence.subsampling_x != config.subsampling_x
            || sequence.subsampling_y != config.subsampling_y
            || sequence.chroma_sample_position != config.chroma_sample_position
        {
            return Err(CodecError::Decode(
                "Matroska av1C configOBUs sequence header disagrees with av1C fields"
                    .to_string(),
            ));
        }
        if sequence.width > MAX_MKV_DIMENSION || sequence.height > MAX_MKV_DIMENSION {
            return Err(CodecError::Unsupported(
                "Matroska AV1 sequence dimensions exceed the 16384 pixel limit".to_string(),
            ));
        }
        if sequence.width < width || sequence.height < height {
            return Err(CodecError::Decode(
                "Matroska AV1 sequence dimensions are smaller than the track dimensions"
                    .to_string(),
            ));
        }
    }
    Ok(())
}

fn parse_track_entry(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedTrack, CodecError> {
    let mut track_number: Option<u64> = None;
    let mut track_type: Option<u64> = None;
    let mut codec_id: Option<String> = None;
    let mut codec_private: Option<Vec<u8>> = None;
    let mut codec_delay: Option<u64> = None;
    let mut default_duration_ns: Option<u64> = None;
    let mut video_settings: Option<(u32, u32)> = None;
    let mut audio_settings: Option<ParsedAudioSettings> = None;
    let mut crcs = Vec::new();
    let mut pos = start;
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child.end.ok_or_else(|| {
            CodecError::Decode("Matroska TrackEntry child has unknown size".to_string())
        })?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            TRACK_NUMBER => {
                if track_number.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska TrackNumber".to_string(),
                    ));
                }
                track_number = Some(parse_uint(payload, "TrackNumber")?);
            }
            TRACK_TYPE => {
                if track_type.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska TrackType".to_string(),
                    ));
                }
                track_type = Some(parse_uint(payload, "TrackType")?);
            }
            CODEC_ID => {
                if codec_id.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska CodecID".to_string(),
                    ));
                }
                codec_id = Some(parse_string(payload, "CodecID")?.to_string());
            }
            CODEC_PRIVATE => {
                if payload.len() > MAX_CODEC_PRIVATE_BYTES {
                    return Err(CodecError::Decode(
                        "Matroska CodecPrivate is too large".to_string(),
                    ));
                }
                if codec_private.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska CodecPrivate".to_string(),
                    ));
                }
                codec_private = Some(payload.to_vec());
            }
            CODEC_DELAY => {
                if codec_delay.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska CodecDelay".to_string(),
                    ));
                }
                codec_delay = Some(parse_uint(payload, "CodecDelay")?);
            }
            SEEK_PRE_ROLL => {
                let _ = parse_uint(payload, "SeekPreRoll")?;
            }
            DEFAULT_DURATION => {
                if default_duration_ns.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska DefaultDuration".to_string(),
                    ));
                }
                let value = parse_uint(payload, "DefaultDuration")?;
                if value == 0 {
                    return Err(CodecError::Decode(
                        "Matroska DefaultDuration must be greater than zero".to_string(),
                    ));
                }
                default_duration_ns = Some(value);
            }
            FLAG_LACING => {
                let value = parse_uint(payload, "FlagLacing")?;
                if value > 1 {
                    return Err(CodecError::Decode(
                        "invalid Matroska FlagLacing value".to_string(),
                    ));
                }
            }
            CONTENT_ENCODINGS => {
                return Err(CodecError::Unsupported(
                    "Matroska ContentEncodings (compression/encryption) are not supported"
                        .to_string(),
                ));
            }
            VIDEO => {
                if video_settings.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska Video settings".to_string(),
                    ));
                }
                video_settings = Some(parse_video_settings(
                    bytes,
                    child.body_start,
                    child_end,
                    budget,
                )?);
            }
            AUDIO => {
                if audio_settings.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate Matroska Audio settings".to_string(),
                    ));
                }
                audio_settings = Some(parse_audio_settings(
                    bytes,
                    child.body_start,
                    child_end,
                    budget,
                )?);
            }
            TRACK_UID => {
                let _ = parse_uint(payload, "TrackUID")?;
            }
            TRACK_OPERATION | TRACK_TRANSLATE => {
                return Err(CodecError::Unsupported(format!(
                    "Matroska TrackEntry element 0x{:X} is not supported",
                    child.id
                )));
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            _ => {}
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "TrackEntry")?;
    let track_number = track_number
        .ok_or_else(|| CodecError::Decode("Matroska track has no TrackNumber".to_string()))?;
    if track_number == 0 {
        return Err(CodecError::Decode(
            "Matroska TrackNumber must be positive".to_string(),
        ));
    }
    let track_type = track_type
        .ok_or_else(|| CodecError::Decode("Matroska track has no TrackType".to_string()))?;
    if track_type != TRACK_TYPE_VIDEO && track_type != TRACK_TYPE_AUDIO {
        return Err(CodecError::Unsupported(format!(
            "Matroska track type {track_type} is not supported (only video and audio)"
        )));
    }
    let codec_id = codec_id
        .ok_or_else(|| CodecError::Decode("Matroska track has no CodecID".to_string()))?;
    match codec_id.as_str() {
        "V_VP9" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "Matroska V_VP9 track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings.ok_or_else(|| {
                CodecError::Decode("Matroska VP9 track has no Video settings".to_string())
            })?;
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: MkvVideoCodecParsed::Vp9,
            }))
        }
        "V_AV1" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "Matroska V_AV1 track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings.ok_or_else(|| {
                CodecError::Decode("Matroska AV1 track has no Video settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska AV1 track has no CodecPrivate av1C configuration record"
                        .to_string(),
                )
            })?;
            let config = Av1CConfig::parse(&codec_private)?;
            validate_mkv_av1c(&config, width, height)?;
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: MkvVideoCodecParsed::Av1 { config },
            }))
        }
        "V_MPEG4/ISO/AVC" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "Matroska V_MPEG4/ISO/AVC track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings.ok_or_else(|| {
                CodecError::Decode("Matroska H.264 track has no Video settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska H.264 track has no CodecPrivate avcC configuration record"
                        .to_string(),
                )
            })?;
            let config = parse_avc_config_strict(&codec_private)?;
            for pps in &config.pps {
                if pps.len() < 2 || pps[0] & 0x1f != 8 {
                    return Err(CodecError::Decode(
                        "Matroska H.264 avcC contains an invalid PPS NAL unit".to_string(),
                    ));
                }
            }
            let mut first_dims: Option<(u32, u32)> = None;
            for sps in &config.sps {
                let dims = validate_h264_sps_nal(sps)?;
                if first_dims.is_none() {
                    first_dims = Some(dims);
                }
            }
            let (sps_width, sps_height) = first_dims.ok_or_else(|| {
                CodecError::Decode("Matroska H.264 avcC has no SPS".to_string())
            })?;
            if width > sps_width || height > sps_height {
                return Err(CodecError::Decode(
                    "Matroska H.264 track dimensions exceed the SPS dimensions".to_string(),
                ));
            }
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: MkvVideoCodecParsed::H264 { config },
            }))
        }
        "V_MPEGH/ISO/HEVC" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "Matroska V_MPEGH/ISO/HEVC track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings.ok_or_else(|| {
                CodecError::Decode("Matroska HEVC track has no Video settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska HEVC track has no CodecPrivate hvcC configuration record"
                        .to_string(),
                )
            })?;
            let parsed = parse_hvcc_payload(&codec_private, true)?;
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: MkvVideoCodecParsed::Hevc {
                    config: parsed.config,
                    nals: parsed.nals,
                },
            }))
        }
        "A_OPUS" => {
            if track_type != TRACK_TYPE_AUDIO {
                return Err(CodecError::Decode(
                    "Matroska A_OPUS track is not an audio track".to_string(),
                ));
            }
            let audio = audio_settings.ok_or_else(|| {
                CodecError::Decode("Matroska Opus track has no Audio settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode("Matroska Opus track has no CodecPrivate".to_string())
            })?;
            let head = parse_opus_head(&codec_private)?;
            if head.channels != audio.channels {
                return Err(CodecError::Decode(
                    "Matroska Opus channel count disagrees with OpusHead".to_string(),
                ));
            }
            let rounded_rate = audio.sampling_frequency.round();
            if !(rounded_rate >= 1.0 && rounded_rate <= f64::from(u32::MAX))
                || rounded_rate as u32 != OPUS_SAMPLE_RATE
            {
                return Err(CodecError::Unsupported(
                    "Matroska Opus SamplingFrequency must be 48000 Hz".to_string(),
                ));
            }
            if let Some(delay_ns) = codec_delay {
                if delay_ns != 0 {
                    let delay_samples = scale_round(
                        delay_ns,
                        u64::from(OPUS_SAMPLE_RATE),
                        1_000_000_000,
                    )?;
                    if delay_samples != u64::from(head.pre_skip) {
                        return Err(CodecError::Unsupported(
                            "Matroska Opus CodecDelay does not match OpusHead pre-skip"
                                .to_string(),
                        ));
                    }
                }
            }
            Ok(ParsedTrack::Audio(AudioTrackConfig {
                number: track_number,
                codec: ParsedAudioCodec::Opus {
                    opus_head: codec_private,
                },
                channels: head.channels,
                sample_rate: OPUS_SAMPLE_RATE,
                bits_per_sample: None,
                codec_label: "opus",
                profile: None,
            }))
        }
        "A_AAC" | "A_AAC/MPEG4/LC" | "A_AAC/MPEG4/LC/SBR" => {
            if track_type != TRACK_TYPE_AUDIO {
                return Err(CodecError::Decode(
                    "Matroska A_AAC track is not an audio track".to_string(),
                ));
            }
            let audio = audio_settings.ok_or_else(|| {
                CodecError::Decode("Matroska AAC track has no Audio settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska AAC track has no CodecPrivate AudioSpecificConfig".to_string(),
                )
            })?;
            let config: AacConfigInfo = parse_aac_config(&codec_private)?;
            if config.ps_present {
                return Err(CodecError::Unsupported(
                    "HE-AAC v2/PS audio in Matroska is not supported".to_string(),
                ));
            }
            if config.core_aot != 2 {
                return Err(CodecError::Unsupported(format!(
                    "Matroska AAC audioObjectType {} is not supported (only AAC-LC core)",
                    config.core_aot
                )));
            }
            if config.channel_configuration == 0 || config.channel_configuration > 6 {
                return Err(CodecError::Unsupported(format!(
                    "Matroska AAC channel_configuration {} is not supported",
                    config.channel_configuration
                )));
            }
            let channels = u16::from(config.channel_configuration);
            if config.sbr_present && channels > 2 {
                return Err(CodecError::Unsupported(
                    "Matroska HE-AAC v1 audio supports only mono or stereo".to_string(),
                ));
            }
            if audio.channels != channels {
                return Err(CodecError::Decode(
                    "Matroska AAC Channels disagrees with AudioSpecificConfig".to_string(),
                ));
            }
            let expected_rate = config.output_sample_rate;
            if expected_rate == 0 {
                return Err(CodecError::Decode(
                    "Matroska AAC AudioSpecificConfig has a zero output sample rate"
                        .to_string(),
                ));
            }
            let rounded = audio.sampling_frequency.round();
            if !(rounded >= 1.0 && rounded <= f64::from(u32::MAX))
                || rounded as u32 != expected_rate
            {
                return Err(CodecError::Decode(
                    "Matroska AAC SamplingFrequency disagrees with AudioSpecificConfig"
                        .to_string(),
                ));
            }
            let (codec_label, profile) = if config.sbr_present {
                ("heaac", Some("heaac_v1"))
            } else {
                ("aac", Some("aac_lc"))
            };
            Ok(ParsedTrack::Audio(AudioTrackConfig {
                number: track_number,
                codec: ParsedAudioCodec::Aac {
                    audio_specific_config: codec_private,
                },
                channels,
                sample_rate: expected_rate,
                bits_per_sample: None,
                codec_label,
                profile,
            }))
        }
        "A_FLAC" => {
            if track_type != TRACK_TYPE_AUDIO {
                return Err(CodecError::Decode(
                    "Matroska A_FLAC track is not an audio track".to_string(),
                ));
            }
            let audio = audio_settings.ok_or_else(|| {
                CodecError::Decode("Matroska FLAC track has no Audio settings".to_string())
            })?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska FLAC track has no CodecPrivate STREAMINFO".to_string(),
                )
            })?;
            let (streaminfo_payload, streaminfo) = parse_flac_codec_private(&codec_private)?;
            if audio.channels != streaminfo.channels {
                return Err(CodecError::Decode(
                    "Matroska FLAC Channels disagrees with STREAMINFO".to_string(),
                ));
            }
            let rounded = audio.sampling_frequency.round();
            if !(rounded >= 1.0 && rounded <= f64::from(u32::MAX))
                || rounded as u32 != streaminfo.sample_rate
            {
                return Err(CodecError::Decode(
                    "Matroska FLAC SamplingFrequency disagrees with STREAMINFO".to_string(),
                ));
            }
            if let Some(bit_depth) = audio.bit_depth {
                if u32::from(bit_depth) != u32::from(streaminfo.bits_per_sample) {
                    return Err(CodecError::Decode(
                        "Matroska FLAC BitDepth disagrees with STREAMINFO".to_string(),
                    ));
                }
            }
            Ok(ParsedTrack::Audio(AudioTrackConfig {
                number: track_number,
                codec: ParsedAudioCodec::Flac {
                    streaminfo_payload,
                    streaminfo: streaminfo.clone(),
                },
                channels: streaminfo.channels,
                sample_rate: streaminfo.sample_rate,
                bits_per_sample: Some(streaminfo.bits_per_sample),
                codec_label: "flac",
                profile: None,
            }))
        }
        other => Err(CodecError::Unsupported(format!(
            "Matroska codec '{other}' is not supported"
        ))),
    }
}

fn parse_tracks(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedTracks, CodecError> {
    let mut parsed = ParsedTracks {
        video: None,
        audio: None,
    };
    let mut track_numbers: Vec<u64> = Vec::new();
    let mut crcs = Vec::new();
    let mut pos = start;
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Tracks child has unknown size".to_string()))?;
        if child.id == TRACK_ENTRY {
            let track = parse_track_entry(bytes, child.body_start, child_end, budget)?;
            let number = match &track {
                ParsedTrack::Video(video) => video.number,
                ParsedTrack::Audio(audio) => audio.number,
            };
            if track_numbers.contains(&number) {
                return Err(CodecError::Decode(
                    "duplicate Matroska track number".to_string(),
                ));
            }
            track_numbers.push(number);
            match track {
                ParsedTrack::Video(video) => {
                    if parsed.video.is_some() {
                        return Err(CodecError::Unsupported(
                            "multiple Matroska video tracks are not supported".to_string(),
                        ));
                    }
                    parsed.video = Some(video);
                }
                ParsedTrack::Audio(audio) => {
                    if parsed.audio.is_some() {
                        return Err(CodecError::Unsupported(
                            "multiple Matroska audio tracks are not supported".to_string(),
                        ));
                    }
                    parsed.audio = Some(audio);
                }
            }
        } else if child.id == CRC32 {
            let payload = slice_range(bytes, child.body_start, child_end)?;
            record_crc32(payload, child_start, child_end, &mut crcs)?;
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Tracks")?;
    Ok(parsed)
}

struct DemuxedVideoPacket {
    timestamp: u64,
    data: Vec<u8>,
}

struct DemuxedAudioPacket {
    data: Vec<u8>,
    discard_padding_ns: Option<i64>,
}

struct PacketSink {
    video_packets: Vec<DemuxedVideoPacket>,
    audio_packets: Vec<DemuxedAudioPacket>,
    stored_bytes: u64,
}

impl PacketSink {
    fn new() -> Self {
        Self {
            video_packets: Vec::new(),
            audio_packets: Vec::new(),
            stored_bytes: 0,
        }
    }

    fn account_bytes(&mut self, bytes: usize) -> Result<(), CodecError> {
        self.stored_bytes = self
            .stored_bytes
            .checked_add(bytes as u64)
            .ok_or_else(|| CodecError::Unsupported("Matroska packet data size overflows".to_string()))?;
        if self.stored_bytes > MAX_MKV_BYTES as u64 {
            return Err(CodecError::Unsupported(
                "Matroska packet data exceeds the native size budget".to_string(),
            ));
        }
        Ok(())
    }
}

fn parse_block_payload(
    payload: &[u8],
    cluster_timecode: u64,
    discard_padding_ns: Option<i64>,
    tracks: &ParsedTracks,
    sink: &mut PacketSink,
) -> Result<(), CodecError> {
    let mut pos = 0usize;
    let limit = payload.len();
    let track_number = read_vint_size(payload, &mut pos, limit, 8)?
        .ok_or_else(|| CodecError::Decode("Matroska block has an unknown track number".to_string()))?;
    if track_number == 0 {
        return Err(CodecError::Decode(
            "Matroska block has track number zero".to_string(),
        ));
    }
    let header_end = pos
        .checked_add(3)
        .ok_or_else(|| CodecError::Decode("Matroska block header overflows".to_string()))?;
    let header = payload
        .get(pos..header_end)
        .ok_or_else(|| CodecError::Decode("truncated Matroska block header".to_string()))?;
    let relative = i16::from_be_bytes([header[0], header[1]]);
    let flags = header[2];
    pos = header_end;
    if flags & 0x70 != 0 {
        return Err(CodecError::Decode(
            "Matroska block flags reserved bits are set".to_string(),
        ));
    }
    if flags & 0x08 != 0 {
        return Err(CodecError::Unsupported(
            "Matroska blocks with invisible (non-presented) frames are not supported".to_string(),
        ));
    }
    if flags & 0x01 != 0 {
        return Err(CodecError::Unsupported(
            "Matroska discardable blocks are not supported".to_string(),
        ));
    }
    let lacing = (flags >> 1) & 0x03;
    if lacing != 0 {
        return Err(CodecError::Unsupported(
            "Matroska laced blocks are not supported".to_string(),
        ));
    }
    let data = payload
        .get(pos..limit)
        .ok_or_else(|| CodecError::Decode("truncated Matroska block payload".to_string()))?;
    if data.is_empty() {
        return Err(CodecError::Decode(
            "Matroska block has an empty payload".to_string(),
        ));
    }
    let timestamp = i128::from(cluster_timecode) + i128::from(relative);
    if timestamp < 0 || timestamp > i128::from(i64::MAX) {
        return Err(CodecError::Decode(
            "Matroska block timestamp is out of range".to_string(),
        ));
    }
    let timestamp = timestamp as u64;
    if let Some(video) = &tracks.video {
        if video.number == track_number {
            if let Some(padding) = discard_padding_ns {
                if padding != 0 {
                    return Err(CodecError::Unsupported(
                        "Matroska video DiscardPadding is not supported".to_string(),
                    ));
                }
            }
            if sink.video_packets.len() >= MAX_MKV_FRAMES {
                return Err(CodecError::Unsupported(
                    "Matroska has more than 100000 video packets".to_string(),
                ));
            }
            sink.account_bytes(data.len())?;
            sink.video_packets.push(DemuxedVideoPacket {
                timestamp,
                data: data.to_vec(),
            });
            return Ok(());
        }
    }
    if let Some(audio) = &tracks.audio {
        if audio.number == track_number {
            if let Some(padding) = discard_padding_ns {
                if padding < 0 {
                    return Err(CodecError::Unsupported(
                        "negative Matroska DiscardPadding is not supported".to_string(),
                    ));
                }
            }
            if sink.audio_packets.len() >= MAX_MKV_AUDIO_PACKETS {
                return Err(CodecError::Unsupported(
                    "Matroska has too many audio packets".to_string(),
                ));
            }
            sink.account_bytes(data.len())?;
            sink.audio_packets.push(DemuxedAudioPacket {
                data: data.to_vec(),
                discard_padding_ns,
            });
            return Ok(());
        }
    }
    Err(CodecError::Decode(format!(
        "Matroska block references unknown track {track_number}"
    )))
}

fn parse_block_group(
    bytes: &[u8],
    start: usize,
    end: usize,
    cluster_timecode: u64,
    tracks: &ParsedTracks,
    sink: &mut PacketSink,
    budget: &mut ParseBudget,
) -> Result<(), CodecError> {
    let mut block_range: Option<(usize, usize)> = None;
    let mut discard_padding: Option<i64> = None;
    let mut block_duration: Option<u64> = None;
    let mut crcs = Vec::new();
    let mut pos = start;
    while pos < end {
        let child_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child.end.ok_or_else(|| {
            CodecError::Decode("Matroska BlockGroup child has unknown size".to_string())
        })?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            BLOCK => {
                if block_range.is_some() {
                    return Err(CodecError::Decode(
                        "Matroska BlockGroup has multiple Block elements".to_string(),
                    ));
                }
                block_range = Some((child.body_start, child_end));
            }
            DISCARD_PADDING => {
                if discard_padding.is_some() {
                    return Err(CodecError::Decode(
                        "Matroska BlockGroup has multiple DiscardPadding elements".to_string(),
                    ));
                }
                discard_padding = Some(parse_signed(payload, "DiscardPadding")?);
            }
            BLOCK_DURATION => {
                if block_duration.is_some() {
                    return Err(CodecError::Decode(
                        "Matroska BlockGroup has multiple BlockDuration elements".to_string(),
                    ));
                }
                block_duration = Some(parse_uint(payload, "BlockDuration")?);
            }
            REFERENCE_BLOCK => {
                let _ = parse_signed(payload, "ReferenceBlock")?;
            }
            REFERENCE_PRIORITY => {
                let _ = parse_uint(payload, "ReferencePriority")?;
            }
            CRC32 => record_crc32(payload, child_start, child_end, &mut crcs)?,
            BLOCK_ADDITIONS | CODEC_STATE | SLICES | BLOCK_VIRTUAL | REFERENCE_FRAME => {
                return Err(CodecError::Unsupported(format!(
                    "Matroska BlockGroup element 0x{:X} is not supported",
                    child.id
                )));
            }
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "Matroska BlockGroup child element 0x{:X} is not supported",
                    child.id
                )));
            }
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "BlockGroup")?;
    let _ = block_duration;
    let (block_start, block_end) = block_range
        .ok_or_else(|| CodecError::Decode("Matroska BlockGroup has no Block element".to_string()))?;
    let block_payload = slice_range(bytes, block_start, block_end)?;
    parse_block_payload(
        block_payload,
        cluster_timecode,
        discard_padding,
        tracks,
        sink,
    )
}

fn is_known_cluster_child(id: u32) -> bool {
    matches!(
        id,
        TIMECODE
            | SIMPLE_BLOCK
            | BLOCK_GROUP
            | ENCRYPTED_BLOCK
            | POSITION
            | PREV_SIZE
            | SILENT_TRACKS
            | VOID
            | CRC32
    )
}

fn parse_cluster_child(
    bytes: &[u8],
    id: u32,
    body_start: usize,
    body_end: usize,
    cluster_timecode: &mut Option<u64>,
    tracks: &ParsedTracks,
    sink: &mut PacketSink,
    budget: &mut ParseBudget,
) -> Result<(), CodecError> {
    if id == ENCRYPTED_BLOCK {
        return Err(CodecError::Unsupported(
            "encrypted Matroska blocks are not supported".to_string(),
        ));
    }
    let payload = slice_range(bytes, body_start, body_end)?;
    match id {
        TIMECODE => {
            if cluster_timecode.is_some() {
                return Err(CodecError::Decode(
                    "duplicate Matroska Cluster Timecode".to_string(),
                ));
            }
            *cluster_timecode = Some(parse_uint(payload, "Cluster Timecode")?);
        }
        SIMPLE_BLOCK => {
            let timecode = cluster_timecode.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska SimpleBlock appears before Cluster Timecode".to_string(),
                )
            })?;
            parse_block_payload(payload, timecode, None, tracks, sink)?;
        }
        BLOCK_GROUP => {
            let timecode = cluster_timecode.ok_or_else(|| {
                CodecError::Decode(
                    "Matroska BlockGroup appears before Cluster Timecode".to_string(),
                )
            })?;
            parse_block_group(
                bytes,
                body_start,
                body_end,
                timecode,
                tracks,
                sink,
                budget,
            )?;
        }
        POSITION | PREV_SIZE | VOID => {}
        SILENT_TRACKS => {
            return Err(CodecError::Unsupported(
                "Matroska SilentTracks are not supported".to_string(),
            ));
        }
        _ => {}
    }
    Ok(())
}

fn parse_known_cluster(
    bytes: &[u8],
    start: usize,
    end: usize,
    tracks: &ParsedTracks,
    sink: &mut PacketSink,
    budget: &mut ParseBudget,
) -> Result<(), CodecError> {
    let mut pos = start;
    let mut timecode: Option<u64> = None;
    let mut crcs = Vec::new();
    while pos < end {
        let header_start = pos;
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Cluster child has unknown size".to_string()))?;
        if child.id == CRC32 {
            let payload = slice_range(bytes, child.body_start, child_end)?;
            record_crc32(payload, header_start, child_end, &mut crcs)?;
        } else {
            parse_cluster_child(
                bytes,
                child.id,
                child.body_start,
                child_end,
                &mut timecode,
                tracks,
                sink,
                budget,
            )?;
        }
        pos = child_end;
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Cluster")?;
    if timecode.is_none() {
        return Err(CodecError::Decode(
            "Matroska Cluster has no Timecode".to_string(),
        ));
    }
    Ok(())
}

fn parse_unknown_cluster(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    tracks: &ParsedTracks,
    sink: &mut PacketSink,
    budget: &mut ParseBudget,
) -> Result<(), CodecError> {
    let cluster_start = *pos;
    let mut timecode: Option<u64> = None;
    let mut crcs = Vec::new();
    loop {
        if *pos >= limit {
            break;
        }
        let header_start = *pos;
        let child = read_element_header(bytes, pos, limit, 8)?;
        if !is_known_cluster_child(child.id) {
            *pos = header_start;
            break;
        }
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("Matroska Cluster child has unknown size".to_string()))?;
        if child.id == CRC32 {
            let payload = slice_range(bytes, child.body_start, child_end)?;
            record_crc32(payload, header_start, child_end, &mut crcs)?;
        } else {
            parse_cluster_child(
                bytes,
                child.id,
                child.body_start,
                child_end,
                &mut timecode,
                tracks,
                sink,
                budget,
            )?;
        }
        *pos = child_end;
    }
    validate_parent_crc32(bytes, cluster_start, *pos, &crcs, "Cluster")?;
    if timecode.is_none() {
        return Err(CodecError::Decode(
            "Matroska Cluster has no Timecode".to_string(),
        ));
    }
    Ok(())
}

struct ParsedMkvAudio {
    codec: ParsedAudioCodec,
    packets: Vec<DemuxedAudioPacket>,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: Option<u8>,
    codec_label: &'static str,
    profile: Option<&'static str>,
}

struct ParsedMkv {
    width: u32,
    height: u32,
    video_codec: MkvVideoCodecParsed,
    video_packets: Vec<DemuxedVideoPacket>,
    audio: Option<ParsedMkvAudio>,
    timecode_scale: u64,
    duration_ticks: Option<f64>,
    video_default_duration_ns: Option<u64>,
}

fn parse_segment(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedMkv, CodecError> {
    let mut pos = start;
    let mut tracks: Option<ParsedTracks> = None;
    let mut sink = PacketSink::new();
    let mut info = MkvInfo::new();
    let mut info_seen = false;
    let mut crcs = Vec::new();
    while pos < end {
        let element_start = pos;
        let element = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        match element.id {
            INFO => {
                if info_seen {
                    return Err(CodecError::Decode(
                        "Matroska has multiple Info elements".to_string(),
                    ));
                }
                info_seen = true;
                let element_end = element
                    .end
                    .ok_or_else(|| CodecError::Decode("Matroska Info has unknown size".to_string()))?;
                parse_info(bytes, element.body_start, element_end, budget, &mut info)?;
                pos = element_end;
            }
            TRACKS => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode("Matroska Tracks has unknown size".to_string())
                })?;
                if tracks.is_some() {
                    return Err(CodecError::Decode(
                        "Matroska has multiple Tracks elements".to_string(),
                    ));
                }
                tracks = Some(parse_tracks(bytes, element.body_start, element_end, budget)?);
                pos = element_end;
            }
            CLUSTER => {
                let parsed_tracks = tracks.as_ref().ok_or_else(|| {
                    CodecError::Decode("Matroska Cluster appears before Tracks".to_string())
                })?;
                match element.end {
                    Some(element_end) => {
                        parse_known_cluster(
                            bytes,
                            element.body_start,
                            element_end,
                            parsed_tracks,
                            &mut sink,
                            budget,
                        )?;
                        pos = element_end;
                    }
                    None => {
                        let mut cluster_pos = element.body_start;
                        parse_unknown_cluster(
                            bytes,
                            &mut cluster_pos,
                            end,
                            parsed_tracks,
                            &mut sink,
                            budget,
                        )?;
                        pos = cluster_pos;
                    }
                }
            }
            SEEK_HEAD | CUES | TAGS | CHAPTERS | ATTACHMENTS | VOID => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "Matroska element 0x{:X} has unknown size",
                        element.id
                    ))
                })?;
                pos = element_end;
            }
            CRC32 => {
                let element_end = element
                    .end
                    .ok_or_else(|| CodecError::Decode("Matroska CRC-32 has unknown size".to_string()))?;
                let payload = slice_range(bytes, element.body_start, element_end)?;
                record_crc32(payload, element_start, element_end, &mut crcs)?;
                pos = element_end;
            }
            _ => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "unknown-size Matroska element 0x{:X} is not supported",
                        element.id
                    ))
                })?;
                pos = element_end;
            }
        }
    }
    validate_parent_crc32(bytes, start, end, &crcs, "Segment")?;
    let tracks = tracks.ok_or_else(|| CodecError::Decode("Matroska has no Tracks element".to_string()))?;
    let ParsedTracks { video, audio } = tracks;
    let video = video.ok_or_else(|| CodecError::Decode("Matroska contains no video track".to_string()))?;
    let PacketSink {
        video_packets,
        audio_packets,
        stored_bytes: _,
    } = sink;
    if video_packets.is_empty() {
        return Err(CodecError::Decode(
            "Matroska contains no video packets".to_string(),
        ));
    }
    let audio = match audio {
        Some(track) => {
            if audio_packets.is_empty() {
                return Err(CodecError::Decode(
                    "Matroska audio track contains no packets".to_string(),
                ));
            }
            Some(ParsedMkvAudio {
                codec: track.codec,
                packets: audio_packets,
                channels: track.channels,
                sample_rate: track.sample_rate,
                bits_per_sample: track.bits_per_sample,
                codec_label: track.codec_label,
                profile: track.profile,
            })
        }
        None => None,
    };
    Ok(ParsedMkv {
        width: video.width,
        height: video.height,
        video_codec: video.codec,
        video_packets,
        audio,
        timecode_scale: info.timecode_scale,
        duration_ticks: info.duration_ticks,
        video_default_duration_ns: video.default_duration_ns,
    })
}

fn demux_mkv(bytes: &[u8]) -> Result<ParsedMkv, CodecError> {
    if bytes.len() > MAX_MKV_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Matroska input exceeds the {MAX_MKV_BYTES} byte native size budget"
        )));
    }
    let mut budget = ParseBudget::new();
    let (header_end, doc_type) = parse_ebml_header(bytes, &mut budget)?;
    if doc_type != EbmlDocType::Matroska {
        return Err(CodecError::Unsupported(
            "Matroska decoder requires EBML DocType 'matroska'".to_string(),
        ));
    }
    let mut pos = header_end;
    let mut segment_seen = false;
    let mut parsed: Option<ParsedMkv> = None;
    while pos < bytes.len() {
        let element = read_element_header(bytes, &mut pos, bytes.len(), 8)?;
        budget.tick()?;
        match element.id {
            SEGMENT => {
                if segment_seen {
                    return Err(CodecError::Decode(
                        "Matroska contains multiple Segment elements".to_string(),
                    ));
                }
                segment_seen = true;
                let segment_end = element.end.unwrap_or(bytes.len());
                parsed = Some(parse_segment(
                    bytes,
                    element.body_start,
                    segment_end,
                    &mut budget,
                )?);
                pos = segment_end;
            }
            VOID => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode("Matroska top-level element has unknown size".to_string())
                })?;
                pos = element_end;
            }
            CRC32 => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode("Matroska top-level CRC-32 has unknown size".to_string())
                })?;
                let payload = slice_range(bytes, element.body_start, element_end)?;
                check_crc32_length(payload)?;
                pos = element_end;
            }
            _ => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "unknown-size Matroska top-level element 0x{:X} is not supported",
                        element.id
                    ))
                })?;
                pos = element_end;
            }
        }
    }
    parsed.ok_or_else(|| CodecError::Decode("Matroska has no Segment element".to_string()))
}

fn append_annex_b_nal(out: &mut Vec<u8>, nal: &[u8], total: &mut u64) -> Result<(), CodecError> {
    let added = 4u64
        .checked_add(nal.len() as u64)
        .ok_or_else(|| CodecError::Unsupported("Matroska bitstream size overflows".to_string()))?;
    *total = total
        .checked_add(added)
        .ok_or_else(|| CodecError::Unsupported("Matroska bitstream size overflows".to_string()))?;
    if *total > MAX_MKV_BITSTREAM_BYTES {
        return Err(CodecError::Unsupported(
            "Matroska bitstream exceeds the native size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn decode_mkv_audio(track: &ParsedMkvAudio) -> Result<AudioBuffer, CodecError> {
    match &track.codec {
        ParsedAudioCodec::Opus { opus_head } => {
            let mut trim_end_samples: Option<usize> = None;
            let last_index = track.packets.len().saturating_sub(1);
            for (index, packet) in track.packets.iter().enumerate() {
                if let Some(padding_ns) = packet.discard_padding_ns {
                    if index != last_index {
                        return Err(CodecError::Unsupported(
                            "Matroska DiscardPadding is only supported on the final audio block"
                                .to_string(),
                        ));
                    }
                    if padding_ns < 0 {
                        return Err(CodecError::Unsupported(
                            "negative Matroska DiscardPadding is not supported".to_string(),
                        ));
                    }
                    let padding_ns = u64::try_from(padding_ns).map_err(|_| {
                        CodecError::Decode("Matroska DiscardPadding overflows".to_string())
                    })?;
                    let samples = padding_samples_from_ns(padding_ns)?;
                    if trim_end_samples.replace(samples).is_some() {
                        return Err(CodecError::Decode(
                            "Matroska has multiple final DiscardPadding values".to_string(),
                        ));
                    }
                }
            }
            let audio_refs: Vec<&[u8]> = track
                .packets
                .iter()
                .map(|packet| packet.data.as_slice())
                .collect();
            decode_opus(&audio_refs, opus_head, trim_end_samples)
        }
        ParsedAudioCodec::Aac {
            audio_specific_config,
        } => {
            for packet in &track.packets {
                if let Some(padding) = packet.discard_padding_ns {
                    if padding != 0 {
                        return Err(CodecError::Unsupported(
                            "Matroska DiscardPadding is only supported for Opus audio".to_string(),
                        ));
                    }
                }
            }
            let audio_refs: Vec<&[u8]> = track
                .packets
                .iter()
                .map(|packet| packet.data.as_slice())
                .collect();
            decode_aac_samples(&audio_refs, audio_specific_config, 0, None)
        }
        ParsedAudioCodec::Flac {
            streaminfo_payload,
            streaminfo,
        } => {
            for packet in &track.packets {
                if let Some(padding) = packet.discard_padding_ns {
                    if padding != 0 {
                        return Err(CodecError::Unsupported(
                            "Matroska DiscardPadding is only supported for Opus audio".to_string(),
                        ));
                    }
                }
            }
            let mut state = FrameSequenceState::default();
            let total_bytes: usize = track
                .packets
                .iter()
                .try_fold(42usize, |total, packet| total.checked_add(packet.data.len()))
                .ok_or_else(|| {
                    CodecError::Unsupported("Matroska FLAC stream size overflows".to_string())
                })?;
            if total_bytes > MAX_MKV_BYTES {
                return Err(CodecError::Unsupported(
                    "Matroska FLAC stream exceeds the native size budget".to_string(),
                ));
            }
            let mut native = Vec::with_capacity(total_bytes);
            native.extend_from_slice(b"fLaC");
            native.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
            native.extend_from_slice(streaminfo_payload);
            for packet in &track.packets {
                let parsed = parse_flac_frame(&packet.data, 0, streaminfo, &mut state)
                    .map_err(|message| {
                        CodecError::Decode(format!("Matroska FLAC frame: {message}"))
                    })?;
                if parsed.frame_len != packet.data.len() {
                    return Err(CodecError::Decode(
                        "Matroska FLAC block contains more than one frame or trailing bytes"
                            .to_string(),
                    ));
                }
                native.extend_from_slice(&packet.data);
            }
            if streaminfo.total_samples != 0
                && streaminfo.total_samples != state.samples_encoded
            {
                return Err(CodecError::Decode(format!(
                    "Matroska FLAC STREAMINFO total samples {} disagrees with {} frame sample(s)",
                    streaminfo.total_samples, state.samples_encoded
                )));
            }
            let decoded = decode_flac_extended(&native)?;
            wrapper_audio_from_extended(decoded)
        }
    }
}

/// Decode a native Matroska (MKV) file into RGBA frames and optional PCM16
/// audio.
///
/// Supported video: H.264 (Constrained Baseline 8-bit 4:2:0 `avcC`),
/// HEVC (Main 8-bit 4:2:0 `hvcC`), AV1 (8-bit 4:2:0 Main `av1C`), and VP9
/// (8-bit 4:2:0). Supported audio: AAC-LC and HE-AAC v1 (`A_AAC` raw
/// AudioSpecificConfig), Opus (`A_OPUS` 48 kHz mono/stereo), and FLAC
/// (`A_FLAC` STREAMINFO; wrapper profile PCM16 mono/stereo 8-96 kHz).
pub fn decode_native_mkv(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let parsed = demux_mkv(bytes)?;
    let frames = match &parsed.video_codec {
        MkvVideoCodecParsed::Vp9 => {
            let mut video_refs: Vec<&[u8]> = Vec::with_capacity(parsed.video_packets.len());
            let mut pts: Vec<i64> = Vec::with_capacity(parsed.video_packets.len());
            for packet in &parsed.video_packets {
                video_refs.push(packet.data.as_slice());
                let timestamp = i64::try_from(packet.timestamp).map_err(|_| {
                    CodecError::Decode("Matroska video timestamp exceeds 64 bits".to_string())
                })?;
                pts.push(timestamp);
            }
            decode_vp9(&video_refs, &pts, parsed.width, parsed.height)?
        }
        MkvVideoCodecParsed::Av1 { config } => {
            let mut video_refs: Vec<&[u8]> = parsed
                .video_packets
                .iter()
                .map(|packet| packet.data.as_slice())
                .collect();
            let mut first_with_config: Vec<u8> = Vec::new();
            if !config.config_obus.is_empty() {
                let first_has_sequence_header = parsed
                    .video_packets
                    .first()
                    .is_some_and(|first| {
                        inspect_obu_stream(first.data.as_slice())
                            .is_ok_and(|info| info.sequence_header_count > 0)
                    });
                if !first_has_sequence_header {
                    if let (Some(first), Some(slot)) =
                        (parsed.video_packets.first(), video_refs.first_mut())
                    {
                        first_with_config =
                            Vec::with_capacity(config.config_obus.len() + first.data.len());
                        first_with_config.extend_from_slice(&config.config_obus);
                        first_with_config.extend_from_slice(&first.data);
                        *slot = first_with_config.as_slice();
                    }
                }
            }
            decode_av1_packets(&video_refs, parsed.width, parsed.height)?
        }
        MkvVideoCodecParsed::H264 { config } => {
            let mut annex_b = Vec::new();
            let mut total = 0u64;
            for sps in &config.sps {
                append_annex_b_nal(&mut annex_b, sps, &mut total)?;
            }
            for pps in &config.pps {
                append_annex_b_nal(&mut annex_b, pps, &mut total)?;
            }
            for packet in &parsed.video_packets {
                let added = packet.data.len() as u64;
                if total.saturating_add(added) > MAX_MKV_BITSTREAM_BYTES {
                    return Err(CodecError::Unsupported(
                        "Matroska H.264 bitstream exceeds the native size budget".to_string(),
                    ));
                }
                total = total.saturating_add(added);
                avcc_sample_to_annex_b(&packet.data, config.length_size, &mut annex_b)?;
            }
            decode_stream_to_frames(&annex_b, parsed.width, parsed.height)?
        }
        MkvVideoCodecParsed::Hevc { config, nals } => {
            let mut annex_b = Vec::new();
            let mut total = 0u64;
            for (_, nal) in nals {
                append_annex_b_nal(&mut annex_b, nal, &mut total)?;
            }
            for packet in &parsed.video_packets {
                let added = packet.data.len() as u64;
                if total.saturating_add(added) > MAX_MKV_BITSTREAM_BYTES {
                    return Err(CodecError::Unsupported(
                        "Matroska HEVC bitstream exceeds the native size budget".to_string(),
                    ));
                }
                total = total.saturating_add(added);
                hvcc_sample_to_annex_b(&packet.data, config.length_size, &mut annex_b)?;
            }
            let decoded = decode_hevc_annexb(&annex_b)?;
            if decoded.len() != parsed.video_packets.len() {
                return Err(CodecError::Decode(format!(
                    "Matroska HEVC decoded {} picture(s) from {} block(s)",
                    decoded.len(),
                    parsed.video_packets.len()
                )));
            }
            decoded
        }
    };
    if frames.len() != parsed.video_packets.len() {
        return Err(CodecError::Decode(format!(
            "Matroska video decoded {} frame(s) from {} block(s)",
            frames.len(),
            parsed.video_packets.len()
        )));
    }
    let mut decoded_bytes = 0u64;
    for frame in &frames {
        decoded_bytes = decoded_bytes
            .checked_add(frame.rgba().len() as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded Matroska video size overflows".to_string()))?;
    }
    if decoded_bytes > MAX_NATIVE_DECODED_BYTES {
        return Err(CodecError::Unsupported(
            "decoded Matroska video exceeds the native size budget".to_string(),
        ));
    }
    let audio = match parsed.audio {
        Some(track) => Some(decode_mkv_audio(&track)?),
        None => None,
    };
    if let Some(audio) = &audio {
        if audio.samples().len() > MAX_MKV_AUDIO_SAMPLES {
            return Err(CodecError::Unsupported(
                "decoded Matroska audio exceeds the 64000000 sample limit".to_string(),
            ));
        }
    }
    Ok((frames, audio))
}

/// Probe a native Matroska container without decoding frames or audio.
pub(crate) fn probe_mkv(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    let parsed = demux_mkv(bytes)?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Matroska);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.has_video = true;
    info.video_codec = Some(parsed.video_codec.label().to_string());
    let frame_count = parsed.video_packets.len() as u64;
    info.frame_count = Some(frame_count);
    let duration_ms = parsed.duration_ticks.and_then(|ticks| {
        if !ticks.is_finite() || ticks < 0.0 {
            return None;
        }
        let milliseconds = (ticks * parsed.timecode_scale as f64 / 1_000_000.0).round();
        if milliseconds.is_finite() && milliseconds >= 0.0 && milliseconds <= u64::MAX as f64 {
            Some(milliseconds as u64)
        } else {
            None
        }
    });
    info.duration_ms = duration_ms;
    if let Some(default_duration_ns) = parsed.video_default_duration_ns {
        if default_duration_ns > 0 {
            info.frame_rate =
                crate::media::webm_rate(1_000_000_000, u128::from(default_duration_ns));
        }
    }
    if info.frame_rate.is_none() {
        if let Some(duration_ms) = duration_ms {
            if duration_ms > 0 {
                info.frame_rate = crate::media::webm_rate(
                    u128::from(frame_count).saturating_mul(1_000),
                    u128::from(duration_ms),
                );
            }
        }
    }
    if info.frame_rate.is_none() && frame_count > 1 {
        if let (Some(first), Some(last)) = (
            parsed.video_packets.first(),
            parsed.video_packets.last(),
        ) {
            if last.timestamp > first.timestamp && parsed.timecode_scale > 0 {
                let numerator = u128::from(frame_count - 1).saturating_mul(1_000_000_000);
                let denominator = u128::from(last.timestamp - first.timestamp)
                    .saturating_mul(u128::from(parsed.timecode_scale));
                info.frame_rate = crate::media::webm_rate(numerator, denominator);
            }
        }
    }
    if let Some(audio) = &parsed.audio {
        info.has_audio = true;
        info.audio_codec = Some(audio.codec_label.to_string());
        info.audio_profile = audio.profile.map(str::to_string);
        info.audio_sample_rate = Some(audio.sample_rate);
        info.audio_channels = Some(audio.channels);
        info.audio_bits_per_sample = audio.bits_per_sample;
        info.audio_duration_ms = duration_ms;
        let sample_frames = match &audio.codec {
            ParsedAudioCodec::Flac { streaminfo, .. } if streaminfo.total_samples > 0 => {
                Some(streaminfo.total_samples)
            }
            _ => None,
        };
        info.audio_sample_frames = sample_frames.or_else(|| {
            duration_ms.map(|milliseconds| {
                let scaled = (u128::from(milliseconds)
                    .saturating_mul(u128::from(audio.sample_rate))
                    .saturating_add(500))
                    / 1000;
                u64::try_from(scaled).unwrap_or(u64::MAX)
            })
        });
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_frame(width: u32, height: u32) -> Frame {
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let index = (y * width as usize + x) * 4;
                let half_x = usize::from(x >= width as usize / 2);
                let half_y = usize::from(y >= height as usize / 2);
                pixels[index] = if half_x == 0 { 48 } else { 208 };
                pixels[index + 1] = if half_y == 0 { 64 } else { 192 };
                pixels[index + 2] = if half_x == half_y { 200 } else { 72 };
                pixels[index + 3] = 255;
            }
        }
        Frame::new(width, height, pixels).unwrap()
    }

    fn test_audio(channels: u16, frames: usize) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for index in 0..frames {
            let phase = index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU;
            let value = (phase.sin() * 8_000.0).round() as i16;
            samples.push(value);
            if channels == 2 {
                samples.push(value);
            }
        }
        AudioBuffer::new(48_000, channels, samples).unwrap()
    }

    fn default_track_entry(codec_id: &str, codec_private: Option<&[u8]>) -> Vec<u8> {
        track_entry(codec_id, codec_private, TRACK_TYPE_VIDEO, Some((16, 16)), None, &[])
    }

    fn track_entry(
        codec_id: &str,
        codec_private: Option<&[u8]>,
        track_type: u64,
        video: Option<(u32, u32)>,
        audio: Option<(u16, f64, Option<u8>)>,
        extra_children: &[u8],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        push_uint_element(&mut body, TRACK_NUMBER, 1).unwrap();
        push_uint_element(&mut body, TRACK_UID, 1).unwrap();
        push_uint_element(&mut body, TRACK_TYPE, track_type).unwrap();
        push_uint_element(&mut body, FLAG_LACING, 0).unwrap();
        push_string_element(&mut body, CODEC_ID, codec_id).unwrap();
        if let Some(private) = codec_private {
            write_element(&mut body, CODEC_PRIVATE, private).unwrap();
        }
        if track_type == TRACK_TYPE_VIDEO {
            push_uint_element(&mut body, DEFAULT_DURATION, 33_333_333).unwrap();
        }
        if let Some((width, height)) = video {
            let mut settings = Vec::new();
            push_uint_element(&mut settings, PIXEL_WIDTH, u64::from(width)).unwrap();
            push_uint_element(&mut settings, PIXEL_HEIGHT, u64::from(height)).unwrap();
            write_element(&mut body, VIDEO, &settings).unwrap();
        }
        if let Some((channels, rate, bit_depth)) = audio {
            let mut settings = Vec::new();
            push_float_element(&mut settings, SAMPLING_FREQUENCY, rate).unwrap();
            push_uint_element(&mut settings, CHANNELS, u64::from(channels)).unwrap();
            if let Some(bits) = bit_depth {
                push_uint_element(&mut settings, BIT_DEPTH, u64::from(bits)).unwrap();
            }
            write_element(&mut body, AUDIO, &settings).unwrap();
        }
        body.extend_from_slice(extra_children);
        body
    }

    fn simple_block_element(
        track_number: u64,
        relative: i16,
        flags: u8,
        data: &[u8],
    ) -> Vec<u8> {
        let mut block = Vec::new();
        write_vint_size(&mut block, track_number).unwrap();
        block.extend_from_slice(&relative.to_be_bytes());
        block.push(flags);
        block.extend_from_slice(data);
        let mut out = Vec::new();
        write_element(&mut out, SIMPLE_BLOCK, &block).unwrap();
        out
    }

    fn block_element(track_number: u64, relative: i16, flags: u8, data: &[u8]) -> Vec<u8> {
        let mut block = Vec::new();
        write_vint_size(&mut block, track_number).unwrap();
        block.extend_from_slice(&relative.to_be_bytes());
        block.push(flags);
        block.extend_from_slice(data);
        let mut out = Vec::new();
        write_element(&mut out, BLOCK, &block).unwrap();
        out
    }

    fn cluster_element(children: &[u8]) -> Vec<u8> {
        let mut payload = Vec::new();
        push_uint_element(&mut payload, TIMECODE, 0).unwrap();
        payload.extend_from_slice(children);
        let mut out = Vec::new();
        write_element(&mut out, CLUSTER, &payload).unwrap();
        out
    }

    fn raw_mkv_with_tracks(tracks_body: &[u8], cluster_payload: &[u8]) -> Vec<u8> {
        let header = build_ebml_header().unwrap();
        let info = build_info(33).unwrap();
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, tracks_body).unwrap();
        let cluster = cluster_element(cluster_payload);
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&info);
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut out = Vec::new();
        out.extend_from_slice(&header);
        write_element(&mut out, SEGMENT, &segment_body).unwrap();
        out
    }

    fn raw_mkv(cluster_payload: &[u8]) -> Vec<u8> {
        let entry = default_track_entry("V_VP9", None);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &entry).unwrap();
        raw_mkv_with_tracks(&tracks_body, cluster_payload)
    }

    fn raw_mkv_with_audio(
        video_private: Option<&[u8]>,
        audio_codec_id: &str,
        audio_private: Option<&[u8]>,
        audio_channels: u16,
        audio_rate: f64,
        audio_bit_depth: Option<u8>,
        audio_blocks: &[Vec<u8>],
    ) -> Vec<u8> {
        let video_entry = track_entry(
            "V_VP9",
            video_private,
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        let mut audio_body = track_entry(
            audio_codec_id,
            audio_private,
            TRACK_TYPE_AUDIO,
            None,
            Some((audio_channels, audio_rate, audio_bit_depth)),
            &[],
        );
        let audio_number = 2u64;
        let mut audio_fixed = Vec::new();
        push_uint_element(&mut audio_fixed, TRACK_NUMBER, audio_number).unwrap();
        let old_number_len = {
            let mut temp = Vec::new();
            push_uint_element(&mut temp, TRACK_NUMBER, 1).unwrap();
            temp.len()
        };
        audio_body.splice(0..old_number_len, audio_fixed);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &video_entry).unwrap();
        write_element(&mut tracks_body, TRACK_ENTRY, &audio_body).unwrap();
        let mut cluster_children = Vec::new();
        cluster_children.extend(simple_block_element(1, 0, 0x80, b"vp9"));
        for block in audio_blocks {
            cluster_children.extend_from_slice(block);
        }
        raw_mkv_with_tracks(&tracks_body, &cluster_children)
    }

    fn crc_prefixed_element(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_element(&mut out, CRC32, &[0u8; 4]).unwrap();
        let crc_payload_start = out.len() - 4;
        out.extend_from_slice(payload);
        let mut hasher = Crc32Hasher::new();
        hasher.update(payload);
        out[crc_payload_start..crc_payload_start + 4].copy_from_slice(&hasher.finish().to_be_bytes());
        out
    }

    #[test]
    fn mkv_encodes_and_decodes_h264_hevc_av1_vp9_with_audio() {
        let frames = [test_frame(16, 16), test_frame(16, 16)];
        for video_codec in [
            MkvVideoCodec::H264,
            MkvVideoCodec::Hevc,
            MkvVideoCodec::Av1,
            MkvVideoCodec::Vp9,
        ] {
            let bytes = encode_mkv(&frames, 30, 1, video_codec, 80, None).unwrap();
            let again = encode_mkv(&frames, 30, 1, video_codec, 80, None).unwrap();
            assert_eq!(bytes, again, "Matroska encoding must be deterministic");
            let info = probe_mkv(&bytes).unwrap();
            assert_eq!(info.container, crate::ContainerFormat::Matroska);
            assert_eq!(info.frame_count, Some(2));
            assert_eq!(info.width, Some(16));
            assert_eq!(info.height, Some(16));
            let expected = match video_codec {
                MkvVideoCodec::H264 => "h264",
                MkvVideoCodec::Hevc => "hevc",
                MkvVideoCodec::Av1 => "av1",
                MkvVideoCodec::Vp9 => "vp9",
            };
            assert_eq!(info.video_codec.as_deref(), Some(expected));
            let (decoded, audio) = decode_native_mkv(&bytes).unwrap();
            assert_eq!(decoded.len(), 2);
            assert!(audio.is_none());
            assert_eq!(decoded[0].width(), 16);
        }
        let audio = test_audio(2, 2400);
        for audio_codec in [
            MkvAudioCodec::AacLc,
            MkvAudioCodec::HeAacV1,
            MkvAudioCodec::Opus,
            MkvAudioCodec::Flac,
        ] {
            let bytes = encode_mkv(
                &frames,
                30,
                1,
                MkvVideoCodec::Vp9,
                80,
                Some(MkvAudioConfig {
                    audio: &audio,
                    codec: audio_codec,
                    quality: 80,
                    bitrate_kbps: None,
                }),
            )
            .unwrap();
            let info = probe_mkv(&bytes).unwrap();
            assert!(info.has_audio);
            let expected = match audio_codec {
                MkvAudioCodec::AacLc => "aac",
                MkvAudioCodec::HeAacV1 => "heaac",
                MkvAudioCodec::Opus => "opus",
                MkvAudioCodec::Flac => "flac",
            };
            assert_eq!(info.audio_codec.as_deref(), Some(expected));
            assert_eq!(info.audio_sample_rate, Some(48_000));
            assert_eq!(info.audio_channels, Some(2));
            let (decoded_frames, decoded_audio) = decode_native_mkv(&bytes).unwrap();
            assert_eq!(decoded_frames.len(), 2);
            let decoded_audio = decoded_audio.unwrap();
            assert_eq!(decoded_audio.sample_rate(), 48_000);
            assert_eq!(decoded_audio.channels(), 2);
            assert!(!decoded_audio.samples().is_empty());
        }
    }

    #[test]
    fn mkv_rejects_malformed_headers_and_unsupported_features() {
        let good = raw_mkv(&simple_block_element(1, 0, 0x80, b"vp9"));
        assert!(decode_native_mkv(&[]).is_err());
        assert!(decode_native_mkv(&EBML_MAGIC).is_err());
        assert!(decode_native_mkv(&good[..good.len() / 2]).is_err());
        assert!(demux_mkv(&good).is_ok());

        let mut webm_doc = good.clone();
        let doc_pos = webm_doc
            .windows(8)
            .position(|window| window == b"matroska")
            .unwrap();
        // DocType payload is exactly 8 bytes ("matroska").
        webm_doc[doc_pos..doc_pos + 8].copy_from_slice(b"webm\0\0\0\0");
        assert!(matches!(
            demux_mkv(&webm_doc).err().expect("webm doctype"),
            CodecError::Unsupported(_)
        ));

        let mut bad_doc = good.clone();
        bad_doc[doc_pos..doc_pos + 8].copy_from_slice(b"notmkv!!");
        assert!(matches!(
            demux_mkv(&bad_doc).err().expect("other doctype"),
            CodecError::Unsupported(_)
        ));

        // Unsupported codecs and track types.
        for (track_type, codec_id, expected) in [
            (TRACK_TYPE_VIDEO, "V_MPEG4/ISO/ASP", "unsupported"),
            (TRACK_TYPE_VIDEO, "V_MPEG2", "unsupported"),
            (17, "S_TEXT/UTF8", "unsupported"),
            (TRACK_TYPE_AUDIO, "A_DTS", "unsupported"),
            (TRACK_TYPE_AUDIO, "A_AAC/MPEG4/MAIN", "unsupported"),
            (TRACK_TYPE_AUDIO, "A_VORBIS", "unsupported"),
        ] {
            let body = track_entry(
                codec_id,
                None,
                track_type,
                if track_type == TRACK_TYPE_VIDEO {
                    Some((16, 16))
                } else {
                    None
                },
                if track_type == TRACK_TYPE_AUDIO {
                    Some((2, 48_000.0, None))
                } else {
                    None
                },
                &[],
            );
            let error = parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("track entry must fail");
            assert_eq!(error.code(), expected, "codec {codec_id}");
        }

        // ContentEncodings (encryption/compression) and TrackOperation are typed unsupported.
        let mut extra = Vec::new();
        write_element(&mut extra, CONTENT_ENCODINGS, b"").unwrap();
        let body = track_entry("V_VP9", None, TRACK_TYPE_VIDEO, Some((16, 16)), None, &extra);
        let error = parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
            .err()
            .expect("ContentEncodings");
        assert!(matches!(error, CodecError::Unsupported(_)));
        let mut extra = Vec::new();
        write_element(&mut extra, TRACK_OPERATION, b"").unwrap();
        let body = track_entry("V_VP9", None, TRACK_TYPE_VIDEO, Some((16, 16)), None, &extra);
        let error = parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
            .err()
            .expect("TrackOperation");
        assert!(matches!(error, CodecError::Unsupported(_)));

        // Dimension, pixel, AlphaMode and CodecPrivate bounds.
        let body = track_entry("V_VP9", None, TRACK_TYPE_VIDEO, Some((16_385, 16)), None, &[]);
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("width limit"),
            CodecError::Unsupported(_)
        ));
        let body = track_entry("V_VP9", None, TRACK_TYPE_VIDEO, Some((8192, 8193)), None, &[]);
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("pixel limit"),
            CodecError::Unsupported(_)
        ));
        let mut alpha = Vec::new();
        push_uint_element(&mut alpha, ALPHA_MODE, 1).unwrap();
        let mut video = Vec::new();
        push_uint_element(&mut video, PIXEL_WIDTH, 16).unwrap();
        push_uint_element(&mut video, PIXEL_HEIGHT, 16).unwrap();
        video.extend_from_slice(&alpha);
        let mut body = Vec::new();
        push_uint_element(&mut body, TRACK_NUMBER, 1).unwrap();
        push_uint_element(&mut body, TRACK_TYPE, 1).unwrap();
        push_string_element(&mut body, CODEC_ID, "V_VP9").unwrap();
        write_element(&mut body, VIDEO, &video).unwrap();
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("alpha mode"),
            CodecError::Unsupported(_)
        ));
        let oversized = vec![0u8; MAX_CODEC_PRIVATE_BYTES + 1];
        let body = track_entry(
            "V_VP9",
            Some(&oversized),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("codec private limit"),
            CodecError::Decode(_)
        ));

        // Multiple video/audio tracks are unsupported.
        let video_entry = default_track_entry("V_VP9", None);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &video_entry).unwrap();
        let mut second_entry = Vec::new();
        push_uint_element(&mut second_entry, TRACK_NUMBER, 2).unwrap();
        push_uint_element(&mut second_entry, TRACK_UID, 2).unwrap();
        push_uint_element(&mut second_entry, TRACK_TYPE, 1).unwrap();
        push_string_element(&mut second_entry, CODEC_ID, "V_VP9").unwrap();
        let mut video = Vec::new();
        push_uint_element(&mut video, PIXEL_WIDTH, 16).unwrap();
        push_uint_element(&mut video, PIXEL_HEIGHT, 16).unwrap();
        write_element(&mut second_entry, VIDEO, &video).unwrap();
        write_element(&mut tracks_body, TRACK_ENTRY, &second_entry).unwrap();
        let bytes = raw_mkv_with_tracks(
            &tracks_body,
            &simple_block_element(1, 0, 0x80, b"vp9"),
        );
        assert!(matches!(
            demux_mkv(&bytes).err().expect("multiple video"),
            CodecError::Unsupported(_)
        ));
    }

    #[test]
    fn mkv_validates_codec_private_records() {
        // VP9 needs no CodecPrivate; AlphaMode zero is accepted.
        let body = default_track_entry("V_VP9", None);
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());

        // H.264 avcC: valid record from the native encoder, strict header checks, SPS/PPS validation.
        let frames = [test_frame(16, 16)];
        let h264 = encode_h264(&frames, 30, 1, 80).unwrap();
        let avcc = build_avcc(&h264).unwrap();
        let body = track_entry(
            "V_MPEG4/ISO/AVC",
            Some(&avcc),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let mut bad_version = avcc.clone();
        bad_version[0] = 2;
        let body = track_entry(
            "V_MPEG4/ISO/AVC",
            Some(&bad_version),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("avcC version"),
            CodecError::Decode(_)
        ));
        let mut trailing = avcc.clone();
        trailing.push(0);
        let body = track_entry(
            "V_MPEG4/ISO/AVC",
            Some(&trailing),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "V_MPEG4/ISO/AVC",
            None,
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "V_MPEG4/ISO/AVC",
            Some(&avcc),
            TRACK_TYPE_VIDEO,
            Some((32, 32)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());

        // HEVC hvcC valid and truncated.
        let hevc = encode_hevc_for_mp4(&frames, 30, 1, 80).unwrap();
        let hvcc = build_hvcc(&hevc).unwrap();
        let body = track_entry(
            "V_MPEGH/ISO/HEVC",
            Some(&hvcc),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let body = track_entry(
            "V_MPEGH/ISO/HEVC",
            Some(&hvcc[..10]),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());

        // AV1 av1C validation.
        let av1 = encode_av1_video(&frames, 30, 1, 80).unwrap();
        let av1c = av1.sequence.av1c_record();
        let body = track_entry(
            "V_AV1",
            Some(&av1c),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let body = track_entry(
            "V_AV1",
            None,
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let mut bad_av1c = av1c;
        bad_av1c[1] = 0x20 | (bad_av1c[1] & 0x1f); // profile 1
        let body = track_entry(
            "V_AV1",
            Some(&bad_av1c),
            TRACK_TYPE_VIDEO,
            Some((16, 16)),
            None,
            &[],
        );
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("av1 profile"),
            CodecError::Unsupported(_)
        ));

        // Opus CodecPrivate and CodecDelay/SamplingFrequency checks.
        let opus_audio = test_audio(2, 960);
        let opus = encode_opus(&opus_audio, 70).unwrap();
        let body = track_entry(
            "A_OPUS",
            Some(&opus.opus_head),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let body = track_entry(
            "A_OPUS",
            Some(&opus.opus_head),
            TRACK_TYPE_AUDIO,
            None,
            Some((1, 48_000.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "A_OPUS",
            Some(&opus.opus_head),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 44_100.0, None)),
            &[],
        );
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("opus rate"),
            CodecError::Unsupported(_)
        ));
        let mut extra = Vec::new();
        push_uint_element(&mut extra, CODEC_DELAY, 1).unwrap();
        let body = track_entry(
            "A_OPUS",
            Some(&opus.opus_head),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, None)),
            &extra,
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());

        // AAC AudioSpecificConfig validation.
        let aac_audio = test_audio(2, 1024);
        let aac = encode_aac(&aac_audio, 80).unwrap();
        let body = track_entry(
            "A_AAC",
            Some(&aac.audio_specific_config),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let body = track_entry(
            "A_AAC",
            None,
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "A_AAC",
            Some(&[0x09, 0x90]), // AAC Main AOT 1
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, None)),
            &[],
        );
        assert!(matches!(
            parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new())
                .err()
                .expect("aac main"),
            CodecError::Unsupported(_)
        ));
        let body = track_entry(
            "A_AAC",
            Some(&aac.audio_specific_config),
            TRACK_TYPE_AUDIO,
            None,
            Some((1, 48_000.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "A_AAC",
            Some(&aac.audio_specific_config),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 44_100.0, None)),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());

        // FLAC CodecPrivate raw STREAMINFO, metadata blocks, fLaC/dfLa variants.
        let flac_audio = test_audio(2, 4096);
        let native = encode_flac(&flac_audio).unwrap();
        let parts = parse_native_flac_metadata(&native).unwrap();
        let streaminfo = parts.streaminfo_payload;
        let body = track_entry(
            "A_FLAC",
            Some(&streaminfo),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(16))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let mut blocks = Vec::new();
        blocks.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
        blocks.extend_from_slice(&streaminfo);
        let body = track_entry(
            "A_FLAC",
            Some(&blocks),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(16))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let mut flac_prefixed = Vec::new();
        flac_prefixed.extend_from_slice(b"fLaC");
        flac_prefixed.extend_from_slice(&blocks);
        let body = track_entry(
            "A_FLAC",
            Some(&flac_prefixed),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(16))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let mut dfla = Vec::new();
        dfla.extend_from_slice(&[0, 0, 0, 0]);
        dfla.extend_from_slice(&blocks);
        let body = track_entry(
            "A_FLAC",
            Some(&dfla),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(16))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_ok());
        let body = track_entry(
            "A_FLAC",
            Some(&streaminfo),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(24))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
        let body = track_entry(
            "A_FLAC",
            Some(&streaminfo[..10]),
            TRACK_TYPE_AUDIO,
            None,
            Some((2, 48_000.0, Some(16))),
            &[],
        );
        assert!(parse_track_entry(&body, 0, body.len(), &mut ParseBudget::new()).is_err());
    }

    #[test]
    fn mkv_rejects_lacing_flags_encryption_and_unknown_block_groups() {
        // Valid raw VP9 fixture.
        assert!(demux_mkv(&raw_mkv(&simple_block_element(1, 0, 0x80, b"vp9"))).is_ok());

        // Block flags: reserved bits decode error; invisible/discardable/laced unsupported.
        for (flags, expected) in [
            (0x10u8, "decode"),
            (0x20, "decode"),
            (0x40, "decode"),
            (0x08, "unsupported"),
            (0x01, "unsupported"),
            (0x02, "unsupported"),
            (0x04, "unsupported"),
            (0x06, "unsupported"),
        ] {
            let bytes = raw_mkv(&simple_block_element(1, 0, flags, b"vp9"));
            let error = demux_mkv(&bytes).err().expect("block flags");
            assert_eq!(error.code(), expected, "flags {flags:#x}");
        }
        for bad in [
            simple_block_element(0, 0, 0x80, b"vp9"),
            simple_block_element(3, 0, 0x80, b"vp9"),
            simple_block_element(1, 0, 0x80, b""),
        ] {
            assert!(demux_mkv(&raw_mkv(&bad)).is_err());
        }
        // SimpleBlock before Timecode.
        let payload = simple_block_element(1, 0, 0x80, b"vp9");
        let entry = default_track_entry("V_VP9", None);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &entry).unwrap();
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, &tracks_body).unwrap();
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &payload).unwrap();
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&build_info(33).unwrap());
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut bytes = build_ebml_header().unwrap();
        write_element(&mut bytes, SEGMENT, &segment_body).unwrap();
        assert!(demux_mkv(&bytes).is_err());

        // BlockGroup with BlockDuration is accepted; unknown children and unsupported features fail.
        let mut group_payload = block_element(1, 0, 0, b"vp9");
        push_uint_element(&mut group_payload, BLOCK_DURATION, 33).unwrap();
        let mut group = Vec::new();
        write_element(&mut group, BLOCK_GROUP, &group_payload).unwrap();
        assert!(demux_mkv(&raw_mkv(&group)).is_ok());
        for (id, payload, expected) in [
            (BLOCK_ADDITIONS, &[][..], "unsupported"),
            (CODEC_STATE, &[][..], "unsupported"),
            (SLICES, &[][..], "unsupported"),
            (BLOCK_VIRTUAL, &[][..], "unsupported"),
            (REFERENCE_FRAME, &[][..], "unsupported"),
            (0x4DBB, &[][..], "unsupported"),
            (DISCARD_PADDING, &[1u8][..], "unsupported"), // nonzero video DiscardPadding
        ] {
            let mut group_payload = block_element(1, 0, 0, b"vp9");
            write_element(&mut group_payload, id, payload).unwrap();
            let mut group = Vec::new();
            write_element(&mut group, BLOCK_GROUP, &group_payload).unwrap();
            let bytes = raw_mkv(&group);
            let error = demux_mkv(&bytes).err().expect("block group child");
            assert_eq!(error.code(), expected, "element {id:#x}");
        }
        // Missing/duplicate Block.
        let mut group_payload = Vec::new();
        push_signed_element(&mut group_payload, DISCARD_PADDING, 0).unwrap();
        let mut group = Vec::new();
        write_element(&mut group, BLOCK_GROUP, &group_payload).unwrap();
        assert!(demux_mkv(&raw_mkv(&group)).is_err());
        let mut group_payload = block_element(1, 0, 0, b"vp9");
        group_payload.extend_from_slice(&block_element(1, 0, 0, b"vp9"));
        let mut group = Vec::new();
        write_element(&mut group, BLOCK_GROUP, &group_payload).unwrap();
        assert!(demux_mkv(&raw_mkv(&group)).is_err());

        // EncryptedBlock and SilentTracks.
        let mut enc = Vec::new();
        write_element(&mut enc, ENCRYPTED_BLOCK, b"x").unwrap();
        assert!(matches!(
            demux_mkv(&raw_mkv(&enc)).err().expect("encrypted"),
            CodecError::Unsupported(_)
        ));
        let mut silent = Vec::new();
        write_element(&mut silent, SILENT_TRACKS, b"").unwrap();
        assert!(matches!(
            demux_mkv(&raw_mkv(&silent)).err().expect("silent"),
            CodecError::Unsupported(_)
        ));
        // Unknown known-size cluster/segment elements are skipped; unknown-size rejected.
        let mut unknown_children = simple_block_element(1, 0, 0x80, b"vp9");
        write_element(&mut unknown_children, 0x4DBB, b"").unwrap();
        assert!(demux_mkv(&raw_mkv(&unknown_children)).is_ok());
        let mut unknown_segment_child = Vec::new();
        write_element(&mut unknown_segment_child, 0x4DBB, b"").unwrap();
        let entry = default_track_entry("V_VP9", None);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &entry).unwrap();
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, &tracks_body).unwrap();
        let mut cluster = cluster_element(&simple_block_element(1, 0, 0x80, b"vp9"));
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&build_info(33).unwrap());
        segment_body.extend_from_slice(&unknown_segment_child);
        segment_body.extend_from_slice(&tracks);
        segment_body.append(&mut cluster);
        let mut bytes = build_ebml_header().unwrap();
        write_element(&mut bytes, SEGMENT, &segment_body).unwrap();
        assert!(demux_mkv(&bytes).is_ok());

        // Negative DiscardPadding on Opus rejected; DiscardPadding on AAC rejected at decode.
        let opus_audio = test_audio(2, 960);
        let opus = encode_opus(&opus_audio, 70).unwrap();
        let mut group_payload = block_element(2, 0, 0, b"opus");
        push_signed_element(&mut group_payload, DISCARD_PADDING, -1).unwrap();
        let mut group = Vec::new();
        write_element(&mut group, BLOCK_GROUP, &group_payload).unwrap();
        let bytes = raw_mkv_with_audio(
            None,
            "A_OPUS",
            Some(&opus.opus_head),
            2,
            48_000.0,
            None,
            &[group],
        );
        let error = demux_mkv(&bytes).err().expect("negative padding");
        assert!(matches!(error, CodecError::Unsupported(_)));
    }

    #[test]
    fn mkv_validates_crc32_and_unknown_size_elements() {
        // Cluster CRC-32 valid then corrupted.
        let mut inner = Vec::new();
        push_uint_element(&mut inner, TIMECODE, 0).unwrap();
        inner.extend_from_slice(&simple_block_element(1, 0, 0x80, b"vp9"));
        let payload = crc_prefixed_element(&inner);
        let header = build_ebml_header().unwrap();
        let info = build_info(33).unwrap();
        let entry = default_track_entry("V_VP9", None);
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &entry).unwrap();
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, &tracks_body).unwrap();
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &payload).unwrap();
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&info);
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut bytes = header.clone();
        write_element(&mut bytes, SEGMENT, &segment_body).unwrap();
        assert!(demux_mkv(&bytes).is_ok());
        let mut corrupted = bytes.clone();
        // Flip a stored CRC byte in the cluster payload.
        let cluster_start = corrupted
            .windows(4)
            .rposition(|window| window == CLUSTER.to_be_bytes())
            .unwrap();
        let cluster_payload_start =
            cluster_start + 4 + ebml_vint_len(corrupted[cluster_start + 4]);
        let crc_offset = cluster_payload_start + 2; // CRC32 ID (1) + size (1)
        corrupted[crc_offset] ^= 0xFF;
        assert!(matches!(
            demux_mkv(&corrupted).err().expect("crc mismatch"),
            CodecError::Decode(_)
        ));

        // Bad CRC length and duplicate CRC in same parent.
        let mut bad_crc = Vec::new();
        write_element(&mut bad_crc, CRC32, &[0u8; 3]).unwrap();
        let mut payload = bad_crc;
        payload.extend_from_slice(&inner);
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &payload).unwrap();
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&info);
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut bytes = header.clone();
        write_element(&mut bytes, SEGMENT, &segment_body).unwrap();
        assert!(demux_mkv(&bytes).is_err());
        let mut duplicate = Vec::new();
        write_element(&mut duplicate, CRC32, &[0u8; 4]).unwrap();
        write_element(&mut duplicate, CRC32, &[0u8; 4]).unwrap();
        duplicate.extend_from_slice(&inner);
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &duplicate).unwrap();
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&info);
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut bytes = header.clone();
        write_element(&mut bytes, SEGMENT, &segment_body).unwrap();
        assert!(demux_mkv(&bytes).is_err());

        // Segment-level CRC valid and corrupted.
        let mut segment_rest = Vec::new();
        segment_rest.extend_from_slice(&info);
        segment_rest.extend_from_slice(&tracks);
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &inner).unwrap();
        segment_rest.extend_from_slice(&cluster);
        let segment_payload = crc_prefixed_element(&segment_rest);
        let mut bytes = header.clone();
        write_element(&mut bytes, SEGMENT, &segment_payload).unwrap();
        assert!(demux_mkv(&bytes).is_ok());
        let mut corrupted = bytes;
        let segment_start = corrupted
            .windows(4)
            .position(|window| window == SEGMENT.to_be_bytes())
            .unwrap();
        let segment_payload_start =
            segment_start + 4 + ebml_vint_len(corrupted[segment_start + 4]);
        let crc_offset = segment_payload_start + 2;
        corrupted[crc_offset] ^= 0x01;
        assert!(matches!(
            demux_mkv(&corrupted).err().expect("segment crc"),
            CodecError::Decode(_)
        ));

        // EBML header CRC valid and corrupted.
        let mut header_body = Vec::new();
        push_uint_element(&mut header_body, EBML_VERSION, 1).unwrap();
        push_uint_element(&mut header_body, EBML_READ_VERSION, 1).unwrap();
        push_uint_element(&mut header_body, EBML_MAX_ID_LENGTH, 4).unwrap();
        push_uint_element(&mut header_body, EBML_MAX_SIZE_LENGTH, 8).unwrap();
        push_string_element(&mut header_body, DOC_TYPE, "matroska").unwrap();
        push_uint_element(&mut header_body, DOC_TYPE_VERSION, 4).unwrap();
        push_uint_element(&mut header_body, DOC_TYPE_READ_VERSION, 2).unwrap();
        let header_payload = crc_prefixed_element(&header_body);
        let mut bytes = Vec::new();
        write_element(&mut bytes, EBML_HEADER, &header_payload).unwrap();
        let mut budget = ParseBudget::new();
        assert!(parse_ebml_header(&bytes, &mut budget).is_ok());
        let mut corrupted = bytes;
        let header_payload_start = 4 + ebml_vint_len(corrupted[4]);
        corrupted[header_payload_start + 2] ^= 0xFF;
        let mut budget = ParseBudget::new();
        assert!(parse_ebml_header(&corrupted, &mut budget).is_err());

        // Unknown-size Segment and unknown-size Cluster end at EOF/next element.
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &entry).unwrap();
        let mut out = header;
        write_id(&mut out, SEGMENT);
        out.push(0xFF);
        out.extend_from_slice(&info);
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, &tracks_body).unwrap();
        out.extend_from_slice(&tracks);
        for index in 0..2 {
            write_id(&mut out, CLUSTER);
            out.push(0xFF);
            let mut cluster_payload = Vec::new();
            push_uint_element(&mut cluster_payload, TIMECODE, (index * 33) as u64).unwrap();
            cluster_payload.extend_from_slice(&simple_block_element(1, 0, 0x80, b"vp9"));
            out.extend_from_slice(&cluster_payload);
        }
        let parsed = demux_mkv(&out).unwrap();
        assert_eq!(parsed.video_packets.len(), 2);

        // TimecodeScale zero and invalid Duration are rejected.
        let mut bad_info = Vec::new();
        push_uint_element(&mut bad_info, TIMECODE_SCALE, 0).unwrap();
        let mut budget = ParseBudget::new();
        assert!(parse_info(
            &bad_info,
            0,
            bad_info.len(),
            &mut budget,
            &mut MkvInfo::new()
        )
        .is_err());
        let mut bad_duration = Vec::new();
        push_float_element(&mut bad_duration, DURATION, f64::NAN).unwrap();
        let mut budget = ParseBudget::new();
        assert!(parse_info(
            &bad_duration,
            0,
            bad_duration.len(),
            &mut budget,
            &mut MkvInfo::new()
        )
        .is_err());
    }

    fn ebml_vint_len(first: u8) -> usize {
        if first & 0x80 != 0 {
            1
        } else if first & 0x40 != 0 {
            2
        } else if first & 0x20 != 0 {
            3
        } else if first & 0x10 != 0 {
            4
        } else if first & 0x08 != 0 {
            5
        } else if first & 0x04 != 0 {
            6
        } else if first & 0x02 != 0 {
            7
        } else {
            8
        }
    }
}
