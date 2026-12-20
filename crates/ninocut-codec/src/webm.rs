//! Native WebM muxer/demuxer for VP9 or AV1 video and optional Opus audio.
//!
//! This is a deterministic, checked EBML/WebM subset with no external
//! dependencies:
//!
//! * EBML header (`DocType "webm"`, version 4, read version 2), a single
//!   `Segment`, `Info`, `Tracks`, and `Cluster` elements.
//! * Video track `V_VP9` or `V_AV1` (track 1, fixed TrackUID 1; AV1 carries an
//!   `av1C` `CodecPrivate` derived from the encoded sequence header) and
//!   optional audio track `A_OPUS` (track 2, fixed TrackUID 2) with
//!   `OpusHead` `CodecPrivate`, `CodecDelay`, `SeekPreRoll`, and
//!   `DiscardPadding` on the final audio block.
//! * `SimpleBlock` for normal packets and `BlockGroup` only when
//!   `DiscardPadding` is needed. One frame per block; lacing is not emitted.
//! * Timestamps use `TimecodeScale = 1_000_000` (1 ms ticks) and integer
//!   rational rounding. No Cues/SeekHead are emitted; the file is valid WebM.
//!
//! The demuxer accepts known- and unknown-size `Segment` and `Cluster`
//! elements, skips `SeekHead`/`Cues`/`Tags`/`Void`/`CRC-32` (validating
//! CRC-32 length) and unknown known-size elements, and rejects unsupported
//! features with typed errors. Block lacing, BlockAdditions, CodecState,
//! Slices, SilentTracks, invisible/discardable block flags,
//! `ContentEncodings` (encryption/compression), negative `DiscardPadding`,
//! and a `DiscardPadding` on any audio block other than the final one are
//! rejected as `Unsupported`.
//!
//! AV1 support matches `av1.rs`: 8-bit 4:2:0 Main profile (0), non-monochrome,
//! with `av1C` marker/version/reserved/profile/level/tier/bit-depth/subsampling
//! validation and optional configOBU sequence-header consistency checks.

use crate::av1::{
    decode_av1_packets, encode_av1_video, inspect_obu_stream, parse_sequence_header,
    validate_config_obus,
};
use crate::avif::Av1CConfig;
use crate::opus::{
    MAX_OPUS_PACKETS, OPUS_FRAME_SAMPLES, OPUS_PRE_SKIP, OPUS_SAMPLE_RATE, OpusEncoded,
    decode_opus, encode_opus, padding_samples_from_ns, parse_opus_head,
};
use crate::vp9::{MAX_VP9_FRAMES, decode_vp9, encode_vp9};
use crate::{AudioBuffer, CodecError, Frame};

const MAX_WEBM_BYTES: usize = 512 * 1024 * 1024;
const MAX_WEBM_DIMENSION: u32 = 16_384;
const MAX_WEBM_ELEMENTS: usize = 4_000_000;
const MAX_CODEC_PRIVATE_BYTES: usize = 65_536;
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
        "WebM element size exceeds the EBML 56-bit limit".to_string(),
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
            "WebM timestamp divisor is zero".to_string(),
        ));
    }
    let numerator = u128::from(value)
        .checked_mul(u128::from(multiplier))
        .ok_or_else(|| CodecError::Unsupported("WebM timestamp overflows".to_string()))?;
    let denominator = u128::from(divisor);
    let rounded = numerator
        .checked_add(denominator / 2)
        .ok_or_else(|| CodecError::Unsupported("WebM timestamp overflows".to_string()))?
        / denominator;
    u64::try_from(rounded)
        .map_err(|_| CodecError::Unsupported("WebM timestamp exceeds 64 bits".to_string()))
}

