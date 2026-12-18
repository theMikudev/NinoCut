//! Native AAC adapters (pure Rust via `rusty_aac` and `oxideav-aac`).
//!
//! PCM16 is converted to interleaved f32 in [-1, 1], encoded as raw AAC-LC
//! access units with an AudioSpecificConfig for MP4 `esds`, and decoded back
//! to PCM16. AAC-LC has a 1024-sample encoder priming delay; callers can skip
//! that delay and trim to the original sample count using the MP4 edit list.
//! The ADTS API encodes and decodes HE-AAC v1 (AAC-LC core + SBR) mono/stereo
//! streams with implicit SBR signaling. For M4A/MP4 carriage the HE-AAC access
//! units are stripped from their ADTS headers and paired with an explicit
//! hierarchical SBR AudioSpecificConfig (audioObjectType 5, core sample rate,
//! extension sample rate, inner AAC-LC object type 2) in `esds`; decoding raw
//! HE-AAC access units uses `oxideav-aac`'s raw data block entry point.

use oxideav_aac::adts::AdtsHeader;
use oxideav_aac::decode::StreamDecoder as HeAacStreamDecoder;
use oxideav_aac::he_aac_encoder::{HeAacConfig, HeAacEncoder};
use oxideav_aac::Error as HeAacError;
use rusty_aac::{
    audio_specific_config_bytes, AacDecoder, AacEncoder, AacEncoderConfig, Error as AacError,
};

use crate::{AudioBuffer, CodecError};

const AAC_FRAME_SAMPLES: usize = 1024;
const MAX_AAC_DECODED_BYTES: u64 = 1024 * 1024 * 1024;

/// Encoded AAC-LC access units and stream metadata.
pub(crate) struct AacEncoded {
    pub packets: Vec<Vec<u8>>,
    pub audio_specific_config: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u16,
    pub priming_samples: u32,
    pub input_samples: u64,
    pub bitrate: u32,
    /// Output samples per access unit (`1024` for AAC-LC, `2048` for HE-AAC v1 SBR).
    pub samples_per_packet: u32,
    /// Whether the MP4 track writes an edit list to skip priming and trim to input.
    pub write_edit_list: bool,
    /// Core AAC sample rate (`sample_rate` is the SBR output rate for HE-AAC).
    pub core_sample_rate: u32,
}

fn encode_error(error: AacError) -> CodecError {
    CodecError::Encode(format!("AAC encode failed: {error}"))
}

fn decode_error(error: AacError) -> CodecError {
    CodecError::Decode(format!("AAC decode failed: {error}"))
}

/// Encode a PCM16 buffer as AAC-LC access units.
pub(crate) fn encode_aac(audio: &AudioBuffer, quality: u8) -> Result<AacEncoded, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "AAC quality must be between 1 and 100".to_string(),
        ));
    }
    let bitrate = 32_000u32
        .saturating_add(u32::from(quality).saturating_mul(1_600))
        .clamp(32_000, 256_000);
    encode_aac_with_bitrate(audio, bitrate)
}

