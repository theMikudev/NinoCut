//! Raw WavPack (`.wv`) lossless v1 decoding on top of the pure-Rust
//! `wavicle` crate.
//!
//! Only raw lossless WavPack v5 blocks (`wvpk` magic, stream versions
//! `0x402..=0x410`) with one or two channels are supported. Decoded audio
//! covers 16/24/32-bit integer PCM and 32-bit IEEE-754 float PCM as implemented
//! by `wavicle` 0.1.0; mono-stored false-stereo and joint-stereo blocks expand
//! to interleaved stereo. Non-standard sample rates carried in `ID_SAMPLE_RATE`
//! are supported.
//!
//! Integer samples are converted deterministically to the PCM16 `AudioBuffer`:
//! 16-bit samples are kept bit-exact, 24-bit samples are arithmetic-shifted
//! right by 8 bits (`sample >> 8`), and 32-bit samples are arithmetic-shifted
//! right by 16 bits, so full scale maps exactly to `-32768..=32767`. Float
//! samples are interpreted as IEEE-754 f32 bit patterns, scaled by 32768,
//! rounded half away from zero, clamped to `-32768..=32767`, and non-finite
//! values (NaN or infinities) return `CodecError::Decode`.
//!
//! Every block is walked to enforce the block-count and decoded-sample limits
//! and channel consistency, and `wavicle::StreamInfo::scan` validates block
//! contiguity, metadata framing, and format stability. `wavicle`'s decoder
//! verifies each block CRC and magnitude bound; decoded format and sample count
//! are cross-checked against the scan. Hybrid/lossy streams, `.wvc`
//! correction/shaping metadata, DSD, more than two channels, pre-4.0 versions,
//! 8-bit integer (not implemented by `wavicle`) and unsupported float widths
//! return `CodecError::Unsupported`; malformed, truncated, trailing-data,
//! bad-magic, format-change, CRC/magnitude, non-finite float, and empty/no-audio
//! input return `CodecError::Decode`. There is no encoder and `.wv` is not a
//! convert target.

use crate::{AudioBuffer, CodecError, ContainerFormat, MediaInfo};

/// Maximum accepted raw WavPack input size in bytes (256 MiB).
pub const MAX_WAVPACK_CODED_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded PCM16 interleaved samples retained by a raw WavPack decode
/// and enforced by the probe.
pub const MAX_WAVPACK_PCM_SAMPLES: usize = 64_000_000;
/// Maximum number of WavPack blocks (including metadata-only blocks) walked
/// in one stream.
pub const MAX_WAVPACK_BLOCKS: usize = 1_000_000;

const MAGIC: [u8; 4] = *b"wvpk";

fn wavpack_error(error: wavicle::Error) -> CodecError {
    use wavicle::{Error, Scope};
    match error {
        Error::UnsupportedVersion(version) => CodecError::Unsupported(format!(
            "WavPack stream version {version:#06x} is not supported (lossless WavPack v5 versions 0x402..=0x410 only; pre-4.0 streams are unsupported)"
        )),
        Error::OutOfScope(Scope::Dsd) => CodecError::Unsupported(
            "WavPack DSD audio is not supported (lossless integer/float PCM only)".to_string(),
        ),
        Error::OutOfScope(Scope::Hybrid) => CodecError::Unsupported(
            "WavPack hybrid/lossy mode and .wvc correction/shaping metadata are not supported (lossless WavPack only)"
                .to_string(),
        ),
        Error::OutOfScope(Scope::CorrectionFile) => CodecError::Unsupported(
            "WavPack correction-file (.wvc) content is not supported (raw .wv lossless blocks only)"
                .to_string(),
        ),
        Error::OutOfScope(Scope::MoreThanTwoChannels) => CodecError::Unsupported(
            "WavPack streams with more than two channels are not supported (mono/stereo only)"
                .to_string(),
        ),
        Error::OutOfScope(Scope::MultichannelSpanning) => CodecError::Unsupported(
            "WavPack multichannel block spanning is not supported (mono/stereo only)".to_string(),
        ),
        Error::NotYetImplemented(what) => CodecError::Unsupported(format!(
            "WavPack decode feature is not supported: {what}"
        )),
        other => CodecError::Decode(format!("invalid WavPack stream: {other}")),
    }
}

fn validate_input(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("WavPack input is empty".to_string()));
    }
    if bytes.len() > MAX_WAVPACK_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WavPack input exceeds the {MAX_WAVPACK_CODED_BYTES}-byte limit"
        )));
    }
    Ok(())
}

struct StreamSummary {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u32,
    is_float: bool,
    frames: u64,
}

