//! Native MPEG-TS (ISO/IEC 13818-1 transport stream) mux and demux.
//!
//! The muxer writes deterministic 188-byte transport stream packets with a
//! single program (PAT/PMT), PCR in video adaptation fields, PES packets with
//! PTS timestamps (one access unit per PES for H.264/HEVC Annex-B video and
//! one ADTS frame per PES for AAC-LC/HE-AAC v1 audio), and per-PID continuity
//! counters. The demuxer validates sync bytes, packet framing, adaptation
//! fields, continuity counters, PAT/PMT sections with CRC32, PES lengths and
//! timestamps, and bounded elementary stream reassembly. All limits are
//! explicit and malformed or oversized inputs return typed `CodecError`
//! values.

use std::collections::BTreeMap;

use crate::{AudioBuffer, CodecError, ContainerFormat, Frame, MediaInfo};

const TS_PACKET_SIZE: usize = 188;
const NULL_PID: u16 = 0x1FFF;
const PAT_PID: u16 = 0x0000;
/// PMT PID used by the native muxer.
pub(crate) const PMT_PID: u16 = 0x1000;
const VIDEO_PID: u16 = 0x0100;
const AUDIO_PID: u16 = 0x0101;
const PROGRAM_NUMBER: u16 = 1;
const STREAM_TYPE_H264: u8 = 0x1B;
const STREAM_TYPE_HEVC: u8 = 0x24;
const STREAM_TYPE_AAC_ADTS: u8 = 0x0F;
const PTS_HZ: u64 = 90_000;
const MAX_PSI_SECTION_BYTES: usize = 1024;
const MAX_PSI_SECTIONS: usize = 64;
const MAX_PMT_STREAMS: usize = 64;
const AUDIO_ADTS_FRAME_SAMPLES: u64 = 1024;
const ADTS_SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// Maximum MPEG-TS input accepted by the demuxer (256 MiB).
pub const MAX_MPEGTS_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum MPEG-TS output produced by the muxer (1 GiB).
pub const MAX_MPEGTS_OUTPUT_BYTES: usize = 1024 * 1024 * 1024;
/// Maximum number of 188-byte transport packets accepted or produced.
pub const MAX_MPEGTS_PACKETS: usize = 6_000_000;
/// Maximum size of one reassembled PES packet (64 MiB).
pub const MAX_MPEGTS_PES_BYTES: usize = 64 * 1024 * 1024;
/// Maximum reassembled elementary stream size per track (256 MiB).
pub const MAX_MPEGTS_PAYLOAD_BYTES: usize = 256 * 1024 * 1024;
/// Maximum number of ADTS audio frames in one transport stream.
pub const MAX_MPEGTS_AUDIO_FRAMES: usize = 1_000_000;

/// Video codec carried by an MPEG-TS video stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpegTsVideoCodec {
    H264,
    Hevc,
}

impl MpegTsVideoCodec {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }

    const fn stream_type(self) -> u8 {
        match self {
            Self::H264 => STREAM_TYPE_H264,
            Self::Hevc => STREAM_TYPE_HEVC,
        }
    }
}

/// Audio codec carried by an MPEG-TS audio stream (ADTS framing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpegTsAudioCodec {
    AacLc,
    HeAacV1,
}

/// Optional audio track input for MPEG-TS muxing.
#[derive(Clone, Copy, Debug)]
pub struct MpegTsAudio<'a> {
    pub audio: &'a AudioBuffer,
    pub codec: MpegTsAudioCodec,
    /// Target bitrate in kbps. AAC-LC accepts 16..=192 kbps (None uses the
    /// video quality to pick the AAC-LC bitrate); HE-AAC v1 accepts 8..=192
    /// kbps (None defaults to 96 kbps).
    pub bitrate_kbps: Option<u32>,
}

/// Bounds applied by the MPEG-TS demuxer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MpegTsLimits {
    pub max_input_bytes: usize,
    pub max_packets: usize,
    pub max_pes_bytes: usize,
    pub max_payload_bytes: usize,
    pub max_audio_frames: usize,
}

impl Default for MpegTsLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_MPEGTS_INPUT_BYTES,
            max_packets: MAX_MPEGTS_PACKETS,
            max_pes_bytes: MAX_MPEGTS_PES_BYTES,
            max_payload_bytes: MAX_MPEGTS_PAYLOAD_BYTES,
            max_audio_frames: MAX_MPEGTS_AUDIO_FRAMES,
        }
    }
}

/// Demuxed MPEG-TS video track with its reassembled Annex-B elementary stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MpegTsVideoTrack {
    pub pid: u16,
    pub stream_type: u8,
    pub codec: MpegTsVideoCodec,
    pub annex_b: Vec<u8>,
    pub pes_count: usize,
    pub first_pts: Option<u64>,
}

/// Demuxed MPEG-TS audio track with its reassembled ADTS elementary stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MpegTsAudioTrack {
    pub pid: u16,
    pub stream_type: u8,
    pub adts: Vec<u8>,
    pub pes_count: usize,
    pub first_pts: Option<u64>,
}

/// Result of demuxing one MPEG-TS program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MpegTsDemux {
    pub program_number: u16,
    pub pmt_pid: u16,
    pub pcr_pid: u16,
    pub video: Option<MpegTsVideoTrack>,
    pub audio: Option<MpegTsAudioTrack>,
}

struct MuxUnit {
    pts: u64,
    stream_id: u8,
    is_audio: bool,
    payload: Vec<u8>,
}

struct EncodedAudioTrack {
    frames: Vec<Vec<u8>>,
    core_sample_rate: u32,
}

#[derive(Clone, Copy, Debug)]
struct AdtsInfo {
    frame_len: usize,
    sample_rate_index: u8,
    channel_configuration: u8,
    sample_rate: u32,
}