/// Encode a PCM16 buffer as AAC-LC access units with an explicit bitrate in
/// bits per second. The supported range is 16..=192 kbps.
pub(crate) fn encode_aac_with_bitrate(
    audio: &AudioBuffer,
    bitrate: u32,
) -> Result<AacEncoded, CodecError> {
    if !(16_000..=192_000).contains(&bitrate) {
        return Err(CodecError::Encode(
            "AAC bitrate must be between 16 and 192 kbps".to_string(),
        ));
    }
    let channels = audio.channels();
    if channels == 0 || channels > 6 {
        return Err(CodecError::Unsupported(
            "native AAC encoding supports 1 to 6 channels".to_string(),
        ));
    }
    let samples = audio.samples();
    if samples.is_empty() {
        return Err(CodecError::InvalidFrame(
            "AAC audio needs at least one sample".to_string(),
        ));
    }
    if samples.len() % usize::from(channels) != 0 {
        return Err(CodecError::InvalidFrame(
            "AAC audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let input_samples = (samples.len() / usize::from(channels)) as u64;
    let interleaved: Vec<f32> = samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect();
    let mut encoder = AacEncoder::new(AacEncoderConfig {
        bitrate_bps: bitrate,
        ..AacEncoderConfig::default()
    });
    encoder
        .push_pcm(&interleaved, channels, audio.sample_rate())
        .map_err(encode_error)?;
    encoder.finish();
    let priming_samples = encoder.priming_samples();
    let _padding_samples = encoder.padding_samples();
    let mut packets = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => {
                if packet.data.is_empty() {
                    return Err(CodecError::Encode(
                        "AAC encoder emitted an empty packet".to_string(),
                    ));
                }
                packets.push(packet.data);
            }
            Err(AacError::Eof) => break,
            Err(AacError::Again) => break,
            Err(error) => return Err(encode_error(error)),
        }
    }
    if packets.is_empty() {
        return Err(CodecError::Encode(
            "AAC encoder produced no access units".to_string(),
        ));
    }
    let audio_specific_config = audio_specific_config_bytes(audio.sample_rate(), channels);
    Ok(AacEncoded {
        packets,
        audio_specific_config,
        sample_rate: audio.sample_rate(),
        channels,
        priming_samples,
        input_samples,
        bitrate,
        samples_per_packet: AAC_FRAME_SAMPLES as u32,
        write_edit_list: true,
        core_sample_rate: audio.sample_rate(),
    })
}

fn write_descriptor_length(out: &mut Vec<u8>, length: usize) {
    let mut bytes = [0u8; 4];
    let mut count = 0usize;
    let mut remaining = length;
    loop {
        bytes[count] = (remaining & 0x7f) as u8;
        remaining >>= 7;
        count += 1;
        if remaining == 0 || count == 4 {
            break;
        }
    }
    for index in (0..count).rev() {
        let mut byte = bytes[index];
        if index != 0 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

fn write_descriptor(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
    out.push(tag);
    write_descriptor_length(out, payload.len());
    out.extend_from_slice(payload);
}

/// Build the `esds` descriptor payload for MP4 `mp4a` sample entries.
pub(crate) fn build_esds(audio_specific_config: &[u8], bitrate: u32) -> Vec<u8> {
    let mut decoder_specific = Vec::new();
    write_descriptor(&mut decoder_specific, 0x05, audio_specific_config);

    let mut decoder_config = Vec::new();
    decoder_config.push(0x40); // MPEG-4 Audio
    decoder_config.push(0x15); // audio stream
    decoder_config.extend_from_slice(&[0, 0, 0]); // bufferSizeDB
    decoder_config.extend_from_slice(&bitrate.to_be_bytes());
    decoder_config.extend_from_slice(&bitrate.to_be_bytes());
    decoder_config.extend_from_slice(&decoder_specific);
    let mut decoder_config_descriptor = Vec::new();
    write_descriptor(&mut decoder_config_descriptor, 0x04, &decoder_config);

    let mut sl_config = Vec::new();
    sl_config.push(0x02);
    let mut sl_config_descriptor = Vec::new();
    write_descriptor(&mut sl_config_descriptor, 0x06, &sl_config);

    let mut es_payload = Vec::new();
    es_payload.extend_from_slice(&[0, 1]); // ES_ID
    es_payload.push(0); // flags
    es_payload.extend_from_slice(&decoder_config_descriptor);
    es_payload.extend_from_slice(&sl_config_descriptor);
    let mut descriptor = Vec::new();
    write_descriptor(&mut descriptor, 0x03, &es_payload);
    descriptor
}

fn parse_descriptor<'a>(
    data: &'a [u8],
    offset: &mut usize,
) -> Result<(u8, &'a [u8]), CodecError> {
    let tag = *data
        .get(*offset)
        .ok_or_else(|| CodecError::Decode("truncated MP4 esds descriptor".to_string()))?;
    *offset += 1;
    let mut length = 0usize;
    let mut count = 0usize;
    loop {
        let byte = *data
            .get(*offset)
            .ok_or_else(|| CodecError::Decode("truncated MP4 esds length".to_string()))?;
        *offset += 1;
        length = length
            .checked_shl(7)
            .map(|value| value | usize::from(byte & 0x7f))
            .ok_or_else(|| CodecError::Decode("MP4 esds length overflows".to_string()))?;
        count += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if count >= 4 {
            return Err(CodecError::Decode(
                "MP4 esds length has more than 4 bytes".to_string(),
            ));
        }
    }
    let end = (*offset)
        .checked_add(length)
        .ok_or_else(|| CodecError::Decode("MP4 esds descriptor overflows".to_string()))?;
    let body = data
        .get(*offset..end)
        .ok_or_else(|| CodecError::Decode("truncated MP4 esds descriptor body".to_string()))?;
    *offset = end;
    Ok((tag, body))
}

/// Extract the AudioSpecificConfig from an `esds` descriptor payload (without
/// the full-box version/flags header).
pub(crate) fn parse_esds_audio_specific_config(payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut offset = 0usize;
    let (tag, es_payload) = parse_descriptor(payload, &mut offset)?;
    if tag != 0x03 {
        return Err(CodecError::Decode(
            "MP4 esds does not start with an ES descriptor".to_string(),
        ));
    }
    if es_payload.len() < 3 {
        return Err(CodecError::Decode("short MP4 ES descriptor".to_string()));
    }
    let flags = es_payload[2];
    let mut inner = 3usize;
    if flags & 0x80 != 0 {
        inner = inner
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 ES descriptor overflows".to_string()))?;
    }
    if flags & 0x40 != 0 {
        let url_length = *es_payload
            .get(inner)
            .ok_or_else(|| CodecError::Decode("truncated MP4 ES URL flag".to_string()))?;
        inner = inner
            .checked_add(1 + usize::from(url_length))
            .ok_or_else(|| CodecError::Decode("MP4 ES URL overflows".to_string()))?;
    }
    if flags & 0x20 != 0 {
        inner = inner
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 ES OCR overflows".to_string()))?;
    }
    if inner > es_payload.len() {
        return Err(CodecError::Decode(
            "MP4 ES descriptor flags exceed descriptor length".to_string(),
        ));
    }
    while inner < es_payload.len() {
        let (tag, body) = parse_descriptor(es_payload, &mut inner)?;
        if tag != 0x04 {
            continue;
        }
        if body.len() < 13 {
            return Err(CodecError::Decode(
                "short MP4 DecoderConfigDescriptor".to_string(),
            ));
        }
        let mut nested = 13usize;
        while nested < body.len() {
            let (nested_tag, nested_body) = parse_descriptor(body, &mut nested)?;
            if nested_tag == 0x05 {
                if nested_body.is_empty() {
                    return Err(CodecError::Decode(
                        "empty MP4 AudioSpecificConfig".to_string(),
                    ));
                }
                return Ok(nested_body.to_vec());
            }
        }
    }
    Err(CodecError::Decode(
        "MP4 esds has no AudioSpecificConfig".to_string(),
    ))
}

/// Parsed AAC AudioSpecificConfig details needed by MP4 probe/decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AacConfigInfo {
    pub outer_aot: u8,
    pub core_aot: u8,
    pub core_sample_rate: u32,
    pub sampling_frequency_index: u8,
    pub output_sample_rate: u32,
    pub channel_configuration: u8,
    pub sbr_present: bool,
    pub ps_present: bool,
}

impl AacConfigInfo {
    pub fn is_he_aac(&self) -> bool {
        self.sbr_present || self.ps_present
    }

    pub fn profile_label(&self) -> &'static str {
        if self.ps_present {
            "heaac_v2"
        } else if self.sbr_present {
            "heaac_v1"
        } else if self.core_aot == 2 {
            "aac_lc"
        } else {
            "aac"
        }
    }
}

