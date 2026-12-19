//! Native AIFF/AIFC PCM audio encoder and decoder.
//!
//! Supports uncompressed signed PCM at 8, 16, 24, and 32 bits per sample,
//! 1-8 channels, and 8-192 kHz sample rates. AIFF (`FORM`/`AIFF`) stores
//! big-endian samples. AIFC (`FORM`/`AIFC`) supports compression types
//! `NONE` (big-endian PCM) and `sowt` (little-endian PCM). The 80-bit IEEE 754
//! extended-precision sample rate field is encoded and decoded exactly for
//! integer rates. Other AIFC compression types (including floating-point
//! `fl32`/`fl64`) are rejected with typed unsupported errors.
//!
//! Inputs and outputs are bounded to 256 MiB and 64,000,000 interleaved
//! samples. Malformed headers, chunks, padding, frame counts, truncation, and
//! size overflows return typed errors.

use crate::flac::FlacAudio;
use crate::wav::AudioBuffer;
use crate::{CodecError, ContainerFormat, MediaInfo};

/// Maximum supported channel count.
pub const MAX_AIFF_CHANNELS: u16 = 8;
/// Minimum supported sample rate in Hz.
pub const MIN_AIFF_SAMPLE_RATE: u32 = 8_000;
/// Maximum supported sample rate in Hz.
pub const MAX_AIFF_SAMPLE_RATE: u32 = 192_000;
/// Maximum supported interleaved sample count.
pub const MAX_AIFF_SAMPLES: usize = 64_000_000;
/// Maximum accepted AIFF/AIFC input size in bytes.
pub const MAX_AIFF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced AIFF/AIFC output size in bytes.
pub const MAX_AIFF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const EXTENDED_BIAS: i32 = 16_383;
const AIFC_VERSION_1: u32 = 0xA280_5140;

/// AIFC PCM byte order selected when encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiffCompression {
    /// Big-endian signed PCM (`NONE`).
    None,
    /// Little-endian signed PCM (`sowt`).
    Sowt,
}

impl AiffCompression {
    const fn fourcc(self) -> &'static [u8; 4] {
        match self {
            Self::None => b"NONE",
            Self::Sowt => b"sowt",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::None => "not compressed",
            Self::Sowt => "sowt",
        }
    }

    const fn little_endian(self) -> bool {
        matches!(self, Self::Sowt)
    }
}

#[derive(Clone, Copy)]
struct CommInfo {
    channels: u16,
    sample_frames: u64,
    bits_per_sample: u8,
    sample_rate: u32,
    little_endian: bool,
}

struct AiffParts {
    container: ContainerFormat,
    comm: CommInfo,
    data_start: usize,
    data_len: usize,
}

/// Decode an 80-bit big-endian extended-precision sample rate.
fn decode_extended_sample_rate(bytes: &[u8]) -> Result<u32, CodecError> {
    let field = bytes
        .get(0..10)
        .ok_or_else(|| CodecError::Decode("truncated AIFF sample rate".to_string()))?;
    let sign_and_exponent = [field[0], field[1]];
    let exponent_raw = u16::from_be_bytes(sign_and_exponent);
    let mantissa = u64::from_be_bytes(
        field[2..10]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated AIFF sample rate".to_string()))?,
    );
    if exponent_raw & 0x8000 != 0 {
        return Err(CodecError::Decode(
            "AIFF sample rate is negative".to_string(),
        ));
    }
    let exponent = u16::from(exponent_raw & 0x7fff);
    if exponent == 0 || exponent == 0x7fff || mantissa == 0 {
        return Err(CodecError::Decode(
            "AIFF sample rate is not a finite positive number".to_string(),
        ));
    }
    if mantissa & (1u64 << 63) == 0 {
        return Err(CodecError::Decode(
            "AIFF sample rate is not normalized".to_string(),
        ));
    }
    let shift = i32::from(exponent) - EXTENDED_BIAS - 63;
    let value = if shift >= 0 {
        let shift = u32::try_from(shift)
            .map_err(|_| CodecError::Decode("AIFF sample rate overflows".to_string()))?;
        if shift >= 64 {
            return Err(CodecError::Decode(
                "AIFF sample rate overflows 32 bits".to_string(),
            ));
        }
        mantissa
            .checked_shl(shift)
            .ok_or_else(|| CodecError::Decode("AIFF sample rate overflows".to_string()))?
    } else {
        let right = u32::try_from(-shift)
            .map_err(|_| CodecError::Decode("AIFF sample rate is invalid".to_string()))?;
        if right >= 64 {
            return Err(CodecError::Decode(
                "AIFF sample rate is not an integer".to_string(),
            ));
        }
        let mask = (1u64 << right) - 1;
        if mantissa & mask != 0 {
            return Err(CodecError::Decode(
                "AIFF sample rate is not an integer".to_string(),
            ));
        }
        mantissa >> right
    };
    u32::try_from(value)
        .map_err(|_| CodecError::Decode("AIFF sample rate overflows 32 bits".to_string()))
}