/// Encode RGBA frames as a deterministic MPEG-TS (188-byte packets) with an
/// H.264 or HEVC Annex-B video track and an optional AAC-LC or HE-AAC v1 ADTS
/// audio track.
pub fn encode_mpegts(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    video_codec: MpegTsVideoCodec,
    audio: Option<MpegTsAudio<'_>>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an MPEG-TS stream needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "MPEG-TS frame rate must be greater than zero".to_string(),
        ));
    }
    let (parameter_sets, access_units, sync_samples) = match video_codec {
        MpegTsVideoCodec::H264 => {
            let encoded = crate::h264::encode_h264_access_units(
                frames,
                fps_numerator,
                fps_denominator,
                quality,
            )?;
            (
                encoded.parameter_sets,
                encoded.access_units,
                encoded.sync_samples,
            )
        }
        MpegTsVideoCodec::Hevc => {
            hevc_access_units(frames, fps_numerator, fps_denominator, quality)?
        }
    };
    if access_units.len() != frames.len() {
        return Err(CodecError::Encode(format!(
            "MPEG-TS video encoder produced {} access unit(s) for {} frame(s)",
            access_units.len(),
            frames.len()
        )));
    }
    let mut units: Vec<MuxUnit> =
        Vec::with_capacity(frames.len().saturating_add(64));
    for (index, access_unit) in access_units.into_iter().enumerate() {
        let sample_index = u32::try_from(index + 1)
            .map_err(|_| CodecError::Unsupported("MPEG-TS has too many frames".to_string()))?;
        let is_sync = index == 0 || sync_samples.binary_search(&sample_index).is_ok();
        let mut payload = Vec::new();
        if is_sync {
            payload.extend_from_slice(&parameter_sets);
        }
        payload.extend_from_slice(&access_unit);
        if payload.len() > MAX_MPEGTS_PES_BYTES {
            return Err(CodecError::Unsupported(format!(
                "MPEG-TS video access unit exceeds the {MAX_MPEGTS_PES_BYTES}-byte PES limit"
            )));
        }
        let pts = frame_pts(index as u64, fps_numerator, fps_denominator)?;
        units.push(MuxUnit {
            pts,
            stream_id: 0xE0,
            is_audio: false,
            payload,
        });
    }
    let encoded_audio = match audio {
        Some(audio) => Some(encode_audio_track(audio, quality)?),
        None => None,
    };
    let has_audio = encoded_audio.is_some();
    if let Some(audio_track) = encoded_audio {
        let mut sample_cursor: u64 = 0;
        for frame in audio_track.frames {
            let pts = audio_pts(sample_cursor, audio_track.core_sample_rate)?;
            sample_cursor = sample_cursor
                .checked_add(AUDIO_ADTS_FRAME_SAMPLES)
                .ok_or_else(|| {
                    CodecError::Unsupported("MPEG-TS audio sample position overflows".to_string())
                })?;
            units.push(MuxUnit {
                pts,
                stream_id: 0xC0,
                is_audio: true,
                payload: frame,
            });
        }
    }
    units.sort_by(|left, right| {
        left.pts
            .cmp(&right.pts)
            .then_with(|| left.is_audio.cmp(&right.is_audio))
    });
    let mut out = Vec::new();
    let mut pat_cc = 0u8;
    let mut pmt_cc = 0u8;
    let mut video_cc = 0u8;
    let mut audio_cc = 0u8;
    let pat = build_pat(PROGRAM_NUMBER, PMT_PID);
    write_psi_packet(&mut out, PAT_PID, &mut pat_cc, &pat)?;
    let pmt = build_pmt(PROGRAM_NUMBER, VIDEO_PID, video_codec, has_audio);
    write_psi_packet(&mut out, PMT_PID, &mut pmt_cc, &pmt)?;
    for unit in &units {
        let pes = build_pes_packet(unit.stream_id, unit.pts, &unit.payload)?;
        if unit.is_audio {
            write_pes_packets(&mut out, AUDIO_PID, &mut audio_cc, &pes, None)?;
        } else {
            write_pes_packets(&mut out, VIDEO_PID, &mut video_cc, &pes, Some(unit.pts))?;
        }
    }
    Ok(out)
}

/// Encode RGBA frames as MPEG-TS with an H.264 Annex-B video track and
/// optional ADTS audio.
pub fn encode_h264_mpegts(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<MpegTsAudio<'_>>,
) -> Result<Vec<u8>, CodecError> {
    encode_mpegts(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        MpegTsVideoCodec::H264,
        audio,
    )
}

/// Encode RGBA frames as MPEG-TS with an HEVC Annex-B video track and optional
/// ADTS audio.
pub fn encode_hevc_mpegts(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<MpegTsAudio<'_>>,
) -> Result<Vec<u8>, CodecError> {
    encode_mpegts(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        MpegTsVideoCodec::Hevc,
        audio,
    )
}

fn frame_pts(index: u64, fps_numerator: u32, fps_denominator: u32) -> Result<u64, CodecError> {
    let ticks = u128::from(index)
        .checked_mul(u128::from(PTS_HZ))
        .and_then(|value| value.checked_mul(u128::from(fps_denominator)))
        .ok_or_else(|| CodecError::Unsupported("MPEG-TS timestamp overflows".to_string()))?;
    let pts = ticks / u128::from(fps_numerator);
    u64::try_from(pts)
        .map_err(|_| CodecError::Unsupported("MPEG-TS timestamp overflows".to_string()))
}

fn audio_pts(sample_cursor: u64, sample_rate: u32) -> Result<u64, CodecError> {
    if sample_rate == 0 {
        return Err(CodecError::Encode(
            "MPEG-TS audio sample rate is zero".to_string(),
        ));
    }
    let ticks = u128::from(sample_cursor)
        .checked_mul(u128::from(PTS_HZ))
        .ok_or_else(|| CodecError::Unsupported("MPEG-TS timestamp overflows".to_string()))?;
    let pts = ticks / u128::from(sample_rate);
    u64::try_from(pts)
        .map_err(|_| CodecError::Unsupported("MPEG-TS timestamp overflows".to_string()))
}