/// Parse an AAC AudioSpecificConfig, including explicit hierarchical or
/// backward-compatible SBR/PS signalling, and resolve the output sample rate.
pub(crate) fn parse_aac_config(audio_specific_config: &[u8]) -> Result<AacConfigInfo, CodecError> {
    if audio_specific_config.is_empty() {
        return Err(CodecError::Decode(
            "empty AAC AudioSpecificConfig".to_string(),
        ));
    }
    let (asc, _bits) = oxideav_aac::asc::AudioSpecificConfig::parse(audio_specific_config)
        .map_err(|error| CodecError::Decode(format!("AAC AudioSpecificConfig: {error:?}")))?;
    let output_sample_rate = if asc.sbr_present || asc.ps_present {
        asc.extension_sample_rate
            .unwrap_or_else(|| asc.sample_rate.saturating_mul(2))
    } else {
        asc.sample_rate
    };
    Ok(AacConfigInfo {
        outer_aot: asc.outer_aot,
        core_aot: asc.aot,
        core_sample_rate: asc.sample_rate,
        sampling_frequency_index: asc.sampling_frequency_index,
        output_sample_rate,
        channel_configuration: asc.channel_configuration,
        sbr_present: asc.sbr_present,
        ps_present: asc.ps_present,
    })
}

fn decode_heaac_samples(
    samples: &[&[u8]],
    config: &AacConfigInfo,
    skip_samples: usize,
    trim_samples: Option<usize>,
) -> Result<AudioBuffer, CodecError> {
    if samples.is_empty() {
        return Err(CodecError::Decode(
            "MP4 AAC stream contains no audio frames".to_string(),
        ));
    }
    if samples.len() > MAX_HEAAC_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC frame count exceeds the {MAX_HEAAC_FRAMES}-frame limit"
        )));
    }
    let mut decoder = HeAacStreamDecoder::new();
    if config.is_he_aac() {
        if config.output_sample_rate == config.core_sample_rate {
            decoder.set_sbr_downsampled(true);
        } else if config.output_sample_rate != config.core_sample_rate.saturating_mul(2) {
            return Err(CodecError::Unsupported(format!(
                "HE-AAC extension sample rate {} is not the core rate {} or twice it",
                config.output_sample_rate, config.core_sample_rate
            )));
        }
    }
    let mut pcm: Vec<i16> = Vec::new();
    let mut sample_rate: Option<u32> = None;
    let mut channels: Option<u16> = None;
    for sample in samples {
        if sample.is_empty() {
            return Err(CodecError::Decode(
                "MP4 HE-AAC access unit is empty".to_string(),
            ));
        }
        let frame = decoder
            .decode_raw_data_block(
                config.core_aot,
                config.sampling_frequency_index,
                config.core_sample_rate,
                config.channel_configuration,
                1,
                sample,
            )
            .map_err(map_heaac_decode_error)?;
        if frame.channels == 0 || frame.channels > 8 {
            return Err(CodecError::Decode(format!(
                "HE-AAC decoder returned invalid channel count {}",
                frame.channels
            )));
        }
        if frame.sample_rate == 0 {
            return Err(CodecError::Decode(
                "HE-AAC decoder returned a zero sample rate".to_string(),
            ));
        }
        if frame.pcm.len() % frame.channels != 0 {
            return Err(CodecError::Decode(
                "HE-AAC decoder returned a partial sample frame".to_string(),
            ));
        }
        let frame_channels = u16::try_from(frame.channels)
            .map_err(|_| CodecError::Decode("HE-AAC channel count overflows".to_string()))?;
        match sample_rate {
            Some(expected) if expected != frame.sample_rate => {
                return Err(CodecError::Decode(
                    "HE-AAC sample rate changed mid-stream".to_string(),
                ));
            }
            None => sample_rate = Some(frame.sample_rate),
            _ => {}
        }
        match channels {
            Some(expected) if expected != frame_channels => {
                return Err(CodecError::Decode(
                    "HE-AAC channel count changed mid-stream".to_string(),
                ));
            }
            None => channels = Some(frame_channels),
            _ => {}
        }
        let new_len = pcm
            .len()
            .checked_add(frame.pcm.len())
            .ok_or_else(|| CodecError::Unsupported("HE-AAC sample count overflows".to_string()))?;
        if new_len > MAX_HEAAC_PCM_SAMPLES {
            return Err(CodecError::Unsupported(format!(
                "decoded HE-AAC audio exceeds the {MAX_HEAAC_PCM_SAMPLES}-sample limit"
            )));
        }
        let new_bytes = (new_len as u64)
            .checked_mul(2)
            .ok_or_else(|| CodecError::Unsupported("decoded AAC size overflows".to_string()))?;
        if new_bytes > MAX_AAC_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded AAC audio exceeds the native size budget".to_string(),
            ));
        }
        pcm.extend_from_slice(&frame.pcm);
    }
    let sample_rate = sample_rate.ok_or_else(|| {
        CodecError::Decode("HE-AAC sample rate missing".to_string())
    })?;
    if sample_rate != config.output_sample_rate {
        return Err(CodecError::Decode(format!(
            "HE-AAC decoded sample rate {sample_rate} does not match AudioSpecificConfig {}",
            config.output_sample_rate
        )));
    }
    let channels = channels.ok_or_else(|| {
        CodecError::Decode("HE-AAC channel count missing".to_string())
    })?;
    if pcm.is_empty() {
        return Err(CodecError::Decode(
            "HE-AAC stream decoded no audio".to_string(),
        ));
    }
    let skip = skip_samples.saturating_mul(usize::from(channels));
    let start = skip.min(pcm.len());
    let mut trimmed = pcm[start..].to_vec();
    if let Some(trim_samples) = trim_samples {
        let target = trim_samples.saturating_mul(usize::from(channels));
        if target < trimmed.len() {
            trimmed.truncate(target);
        }
    }
    if trimmed.len() % usize::from(channels) != 0 {
        trimmed.truncate(trimmed.len() - trimmed.len() % usize::from(channels));
    }
    AudioBuffer::new(sample_rate, channels, trimmed)
}

fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let scaled = (sample * 32768.0).round();
    scaled.clamp(-32768.0, 32767.0) as i16
}

/// Decode raw AAC access units to PCM16, optionally skipping priming and
/// trimming to the edit-list sample count.
pub(crate) fn decode_aac_samples(
    samples: &[&[u8]],
    audio_specific_config: &[u8],
    skip_samples: usize,
    trim_samples: Option<usize>,
) -> Result<AudioBuffer, CodecError> {
    let config = parse_aac_config(audio_specific_config)?;
    if config.is_he_aac() {
        return decode_heaac_samples(samples, &config, skip_samples, trim_samples);
    }
    let mut decoder =
        AacDecoder::with_config_bytes(audio_specific_config).map_err(decode_error)?;
    let mut sample_rate: Option<u32> = None;
    let mut channels: Option<u16> = None;
    let mut pcm: Vec<i16> = Vec::new();
    let mut decoded_frames = 0usize;
    for (index, sample) in samples.iter().enumerate() {
        let decoded = decoder
            .decode(sample, Some((index as i64) * AAC_FRAME_SAMPLES as i64))
            .map_err(decode_error)?;
        if decoded.channels == 0 || decoded.channels > 6 {
            return Err(CodecError::Decode(
                "AAC decoder returned an invalid channel count".to_string(),
            ));
        }
        if decoded.samples.len() % usize::from(decoded.channels) != 0 {
            return Err(CodecError::Decode(
                "AAC decoder returned a partial sample frame".to_string(),
            ));
        }
        match sample_rate {
            Some(expected) if expected != decoded.sample_rate => {
                return Err(CodecError::Decode(
                    "AAC sample rate changed mid-stream".to_string(),
                ));
            }
            None => sample_rate = Some(decoded.sample_rate),
            _ => {}
        }
        match channels {
            Some(expected) if expected != decoded.channels => {
                return Err(CodecError::Decode(
                    "AAC channel count changed mid-stream".to_string(),
                ));
            }
            None => channels = Some(decoded.channels),
            _ => {}
        }
        let new_bytes = (pcm.len() + decoded.samples.len())
            .checked_mul(2)
            .map(|bytes| bytes as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded AAC size overflows".to_string()))?;
        if new_bytes > MAX_AAC_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded AAC audio exceeds the native size budget".to_string(),
            ));
        }
        pcm.extend(decoded.samples.iter().map(|sample| f32_to_i16(*sample)));
        decoded_frames = decoded_frames
            .checked_add(decoded.frames())
            .ok_or_else(|| CodecError::Unsupported("decoded AAC frame count overflows".to_string()))?;
    }
    if pcm.is_empty() {
        return Err(CodecError::Decode(
            "MP4 AAC stream contains no audio frames".to_string(),
        ));
    }
    let channels = channels.ok_or_else(|| CodecError::Decode("AAC channel count missing".to_string()))?;
    let sample_rate = sample_rate.ok_or_else(|| CodecError::Decode("AAC sample rate missing".to_string()))?;
    let skip = skip_samples.saturating_mul(usize::from(channels));
    let mut start = skip.min(pcm.len());
    // Keep the PCM16 buffer aligned to whole interleaved frames.
    let frame_bytes = usize::from(channels);
    if start % frame_bytes != 0 {
        start += frame_bytes - (start % frame_bytes);
    }
    let mut trimmed = pcm[start..].to_vec();
    if let Some(trim_samples) = trim_samples {
        let target = trim_samples.saturating_mul(usize::from(channels));
        if target < trimmed.len() {
            trimmed.truncate(target);
        }
    }
    if trimmed.len() % usize::from(channels) != 0 {
        trimmed.truncate(trimmed.len() - trimmed.len() % usize::from(channels));
    }
    let _ = decoded_frames;
    AudioBuffer::new(sample_rate, channels, trimmed)
}

