//! Native Flash Video (FLV) container mux and demux.
//!
//! The muxer writes deterministic FLV version 1 files with a strict 9-byte
//! header, PreviousTagSize0 = 0, an optional onMetaData AMF0 script tag, an
//! AVC/H.264 video track (codec id 7: AVCPacketType 0 avcC sequence header,
//! one length-prefixed AVCC access unit per video tag with AVCPacketType 1,
//! and AVCPacketType 2 end-of-sequence), and an optional AAC track (codec id
//! 10: AACPacketType 0 AudioSpecificConfig and raw AAC-LC or HE-AAC v1 access
//! units with AACPacketType 1).
//!
//! The demuxer validates the signature, version, flags, data offset,
//! PreviousTagSize0, tag headers and sizes, 24-bit plus extended 32-bit
//! timestamps, stream id 0, exact PreviousTagSize values, bounded AMF0 script
//! metadata, sequence-header ordering, AVCC NAL lengths, AAC
//! AudioSpecificConfig compatibility, and all configured byte/tag/frame
//! limits. Encrypted metadata, unsupported codecs/tags/packet types, and
//! malformed or truncated files return typed CodecError values.
//!
//! Honest limits: H.264 Constrained Baseline 8-bit 4:2:0 video only (no VP6,
//! VP8, VP9, AV1, or Sorenson), AAC-LC (1-6 channels) or HE-AAC v1
//! (mono/stereo) audio only (no MP3, Nellymoser, or Speex), no script-tag
//! editing beyond deterministic onMetaData write/read-skip, and no subtitles
//! or encryption.

use crate::h264::{
    avcc_sample_to_annex_b, build_avcc, build_dimension_sei, encode_h264, inject_vui_timing,
    parse_avc_config, H264Encoded,
};
use crate::{AudioBuffer, CodecError, ContainerFormat, Frame, MediaInfo};

const FLV_HEADER_BYTES: usize = 9;
const FLV_PREVIOUS_TAG_SIZE0_BYTES: usize = 4;
const FLV_TAG_HEADER_BYTES: usize = 11;
const FLV_PREVIOUS_TAG_SIZE_BYTES: usize = 4;
const FLV_TAG_TYPE_AUDIO: u8 = 8;
const FLV_TAG_TYPE_VIDEO: u8 = 9;
const FLV_TAG_TYPE_SCRIPT: u8 = 18;
const FLV_FLAG_VIDEO: u8 = 0x01;
const FLV_FLAG_AUDIO: u8 = 0x04;
const FLV_VIDEO_CODEC_AVC: u8 = 7;
const FLV_AUDIO_CODEC_AAC: u8 = 10;
const FLV_AVC_SEQUENCE_HEADER: u8 = 0;
const FLV_AVC_NALU: u8 = 1;
const FLV_AVC_END_OF_SEQUENCE: u8 = 2;
const FLV_AAC_SEQUENCE_HEADER: u8 = 0;
const FLV_AAC_RAW: u8 = 1;
const FLV_AAC_HEADER: u8 = 0xAF;
const MAX_FLV_TAG_DATA_SIZE: u32 = 0xFF_FFFF;
const MAX_FLV_NALS: usize = 2_000_000;
const MAX_FLV_AMF_ENTRIES: usize = 4096;
const MAX_FLV_AMF_DEPTH: usize = 16;
const MAX_FLV_H264_BITSTREAM_BYTES: u64 = 1024 * 1024 * 1024;
const AAC_LC_SAMPLES_PER_FRAME: u64 = 1024;
const HE_AAC_SAMPLES_PER_FRAME: u64 = 2048;

/// Maximum FLV input accepted by the demuxer (512 MiB).
pub const MAX_FLV_INPUT_BYTES: usize = 512 * 1024 * 1024;
/// Maximum FLV output produced by the muxer (256 MiB).
pub const MAX_FLV_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum number of FLV tags accepted by the demuxer or emitted by the muxer.
pub const MAX_FLV_TAGS: usize = 1_000_000;
/// Maximum payload size of one FLV tag (24-bit DataSize field).
pub const MAX_FLV_TAG_BYTES: usize = 0x00FF_FFFF;
/// Maximum H.264 video frames in one FLV stream.
pub const MAX_FLV_VIDEO_FRAMES: usize = 100_000;
/// Maximum AAC access units in one FLV audio track.
pub const MAX_FLV_AUDIO_FRAMES: usize = 1_000_000;
/// Maximum onMetaData script tag payload (1 MiB).
pub const MAX_FLV_SCRIPT_BYTES: usize = 1024 * 1024;
/// Maximum accepted FLV timestamp (7 days in milliseconds).
pub const MAX_FLV_TIMESTAMP_MS: u32 = 7 * 24 * 60 * 60 * 1000;

/// Audio codec carried by an FLV AAC audio track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlvAudioCodec {
    AacLc,
    HeAacV1,
}

/// Optional audio track input for FLV muxing.
#[derive(Clone, Copy, Debug)]
pub struct FlvAudio<'a> {
    pub audio: &'a AudioBuffer,
    pub codec: FlvAudioCodec,
    /// Target bitrate in kbps. AAC-LC accepts 16..=192 kbps (None uses the
    /// video quality to pick the AAC-LC bitrate); HE-AAC v1 accepts 8..=192
    /// kbps (None defaults to 96 kbps).
    pub bitrate_kbps: Option<u32>,
}

/// Muxer options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlvMuxOptions {
    /// Write the deterministic onMetaData script tag before media tags.
    pub write_metadata: bool,
}

impl Default for FlvMuxOptions {
    fn default() -> Self {
        Self {
            write_metadata: true,
        }
    }
}

/// Bounds applied by the FLV demuxer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlvLimits {
    pub max_input_bytes: usize,
    pub max_tags: usize,
    pub max_tag_bytes: usize,
    pub max_video_bytes: usize,
    pub max_audio_bytes: usize,
    pub max_script_bytes: usize,
    pub max_video_frames: usize,
    pub max_audio_frames: usize,
    pub max_timestamp_ms: u32,
}

impl Default for FlvLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_FLV_INPUT_BYTES,
            max_tags: MAX_FLV_TAGS,
            max_tag_bytes: MAX_FLV_TAG_BYTES,
            max_video_bytes: MAX_FLV_INPUT_BYTES,
            max_audio_bytes: MAX_FLV_INPUT_BYTES,
            max_script_bytes: MAX_FLV_SCRIPT_BYTES,
            max_video_frames: MAX_FLV_VIDEO_FRAMES,
            max_audio_frames: MAX_FLV_AUDIO_FRAMES,
            max_timestamp_ms: MAX_FLV_TIMESTAMP_MS,
        }
    }
}

/// Parsed subset of deterministic onMetaData script fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlvMetadata {
    pub duration_seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<f64>,
    pub video_codec_id: Option<u32>,
    pub audio_codec_id: Option<u32>,
    pub audio_sample_rate: Option<u32>,
    pub audio_sample_size: Option<u32>,
    pub stereo: Option<bool>,
    pub filesize: Option<u64>,
}

/// One demuxed AVC/H.264 access unit (AVCC length-prefixed NAL payload).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlvVideoSample {
    pub timestamp_ms: u32,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// Demuxed FLV AVC video track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlvVideoTrack {
    pub codec_id: u8,
    pub avc_config: Vec<u8>,
    pub samples: Vec<FlvVideoSample>,
    pub end_of_sequence: bool,
}

/// One demuxed raw AAC access unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlvAudioFrame {
    pub timestamp_ms: u32,
    pub data: Vec<u8>,
}

/// Demuxed FLV AAC audio track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlvAudioTrack {
    pub codec_id: u8,
    pub audio_specific_config: Vec<u8>,
    pub frames: Vec<FlvAudioFrame>,
}

/// Result of demuxing one FLV stream.
#[derive(Clone, Debug, PartialEq)]
pub struct FlvDemux {
    pub has_video: bool,
    pub has_audio: bool,
    pub metadata: Option<FlvMetadata>,
    pub video: Option<FlvVideoTrack>,
    pub audio: Option<FlvAudioTrack>,
}

struct EncodedFlvAudio {
    audio_specific_config: Vec<u8>,
    packets: Vec<Vec<u8>>,
    sample_rate: u32,
    channels: u16,
    samples_per_frame: u64,
    bitrate_bps: u32,
}

struct FlvPendingTag {
    tag_type: u8,
    timestamp_ms: u32,
    is_audio: bool,
    data: Vec<u8>,
}

impl FlvPendingTag {
    fn encoded_len(&self) -> Result<usize, CodecError> {
        FLV_TAG_HEADER_BYTES
            .checked_add(self.data.len())
            .and_then(|value| value.checked_add(FLV_PREVIOUS_TAG_SIZE_BYTES))
            .ok_or_else(|| CodecError::Unsupported("FLV tag size overflows".to_string()))
    }
}
fn build_flv_avc_config(encoded: &H264Encoded, sps: &[u8]) -> Result<Vec<u8>, CodecError> {
    let probe = H264Encoded {
        samples: Vec::new(),
        sync_samples: Vec::new(),
        sps: sps.to_vec(),
        pps: encoded.pps.clone(),
        profile: encoded.profile,
        compatibility: encoded.compatibility,
        level: encoded.level,
        padded_width: encoded.padded_width,
        padded_height: encoded.padded_height,
    };
    build_avcc(&probe)
}