/// Encode a positive integer sample rate as an 80-bit big-endian extended float.
fn encode_extended_sample_rate(sample_rate: u32) -> [u8; 10] {
    let highest_bit = 31u32.saturating_sub(sample_rate.leading_zeros());
    let exponent = (EXTENDED_BIAS + highest_bit as i32) as u16;
    let mantissa = u64::from(sample_rate) << (63 - highest_bit);
    let mut out = [0u8; 10];
    out[0..2].copy_from_slice(&exponent.to_be_bytes());
    out[2..10].copy_from_slice(&mantissa.to_be_bytes());
    out
}

fn parse_comm(body: &[u8], aifc: bool) -> Result<CommInfo, CodecError> {
    if aifc {
        if body.len() < 25 {
            return Err(CodecError::Decode(
                "AIFC COMM chunk is too short".to_string(),
            ));
        }
    } else if body.len() != 18 {
        return Err(CodecError::Decode(format!(
            "AIFF COMM chunk must be 18 bytes, got {}",
            body.len()
        )));
    }
    let channels_raw = i16::from_be_bytes(
        body[0..2]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated AIFF COMM channels".to_string()))?,
    );
    if channels_raw <= 0 || channels_raw as u16 > MAX_AIFF_CHANNELS {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    let sample_frames = u64::from(u32::from_be_bytes(
        body[2..6]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated AIFF COMM sample frames".to_string()))?,
    ));
    let sample_size = i16::from_be_bytes(
        body[6..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated AIFF COMM sample size".to_string()))?,
    );
    let bits_per_sample = match sample_size {
        8 => 8u8,
        16 => 16,
        24 => 24,
        32 => 32,
        other => {
            return Err(CodecError::Unsupported(format!(
                "AIFF bit depth {other} is not 8, 16, 24, or 32"
            )));
        }
    };
    let sample_rate = decode_extended_sample_rate(&body[8..18])?;
    if !(MIN_AIFF_SAMPLE_RATE..=MAX_AIFF_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::InvalidFrame(format!(
            "sample rate must be {MIN_AIFF_SAMPLE_RATE} to {MAX_AIFF_SAMPLE_RATE} Hz, got {sample_rate}"
        )));
    }
    let little_endian = if aifc {
        let version = u16::from_be_bytes(
            body[18..20]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated AIFC format version".to_string()))?,
        );
        if version != 1 {
            return Err(CodecError::Unsupported(format!(
                "AIFC format version {version} is not supported"
            )));
        }
        let compression = &body[20..24];
        let little_endian = match compression {
            b"NONE" => false,
            b"sowt" => true,
            other => {
                return Err(CodecError::Unsupported(format!(
                    "AIFC compression '{}' is not supported; supported types are NONE and sowt",
                    String::from_utf8_lossy(other)
                )));
            }
        };
        let name_len = usize::from(body[24]);
        if 25usize
            .checked_add(name_len)
            .is_none_or(|end| end > body.len())
        {
            return Err(CodecError::Decode(
                "AIFC compression name exceeds COMM chunk".to_string(),
            ));
        }
        little_endian
    } else {
        false
    };
    Ok(CommInfo {
        channels: channels_raw as u16,
        sample_frames,
        bits_per_sample,
        sample_rate,
        little_endian,
    })
}

fn parse_aiff(bytes: &[u8]) -> Result<AiffParts, CodecError> {
    if bytes.len() > MAX_AIFF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "AIFF input exceeds the {MAX_AIFF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 12 || &bytes[0..4] != b"FORM" {
        return Err(CodecError::Decode(
            "not an IFF FORM AIFF/AIFC stream".to_string(),
        ));
    }
    let container = match &bytes[8..12] {
        b"AIFF" => ContainerFormat::Aiff,
        b"AIFC" => ContainerFormat::Aifc,
        _ => {
            return Err(CodecError::Decode(
                "IFF FORM is not AIFF or AIFC".to_string(),
            ));
        }
    };
    let aifc = container == ContainerFormat::Aifc;
    let form_size = usize::try_from(u32::from_be_bytes(
        bytes[4..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated FORM size".to_string()))?,
    ))
    .map_err(|_| CodecError::Decode("FORM size overflows usize".to_string()))?;
    if form_size < 4 {
        return Err(CodecError::Decode("FORM size is too small".to_string()));
    }
    let form_end = 8usize
        .checked_add(form_size)
        .ok_or_else(|| CodecError::Decode("FORM size overflows".to_string()))?;
    if form_end > bytes.len() {
        return Err(CodecError::Decode(
            "truncated AIFF: FORM size exceeds input".to_string(),
        ));
    }
    let mut offset = 12usize;
    let mut comm: Option<CommInfo> = None;
    let mut ssnd: Option<(usize, usize)> = None;
    while offset < form_end {
        if form_end - offset < 8 {
            return Err(CodecError::Decode(
                "truncated AIFF chunk header".to_string(),
            ));
        }
        let chunk_id = &bytes[offset..offset + 4];
        let size = usize::try_from(u32::from_be_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated AIFF chunk size".to_string()))?,
        ))
        .map_err(|_| CodecError::Decode("AIFF chunk size overflows usize".to_string()))?;
        let body_start = offset
            .checked_add(8)
            .ok_or_else(|| CodecError::Decode("AIFF chunk offset overflows".to_string()))?;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("AIFF chunk size overflows".to_string()))?;
        if body_end > form_end {
            return Err(CodecError::Decode("truncated AIFF chunk".to_string()));
        }
        let body = &bytes[body_start..body_end];
        match chunk_id {
            b"COMM" => {
                if comm.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate AIFF COMM chunk".to_string(),
                    ));
                }
                comm = Some(parse_comm(body, aifc)?);
            }
            b"SSND" => {
                if ssnd.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate AIFF SSND chunk".to_string(),
                    ));
                }
                if body.len() < 8 {
                    return Err(CodecError::Decode("short AIFF SSND chunk".to_string()));
                }
                let data_offset = usize::try_from(u32::from_be_bytes(
                    body[0..4]
                        .try_into()
                        .map_err(|_| CodecError::Decode("truncated SSND offset".to_string()))?,
                ))
                .map_err(|_| CodecError::Decode("SSND offset overflows usize".to_string()))?;
                let relative = 8usize
                    .checked_add(data_offset)
                    .ok_or_else(|| CodecError::Decode("SSND offset overflows".to_string()))?;
                if relative > body.len() {
                    return Err(CodecError::Decode(
                        "SSND offset exceeds chunk size".to_string(),
                    ));
                }
                let data_start = body_start
                    .checked_add(relative)
                    .ok_or_else(|| CodecError::Decode("SSND data offset overflows".to_string()))?;
                ssnd = Some((data_start, body.len() - relative));
            }
            b"FVER" if aifc => {
                if body.len() != 4 {
                    return Err(CodecError::Decode(
                        "AIFC FVER chunk must be 4 bytes".to_string(),
                    ));
                }
                let timestamp = u32::from_be_bytes(
                    body.try_into()
                        .map_err(|_| CodecError::Decode("invalid FVER chunk".to_string()))?,
                );
                if timestamp != AIFC_VERSION_1 {
                    return Err(CodecError::Decode(format!(
                        "invalid AIFC FVER timestamp 0x{timestamp:08x}"
                    )));
                }
            }
            _ => {}
        }
        let mut next = body_end;
        if size & 1 != 0 {
            if next >= form_end {
                return Err(CodecError::Decode(
                    "missing pad byte after odd AIFF chunk".to_string(),
                ));
            }
            next += 1;
        }
        offset = next;
    }
    let comm = comm.ok_or_else(|| CodecError::Decode("AIFF has no COMM chunk".to_string()))?;
    let (data_start, data_len) =
        ssnd.ok_or_else(|| CodecError::Decode("AIFF has no SSND chunk".to_string()))?;
    let bytes_per_sample = usize::from(comm.bits_per_sample / 8);
    let block_align = usize::from(comm.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("AIFF block alignment overflows".to_string()))?;
    let expected_bytes = comm
        .sample_frames
        .checked_mul(block_align as u64)
        .ok_or_else(|| CodecError::Decode("AIFF sample byte count overflows".to_string()))?;
    if expected_bytes != data_len as u64 {
        return Err(CodecError::Decode(format!(
            "SSND data size {data_len} does not match COMM sample frames {}",
            comm.sample_frames
        )));
    }
    let total_samples = comm
        .sample_frames
        .checked_mul(u64::from(comm.channels))
        .ok_or_else(|| CodecError::Decode("AIFF sample count overflows".to_string()))?;
    if total_samples > MAX_AIFF_SAMPLES as u64 {
        return Err(CodecError::Unsupported(format!(
            "AIFF sample count exceeds the {MAX_AIFF_SAMPLES}-sample limit"
        )));
    }
    if data_start
        .checked_add(data_len)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(CodecError::Decode("truncated AIFF SSND data".to_string()));
    }
    Ok(AiffParts {
        container,
        comm,
        data_start,
        data_len,
    })
}