fn check_output_size(len: usize) -> Result<(), CodecError> {
    if len > MAX_WEBM_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebM output exceeds the {MAX_WEBM_BYTES} byte native size budget"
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
    push_string_element(&mut body, DOC_TYPE, "webm")?;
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

enum TrackVideoCodec<'a> {
    Vp9,
    Av1 { codec_private: &'a [u8] },
}

fn build_tracks(
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    audio: Option<&OpusEncoded>,
) -> Result<Vec<u8>, CodecError> {
    build_tracks_for(
        width,
        height,
        fps_numerator,
        fps_denominator,
        audio,
        TrackVideoCodec::Vp9,
    )
}

fn build_tracks_for(
    width: u32,
    height: u32,
    fps_numerator: u32,
    fps_denominator: u32,
    audio: Option<&OpusEncoded>,
    video_codec: TrackVideoCodec<'_>,
) -> Result<Vec<u8>, CodecError> {
    let default_duration_ns = scale_round(
        u64::from(fps_denominator),
        1_000_000_000,
        u64::from(fps_numerator),
    )?;
    if default_duration_ns == 0 {
        return Err(CodecError::Unsupported(
            "WebM frame rate exceeds DefaultDuration resolution".to_string(),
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
    match video_codec {
        TrackVideoCodec::Vp9 => {
            push_string_element(&mut video_entry, CODEC_ID, "V_VP9")?;
        }
        TrackVideoCodec::Av1 { codec_private } => {
            push_string_element(&mut video_entry, CODEC_ID, "V_AV1")?;
            write_element(&mut video_entry, CODEC_PRIVATE, codec_private)?;
        }
    }
    push_uint_element(&mut video_entry, DEFAULT_DURATION, default_duration_ns)?;
    write_element(&mut video_entry, VIDEO, &video)?;
    write_element(&mut tracks_body, TRACK_ENTRY, &video_entry)?;

    if let Some(audio) = audio {
        let mut audio_settings = Vec::new();
        push_float_element(
            &mut audio_settings,
            SAMPLING_FREQUENCY,
            f64::from(OPUS_SAMPLE_RATE),
        )?;
        push_uint_element(
            &mut audio_settings,
            CHANNELS,
            u64::from(audio.channels),
        )?;

        let mut audio_entry = Vec::new();
        push_uint_element(&mut audio_entry, TRACK_NUMBER, 2)?;
        push_uint_element(&mut audio_entry, TRACK_UID, 2)?;
        push_uint_element(&mut audio_entry, TRACK_TYPE, TRACK_TYPE_AUDIO)?;
        push_uint_element(&mut audio_entry, FLAG_LACING, 0)?;
        push_string_element(&mut audio_entry, CODEC_ID, "A_OPUS")?;
        write_element(&mut audio_entry, CODEC_PRIVATE, &audio.opus_head)?;
        push_uint_element(&mut audio_entry, CODEC_DELAY, OPUS_CODEC_DELAY_NS)?;
        push_uint_element(&mut audio_entry, SEEK_PRE_ROLL, SEEK_PRE_ROLL_NS)?;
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

#[derive(Clone, Copy)]
enum WebmVideoEncoder {
    Vp9,
    Av1,
}

impl WebmVideoEncoder {
    const fn label(self) -> &'static str {
        match self {
            Self::Vp9 => "VP9",
            Self::Av1 => "AV1",
        }
    }
}

fn encode_webm(
    video_encoder: WebmVideoEncoder,
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<(&AudioBuffer, u8)>,
) -> Result<Vec<u8>, CodecError> {
    let (width, height, video_packets, video_keyframes, codec_private) = match video_encoder {
        WebmVideoEncoder::Vp9 => {
            let video = encode_vp9(frames, fps_numerator, fps_denominator, quality)?;
            (video.width, video.height, video.packets, video.keyframes, None)
        }
        WebmVideoEncoder::Av1 => {
            let video = encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
            let record = video.sequence.av1c_record();
            (
                video.width,
                video.height,
                video.packets,
                video.keyframes,
                Some(record.to_vec()),
            )
        }
    };
    let encoded_audio = match audio {
        Some((buffer, audio_quality)) => Some(encode_opus(buffer, audio_quality)?),
        None => None,
    };
    let frame_count = frames.len();
    let mut blocks: Vec<MuxBlock<'_>> =
        Vec::with_capacity(frame_count + encoded_audio.as_ref().map_or(0, |item| item.packets.len()));
    let denominator_ms = u64::from(fps_denominator)
        .checked_mul(1000)
        .ok_or_else(|| CodecError::Unsupported("WebM frame rate overflows".to_string()))?;
    for index in 0..frame_count {
        let packet = video_packets.get(index).ok_or_else(|| {
            CodecError::Encode(format!(
                "{} packet count mismatch",
                video_encoder.label()
            ))
        })?;
        let keyframe = *video_keyframes.get(index).ok_or_else(|| {
            CodecError::Encode(format!(
                "{} keyframe count mismatch",
                video_encoder.label()
            ))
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
        let last_index = audio.packets.len().saturating_sub(1);
        for (index, packet) in audio.packets.iter().enumerate() {
            let sample_position = (index as u64)
                .checked_mul(OPUS_FRAME_SAMPLES as u64)
                .ok_or_else(|| CodecError::Unsupported("WebM audio timestamp overflows".to_string()))?;
            let timestamp_ms = scale_round(
                sample_position,
                1000,
                u64::from(OPUS_SAMPLE_RATE),
            )?;
            let discard_padding_ns = if index == last_index && audio.discard_padding_ns > 0 {
                Some(i64::try_from(audio.discard_padding_ns).map_err(|_| {
                    CodecError::Unsupported("WebM DiscardPadding overflows".to_string())
                })?)
            } else {
                None
            };
            blocks.push(MuxBlock {
                track_number: 2,
                timestamp_ms,
                keyframe: true,
                data: packet.as_slice(),
                discard_padding_ns,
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
            let relative = block
                .timestamp_ms
                .checked_sub(cluster_time)
                .ok_or_else(|| CodecError::Encode("WebM block timestamp is out of order".to_string()))?;
            let relative = i16::try_from(relative).map_err(|_| {
                CodecError::Encode("WebM block timestamp offset exceeds 16 bits".to_string())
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
    let audio_duration_ms = match &encoded_audio {
        Some(audio) => scale_round(audio.input_samples, 1000, u64::from(OPUS_SAMPLE_RATE))?,
        None => 0,
    };
    let duration_ms = video_duration_ms.max(audio_duration_ms);

    let header = build_ebml_header()?;
    let info = build_info(duration_ms)?;
    let track_codec = match codec_private.as_deref() {
        Some(codec_private) => TrackVideoCodec::Av1 { codec_private },
        None => TrackVideoCodec::Vp9,
    };
    let tracks = build_tracks_for(
        width,
        height,
        fps_numerator,
        fps_denominator,
        encoded_audio.as_ref(),
        track_codec,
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
            .ok_or_else(|| CodecError::Unsupported("WebM output size overflows".to_string()))?,
    )?;
    let mut out = Vec::with_capacity(header.len() + segment_body.len() + 16);
    out.extend_from_slice(&header);
    write_element(&mut out, SEGMENT, &segment_body)?;
    check_output_size(out.len())?;
    Ok(out)
}

/// Encode RGBA frames as a native VP9 WebM (video only).
pub fn encode_vp9_webm(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    encode_webm(
        WebmVideoEncoder::Vp9,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        None,
    )
}

/// Encode RGBA frames as a native VP9 + Opus WebM.
pub fn encode_vp9_opus_webm(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    audio_quality: u8,
) -> Result<Vec<u8>, CodecError> {
    encode_webm(
        WebmVideoEncoder::Vp9,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        Some((audio, audio_quality)),
    )
}

/// Encode RGBA frames as a native AV1 WebM (video only, 8-bit 4:2:0 Main).
pub fn encode_av1_webm(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    encode_webm(
        WebmVideoEncoder::Av1,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        None,
    )
}

/// Encode RGBA frames as a native AV1 + Opus WebM.
pub fn encode_av1_opus_webm(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    audio_quality: u8,
) -> Result<Vec<u8>, CodecError> {
    encode_webm(
        WebmVideoEncoder::Av1,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        Some((audio, audio_quality)),
    )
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
            .ok_or_else(|| CodecError::Unsupported("WebM element count overflows".to_string()))?;
        if self.elements > MAX_WEBM_ELEMENTS {
            return Err(CodecError::Unsupported(
                "WebM element count exceeds the native limit".to_string(),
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
        return Err(CodecError::Decode(format!("truncated WebM {context}")));
    }
    let value = *bytes
        .get(*pos)
        .ok_or_else(|| CodecError::Decode(format!("truncated WebM {context}")))?;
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
        return Err(CodecError::Decode("invalid WebM slice range".to_string()));
    }
    bytes
        .get(start..end)
        .ok_or_else(|| CodecError::Decode("WebM element extends beyond the file".to_string()))
}

fn parse_uint(payload: &[u8], context: &str) -> Result<u64, CodecError> {
    if payload.len() > 8 {
        return Err(CodecError::Decode(format!(
            "WebM {context} unsigned integer is wider than 8 bytes"
        )));
    }
    let mut value = 0u64;
    for byte in payload {
        value = (value << 8) | u64::from(*byte);
    }
    Ok(value)
}

fn check_crc32_length(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() != CRC32_LENGTH {
        return Err(CodecError::Decode(format!(
            "WebM CRC-32 element must be {CRC32_LENGTH} bytes, got {}",
            payload.len()
        )));
    }
    Ok(())
}

fn parse_signed(payload: &[u8], context: &str) -> Result<i64, CodecError> {
    if payload.len() > 8 {
        return Err(CodecError::Decode(format!(
            "WebM {context} signed integer is wider than 8 bytes"
        )));
    }
    let mut raw = 0u64;
    for byte in payload {
        raw = (raw << 8) | u64::from(*byte);
    }
    let bits = payload.len() * 8;
    if bits < 64
        && payload
            .first()
            .is_some_and(|byte| byte & 0x80 != 0)
    {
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
                .map_err(|_| CodecError::Decode(format!("truncated WebM {context} float")))?;
            Ok(f64::from(f32::from_be_bytes(bytes)))
        }
        8 => {
            let bytes: [u8; 8] = payload
                .try_into()
                .map_err(|_| CodecError::Decode(format!("truncated WebM {context} float")))?;
            Ok(f64::from_be_bytes(bytes))
        }
        other => Err(CodecError::Decode(format!(
            "WebM {context} float has invalid width {other}"
        ))),
    }
}

fn parse_string<'a>(payload: &'a [u8], context: &str) -> Result<&'a str, CodecError> {
    std::str::from_utf8(payload)
        .map_err(|_| CodecError::Decode(format!("invalid UTF-8 in WebM {context}")))
}

fn parse_ebml_header(bytes: &[u8], budget: &mut ParseBudget) -> Result<usize, CodecError> {
    if !bytes.starts_with(&EBML_MAGIC) {
        return Err(CodecError::Decode(
            "not an EBML/WebM stream".to_string(),
        ));
    }
    let mut pos = 0usize;
    let header = read_element_header(bytes, &mut pos, bytes.len(), 8)?;
    if header.id != EBML_HEADER {
        return Err(CodecError::Decode(
            "WebM does not start with an EBML header".to_string(),
        ));
    }
    budget.tick()?;
    let end = header
        .end
        .ok_or_else(|| CodecError::Decode("WebM EBML header has unknown size".to_string()))?;
    let mut body_pos = header.body_start;
    let mut doc_type: Option<()> = None;
    while body_pos < end {
        let child = read_element_header(bytes, &mut body_pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM EBML header child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            DOC_TYPE => {
                if doc_type.is_some() {
                    return Err(CodecError::Decode("duplicate WebM DocType".to_string()));
                }
                let text = parse_string(payload, "DocType")?;
                if !text.eq_ignore_ascii_case("webm") && !text.eq_ignore_ascii_case("matroska") {
                    return Err(CodecError::Unsupported(format!(
                        "EBML DocType '{text}' is not supported (expected webm or matroska)"
                    )));
                }
                doc_type = Some(());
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
                        "WebM DocType read version {version} is not supported"
                    )));
                }
            }
            DOC_TYPE_VERSION => {
                let _ = parse_uint(payload, "DocTypeVersion")?;
            }
            CRC32 => check_crc32_length(payload)?,
            _ => {}
        }
        body_pos = child_end;
    }
    if doc_type.is_none() {
        return Err(CodecError::Decode(
            "EBML header has no DocType".to_string(),
        ));
    }
    Ok(end)
}

struct WebmInfo {
    timecode_scale: u64,
    duration_ticks: Option<f64>,
}

impl WebmInfo {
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
    info: &mut WebmInfo,
) -> Result<(), CodecError> {
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM Info child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            TIMECODE_SCALE => {
                let scale = parse_uint(payload, "TimecodeScale")?;
                if scale == 0 {
                    return Err(CodecError::Decode(
                        "WebM TimecodeScale must be greater than zero".to_string(),
                    ));
                }
                info.timecode_scale = scale;
            }
            DURATION => {
                let duration = parse_float(payload, "Duration")?;
                if !duration.is_finite() || duration < 0.0 {
                    return Err(CodecError::Decode(
                        "invalid WebM Duration".to_string(),
                    ));
                }
                info.duration_ticks = Some(duration);
            }
            MUXING_APP | WRITING_APP => {
                let _ = parse_string(payload, "Info string")?;
            }
            _ => {}
        }
        pos = child_end;
    }
    Ok(())
}

enum WebmVideoCodec {
    Vp9,
    Av1 { config: Av1CConfig },
}

impl WebmVideoCodec {
    const fn label(&self) -> &'static str {
        match self {
            Self::Vp9 => "vp9",
            Self::Av1 { .. } => "av1",
        }
    }

    fn config_obus(&self) -> &[u8] {
        match self {
            Self::Vp9 => &[],
            Self::Av1 { config } => &config.config_obus,
        }
    }
}

struct VideoTrackConfig {
    number: u64,
    width: u32,
    height: u32,
    default_duration_ns: Option<u64>,
    codec: WebmVideoCodec,
}

/// Validate a WebM AV1 track av1C record against the supported 8-bit 4:2:0
/// Main-profile video subset and any configOBU sequence header.
fn validate_webm_av1c(
    config: &Av1CConfig,
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    if config.high_bitdepth || config.twelve_bit {
        let bit_depth = if config.twelve_bit { 12 } else { 10 };
        return Err(CodecError::Unsupported(format!(
            "WebM AV1 {bit_depth}-bit video is not supported (only 8-bit)"
        )));
    }
    if config.profile != 0 {
        return Err(CodecError::Unsupported(format!(
            "WebM AV1 profile {} is not supported (only Main profile 0 8-bit 4:2:0)",
            config.profile
        )));
    }
    if config.monochrome {
        return Err(CodecError::Unsupported(
            "monochrome AV1 video in WebM is not supported".to_string(),
        ));
    }
    if !config.subsampling_x || !config.subsampling_y {
        return Err(CodecError::Unsupported(
            "WebM AV1 chroma subsampling other than 4:2:0 is not supported".to_string(),
        ));
    }
    if config.chroma_sample_position > 2 {
        return Err(CodecError::Decode(
            "WebM av1C chroma_sample_position is reserved".to_string(),
        ));
    }
    if (24..=30).contains(&config.level_idx_0) {
        return Err(CodecError::Decode(format!(
            "WebM av1C seq_level_idx_0 {} is reserved",
            config.level_idx_0
        )));
    }
    if config.tier_0 != 0 && config.level_idx_0 <= 7 {
        return Err(CodecError::Decode(
            "WebM av1C seq_tier_0 must be zero for levels below 4.0".to_string(),
        ));
    }
    if let Some(sequence_payload) = validate_config_obus(&config.config_obus)? {
        let sequence = parse_sequence_header(sequence_payload).ok_or_else(|| {
            CodecError::Decode(
                "WebM av1C configOBUs contain an invalid AV1 sequence header".to_string(),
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
                "WebM av1C configOBUs sequence header disagrees with av1C fields".to_string(),
            ));
        }
        if sequence.width > MAX_WEBM_DIMENSION || sequence.height > MAX_WEBM_DIMENSION {
            return Err(CodecError::Unsupported(
                "WebM AV1 sequence dimensions exceed the 16384 pixel limit".to_string(),
            ));
        }
        if sequence.width < width || sequence.height < height {
            return Err(CodecError::Decode(
                "WebM AV1 sequence dimensions are smaller than the track dimensions".to_string(),
            ));
        }
    }
    Ok(())
}

struct AudioTrackConfig {
    number: u64,
    opus_head: Vec<u8>,
    channels: u16,
    sampling_frequency: f64,
}

struct ParsedTracks {
    video: Option<VideoTrackConfig>,
    audio: Option<AudioTrackConfig>,
}

enum ParsedTrack {
    Video(VideoTrackConfig),
    Audio(AudioTrackConfig),
}

struct ParsedAudioInfo {
    channels: u16,
    sampling_frequency: f64,
}

fn parse_video_settings(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<(u32, u32), CodecError> {
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM Video child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            ALPHA_MODE => {
                return Err(CodecError::Unsupported(
                    "WebM video AlphaMode is not supported".to_string(),
                ));
            }
            PIXEL_WIDTH => {
                if width.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM PixelWidth".to_string(),
                    ));
                }
                let value = parse_uint(payload, "PixelWidth")?;
                let value = u32::try_from(value)
                    .map_err(|_| CodecError::Decode("WebM PixelWidth overflows".to_string()))?;
                if value == 0 {
                    return Err(CodecError::Decode(
                        "WebM PixelWidth must be positive".to_string(),
                    ));
                }
                if value > MAX_WEBM_DIMENSION {
                    return Err(CodecError::Unsupported(
                        "WebM video dimensions exceed the 16384 pixel limit".to_string(),
                    ));
                }
                width = Some(value);
            }
            PIXEL_HEIGHT => {
                if height.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM PixelHeight".to_string(),
                    ));
                }
                let value = parse_uint(payload, "PixelHeight")?;
                let value = u32::try_from(value)
                    .map_err(|_| CodecError::Decode("WebM PixelHeight overflows".to_string()))?;
                if value == 0 {
                    return Err(CodecError::Decode(
                        "WebM PixelHeight must be positive".to_string(),
                    ));
                }
                if value > MAX_WEBM_DIMENSION {
                    return Err(CodecError::Unsupported(
                        "WebM video dimensions exceed the 16384 pixel limit".to_string(),
                    ));
                }
                height = Some(value);
            }
            _ => {}
        }
        pos = child_end;
    }
    let width = width.ok_or_else(|| CodecError::Decode("WebM video track has no PixelWidth".to_string()))?;
    let height = height.ok_or_else(|| CodecError::Decode("WebM video track has no PixelHeight".to_string()))?;
    Ok((width, height))
}

