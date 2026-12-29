//! Native Opus adapter (pure Rust via `rusty-opus`).
//!
//! PCM16 audio is converted to interleaved f32 in [-1, 1], encoded as 20 ms
//! Opus frames, and stored with an RFC 7845 `OpusHead` for WebM
//! `CodecPrivate`. Encoding pins the CELT-only music mode at 48 kHz, whose
//! codec delay is 120 samples (2.5 ms); callers skip that pre-skip on decode
//! and trim the trailing zero padding using the WebM `DiscardPadding` value.
//!
//! `rusty-opus` is built with `default-features = false`, keeping the
//! development `research` and `profile` features off. The crate documents one
//! environment knob, `RUSTY_OPUS_ISA`, which only caps SIMD selection; its
//! kernels are specified to produce identical output.

use rusty_opus::multistream::{ChannelLayout, OpusMSDecoder};
use rusty_opus::repacketizer::Repacketizer;
use rusty_opus::{Application, Error as OpusError, OpusDecoder, OpusEncoder, SignalType};

use crate::{AudioBuffer, CodecError};

pub(crate) const OPUS_SAMPLE_RATE: u32 = 48_000;
pub(crate) const OPUS_FRAME_SAMPLES: usize = 960;
pub(crate) const OPUS_PRE_SKIP: u32 = 120;
pub(crate) const MAX_OPUS_PACKETS: usize = 1_000_000;
const OPUS_MAX_FRAME_SAMPLES: usize = 5_760; // 120 ms at 48 kHz
const OPUS_MAX_PACKET_BYTES: usize = 65_536;
pub(crate) const MAX_OPUS_ENCODED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_OPUS_DECODED_BYTES: u64 = 1024 * 1024 * 1024;
const OPUS_ENCODER_BUFFER: usize = 4000;

/// Encoded Opus packets and stream metadata for WebM muxing.
#[derive(Debug)]
pub(crate) struct OpusEncoded {
    /// Raw Opus packets in presentation order.
    pub packets: Vec<Vec<u8>>,
    /// RFC 7845 `OpusHead` payload (mapping family 0, output gain 0).
    pub opus_head: Vec<u8>,
    /// Channel count (1 or 2).
    pub channels: u16,
    /// Input samples per channel before padding.
    pub input_samples: u64,
    /// Trailing zero-padding duration in nanoseconds for the final packet.
    pub discard_padding_ns: u64,
}

/// Parsed RFC 7845 `OpusHead` fields used by the native subset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OpusHead {
    pub channels: u16,
    pub pre_skip: u32,
    pub input_sample_rate: u32,
    /// Ogg Opus channel mapping table for mapping family 1 (entries below the
    /// decoded channel count or 255 for silence). `None` is the identity
    /// mapping of mapping family 0.
    pub channel_mapping: Option<Vec<u8>>,
    /// RFC 7845 mapping-family-1 stream count (0 for mapping family 0).
    pub stream_count: u8,
    /// RFC 7845 mapping-family-1 coupled stream count (0 for mapping family 0).
    pub coupled_count: u8,
}

fn encode_error(error: OpusError) -> CodecError {
    CodecError::Encode(format!("Opus encode failed: {error}"))
}

fn decode_error(error: OpusError) -> CodecError {
    CodecError::Decode(format!("Opus decode failed: {error}"))
}

/// Validate and parse an `OpusHead` identification header.
pub(crate) fn parse_opus_head(bytes: &[u8]) -> Result<OpusHead, CodecError> {
    if bytes.len() < 8 || &bytes[..8] != b"OpusHead" {
        return Err(CodecError::Decode(
            "invalid OpusHead magic".to_string(),
        ));
    }
    if bytes.len() < 19 {
        return Err(CodecError::Decode("short OpusHead".to_string()));
    }
    let version = bytes[8];
    if version != 1 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead version {version} is not supported"
        )));
    }
    let channels = u16::from(bytes[9]);
    if channels == 0 || channels > 2 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead channel count {channels} is not supported (only 1 or 2)"
        )));
    }
    let pre_skip = u32::from(u16::from_le_bytes([bytes[10], bytes[11]]));
    let input_sample_rate =
        u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let output_gain = i16::from_le_bytes([bytes[16], bytes[17]]);
    let mapping_family = bytes[18];
    if output_gain != 0 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead output gain {output_gain} is not supported"
        )));
    }
    if mapping_family != 0 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead mapping family {mapping_family} is not supported"
        )));
    }
    if bytes.len() != 19 {
        return Err(CodecError::Decode(format!(
            "OpusHead has {} unexpected trailing byte(s)",
            bytes.len() - 19
        )));
    }
    Ok(OpusHead {
        channels,
        pre_skip,
        input_sample_rate,
        channel_mapping: None,
        stream_count: 0,
        coupled_count: 0,
    })
}