fn decode_pcm_samples(
    data: &[u8],
    bits_per_sample: u8,
    little_endian: bool,
) -> Result<Vec<i32>, CodecError> {
    match bits_per_sample {
        8 => Ok(data.iter().map(|byte| i32::from(*byte as i8)).collect()),
        16 => Ok(data
            .chunks_exact(2)
            .map(|pair| {
                let value = if little_endian {
                    i16::from_le_bytes([pair[0], pair[1]])
                } else {
                    i16::from_be_bytes([pair[0], pair[1]])
                };
                i32::from(value)
            })
            .collect()),
        24 => Ok(data
            .chunks_exact(3)
            .map(|triple| {
                let mut value = if little_endian {
                    i32::from(triple[0])
                        | (i32::from(triple[1]) << 8)
                        | (i32::from(triple[2]) << 16)
                } else {
                    (i32::from(triple[0]) << 16)
                        | (i32::from(triple[1]) << 8)
                        | i32::from(triple[2])
                };
                if value & 0x0080_0000 != 0 {
                    value |= !0x00ff_ffff;
                }
                value
            })
            .collect()),
        32 => Ok(data
            .chunks_exact(4)
            .map(|quad| {
                if little_endian {
                    i32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]])
                } else {
                    i32::from_be_bytes([quad[0], quad[1], quad[2], quad[3]])
                }
            })
            .collect()),
        other => Err(CodecError::Unsupported(format!(
            "AIFF bit depth {other} is not 8, 16, 24, or 32"
        ))),
    }
}