fn parse_audio_settings(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedAudioInfo, CodecError> {
    let mut channels: Option<u16> = None;
    let mut sampling_frequency: Option<f64> = None;
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM Audio child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            CHANNELS => {
                if channels.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM Channels".to_string(),
                    ));
                }
                let value = parse_uint(payload, "Channels")?;
                let value = u16::try_from(value)
                    .map_err(|_| CodecError::Decode("WebM Channels overflows".to_string()))?;
                if value == 0 || value > 2 {
                    return Err(CodecError::Unsupported(format!(
                        "WebM Opus channel count {value} is not supported (only 1 or 2)"
                    )));
                }
                channels = Some(value);
            }
            SAMPLING_FREQUENCY => {
                if sampling_frequency.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM SamplingFrequency".to_string(),
                    ));
                }
                let value = parse_float(payload, "SamplingFrequency")?;
                if !value.is_finite() || value <= 0.0 {
                    return Err(CodecError::Decode(
                        "invalid WebM SamplingFrequency".to_string(),
                    ));
                }
                sampling_frequency = Some(value);
            }
            _ => {}
        }
        pos = child_end;
    }
    let sampling_frequency = sampling_frequency.ok_or_else(|| {
        CodecError::Decode("WebM audio track has no SamplingFrequency".to_string())
    })?;
    let channels = channels
        .ok_or_else(|| CodecError::Decode("WebM audio track has no Channels".to_string()))?;
    Ok(ParsedAudioInfo {
        channels,
        sampling_frequency,
    })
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
    let mut audio_settings: Option<ParsedAudioInfo> = None;
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM TrackEntry child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            TRACK_NUMBER => {
                if track_number.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM TrackNumber".to_string(),
                    ));
                }
                track_number = Some(parse_uint(payload, "TrackNumber")?);
            }
            TRACK_TYPE => {
                if track_type.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM TrackType".to_string(),
                    ));
                }
                track_type = Some(parse_uint(payload, "TrackType")?);
            }
            CODEC_ID => {
                if codec_id.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM CodecID".to_string(),
                    ));
                }
                codec_id = Some(parse_string(payload, "CodecID")?.to_string());
            }
            CODEC_PRIVATE => {
                if payload.len() > MAX_CODEC_PRIVATE_BYTES {
                    return Err(CodecError::Decode(
                        "WebM CodecPrivate is too large".to_string(),
                    ));
                }
                if codec_private.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM CodecPrivate".to_string(),
                    ));
                }
                codec_private = Some(payload.to_vec());
            }
            CODEC_DELAY => {
                if codec_delay.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM CodecDelay".to_string(),
                    ));
                }
                codec_delay = Some(parse_uint(payload, "CodecDelay")?);
            }
            SEEK_PRE_ROLL => {
                let _ = parse_uint(payload, "SeekPreRoll")?;
            }
            DEFAULT_DURATION => {
                default_duration_ns = Some(parse_uint(payload, "DefaultDuration")?);
            }
            FLAG_LACING => {
                let value = parse_uint(payload, "FlagLacing")?;
                if value > 1 {
                    return Err(CodecError::Decode(
                        "invalid WebM FlagLacing value".to_string(),
                    ));
                }
            }
            CONTENT_ENCODINGS => {
                return Err(CodecError::Unsupported(
                    "WebM ContentEncodings are not supported".to_string(),
                ));
            }
            VIDEO => {
                if video_settings.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate WebM Video settings".to_string(),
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
                        "duplicate WebM Audio settings".to_string(),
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
                    "WebM TrackEntry element 0x{:X} is not supported",
                    child.id
                )));
            }
            CRC32 => check_crc32_length(payload)?,
            _ => {}
        }
        pos = child_end;
    }
    let track_number = track_number
        .ok_or_else(|| CodecError::Decode("WebM track has no TrackNumber".to_string()))?;
    if track_number == 0 {
        return Err(CodecError::Decode(
            "WebM TrackNumber must be positive".to_string(),
        ));
    }
    let track_type = track_type
        .ok_or_else(|| CodecError::Decode("WebM track has no TrackType".to_string()))?;
    let codec_id = codec_id
        .ok_or_else(|| CodecError::Decode("WebM track has no CodecID".to_string()))?;
    match codec_id.as_str() {
        "V_VP9" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "WebM V_VP9 track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings
                .ok_or_else(|| CodecError::Decode("WebM VP9 track has no Video settings".to_string()))?;
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: WebmVideoCodec::Vp9,
            }))
        }
        "V_AV1" => {
            if track_type != TRACK_TYPE_VIDEO {
                return Err(CodecError::Decode(
                    "WebM V_AV1 track is not a video track".to_string(),
                ));
            }
            let (width, height) = video_settings
                .ok_or_else(|| CodecError::Decode("WebM AV1 track has no Video settings".to_string()))?;
            let codec_private = codec_private.ok_or_else(|| {
                CodecError::Decode(
                    "WebM AV1 track has no CodecPrivate av1C configuration record".to_string(),
                )
            })?;
            let config = Av1CConfig::parse(&codec_private)?;
            validate_webm_av1c(&config, width, height)?;
            Ok(ParsedTrack::Video(VideoTrackConfig {
                number: track_number,
                width,
                height,
                default_duration_ns,
                codec: WebmVideoCodec::Av1 { config },
            }))
        }
        "A_OPUS" => {
            if track_type != TRACK_TYPE_AUDIO {
                return Err(CodecError::Decode(
                    "WebM A_OPUS track is not an audio track".to_string(),
                ));
            }
            let audio = audio_settings
                .ok_or_else(|| CodecError::Decode("WebM Opus track has no Audio settings".to_string()))?;
            let codec_private = codec_private
                .ok_or_else(|| CodecError::Decode("WebM Opus track has no CodecPrivate".to_string()))?;
            let head = parse_opus_head(&codec_private)?;
            if head.channels != audio.channels {
                return Err(CodecError::Decode(
                    "WebM Opus channel count disagrees with OpusHead".to_string(),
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
                            "WebM Opus CodecDelay does not match OpusHead pre-skip".to_string(),
                        ));
                    }
                }
            }
            Ok(ParsedTrack::Audio(AudioTrackConfig {
                number: track_number,
                opus_head: codec_private,
                channels: audio.channels,
                sampling_frequency: audio.sampling_frequency,
            }))
        }
        other => Err(CodecError::Unsupported(format!(
            "WebM codec '{other}' is not supported"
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
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM Tracks child has unknown size".to_string()))?;
        if child.id == TRACK_ENTRY {
            let track = parse_track_entry(bytes, child.body_start, child_end, budget)?;
            let number = match &track {
                ParsedTrack::Video(video) => video.number,
                ParsedTrack::Audio(audio) => audio.number,
            };
            if track_numbers.contains(&number) {
                return Err(CodecError::Decode(
                    "duplicate WebM track number".to_string(),
                ));
            }
            track_numbers.push(number);
            match track {
                ParsedTrack::Video(video) => {
                    if parsed.video.is_some() {
                        return Err(CodecError::Unsupported(
                            "multiple WebM video tracks are not supported".to_string(),
                        ));
                    }
                    parsed.video = Some(video);
                }
                ParsedTrack::Audio(audio) => {
                    if parsed.audio.is_some() {
                        return Err(CodecError::Unsupported(
                            "multiple WebM audio tracks are not supported".to_string(),
                        ));
                    }
                    parsed.audio = Some(audio);
                }
            }
        } else if child.id == CRC32 {
            let payload = slice_range(bytes, child.body_start, child_end)?;
            check_crc32_length(payload)?;
        }
        pos = child_end;
    }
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
            .ok_or_else(|| CodecError::Unsupported("WebM packet data size overflows".to_string()))?;
        if self.stored_bytes > MAX_WEBM_BYTES as u64 {
            return Err(CodecError::Unsupported(
                "WebM packet data exceeds the native size budget".to_string(),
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
        .ok_or_else(|| CodecError::Decode("WebM block has an unknown track number".to_string()))?;
    if track_number == 0 {
        return Err(CodecError::Decode(
            "WebM block has track number zero".to_string(),
        ));
    }
    let header_end = pos
        .checked_add(3)
        .ok_or_else(|| CodecError::Decode("WebM block header overflows".to_string()))?;
    let header = payload
        .get(pos..header_end)
        .ok_or_else(|| CodecError::Decode("truncated WebM block header".to_string()))?;
    let relative = i16::from_be_bytes([header[0], header[1]]);
    let flags = header[2];
    pos = header_end;
    if flags & 0x70 != 0 {
        return Err(CodecError::Decode(
            "WebM block flags reserved bits are set".to_string(),
        ));
    }
    if flags & 0x08 != 0 {
        return Err(CodecError::Unsupported(
            "WebM blocks with invisible (non-presented) frames are not supported".to_string(),
        ));
    }
    if flags & 0x01 != 0 {
        return Err(CodecError::Unsupported(
            "WebM discardable blocks are not supported".to_string(),
        ));
    }
    let lacing = (flags >> 1) & 0x03;
    if lacing != 0 {
        return Err(CodecError::Unsupported(
            "WebM laced blocks are not supported".to_string(),
        ));
    }
    let data = payload
        .get(pos..limit)
        .ok_or_else(|| CodecError::Decode("truncated WebM block payload".to_string()))?;
    if data.is_empty() {
        return Err(CodecError::Decode(
            "WebM block has an empty payload".to_string(),
        ));
    }
    let timestamp = i128::from(cluster_timecode) + i128::from(relative);
    if timestamp < 0 || timestamp > i128::from(i64::MAX) {
        return Err(CodecError::Decode(
            "WebM block timestamp is out of range".to_string(),
        ));
    }
    let timestamp = timestamp as u64;
    if let Some(video) = &tracks.video {
        if video.number == track_number {
            if let Some(padding) = discard_padding_ns {
                if padding != 0 {
                    return Err(CodecError::Unsupported(
                        "WebM video DiscardPadding is not supported".to_string(),
                    ));
                }
            }
            if sink.video_packets.len() >= MAX_VP9_FRAMES {
                return Err(CodecError::Unsupported(
                    "WebM has more than 100000 video packets".to_string(),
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
                        "negative WebM DiscardPadding is not supported".to_string(),
                    ));
                }
            }
            if sink.audio_packets.len() >= MAX_OPUS_PACKETS {
                return Err(CodecError::Unsupported(
                    "WebM has too many audio packets".to_string(),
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
        "WebM block references unknown track {track_number}"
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
    let mut pos = start;
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM BlockGroup child has unknown size".to_string()))?;
        let payload = slice_range(bytes, child.body_start, child_end)?;
        match child.id {
            BLOCK => {
                if block_range.is_some() {
                    return Err(CodecError::Decode(
                        "WebM BlockGroup has multiple Block elements".to_string(),
                    ));
                }
                block_range = Some((child.body_start, child_end));
            }
            DISCARD_PADDING => {
                if discard_padding.is_some() {
                    return Err(CodecError::Decode(
                        "WebM BlockGroup has multiple DiscardPadding elements".to_string(),
                    ));
                }
                discard_padding = Some(parse_signed(payload, "DiscardPadding")?);
            }
            REFERENCE_BLOCK => {
                let _ = parse_signed(payload, "ReferenceBlock")?;
            }
            BLOCK_DURATION => {
                let _ = parse_uint(payload, "BlockDuration")?;
            }
            REFERENCE_PRIORITY => {
                let _ = parse_uint(payload, "ReferencePriority")?;
            }
            CRC32 => check_crc32_length(payload)?,
            BLOCK_ADDITIONS | CODEC_STATE | SLICES | BLOCK_VIRTUAL | REFERENCE_FRAME => {
                return Err(CodecError::Unsupported(format!(
                    "WebM BlockGroup element 0x{:X} is not supported",
                    child.id
                )));
            }
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "WebM BlockGroup child element 0x{:X} is not supported",
                    child.id
                )));
            }
        }
        pos = child_end;
    }
    let (block_start, block_end) = block_range
        .ok_or_else(|| CodecError::Decode("WebM BlockGroup has no Block element".to_string()))?;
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
            "encrypted WebM blocks are not supported".to_string(),
        ));
    }
    let payload = slice_range(bytes, body_start, body_end)?;
    match id {
        TIMECODE => {
            if cluster_timecode.is_some() {
                return Err(CodecError::Decode(
                    "duplicate WebM Cluster Timecode".to_string(),
                ));
            }
            *cluster_timecode = Some(parse_uint(payload, "Cluster Timecode")?);
        }
        SIMPLE_BLOCK => {
            let timecode = cluster_timecode.ok_or_else(|| {
                CodecError::Decode("WebM SimpleBlock appears before Cluster Timecode".to_string())
            })?;
            parse_block_payload(payload, timecode, None, tracks, sink)?;
        }
        BLOCK_GROUP => {
            let timecode = cluster_timecode.ok_or_else(|| {
                CodecError::Decode("WebM BlockGroup appears before Cluster Timecode".to_string())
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
                "WebM SilentTracks are not supported".to_string(),
            ));
        }
        CRC32 => check_crc32_length(payload)?,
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
    while pos < end {
        let child = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        let child_end = child
            .end
            .ok_or_else(|| CodecError::Decode("WebM Cluster child has unknown size".to_string()))?;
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
        pos = child_end;
    }
    if timecode.is_none() {
        return Err(CodecError::Decode(
            "WebM Cluster has no Timecode".to_string(),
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
    let mut timecode: Option<u64> = None;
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
            .ok_or_else(|| CodecError::Decode("WebM Cluster child has unknown size".to_string()))?;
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
        *pos = child_end;
    }
    if timecode.is_none() {
        return Err(CodecError::Decode(
            "WebM Cluster has no Timecode".to_string(),
        ));
    }
    Ok(())
}

struct ParsedWebm {
    width: u32,
    height: u32,
    video_codec: WebmVideoCodec,
    video_packets: Vec<DemuxedVideoPacket>,
    audio: Option<ParsedWebmAudio>,
    timecode_scale: u64,
    duration_ticks: Option<f64>,
    video_default_duration_ns: Option<u64>,
    audio_channels: Option<u16>,
    audio_sample_rate: Option<u32>,
}

struct ParsedWebmAudio {
    opus_head: Vec<u8>,
    packets: Vec<DemuxedAudioPacket>,
}

fn parse_segment(
    bytes: &[u8],
    start: usize,
    end: usize,
    budget: &mut ParseBudget,
) -> Result<ParsedWebm, CodecError> {
    let mut pos = start;
    let mut tracks: Option<ParsedTracks> = None;
    let mut sink = PacketSink::new();
    let mut webm_info = WebmInfo::new();
    while pos < end {
        let element = read_element_header(bytes, &mut pos, end, 8)?;
        budget.tick()?;
        match element.id {
            INFO => {
                let element_end = element
                    .end
                    .ok_or_else(|| CodecError::Decode("WebM Info has unknown size".to_string()))?;
                parse_info(bytes, element.body_start, element_end, budget, &mut webm_info)?;
                pos = element_end;
            }
            TRACKS => {
                let element_end = element
                    .end
                    .ok_or_else(|| CodecError::Decode("WebM Tracks has unknown size".to_string()))?;
                if tracks.is_some() {
                    return Err(CodecError::Decode(
                        "WebM has multiple Tracks elements".to_string(),
                    ));
                }
                tracks = Some(parse_tracks(bytes, element.body_start, element_end, budget)?);
                pos = element_end;
            }
            CLUSTER => {
                let parsed_tracks = tracks.as_ref().ok_or_else(|| {
                    CodecError::Decode("WebM Cluster appears before Tracks".to_string())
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
            SEEK_HEAD | CUES | TAGS | CHAPTERS | ATTACHMENTS | VOID | CRC32 => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "WebM element 0x{:X} has unknown size",
                        element.id
                    ))
                })?;
                if element.id == CRC32 {
                    let payload = slice_range(bytes, element.body_start, element_end)?;
                    check_crc32_length(payload)?;
                }
                pos = element_end;
            }
            _ => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "unknown-size WebM element 0x{:X} is not supported",
                        element.id
                    ))
                })?;
                pos = element_end;
            }
        }
    }
    let tracks = tracks.ok_or_else(|| CodecError::Decode("WebM has no Tracks element".to_string()))?;
    let video = tracks
        .video
        .ok_or_else(|| CodecError::Decode("WebM contains no video track".to_string()))?;
    if sink.video_packets.is_empty() {
        return Err(CodecError::Decode(
            "WebM contains no video packets".to_string(),
        ));
    }
    let video_default_duration_ns = video.default_duration_ns;
    let video_codec = video.codec;
    let audio_channels = tracks.audio.as_ref().map(|track| track.channels);
    let audio_sample_rate = tracks.audio.as_ref().and_then(|track| {
        let frequency = track.sampling_frequency;
        if frequency.is_finite() && frequency >= 1.0 && frequency <= f64::from(u32::MAX) {
            Some(frequency.round() as u32)
        } else {
            None
        }
    });
    let audio = match tracks.audio {
        Some(track) => {
            if sink.audio_packets.is_empty() {
                return Err(CodecError::Decode(
                    "WebM audio track contains no Opus packets".to_string(),
                ));
            }
            Some(ParsedWebmAudio {
                opus_head: track.opus_head,
                packets: sink.audio_packets,
            })
        }
        None => None,
    };
    Ok(ParsedWebm {
        width: video.width,
        height: video.height,
        video_codec,
        video_packets: sink.video_packets,
        audio,
        timecode_scale: webm_info.timecode_scale,
        duration_ticks: webm_info.duration_ticks,
        video_default_duration_ns,
        audio_channels,
        audio_sample_rate,
    })
}

