//! Raw AC-3 (Dolby Digital) and E-AC-3 (Dolby Digital Plus) decoding on top
//! of the pure-Rust `filmcraft-ac3` crate.
//!
//! AC-3 frames use the `0x0B77` syncword with `bsid` 8..=10 (standard 48,
//! 44.1, and 32 kHz plus the half/quarter-rate bsid 9/10 variants); E-AC-3
//! frames use `0x0B77` with `bsid` 11..=16. Only independent primary
//! substream 0 of E-AC-3 is decoded: dependent substreams and further
//! independent programs are validated and skipped, so a 7.1 E-AC-3 stream
//! decodes as its 5.1 core. All AC-3/E-AC-3 channel layouts (1+1, 1/0, 2/0,
//! 3/0, 2/1, 3/1, 2/2, 3/2, each with or without LFE, 1..=6 channels) are
//! output in WAV/SMPTE order (L R C LFE Ls Rs) without downmixing.
//! Decoding is deterministic: the decoder is freshly constructed per stream
//! and the dither seed is derived per syncframe from its CRC words.
//!
//! E-AC-3 features refused with `CodecError::Unsupported` are the adaptive
//! hybrid transform and enhanced coupling. Compressed audio lacks a signed
//! CRC check, dynamic-range/dialnorm compression is not applied, and
//! transient pre-noise processing data is read but not applied.

use crate::{AudioBuffer, CodecError, ContainerFormat, MediaInfo};

/// Maximum accepted raw AC-3/E-AC-3 input size in bytes (256 MiB).
pub const MAX_AC3_CODED_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded PCM16 interleaved samples retained by a raw AC-3/E-AC-3
/// decode and checked against the produced stream by the probe.
pub const MAX_AC3_PCM_SAMPLES: usize = 64_000_000;
/// Maximum number of syncframes walked in one AC-3/E-AC-3 stream.
pub const MAX_AC3_FRAMES: usize = 1_000_000;

const SYNCWORD: [u8; 2] = [0x0B, 0x77];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Ac3,
    Eac3,
}

impl Family {
    const fn label(self) -> &'static str {
        match self {
            Self::Ac3 => "AC-3",
            Self::Eac3 => "E-AC-3",
        }
    }

    const fn codec_label(self) -> &'static str {
        match self {
            Self::Ac3 => "ac3",
            Self::Eac3 => "eac3",
        }
    }

    const fn container(self) -> ContainerFormat {
        match self {
            Self::Ac3 => ContainerFormat::Ac3,
            Self::Eac3 => ContainerFormat::Eac3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamFormat {
    sample_rate: u32,
    channels: u16,
}

fn header_error(family: Family, error: filmcraft_ac3::Error) -> CodecError {
    match error {
        filmcraft_ac3::Error::NoSync => {
            CodecError::Decode(format!("missing {} syncword 0x0B77", family.label()))
        }
        filmcraft_ac3::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("{}: {message}", family.label()))
        }
        filmcraft_ac3::Error::Invalid(message) => {
            CodecError::Decode(format!("invalid {} syncframe: {message}", family.label()))
        }
    }
}

fn decode_error(family: Family, error: filmcraft_ac3::Error) -> CodecError {
    match error {
        filmcraft_ac3::Error::NoSync => {
            CodecError::Decode(format!("missing {} syncword 0x0B77", family.label()))
        }
        filmcraft_ac3::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("{} decode: {message}", family.label()))
        }
        filmcraft_ac3::Error::Invalid(message) => {
            CodecError::Decode(format!("invalid {} syncframe: {message}", family.label()))
        }
    }
}