const MAX_HEAAC_CODED_BYTES: usize = 256 * 1024 * 1024;
const MAX_HEAAC_PCM_SAMPLES: usize = 64_000_000;
const MAX_HEAAC_FRAMES: usize = 1_000_000;
const MIN_HEAAC_BITRATE_KBPS: u32 = 8;
const MAX_HEAAC_BITRATE_KBPS: u32 = 192;
const HEAAC_OUTPUT_SAMPLE_RATES: [u32; 9] = [
    16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000,
];

fn map_heaac_encode_error(error: HeAacError) -> CodecError {
    match error {
        HeAacError::NotImplemented
        | HeAacError::EncoderInvalidConfig
        | HeAacError::SbrFreqBandInvalid
        | HeAacError::SbrUnsupportedFrameFamily => {
            CodecError::Unsupported(format!("HE-AAC encode: {error:?}"))
        }
        other => CodecError::Encode(format!("HE-AAC encode failed: {other:?}")),
    }
}

fn map_heaac_decode_error(error: HeAacError) -> CodecError {
    match error {
        HeAacError::NotImplemented => {
            CodecError::Unsupported(format!("HE-AAC decode: {error:?}"))
        }
        other => CodecError::Decode(format!("HE-AAC decode failed: {other:?}")),
    }
}

/// Whether a byte prefix starts with an ADTS frame header.
pub(crate) fn looks_like_adts(prefix: &[u8]) -> bool {
    if prefix.len() < 7 {
        return false;
    }
    if prefix[0] != 0xff || (prefix[1] & 0xf6) != 0xf0 {
        return false;
    }
    let sample_rate_index = (prefix[2] >> 2) & 0x0f;
    if sample_rate_index >= 13 {
        return false;
    }
    let frame_length = (u32::from(prefix[3] & 0x03) << 11)
        | (u32::from(prefix[4]) << 3)
        | u32::from(prefix[5] >> 5);
    let header_len = if prefix[1] & 0x01 != 0 { 7 } else { 9 };
    frame_length as usize >= header_len
}

fn adts_channel_count(channel_configuration: u8) -> Option<u16> {
    match channel_configuration {
        0 => None,
        1 => Some(1),
        2 => Some(2),
        3 => Some(3),
        4 => Some(4),
        5 => Some(5),
        6 => Some(6),
        7 => Some(8),
        _ => None,
    }
}

fn heaac_encoder(audio: &AudioBuffer, bitrate_kbps: u32) -> Result<HeAacEncoder, CodecError> {
    let channels = audio.channels();
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC v1 encoding supports mono or stereo, got {channels} channels"
        )));
    }
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "HE-AAC encoding requires at least one sample".to_string(),
        ));
    }
    if !HEAAC_OUTPUT_SAMPLE_RATES.contains(&audio.sample_rate()) {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC encoding does not support {} Hz",
            audio.sample_rate()
        )));
    }
    if !(MIN_HEAAC_BITRATE_KBPS..=MAX_HEAAC_BITRATE_KBPS).contains(&bitrate_kbps) {
        return Err(CodecError::Encode(format!(
            "HE-AAC bitrate must be {MIN_HEAAC_BITRATE_KBPS}..={MAX_HEAAC_BITRATE_KBPS} kbps"
        )));
    }
    if audio.samples().len() > MAX_HEAAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC input exceeds the {MAX_HEAAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let bitrate = bitrate_kbps
        .checked_mul(1_000)
        .ok_or_else(|| CodecError::Encode("HE-AAC bitrate overflows".to_string()))?;
    HeAacEncoder::new(HeAacConfig::new(
        audio.sample_rate(),
        channels as u8,
        bitrate,
    ))
    .map_err(map_heaac_encode_error)
}