fn validate_stream(bytes: &[u8]) -> Result<(StreamSummary, wavicle::StreamInfo), CodecError> {
    validate_input(bytes)?;

    let mut block_count = 0usize;
    let mut audio_blocks = 0usize;
    let mut walked_channels: Option<u16> = None;
    let mut frames = 0u64;
    for block in wavicle::Blocks::new(bytes) {
        let block = block.map_err(wavpack_error)?;
        block_count = block_count
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("WavPack block count overflows".to_string()))?;
        if block_count > MAX_WAVPACK_BLOCKS {
            return Err(CodecError::Unsupported(format!(
                "WavPack block count exceeds the {MAX_WAVPACK_BLOCKS}-block limit"
            )));
        }
        if block.header.block_samples == 0 {
            continue;
        }
        let channels = u16::try_from(block.header.flags.output_channels()).map_err(|_| {
            CodecError::Unsupported(
                "WavPack channel count is not supported (mono/stereo only)".to_string(),
            )
        })?;
        if !matches!(channels, 1 | 2) {
            return Err(CodecError::Unsupported(format!(
                "WavPack stream has {channels} channels; more than two channels are not supported (mono/stereo only)"
            )));
        }
        match walked_channels {
            Some(expected) if expected != channels => {
                return Err(CodecError::Decode(format!(
                    "WavPack stream changes channels from {expected} to {channels}"
                )));
            }
            Some(_) => {}
            None => walked_channels = Some(channels),
        }
        frames = frames.checked_add(u64::from(block.header.block_samples)).ok_or_else(|| {
            CodecError::Unsupported("WavPack sample count overflows".to_string())
        })?;
        let interleaved = frames.checked_mul(u64::from(channels)).ok_or_else(|| {
            CodecError::Unsupported("WavPack sample count overflows".to_string())
        })?;
        if interleaved > MAX_WAVPACK_PCM_SAMPLES as u64 {
            return Err(CodecError::Unsupported(format!(
                "WavPack stream exceeds the {MAX_WAVPACK_PCM_SAMPLES}-sample decoded PCM limit"
            )));
        }
        audio_blocks = audio_blocks
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("WavPack block count overflows".to_string()))?;
    }

    let info = wavicle::StreamInfo::scan(bytes).map_err(wavpack_error)?;
    if !info.lossless {
        return Err(CodecError::Unsupported(
            "WavPack hybrid/lossy mode is not supported (lossless WavPack only)".to_string(),
        ));
    }
    let channels = u16::try_from(info.channels).map_err(|_| {
        CodecError::Unsupported(
            "WavPack channel count is not supported (mono/stereo only)".to_string(),
        )
    })?;
    if !matches!(channels, 1 | 2) {
        return Err(CodecError::Unsupported(format!(
            "WavPack stream has {channels} channels; more than two channels are not supported (mono/stereo only)"
        )));
    }
    let Some(walked_channels) = walked_channels else {
        return Err(CodecError::Decode(
            "WavPack stream contains no audio blocks".to_string(),
        ));
    };
    if walked_channels != channels || audio_blocks != info.block_count {
        return Err(CodecError::Decode(format!(
            "WavPack stream walk disagrees with stream scan (channels {walked_channels} vs {}, audio blocks {audio_blocks} vs {})",
            info.channels, info.block_count
        )));
    }
    if info.sample_rate == 0 {
        return Err(CodecError::Decode(
            "WavPack stream has zero sample rate".to_string(),
        ));
    }
    if info.is_float {
        if info.bits_per_sample != 32 {
            return Err(CodecError::Unsupported(format!(
                "WavPack {}-bit float is not supported (32-bit float only)",
                info.bits_per_sample
            )));
        }
    } else if !matches!(info.bits_per_sample, 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "WavPack {}-bit integer decode is not supported (16/24/32-bit integer PCM or 32-bit float only)",
            info.bits_per_sample
        )));
    }
    if let Some(total) = info.total_samples {
        if total != frames {
            return Err(CodecError::Decode(format!(
                "WavPack stream declares {total} total samples but contains {frames}"
            )));
        }
    }
    Ok((
        StreamSummary {
            channels,
            sample_rate: info.sample_rate,
            bits_per_sample: info.bits_per_sample,
            is_float: info.is_float,
            frames,
        },
        info,
    ))
}

fn pcm_f32_to_i16(sample: f32) -> Result<i16, CodecError> {
    let scaled = f64::from(sample) * 32_768.0;
    let rounded = scaled.round();
    if !rounded.is_finite() {
        return Err(CodecError::Decode(
            "decoded WavPack float sample is not finite".to_string(),
        ));
    }
    Ok(rounded.clamp(-32_768.0, 32_767.0) as i16)
}