/// Encode RGBA frames (and optional PCM16 audio) as a deterministic native
/// FLV file.
///
/// Video uses H.264 Constrained Baseline 8-bit 4:2:0 from the existing native
/// encoder; audio uses raw AAC-LC or HE-AAC v1 access units from the existing
/// native AAC encoder. The muxer writes a strict FLV v1 header, optional
/// deterministic onMetaData script tag, AVC sequence header, one AVCC access
/// unit per video tag, AVCPacketType 2 end-of-sequence, and one raw AAC
/// access unit per audio tag.
pub fn encode_flv(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<FlvAudio<'_>>,
    options: FlvMuxOptions,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an FLV stream needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "FLV frame rate must be greater than zero".to_string(),
        ));
    }
    if frames.len() > MAX_FLV_VIDEO_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "FLV video frame count exceeds the {MAX_FLV_VIDEO_FRAMES}-frame limit"
        )));
    }
    let encoded = encode_h264(frames, fps_numerator, fps_denominator, quality)?;
    let width = frames[0].width();
    let height = frames[0].height();
    let sps = inject_vui_timing(&encoded.sps, fps_numerator, fps_denominator)
        .unwrap_or_else(|_| encoded.sps.clone());
    let avc_config = build_flv_avc_config(&encoded, &sps)?;
    let sync_samples = encoded.sync_samples;
    let mut samples = encoded.samples;
    if width != encoded.padded_width as u32 || height != encoded.padded_height as u32 {
        let sei = build_dimension_sei(width, height);
        let first = samples.first_mut().ok_or_else(|| {
            CodecError::Encode("H.264 encoder emitted no video samples".to_string())
        })?;
        let sei_len = u32::try_from(sei.len())
            .map_err(|_| CodecError::Encode("H.264 SEI NAL is too large".to_string()))?;
        let mut with_sei = Vec::with_capacity(4 + sei.len() + first.len());
        with_sei.extend_from_slice(&sei_len.to_be_bytes());
        with_sei.extend_from_slice(&sei);
        with_sei.extend_from_slice(first);
        *first = with_sei;
    }
    let video_sequence_len = 5usize
        .checked_add(avc_config.len())
        .ok_or_else(|| CodecError::Unsupported("FLV video sequence header size overflows".to_string()))?;
    if video_sequence_len > MAX_FLV_TAG_BYTES {
        return Err(CodecError::Unsupported(
            "FLV AVC sequence header exceeds the 24-bit tag size limit".to_string(),
        ));
    }
    let mut video_sequence = Vec::with_capacity(video_sequence_len);
    video_sequence.extend_from_slice(&[0x17, FLV_AVC_SEQUENCE_HEADER, 0, 0, 0]);
    video_sequence.extend_from_slice(&avc_config);

    let mut media_tags: Vec<FlvPendingTag> = Vec::with_capacity(frames.len().saturating_add(64));
    let mut video_payload_bytes: u64 = 0;
    for (index, sample) in samples.iter().enumerate() {
        if sample.is_empty() {
            return Err(CodecError::Encode(format!(
                "H.264 encoder emitted an empty AVCC sample for frame {index}"
            )));
        }
        let payload_len = 5usize.checked_add(sample.len()).ok_or_else(|| {
            CodecError::Unsupported("FLV video tag size overflows".to_string())
        })?;
        if payload_len > MAX_FLV_TAG_BYTES {
            return Err(CodecError::Unsupported(format!(
                "FLV video tag for frame {index} exceeds the 24-bit tag size limit"
            )));
        }
        let sample_index = u32::try_from(index + 1)
            .map_err(|_| CodecError::Unsupported("FLV has too many video frames".to_string()))?;
        let keyframe = index == 0 || sync_samples.binary_search(&sample_index).is_ok();
        let header_byte = if keyframe { 0x17 } else { 0x27 };
        let mut data = Vec::with_capacity(payload_len);
        data.push(header_byte);
        data.push(FLV_AVC_NALU);
        data.extend_from_slice(&[0, 0, 0]);
        data.extend_from_slice(sample);
        let timestamp_ms = flv_frame_timestamp_ms(index as u64, fps_numerator, fps_denominator)?;
        video_payload_bytes = video_payload_bytes
            .checked_add(data.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("FLV video size overflows".to_string()))?;
        media_tags.push(FlvPendingTag {
            tag_type: FLV_TAG_TYPE_VIDEO,
            timestamp_ms,
            is_audio: false,
            data,
        });
    }

    let encoded_audio = match audio {
        Some(audio) => Some(encode_flv_audio(audio, quality)?),
        None => None,
    };
    let mut audio_sequence: Option<FlvPendingTag> = None;
    let mut audio_payload_bytes: u64 = 0;
    if let Some(audio_track) = &encoded_audio {
        let sequence_len = 2usize.checked_add(audio_track.audio_specific_config.len()).ok_or_else(
            || CodecError::Unsupported("FLV audio sequence header size overflows".to_string()),
        )?;
        if sequence_len > MAX_FLV_TAG_BYTES {
            return Err(CodecError::Unsupported(
                "FLV AudioSpecificConfig exceeds the 24-bit tag size limit".to_string(),
            ));
        }
        let mut sequence = Vec::with_capacity(sequence_len);
        sequence.push(FLV_AAC_HEADER);
        sequence.push(FLV_AAC_SEQUENCE_HEADER);
        sequence.extend_from_slice(&audio_track.audio_specific_config);
        audio_sequence = Some(FlvPendingTag {
            tag_type: FLV_TAG_TYPE_AUDIO,
            timestamp_ms: 0,
            is_audio: true,
            data: sequence,
        });
        let mut sample_cursor: u64 = 0;
        for (index, packet) in audio_track.packets.iter().enumerate() {
            if packet.is_empty() {
                return Err(CodecError::Encode(format!(
                    "AAC encoder emitted an empty access unit at frame {index}"
                )));
            }
            let payload_len = 2usize.checked_add(packet.len()).ok_or_else(|| {
                CodecError::Unsupported("FLV audio tag size overflows".to_string())
            })?;
            if payload_len > MAX_FLV_TAG_BYTES {
                return Err(CodecError::Unsupported(format!(
                    "FLV audio tag for frame {index} exceeds the 24-bit tag size limit"
                )));
            }
            let timestamp_ms = flv_audio_timestamp_ms(sample_cursor, audio_track.sample_rate)?;
            sample_cursor = sample_cursor
                .checked_add(audio_track.samples_per_frame)
                .ok_or_else(|| {
                    CodecError::Unsupported("FLV audio sample position overflows".to_string())
                })?;
            let mut data = Vec::with_capacity(payload_len);
            data.push(FLV_AAC_HEADER);
            data.push(FLV_AAC_RAW);
            data.extend_from_slice(packet);
            audio_payload_bytes = audio_payload_bytes
                .checked_add(data.len() as u64)
                .ok_or_else(|| CodecError::Unsupported("FLV audio size overflows".to_string()))?;
            media_tags.push(FlvPendingTag {
                tag_type: FLV_TAG_TYPE_AUDIO,
                timestamp_ms,
                is_audio: true,
                data,
            });
        }
    }

    media_tags.sort_by(|left, right| {
        left.timestamp_ms
            .cmp(&right.timestamp_ms)
            .then_with(|| left.is_audio.cmp(&right.is_audio))
    });
    let mut total_tags = media_tags.len().saturating_add(2);
    if audio_sequence.is_some() {
        total_tags = total_tags.saturating_add(1);
    }
    if options.write_metadata {
        total_tags = total_tags.saturating_add(1);
    }
    if total_tags > MAX_FLV_TAGS {
        return Err(CodecError::Unsupported(format!(
            "FLV tag count exceeds the {MAX_FLV_TAGS}-tag limit"
        )));
    }
    let last_media_timestamp = media_tags
        .last()
        .map_or(0, |tag| tag.timestamp_ms);
    let end_sequence = FlvPendingTag {
        tag_type: FLV_TAG_TYPE_VIDEO,
        timestamp_ms: last_media_timestamp,
        is_audio: false,
        data: vec![0x17, FLV_AVC_END_OF_SEQUENCE, 0, 0, 0],
    };

    let video_duration_seconds =
        frames.len() as f64 * f64::from(fps_denominator) / f64::from(fps_numerator);
    let audio_duration_seconds = encoded_audio.as_ref().map_or(0.0, |audio| {
        audio.packets.len() as f64 * audio.samples_per_frame as f64
            / f64::from(audio.sample_rate)
    });
    let duration_seconds = video_duration_seconds.max(audio_duration_seconds);
    let video_data_rate_kbps = if duration_seconds > 0.0 {
        video_payload_bytes as f64 * 8.0 / duration_seconds / 1000.0
    } else {
        0.0
    };
    let audio_data_rate_kbps = if duration_seconds > 0.0 {
        audio_payload_bytes as f64 * 8.0 / duration_seconds / 1000.0
    } else {
        0.0
    };
    let build_metadata = |filesize: u64| -> Result<Vec<u8>, CodecError> {
        let mut payload = Vec::new();
        payload.push(0x02);
        payload.extend_from_slice(&(10u16).to_be_bytes());
        payload.extend_from_slice(b"onMetaData");
        let mut entries: Vec<(&str, FlvAmfOut)> = Vec::with_capacity(12);
        entries.push(("duration", FlvAmfOut::Number(duration_seconds)));
        entries.push(("width", FlvAmfOut::Number(f64::from(width))));
        entries.push(("height", FlvAmfOut::Number(f64::from(height))));
        entries.push((
            "framerate",
            FlvAmfOut::Number(f64::from(fps_numerator) / f64::from(fps_denominator)),
        ));
        entries.push(("videocodecid", FlvAmfOut::Number(f64::from(FLV_VIDEO_CODEC_AVC))));
        entries.push(("videodatarate", FlvAmfOut::Number(video_data_rate_kbps)));
        if let Some(audio) = &encoded_audio {
            entries.push(("audiosamplerate", FlvAmfOut::Number(f64::from(audio.sample_rate))));
            entries.push(("audiosamplesize", FlvAmfOut::Number(16.0)));
            entries.push(("stereo", FlvAmfOut::Boolean(audio.channels > 1)));
            entries.push(("audiocodecid", FlvAmfOut::Number(f64::from(FLV_AUDIO_CODEC_AAC))));
            entries.push(("audiodatarate", FlvAmfOut::Number(audio_data_rate_kbps)));
        }
        entries.push(("filesize", FlvAmfOut::Number(filesize as f64)));
        payload.push(0x08);
        let count = u32::try_from(entries.len())
            .map_err(|_| CodecError::Encode("FLV onMetaData entry count overflows".to_string()))?;
        payload.extend_from_slice(&count.to_be_bytes());
        for (name, value) in entries {
            let name_len = u16::try_from(name.len())
                .map_err(|_| CodecError::Encode("FLV onMetaData key is too long".to_string()))?;
            payload.extend_from_slice(&name_len.to_be_bytes());
            payload.extend_from_slice(name.as_bytes());
            match value {
                FlvAmfOut::Number(number) => {
                    payload.push(0x00);
                    payload.extend_from_slice(&number.to_be_bytes());
                }
                FlvAmfOut::Boolean(flag) => {
                    payload.push(0x01);
                    payload.push(u8::from(flag));
                }
            }
        }
        payload.extend_from_slice(&[0x00, 0x00, 0x09]);
        if payload.len() > MAX_FLV_SCRIPT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "FLV onMetaData script tag exceeds the {MAX_FLV_SCRIPT_BYTES}-byte limit"
            )));
        }
        Ok(payload)
    };

    let mut total_size = FLV_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE0_BYTES;
    total_size = total_size
        .checked_add(FLV_TAG_HEADER_BYTES + video_sequence.len() + FLV_PREVIOUS_TAG_SIZE_BYTES)
        .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
    if let Some(sequence) = &audio_sequence {
        total_size = total_size
            .checked_add(sequence.encoded_len()?)
            .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
    }
    for tag in &media_tags {
        total_size = total_size
            .checked_add(tag.encoded_len()?)
            .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
    }
    total_size = total_size
        .checked_add(end_sequence.encoded_len()?)
        .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
    let metadata_payload = if options.write_metadata {
        let placeholder = build_metadata(0)?;
        let script_size = FLV_TAG_HEADER_BYTES
            .checked_add(placeholder.len())
            .and_then(|value| value.checked_add(FLV_PREVIOUS_TAG_SIZE_BYTES))
            .ok_or_else(|| CodecError::Unsupported("FLV script tag size overflows".to_string()))?;
        total_size = total_size
            .checked_add(script_size)
            .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
        if total_size > MAX_FLV_OUTPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "FLV output exceeds the {MAX_FLV_OUTPUT_BYTES}-byte limit"
            )));
        }
        let final_payload = build_metadata(total_size as u64)?;
        if final_payload.len() != placeholder.len() {
            return Err(CodecError::Encode(
                "FLV onMetaData payload size changed unexpectedly".to_string(),
            ));
        }
        Some(final_payload)
    } else {
        if total_size > MAX_FLV_OUTPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "FLV output exceeds the {MAX_FLV_OUTPUT_BYTES}-byte limit"
            )));
        }
        None
    };

    let flags = FLV_FLAG_VIDEO | if encoded_audio.is_some() { FLV_FLAG_AUDIO } else { 0 };
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(b"FLV");
    out.push(1);
    out.push(flags);
    out.extend_from_slice(&9u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    if let Some(metadata_payload) = &metadata_payload {
        append_flv_tag(&mut out, FLV_TAG_TYPE_SCRIPT, 0, metadata_payload)?;
    }
    append_flv_tag(&mut out, FLV_TAG_TYPE_VIDEO, 0, &video_sequence)?;
    if let Some(sequence) = &audio_sequence {
        append_flv_tag(&mut out, FLV_TAG_TYPE_AUDIO, 0, &sequence.data)?;
    }
    for tag in &media_tags {
        append_flv_tag(&mut out, tag.tag_type, tag.timestamp_ms, &tag.data)?;
    }
    append_flv_tag(
        &mut out,
        end_sequence.tag_type,
        end_sequence.timestamp_ms,
        &end_sequence.data,
    )?;
    if out.len() != total_size {
        return Err(CodecError::Encode(format!(
            "FLV output size mismatch: produced {} bytes, expected {total_size}",
            out.len()
        )));
    }
    Ok(out)
}