/// Encode PCM16 audio as HE-AAC v1 (AAC-LC core + SBR) in an ADTS stream.
///
/// Supports mono and stereo at SBR output rates 16000, 22050, 24000, 32000,
/// 44100, 48000, 64000, 88200, and 96000 Hz (subject to the encoder's SBR
/// band tables) and a target bitrate of 8 through 192 kbps. Each ADTS frame
/// carries the AAC-LC core rate and SBR is signalled implicitly in the fill
/// element, as required for standard ADTS HE-AAC carriage. Output is
/// deterministic for the same input. Empty input returns `InvalidFrame`;
/// unsupported sample rates or channel counts return `Unsupported`; an
/// out-of-range bitrate returns `Encode`. The encoder adds its normal priming
/// delay; [`decode_heaac_adts`] returns every decoded SBR frame.
pub fn encode_heaac_adts(audio: &AudioBuffer, bitrate_kbps: u32) -> Result<Vec<u8>, CodecError> {
    let mut encoder = heaac_encoder(audio, bitrate_kbps)?;
    let bytes = encoder
        .encode_all(audio.samples())
        .map_err(map_heaac_encode_error)?;
    if bytes.is_empty() {
        return Err(CodecError::Encode(
            "HE-AAC encoder produced no ADTS frames".to_string(),
        ));
    }
    if bytes.len() > MAX_HEAAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC output exceeds the {MAX_HEAAC_CODED_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Encode PCM16 audio as raw HE-AAC v1 access units plus an explicit
/// hierarchical SBR AudioSpecificConfig for M4A/MP4 `mp4a`/`esds` carriage.
///
/// Accepts the same mono/stereo inputs, SBR output rates, and 8..=192 kbps
/// bitrate range as [`encode_heaac_adts`]. Each ADTS frame emitted by the
/// encoder is stripped to its raw data block payload; the AudioSpecificConfig
/// uses audioObjectType 5 with the core sample rate, extension (SBR) sample
/// rate, and inner AAC-LC object type 2. The returned track has 2048 output
/// samples per access unit and no edit-list trim (decoded PCM includes the
/// encoder priming and flush frames, matching the ADTS API).
pub(crate) fn encode_heaac_packets(
    audio: &AudioBuffer,
    bitrate_kbps: u32,
) -> Result<AacEncoded, CodecError> {
    let mut encoder = heaac_encoder(audio, bitrate_kbps)?;
    let adts = encoder
        .encode_all(audio.samples())
        .map_err(map_heaac_encode_error)?;
    if adts.is_empty() {
        return Err(CodecError::Encode(
            "HE-AAC encoder produced no access units".to_string(),
        ));
    }
    if adts.len() > MAX_HEAAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC output exceeds the {MAX_HEAAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut packets = Vec::new();
    let mut position = 0usize;
    while position < adts.len() {
        if adts.len() - position < 7 {
            return Err(CodecError::Encode(
                "HE-AAC encoder emitted a truncated ADTS frame".to_string(),
            ));
        }
        let (header, payload_offset) = AdtsHeader::parse(&adts[position..])
            .map_err(map_heaac_encode_error)?;
        let frame_len = usize::from(header.aac_frame_length);
        if frame_len < payload_offset {
            return Err(CodecError::Encode(
                "HE-AAC ADTS frame length is smaller than its header".to_string(),
            ));
        }
        let frame_end = position
            .checked_add(frame_len)
            .ok_or_else(|| CodecError::Encode("HE-AAC frame offset overflows".to_string()))?;
        if frame_end > adts.len() {
            return Err(CodecError::Encode(
                "HE-AAC encoder emitted a truncated ADTS frame".to_string(),
            ));
        }
        let payload = &adts[position + payload_offset..frame_end];
        if payload.is_empty() {
            return Err(CodecError::Encode(
                "HE-AAC encoder emitted an empty access unit".to_string(),
            ));
        }
        if packets.len() >= MAX_HEAAC_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "HE-AAC frame count exceeds the {MAX_HEAAC_FRAMES}-frame limit"
            )));
        }
        packets.push(payload.to_vec());
        position = frame_end;
    }
    if packets.is_empty() {
        return Err(CodecError::Encode(
            "HE-AAC encoder produced no access units".to_string(),
        ));
    }
    let audio_specific_config = encoder.audio_specific_config(true);
    let channels = audio.channels();
    let bitrate = bitrate_kbps
        .checked_mul(1_000)
        .ok_or_else(|| CodecError::Encode("HE-AAC bitrate overflows".to_string()))?;
    Ok(AacEncoded {
        packets,
        audio_specific_config,
        sample_rate: audio.sample_rate(),
        channels,
        priming_samples: 0,
        input_samples: (audio.samples().len() / usize::from(channels)) as u64,
        bitrate,
        samples_per_packet: 2048,
        write_edit_list: false,
        core_sample_rate: encoder.core_sample_rate(),
    })
}