fn parse_sync_header(frame: &[u8], family: Family) -> Result<filmcraft_ac3::Header, CodecError> {
    if frame.len() < 7 {
        return Err(CodecError::Decode(format!(
            "truncated {} syncframe header",
            family.label()
        )));
    }
    if frame[0..2] != SYNCWORD {
        return Err(CodecError::Decode(format!(
            "missing {} syncword 0x0B77",
            family.label()
        )));
    }
    let bsid = frame[5] >> 3;
    if bsid <= 7 {
        return Err(CodecError::Unsupported(format!(
            "{} bsid {bsid} is not supported (AC-3 needs bsid 8..=10, E-AC-3 needs bsid 11..=16)",
            family.label()
        )));
    }
    if bsid > 16 {
        return Err(CodecError::Unsupported(format!(
            "{} bsid {bsid} is not supported (maximum bsid is 16)",
            family.label()
        )));
    }
    match family {
        Family::Ac3 if bsid >= 11 => {
            return Err(CodecError::Decode(format!(
                "AC-3 input contains an E-AC-3 syncframe (bsid {bsid})"
            )));
        }
        Family::Eac3 if bsid <= 10 => {
            return Err(CodecError::Decode(format!(
                "E-AC-3 input contains an AC-3 syncframe (bsid {bsid})"
            )));
        }
        _ => {}
    }
    let header = filmcraft_ac3::parse_header(frame).map_err(|error| header_error(family, error))?;
    if header.sample_rate == 0
        || header.frame_bytes < 7
        || header.blocks == 0
        || header.channels() == 0
        || header.channels() > 6
        || header.is_eac3() != (family == Family::Eac3)
    {
        return Err(CodecError::Decode(format!(
            "invalid {} syncframe header",
            family.label()
        )));
    }
    Ok(header)
}

fn next_frame<'a>(
    bytes: &'a [u8],
    position: usize,
    family: Family,
) -> Result<(&'a [u8], filmcraft_ac3::Header), CodecError> {
    let remaining = bytes.len().saturating_sub(position);
    if remaining < 7 {
        return Err(CodecError::Decode(format!(
            "truncated {} syncframe header",
            family.label()
        )));
    }
    let header = parse_sync_header(&bytes[position..], family)?;
    let end = position
        .checked_add(header.frame_bytes)
        .ok_or_else(|| CodecError::Unsupported(format!("{} frame offset overflows", family.label())))?;
    if end > bytes.len() {
        return Err(CodecError::Decode(format!(
            "truncated {} syncframe",
            family.label()
        )));
    }
    Ok((&bytes[position..end], header))
}

fn check_primary_format(
    format: &mut Option<StreamFormat>,
    header: &filmcraft_ac3::Header,
    family: Family,
) -> Result<StreamFormat, CodecError> {
    let channels = u16::try_from(header.channels()).map_err(|_| {
        CodecError::Decode(format!("{} channel count overflows", family.label()))
    })?;
    let current = StreamFormat {
        sample_rate: header.sample_rate,
        channels,
    };
    match format {
        Some(expected) if *expected != current => Err(CodecError::Decode(format!(
            "{} stream changes format from {} Hz/{} channels to {} Hz/{} channels",
            family.label(),
            expected.sample_rate,
            expected.channels,
            current.sample_rate,
            current.channels
        ))),
        Some(_) => Ok(current),
        None => {
            *format = Some(current);
            Ok(current)
        }
    }
}

fn pcm_f32_to_i16(sample: f32, family: Family) -> Result<i16, CodecError> {
    let scaled = f64::from(sample) * 32_768.0;
    let rounded = scaled.round();
    if !rounded.is_finite() {
        return Err(CodecError::Decode(format!(
            "decoded {} sample is not finite",
            family.label()
        )));
    }
    let clamped = rounded.clamp(-32_768.0, 32_767.0);
    Ok(clamped as i16)
}

fn validate_input(bytes: &[u8], family: Family) -> Result<(), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode(format!(
            "{} input is empty",
            family.label()
        )));
    }
    if bytes.len() > MAX_AC3_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{} input exceeds the {MAX_AC3_CODED_BYTES}-byte limit",
            family.label()
        )));
    }
    Ok(())
}