/// Encode RGBA frames as H.264 FLV with optional AAC-LC or HE-AAC v1 audio.
pub fn encode_h264_flv(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<FlvAudio<'_>>,
) -> Result<Vec<u8>, CodecError> {
    encode_flv(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        FlvMuxOptions::default(),
    )
}

enum FlvAmfOut {
    Number(f64),
    Boolean(bool),
}

fn encode_flv_audio(audio: FlvAudio<'_>, quality: u8) -> Result<EncodedFlvAudio, CodecError> {
    let buffer = audio.audio;
    match audio.codec {
        FlvAudioCodec::AacLc => {
            let encoded = match audio.bitrate_kbps {
                Some(kbps) => {
                    let bitrate = kbps.checked_mul(1_000).ok_or_else(|| {
                        CodecError::Encode("AAC bitrate overflows".to_string())
                    })?;
                    crate::aac::encode_aac_with_bitrate(buffer, bitrate)?
                }
                None => crate::aac::encode_aac(buffer, quality)?,
            };
            let config = validate_flv_aac_config(&encoded.audio_specific_config)?;
            if config.profile_label() != "aac_lc" {
                return Err(CodecError::Unsupported(
                    "FLV AAC-LC track requires an AAC-LC AudioSpecificConfig".to_string(),
                ));
            }
            if encoded.packets.is_empty() {
                return Err(CodecError::Encode(
                    "AAC encoder produced no access units".to_string(),
                ));
            }
            if encoded.packets.len() > MAX_FLV_AUDIO_FRAMES {
                return Err(CodecError::Unsupported(format!(
                    "FLV audio frame count exceeds the {MAX_FLV_AUDIO_FRAMES}-frame limit"
                )));
            }
            Ok(EncodedFlvAudio {
                audio_specific_config: encoded.audio_specific_config,
                packets: encoded.packets,
                sample_rate: encoded.sample_rate,
                channels: encoded.channels,
                samples_per_frame: AAC_LC_SAMPLES_PER_FRAME,
                bitrate_bps: encoded.bitrate,
            })
        }
        FlvAudioCodec::HeAacV1 => {
            let kbps = audio.bitrate_kbps.unwrap_or(96);
            if !(8..=192).contains(&kbps) {
                return Err(CodecError::Encode(
                    "HE-AAC bitrate must be between 8 and 192 kbps".to_string(),
                ));
            }
            let encoded = crate::aac::encode_heaac_packets(buffer, kbps)?;
            let config = validate_flv_aac_config(&encoded.audio_specific_config)?;
            if config.profile_label() != "heaac_v1" {
                return Err(CodecError::Unsupported(
                    "FLV HE-AAC track requires a HE-AAC v1 AudioSpecificConfig".to_string(),
                ));
            }
            if encoded.packets.is_empty() {
                return Err(CodecError::Encode(
                    "HE-AAC encoder produced no access units".to_string(),
                ));
            }
            if encoded.packets.len() > MAX_FLV_AUDIO_FRAMES {
                return Err(CodecError::Unsupported(format!(
                    "FLV audio frame count exceeds the {MAX_FLV_AUDIO_FRAMES}-frame limit"
                )));
            }
            Ok(EncodedFlvAudio {
                audio_specific_config: encoded.audio_specific_config,
                packets: encoded.packets,
                sample_rate: encoded.sample_rate,
                channels: encoded.channels,
                samples_per_frame: HE_AAC_SAMPLES_PER_FRAME,
                bitrate_bps: encoded.bitrate,
            })
        }
    }
}