fn demux_webm(bytes: &[u8]) -> Result<ParsedWebm, CodecError> {
    if bytes.len() > MAX_WEBM_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WebM input exceeds the {MAX_WEBM_BYTES} byte native size budget"
        )));
    }
    let mut budget = ParseBudget::new();
    let header_end = parse_ebml_header(bytes, &mut budget)?;
    let mut pos = header_end;
    let mut segment_seen = false;
    let mut parsed: Option<ParsedWebm> = None;
    while pos < bytes.len() {
        let element = read_element_header(bytes, &mut pos, bytes.len(), 8)?;
        budget.tick()?;
        match element.id {
            SEGMENT => {
                if segment_seen {
                    return Err(CodecError::Decode(
                        "WebM contains multiple Segment elements".to_string(),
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
            VOID | CRC32 => {
                let element_end = element
                    .end
                    .ok_or_else(|| CodecError::Decode("WebM top-level element has unknown size".to_string()))?;
                if element.id == CRC32 {
                    let payload = slice_range(bytes, element.body_start, element_end)?;
                    check_crc32_length(payload)?;
                }
                pos = element_end;
            }
            _ => {
                let element_end = element.end.ok_or_else(|| {
                    CodecError::Decode(format!(
                        "unknown-size WebM top-level element 0x{:X} is not supported",
                        element.id
                    ))
                })?;
                pos = element_end;
            }
        }
    }
    parsed.ok_or_else(|| CodecError::Decode("WebM has no Segment element".to_string()))
}

/// Decode a native VP9/AV1 + Opus WebM into RGBA frames and optional 48 kHz
/// PCM16.
pub fn decode_native_webm(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let parsed = demux_webm(bytes)?;
    let frames = match &parsed.video_codec {
        WebmVideoCodec::Vp9 => {
            let mut video_refs: Vec<&[u8]> = Vec::with_capacity(parsed.video_packets.len());
            let mut pts: Vec<i64> = Vec::with_capacity(parsed.video_packets.len());
            for packet in &parsed.video_packets {
                video_refs.push(packet.data.as_slice());
                let timestamp = i64::try_from(packet.timestamp).map_err(|_| {
                    CodecError::Decode("WebM video timestamp exceeds 64 bits".to_string())
                })?;
                pts.push(timestamp);
            }
            decode_vp9(&video_refs, &pts, parsed.width, parsed.height)?
        }
        WebmVideoCodec::Av1 { config } => {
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
                        first_with_config = Vec::with_capacity(
                            config.config_obus.len() + first.data.len(),
                        );
                        first_with_config.extend_from_slice(&config.config_obus);
                        first_with_config.extend_from_slice(&first.data);
                        *slot = first_with_config.as_slice();
                    }
                }
            }
            decode_av1_packets(&video_refs, parsed.width, parsed.height)?
        }
    };
    let audio = match parsed.audio {
        None => None,
        Some(track) => {
            let mut trim_end_samples: Option<usize> = None;
            let last_index = track.packets.len().saturating_sub(1);
            for (index, packet) in track.packets.iter().enumerate() {
                if let Some(padding_ns) = packet.discard_padding_ns {
                    if index != last_index {
                        return Err(CodecError::Unsupported(
                            "WebM DiscardPadding is only supported on the final audio block"
                                .to_string(),
                        ));
                    }
                    if padding_ns < 0 {
                        return Err(CodecError::Unsupported(
                            "negative WebM DiscardPadding is not supported".to_string(),
                        ));
                    }
                    let padding_ns = u64::try_from(padding_ns).map_err(|_| {
                        CodecError::Decode("WebM DiscardPadding overflows".to_string())
                    })?;
                    let samples = padding_samples_from_ns(padding_ns)?;
                    if trim_end_samples.replace(samples).is_some() {
                        return Err(CodecError::Decode(
                            "WebM has multiple final DiscardPadding values".to_string(),
                        ));
                    }
                }
            }
            let mut audio_refs: Vec<&[u8]> = Vec::with_capacity(track.packets.len());
            for packet in &track.packets {
                audio_refs.push(packet.data.as_slice());
            }
            let decoded = decode_opus(&audio_refs, &track.opus_head, trim_end_samples)?;
            Some(decoded)
        }
    };
    Ok((frames, audio))
}