fn hevc_access_units(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<(Vec<u8>, Vec<Vec<u8>>, Vec<u32>), CodecError> {
    let encoded =
        crate::hevc::encode_hevc_for_mp4(frames, fps_numerator, fps_denominator, quality)?;
    let mut parameter_sets = Vec::new();
    for nal in [&encoded.vps, &encoded.sps, &encoded.pps] {
        if nal.is_empty() {
            return Err(CodecError::Encode(
                "HEVC encoder emitted an empty parameter set".to_string(),
            ));
        }
        parameter_sets.extend_from_slice(&[0, 0, 0, 1]);
        parameter_sets.extend_from_slice(nal);
    }
    let mut access_units = Vec::with_capacity(encoded.samples.len());
    for sample in &encoded.samples {
        let mut annex_b = Vec::new();
        let mut offset = 0usize;
        while offset < sample.len() {
            let length_end = offset.checked_add(4).ok_or_else(|| {
                CodecError::Encode("HEVC sample offset overflows".to_string())
            })?;
            let length_bytes = sample.get(offset..length_end).ok_or_else(|| {
                CodecError::Encode("truncated HEVC sample NAL length".to_string())
            })?;
            let length = usize::try_from(u32::from_be_bytes([
                length_bytes[0],
                length_bytes[1],
                length_bytes[2],
                length_bytes[3],
            ]))
            .map_err(|_| CodecError::Encode("HEVC NAL length overflows".to_string()))?;
            if length == 0 {
                return Err(CodecError::Encode(
                    "HEVC sample contains an empty NAL".to_string(),
                ));
            }
            let body_end = length_end.checked_add(length).ok_or_else(|| {
                CodecError::Encode("HEVC sample NAL length overflows".to_string())
            })?;
            let body = sample.get(length_end..body_end).ok_or_else(|| {
                CodecError::Encode("truncated HEVC sample NAL".to_string())
            })?;
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(body);
            offset = body_end;
        }
        if annex_b.is_empty() {
            return Err(CodecError::Encode(
                "HEVC encoder emitted an empty access unit".to_string(),
            ));
        }
        access_units.push(annex_b);
    }
    Ok((parameter_sets, access_units, encoded.sync_samples))
}

fn encode_audio_track(audio: MpegTsAudio<'_>, quality: u8) -> Result<EncodedAudioTrack, CodecError> {
    let buffer = audio.audio;
    match audio.codec {
        MpegTsAudioCodec::AacLc => {
            let encoded = match audio.bitrate_kbps {
                Some(kbps) => {
                    let bitrate = kbps.checked_mul(1_000).ok_or_else(|| {
                        CodecError::Encode("AAC bitrate overflows".to_string())
                    })?;
                    crate::aac::encode_aac_with_bitrate(buffer, bitrate)?
                }
                None => crate::aac::encode_aac(buffer, quality)?,
            };
            if encoded.packets.is_empty() {
                return Err(CodecError::Encode(
                    "AAC encoder produced no access units".to_string(),
                ));
            }
            if encoded.packets.len() > MAX_MPEGTS_AUDIO_FRAMES {
                return Err(CodecError::Unsupported(format!(
                    "MPEG-TS audio frame count exceeds the {MAX_MPEGTS_AUDIO_FRAMES}-frame limit"
                )));
            }
            let asc = &encoded.audio_specific_config;
            if asc.len() < 2 {
                return Err(CodecError::Encode(
                    "AAC encoder emitted a short AudioSpecificConfig".to_string(),
                ));
            }
            let aot = asc[0] >> 3;
            if aot != 2 {
                return Err(CodecError::Encode(format!(
                    "AAC-LC encoder emitted unsupported audio object type {aot}"
                )));
            }
            let sample_rate_index = ((asc[0] & 0x07) << 1) | (asc[1] >> 7);
            let channel_configuration = (asc[1] >> 3) & 0x0F;
            if sample_rate_index >= 13 || channel_configuration == 0 || channel_configuration > 6 {
                return Err(CodecError::Encode(
                    "AAC-LC AudioSpecificConfig has an invalid sample rate or channel configuration"
                        .to_string(),
                ));
            }
            let mut frames = Vec::with_capacity(encoded.packets.len());
            for packet in &encoded.packets {
                frames.push(build_adts_frame(
                    1,
                    sample_rate_index,
                    channel_configuration,
                    packet,
                )?);
            }
            Ok(EncodedAudioTrack {
                frames,
                core_sample_rate: encoded.sample_rate,
            })
        }
        MpegTsAudioCodec::HeAacV1 => {
            let kbps = audio.bitrate_kbps.unwrap_or(96);
            let adts = crate::aac::encode_heaac_adts(buffer, kbps)?;
            let (frames, info) = split_adts_frames(&adts, MAX_MPEGTS_AUDIO_FRAMES)
                .map_err(|error| {
                    CodecError::Encode(format!("HE-AAC encoder ADTS framing failed: {error}"))
                })?;
            let frames: Vec<Vec<u8>> = frames.into_iter().map(<[u8]>::to_vec).collect();
            Ok(EncodedAudioTrack {
                frames,
                core_sample_rate: info.sample_rate,
            })
        }
    }
}

fn build_adts_frame(
    profile: u8,
    sample_rate_index: u8,
    channel_configuration: u8,
    payload: &[u8],
) -> Result<Vec<u8>, CodecError> {
    if payload.is_empty() {
        return Err(CodecError::Encode(
            "AAC access unit is empty".to_string(),
        ));
    }
    let frame_len = payload
        .len()
        .checked_add(7)
        .ok_or_else(|| CodecError::Encode("ADTS frame length overflows".to_string()))?;
    if frame_len > 0x1FFF {
        return Err(CodecError::Encode(
            "AAC access unit exceeds the ADTS 13-bit frame length limit".to_string(),
        ));
    }
    let frame_len = frame_len as u16;
    let mut frame = Vec::with_capacity(usize::from(frame_len));
    frame.push(0xFF);
    frame.push(0xF1);
    frame.push(
        ((profile & 0x03) << 6)
            | ((sample_rate_index & 0x0F) << 2)
            | ((channel_configuration >> 2) & 0x01),
    );
    frame.push(((channel_configuration & 0x03) << 6) | (((frame_len >> 11) & 0x03) as u8));
    frame.push(((frame_len >> 3) & 0xFF) as u8);
    frame.push((((frame_len & 0x07) << 5) as u8) | 0x1F);
    frame.push(0xFC);
    frame.extend_from_slice(payload);
    Ok(frame)
}


fn parse_adts_header(bytes: &[u8]) -> Result<AdtsInfo, CodecError> {
    if bytes.len() < 7 {
        return Err(CodecError::Decode(
            "truncated ADTS frame header".to_string(),
        ));
    }
    if bytes[0] != 0xFF || (bytes[1] & 0xF6) != 0xF0 {
        return Err(CodecError::Decode("invalid ADTS sync word or layer".to_string()));
    }
    let sample_rate_index = (bytes[2] >> 2) & 0x0F;
    if sample_rate_index >= 13 {
        return Err(CodecError::Decode(
            "invalid ADTS sampling frequency index".to_string(),
        ));
    }
    let channel_configuration = ((bytes[2] & 0x01) << 2) | (bytes[3] >> 6);
    let frame_len = (u32::from(bytes[3] & 0x03) << 11)
        | (u32::from(bytes[4]) << 3)
        | u32::from(bytes[5] >> 5);
    let header_len = if bytes[1] & 0x01 == 1 { 7usize } else { 9usize };
    let frame_len = frame_len as usize;
    if frame_len < header_len {
        return Err(CodecError::Decode(
            "ADTS frame length is smaller than its header".to_string(),
        ));
    }
    if frame_len > bytes.len() {
        return Err(CodecError::Decode("truncated ADTS frame".to_string()));
    }
    let sample_rate = *ADTS_SAMPLE_RATES
        .get(usize::from(sample_rate_index))
        .ok_or_else(|| CodecError::Decode("invalid ADTS sample rate index".to_string()))?;
    Ok(AdtsInfo {
        frame_len,
        sample_rate_index,
        channel_configuration,
        sample_rate,
    })
}

fn split_adts_frames<'a>(
    bytes: &'a [u8],
    max_frames: usize,
) -> Result<(Vec<&'a [u8]>, AdtsInfo), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("ADTS stream is empty".to_string()));
    }
    let mut frames = Vec::new();
    let mut first: Option<AdtsInfo> = None;
    let mut position = 0usize;
    while position < bytes.len() {
        if bytes.len() - position < 7 {
            return Err(CodecError::Decode(
                "trailing bytes after the last ADTS frame".to_string(),
            ));
        }
        let info = parse_adts_header(&bytes[position..])?;
        if let Some(existing) = first {
            if existing.sample_rate_index != info.sample_rate_index
                || existing.channel_configuration != info.channel_configuration
            {
                return Err(CodecError::Decode(
                    "ADTS stream changes format between frames".to_string(),
                ));
            }
        } else {
            first = Some(info);
        }
        if frames.len() >= max_frames {
            return Err(CodecError::Unsupported(format!(
                "ADTS frame count exceeds the {max_frames}-frame limit"
            )));
        }
        let frame_end = position.checked_add(info.frame_len).ok_or_else(|| {
            CodecError::Unsupported("ADTS frame offset overflows".to_string())
        })?;
        frames.push(&bytes[position..frame_end]);
        position = frame_end;
    }
    let info = first.ok_or_else(|| {
        CodecError::Decode("ADTS stream contains no frames".to_string())
    })?;
    Ok((frames, info))
}

fn mpeg_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            if crc & 0x8000_0000 != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn build_pat(program_number: u16, pmt_pid: u16) -> Vec<u8> {
    let section_length = 5 + 4 + 4;
    let mut section = vec![
        0x00,
        0xB0 | (((section_length >> 8) & 0x0F) as u8),
        (section_length & 0xFF) as u8,
    ];
    section.extend_from_slice(&1u16.to_be_bytes());
    section.push(0xC1);
    section.push(0x00);
    section.push(0x00);
    section.extend_from_slice(&program_number.to_be_bytes());
    section.extend_from_slice(&(0xE000 | (pmt_pid & 0x1FFF)).to_be_bytes());
    let crc = mpeg_crc32(&section);
    section.extend_from_slice(&crc.to_be_bytes());
    section
}