/// Decode a raw lossless WavPack (`.wv`) byte stream into interleaved PCM16
/// audio.
///
/// Accepts lossless WavPack v5 versions `0x402..=0x410`, mono or stereo
/// (including false-stereo and joint-stereo blocks), 16/24/32-bit integer PCM,
/// and 32-bit float PCM at standard and custom (`ID_SAMPLE_RATE`) sample
/// rates. 16-bit integer samples are bitmap-exact in the PCM16 output,
/// 24-bit samples are arithmetic-shifted right by 8 bits, 32-bit integer
/// samples are arithmetic-shifted right by 16 bits, and float samples are
/// scaled by 32768, rounded half away from zero, and clamped. Hybrid/lossy,
/// DSD, `.wvc` correction/shaping metadata, more than two channels, pre-4.0
/// versions, 8-bit integer, and unsupported float widths return typed
/// `CodecError::Unsupported`; malformed, truncated, trailing-data,
/// format-change, CRC/magnitude, non-finite float, and empty/no-audio input
/// return typed `CodecError::Decode`. Input is capped at 256 MiB coded,
/// 1,000,000 blocks, and 64,000,000 decoded interleaved PCM samples.
pub fn decode_wavpack(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let (summary, info) = validate_stream(bytes)?;
    let decoded = wavicle::decode_stream(bytes).map_err(wavpack_error)?;
    if decoded.channels != info.channels
        || decoded.sample_rate != info.sample_rate
        || decoded.bits_per_sample != info.bits_per_sample
        || decoded.is_float != info.is_float
    {
        return Err(CodecError::Decode(
            "WavPack decoder format does not match the stream header".to_string(),
        ));
    }
    let channels = usize::from(summary.channels);
    let expected_samples = usize::try_from(summary.frames)
        .ok()
        .and_then(|frames| frames.checked_mul(channels))
        .ok_or_else(|| CodecError::Unsupported("WavPack sample count overflows".to_string()))?;
    if expected_samples > MAX_WAVPACK_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "decoded WavPack audio exceeds the {MAX_WAVPACK_PCM_SAMPLES}-sample limit"
        )));
    }
    if decoded.samples.len() != expected_samples {
        return Err(CodecError::Decode(format!(
            "WavPack decoder produced {} samples, expected {expected_samples}",
            decoded.samples.len()
        )));
    }
    let mut pcm: Vec<i16> = Vec::with_capacity(decoded.samples.len());
    if summary.is_float {
        for &raw in &decoded.samples {
            pcm.push(pcm_f32_to_i16(f32::from_bits(raw as u32))?);
        }
    } else {
        match summary.bits_per_sample {
            16 => {
                for &sample in &decoded.samples {
                    let sample = i16::try_from(sample).map_err(|_| {
                        CodecError::Decode(format!(
                            "decoded WavPack 16-bit sample {sample} is out of range"
                        ))
                    })?;
                    pcm.push(sample);
                }
            }
            24 => {
                for &sample in &decoded.samples {
                    if !(-8_388_608..=8_388_607).contains(&sample) {
                        return Err(CodecError::Decode(format!(
                            "decoded WavPack 24-bit sample {sample} is out of range"
                        )));
                    }
                    pcm.push((sample >> 8) as i16);
                }
            }
            32 => {
                for &sample in &decoded.samples {
                    pcm.push((sample >> 16) as i16);
                }
            }
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "WavPack {}-bit integer decode is not supported",
                    summary.bits_per_sample
                )));
            }
        }
    }
    AudioBuffer::new(summary.sample_rate, summary.channels, pcm)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Whether a byte prefix starts with a WavPack block magic (`wvpk`).
pub(crate) fn looks_like_wavpack(prefix: &[u8]) -> bool {
    prefix.starts_with(&MAGIC)
}

/// Probe raw WavPack metadata by walking every block and scanning the stream.
pub(crate) fn probe_wavpack(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let (summary, _info) = validate_stream(bytes)?;
    let duration_ms = u64::try_from(
        u128::from(summary.frames) * 1_000 / u128::from(summary.sample_rate),
    )
    .ok();
    let mut info = MediaInfo::empty(ContainerFormat::WavPack);
    info.has_audio = true;
    info.has_video = false;
    info.audio_codec = Some("wavpack".to_string());
    info.audio_sample_rate = Some(summary.sample_rate);
    info.audio_channels = Some(summary.channels);
    info.audio_bits_per_sample = u8::try_from(summary.bits_per_sample).ok();
    info.audio_sample_frames = Some(summary.frames);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