/// Probe a native VP9/AV1 + Opus WebM without decoding frames or audio.
pub(crate) fn probe_webm(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    let parsed = demux_webm(bytes)?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Webm);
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
        if milliseconds.is_finite()
            && milliseconds >= 0.0
            && milliseconds <= u64::MAX as f64
        {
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
    if parsed.audio.is_some() {
        info.has_audio = true;
        info.audio_codec = Some("opus".to_string());
        info.audio_channels = parsed.audio_channels;
        info.audio_sample_rate = parsed.audio_sample_rate;
        info.audio_duration_ms = duration_ms;
    }
    Ok(info)
}

/// Lightweight DocType probe for prefixes starting with the EBML magic.
pub(crate) enum DocTypeProbe {
    Webm,
    Matroska,
    Other,
    Incomplete,
}

/// Inspect a prefix for the EBML header DocType without failing on truncation.
pub(crate) fn probe_ebml_doctype(prefix: &[u8]) -> DocTypeProbe {
    if !prefix.starts_with(&EBML_MAGIC) {
        return DocTypeProbe::Other;
    }
    let mut pos = 0usize;
    let header = match read_element_header(prefix, &mut pos, prefix.len(), 8) {
        Ok(header) => header,
        Err(_) => return DocTypeProbe::Incomplete,
    };
    if header.id != EBML_HEADER {
        return DocTypeProbe::Other;
    }
    let Some(end) = header.end else {
        return DocTypeProbe::Incomplete;
    };
    let mut body_pos = header.body_start;
    while body_pos < end {
        let child_start = body_pos;
        let child = match read_element_header(prefix, &mut body_pos, end, 8) {
            Ok(child) => child,
            Err(_) => return DocTypeProbe::Incomplete,
        };
        if child.id == DOC_TYPE {
            let Some(child_end) = child.end else {
                return DocTypeProbe::Incomplete;
            };
            let Some(payload) = prefix.get(child.body_start..child_end) else {
                return DocTypeProbe::Incomplete;
            };
            return if payload.eq_ignore_ascii_case(b"webm") {
                DocTypeProbe::Webm
            } else if payload.eq_ignore_ascii_case(b"matroska") {
                DocTypeProbe::Matroska
            } else {
                DocTypeProbe::Other
            };
        }
        let Some(child_end) = child.end else {
            return DocTypeProbe::Incomplete;
        };
        body_pos = child_end;
        if body_pos <= child_start {
            return DocTypeProbe::Other;
        }
    }
    DocTypeProbe::Other
}