fn push_pmt_stream(section: &mut Vec<u8>, stream_type: u8, pid: u16) {
    section.push(stream_type);
    section.extend_from_slice(&(0xE000 | (pid & 0x1FFF)).to_be_bytes());
    section.extend_from_slice(&0xF000u16.to_be_bytes());
}

fn build_pmt(
    program_number: u16,
    pcr_pid: u16,
    video_codec: MpegTsVideoCodec,
    has_audio: bool,
) -> Vec<u8> {
    let stream_count = if has_audio { 2 } else { 1 };
    let section_length = 5 + 2 + 2 + 5 * stream_count + 4;
    let mut section = vec![
        0x02,
        0xB0 | (((section_length >> 8) & 0x0F) as u8),
        (section_length & 0xFF) as u8,
    ];
    section.extend_from_slice(&program_number.to_be_bytes());
    section.push(0xC1);
    section.push(0x00);
    section.push(0x00);
    section.extend_from_slice(&(0xE000 | (pcr_pid & 0x1FFF)).to_be_bytes());
    section.extend_from_slice(&0xF000u16.to_be_bytes());
    push_pmt_stream(&mut section, video_codec.stream_type(), VIDEO_PID);
    if has_audio {
        push_pmt_stream(&mut section, STREAM_TYPE_AAC_ADTS, AUDIO_PID);
    }
    let crc = mpeg_crc32(&section);
    section.extend_from_slice(&crc.to_be_bytes());
    section
}

fn ensure_output_capacity(out: &[u8]) -> Result<(), CodecError> {
    if out.len() / TS_PACKET_SIZE >= MAX_MPEGTS_PACKETS {
        return Err(CodecError::Unsupported(format!(
            "MPEG-TS packet count exceeds the {MAX_MPEGTS_PACKETS}-packet limit"
        )));
    }
    let next = out
        .len()
        .checked_add(TS_PACKET_SIZE)
        .ok_or_else(|| CodecError::Unsupported("MPEG-TS output size overflows".to_string()))?;
    if next > MAX_MPEGTS_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "MPEG-TS output exceeds the {MAX_MPEGTS_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn write_pcr_bytes(out: &mut Vec<u8>, pcr: u64) {
    let base = pcr & 0x1_FFFF_FFFF;
    let extension: u64 = 0;
    out.push((base >> 25) as u8);
    out.push((base >> 17) as u8);
    out.push((base >> 9) as u8);
    out.push((base >> 1) as u8);
    out.push((((base & 1) << 7) as u8) | 0x7E | (((extension >> 8) & 1) as u8));
    out.push((extension & 0xFF) as u8);
}

fn write_payload_packet(
    out: &mut Vec<u8>,
    pid: u16,
    cc: &mut u8,
    pusi: bool,
    payload: &[u8],
    pcr: Option<u64>,
) -> Result<(), CodecError> {
    if payload.is_empty() || payload.len() > 184 {
        return Err(CodecError::Encode(
            "MPEG-TS packet payload must be between 1 and 184 bytes".to_string(),
        ));
    }
    let pcr_present = pcr.is_some();
    let adaptation_len = if pcr_present {
        let len = 183usize.checked_sub(payload.len()).ok_or_else(|| {
            CodecError::Encode("MPEG-TS payload exceeds PCR packet capacity".to_string())
        })?;
        if len < 7 {
            return Err(CodecError::Encode(
                "MPEG-TS payload exceeds PCR packet capacity".to_string(),
            ));
        }
        Some(len)
    } else if payload.len() < 184 {
        Some(183 - payload.len())
    } else {
        None
    };
    ensure_output_capacity(out)?;
    let packet_start = out.len();
    let afc: u8 = if adaptation_len.is_some() { 3 } else { 1 };
    out.push(0x47);
    out.push(
        (if pusi { 0x40 } else { 0x00 }) | ((pid >> 8) & 0x1F) as u8,
    );
    out.push((pid & 0xFF) as u8);
    out.push((afc << 4) | (*cc & 0x0F));
    if let Some(len) = adaptation_len {
        out.push(len as u8);
        if len > 0 {
            out.push(if pcr_present { 0x10 } else { 0x00 });
            let mut stuffing = len - 1;
            if let Some(pcr) = pcr {
                write_pcr_bytes(out, pcr);
                stuffing -= 6;
            }
            out.resize(out.len() + stuffing, 0xFF);
        }
    }
    out.extend_from_slice(payload);
    debug_assert_eq!(out.len() - packet_start, TS_PACKET_SIZE);
    *cc = (*cc + 1) & 0x0F;
    Ok(())
}

fn write_psi_packet(
    out: &mut Vec<u8>,
    pid: u16,
    cc: &mut u8,
    section: &[u8],
) -> Result<(), CodecError> {
    if section.len() + 1 > 184 {
        return Err(CodecError::Unsupported(
            "MPEG-TS PSI section exceeds one TS packet".to_string(),
        ));
    }
    let mut payload = Vec::with_capacity(184);
    payload.push(0x00);
    payload.extend_from_slice(section);
    payload.resize(184, 0xFF);
    write_payload_packet(out, pid, cc, true, &payload, None)
}

fn encode_pts(pts: u64) -> [u8; 5] {
    let pts = pts & 0x1_FFFF_FFFF;
    [
        ((((pts >> 30) & 0x07) as u8) << 1) | 0x21,
        ((pts >> 22) & 0xFF) as u8,
        ((((pts >> 15) & 0x7F) as u8) << 1) | 0x01,
        ((pts >> 7) & 0xFF) as u8,
        (((pts & 0x7F) as u8) << 1) | 0x01,
    ]
}

fn build_pes_packet(stream_id: u8, pts: u64, payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    if payload.is_empty() {
        return Err(CodecError::Encode(
            "MPEG-TS PES payload is empty".to_string(),
        ));
    }
    let pes_length = payload
        .len()
        .checked_add(8)
        .ok_or_else(|| CodecError::Encode("MPEG-TS PES length overflows".to_string()))?;
    let mut out = Vec::with_capacity(pes_length + 6);
    out.extend_from_slice(&[0x00, 0x00, 0x01, stream_id]);
    if pes_length <= 65_535 {
        out.extend_from_slice(&(pes_length as u16).to_be_bytes());
    } else if (0xE0..=0xEF).contains(&stream_id) {
        out.extend_from_slice(&[0x00, 0x00]);
    } else {
        return Err(CodecError::Unsupported(
            "MPEG-TS audio PES payload exceeds 65535 bytes".to_string(),
        ));
    }
    out.push(0x80);
    out.push(0x80);
    out.push(0x05);
    out.extend_from_slice(&encode_pts(pts));
    out.extend_from_slice(payload);
    Ok(out)
}

fn write_pes_packets(
    out: &mut Vec<u8>,
    pid: u16,
    cc: &mut u8,
    pes: &[u8],
    pcr: Option<u64>,
) -> Result<(), CodecError> {
    let mut offset = 0usize;
    let mut first = true;
    while offset < pes.len() {
        let capacity = if first && pcr.is_some() { 176 } else { 184 };
        let remaining = pes.len() - offset;
        let take = remaining.min(capacity);
        let chunk = &pes[offset..offset + take];
        let pcr_here = if first { pcr } else { None };
        write_payload_packet(out, pid, cc, first, chunk, pcr_here)?;
        offset += take;
        first = false;
    }
    Ok(())
}