fn append_flv_tag(
    out: &mut Vec<u8>,
    tag_type: u8,
    timestamp_ms: u32,
    data: &[u8],
) -> Result<(), CodecError> {
    if data.is_empty() {
        return Err(CodecError::Encode("FLV tag payload is empty".to_string()));
    }
    let data_size = u32::try_from(data.len())
        .map_err(|_| CodecError::Unsupported("FLV tag size overflows".to_string()))?;
    if data_size > MAX_FLV_TAG_DATA_SIZE {
        return Err(CodecError::Unsupported(format!(
            "FLV tag payload {} bytes exceeds the 24-bit tag size limit",
            data.len()
        )));
    }
    if timestamp_ms > MAX_FLV_TIMESTAMP_MS {
        return Err(CodecError::Unsupported(format!(
            "FLV timestamp {timestamp_ms} ms exceeds the {MAX_FLV_TIMESTAMP_MS} ms limit"
        )));
    }
    let added = FLV_TAG_HEADER_BYTES
        .checked_add(data.len())
        .and_then(|value| value.checked_add(FLV_PREVIOUS_TAG_SIZE_BYTES))
        .ok_or_else(|| CodecError::Unsupported("FLV tag size overflows".to_string()))?;
    let new_len = out
        .len()
        .checked_add(added)
        .ok_or_else(|| CodecError::Unsupported("FLV output size overflows".to_string()))?;
    if new_len > MAX_FLV_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLV output exceeds the {MAX_FLV_OUTPUT_BYTES}-byte limit"
        )));
    }
    out.push(tag_type);
    out.push(((data_size >> 16) & 0xFF) as u8);
    out.push(((data_size >> 8) & 0xFF) as u8);
    out.push((data_size & 0xFF) as u8);
    out.push(((timestamp_ms >> 16) & 0xFF) as u8);
    out.push(((timestamp_ms >> 8) & 0xFF) as u8);
    out.push((timestamp_ms & 0xFF) as u8);
    out.push(((timestamp_ms >> 24) & 0xFF) as u8);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(data);
    let previous_tag_size = data_size + FLV_TAG_HEADER_BYTES as u32;
    out.extend_from_slice(&previous_tag_size.to_be_bytes());
    Ok(())
}