#[cfg(test)]
mod tests {
    use super::{
        BLOCK, BLOCK_ADDITIONS, BLOCK_GROUP, BLOCK_VIRTUAL, CLUSTER, CODEC_ID, CODEC_PRIVATE,
        CODEC_STATE, CRC32, DEFAULT_DURATION, DISCARD_PADDING, FLAG_LACING, PIXEL_HEIGHT,
        PIXEL_WIDTH, SEGMENT, SILENT_TRACKS, SIMPLE_BLOCK, SLICES, TIMECODE, TRACKS, TRACK_ENTRY,
        TRACK_NUMBER, TRACK_TYPE, TRACK_UID, VIDEO, build_ebml_header, build_info, build_tracks,
        decode_native_webm, demux_webm, encode_av1_opus_webm, encode_av1_webm,
        encode_vp9_opus_webm, encode_vp9_webm, probe_webm, push_signed_element,
        push_string_element, push_uint_element, write_element, write_id, write_vint_size,
    };
    use crate::av1::{encode_av1_video, inspect_obu_stream};
    use crate::opus::encode_opus;
    use crate::vp9::encode_vp9;
    use crate::{AudioBuffer, CodecError, Frame};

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
            let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
            let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
            samples.push((left * 10_000.0).round() as i16);
            if channels == 2 {
                samples.push((right * 10_000.0).round() as i16);
            }
        }
        AudioBuffer::new(48_000, channels, samples).unwrap()
    }

    #[test]
    fn webm_vp9_round_trips_and_is_deterministic() {
        let frame = test_frame(32, 32);
        let frames = [frame.clone(), frame.clone(), frame];
        let first = encode_vp9_webm(&frames, 30, 1, 95).unwrap();
        let second = encode_vp9_webm(&frames, 30, 1, 95).unwrap();
        assert_eq!(first, second, "WebM encoding must be deterministic");
        let (decoded, audio) = decode_native_webm(&first).unwrap();
        assert!(audio.is_none());
        assert_eq!(decoded.len(), 3);
        for frame in &decoded {
            assert_eq!(frame.width(), 32);
            assert_eq!(frame.height(), 32);
        }
        let original = frames[0].rgba();
        let output = decoded[0].rgba();
        for (left, right) in original.chunks_exact(4).zip(output.chunks_exact(4)) {
            for channel in 0..3 {
                assert!(
                    (i32::from(left[channel]) - i32::from(right[channel])).abs() <= 32,
                    "channel mismatch: {left:?} vs {right:?}"
                );
            }
        }
    }

    #[test]
    fn webm_vp9_opus_round_trips_audio_and_video() {
        let frame = test_frame(32, 32);
        let frames = [frame.clone(), frame];
        let audio = test_audio(2, 4800);
        let first = encode_vp9_opus_webm(&frames, 30, 1, 90, &audio, 75).unwrap();
        let second = encode_vp9_opus_webm(&frames, 30, 1, 90, &audio, 75).unwrap();
        assert_eq!(first, second, "WebM encoding must be deterministic");
        let (decoded_frames, decoded_audio) = decode_native_webm(&first).unwrap();
        assert_eq!(decoded_frames.len(), 2);
        let decoded_audio = decoded_audio.unwrap();
        assert_eq!(decoded_audio.sample_rate(), 48_000);
        assert_eq!(decoded_audio.channels(), 2);
        assert_eq!(decoded_audio.samples().len(), audio.samples().len());
        assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));
    }

    #[test]
    fn webm_round_trips_mono_short_audio() {
        let frame = test_frame(16, 16);
        let audio = test_audio(1, 649);
        let bytes = encode_vp9_opus_webm(&[frame], 24, 1, 90, &audio, 60).unwrap();
        let (frames, decoded) = decode_native_webm(&bytes).unwrap();
        assert_eq!(frames.len(), 1);
        let decoded = decoded.unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.samples().len(), audio.samples().len());
    }

    #[test]
    fn webm_decodes_unknown_size_segment_and_cluster() {
        let frame = test_frame(32, 32);
        let video = encode_vp9(&[frame.clone(), frame.clone()], 30, 1, 90).unwrap();
        let header = build_ebml_header().unwrap();
        let info = build_info(34).unwrap();
        let tracks = build_tracks(32, 32, 30, 1, None).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&header);
        write_id(&mut out, SEGMENT);
        out.push(0xFF); // unknown-size Segment extends to EOF
        out.extend_from_slice(&info);
        out.extend_from_slice(&tracks);
        for (index, packet) in video.packets.iter().enumerate() {
            write_id(&mut out, CLUSTER);
            out.push(0xFF); // unknown-size Cluster ends at the next Cluster
            let mut cluster_payload = Vec::new();
            push_uint_element(&mut cluster_payload, TIMECODE, (index * 33) as u64).unwrap();
            let mut block = Vec::new();
            super::write_vint_size(&mut block, 1).unwrap();
            block.extend_from_slice(&0i16.to_be_bytes());
            block.push(if video.keyframes[index] { 0x80 } else { 0x00 });
            block.extend_from_slice(packet);
            write_element(&mut cluster_payload, SIMPLE_BLOCK, &block).unwrap();
            out.extend_from_slice(&cluster_payload);
        }
        let (frames, audio) = decode_native_webm(&out).unwrap();
        assert!(audio.is_none());
        assert_eq!(frames.len(), 2);
    }

    #[test]
    fn webm_rejects_truncated_and_malformed_inputs() {
        let frame = test_frame(32, 32);
        let audio = test_audio(1, 960);
        let bytes = encode_vp9_opus_webm(&[frame], 30, 1, 85, &audio, 60).unwrap();

        assert!(decode_native_webm(&[]).is_err());
        assert!(decode_native_webm(&[0x1A, 0x45, 0xDF, 0xA3]).is_err());
        let truncated = &bytes[..bytes.len() / 2];
        assert!(decode_native_webm(truncated).is_err());

        let mut bad_doctype = bytes.clone();
        let doc_pos = bad_doctype
            .windows(4)
            .position(|window| window == b"webm")
            .unwrap();
        bad_doctype[doc_pos..doc_pos + 4].copy_from_slice(b"mkv!");
        let error = decode_native_webm(&bad_doctype).unwrap_err();
        assert!(matches!(error, CodecError::Unsupported(_)));

        let mut bad_codec = bytes.clone();
        let codec_pos = bad_codec
            .windows(5)
            .position(|window| window == b"V_VP9")
            .unwrap();
        bad_codec[codec_pos..codec_pos + 5].copy_from_slice(b"V_VP8");
        let error = decode_native_webm(&bad_codec).unwrap_err();
        assert!(matches!(error, CodecError::Unsupported(_)));

        let mut bad_opus = bytes.clone();
        let head_pos = bad_opus
            .windows(8)
            .position(|window| window == b"OpusHead")
            .unwrap();
        bad_opus[head_pos] = b'X';
        assert!(decode_native_webm(&bad_opus).is_err());
    }

    #[test]
    fn webm_rejects_oversized_and_garbage_elements() {
        // EBML header declaring a 4096-byte body in an 8-byte VINT that exceeds the file.
        let oversized = [
            0x1A, 0x45, 0xDF, 0xA3, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00,
        ];
        assert!(decode_native_webm(&oversized).is_err());
        let garbage = [0x1A, 0x45, 0xDF, 0xA3, 0xFF, 0xFF, 0x00];
        assert!(decode_native_webm(&garbage).is_err());
    }

    #[test]
    fn webm_writer_encodes_block_groups_and_discard_padding() {
        let audio = test_audio(2, 2400);
        let encoded = encode_opus(&audio, 70).unwrap();
        assert!(encoded.discard_padding_ns > 0);
        assert_eq!(encoded.packets.len(), 3);
        let frame = test_frame(16, 16);
        let bytes = encode_vp9_opus_webm(&[frame], 30, 1, 80, &audio, 70).unwrap();
        let discard = [(DISCARD_PADDING >> 8) as u8, DISCARD_PADDING as u8];
        assert!(bytes
            .windows(discard.len())
            .any(|window| window == discard));
        let (frames, decoded) = decode_native_webm(&bytes).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(decoded.unwrap().samples().len(), audio.samples().len());
        // Exercise the signed integer writer directly with a negative reference value.
        let mut out = Vec::new();
        push_signed_element(&mut out, DISCARD_PADDING, -2_400_000).unwrap();
        assert!(!out.is_empty());
    }

    fn raw_webm_cluster(
        codec_id: &str,
        codec_private: Option<&[u8]>,
        cluster_children: &[u8],
    ) -> Vec<u8> {
        let header = build_ebml_header().unwrap();
        let info = build_info(33).unwrap();
        let mut video = Vec::new();
        push_uint_element(&mut video, PIXEL_WIDTH, 16).unwrap();
        push_uint_element(&mut video, PIXEL_HEIGHT, 16).unwrap();
        let mut video_entry = Vec::new();
        push_uint_element(&mut video_entry, TRACK_NUMBER, 1).unwrap();
        push_uint_element(&mut video_entry, TRACK_UID, 1).unwrap();
        push_uint_element(&mut video_entry, TRACK_TYPE, 1).unwrap();
        push_uint_element(&mut video_entry, FLAG_LACING, 0).unwrap();
        push_string_element(&mut video_entry, CODEC_ID, codec_id).unwrap();
        if let Some(private) = codec_private {
            write_element(&mut video_entry, CODEC_PRIVATE, private).unwrap();
        }
        push_uint_element(&mut video_entry, DEFAULT_DURATION, 33_333_333).unwrap();
        write_element(&mut video_entry, VIDEO, &video).unwrap();
        let mut tracks_body = Vec::new();
        write_element(&mut tracks_body, TRACK_ENTRY, &video_entry).unwrap();
        let mut tracks = Vec::new();
        write_element(&mut tracks, TRACKS, &tracks_body).unwrap();
        let mut cluster_payload = Vec::new();
        push_uint_element(&mut cluster_payload, TIMECODE, 0).unwrap();
        cluster_payload.extend_from_slice(cluster_children);
        let mut cluster = Vec::new();
        write_element(&mut cluster, CLUSTER, &cluster_payload).unwrap();
        let mut segment_body = Vec::new();
        segment_body.extend_from_slice(&info);
        segment_body.extend_from_slice(&tracks);
        segment_body.extend_from_slice(&cluster);
        let mut out = Vec::new();
        out.extend_from_slice(&header);
        write_element(&mut out, SEGMENT, &segment_body).unwrap();
        out
    }

    fn simple_block(flags: u8, data: &[u8]) -> Vec<u8> {
        let mut block = Vec::new();
        write_vint_size(&mut block, 1).unwrap();
        block.extend_from_slice(&0i16.to_be_bytes());
        block.push(flags);
        block.extend_from_slice(data);
        let mut out = Vec::new();
        write_element(&mut out, SIMPLE_BLOCK, &block).unwrap();
        out
    }

    fn av1_sequence_header_obu(profile: u32, level: u32) -> Vec<u8> {
        let mut bits: Vec<u8> = Vec::new();
        let mut push = |value: u32, count: u32| {
            for shift in (0..count).rev() {
                bits.push(((value >> shift) & 1) as u8);
            }
        };
        push(profile, 3);
        push(1, 1); // still_picture
        push(1, 1); // reduced_still_picture_header
        push(level, 5);
        push(3, 4); // frame_width_bits_minus_1
        push(3, 4); // frame_height_bits_minus_1
        push(15, 4); // max_frame_width_minus_1 (16)
        push(15, 4); // max_frame_height_minus_1 (16)
        for _ in 0..6 {
            push(0, 1);
        }
        push(0, 1); // high_bitdepth
        push(0, 1); // monochrome
        push(0, 1); // color_description_present_flag
        push(0, 1); // color_range
        push(0, 2); // chroma_sample_position
        push(0, 1); // separate_uv_delta_q
        push(0, 1); // film_grain_params_present
        while bits.len() % 8 != 0 {
            bits.push(0);
        }
        let mut payload = Vec::new();
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for bit in chunk {
                byte = (byte << 1) | *bit;
            }
            payload.push(byte);
        }
        let mut obu = vec![0x0A, payload.len() as u8];
        obu.extend_from_slice(&payload);
        obu
    }

    #[test]
    fn webm_av1_round_trips_and_strict_av1c_validation() {
        let frame = test_frame(17, 9);
        let frames = [frame.clone(), frame];
        let bytes = encode_av1_webm(&frames, 24, 1, 85).unwrap();
        let (decoded, audio) = decode_native_webm(&bytes).unwrap();
        assert!(audio.is_none());
        assert_eq!(decoded.len(), 2);
        let info = probe_webm(&bytes).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("av1"));
        assert_eq!((info.width, info.height), (Some(17), Some(9)));
        assert_eq!(info.frame_count, Some(2));
        assert_eq!(info.frame_rate, Some((24, 1)));

        let missing = raw_webm_cluster("V_AV1", None, &simple_block(0x80, b"x"));
        assert!(matches!(
            demux_webm(&missing).err().expect("demux error"),
            CodecError::Decode(_)
        ));
        let short = raw_webm_cluster("V_AV1", Some(&[0x81, 0x08, 0x0C]), &simple_block(0x80, b"x"));
        assert!(matches!(
            demux_webm(&short).err().expect("demux error"),
            CodecError::Decode(_)
        ));

        let record = [0x81u8, 0x08, 0x0C, 0x00];
        let matching_obu = av1_sequence_header_obu(0, 8);
        let mut matching_private = record.to_vec();
        matching_private.extend_from_slice(&matching_obu);
        let matching = raw_webm_cluster(
            "V_AV1",
            Some(&matching_private),
            &simple_block(0x80, b"x"),
        );
        assert!(demux_webm(&matching).is_ok());

        let mut mismatched_private = record.to_vec();
        mismatched_private.extend_from_slice(&av1_sequence_header_obu(0, 9));
        let mismatched = raw_webm_cluster(
            "V_AV1",
            Some(&mismatched_private),
            &simple_block(0x80, b"x"),
        );
        assert!(matches!(
            demux_webm(&mismatched).err().expect("demux error"),
            CodecError::Decode(_)
        ));

        let mut disallowed_obu = record.to_vec();
        disallowed_obu.extend_from_slice(&[0x12, 0x00]); // Temporal Delimiter OBU
        let disallowed = raw_webm_cluster(
            "V_AV1",
            Some(&disallowed_obu),
            &simple_block(0x80, b"x"),
        );
        assert!(matches!(
            demux_webm(&disallowed).err().expect("demux error"),
            CodecError::Unsupported(_)
        ));

        // configOBUs with the real encoded sequence header must match av1C and
        // decode (even when the sequence header is also in-band).
        let video = encode_av1_video(&frames, 24, 1, 85).unwrap();
        let record = video.sequence.av1c_record();
        let packet = video.packets[0].as_slice();
        let info = inspect_obu_stream(packet).unwrap();
        let sequence_payload = info.sequence_header.expect("sequence header");
        let mut config_obus = vec![0x0A];
        let mut length = sequence_payload.len();
        loop {
            let mut byte = (length & 0x7F) as u8;
            length >>= 7;
            if length != 0 {
                byte |= 0x80;
            }
            config_obus.push(byte);
            if length == 0 {
                break;
            }
        }
        config_obus.extend_from_slice(sequence_payload);
        let mut private = record.to_vec();
        private.extend_from_slice(&config_obus);
        let with_config = raw_webm_cluster("V_AV1", Some(&private), &simple_block(0x80, packet));
        let (frames_with_config, audio) = decode_native_webm(&with_config).unwrap();
        assert!(audio.is_none());
        assert_eq!(frames_with_config.len(), 1);

        let mut mismatched_record = record;
        mismatched_record[1] = (mismatched_record[1] & 0xE0) | 8;
        let mut bad_private = mismatched_record.to_vec();
        bad_private.extend_from_slice(&config_obus);
        let mismatch = raw_webm_cluster("V_AV1", Some(&bad_private), &simple_block(0x80, packet));
        assert!(matches!(
            demux_webm(&mismatch).err().expect("demux error"),
            CodecError::Decode(_)
        ));
    }

    #[test]
    fn webm_av1_rejects_unsupported_blocks_and_bounds() {
        let record = [0x81u8, 0x08, 0x0C, 0x00];
        let packet = b"payload";
        let check_unsupported = |children: Vec<u8>| {
            let bytes = raw_webm_cluster("V_AV1", Some(&record), &children);
            let error = demux_webm(&bytes).err().expect("demux error");
            assert!(
                matches!(error, CodecError::Unsupported(_)),
                "expected unsupported, got {error:?}"
            );
        };
        check_unsupported(simple_block(0x82, packet)); // lacing
        check_unsupported(simple_block(0x88, packet)); // invisible frame flag
        check_unsupported(simple_block(0x81, packet)); // discardable flag
        let error = demux_webm(&raw_webm_cluster(
            "V_AV1",
            Some(&record),
            &simple_block(0x90, packet),
        ))
        .err().expect("demux error");
        assert!(matches!(error, CodecError::Decode(_))); // reserved flag bit

        // BlockGroup with Block + unsupported children.
        let block_payload = {
            let mut block = Vec::new();
            write_vint_size(&mut block, 1).unwrap();
            block.extend_from_slice(&0i16.to_be_bytes());
            block.push(0x80);
            block.extend_from_slice(packet);
            block
        };
        let mut block_element = Vec::new();
        write_element(&mut block_element, BLOCK, &block_payload).unwrap();
        for (id, payload) in [
            (BLOCK_ADDITIONS, &[][..]),
            (CODEC_STATE, &[][..]),
            (SLICES, &[][..]),
            (BLOCK_VIRTUAL, &[][..]),
        ] {
            let mut group_payload = block_element.clone();
            write_element(&mut group_payload, id, payload).unwrap();
            let mut children = Vec::new();
            write_element(&mut children, BLOCK_GROUP, &group_payload).unwrap();
            let bytes = raw_webm_cluster("V_AV1", Some(&record), &children);
            assert!(matches!(
                demux_webm(&bytes).err().expect("demux error"),
                CodecError::Unsupported(_)
            ));
        }
        let mut unknown_payload = block_element.clone();
        write_element(&mut unknown_payload, 0x4DBB, b"").unwrap(); // unknown BlockGroup child id
        let mut children = Vec::new();
        write_element(&mut children, BLOCK_GROUP, &unknown_payload).unwrap();
        let bytes = raw_webm_cluster("V_AV1", Some(&record), &children);
        assert!(matches!(
            demux_webm(&bytes).err().expect("demux error"),
            CodecError::Unsupported(_)
        ));

        // SilentTracks and malformed CRC-32 sizes are rejected.
        let mut children = Vec::new();
        write_element(&mut children, SILENT_TRACKS, b"").unwrap();
        children.extend_from_slice(&simple_block(0x80, packet));
        let bytes = raw_webm_cluster("V_AV1", Some(&record), &children);
        assert!(matches!(
            demux_webm(&bytes).err().expect("demux error"),
            CodecError::Unsupported(_)
        ));
        for crc_length in [0usize, 3, 5] {
            let mut children = Vec::new();
            write_element(&mut children, CRC32, &vec![0u8; crc_length]).unwrap();
            children.extend_from_slice(&simple_block(0x80, packet));
            let bytes = raw_webm_cluster("V_AV1", Some(&record), &children);
            assert!(matches!(
                demux_webm(&bytes).err().expect("demux error"),
                CodecError::Decode(_)
            ));
        }

        // A block declared to extend past the cluster/file is truncated.
        let mut declared = simple_block(0x80, packet);
        declared[1] = 0xFF; // huge VINT size for the block payload
        let bytes = raw_webm_cluster("V_AV1", Some(&record), &declared);
        assert!(matches!(
            demux_webm(&bytes).err().expect("demux error"),
            CodecError::Decode(_)
        ));
    }

    #[test]
    fn webm_av1_opus_round_trips_audio_and_probe() {
        let frame = test_frame(32, 32);
        let frames = [frame.clone(), frame];
        let audio = test_audio(2, 2_400);
        let first = encode_av1_opus_webm(&frames, 30, 1, 90, &audio, 70).unwrap();
        let second = encode_av1_opus_webm(&frames, 30, 1, 90, &audio, 70).unwrap();
        assert_eq!(first, second);
        let (decoded_frames, decoded_audio) = decode_native_webm(&first).unwrap();
        assert_eq!(decoded_frames.len(), 2);
        assert_eq!(decoded_audio.unwrap().samples().len(), audio.samples().len());
        let info = probe_webm(&first).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("av1"));
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!(info.frame_count, Some(2));
    }
}