struct TsPacketInfo<'a> {
    pid: u16,
    pusi: bool,
    cc: u8,
    payload: Option<&'a [u8]>,
}

fn parse_ts_packet(packet: &[u8]) -> Result<TsPacketInfo<'_>, CodecError> {
    if packet.len() != TS_PACKET_SIZE || packet[0] != 0x47 {
        return Err(CodecError::Decode(
            "MPEG-TS packet is missing sync byte 0x47".to_string(),
        ));
    }
    if packet[1] & 0x80 != 0 {
        return Err(CodecError::Decode(
            "MPEG-TS transport_error_indicator is set".to_string(),
        ));
    }
    if packet[3] & 0xC0 != 0 {
        return Err(CodecError::Unsupported(
            "scrambled MPEG-TS packets are not supported".to_string(),
        ));
    }
    let pusi = packet[1] & 0x40 != 0;
    let pid = (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2]);
    let cc = packet[3] & 0x0F;
    let afc = (packet[3] >> 4) & 0x03;
    match afc {
        0 => Err(CodecError::Decode(
            "MPEG-TS packet uses reserved adaptation_field_control 0".to_string(),
        )),
        1 => Ok(TsPacketInfo {
            pid,
            pusi,
            cc,
            payload: Some(&packet[4..TS_PACKET_SIZE]),
        }),
        2 | 3 => {
            let adaptation_len = usize::from(packet[4]);
            let payload_start = 5usize.checked_add(adaptation_len).ok_or_else(|| {
                CodecError::Decode("MPEG-TS adaptation field length overflows".to_string())
            })?;
            if payload_start > TS_PACKET_SIZE {
                return Err(CodecError::Decode(
                    "MPEG-TS adaptation field exceeds packet".to_string(),
                ));
            }
            validate_adaptation_field(&packet[5..payload_start])?;
            if afc == 2 {
                Ok(TsPacketInfo {
                    pid,
                    pusi,
                    cc,
                    payload: None,
                })
            } else if payload_start < TS_PACKET_SIZE {
                Ok(TsPacketInfo {
                    pid,
                    pusi,
                    cc,
                    payload: Some(&packet[payload_start..TS_PACKET_SIZE]),
                })
            } else {
                Ok(TsPacketInfo {
                    pid,
                    pusi,
                    cc,
                    payload: None,
                })
            }
        }
        _ => Err(CodecError::Decode(
            "MPEG-TS adaptation_field_control is invalid".to_string(),
        )),
    }
}