fn flv_frame_timestamp_ms(
    index: u64,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Result<u32, CodecError> {
    if fps_numerator == 0 {
        return Err(CodecError::InvalidFrame(
            "FLV frame rate must be greater than zero".to_string(),
        ));
    }
    let ticks = u128::from(index)
        .checked_mul(1_000)
        .and_then(|value| value.checked_mul(u128::from(fps_denominator)))
        .ok_or_else(|| CodecError::Unsupported("FLV timestamp overflows".to_string()))?;
    let milliseconds = ticks / u128::from(fps_numerator);
    let timestamp = u32::try_from(milliseconds)
        .map_err(|_| CodecError::Unsupported("FLV timestamp exceeds 32 bits".to_string()))?;
    if timestamp > MAX_FLV_TIMESTAMP_MS {
        return Err(CodecError::Unsupported(format!(
            "FLV timestamp {timestamp} ms exceeds the {MAX_FLV_TIMESTAMP_MS} ms limit"
        )));
    }
    Ok(timestamp)
}

fn flv_audio_timestamp_ms(sample_cursor: u64, sample_rate: u32) -> Result<u32, CodecError> {
    if sample_rate == 0 {
        return Err(CodecError::Encode(
            "FLV audio sample rate is zero".to_string(),
        ));
    }
    let ticks = u128::from(sample_cursor)
        .checked_mul(1_000)
        .ok_or_else(|| CodecError::Unsupported("FLV timestamp overflows".to_string()))?;
    let milliseconds = ticks / u128::from(sample_rate);
    let timestamp = u32::try_from(milliseconds)
        .map_err(|_| CodecError::Unsupported("FLV timestamp exceeds 32 bits".to_string()))?;
    if timestamp > MAX_FLV_TIMESTAMP_MS {
        return Err(CodecError::Unsupported(format!(
            "FLV timestamp {timestamp} ms exceeds the {MAX_FLV_TIMESTAMP_MS} ms limit"
        )));
    }
    Ok(timestamp)
}

fn validate_flv_aac_config(
    audio_specific_config: &[u8],
) -> Result<crate::aac::AacConfigInfo, CodecError> {
    let config = crate::aac::parse_aac_config(audio_specific_config)?;
    match config.profile_label() {
        "aac_lc" => {}
        "heaac_v1" => {
            if config.core_aot != 2 {
                return Err(CodecError::Unsupported(format!(
                    "FLV HE-AAC core audio object type {} is unsupported",
                    config.core_aot
                )));
            }
            if config.channel_configuration == 0 || config.channel_configuration > 2 {
                return Err(CodecError::Unsupported(
                    "FLV HE-AAC v1 supports mono or stereo only".to_string(),
                ));
            }
        }
        "heaac_v2" => {
            return Err(CodecError::Unsupported(
                "FLV HE-AAC v2/PS is not supported".to_string(),
            ));
        }
        _ => {
            return Err(CodecError::Unsupported(format!(
                "FLV AAC audio object type {} is not supported; only AAC-LC and HE-AAC v1 are supported",
                config.outer_aot
            )));
        }
    }
    if config.channel_configuration == 0 || config.channel_configuration > 6 {
        return Err(CodecError::Unsupported(
            "FLV AAC audio supports 1 to 6 channels".to_string(),
        ));
    }
    if config.output_sample_rate == 0 || config.core_sample_rate == 0 {
        return Err(CodecError::Decode(
            "FLV AAC AudioSpecificConfig has a zero sample rate".to_string(),
        ));
    }
    Ok(config)
}
fn validate_avcc_sample(sample: &[u8], length_size: usize) -> Result<usize, CodecError> {
    if length_size != 1 && length_size != 2 && length_size != 4 {
        return Err(CodecError::Decode(
            "FLV avcC uses an unsupported NAL length size".to_string(),
        ));
    }
    let mut offset = 0usize;
    let mut nal_count = 0usize;
    while offset < sample.len() {
        let length_end = offset.checked_add(length_size).ok_or_else(|| {
            CodecError::Unsupported("FLV AVC sample offset overflows".to_string())
        })?;
        let length_bytes = sample
            .get(offset..length_end)
            .ok_or_else(|| CodecError::Decode("truncated FLV AVC NAL length".to_string()))?;
        let mut length = 0u32;
        for byte in length_bytes {
            length = (length << 8) | u32::from(*byte);
        }
        let length = usize::try_from(length)
            .map_err(|_| CodecError::Decode("FLV AVC NAL length overflows".to_string()))?;
        if length == 0 {
            return Err(CodecError::Decode(
                "FLV AVC sample contains an empty NAL".to_string(),
            ));
        }
        let body_end = length_end.checked_add(length).ok_or_else(|| {
            CodecError::Decode("FLV AVC NAL length overflows".to_string())
        })?;
        if body_end > sample.len() {
            return Err(CodecError::Decode(
                "truncated FLV AVC NAL unit".to_string(),
            ));
        }
        nal_count = nal_count.checked_add(1).ok_or_else(|| {
            CodecError::Unsupported("FLV AVC NAL count overflows".to_string())
        })?;
        offset = body_end;
    }
    if nal_count == 0 {
        return Err(CodecError::Decode(
            "FLV AVC sample contains no NAL units".to_string(),
        ));
    }
    Ok(nal_count)
}

struct FlvVideoState {
    track: Option<FlvVideoTrack>,
    length_size: usize,
    end_of_sequence: bool,
    last_timestamp: Option<u32>,
    nal_count: usize,
    total_bytes: usize,
}

impl FlvVideoState {
    fn new() -> Self {
        Self {
            track: None,
            length_size: 4,
            end_of_sequence: false,
            last_timestamp: None,
            nal_count: 0,
            total_bytes: 0,
        }
    }

    fn push_tag(
        &mut self,
        timestamp_ms: u32,
        data: &[u8],
        limits: &FlvLimits,
    ) -> Result<(), CodecError> {
        if data.is_empty() {
            return Err(CodecError::Decode(
                "FLV video tag has an empty payload".to_string(),
            ));
        }
        let header = data[0];
        let frame_type = header >> 4;
        let codec_id = header & 0x0F;
        if codec_id != FLV_VIDEO_CODEC_AVC {
            return Err(CodecError::Unsupported(format!(
                "FLV video codec id {codec_id} is not supported; only AVC/H.264 (7) is supported"
            )));
        }
        if frame_type == 5 {
            return Err(CodecError::Unsupported(
                "FLV video info/command frames are unsupported".to_string(),
            ));
        }
        if frame_type != 1 && frame_type != 2 {
            return Err(CodecError::Decode(format!(
                "invalid FLV AVC frame type {frame_type}"
            )));
        }
        if data.len() < 5 {
            return Err(CodecError::Decode(
                "truncated FLV AVC video tag header".to_string(),
            ));
        }
        let raw_composition = (u32::from(data[2]) << 16)
            | (u32::from(data[3]) << 8)
            | u32::from(data[4]);
        let composition_time = if raw_composition & 0x80_0000 != 0 {
            (raw_composition | 0xFF00_0000) as i32
        } else {
            raw_composition as i32
        };
        if composition_time != 0 {
            return Err(CodecError::Unsupported(
                "FLV AVC composition time offsets are unsupported (Constrained Baseline only)"
                    .to_string(),
            ));
        }
        if let Some(last) = self.last_timestamp {
            if timestamp_ms < last {
                return Err(CodecError::Decode(
                    "FLV video timestamps go backwards".to_string(),
                ));
            }
        }
        self.last_timestamp = Some(timestamp_ms);
        let packet_type = data[1];
        let payload = &data[5..];
        match packet_type {
            FLV_AVC_SEQUENCE_HEADER => {
                if self.track.is_some() {
                    return Err(CodecError::Decode(
                        "FLV AVC sequence header appears more than once".to_string(),
                    ));
                }
                if payload.is_empty() {
                    return Err(CodecError::Decode(
                        "FLV AVC sequence header is empty".to_string(),
                    ));
                }
                let config = parse_avc_config(payload)?;
                let mut parameter_sets = Vec::new();
                for sps in &config.sps {
                    parameter_sets.extend_from_slice(&[0, 0, 0, 1]);
                    parameter_sets.extend_from_slice(sps);
                }
                for pps in &config.pps {
                    parameter_sets.extend_from_slice(&[0, 0, 0, 1]);
                    parameter_sets.extend_from_slice(pps);
                }
                let _ = crate::h264::probe_h264(&parameter_sets)?;
                self.length_size = config.length_size;
                self.total_bytes = self
                    .total_bytes
                    .checked_add(payload.len())
                    .ok_or_else(|| {
                        CodecError::Unsupported("FLV video size overflows".to_string())
                    })?;
                if self.total_bytes > limits.max_video_bytes {
                    return Err(CodecError::Unsupported(format!(
                        "FLV video data exceeds the {}-byte limit",
                        limits.max_video_bytes
                    )));
                }
                self.track = Some(FlvVideoTrack {
                    codec_id,
                    avc_config: payload.to_vec(),
                    samples: Vec::new(),
                    end_of_sequence: false,
                });
            }
            FLV_AVC_NALU => {
                if self.end_of_sequence {
                    return Err(CodecError::Decode(
                        "FLV AVC NALU appears after end-of-sequence".to_string(),
                    ));
                }
                let existing_samples = self
                    .track
                    .as_ref()
                    .ok_or_else(|| {
                        CodecError::Decode("FLV AVC NALU before sequence header".to_string())
                    })?
                    .samples
                    .len();
                if payload.is_empty() {
                    return Err(CodecError::Decode(
                        "FLV AVC NALU tag has an empty payload".to_string(),
                    ));
                }
                let length_size = self.length_size;
                let nals = validate_avcc_sample(payload, length_size)?;
                self.nal_count = self.nal_count.checked_add(nals).ok_or_else(|| {
                    CodecError::Unsupported("FLV AVC NAL count overflows".to_string())
                })?;
                if self.nal_count > MAX_FLV_NALS {
                    return Err(CodecError::Unsupported(format!(
                        "FLV AVC NAL count exceeds the {MAX_FLV_NALS}-NAL limit"
                    )));
                }
                if existing_samples >= limits.max_video_frames {
                    return Err(CodecError::Unsupported(format!(
                        "FLV video frame count exceeds the {}-frame limit",
                        limits.max_video_frames
                    )));
                }
                self.total_bytes = self
                    .total_bytes
                    .checked_add(payload.len())
                    .ok_or_else(|| {
                        CodecError::Unsupported("FLV video size overflows".to_string())
                    })?;
                if self.total_bytes > limits.max_video_bytes {
                    return Err(CodecError::Unsupported(format!(
                        "FLV video data exceeds the {}-byte limit",
                        limits.max_video_bytes
                    )));
                }
                let track = self.track.as_mut().ok_or_else(|| {
                    CodecError::Decode("FLV AVC NALU before sequence header".to_string())
                })?;
                track.samples.push(FlvVideoSample {
                    timestamp_ms,
                    keyframe: frame_type == 1,
                    data: payload.to_vec(),
                });
            }
            FLV_AVC_END_OF_SEQUENCE => {
                if self.end_of_sequence {
                    return Err(CodecError::Decode(
                        "FLV AVC end-of-sequence appears more than once".to_string(),
                    ));
                }
                let track = self.track.as_mut().ok_or_else(|| {
                    CodecError::Decode(
                        "FLV AVC end-of-sequence before sequence header".to_string(),
                    )
                })?;
                if !payload.is_empty() {
                    return Err(CodecError::Decode(
                        "FLV AVC end-of-sequence tag has unexpected payload".to_string(),
                    ));
                }
                self.end_of_sequence = true;
                track.end_of_sequence = true;
            }
            other => {
                return Err(CodecError::Unsupported(format!(
                    "unsupported FLV AVC packet type {other}"
                )));
            }
        }
        Ok(())
    }
}

struct FlvAudioState {
    track: Option<FlvAudioTrack>,
    last_timestamp: Option<u32>,
    total_bytes: usize,
}

impl FlvAudioState {
    fn new() -> Self {
        Self {
            track: None,
            last_timestamp: None,
            total_bytes: 0,
        }
    }

    fn push_tag(
        &mut self,
        timestamp_ms: u32,
        data: &[u8],
        limits: &FlvLimits,
    ) -> Result<(), CodecError> {
        if data.is_empty() {
            return Err(CodecError::Decode(
                "FLV audio tag has an empty payload".to_string(),
            ));
        }
        let header = data[0];
        let sound_format = header >> 4;
        if sound_format != FLV_AUDIO_CODEC_AAC {
            return Err(CodecError::Unsupported(format!(
                "FLV audio codec id {sound_format} is not supported; only AAC (10) is supported"
            )));
        }
        if (header >> 2) & 0x03 != 3 {
            return Err(CodecError::Decode(
                "FLV AAC SoundRate must be 3".to_string(),
            ));
        }
        if (header >> 1) & 0x01 != 1 {
            return Err(CodecError::Decode(
                "FLV AAC SoundSize must be 1 (16-bit)".to_string(),
            ));
        }
        if data.len() < 2 {
            return Err(CodecError::Decode(
                "truncated FLV AAC audio tag header".to_string(),
            ));
        }
        if let Some(last) = self.last_timestamp {
            if timestamp_ms < last {
                return Err(CodecError::Decode(
                    "FLV audio timestamps go backwards".to_string(),
                ));
            }
        }
        self.last_timestamp = Some(timestamp_ms);
        let packet_type = data[1];
        let payload = &data[2..];
        match packet_type {
            FLV_AAC_SEQUENCE_HEADER => {
                if self.track.is_some() {
                    return Err(CodecError::Decode(
                        "FLV AAC sequence header appears more than once".to_string(),
                    ));
                }
                if payload.is_empty() {
                    return Err(CodecError::Decode(
                        "FLV AAC AudioSpecificConfig is empty".to_string(),
                    ));
                }
                let _ = validate_flv_aac_config(payload)?;
                self.total_bytes = self
                    .total_bytes
                    .checked_add(payload.len())
                    .ok_or_else(|| {
                        CodecError::Unsupported("FLV audio size overflows".to_string())
                    })?;
                if self.total_bytes > limits.max_audio_bytes {
                    return Err(CodecError::Unsupported(format!(
                        "FLV audio data exceeds the {}-byte limit",
                        limits.max_audio_bytes
                    )));
                }
                self.track = Some(FlvAudioTrack {
                    codec_id: FLV_AUDIO_CODEC_AAC,
                    audio_specific_config: payload.to_vec(),
                    frames: Vec::new(),
                });
            }
            FLV_AAC_RAW => {
                if payload.is_empty() {
                    return Err(CodecError::Decode(
                        "FLV AAC raw frame is empty".to_string(),
                    ));
                }
                if self.track.is_none() {
                    return Err(CodecError::Decode(
                        "FLV AAC raw frame before AudioSpecificConfig".to_string(),
                    ));
                }
                {
                    let track = self.track.as_ref().ok_or_else(|| {
                        CodecError::Decode(
                            "FLV AAC raw frame before AudioSpecificConfig".to_string(),
                        )
                    })?;
                    if track.frames.len() >= limits.max_audio_frames {
                        return Err(CodecError::Unsupported(format!(
                            "FLV audio frame count exceeds the {}-frame limit",
                            limits.max_audio_frames
                        )));
                    }
                }
                self.total_bytes = self
                    .total_bytes
                    .checked_add(payload.len())
                    .ok_or_else(|| {
                        CodecError::Unsupported("FLV audio size overflows".to_string())
                    })?;
                if self.total_bytes > limits.max_audio_bytes {
                    return Err(CodecError::Unsupported(format!(
                        "FLV audio data exceeds the {}-byte limit",
                        limits.max_audio_bytes
                    )));
                }
                let track = self.track.as_mut().ok_or_else(|| {
                    CodecError::Decode(
                        "FLV AAC raw frame before AudioSpecificConfig".to_string(),
                    )
                })?;
                track.frames.push(FlvAudioFrame {
                    timestamp_ms,
                    data: payload.to_vec(),
                });
            }
            other => {
                return Err(CodecError::Unsupported(format!(
                    "unsupported FLV AAC packet type {other}"
                )));
            }
        }
        Ok(())
    }
}

enum AmfValue {
    Number(f64),
    Boolean(bool),
    String(String),
    Object(Vec<(String, AmfValue)>),
    EcmaArray(Vec<(String, AmfValue)>),
    Null,
    Undefined,
    StrictArray(Vec<AmfValue>),
    Date(f64),
}

struct AmfReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> AmfReader<'a> {
    fn read_u8(&mut self) -> Result<u8, CodecError> {
        let byte = *self.bytes.get(self.offset).ok_or_else(|| {
            CodecError::Decode("truncated AMF0 data".to_string())
        })?;
        self.offset += 1;
        Ok(byte)
    }

    fn read_exact(&mut self, length: usize) -> Result<&'a [u8], CodecError> {
        let end = self.offset.checked_add(length).ok_or_else(|| {
            CodecError::Decode("AMF0 offset overflows".to_string())
        })?;
        let slice = self.bytes.get(self.offset..end).ok_or_else(|| {
            CodecError::Decode("truncated AMF0 data".to_string())
        })?;
        self.offset = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> Result<u16, CodecError> {
        let bytes = self.read_exact(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, CodecError> {
        let bytes = self.read_exact(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, CodecError> {
        let bytes = self.read_exact(8)?;
        let value = f64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        if !value.is_finite() {
            return Err(CodecError::Decode(
                "AMF0 number is not finite".to_string(),
            ));
        }
        Ok(value)
    }

    fn read_amf_string_body(&mut self) -> Result<String, CodecError> {
        let length = usize::from(self.read_u16()?);
        let bytes = self.read_exact(length)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| CodecError::Decode("AMF0 string is not valid UTF-8".to_string()))
    }

    fn read_script_name(&mut self) -> Result<String, CodecError> {
        let marker = self.read_u8()?;
        if marker != 0x02 {
            return Err(CodecError::Decode(format!(
                "FLV script data must start with an AMF0 string, got marker 0x{marker:02X}"
            )));
        }
        self.read_amf_string_body()
    }

    fn read_property_name(&mut self) -> Result<Option<String>, CodecError> {
        let length = usize::from(self.read_u16()?);
        if length == 0 {
            let marker = self.read_u8()?;
            if marker != 0x09 {
                return Err(CodecError::Decode(
                    "AMF0 object property is missing its terminator".to_string(),
                ));
            }
            return Ok(None);
        }
        let bytes = self.read_exact(length)?;
        let name = std::str::from_utf8(bytes)
            .map_err(|_| CodecError::Decode("AMF0 property name is not valid UTF-8".to_string()))?;
        if name.is_empty() {
            return Err(CodecError::Decode(
                "AMF0 property name must not be empty".to_string(),
            ));
        }
        Ok(Some(name.to_owned()))
    }

    fn read_properties(
        &mut self,
        depth: usize,
        entries_left: &mut usize,
    ) -> Result<Vec<(String, AmfValue)>, CodecError> {
        let mut properties = Vec::new();
        loop {
            let Some(name) = self.read_property_name()? else {
                break;
            };
            if *entries_left == 0 {
                return Err(CodecError::Unsupported(
                    "FLV onMetaData AMF0 entry limit exceeded".to_string(),
                ));
            }
            *entries_left -= 1;
            let value = self.parse_value(depth, entries_left)?;
            properties.push((name, value));
            if properties.len() > MAX_FLV_AMF_ENTRIES {
                return Err(CodecError::Unsupported(
                    "FLV onMetaData AMF0 entry limit exceeded".to_string(),
                ));
            }
        }
        Ok(properties)
    }

    fn parse_value(
        &mut self,
        depth: usize,
        entries_left: &mut usize,
    ) -> Result<AmfValue, CodecError> {
        if depth > MAX_FLV_AMF_DEPTH {
            return Err(CodecError::Unsupported(
                "FLV onMetaData AMF0 nesting exceeds the depth limit".to_string(),
            ));
        }
        let marker = self.read_u8()?;
        match marker {
            0x00 => Ok(AmfValue::Number(self.read_f64()?)),
            0x01 => match self.read_u8()? {
                0 => Ok(AmfValue::Boolean(false)),
                1 => Ok(AmfValue::Boolean(true)),
                byte => Err(CodecError::Decode(format!(
                    "invalid AMF0 boolean byte 0x{byte:02X}"
                ))),
            },
            0x02 => Ok(AmfValue::String(self.read_amf_string_body()?)),
            0x03 => Ok(AmfValue::Object(
                self.read_properties(depth + 1, entries_left)?,
            )),
            0x05 => Ok(AmfValue::Null),
            0x06 => Ok(AmfValue::Undefined),
            0x08 => {
                let count = usize::try_from(self.read_u32()?)
                    .map_err(|_| CodecError::Decode("AMF0 ECMA array count overflows".to_string()))?;
                if count > MAX_FLV_AMF_ENTRIES {
                    return Err(CodecError::Unsupported(
                        "FLV onMetaData ECMA array is too large".to_string(),
                    ));
                }
                Ok(AmfValue::EcmaArray(
                    self.read_properties(depth + 1, entries_left)?,
                ))
            }
            0x0A => {
                let count = usize::try_from(self.read_u32()?)
                    .map_err(|_| CodecError::Decode("AMF0 array count overflows".to_string()))?;
                if count > MAX_FLV_AMF_ENTRIES {
                    return Err(CodecError::Unsupported(
                        "FLV onMetaData strict array is too large".to_string(),
                    ));
                }
                let mut items = Vec::with_capacity(count.min(*entries_left));
                for _ in 0..count {
                    if *entries_left == 0 {
                        return Err(CodecError::Unsupported(
                            "FLV onMetaData AMF0 entry limit exceeded".to_string(),
                        ));
                    }
                    *entries_left -= 1;
                    items.push(self.parse_value(depth + 1, entries_left)?);
                }
                Ok(AmfValue::StrictArray(items))
            }
            0x0B => {
                let value = self.read_f64()?;
                let _timezone = self.read_exact(2)?;
                Ok(AmfValue::Date(value))
            }
            0x0C => {
                let length = usize::try_from(self.read_u32()?)
                    .map_err(|_| CodecError::Decode("AMF0 long string length overflows".to_string()))?;
                let bytes = self.read_exact(length)?;
                let value = std::str::from_utf8(bytes).map_err(|_| {
                    CodecError::Decode("AMF0 long string is not valid UTF-8".to_string())
                })?;
                Ok(AmfValue::String(value.to_owned()))
            }
            0x04 | 0x07 | 0x0D | 0x0F | 0x10 | 0x11 => Err(CodecError::Unsupported(format!(
                "unsupported AMF0 type marker 0x{marker:02X} in FLV script data"
            ))),
            other => Err(CodecError::Decode(format!(
                "invalid AMF0 type marker 0x{other:02X} in FLV script data"
            ))),
        }
    }
}
fn amf_number(name: &str, value: &AmfValue) -> Result<f64, CodecError> {
    match value {
        AmfValue::Number(number) => Ok(*number),
        _ => Err(CodecError::Decode(format!(
            "FLV onMetaData `{name}` must be a number"
        ))),
    }
}

fn amf_nonnegative_integer(name: &str, value: &AmfValue) -> Result<u32, CodecError> {
    let number = amf_number(name, value)?;
    if number < 0.0 || number.fract() != 0.0 || number > f64::from(u32::MAX) {
        return Err(CodecError::Decode(format!(
            "FLV onMetaData `{name}` must be a non-negative integer"
        )));
    }
    Ok(number as u32)
}

fn parse_flv_script_tag(data: &[u8], limits: &FlvLimits) -> Result<FlvMetadata, CodecError> {
    if data.len() > limits.max_script_bytes {
        return Err(CodecError::Unsupported(format!(
            "FLV script tag payload {} bytes exceeds the {}-byte limit",
            data.len(),
            limits.max_script_bytes
        )));
    }
    let mut reader = AmfReader {
        bytes: data,
        offset: 0,
    };
    let script_name = reader.read_script_name()?;
    if script_name != "onMetaData" {
        return Err(CodecError::Unsupported(format!(
            "unsupported FLV script tag `{script_name}`; only onMetaData metadata is supported"
        )));
    }
    let mut entries_left = MAX_FLV_AMF_ENTRIES;
    let value = reader.parse_value(0, &mut entries_left)?;
    if reader.offset != data.len() {
        return Err(CodecError::Decode(
            "trailing bytes after FLV onMetaData script data".to_string(),
        ));
    }
    let entries = match value {
        AmfValue::Object(entries) | AmfValue::EcmaArray(entries) => entries,
        _ => {
            return Err(CodecError::Decode(
                "FLV onMetaData value must be an AMF0 object or ECMA array".to_string(),
            ));
        }
    };
    let mut metadata = FlvMetadata::default();
    for (name, value) in entries {
        match name.as_str() {
            "duration" => {
                let number = amf_number(&name, &value)?;
                if number < 0.0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `duration` must be non-negative".to_string(),
                    ));
                }
                metadata.duration_seconds = Some(number);
            }
            "width" => {
                let number = amf_nonnegative_integer(&name, &value)?;
                if number == 0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `width` must be positive".to_string(),
                    ));
                }
                metadata.width = Some(number);
            }
            "height" => {
                let number = amf_nonnegative_integer(&name, &value)?;
                if number == 0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `height` must be positive".to_string(),
                    ));
                }
                metadata.height = Some(number);
            }
            "framerate" => {
                let number = amf_number(&name, &value)?;
                if number <= 0.0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `framerate` must be positive".to_string(),
                    ));
                }
                metadata.frame_rate = Some(number);
            }
            "videocodecid" => {
                let codec_id = amf_nonnegative_integer(&name, &value)?;
                if codec_id != u32::from(FLV_VIDEO_CODEC_AVC) {
                    return Err(CodecError::Unsupported(format!(
                        "FLV onMetaData declares unsupported videocodecid {codec_id}; only AVC (7) is supported"
                    )));
                }
                metadata.video_codec_id = Some(codec_id);
            }
            "audiocodecid" => {
                let codec_id = amf_nonnegative_integer(&name, &value)?;
                if codec_id != u32::from(FLV_AUDIO_CODEC_AAC) {
                    return Err(CodecError::Unsupported(format!(
                        "FLV onMetaData declares unsupported audiocodecid {codec_id}; only AAC (10) is supported"
                    )));
                }
                metadata.audio_codec_id = Some(codec_id);
            }
            "audiosamplerate" => {
                let rate = amf_nonnegative_integer(&name, &value)?;
                if rate == 0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `audiosamplerate` must be positive".to_string(),
                    ));
                }
                metadata.audio_sample_rate = Some(rate);
            }
            "audiosamplesize" => {
                let size = amf_nonnegative_integer(&name, &value)?;
                if size == 0 || size > 32 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `audiosamplesize` must be 1..=32".to_string(),
                    ));
                }
                metadata.audio_sample_size = Some(size);
            }
            "stereo" => match value {
                AmfValue::Boolean(flag) => metadata.stereo = Some(flag),
                _ => {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `stereo` must be a boolean".to_string(),
                    ));
                }
            },
            "filesize" => {
                let number = amf_number(&name, &value)?;
                if number < 0.0 || number.fract() != 0.0 || number > 9_007_199_254_740_992.0 {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `filesize` must be a non-negative integer".to_string(),
                    ));
                }
                metadata.filesize = Some(number as u64);
            }
            "encrypted" => match value {
                AmfValue::Boolean(true) => {
                    return Err(CodecError::Unsupported(
                        "encrypted FLV streams are unsupported".to_string(),
                    ));
                }
                AmfValue::Boolean(false) | AmfValue::Null | AmfValue::Undefined => {}
                AmfValue::Number(number) if number == 0.0 => {}
                AmfValue::Number(_) => {
                    return Err(CodecError::Unsupported(
                        "encrypted FLV streams are unsupported".to_string(),
                    ));
                }
                _ => {
                    return Err(CodecError::Decode(
                        "FLV onMetaData `encrypted` must be a boolean".to_string(),
                    ));
                }
            },
            "encryption" => match value {
                AmfValue::Null | AmfValue::Undefined => {}
                _ => {
                    return Err(CodecError::Unsupported(
                        "encrypted FLV streams are unsupported".to_string(),
                    ));
                }
            },
            _ => {}
        }
    }
    Ok(metadata)
}