/// Decode an HE-AAC ADTS byte stream into PCM16 audio.
///
/// Walks consecutive standard ADTS frames (verifying frame lengths and any
/// ADTS CRC through the underlying pure-Rust decoder), decodes the AAC-LC core
/// with implicit SBR extension data, and returns the SBR output rate and
/// channel count. All decoded frames are returned without gapless trimming.
/// Input bytes, frame count, and PCM samples are bounded; malformed or
/// truncated ADTS streams and trailing garbage return `CodecError::Decode`;
/// size caps and unimplemented codec tools return `CodecError::Unsupported`.
pub fn decode_heaac_adts(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("HE-AAC ADTS input is empty".to_string()));
    }
    if bytes.len() > MAX_HEAAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC ADTS input exceeds the {MAX_HEAAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut decoder = HeAacStreamDecoder::new();
    let mut pcm: Vec<i16> = Vec::new();
    let mut position = 0usize;
    let mut frames = 0usize;
    let mut sample_rate: Option<u32> = None;
    let mut channels: Option<u16> = None;
    while position < bytes.len() {
        if bytes.len() - position < 7 {
            return Err(CodecError::Decode(
                "trailing bytes after the last ADTS frame".to_string(),
            ));
        }
        let (header, payload_offset) = AdtsHeader::parse(&bytes[position..])
            .map_err(map_heaac_decode_error)?;
        let frame_len = usize::from(header.aac_frame_length);
        if frame_len < payload_offset {
            return Err(CodecError::Decode(
                "ADTS frame length is smaller than its header".to_string(),
            ));
        }
        let frame_end = position
            .checked_add(frame_len)
            .ok_or_else(|| CodecError::Decode("ADTS frame offset overflows".to_string()))?;
        if frame_end > bytes.len() {
            return Err(CodecError::Decode("truncated ADTS frame".to_string()));
        }
        frames = frames
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("ADTS frame count overflows".to_string()))?;
        if frames > MAX_HEAAC_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "ADTS frame count exceeds the {MAX_HEAAC_FRAMES}-frame limit"
            )));
        }
        let frame = decoder
            .decode_adts_frame(&bytes[position..frame_end])
            .map_err(map_heaac_decode_error)?;
        if frame.channels == 0 || frame.channels > 8 {
            return Err(CodecError::Decode(format!(
                "HE-AAC decoder returned invalid channel count {}",
                frame.channels
            )));
        }
        if frame.sample_rate == 0 {
            return Err(CodecError::Decode(
                "HE-AAC decoder returned a zero sample rate".to_string(),
            ));
        }
        if frame.pcm.len() % frame.channels != 0 {
            return Err(CodecError::Decode(
                "HE-AAC decoder returned a partial sample frame".to_string(),
            ));
        }
        let frame_channels = u16::try_from(frame.channels)
            .map_err(|_| CodecError::Decode("HE-AAC channel count overflows".to_string()))?;
        match sample_rate {
            Some(expected) if expected != frame.sample_rate => {
                return Err(CodecError::Decode(
                    "HE-AAC sample rate changed mid-stream".to_string(),
                ));
            }
            None => sample_rate = Some(frame.sample_rate),
            _ => {}
        }
        match channels {
            Some(expected) if expected != frame_channels => {
                return Err(CodecError::Decode(
                    "HE-AAC channel count changed mid-stream".to_string(),
                ));
            }
            None => channels = Some(frame_channels),
            _ => {}
        }
        let new_len = pcm
            .len()
            .checked_add(frame.pcm.len())
            .ok_or_else(|| CodecError::Unsupported("HE-AAC sample count overflows".to_string()))?;
        if new_len > MAX_HEAAC_PCM_SAMPLES {
            return Err(CodecError::Unsupported(format!(
                "decoded HE-AAC audio exceeds the {MAX_HEAAC_PCM_SAMPLES}-sample limit"
            )));
        }
        pcm.extend_from_slice(&frame.pcm);
        position = frame_end;
    }
    let sample_rate = sample_rate.ok_or_else(|| {
        CodecError::Decode("ADTS stream contains no audio frames".to_string())
    })?;
    let channels = channels.ok_or_else(|| {
        CodecError::Decode("ADTS stream contains no audio frames".to_string())
    })?;
    if pcm.is_empty() {
        return Err(CodecError::Decode(
            "ADTS stream decoded no audio".to_string(),
        ));
    }
    AudioBuffer::new(sample_rate, channels, pcm)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Probe an ADTS AAC stream from its frame headers.