fn validate_adaptation_field(data: &[u8]) -> Result<(), CodecError> {
    if data.is_empty() {
        return Ok(());
    }
    let flags = data[0];
    let mut offset = 1usize;
    if flags & 0x10 != 0 {
        if data.len() < offset + 6 {
            return Err(CodecError::Decode(
                "MPEG-TS PCR flag is set but the adaptation field is too short".to_string(),
            ));
        }
        offset += 6;
    }
    if flags & 0x08 != 0 {
        if data.len() < offset + 6 {
            return Err(CodecError::Decode(
                "MPEG-TS OPCR flag is set but the adaptation field is too short".to_string(),
            ));
        }
        offset += 6;
    }
    if flags & 0x04 != 0 {
        if data.len() < offset + 1 {
            return Err(CodecError::Decode(
                "MPEG-TS splicing point flag exceeds adaptation field".to_string(),
            ));
        }
        offset += 1;
    }
    for flag in [0x02u8, 0x01u8] {
        if flags & flag != 0 {
            if data.len() < offset + 1 {
                return Err(CodecError::Decode(
                    "MPEG-TS adaptation field extension exceeds packet".to_string(),
                ));
            }
            let len = usize::from(data[offset]);
            offset = offset.checked_add(1).and_then(|v| v.checked_add(len)).ok_or_else(
                || CodecError::Decode("MPEG-TS adaptation field length overflows".to_string()),
            )?;
            if offset > data.len() {
                return Err(CodecError::Decode(
                    "MPEG-TS adaptation field extension exceeds packet".to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_ts_packets(bytes: &[u8], limits: &MpegTsLimits) -> Result<(), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty MPEG-TS input".to_string()));
    }
    if bytes.len() > limits.max_input_bytes {
        return Err(CodecError::Unsupported(format!(
            "MPEG-TS input exceeds the {}-byte limit",
            limits.max_input_bytes
        )));
    }
    if bytes.len() % TS_PACKET_SIZE != 0 {
        return Err(CodecError::Decode(format!(
            "truncated MPEG-TS packet: {} bytes is not a multiple of 188",
            bytes.len()
        )));
    }
    let packet_count = bytes.len() / TS_PACKET_SIZE;
    if packet_count > limits.max_packets {
        return Err(CodecError::Unsupported(format!(
            "MPEG-TS packet count exceeds the {}-packet limit",
            limits.max_packets
        )));
    }
    let mut last_cc: BTreeMap<u16, u8> = BTreeMap::new();
    for (index, packet) in bytes.chunks_exact(TS_PACKET_SIZE).enumerate() {
        let info = parse_ts_packet(packet).map_err(|error| match error {
            CodecError::Decode(message) => {
                CodecError::Decode(format!("MPEG-TS packet {index}: {message}"))
            }
            other => other,
        })?;
        if info.pid == NULL_PID {
            continue;
        }
        let Some(payload) = info.payload else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }
        if let Some(&last) = last_cc.get(&info.pid) {
            let expected = (last + 1) & 0x0F;
            if info.cc != expected {
                return Err(CodecError::Decode(format!(
                    "MPEG-TS continuity counter discontinuity on PID {}: expected {expected}, got {}",
                    info.pid, info.cc
                )));
            }
        }
        last_cc.insert(info.pid, info.cc);
    }
    Ok(())
}

fn psi_append_bytes(
    current: &mut Vec<u8>,
    expected: &mut Option<usize>,
    data: &[u8],
    sections: &mut Vec<Vec<u8>>,
    max_section_bytes: usize,
) -> Result<(), CodecError> {
    let mut rest = data;
    while !rest.is_empty() {
        if expected.is_none() {
            if current.is_empty() && rest[0] == 0xFF {
                break;
            }
            let need = 3usize.saturating_sub(current.len());
            let take = need.min(rest.len());
            current.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if current.len() < 3 {
                break;
            }
            let section_len =
                3 + (((usize::from(current[1]) & 0x0F) << 8) | usize::from(current[2]));
            if section_len > max_section_bytes {
                return Err(CodecError::Unsupported(format!(
                    "MPEG-TS PSI section exceeds the {max_section_bytes}-byte limit"
                )));
            }
            *expected = Some(section_len);
        }
        let Some(target) = *expected else {
            return Err(CodecError::Decode(
                "MPEG-TS PSI section length is missing".to_string(),
            ));
        };
        if current.len() < target {
            let take = (target - current.len()).min(rest.len());
            current.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
        }
        if current.len() == target {
            if sections.len() >= MAX_PSI_SECTIONS {
                return Err(CodecError::Unsupported(
                    "MPEG-TS contains too many PSI sections".to_string(),
                ));
            }
            sections.push(std::mem::take(current));
            *expected = None;
        } else {
            break;
        }
    }
    Ok(())
}

fn collect_psi_sections(
    bytes: &[u8],
    pid: u16,
    max_section_bytes: usize,
) -> Result<Vec<Vec<u8>>, CodecError> {
    let mut sections = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut expected: Option<usize> = None;
    for packet in bytes.chunks_exact(TS_PACKET_SIZE) {
        let info = parse_ts_packet(packet)?;
        if info.pid != pid {
            continue;
        }
        let Some(payload) = info.payload else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }
        if info.pusi {
            let pointer = usize::from(payload[0]);
            let new_start = pointer.checked_add(1).ok_or_else(|| {
                CodecError::Decode("MPEG-TS PSI pointer field overflows".to_string())
            })?;
            if new_start > payload.len() {
                return Err(CodecError::Decode(
                    "MPEG-TS PSI pointer field exceeds TS payload".to_string(),
                ));
            }
            if pointer > 0 {
                if expected.is_none() && current.is_empty() {
                    return Err(CodecError::Decode(
                        "MPEG-TS PSI pointer field has no preceding partial section".to_string(),
                    ));
                }
                psi_append_bytes(
                    &mut current,
                    &mut expected,
                    &payload[1..new_start],
                    &mut sections,
                    max_section_bytes,
                )?;
                if expected.is_some() || !current.is_empty() {
                    return Err(CodecError::Decode(
                        "MPEG-TS PSI pointer field does not complete the previous section"
                            .to_string(),
                    ));
                }
            } else if expected.is_some() || !current.is_empty() {
                return Err(CodecError::Decode(
                    "MPEG-TS PSI section started before the previous section completed"
                        .to_string(),
                ));
            }
            psi_append_bytes(
                &mut current,
                &mut expected,
                &payload[new_start..],
                &mut sections,
                max_section_bytes,
            )?;
        } else {
            if expected.is_none() && current.is_empty() {
                return Err(CodecError::Decode(
                    "MPEG-TS PSI continuation without section start".to_string(),
                ));
            }
            psi_append_bytes(
                &mut current,
                &mut expected,
                payload,
                &mut sections,
                max_section_bytes,
            )?;
        }
    }
    if expected.is_some() || !current.is_empty() {
        return Err(CodecError::Decode(format!(
            "MPEG-TS PSI section on PID {pid} is truncated"
        )));
    }
    Ok(sections)
}

fn validate_psi_section(section: &[u8], expected_table: u8) -> Result<(), CodecError> {
    if section.len() < 12 {
        return Err(CodecError::Decode(
            "truncated MPEG-TS PSI section".to_string(),
        ));
    }
    if section[0] != expected_table {
        return Err(CodecError::Decode(format!(
            "MPEG-TS PSI table_id 0x{:02x} is not the expected 0x{expected_table:02x}",
            section[0]
        )));
    }
    if section[1] & 0x80 == 0 {
        return Err(CodecError::Decode(
            "MPEG-TS PSI section_syntax_indicator is clear".to_string(),
        ));
    }
    if section[1] & 0x40 != 0 {
        return Err(CodecError::Decode(
            "MPEG-TS PSI zero bit is set".to_string(),
        ));
    }
    let section_length =
        ((usize::from(section[1]) & 0x0F) << 8) | usize::from(section[2]);
    if section.len() != 3 + section_length {
        return Err(CodecError::Decode(
            "MPEG-TS PSI section length mismatch".to_string(),
        ));
    }
    if mpeg_crc32(section) != 0 {
        return Err(CodecError::Decode(
            "MPEG-TS PSI CRC32 mismatch".to_string(),
        ));
    }
    Ok(())
}

fn parse_pat(bytes: &[u8]) -> Result<(u16, u16), CodecError> {
    let sections = collect_psi_sections(bytes, PAT_PID, MAX_PSI_SECTION_BYTES)?;
    let mut found_pat = false;
    for section in &sections {
        if section.len() < 12 {
            return Err(CodecError::Decode(
                "truncated MPEG-TS PAT section".to_string(),
            ));
        }
        if section[0] != 0x00 {
            continue;
        }
        validate_psi_section(section, 0x00)?;
        found_pat = true;
        let entries_end = section.len() - 4;
        if entries_end < 8 || entries_end > section.len() {
            return Err(CodecError::Decode(
                "truncated MPEG-TS PAT program table".to_string(),
            ));
        }
        if (entries_end - 8) % 4 != 0 {
            return Err(CodecError::Decode(
                "MPEG-TS PAT program entries are misaligned".to_string(),
            ));
        }
        let mut offset = 8usize;
        while offset + 4 <= entries_end {
            let program_number =
                u16::from_be_bytes([section[offset], section[offset + 1]]);
            let pmt_pid =
                u16::from_be_bytes([section[offset + 2], section[offset + 3]]) & 0x1FFF;
            offset += 4;
            if program_number == 0 {
                continue;
            }
            if pmt_pid == 0 || pmt_pid == NULL_PID {
                return Err(CodecError::Decode(
                    "MPEG-TS PAT has an invalid PMT PID".to_string(),
                ));
            }
            return Ok((program_number, pmt_pid));
        }
    }
    if found_pat {
        Err(CodecError::Decode(
            "MPEG-TS PAT contains no programs".to_string(),
        ))
    } else {
        Err(CodecError::Decode(
            "MPEG-TS PAT section not found".to_string(),
        ))
    }
}

struct PmtStream {
    stream_type: u8,
    pid: u16,
}

fn parse_pmt(
    bytes: &[u8],
    pmt_pid: u16,
    expected_program: u16,
) -> Result<(u16, Vec<PmtStream>), CodecError> {
    let sections = collect_psi_sections(bytes, pmt_pid, MAX_PSI_SECTION_BYTES)?;
    for section in &sections {
        if section.len() < 16 {
            return Err(CodecError::Decode(
                "truncated MPEG-TS PMT section".to_string(),
            ));
        }
        if section[0] != 0x02 {
            continue;
        }
        validate_psi_section(section, 0x02)?;
        let program_number = u16::from_be_bytes([section[3], section[4]]);
        if program_number != expected_program {
            continue;
        }
        let pcr_pid = u16::from_be_bytes([section[8], section[9]]) & 0x1FFF;
        let program_info_length =
            usize::from(u16::from_be_bytes([section[10], section[11]]) & 0x0FFF);
        let entries_end = section.len() - 4;
        let mut offset = 12usize
            .checked_add(program_info_length)
            .ok_or_else(|| CodecError::Decode("MPEG-TS PMT descriptor length overflows".to_string()))?;
        if offset > entries_end {
            return Err(CodecError::Decode(
                "MPEG-TS PMT program_info_length exceeds section".to_string(),
            ));
        }
        let mut streams = Vec::new();
        while offset < entries_end {
            if entries_end - offset < 5 {
                return Err(CodecError::Decode(
                    "truncated MPEG-TS PMT stream entry".to_string(),
                ));
            }
            let stream_type = section[offset];
            let pid = u16::from_be_bytes([section[offset + 1], section[offset + 2]]) & 0x1FFF;
            let es_info_length =
                usize::from(u16::from_be_bytes([section[offset + 3], section[offset + 4]]) & 0x0FFF);
            offset += 5;
            let next = offset.checked_add(es_info_length).ok_or_else(|| {
                CodecError::Decode("MPEG-TS PMT ES info length overflows".to_string())
            })?;
            if next > entries_end {
                return Err(CodecError::Decode(
                    "MPEG-TS PMT ES info length exceeds section".to_string(),
                ));
            }
            offset = next;
            if streams.len() >= MAX_PMT_STREAMS {
                return Err(CodecError::Unsupported(format!(
                    "MPEG-TS PMT has more than {MAX_PMT_STREAMS} streams"
                )));
            }
            streams.push(PmtStream { stream_type, pid });
        }
        return Ok((pcr_pid, streams));
    }
    Err(CodecError::Decode(format!(
        "MPEG-TS PMT section for program {expected_program} not found"
    )))
}


#[derive(Clone, Copy, PartialEq, Eq)]
enum PesKind {
    Video,
    Audio,
}

struct ParsedPes<'a> {
    payload: &'a [u8],
    pts: Option<u64>,
}

fn parse_pes_timestamp(bytes: &[u8], expected_prefix: u8) -> Result<u64, CodecError> {
    if bytes.len() < 5 {
        return Err(CodecError::Decode(
            "truncated PES timestamp".to_string(),
        ));
    }
    if bytes[0] & 0xF0 != expected_prefix
        || bytes[0] & 0x01 != 1
        || bytes[2] & 0x01 != 1
        || bytes[4] & 0x01 != 1
    {
        return Err(CodecError::Decode(
            "PES timestamp marker bits are invalid".to_string(),
        ));
    }
    Ok((u64::from((bytes[0] >> 1) & 0x07) << 30)
        | (u64::from(bytes[1]) << 22)
        | (u64::from((bytes[2] >> 1) & 0x7F) << 15)
        | (u64::from(bytes[3]) << 7)
        | u64::from((bytes[4] >> 1) & 0x7F))
}

fn parse_pes_packet<'a>(pes: &'a [u8], kind: PesKind) -> Result<ParsedPes<'a>, CodecError> {
    if pes.len() < 6 {
        return Err(CodecError::Decode("truncated PES packet".to_string()));
    }
    if pes[0] != 0x00 || pes[1] != 0x00 || pes[2] != 0x01 {
        return Err(CodecError::Decode(
            "PES packet is missing its start code prefix".to_string(),
        ));
    }
    let stream_id = pes[3];
    match kind {
        PesKind::Video => {
            if !(0xE0..=0xEF).contains(&stream_id) {
                return Err(CodecError::Decode(format!(
                    "MPEG-TS video PID has unexpected PES stream_id 0x{stream_id:02x}"
                )));
            }
        }
        PesKind::Audio => {
            if !(0xC0..=0xDF).contains(&stream_id) {
                return Err(CodecError::Decode(format!(
                    "MPEG-TS audio PID has unexpected PES stream_id 0x{stream_id:02x}"
                )));
            }
        }
    }
    let declared_length = u16::from_be_bytes([pes[4], pes[5]]);
    if declared_length != 0 {
        let expected = 6usize
            .checked_add(usize::from(declared_length))
            .ok_or_else(|| CodecError::Decode("PES packet length overflows".to_string()))?;
        if pes.len() != expected {
            return Err(CodecError::Decode(format!(
                "PES packet length mismatch: declared {} bytes, got {} bytes",
                declared_length,
                pes.len().saturating_sub(6)
            )));
        }
    }
    if pes.len() < 9 {
        return Err(CodecError::Decode(
            "truncated PES optional header".to_string(),
        ));
    }
    if pes[6] & 0xC0 != 0x80 {
        return Err(CodecError::Decode(
            "PES optional header marker bits are invalid".to_string(),
        ));
    }
    let pts_dts_flags = (pes[7] >> 6) & 0x03;
    let header_data_length = usize::from(pes[8]);
    let payload_start = 9usize
        .checked_add(header_data_length)
        .ok_or_else(|| CodecError::Decode("PES header_data_length overflows".to_string()))?;
    if payload_start > pes.len() {
        return Err(CodecError::Decode(
            "PES header_data_length exceeds packet length".to_string(),
        ));
    }
    let mut pts = None;
    match pts_dts_flags {
        0 => {}
        2 => {
            if header_data_length < 5 {
                return Err(CodecError::Decode(
                    "PES PTS flag is set but header_data_length is too small".to_string(),
                ));
            }
            pts = Some(parse_pes_timestamp(&pes[9..14], 0x20)?);
        }
        3 => {
            if header_data_length < 10 {
                return Err(CodecError::Decode(
                    "PES PTS/DTS flags are set but header_data_length is too small".to_string(),
                ));
            }
            pts = Some(parse_pes_timestamp(&pes[9..14], 0x20)?);
            let _ = parse_pes_timestamp(&pes[14..19], 0x10)?;
        }
        _ => {
            return Err(CodecError::Decode(
                "PES PTS_DTS_flags uses a reserved value".to_string(),
            ));
        }
    }
    let payload = &pes[payload_start..];
    if payload.is_empty() {
        return Err(CodecError::Decode(
            "PES packet has no elementary payload".to_string(),
        ));
    }
    Ok(ParsedPes { payload, pts })
}