/// Validate and parse an `OpusHead` for Ogg Opus, supporting mapping family 0
/// (mono/stereo identity) and mapping family 1 (up to 8 channels with RFC 7845
/// stream/coupled counts and channel mapping table).
pub(crate) fn parse_opus_head_ogg(bytes: &[u8]) -> Result<OpusHead, CodecError> {
    if bytes.len() < 8 || &bytes[..8] != b"OpusHead" {
        return Err(CodecError::Decode("invalid OpusHead magic".to_string()));
    }
    if bytes.len() < 19 {
        return Err(CodecError::Decode("short OpusHead".to_string()));
    }
    let version = bytes[8];
    if version != 1 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead version {version} is not supported"
        )));
    }
    let channels = u16::from(bytes[9]);
    if channels == 0 || channels > 8 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead channel count {channels} is not supported (only 1 to 8)"
        )));
    }
    let pre_skip = u32::from(u16::from_le_bytes([bytes[10], bytes[11]]));
    let input_sample_rate =
        u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let output_gain = i16::from_le_bytes([bytes[16], bytes[17]]);
    if output_gain != 0 {
        return Err(CodecError::Unsupported(format!(
            "OpusHead output gain {output_gain} is not supported"
        )));
    }
    let mapping_family = bytes[18];
    let (channel_mapping, stream_count, coupled_count) = match mapping_family {
        0 => {
            if channels > 2 {
                return Err(CodecError::Unsupported(format!(
                    "OpusHead mapping family 0 supports 1 or 2 channels, got {channels}"
                )));
            }
            if bytes.len() != 19 {
                return Err(CodecError::Decode(format!(
                    "OpusHead has {} unexpected trailing byte(s)",
                    bytes.len() - 19
                )));
            }
            (None, 0u8, 0u8)
        }
        1 => {
            let expected = 21usize
                .checked_add(usize::from(channels))
                .ok_or_else(|| CodecError::Decode("OpusHead length overflows".to_string()))?;
            if bytes.len() != expected {
                return Err(CodecError::Decode(format!(
                    "OpusHead mapping family 1 has {} byte(s), expected {expected}",
                    bytes.len()
                )));
            }
            let stream_count = bytes[19];
            let coupled_count = bytes[20];
            if stream_count == 0 || coupled_count > stream_count {
                return Err(CodecError::Decode(format!(
                    "OpusHead mapping family 1 layout N={stream_count}, M={coupled_count} is invalid"
                )));
            }
            let decoded_channels = usize::from(stream_count) + usize::from(coupled_count);
            if decoded_channels > 255 {
                return Err(CodecError::Decode(
                    "OpusHead mapping family 1 declares more than 255 decoded channels".to_string(),
                ));
            }
            let mapping_bytes = bytes
                .get(21..expected)
                .ok_or_else(|| CodecError::Decode("short OpusHead mapping table".to_string()))?;
            for &value in mapping_bytes {
                if value != 255 && usize::from(value) >= decoded_channels {
                    return Err(CodecError::Decode(format!(
                        "OpusHead channel mapping entry {value} is out of range"
                    )));
                }
            }
            let mapping = mapping_bytes.to_vec();
            ChannelLayout::new(
                usize::from(channels),
                usize::from(stream_count),
                usize::from(coupled_count),
                mapping.clone(),
            )
            .map_err(|error| {
                CodecError::Decode(format!("OpusHead channel layout is invalid: {error}"))
            })?;
            (Some(mapping), stream_count, coupled_count)
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "OpusHead mapping family {other} is not supported"
            )));
        }
    };
    Ok(OpusHead {
        channels,
        pre_skip,
        input_sample_rate,
        channel_mapping,
        stream_count,
        coupled_count,
    })
}