///
/// Reports the ADTS-signalled core sample rate, channel count, and duration
/// derived from the frame count (one 1024-sample core frame per ADTS frame).
/// Implicit SBR doubling is not signalled in ADTS headers, so HE-AAC streams
/// report their core sample rate here; duration is unaffected.
pub(crate) fn probe_heaac_adts(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("HE-AAC ADTS input is empty".to_string()));
    }
    if bytes.len() > MAX_HEAAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HE-AAC ADTS input exceeds the {MAX_HEAAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut position = 0usize;
    let mut frames = 0u64;
    let mut first: Option<AdtsHeader> = None;
    while position < bytes.len() {
        if bytes.len() - position < 7 {
            return Err(CodecError::Decode(
                "trailing bytes after the last ADTS frame".to_string(),
            ));
        }
        let (header, payload_offset) = AdtsHeader::parse(&bytes[position..])
            .map_err(map_heaac_decode_error)?;
        let frame_len = usize::from(header.aac_frame_length);
        if frame_len < payload_offset {
            return Err(CodecError::Decode(
                "ADTS frame length is smaller than its header".to_string(),
            ));
        }
        let frame_end = position
            .checked_add(frame_len)
            .ok_or_else(|| CodecError::Decode("ADTS frame offset overflows".to_string()))?;
        if frame_end > bytes.len() {
            return Err(CodecError::Decode("truncated ADTS frame".to_string()));
        }
        if let Some(first_header) = first {
            if header.sample_rate() != first_header.sample_rate()
                || header.channel_configuration != first_header.channel_configuration
            {
                return Err(CodecError::Decode(
                    "ADTS stream changes format between frames".to_string(),
                ));
            }
        } else {
            first = Some(header);
        }
        frames = frames
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("ADTS frame count overflows".to_string()))?;
        if frames > MAX_HEAAC_FRAMES as u64 {
            return Err(CodecError::Unsupported(format!(
                "ADTS frame count exceeds the {MAX_HEAAC_FRAMES}-frame limit"
            )));
        }
        position = frame_end;
    }
    let header = first.ok_or_else(|| {
        CodecError::Decode("ADTS stream contains no frames".to_string())
    })?;
    let sample_rate = header.sample_rate();
    if sample_rate == 0 {
        return Err(CodecError::Decode(
            "ADTS stream has a zero sample rate".to_string(),
        ));
    }
    let total_samples = frames
        .checked_mul(1024)
        .ok_or_else(|| CodecError::Unsupported("ADTS sample count overflows".to_string()))?;
    if total_samples > MAX_HEAAC_PCM_SAMPLES as u64 {
        return Err(CodecError::Unsupported(format!(
            "ADTS stream exceeds the {MAX_HEAAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let duration_ms = u64::try_from(
        u128::from(total_samples) * 1_000 / u128::from(sample_rate),
    )
    .ok();
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::AacAdts);
    info.has_audio = true;
    info.audio_codec = Some("aac".to_string());
    info.audio_sample_rate = Some(sample_rate);
    info.audio_channels = adts_channel_count(header.channel_configuration);
    info.audio_sample_frames = Some(total_samples);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::{
        build_esds, decode_aac_samples, encode_aac, encode_heaac_packets, parse_aac_config,
        parse_esds_audio_specific_config,
    };
    use crate::AudioBuffer;

    #[test]
    fn aac_round_trips_pcm_and_esds() {
        let mut samples = Vec::new();
        for index in 0..4096usize {
            let phase = (index as f32 * 440.0 / 8000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 16000.0).round() as i16);
        }
        let audio = AudioBuffer::new(8000, 1, samples).unwrap();
        let encoded = encode_aac(&audio, 80).unwrap();
        assert!(!encoded.packets.is_empty());
        assert_eq!(encoded.sample_rate, 8000);
        assert_eq!(encoded.channels, 1);
        let esds = build_esds(&encoded.audio_specific_config, encoded.bitrate);
        assert_eq!(
            parse_esds_audio_specific_config(&esds).unwrap(),
            encoded.audio_specific_config
        );
        let sample_refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded = decode_aac_samples(
            &sample_refs,
            &encoded.audio_specific_config,
            encoded.priming_samples as usize,
            Some(encoded.input_samples as usize),
        )
        .unwrap();
        assert_eq!(decoded.sample_rate(), 8000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        let energy: f64 = decoded
            .samples()
            .iter()
            .map(|sample| f64::from(*sample).powi(2))
            .sum();
        assert!(energy > 0.0, "decoded AAC must not be silent");
    }

    #[test]
    fn aac_rejects_bad_esds() {
        assert!(parse_esds_audio_specific_config(&[]).is_err());
        assert!(parse_esds_audio_specific_config(&[0x03, 0x80]).is_err());
    }

    #[test]
    fn heaac_hierarchical_asc_parses_in_oxideav_and_rusty_aac() {
        let mut samples = Vec::new();
        for index in 0..9_600usize {
            let phase = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 16000.0).round() as i16);
        }
        let audio = AudioBuffer::new(48_000, 1, samples).unwrap();
        let encoded = encode_heaac_packets(&audio, 32).unwrap();
        assert_eq!(encoded.sample_rate, 48_000);
        assert_eq!(encoded.core_sample_rate, 24_000);
        assert_eq!(encoded.samples_per_packet, 2048);
        assert!(!encoded.write_edit_list);
        assert!(!encoded.packets.is_empty());

        let config = parse_aac_config(&encoded.audio_specific_config).unwrap();
        assert_eq!(config.outer_aot, 5);
        assert_eq!(config.core_aot, 2);
        assert_eq!(config.core_sample_rate, 24_000);
        assert_eq!(config.output_sample_rate, 48_000);
        assert_eq!(config.channel_configuration, 1);
        assert!(config.sbr_present);
        assert!(!config.ps_present);
        assert_eq!(config.profile_label(), "heaac_v1");

        let (oxide_asc, _) =
            oxideav_aac::asc::AudioSpecificConfig::parse(&encoded.audio_specific_config)
                .unwrap();
        assert_eq!(oxide_asc.outer_aot, 5);
        assert_eq!(oxide_asc.aot, 2);
        assert_eq!(oxide_asc.sample_rate, 24_000);
        assert_eq!(oxide_asc.extension_sample_rate, Some(48_000));
        assert!(oxide_asc.sbr_present);

        let legacy =
            rusty_aac::parse_audio_specific_config(&encoded.audio_specific_config).unwrap();
        assert_eq!(legacy.object_type, 5);
        assert_eq!(legacy.sample_rate, 24_000);
        assert_eq!(legacy.channels, 1);
        let full = rusty_aac::config::parse(&encoded.audio_specific_config).unwrap();
        assert!(full.sbr);
        assert_eq!(full.sample_rate, 24_000);
        assert_eq!(full.ext_sample_rate, 48_000);

        let esds = build_esds(&encoded.audio_specific_config, encoded.bitrate);
        assert_eq!(
            parse_esds_audio_specific_config(&esds).unwrap(),
            encoded.audio_specific_config
        );
    }
}