/// Decode uncompressed or `NONE`/`sowt` AIFF/AIFC PCM audio as extended
/// interleaved signed 8/16/24/32-bit audio.
pub fn decode_aiff_pcm_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    let parts = parse_aiff(bytes)?;
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples = decode_pcm_samples(
        data,
        parts.comm.bits_per_sample,
        parts.comm.little_endian,
    )?;
    Ok(FlacAudio {
        sample_rate: parts.comm.sample_rate,
        channels: parts.comm.channels,
        bits_per_sample: parts.comm.bits_per_sample,
        samples_interleaved_i32: samples,
    })
}

/// Decode a 16-bit PCM AIFF/AIFC stream as interleaved signed 16-bit audio.
///
/// Other bit depths return a typed unsupported error; use
/// [`decode_aiff_pcm_extended`] for 8/24/32-bit audio.
pub fn decode_aiff_pcm16(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let parts = parse_aiff(bytes)?;
    if parts.comm.bits_per_sample != 16 {
        return Err(CodecError::Unsupported(format!(
            "AIFF bit depth {} is not 16",
            parts.comm.bits_per_sample
        )));
    }
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples = decode_pcm_samples(data, 16, parts.comm.little_endian)?
        .into_iter()
        .map(|sample| sample as i16)
        .collect();
    AudioBuffer::new(parts.comm.sample_rate, parts.comm.channels, samples)
}

struct EncodePlan {
    bits_per_sample: u8,
    channels: u16,
    sample_rate: u32,
    sample_frames: u32,
    data_bytes: usize,
}