/// Demux an FLV stream with the default limits.
pub fn demux_flv(bytes: &[u8]) -> Result<FlvDemux, CodecError> {
    demux_flv_with_limits(bytes, FlvLimits::default())
}

/// Demux an FLV stream with explicit bounds.
pub fn demux_flv_with_limits(bytes: &[u8], limits: FlvLimits) -> Result<FlvDemux, CodecError> {
    if bytes.len() > limits.max_input_bytes {
        return Err(CodecError::Unsupported(format!(
            "FLV input exceeds the {}-byte limit",
            limits.max_input_bytes
        )));
    }
    if bytes.len() < FLV_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE0_BYTES {
        return Err(CodecError::Decode("truncated FLV header".to_string()));
    }
    if &bytes[0..3] != b"FLV" {
        return Err(CodecError::Decode("invalid FLV signature".to_string()));
    }
    if bytes[3] != 1 {
        return Err(CodecError::Unsupported(format!(
            "unsupported FLV version {}; only version 1 is supported",
            bytes[3]
        )));
    }
    let flags = bytes[4];
    if flags & !(FLV_FLAG_VIDEO | FLV_FLAG_AUDIO) != 0 {
        return Err(CodecError::Decode(
            "FLV header has reserved type flag bits set".to_string(),
        ));
    }
    if flags & (FLV_FLAG_VIDEO | FLV_FLAG_AUDIO) == 0 {
        return Err(CodecError::Decode(
            "FLV header declares neither audio nor video".to_string(),
        ));
    }
    let data_offset = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
    if data_offset != FLV_HEADER_BYTES as u32 {
        return Err(CodecError::Decode(format!(
            "FLV data offset must be 9, got {data_offset}"
        )));
    }
    let previous_tag_size0 = u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]);
    if previous_tag_size0 != 0 {
        return Err(CodecError::Decode(
            "FLV PreviousTagSize0 must be 0".to_string(),
        ));
    }
    let mut position = FLV_HEADER_BYTES + FLV_PREVIOUS_TAG_SIZE0_BYTES;
    let mut metadata: Option<FlvMetadata> = None;
    let mut video_state = FlvVideoState::new();
    let mut audio_state = FlvAudioState::new();
    let mut tag_count = 0usize;
    while position < bytes.len() {
        if tag_count >= limits.max_tags {
            return Err(CodecError::Unsupported(format!(
                "FLV tag count exceeds the {}-tag limit",
                limits.max_tags
            )));
        }
        let remaining = bytes.len() - position;
        if remaining < FLV_TAG_HEADER_BYTES {
            return Err(CodecError::Decode(
                "truncated FLV tag header".to_string(),
            ));
        }
        let tag_type = bytes[position];
        let data_size = (usize::from(bytes[position + 1]) << 16)
            | (usize::from(bytes[position + 2]) << 8)
            | usize::from(bytes[position + 3]);
        let timestamp_ms = (u32::from(bytes[position + 7]) << 24)
            | (u32::from(bytes[position + 4]) << 16)
            | (u32::from(bytes[position + 5]) << 8)
            | u32::from(bytes[position + 6]);
        if bytes[position + 8] != 0 || bytes[position + 9] != 0 || bytes[position + 10] != 0 {
            return Err(CodecError::Decode(
                "FLV tag stream ID must be 0".to_string(),
            ));
        }
        if data_size == 0 {
            return Err(CodecError::Decode(
                "FLV tag has an empty payload".to_string(),
            ));
        }
        if data_size > limits.max_tag_bytes {
            return Err(CodecError::Unsupported(format!(
                "FLV tag payload {data_size} bytes exceeds the {}-byte limit",
                limits.max_tag_bytes
            )));
        }
        if timestamp_ms > limits.max_timestamp_ms {
            return Err(CodecError::Unsupported(format!(
                "FLV timestamp {timestamp_ms} ms exceeds the {}-ms limit",
                limits.max_timestamp_ms
            )));
        }
        let data_start = position.checked_add(FLV_TAG_HEADER_BYTES).ok_or_else(|| {
            CodecError::Unsupported("FLV tag offset overflows".to_string())
        })?;
        let data_end = data_start.checked_add(data_size).ok_or_else(|| {
            CodecError::Unsupported("FLV tag size overflows".to_string())
        })?;
        let data = bytes.get(data_start..data_end).ok_or_else(|| {
            CodecError::Decode("truncated FLV tag data".to_string())
        })?;
        let previous_end = data_end
            .checked_add(FLV_PREVIOUS_TAG_SIZE_BYTES)
            .ok_or_else(|| CodecError::Unsupported("FLV tag size overflows".to_string()))?;
        let previous_bytes = bytes.get(data_end..previous_end).ok_or_else(|| {
            CodecError::Decode("truncated FLV PreviousTagSize".to_string())
        })?;
        let previous_tag_size = u32::from_be_bytes([
            previous_bytes[0],
            previous_bytes[1],
            previous_bytes[2],
            previous_bytes[3],
        ]);
        let expected = 11u32
            .checked_add(data_size as u32)
            .ok_or_else(|| CodecError::Unsupported("FLV PreviousTagSize overflows".to_string()))?;
        if previous_tag_size != expected {
            return Err(CodecError::Decode(format!(
                "FLV PreviousTagSize mismatch: got {previous_tag_size}, expected {expected}"
            )));
        }
        position = previous_end;
        tag_count = tag_count.checked_add(1).ok_or_else(|| {
            CodecError::Unsupported("FLV tag count overflows".to_string())
        })?;
        match tag_type {
            FLV_TAG_TYPE_SCRIPT => {
                if metadata.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate FLV script metadata tag".to_string(),
                    ));
                }
                metadata = Some(parse_flv_script_tag(data, &limits)?);
            }
            FLV_TAG_TYPE_VIDEO => {
                if flags & FLV_FLAG_VIDEO == 0 {
                    return Err(CodecError::Decode(
                        "FLV video tag present but header video flag is not set".to_string(),
                    ));
                }
                video_state.push_tag(timestamp_ms, data, &limits)?;
            }
            FLV_TAG_TYPE_AUDIO => {
                if flags & FLV_FLAG_AUDIO == 0 {
                    return Err(CodecError::Decode(
                        "FLV audio tag present but header audio flag is not set".to_string(),
                    ));
                }
                audio_state.push_tag(timestamp_ms, data, &limits)?;
            }
            other => {
                return Err(CodecError::Unsupported(format!(
                    "unsupported FLV tag type {other}"
                )));
            }
        }
    }
    if flags & FLV_FLAG_VIDEO != 0 && video_state.track.is_none() {
        return Err(CodecError::Decode(
            "FLV header declares video but contains no AVC video track".to_string(),
        ));
    }
    if flags & FLV_FLAG_AUDIO != 0 && audio_state.track.is_none() {
        return Err(CodecError::Decode(
            "FLV header declares audio but contains no AAC audio track".to_string(),
        ));
    }
    if let Some(track) = &video_state.track {
        if track.samples.is_empty() {
            return Err(CodecError::Decode(
                "FLV video track contains no frames".to_string(),
            ));
        }
    }
    if let Some(track) = &audio_state.track {
        if track.frames.is_empty() {
            return Err(CodecError::Decode(
                "FLV audio track contains no frames".to_string(),
            ));
        }
    }
    if video_state.track.is_none() && audio_state.track.is_none() {
        return Err(CodecError::Decode(
            "FLV contains no supported audio or video track".to_string(),
        ));
    }
    Ok(FlvDemux {
        has_video: flags & FLV_FLAG_VIDEO != 0,
        has_audio: flags & FLV_FLAG_AUDIO != 0,
        metadata,
        video: video_state.track,
        audio: audio_state.track,
    })
}
fn build_flv_video_annex_b(
    video: &FlvVideoTrack,
    config: &crate::h264::AvcConfig,
) -> Result<Vec<u8>, CodecError> {
    let mut annex_b = Vec::new();
    let mut total = 0u64;
    for sps in &config.sps {
        let added = 4u64
            .checked_add(sps.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("FLV H.264 size overflows".to_string()))?;
        total = total.checked_add(added).ok_or_else(|| {
            CodecError::Unsupported("FLV H.264 size overflows".to_string())
        })?;
        if total > MAX_FLV_H264_BITSTREAM_BYTES {
            return Err(CodecError::Unsupported(
                "FLV H.264 bitstream exceeds the native size budget".to_string(),
            ));
        }
        annex_b.extend_from_slice(&[0, 0, 0, 1]);
        annex_b.extend_from_slice(sps);
    }
    for pps in &config.pps {
        let added = 4u64
            .checked_add(pps.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("FLV H.264 size overflows".to_string()))?;
        total = total.checked_add(added).ok_or_else(|| {
            CodecError::Unsupported("FLV H.264 size overflows".to_string())
        })?;
        if total > MAX_FLV_H264_BITSTREAM_BYTES {
            return Err(CodecError::Unsupported(
                "FLV H.264 bitstream exceeds the native size budget".to_string(),
            ));
        }
        annex_b.extend_from_slice(&[0, 0, 0, 1]);
        annex_b.extend_from_slice(pps);
    }
    for sample in &video.samples {
        let before = annex_b.len();
        avcc_sample_to_annex_b(&sample.data, config.length_size, &mut annex_b)?;
        let added = annex_b.len().saturating_sub(before) as u64;
        total = total.checked_add(added).ok_or_else(|| {
            CodecError::Unsupported("FLV H.264 size overflows".to_string())
        })?;
        if total > MAX_FLV_H264_BITSTREAM_BYTES {
            return Err(CodecError::Unsupported(
                "FLV H.264 bitstream exceeds the native size budget".to_string(),
            ));
        }
    }
    Ok(annex_b)
}