/// Build an RFC 7845 `OpusHead` for a 1- or 2-channel mapping-family-0 stream.
pub(crate) fn build_opus_head(
    channels: u16,
    pre_skip: u32,
    input_sample_rate: u32,
) -> Result<Vec<u8>, CodecError> {
    if channels == 0 || channels > 2 {
        return Err(CodecError::Unsupported(
            "OpusHead supports 1 or 2 channels".to_string(),
        ));
    }
    let pre_skip_u16 = u16::try_from(pre_skip)
        .map_err(|_| CodecError::Unsupported("Opus pre-skip exceeds 16 bits".to_string()))?;
    let mut out = Vec::with_capacity(19);
    out.extend_from_slice(b"OpusHead");
    out.push(1);
    out.push(channels as u8);
    out.extend_from_slice(&pre_skip_u16.to_le_bytes());
    out.extend_from_slice(&input_sample_rate.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out.push(0);
    Ok(out)
}

/// Build an RFC 7845 mapping-family-1 `OpusHead` with an explicit channel
/// layout.
pub(crate) fn build_opus_head_multistream(
    channels: u16,
    pre_skip: u32,
    input_sample_rate: u32,
    stream_count: u8,
    coupled_count: u8,
    mapping: &[u8],
) -> Result<Vec<u8>, CodecError> {
    if channels == 0 || channels > 8 || mapping.len() != usize::from(channels) {
        return Err(CodecError::Unsupported(
            "OpusHead multistream layout is invalid".to_string(),
        ));
    }
    let pre_skip_u16 = u16::try_from(pre_skip)
        .map_err(|_| CodecError::Unsupported("Opus pre-skip exceeds 16 bits".to_string()))?;
    let mut out = Vec::with_capacity(21 + mapping.len());
    out.extend_from_slice(b"OpusHead");
    out.push(1);
    out.push(channels as u8);
    out.extend_from_slice(&pre_skip_u16.to_le_bytes());
    out.extend_from_slice(&input_sample_rate.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out.push(1);
    out.push(stream_count);
    out.push(coupled_count);
    out.extend_from_slice(mapping);
    Ok(out)
}

fn padding_ns_from_samples(samples: u64) -> Result<u64, CodecError> {
    let numerator = u128::from(samples)
        .checked_mul(1_000_000_000)
        .ok_or_else(|| CodecError::Encode("Opus padding duration overflows".to_string()))?;
    let nanoseconds = (numerator + u128::from(OPUS_SAMPLE_RATE / 2))
        / u128::from(OPUS_SAMPLE_RATE);
    u64::try_from(nanoseconds)
        .map_err(|_| CodecError::Encode("Opus padding duration overflows".to_string()))
}

/// Convert a DiscardPadding duration in nanoseconds to 48 kHz samples.
pub(crate) fn padding_samples_from_ns(nanoseconds: u64) -> Result<usize, CodecError> {
    let numerator = u128::from(nanoseconds)
        .checked_mul(u128::from(OPUS_SAMPLE_RATE))
        .ok_or_else(|| CodecError::Decode("Opus DiscardPadding overflows".to_string()))?;
    let samples = (numerator + 500_000_000) / 1_000_000_000;
    usize::try_from(samples)
        .map_err(|_| CodecError::Decode("Opus DiscardPadding exceeds the sample budget".to_string()))
}

/// Encode a 48 kHz PCM16 buffer as 20 ms Opus packets with an `OpusHead`.
pub(crate) fn encode_opus(audio: &AudioBuffer, quality: u8) -> Result<OpusEncoded, CodecError> {
    if quality > 100 {
        return Err(CodecError::Encode(
            "Opus quality must be between 0 and 100".to_string(),
        ));
    }
    if audio.sample_rate() != OPUS_SAMPLE_RATE {
        return Err(CodecError::Unsupported(format!(
            "native Opus encoding requires a 48000 Hz sample rate, got {}",
            audio.sample_rate()
        )));
    }
    let channels = audio.channels();
    if channels == 0 || channels > 2 {
        return Err(CodecError::Unsupported(
            "native Opus encoding supports 1 or 2 channels".to_string(),
        ));
    }
    let channels_usize = usize::from(channels);
    let samples = audio.samples();
    if samples.is_empty() {
        return Err(CodecError::InvalidFrame(
            "Opus audio needs at least one sample".to_string(),
        ));
    }
    if samples.len() % channels_usize != 0 {
        return Err(CodecError::InvalidFrame(
            "Opus audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let input_samples = (samples.len() / channels_usize) as u64;
    // The decoder outputs one pre-skip of leading samples, so encode enough
    // frames (zero-padded at the end) for pre-skip + all input to be present.
    let needed_samples = input_samples
        .checked_add(u64::from(OPUS_PRE_SKIP))
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    let frame_samples_u64 = OPUS_FRAME_SAMPLES as u64;
    let packet_count_u64 = needed_samples
        .checked_add(frame_samples_u64 - 1)
        .ok_or_else(|| CodecError::Unsupported("Opus packet count overflows".to_string()))?
        / frame_samples_u64;
    let packet_count = usize::try_from(packet_count_u64)
        .map_err(|_| CodecError::Unsupported("Opus packet count overflows".to_string()))?;
    if packet_count == 0 || packet_count > MAX_OPUS_PACKETS {
        return Err(CodecError::Unsupported(
            "Opus audio exceeds the native packet limit".to_string(),
        ));
    }
    let quality_u32 = u32::from(quality);
    let bitrate = if channels == 1 {
        24_000 + (72_000 * quality_u32) / 100
    } else {
        32_000 + (128_000 * quality_u32) / 100
    };
    let mut encoder =
        OpusEncoder::new(OPUS_SAMPLE_RATE as i32, channels_usize, Application::Audio)
            .map_err(encode_error)?;
    encoder.bitrate_bps = i32::try_from(bitrate)
        .map_err(|_| CodecError::Unsupported("Opus bitrate overflows".to_string()))?;
    encoder.complexity = 9;
    encoder.use_cbr = false;
    encoder.use_inband_fec = false;
    encoder.use_dtx = false;
    encoder.packet_loss_perc = 0;
    // Input is sourced from PCM16; mirrors opus_demo's s16 depth setting.
    encoder.lsb_depth = 16;
    // Pin music/CELT-only mode so every input uses the same fixed 120-sample
    // codec delay and the OpusHead pre-skip stays valid regardless of content.
    encoder.signal_type = Some(SignalType::Music);

    let mut packets = Vec::with_capacity(packet_count);
    let mut frame = vec![0.0f32; OPUS_FRAME_SAMPLES * channels_usize];
    let mut packet_buffer = vec![0u8; OPUS_ENCODER_BUFFER];
    let mut total_bytes = 0u64;
    let input_samples_usize = samples.len() / channels_usize;
    for packet_index in 0..packet_count {
        frame.fill(0.0);
        let start = packet_index.saturating_mul(OPUS_FRAME_SAMPLES);
        if start < input_samples_usize {
            let end = (start + OPUS_FRAME_SAMPLES).min(input_samples_usize);
            let source = &samples[start * channels_usize..end * channels_usize];
            for (target, source) in frame.iter_mut().zip(source.iter()) {
                *target = f32::from(*source) / 32768.0;
            }
        }
        let written = encoder
            .encode(&frame, OPUS_FRAME_SAMPLES, &mut packet_buffer)
            .map_err(encode_error)?;
        if written == 0 {
            return Err(CodecError::Encode(
                "Opus encoder emitted an empty packet".to_string(),
            ));
        }
        if written > packet_buffer.len() {
            return Err(CodecError::Encode(
                "Opus encoder packet exceeds the output buffer".to_string(),
            ));
        }
        total_bytes = total_bytes
            .checked_add(written as u64)
            .ok_or_else(|| CodecError::Unsupported("encoded Opus size overflows".to_string()))?;
        if total_bytes > MAX_OPUS_ENCODED_BYTES {
            return Err(CodecError::Unsupported(
                "encoded Opus stream exceeds the native size budget".to_string(),
            ));
        }
        packets.push(packet_buffer[..written].to_vec());
    }
    let opus_head = build_opus_head(channels, OPUS_PRE_SKIP, OPUS_SAMPLE_RATE)?;
    let decoded_samples = packet_count_u64
        .checked_mul(frame_samples_u64)
        .ok_or_else(|| CodecError::Unsupported("Opus packet count overflows".to_string()))?;
    let expected_end = u64::from(OPUS_PRE_SKIP)
        .checked_add(input_samples)
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    let padding_samples = decoded_samples
        .checked_sub(expected_end)
        .ok_or_else(|| CodecError::Encode("Opus encoder underfilled input samples".to_string()))?;
    let discard_padding_ns = padding_ns_from_samples(padding_samples)?;
    Ok(OpusEncoded {
        packets,
        opus_head,
        channels,
        input_samples,
        discard_padding_ns,
    })
}

/// Encode a 48 kHz PCM16 buffer as 20 ms Opus packets, using mapping family 0
/// for mono/stereo and RFC 7845 mapping family 1 for 3-8 channels.
pub(crate) fn encode_opus_ogg(audio: &AudioBuffer, quality: u8) -> Result<OpusEncoded, CodecError> {
    let channels = audio.channels();
    if channels <= 2 {
        return encode_opus(audio, quality);
    }
    if quality > 100 {
        return Err(CodecError::Encode(
            "Opus quality must be between 0 and 100".to_string(),
        ));
    }
    if audio.sample_rate() != OPUS_SAMPLE_RATE {
        return Err(CodecError::Unsupported(format!(
            "native Opus encoding requires a 48000 Hz sample rate, got {}",
            audio.sample_rate()
        )));
    }
    if channels > 8 {
        return Err(CodecError::Unsupported(
            "native Opus encoding supports 1 to 8 channels".to_string(),
        ));
    }
    let channels_usize = usize::from(channels);
    let samples = audio.samples();
    if samples.is_empty() {
        return Err(CodecError::InvalidFrame(
            "Opus audio needs at least one sample".to_string(),
        ));
    }
    if samples.len() % channels_usize != 0 {
        return Err(CodecError::InvalidFrame(
            "Opus audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let input_samples = (samples.len() / channels_usize) as u64;
    let needed_samples = input_samples
        .checked_add(u64::from(OPUS_PRE_SKIP))
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    let frame_samples_u64 = OPUS_FRAME_SAMPLES as u64;
    let packet_count_u64 = needed_samples
        .checked_add(frame_samples_u64 - 1)
        .ok_or_else(|| CodecError::Unsupported("Opus packet count overflows".to_string()))?
        / frame_samples_u64;
    let packet_count = usize::try_from(packet_count_u64)
        .map_err(|_| CodecError::Unsupported("Opus packet count overflows".to_string()))?;
    if packet_count == 0 || packet_count > MAX_OPUS_PACKETS {
        return Err(CodecError::Unsupported(
            "Opus audio exceeds the native packet limit".to_string(),
        ));
    }
    let layout = ChannelLayout::surround(channels_usize, 1).map_err(encode_error)?;
    if layout.nb_streams > usize::from(u8::MAX) || layout.nb_coupled_streams > usize::from(u8::MAX) {
        return Err(CodecError::Encode(
            "Opus multistream layout exceeds OpusHead field width".to_string(),
        ));
    }
    let total_bitrate_u64 = 32_000u64
        .checked_mul(u64::from(channels))
        .and_then(|base| {
            64_000u64
                .checked_mul(u64::from(channels))
                .and_then(|scale| scale.checked_mul(u64::from(quality)))
                .map(|scaled| base + scaled / 100)
        })
        .ok_or_else(|| CodecError::Unsupported("Opus bitrate overflows".to_string()))?;
    let total_bitrate = i32::try_from(total_bitrate_u64)
        .map_err(|_| CodecError::Unsupported("Opus bitrate overflows".to_string()))?;
    let units = layout.nb_coupled_streams * 2
        + (layout.nb_streams - layout.nb_coupled_streams);
    let per_unit = total_bitrate / i32::try_from(units.max(1))
        .map_err(|_| CodecError::Unsupported("Opus bitrate overflows".to_string()))?;
    let mut encoders = Vec::with_capacity(layout.nb_streams);
    for stream_index in 0..layout.nb_streams {
        let coupled = stream_index < layout.nb_coupled_streams;
        let stream_channels = if coupled { 2 } else { 1 };
        let mut encoder = OpusEncoder::new(OPUS_SAMPLE_RATE as i32, stream_channels, Application::Audio)
            .map_err(encode_error)?;
        encoder.bitrate_bps = if coupled { per_unit.saturating_mul(2) } else { per_unit };
        encoder.complexity = 9;
        encoder.use_cbr = false;
        encoder.use_inband_fec = false;
        encoder.use_dtx = false;
        encoder.packet_loss_perc = 0;
        encoder.lsb_depth = 16;
        encoder.signal_type = Some(SignalType::Music);
        encoders.push(encoder);
    }
    let mut packets = Vec::with_capacity(packet_count);
    let mut frame = vec![0.0f32; OPUS_FRAME_SAMPLES * channels_usize];
    let mut stream_buf = vec![0.0f32; OPUS_FRAME_SAMPLES * 2];
    let mut packet_buffer = vec![0u8; OPUS_ENCODER_BUFFER];
    let mut total_bytes = 0u64;
    let input_frames = samples.len() / channels_usize;
    for packet_index in 0..packet_count {
        frame.fill(0.0);
        let start = packet_index.saturating_mul(OPUS_FRAME_SAMPLES);
        if start < input_frames {
            let end = (start + OPUS_FRAME_SAMPLES).min(input_frames);
            let source = &samples[start * channels_usize..end * channels_usize];
            for (target, source) in frame.iter_mut().zip(source.iter()) {
                *target = f32::from(*source) / 32768.0;
            }
        }
        let mut multistream_packet: Vec<u8> = Vec::new();
        for (stream_index, encoder) in encoders.iter_mut().enumerate() {
            let coupled = stream_index < layout.nb_coupled_streams;
            let mut encode_len = OPUS_FRAME_SAMPLES;
            if coupled {
                let left_channel = layout
                    .mapping
                    .iter()
                    .position(|&entry| usize::from(entry) == stream_index * 2);
                let right_channel = layout
                    .mapping
                    .iter()
                    .position(|&entry| usize::from(entry) == stream_index * 2 + 1);
                for index in 0..OPUS_FRAME_SAMPLES {
                    stream_buf[index * 2] = left_channel
                        .map(|channel| frame[index * channels_usize + channel])
                        .unwrap_or(0.0);
                    stream_buf[index * 2 + 1] = right_channel
                        .map(|channel| frame[index * channels_usize + channel])
                        .unwrap_or(0.0);
                }
                encode_len *= 2;
            } else {
                let decoded_channel = stream_index + layout.nb_coupled_streams;
                let mono_channel = layout
                    .mapping
                    .iter()
                    .position(|&entry| usize::from(entry) == decoded_channel);
                for index in 0..OPUS_FRAME_SAMPLES {
                    stream_buf[index] = mono_channel
                        .map(|channel| frame[index * channels_usize + channel])
                        .unwrap_or(0.0);
                }
            }
            let written = encoder
                .encode(&stream_buf[..encode_len], OPUS_FRAME_SAMPLES, &mut packet_buffer)
                .map_err(encode_error)?;
            if written == 0 {
                return Err(CodecError::Encode(
                    "Opus encoder emitted an empty packet".to_string(),
                ));
            }
            if written > packet_buffer.len() {
                return Err(CodecError::Encode(
                    "Opus encoder packet exceeds the output buffer".to_string(),
                ));
            }
            if stream_index + 1 == layout.nb_streams {
                multistream_packet.extend_from_slice(&packet_buffer[..written]);
            } else {
                let mut repacketizer = Repacketizer::new();
                repacketizer
                    .cat(&packet_buffer[..written])
                    .map_err(encode_error)?;
                let self_delimited = repacketizer.out_self_delimited().map_err(encode_error)?;
                multistream_packet.extend_from_slice(&self_delimited);
            }
        }
        if multistream_packet.is_empty() {
            return Err(CodecError::Encode(
                "Opus multistream encoder produced an empty packet".to_string(),
            ));
        }
        if multistream_packet.len() > OPUS_MAX_PACKET_BYTES {
            return Err(CodecError::Encode(
                "Opus multistream packet exceeds the maximum packet size".to_string(),
            ));
        }
        total_bytes = total_bytes
            .checked_add(multistream_packet.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("encoded Opus size overflows".to_string()))?;
        if total_bytes > MAX_OPUS_ENCODED_BYTES {
            return Err(CodecError::Unsupported(
                "encoded Opus stream exceeds the native size budget".to_string(),
            ));
        }
        packets.push(multistream_packet);
    }
    let opus_head = build_opus_head_multistream(
        channels,
        OPUS_PRE_SKIP,
        OPUS_SAMPLE_RATE,
        layout.nb_streams as u8,
        layout.nb_coupled_streams as u8,
        &layout.mapping,
    )?;
    let decoded_samples = packet_count_u64
        .checked_mul(frame_samples_u64)
        .ok_or_else(|| CodecError::Unsupported("Opus packet count overflows".to_string()))?;
    let expected_end = u64::from(OPUS_PRE_SKIP)
        .checked_add(input_samples)
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    let padding_samples = decoded_samples
        .checked_sub(expected_end)
        .ok_or_else(|| CodecError::Encode("Opus encoder underfilled input samples".to_string()))?;
    let discard_padding_ns = padding_ns_from_samples(padding_samples)?;
    Ok(OpusEncoded {
        packets,
        opus_head,
        channels,
        input_samples,
        discard_padding_ns,
    })
}

pub(crate) fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let scaled = (sample * 32768.0).round();
    scaled.clamp(-32768.0, 32767.0) as i16
}

fn decode_opus_pcm(
    packets: &[&[u8]],
    channels: u16,
    max_frames: Option<u64>,
) -> Result<(Vec<i16>, u64), CodecError> {
    if packets.is_empty() {
        return Err(CodecError::Decode(
            "Opus stream contains no packets".to_string(),
        ));
    }
    if packets.len() > MAX_OPUS_PACKETS {
        return Err(CodecError::Unsupported(
            "Opus stream has too many packets".to_string(),
        ));
    }
    let channels_usize = usize::from(channels);
    let mut decoder = OpusDecoder::new(OPUS_SAMPLE_RATE as i32, channels_usize)
        .map_err(decode_error)?;
    let mut pcm: Vec<i16> = Vec::new();
    let mut total_samples = 0u64;
    let mut decoded_f32 = vec![0.0f32; OPUS_MAX_FRAME_SAMPLES * channels_usize];
    for packet in packets {
        if packet.is_empty() {
            return Err(CodecError::Decode(
                "Opus stream contains an empty packet".to_string(),
            ));
        }
        if packet.len() > OPUS_MAX_PACKET_BYTES {
            return Err(CodecError::Decode(
                "Opus packet exceeds the maximum packet size".to_string(),
            ));
        }
        let samples = decoder
            .decode(*packet, OPUS_MAX_FRAME_SAMPLES, &mut decoded_f32)
            .map_err(decode_error)?;
        if samples == 0 {
            return Err(CodecError::Decode(
                "Opus decoder produced no samples".to_string(),
            ));
        }
        if samples > OPUS_MAX_FRAME_SAMPLES {
            return Err(CodecError::Decode(
                "Opus decoder returned too many samples".to_string(),
            ));
        }
        let new_total = total_samples
            .checked_add(samples as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded Opus sample count overflows".to_string()))?;
        if let Some(limit) = max_frames {
            if new_total > limit {
                return Err(CodecError::Unsupported(format!(
                    "decoded Opus audio exceeds the {limit}-frame limit"
                )));
            }
        }
        let decoded_bytes = new_total
            .checked_mul(channels_usize as u64)
            .and_then(|samples| samples.checked_mul(2))
            .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
        if decoded_bytes > MAX_OPUS_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded Opus audio exceeds the native size budget".to_string(),
            ));
        }
        let needed = samples
            .checked_mul(channels_usize)
            .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
        let decoded_slice = decoded_f32
            .get(..needed)
            .ok_or_else(|| CodecError::Decode("Opus decoder output buffer undersized".to_string()))?;
        pcm.extend(decoded_slice.iter().map(|sample| f32_to_i16(*sample)));
        total_samples = new_total;
    }
    Ok((pcm, total_samples))
}

fn decode_opus_ms_pcm(
    packets: &[&[u8]],
    head: &OpusHead,
    max_frames: Option<u64>,
) -> Result<(Vec<i16>, u64), CodecError> {
    if packets.is_empty() {
        return Err(CodecError::Decode(
            "Opus stream contains no packets".to_string(),
        ));
    }
    if packets.len() > MAX_OPUS_PACKETS {
        return Err(CodecError::Unsupported(
            "Opus stream has too many packets".to_string(),
        ));
    }
    let channels_usize = usize::from(head.channels);
    let layout = match &head.channel_mapping {
        Some(mapping) => ChannelLayout::new(
            channels_usize,
            usize::from(head.stream_count),
            usize::from(head.coupled_count),
            mapping.clone(),
        )
        .map_err(decode_error)?,
        None => ChannelLayout::surround(channels_usize, 0).map_err(decode_error)?,
    };
    let mut decoder = OpusMSDecoder::with_layout(OPUS_SAMPLE_RATE as i32, layout)
        .map_err(decode_error)?;
    let mut pcm: Vec<i16> = Vec::new();
    let mut total_samples = 0u64;
    let mut decoded_f32 = vec![0.0f32; OPUS_MAX_FRAME_SAMPLES * channels_usize];
    for packet in packets {
        if packet.is_empty() {
            return Err(CodecError::Decode(
                "Opus stream contains an empty packet".to_string(),
            ));
        }
        if packet.len() > OPUS_MAX_PACKET_BYTES {
            return Err(CodecError::Decode(
                "Opus packet exceeds the maximum packet size".to_string(),
            ));
        }
        let samples = decoder
            .decode(packet, OPUS_MAX_FRAME_SAMPLES, &mut decoded_f32)
            .map_err(decode_error)?;
        if samples == 0 {
            return Err(CodecError::Decode(
                "Opus decoder produced no samples".to_string(),
            ));
        }
        if samples > OPUS_MAX_FRAME_SAMPLES {
            return Err(CodecError::Decode(
                "Opus decoder returned too many samples".to_string(),
            ));
        }
        let new_total = total_samples
            .checked_add(samples as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded Opus sample count overflows".to_string()))?;
        if let Some(limit) = max_frames {
            if new_total > limit {
                return Err(CodecError::Unsupported(format!(
                    "decoded Opus audio exceeds the {limit}-frame limit"
                )));
            }
        }
        let decoded_bytes = new_total
            .checked_mul(channels_usize as u64)
            .and_then(|samples| samples.checked_mul(2))
            .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
        if decoded_bytes > MAX_OPUS_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded Opus audio exceeds the native size budget".to_string(),
            ));
        }
        let needed = samples
            .checked_mul(channels_usize)
            .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
        let decoded_slice = decoded_f32
            .get(..needed)
            .ok_or_else(|| CodecError::Decode("Opus decoder output buffer undersized".to_string()))?;
        pcm.extend(decoded_slice.iter().map(|sample| f32_to_i16(*sample)));
        total_samples = new_total;
    }
    Ok((pcm, total_samples))
}

/// Decode raw Opus packets to 48 kHz PCM16, skipping `OpusHead` pre-skip and
/// optionally trimming trailing samples (for WebM `DiscardPadding`).
pub(crate) fn decode_opus(
    packets: &[&[u8]],
    opus_head: &[u8],
    trim_end_samples: Option<usize>,
) -> Result<AudioBuffer, CodecError> {
    let head = parse_opus_head(opus_head)?;
    // The header's original input rate is informational; Opus always decodes
    // at 48 kHz.
    let _input_sample_rate = head.input_sample_rate;
    let channels = head.channels;
    let channels_usize = usize::from(channels);
    let (pcm, total_samples) = decode_opus_pcm(packets, channels, None)?;
    let total_samples = usize::try_from(total_samples)
        .map_err(|_| CodecError::Unsupported("decoded Opus sample count overflows".to_string()))?;
    let pre_skip = head.pre_skip as usize;
    if total_samples < pre_skip {
        return Err(CodecError::Decode(
            "Opus pre-skip exceeds decoded audio".to_string(),
        ));
    }
    let available = total_samples - pre_skip;
    let trim = trim_end_samples.unwrap_or(0);
    if trim > available {
        return Err(CodecError::Decode(
            "Opus end trim exceeds decoded audio".to_string(),
        ));
    }
    let keep = available - trim;
    if keep == 0 {
        return Err(CodecError::Decode(
            "Opus stream decoded no audio".to_string(),
        ));
    }
    let start = pre_skip
        .checked_mul(channels_usize)
        .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
    let end = pre_skip
        .checked_add(keep)
        .and_then(|samples| samples.checked_mul(channels_usize))
        .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
    let trimmed = pcm
        .get(start..end)
        .ok_or_else(|| CodecError::Decode("Opus decoded buffer is undersized".to_string()))?
        .to_vec();
    AudioBuffer::new(OPUS_SAMPLE_RATE, channels, trimmed)
}

/// Decode Ogg Opus audio packets to 48 kHz PCM16, applying `OpusHead`
/// pre-skip, the EOS page granule position, and mapping-family 1 stereo/mono
/// channel mappings. Total output PCM samples are bounded by `max_pcm_samples`.
pub(crate) fn decode_opus_ogg(
    packets: &[&[u8]],
    opus_head: &[u8],
    final_granule: Option<u64>,
    max_pcm_samples: u64,
) -> Result<AudioBuffer, CodecError> {
    let head = parse_opus_head_ogg(opus_head)?;
    let channels = head.channels;
    let channels_usize = usize::from(channels);
    let max_frames = max_pcm_samples / u64::from(channels);
    // Decoded packets include up to 16-bit pre-skip plus at most 120 ms of
    // trailing packet padding beyond the output frame budget.
    let raw_max_frames = max_frames
        .checked_add(65_535 + 5_760)
        .ok_or_else(|| CodecError::Unsupported("decoded Opus frame budget overflows".to_string()))?;
    let family1_nonstandard = head.channel_mapping.is_some()
        && (head.stream_count != 1
            || usize::from(head.coupled_count) + 1 != channels_usize);
    let multistream_output = channels_usize > 2 || family1_nonstandard;
    let (pcm, total_samples) = if multistream_output {
        decode_opus_ms_pcm(packets, &head, Some(raw_max_frames))?
    } else {
        decode_opus_pcm(packets, channels, Some(raw_max_frames))?
    };
    let total_samples = usize::try_from(total_samples)
        .map_err(|_| CodecError::Unsupported("decoded Opus sample count overflows".to_string()))?;
    let pre_skip = usize::try_from(head.pre_skip)
        .map_err(|_| CodecError::Unsupported("Opus pre-skip exceeds the sample budget".to_string()))?;
    if total_samples < pre_skip {
        return Err(CodecError::Decode(
            "Opus pre-skip exceeds decoded audio".to_string(),
        ));
    }
    let end_samples = match final_granule {
        Some(granule) => {
            let granule = usize::try_from(granule)
                .map_err(|_| CodecError::Decode("Ogg Opus final granule position overflows".to_string()))?;
            if granule < pre_skip {
                return Err(CodecError::Decode(
                    "Ogg Opus final granule position is smaller than pre-skip".to_string(),
                ));
            }
            if granule > total_samples {
                return Err(CodecError::Decode(
                    "Ogg Opus final granule position exceeds decoded audio".to_string(),
                ));
            }
            granule
        }
        None => total_samples,
    };
    let keep = end_samples - pre_skip;
    if keep == 0 {
        return Err(CodecError::Decode(
            "Opus stream decoded no audio".to_string(),
        ));
    }
    if u64::try_from(keep).map_or(true, |frames| frames > max_frames) {
        return Err(CodecError::Unsupported(format!(
            "decoded Opus audio exceeds the {max_frames}-frame limit"
        )));
    }
    let output_samples = keep
        .checked_mul(channels_usize)
        .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
    let mut output = Vec::with_capacity(output_samples);
    let mapping = head.channel_mapping.as_deref();
    for frame_index in pre_skip..end_samples {
        let frame_base = frame_index
            .checked_mul(channels_usize)
            .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
        for channel_index in 0..channels_usize {
            if multistream_output {
                let source_index = frame_base
                    .checked_add(channel_index)
                    .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
                let sample = pcm
                    .get(source_index)
                    .copied()
                    .ok_or_else(|| CodecError::Decode("Opus decoded buffer is undersized".to_string()))?;
                output.push(sample);
                continue;
            }
            let mapped = match mapping {
                Some(table) => table
                    .get(channel_index)
                    .copied()
                    .ok_or_else(|| CodecError::Decode("Opus channel mapping is undersized".to_string()))?,
                None => channel_index as u8,
            };
            if mapped == 255 {
                output.push(0);
                continue;
            }
            let mapped_index = usize::from(mapped);
            if mapped_index >= channels_usize {
                return Err(CodecError::Decode(
                    "Opus channel mapping entry is out of range".to_string(),
                ));
            }
            let source_index = frame_base
                .checked_add(mapped_index)
                .ok_or_else(|| CodecError::Unsupported("decoded Opus size overflows".to_string()))?;
            let sample = pcm
                .get(source_index)
                .copied()
                .ok_or_else(|| CodecError::Decode("Opus decoded buffer is undersized".to_string()))?;
            output.push(sample);
        }
    }
    AudioBuffer::new(OPUS_SAMPLE_RATE, channels, output)
}

#[cfg(test)]
mod tests {
    use super::{
        build_opus_head, decode_opus, encode_opus, padding_samples_from_ns, parse_opus_head,
    };
    use crate::{AudioBuffer, CodecError};

    fn tone_audio(channels: u16, frames: usize) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for index in 0..frames {
            let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
            let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
            if channels == 1 {
                samples.push((left * 12_000.0).round() as i16);
            } else {
                samples.push((left * 12_000.0).round() as i16);
                samples.push((right * 12_000.0).round() as i16);
            }
        }
        AudioBuffer::new(48_000, channels, samples).unwrap()
    }

    fn trimmed_samples(encoded: &super::OpusEncoded) -> usize {
        padding_samples_from_ns(encoded.discard_padding_ns).unwrap()
    }

    #[test]
    fn opus_round_trips_mono_tone_within_tolerance() {
        let audio = tone_audio(1, 4800);
        let encoded = encode_opus(&audio, 80).unwrap();
        assert_eq!(encoded.opus_head.len(), 19);
        assert_eq!(&encoded.opus_head[..8], b"OpusHead");
        assert_eq!(encoded.channels, 1);
        assert_eq!(encoded.input_samples, 4800);
        assert_eq!(encoded.packets.len(), 6);
        assert_eq!(encoded.discard_padding_ns, 17_500_000);
        let head = parse_opus_head(&encoded.opus_head).unwrap();
        assert_eq!(head.channels, 1);
        assert_eq!(head.pre_skip, 120);
        assert_eq!(head.input_sample_rate, 48_000);

        let refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded =
            decode_opus(&refs, &encoded.opus_head, Some(trimmed_samples(&encoded))).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        let energy: f64 = decoded
            .samples()
            .iter()
            .map(|sample| f64::from(*sample).powi(2))
            .sum();
        assert!(energy > 0.0, "decoded Opus must not be silent");
        let mean_error: f64 = audio
            .samples()
            .iter()
            .zip(decoded.samples())
            .map(|(left, right)| f64::from((i32::from(*left) - i32::from(*right)).abs()))
            .sum::<f64>()
            / audio.samples().len() as f64;
        assert!(
            mean_error < 4000.0,
            "decoded Opus tone differs too much: mean error {mean_error}"
        );
    }

    #[test]
    fn opus_round_trips_short_stereo_pcm_after_pre_skip() {
        let audio = tone_audio(2, 649);
        let encoded = encode_opus(&audio, 60).unwrap();
        assert_eq!(encoded.packets.len(), 1);
        let trim = trimmed_samples(&encoded);
        assert_eq!(trim, 960 - 120 - 649);
        let refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded = decode_opus(&refs, &encoded.opus_head, Some(trim)).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), 2);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        assert!(decoded.samples().iter().any(|sample| *sample != 0));
    }

    #[test]
    fn opus_encoding_is_deterministic() {
        let audio = tone_audio(2, 2400);
        let first = encode_opus(&audio, 75).unwrap();
        let second = encode_opus(&audio, 75).unwrap();
        assert_eq!(first.opus_head, second.opus_head);
        assert_eq!(first.packets, second.packets);
        assert_eq!(first.discard_padding_ns, second.discard_padding_ns);
    }

    #[test]
    fn opus_rejects_invalid_inputs_and_headers() {
        let audio = tone_audio(1, 960);
        assert!(matches!(
            encode_opus(&audio, 101).unwrap_err(),
            CodecError::Encode(_)
        ));
        let wrong_rate =
            AudioBuffer::new(44_100, 1, audio.samples().to_vec()).unwrap();
        assert!(matches!(
            encode_opus(&wrong_rate, 50).unwrap_err(),
            CodecError::Unsupported(_)
        ));

        let mut head = build_opus_head(2, 312, 48_000).unwrap();
        assert!(parse_opus_head(&[]).is_err());
        assert!(parse_opus_head(b"NotOpusHead").is_err());
        head[8] = 2;
        assert!(matches!(
            parse_opus_head(&head).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let mut head = build_opus_head(2, 312, 48_000).unwrap();
        head[18] = 1;
        assert!(matches!(
            parse_opus_head(&head).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let mut head = build_opus_head(2, 312, 48_000).unwrap();
        head[16] = 1;
        assert!(matches!(
            parse_opus_head(&head).unwrap_err(),
            CodecError::Unsupported(_)
        ));
        let mut head = build_opus_head(2, 312, 48_000).unwrap();
        head.push(0);
        assert!(matches!(
            parse_opus_head(&head).unwrap_err(),
            CodecError::Decode(_)
        ));
    }

    #[test]
    fn opus_rejects_truncated_packets() {
        let head = build_opus_head(1, 312, 48_000).unwrap();
        let malformed: &[u8] = &[0x02];
        let error = decode_opus(&[malformed], &head, None).unwrap_err();
        assert!(matches!(error, CodecError::Decode(_)));
        let empty_packet: &[u8] = &[];
        let empty = decode_opus(&[empty_packet], &head, None).unwrap_err();
        assert!(matches!(empty, CodecError::Decode(_)));
        let no_packets = decode_opus(&[], &head, None).unwrap_err();
        assert!(matches!(no_packets, CodecError::Decode(_)));
    }
}