fn validate_encode_audio(audio: &FlacAudio) -> Result<EncodePlan, CodecError> {
    if !matches!(audio.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "AIFF bit depth {} is not 8, 16, 24, or 32",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > MAX_AIFF_CHANNELS {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    if !(MIN_AIFF_SAMPLE_RATE..=MAX_AIFF_SAMPLE_RATE).contains(&audio.sample_rate) {
        return Err(CodecError::InvalidFrame(format!(
            "sample rate must be {MIN_AIFF_SAMPLE_RATE} to {MAX_AIFF_SAMPLE_RATE} Hz, got {}",
            audio.sample_rate
        )));
    }
    let channels = usize::from(audio.channels);
    if audio.samples_interleaved_i32.len() % channels != 0 {
        return Err(CodecError::InvalidFrame(
            "sample count is not a whole number of frames".to_string(),
        ));
    }
    if audio.samples_interleaved_i32.len() > MAX_AIFF_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "AIFF sample count exceeds the {MAX_AIFF_SAMPLES}-sample limit"
        )));
    }
    let (min_sample, max_sample) = match audio.bits_per_sample {
        8 => (-128i32, 127i32),
        16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
        24 => (-8_388_608i32, 8_388_607i32),
        32 => (i32::MIN, i32::MAX),
        _ => {
            return Err(CodecError::Unsupported(format!(
                "AIFF bit depth {} is not 8, 16, 24, or 32",
                audio.bits_per_sample
            )));
        }
    };
    for &sample in &audio.samples_interleaved_i32 {
        if sample < min_sample || sample > max_sample {
            return Err(CodecError::Encode(format!(
                "AIFF sample {sample} does not fit in {} bits",
                audio.bits_per_sample
            )));
        }
    }
    let sample_frames = u32::try_from(audio.samples_interleaved_i32.len() / channels).map_err(
        |_| {
            CodecError::Unsupported(
                "AIFF sample frame count exceeds the 32-bit COMM limit".to_string(),
            )
        },
    )?;
    let bytes_per_sample = usize::from(audio.bits_per_sample / 8);
    let data_bytes = audio
        .samples_interleaved_i32
        .len()
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Encode("AIFF sample byte count overflows".to_string()))?;
    if data_bytes > MAX_AIFF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "AIFF output exceeds the {MAX_AIFF_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(EncodePlan {
        bits_per_sample: audio.bits_per_sample,
        channels: audio.channels,
        sample_rate: audio.sample_rate,
        sample_frames,
        data_bytes,
    })
}

fn push_audio_samples(
    bytes: &mut Vec<u8>,
    samples: &[i32],
    bits_per_sample: u8,
    little_endian: bool,
) {
    for &sample in samples {
        match bits_per_sample {
            8 => bytes.push(sample as i8 as u8),
            16 => {
                let value = sample as i16;
                if little_endian {
                    bytes.extend_from_slice(&value.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&value.to_be_bytes());
                }
            }
            24 => {
                if little_endian {
                    let raw = sample.to_le_bytes();
                    bytes.extend_from_slice(&raw[0..3]);
                } else {
                    let raw = sample.to_be_bytes();
                    bytes.extend_from_slice(&raw[1..4]);
                }
            }
            32 => {
                if little_endian {
                    bytes.extend_from_slice(&sample.to_le_bytes());
                } else {
                    bytes.extend_from_slice(&sample.to_be_bytes());
                }
            }
            _ => {}
        }
    }
}