fn demux_pes_stream(
    bytes: &[u8],
    pid: u16,
    kind: PesKind,
    limits: &MpegTsLimits,
) -> Result<(Vec<u8>, usize, Option<u64>), CodecError> {
    let mut elementary = Vec::new();
    let mut pes_count = 0usize;
    let mut first_pts = None;
    let mut current: Option<Vec<u8>> = None;
    let finish = |current: &mut Option<Vec<u8>>,
                  elementary: &mut Vec<u8>,
                  pes_count: &mut usize,
                  first_pts: &mut Option<u64>|
     -> Result<(), CodecError> {
        let Some(pes) = current.take() else {
            return Ok(());
        };
        let parsed = parse_pes_packet(&pes, kind)?;
        *pes_count = pes_count.checked_add(1).ok_or_else(|| {
            CodecError::Unsupported("MPEG-TS PES count overflows".to_string())
        })?;
        if first_pts.is_none() {
            *first_pts = parsed.pts;
        }
        let new_len = elementary
            .len()
            .checked_add(parsed.payload.len())
            .ok_or_else(|| {
                CodecError::Unsupported("MPEG-TS elementary stream size overflows".to_string())
            })?;
        if new_len > limits.max_payload_bytes {
            return Err(CodecError::Unsupported(format!(
                "MPEG-TS elementary stream exceeds the {}-byte limit",
                limits.max_payload_bytes
            )));
        }
        elementary.extend_from_slice(parsed.payload);
        Ok(())
    };
    for packet in bytes.chunks_exact(TS_PACKET_SIZE) {
        let info = parse_ts_packet(packet)?;
        if info.pid != pid {
            continue;
        }
        let Some(payload) = info.payload else {
            continue;
        };
        if payload.is_empty() {
            continue;
        }
        if info.pusi {
            finish(&mut current, &mut elementary, &mut pes_count, &mut first_pts)?;
            if payload.len() > limits.max_pes_bytes {
                return Err(CodecError::Unsupported(format!(
                    "MPEG-TS PES packet exceeds the {}-byte limit",
                    limits.max_pes_bytes
                )));
            }
            current = Some(payload.to_vec());
        } else {
            let Some(buffer) = current.as_mut() else {
                return Err(CodecError::Decode(format!(
                    "MPEG-TS PES continuation without start on PID {pid}"
                )));
            };
            let new_len = buffer.len().checked_add(payload.len()).ok_or_else(|| {
                CodecError::Unsupported("MPEG-TS PES packet size overflows".to_string())
            })?;
            if new_len > limits.max_pes_bytes {
                return Err(CodecError::Unsupported(format!(
                    "MPEG-TS PES packet exceeds the {}-byte limit",
                    limits.max_pes_bytes
                )));
            }
            buffer.extend_from_slice(payload);
        }
    }
    finish(&mut current, &mut elementary, &mut pes_count, &mut first_pts)?;
    if pes_count == 0 {
        return Err(CodecError::Decode(format!(
            "MPEG-TS PID {pid} has no PES packets"
        )));
    }
    Ok((elementary, pes_count, first_pts))
}