fn decode_raw(bytes: &[u8], family: Family) -> Result<AudioBuffer, CodecError> {
    validate_input(bytes, family)?;
    let mut decoder = filmcraft_ac3::Decoder::new();
    let mut pcm: Vec<i16> = Vec::new();
    let mut position = 0usize;
    let mut frames = 0usize;
    let mut primary_frames = 0usize;
    let mut format: Option<StreamFormat> = None;
    while position < bytes.len() {
        let (frame, header) = next_frame(bytes, position, family)?;
        frames = frames
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported(format!("{} frame count overflows", family.label())))?;
        if frames > MAX_AC3_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "{} frame count exceeds the {MAX_AC3_FRAMES}-frame limit",
                family.label()
            )));
        }
        let primary = !header.is_eac3() || header.is_primary();
        if primary {
            let current = check_primary_format(&mut format, &header, family)?;
            let decoded = decoder.decode(frame).map_err(|error| decode_error(family, error))?;
            let channel_count = decoded.channels.len();
            if channel_count != header.channels() || channel_count != usize::from(current.channels) {
                return Err(CodecError::Decode(format!(
                    "{} decoder returned {} channels, expected {}",
                    family.label(),
                    channel_count,
                    header.channels()
                )));
            }
            let samples_per_channel = header.samples();
            for channel in &decoded.channels {
                if channel.len() != samples_per_channel {
                    return Err(CodecError::Decode(format!(
                        "{} decoder returned {} samples per channel, expected {samples_per_channel}",
                        family.label(),
                        channel.len()
                    )));
                }
            }
            let frame_interleaved = channel_count
                .checked_mul(samples_per_channel)
                .ok_or_else(|| CodecError::Unsupported(format!("{} sample count overflows", family.label())))?;
            let new_len = pcm
                .len()
                .checked_add(frame_interleaved)
                .ok_or_else(|| CodecError::Unsupported(format!("{} sample count overflows", family.label())))?;
            if new_len > MAX_AC3_PCM_SAMPLES {
                return Err(CodecError::Unsupported(format!(
                    "decoded {} audio exceeds the {MAX_AC3_PCM_SAMPLES}-sample limit",
                    family.label()
                )));
            }
            pcm.reserve(frame_interleaved);
            for index in 0..samples_per_channel {
                for channel in &decoded.channels {
                    pcm.push(pcm_f32_to_i16(channel[index], family)?);
                }
            }
            primary_frames = primary_frames
                .checked_add(1)
                .ok_or_else(|| CodecError::Unsupported(format!("{} frame count overflows", family.label())))?;
        }
        position += header.frame_bytes;
    }
    let format = format.ok_or_else(|| {
        CodecError::Decode(format!(
            "{} stream contains no primary audio frames",
            family.label()
        ))
    })?;
    if primary_frames == 0 || pcm.is_empty() {
        return Err(CodecError::Decode(format!(
            "{} stream decoded no audio",
            family.label()
        )));
    }
    AudioBuffer::new(format.sample_rate, format.channels, pcm)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn probe_raw(bytes: &[u8], family: Family) -> Result<MediaInfo, CodecError> {
    validate_input(bytes, family)?;
    let mut position = 0usize;
    let mut frames = 0u64;
    let mut primary_samples = 0u64;
    let mut format: Option<StreamFormat> = None;
    while position < bytes.len() {
        let (_, header) = next_frame(bytes, position, family)?;
        frames = frames
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported(format!("{} frame count overflows", family.label())))?;
        if frames > MAX_AC3_FRAMES as u64 {
            return Err(CodecError::Unsupported(format!(
                "{} frame count exceeds the {MAX_AC3_FRAMES}-frame limit",
                family.label()
            )));
        }
        let primary = !header.is_eac3() || header.is_primary();
        if primary {
            let current = check_primary_format(&mut format, &header, family)?;
            primary_samples = primary_samples
                .checked_add(header.samples() as u64)
                .ok_or_else(|| CodecError::Unsupported(format!("{} sample count overflows", family.label())))?;
            let interleaved = primary_samples
                .checked_mul(u64::from(current.channels))
                .ok_or_else(|| CodecError::Unsupported(format!("{} sample count overflows", family.label())))?;
            if interleaved > MAX_AC3_PCM_SAMPLES as u64 {
                return Err(CodecError::Unsupported(format!(
                    "{} stream exceeds the {MAX_AC3_PCM_SAMPLES}-sample limit",
                    family.label()
                )));
            }
        }
        position += header.frame_bytes;
    }
    let Some(format) = format else {
        return Err(CodecError::Decode(format!(
            "{} stream contains no primary audio frames",
            family.label()
        )));
    };
    if primary_samples == 0 {
        return Err(CodecError::Decode(format!(
            "{} stream contains no audio samples",
            family.label()
        )));
    }
    let duration_ms = u64::try_from(
        u128::from(primary_samples) * 1_000 / u128::from(format.sample_rate),
    )
    .ok();
    let mut info = MediaInfo::empty(family.container());
    info.has_audio = true;
    info.audio_codec = Some(family.codec_label().to_string());
    info.audio_sample_rate = Some(format.sample_rate);
    info.audio_channels = Some(format.channels);
    info.audio_sample_frames = Some(primary_samples);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}