fn build_aiff(
    audio: &FlacAudio,
    compression: Option<AiffCompression>,
) -> Result<Vec<u8>, CodecError> {
    let plan = validate_encode_audio(audio)?;
    let little_endian = compression.is_some_and(AiffCompression::little_endian);
    let pad = plan.data_bytes & 1;
    let comm_payload_size: u64 = match compression {
        None => 18,
        Some(compression) => {
            let name_len = compression.name().len();
            let pstring_len = 1 + name_len;
            let pstring_padded = pstring_len + (pstring_len & 1);
            24 + pstring_padded as u64
        }
    };
    let fver_chunk_size: u64 = if compression.is_some() { 12 } else { 0 };
    let comm_chunk_size = 8u64
        .checked_add(comm_payload_size)
        .ok_or_else(|| CodecError::Encode("AIFF COMM size overflows".to_string()))?;
    let ssnd_payload_size = 8u64
        .checked_add(plan.data_bytes as u64)
        .ok_or_else(|| CodecError::Encode("AIFF SSND size overflows".to_string()))?;
    let ssnd_chunk_size = 8u64
        .checked_add(ssnd_payload_size)
        .ok_or_else(|| CodecError::Encode("AIFF SSND chunk size overflows".to_string()))?;
    let form_size = 4u64
        .checked_add(fver_chunk_size)
        .and_then(|value| value.checked_add(comm_chunk_size))
        .and_then(|value| value.checked_add(ssnd_chunk_size))
        .and_then(|value| value.checked_add(pad as u64))
        .ok_or_else(|| CodecError::Encode("AIFF FORM size overflows".to_string()))?;
    let total_size = 8u64
        .checked_add(form_size)
        .ok_or_else(|| CodecError::Encode("AIFF file size overflows".to_string()))?;
    if total_size > MAX_AIFF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "AIFF output exceeds the {MAX_AIFF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let form_size_u32 = u32::try_from(form_size)
        .map_err(|_| CodecError::Encode("AIFF FORM size exceeds 4 GiB".to_string()))?;
    let ssnd_payload_u32 = u32::try_from(ssnd_payload_size)
        .map_err(|_| CodecError::Encode("AIFF SSND size exceeds 4 GiB".to_string()))?;
    let comm_payload_u32 = u32::try_from(comm_payload_size)
        .map_err(|_| CodecError::Encode("AIFF COMM size exceeds 4 GiB".to_string()))?;
    let total_usize = usize::try_from(total_size)
        .map_err(|_| CodecError::Encode("AIFF file size overflows usize".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(b"FORM");
    bytes.extend_from_slice(&form_size_u32.to_be_bytes());
    bytes.extend_from_slice(if compression.is_some() {
        b"AIFC"
    } else {
        b"AIFF"
    });
    if compression.is_some() {
        bytes.extend_from_slice(b"FVER");
        bytes.extend_from_slice(&4u32.to_be_bytes());
        bytes.extend_from_slice(&AIFC_VERSION_1.to_be_bytes());
    }
    bytes.extend_from_slice(b"COMM");
    bytes.extend_from_slice(&comm_payload_u32.to_be_bytes());
    let channels_i16 = i16::try_from(plan.channels)
        .map_err(|_| CodecError::Encode("AIFF channel count overflows".to_string()))?;
    bytes.extend_from_slice(&channels_i16.to_be_bytes());
    bytes.extend_from_slice(&plan.sample_frames.to_be_bytes());
    bytes.extend_from_slice(&i16::from(plan.bits_per_sample).to_be_bytes());
    bytes.extend_from_slice(&encode_extended_sample_rate(plan.sample_rate));
    if let Some(compression) = compression {
        bytes.extend_from_slice(&1i16.to_be_bytes());
        bytes.extend_from_slice(compression.fourcc());
        let name = compression.name().as_bytes();
        let length = name.len().min(255);
        bytes.push(length as u8);
        bytes.extend_from_slice(&name[..length]);
        if (1 + length) & 1 != 0 {
            bytes.push(0);
        }
    }
    bytes.extend_from_slice(b"SSND");
    bytes.extend_from_slice(&ssnd_payload_u32.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    push_audio_samples(
        &mut bytes,
        &audio.samples_interleaved_i32,
        plan.bits_per_sample,
        little_endian,
    );
    if pad != 0 {
        bytes.push(0);
    }
    Ok(bytes)
}

/// Encode 8/16/24/32-bit signed PCM audio as a canonical big-endian PCM AIFF stream.
pub fn encode_aiff_pcm_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    build_aiff(audio, None)
}

/// Encode 16-bit signed PCM audio as a canonical big-endian PCM AIFF stream.
pub fn encode_aiff_pcm16(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    let extended = FlacAudio {
        sample_rate: audio.sample_rate(),
        channels: audio.channels(),
        bits_per_sample: 16,
        samples_interleaved_i32: audio
            .samples()
            .iter()
            .map(|sample| i32::from(*sample))
            .collect(),
    };
    encode_aiff_pcm_extended(&extended)
}

/// Encode 8/16/24/32-bit signed PCM audio as an AIFC stream using the selected
/// big-endian (`NONE`) or little-endian (`sowt`) PCM compression type.
pub fn encode_aifc_pcm_extended(
    audio: &FlacAudio,
    compression: AiffCompression,
) -> Result<Vec<u8>, CodecError> {
    build_aiff(audio, Some(compression))
}

/// Probe an AIFF/AIFC stream without allocating its samples.
pub(crate) fn probe_aiff(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parts = parse_aiff(bytes)?;
    let duration_ms = u64::try_from(
        u128::from(parts.comm.sample_frames) * 1_000 / u128::from(parts.comm.sample_rate),
    )
    .ok();
    let mut info = MediaInfo::empty(parts.container);
    info.has_audio = true;
    info.audio_codec = Some("pcm".to_string());
    info.audio_sample_rate = Some(parts.comm.sample_rate);
    info.audio_channels = Some(parts.comm.channels);
    info.audio_sample_frames = Some(parts.comm.sample_frames);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