fn decode_flv_audio_track(track: &FlvAudioTrack) -> Result<AudioBuffer, CodecError> {
    let _ = validate_flv_aac_config(&track.audio_specific_config)?;
    let samples: Vec<&[u8]> = track
        .frames
        .iter()
        .map(|frame| frame.data.as_slice())
        .collect();
    crate::aac::decode_aac_samples(&samples, &track.audio_specific_config, 0, None)
}

/// Decode an FLV video track to RGBA frames and its optional raw AAC audio
/// track to PCM16.
pub fn decode_flv(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let demuxed = demux_flv(bytes)?;
    let video = demuxed.video.ok_or_else(|| {
        CodecError::Decode("FLV contains no supported video stream".to_string())
    })?;
    let config = parse_avc_config(&video.avc_config)?;
    let annex_b = build_flv_video_annex_b(&video, &config)?;
    let frames = crate::h264::decode_h264_annexb(&annex_b)?;
    let audio = match &demuxed.audio {
        Some(audio) => Some(decode_flv_audio_track(audio)?),
        None => None,
    };
    Ok((frames, audio))
}

/// Decode only the optional AAC audio track from an FLV stream.
pub fn decode_flv_audio(bytes: &[u8]) -> Result<Option<AudioBuffer>, CodecError> {
    let demuxed = demux_flv(bytes)?;
    match &demuxed.audio {
        Some(audio) => decode_flv_audio_track(audio).map(Some),
        None => Ok(None),
    }
}