/// Demux an MPEG-TS stream with the default limits.
pub fn demux_mpegts(bytes: &[u8]) -> Result<MpegTsDemux, CodecError> {
    demux_mpegts_with_limits(bytes, MpegTsLimits::default())
}

/// Demux an MPEG-TS stream with explicit bounds.
pub fn demux_mpegts_with_limits(
    bytes: &[u8],
    limits: MpegTsLimits,
) -> Result<MpegTsDemux, CodecError> {
    validate_ts_packets(bytes, &limits)?;
    let (program_number, pmt_pid) = parse_pat(bytes)?;
    let (pcr_pid, streams) = parse_pmt(bytes, pmt_pid, program_number)?;
    let mut video_stream = None;
    let mut audio_stream = None;
    for stream in streams {
        match stream.stream_type {
            STREAM_TYPE_H264 if video_stream.is_none() => {
                video_stream = Some((stream.pid, stream.stream_type, MpegTsVideoCodec::H264));
            }
            STREAM_TYPE_HEVC if video_stream.is_none() => {
                video_stream = Some((stream.pid, stream.stream_type, MpegTsVideoCodec::Hevc));
            }
            STREAM_TYPE_AAC_ADTS if audio_stream.is_none() => {
                audio_stream = Some((stream.pid, stream.stream_type));
            }
            _ => {}
        }
    }
    if video_stream.is_none() && audio_stream.is_none() {
        return Err(CodecError::Unsupported(
            "MPEG-TS PMT contains no supported H.264/HEVC video or AAC ADTS audio stream"
                .to_string(),
        ));
    }
    if let (Some((video_pid, _, _)), Some((audio_pid, _))) = (video_stream, audio_stream) {
        if video_pid == audio_pid {
            return Err(CodecError::Decode(
                "MPEG-TS PMT assigns the same PID to video and audio".to_string(),
            ));
        }
    }
    let video = match video_stream {
        Some((pid, stream_type, codec)) => {
            let (annex_b, pes_count, first_pts) =
                demux_pes_stream(bytes, pid, PesKind::Video, &limits)?;
            if annex_b.is_empty() {
                return Err(CodecError::Decode(
                    "MPEG-TS video stream is empty".to_string(),
                ));
            }
            Some(MpegTsVideoTrack {
                pid,
                stream_type,
                codec,
                annex_b,
                pes_count,
                first_pts,
            })
        }
        None => None,
    };
    let audio = match audio_stream {
        Some((pid, stream_type)) => {
            let (adts, pes_count, first_pts) =
                demux_pes_stream(bytes, pid, PesKind::Audio, &limits)?;
            if adts.is_empty() {
                return Err(CodecError::Decode(
                    "MPEG-TS audio stream is empty".to_string(),
                ));
            }
            let _ = split_adts_frames(&adts, limits.max_audio_frames)?;
            Some(MpegTsAudioTrack {
                pid,
                stream_type,
                adts,
                pes_count,
                first_pts,
            })
        }
        None => None,
    };
    Ok(MpegTsDemux {
        program_number,
        pmt_pid,
        pcr_pid,
        video,
        audio,
    })
}

/// Decode an MPEG-TS video track to RGBA frames and its optional ADTS audio
/// track to PCM16.
pub fn decode_mpegts(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let demuxed = demux_mpegts(bytes)?;
    let video = demuxed.video.ok_or_else(|| {
        CodecError::Decode("MPEG-TS contains no supported video stream".to_string())
    })?;
    let frames = match video.codec {
        MpegTsVideoCodec::H264 => crate::h264::decode_h264_annexb(&video.annex_b)?,
        MpegTsVideoCodec::Hevc => crate::hevc::decode_hevc_annexb(&video.annex_b)?,
    };
    let audio = match demuxed.audio {
        Some(audio) => Some(crate::aac::decode_heaac_adts(&audio.adts)?),
        None => None,
    };
    Ok((frames, audio))
}

/// Decode only the optional ADTS audio track from an MPEG-TS stream.
pub fn decode_mpegts_audio(bytes: &[u8]) -> Result<Option<AudioBuffer>, CodecError> {
    let demuxed = demux_mpegts(bytes)?;
    match demuxed.audio {
        Some(audio) => crate::aac::decode_heaac_adts(&audio.adts).map(Some),
        None => Ok(None),
    }
}

/// Heuristic prefix detection for 188-byte MPEG-TS packet streams.
pub(crate) fn looks_like_mpegts(prefix: &[u8]) -> bool {
    if prefix.len() < TS_PACKET_SIZE || prefix[0] != 0x47 {
        return false;
    }
    if prefix[1] & 0x80 != 0 || prefix[3] & 0xC0 != 0 {
        return false;
    }
    let pid = (u16::from(prefix[1] & 0x1F) << 8) | u16::from(prefix[2]);
    let afc = (prefix[3] >> 4) & 0x03;
    if afc == 0 {
        return false;
    }
    if prefix.len() >= TS_PACKET_SIZE * 2 {
        if prefix[TS_PACKET_SIZE] != 0x47 {
            return false;
        }
    } else if pid != PAT_PID {
        return false;
    }
    let full_packets = prefix.len() / TS_PACKET_SIZE;
    for index in 1..full_packets {
        if prefix[index * TS_PACKET_SIZE] != 0x47 {
            return false;
        }
    }
    true
}

/// Probe MPEG-TS metadata without decoding video frames.
pub(crate) fn probe_mpegts(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let demuxed = demux_mpegts(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::MpegTs);
    let mut video_duration = None;
    if let Some(video) = &demuxed.video {
        let video_info = match video.codec {
            MpegTsVideoCodec::H264 => crate::h264::probe_h264(&video.annex_b)?,
            MpegTsVideoCodec::Hevc => crate::hevc::probe_hevc(&video.annex_b)?,
        };
        info.width = video_info.width;
        info.height = video_info.height;
        info.frame_rate = video_info.frame_rate;
        info.frame_count = video_info.frame_count;
        video_duration = video_info.duration_ms;
        info.has_video = true;
        info.video_codec = Some(video.codec.label().to_string());
    }
    let mut audio_duration = None;
    if let Some(audio) = &demuxed.audio {
        let audio_info = crate::aac::probe_heaac_adts(&audio.adts)?;
        info.has_audio = true;
        info.audio_codec = Some("aac".to_string());
        info.audio_sample_rate = audio_info.audio_sample_rate;
        info.audio_channels = audio_info.audio_channels;
        info.audio_sample_frames = audio_info.audio_sample_frames;
        audio_duration = audio_info.audio_duration_ms;
        info.audio_duration_ms = audio_info.audio_duration_ms;
    }
    info.duration_ms = video_duration.or(audio_duration);
    if !info.has_video && !info.has_audio {
        return Err(CodecError::Unsupported(
            "MPEG-TS contains no supported media tracks".to_string(),
        ));
    }
    Ok(info)
}