/// Decode a raw AC-3 byte stream into interleaved PCM16 audio.
///
/// Accepts bsid 8..=10 (standard and half/quarter-rate AC-3), all standard
/// channel layouts from mono through 5.1 (WAV/SMPTE order, no downmix) at
/// 8, 11.025, 12, 16, 22.05, 24, 32, 44.1, or 48 kHz. Every syncframe is
/// validated for syncword, header, and exact frame length; truncated frames,
/// trailing bytes, mid-stream format changes, wrong-bitstream-family input,
/// and non-finite decoder samples return `CodecError::Decode`. Unsupported
/// bsid values, invalid/reserved headers, input/frame/sample caps return
/// `CodecError::Unsupported` or `CodecError::Decode` as appropriate; AC-3
/// decoding itself has no encoder.
pub fn decode_ac3(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    decode_raw(bytes, Family::Ac3)
}

/// Decode a raw E-AC-3 byte stream into interleaved PCM16 audio.
///
/// Accepts bsid 11..=16, 48/44.1/32 kHz plus the reduced 24/22.05/16 kHz
/// rates, 1/2/3/6 blocks per syncframe, all channel layouts from mono through
/// 5.1, spectral extension, and frame-based exponent strategies. Only
/// independent primary substream 0 is decoded; dependent substreams and
/// further independent programs are validated and skipped (a 7.1 stream
/// decodes as its 5.1 core). Adaptive hybrid transform, enhanced coupling,
/// and reserved stream type 3 are refused with `CodecError::Unsupported`;
/// malformed/truncated syncframes, trailing bytes, format changes, and
/// wrong-family input return `CodecError::Decode`.
pub fn decode_eac3(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    decode_raw(bytes, Family::Eac3)
}

/// Whether a byte prefix starts with a valid E-AC-3 syncword and bsid 11..=16.
pub(crate) fn looks_like_eac3(prefix: &[u8]) -> bool {
    prefix.len() >= 6
        && prefix[0..2] == SYNCWORD
        && (11..=16).contains(&(prefix[5] >> 3))
}

/// Whether a byte prefix starts with an AC-3 syncword (including reserved
/// low/high bsid values, which the probe rejects with a typed error, and
/// truncated headers that are not E-AC-3 bsid values).
pub(crate) fn looks_like_ac3(prefix: &[u8]) -> bool {
    prefix.len() >= 2 && prefix[0..2] == SYNCWORD && !looks_like_eac3(prefix)
}

/// Probe raw AC-3 metadata by walking every syncframe header.
pub(crate) fn probe_ac3(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_raw(bytes, Family::Ac3)
}

/// Probe raw E-AC-3 metadata by walking every syncframe header.
pub(crate) fn probe_eac3(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_raw(bytes, Family::Eac3)
}