fn flv_fps_to_ratio(fps: f64) -> Option<(u32, u32)> {
    if !fps.is_finite() || fps <= 0.0 {
        return None;
    }
    let scaled = (fps * 1_000_000.0).round();
    if !scaled.is_finite() || scaled <= 0.0 || scaled > (u64::MAX as f64) {
        return None;
    }
    crate::media::bounded_rate(scaled as u128, 1_000_000, 100_000)
}

/// Probe FLV metadata without decoding video frames.
pub(crate) fn probe_flv(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let demuxed = demux_flv(bytes)?;
    let metadata = demuxed.metadata.as_ref();
    let mut info = MediaInfo::empty(ContainerFormat::Flv);
    let mut video_duration = None;
    if let Some(video) = &demuxed.video {
        let config = parse_avc_config(&video.avc_config)?;
        let annex_b = build_flv_video_annex_b(video, &config)?;
        let video_info = crate::h264::probe_h264(&annex_b)?;
        info.width = video_info.width;
        info.height = video_info.height;
        let frame_rate = video_info
            .frame_rate
            .or_else(|| metadata.and_then(|m| m.frame_rate.and_then(flv_fps_to_ratio)));
        info.frame_rate = frame_rate;
        let frame_count = video_info
            .frame_count
            .unwrap_or(video.samples.len() as u64);
        info.frame_count = Some(frame_count);
        let duration_ms = video_info.duration_ms.or_else(|| {
            let (numerator, denominator) = frame_rate?;
            let ticks = u128::from(frame_count).checked_mul(u128::from(denominator))?;
            crate::media::ticks_to_ms(ticks, u64::from(numerator))
        });
        video_duration = duration_ms;
        info.has_video = true;
        info.video_codec = Some("h264".to_string());
    }
    let mut audio_duration = None;
    if let Some(audio) = &demuxed.audio {
        let config = validate_flv_aac_config(&audio.audio_specific_config)?;
        let samples_per_frame = if config.is_he_aac() {
            HE_AAC_SAMPLES_PER_FRAME
        } else {
            AAC_LC_SAMPLES_PER_FRAME
        };
        let frame_count = u64::try_from(audio.frames.len()).map_err(|_| {
            CodecError::Unsupported("FLV audio frame count overflows".to_string())
        })?;
        let total_frames = frame_count.checked_mul(samples_per_frame).ok_or_else(|| {
            CodecError::Unsupported("FLV audio sample count overflows".to_string())
        })?;
        let duration_ms = crate::media::ticks_to_ms(
            u128::from(total_frames),
            u64::from(config.output_sample_rate),
        );
        info.has_audio = true;
        info.audio_codec = Some("aac".to_string());
        info.audio_profile = Some(config.profile_label().to_string());
        info.audio_sample_rate = Some(config.output_sample_rate);
        info.audio_channels = Some(u16::from(config.channel_configuration));
        info.audio_sample_frames = Some(total_frames);
        info.audio_duration_ms = duration_ms;
        audio_duration = duration_ms;
    }
    info.duration_ms = video_duration
        .or(audio_duration)
        .or_else(|| metadata.and_then(|m| m.duration_seconds.map(|s| (s * 1000.0).round() as u64)));
    if !info.has_video && !info.has_audio {
        return Err(CodecError::Unsupported(
            "FLV contains no supported media tracks".to_string(),
        ));
    }
    Ok(info)
}

/// Heuristic prefix detection for FLV files.
pub(crate) fn looks_like_flv(prefix: &[u8]) -> bool {
    prefix.len() >= 3 && &prefix[..3] == b"FLV"
}