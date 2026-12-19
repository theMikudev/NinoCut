//! Native CAF (Core Audio Format) PCM encoder and decoder.
//!
//! Decoding accepts CAF version 1 files with zero header flags, a 32-byte
//! desc chunk whose format is lpcm, and one data chunk (the first four data
//! bytes are the edit count and are ignored). The lpcm format supports:
//! - signed two's-complement integer PCM at 8/16/24/32 bits (8-bit is signed),
//!   big-endian or little-endian;
//! - IEEE-754 float32/float64, big-endian or little-endian.
//!
//! Format flags follow the CAF lpcm definition: bit 0 is IsFloat and bit 1 is
//! IsLittleEndian; unknown flag bits are rejected as unsupported. Sample rate
//! is a big-endian f64 that must be a finite positive integral 32-bit value.
//! Channels must be 1-8; framesPerPacket must be 1 and bytesPerPacket must
//! equal channels * bytes-per-sample. Unknown chunks are ignored after their
//! sizes are validated; chunk size -1 extends to end of file. Inputs are
//! bounded to 256 MiB and 64,000,000 interleaved samples, and output to
//! 256 MiB. Malformed headers, chunks, truncation, sizes, and packet geometry
//! return typed errors.
//!
//! Decoding float lpcm into extended PCM (FlacAudio) rejects non-finite
//! samples, clamps to [-1.0, 1.0], multiplies by 2^31, rounds half away from
//! zero, and clamps to the signed 32-bit range, returning bits_per_sample = 32.
//! decode_caf_float preserves finite f32/f64 values as f64. Encoding writes
//! canonical little-endian CAF: integer lpcm at 8/16/24/32 bits (preserving
//! extended audio exactly) and normalized float32/float64 lpcm using
//! sample / 2^(bits-1). Audio is sample-only (no alpha channel).

use crate::flac::FlacAudio;
use crate::wav::{float_to_pcm32, AudioBuffer, FloatAudio};
use crate::{CodecError, ContainerFormat, MediaInfo};

/// Maximum supported CAF channel count.
pub const MAX_CAF_CHANNELS: u16 = 8;
/// Maximum supported interleaved sample count.
pub const MAX_CAF_SAMPLES: usize = 64_000_000;
/// Maximum accepted CAF input size in bytes (256 MiB).
pub const MAX_CAF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced CAF output size in bytes (256 MiB).
pub const MAX_CAF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const CAF_FLAG_IS_FLOAT: u32 = 1 << 0;
const CAF_FLAG_IS_LITTLE_ENDIAN: u32 = 1 << 1;
const CAF_KNOWN_FLAGS: u32 = CAF_FLAG_IS_FLOAT | CAF_FLAG_IS_LITTLE_ENDIAN;

#[derive(Clone, Copy, Debug)]
struct CafDesc {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u8,
    is_float: bool,
    little_endian: bool,
}

struct CafParts {
    desc: CafDesc,
    data_start: usize,
    data_len: usize,
}

fn parse_caf_desc(body: &[u8]) -> Result<CafDesc, CodecError> {
    if body.len() != 32 {
        return Err(CodecError::Decode(format!(
            "CAF desc chunk must be 32 bytes, got {}",
            body.len()
        )));
    }
    let sample_rate_f64 = f64::from_be_bytes(
        body[0..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF sample rate".to_string()))?,
    );
    let format_id = &body[8..12];
    let format_flags = u32::from_be_bytes(
        body[12..16]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF format flags".to_string()))?,
    );
    let bytes_per_packet = u32::from_be_bytes(
        body[16..20]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF bytesPerPacket".to_string()))?,
    );
    let frames_per_packet = u32::from_be_bytes(
        body[20..24]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF framesPerPacket".to_string()))?,
    );
    let channels_raw = u32::from_be_bytes(
        body[24..28]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF channelsPerFrame".to_string()))?,
    );
    let bits_raw = u32::from_be_bytes(
        body[28..32]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated CAF bitsPerChannel".to_string()))?,
    );
    if format_id != b"lpcm" {
        return Err(CodecError::Unsupported(format!(
            "CAF format '{}' is not supported; only lpcm is supported",
            String::from_utf8_lossy(format_id)
        )));
    }
    if format_flags & !CAF_KNOWN_FLAGS != 0 {
        return Err(CodecError::Unsupported(format!(
            "CAF lpcm format flags 0x{format_flags:08x} are not supported"
        )));
    }
    let is_float = format_flags & CAF_FLAG_IS_FLOAT != 0;
    let little_endian = format_flags & CAF_FLAG_IS_LITTLE_ENDIAN != 0;
    let bits_per_sample = if is_float {
        match bits_raw {
            32 | 64 => u8::try_from(bits_raw).map_err(|_| {
                CodecError::Unsupported(format!(
                    "CAF IEEE float bit depth {bits_raw} is not 32 or 64"
                ))
            })?,
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "CAF IEEE float bit depth {bits_raw} is not 32 or 64"
                )));
            }
        }
    } else {
        match bits_raw {
            8 | 16 | 24 | 32 => u8::try_from(bits_raw).map_err(|_| {
                CodecError::Unsupported(format!(
                    "CAF bit depth {bits_raw} is not 8, 16, 24, or 32"
                ))
            })?,
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "CAF bit depth {bits_raw} is not 8, 16, 24, or 32"
                )));
            }
        }
    };
    if channels_raw == 0 || channels_raw > u32::from(MAX_CAF_CHANNELS) {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    let channels = u16::try_from(channels_raw).map_err(|_| {
        CodecError::InvalidFrame("channel count must be 1 to 8".to_string())
    })?;
    if !sample_rate_f64.is_finite() || sample_rate_f64.fract() != 0.0 {
        return Err(CodecError::Decode(
            "CAF sample rate is not a finite integer".to_string(),
        ));
    }
    if sample_rate_f64 <= 0.0 || sample_rate_f64 > f64::from(u32::MAX) {
        return Err(CodecError::InvalidFrame(
            "CAF sample rate must be a positive 32-bit integer".to_string(),
        ));
    }
    let sample_rate = sample_rate_f64 as u32;
    if frames_per_packet != 1 {
        return Err(CodecError::Decode(format!(
            "CAF lpcm framesPerPacket must be 1, got {frames_per_packet}"
        )));
    }
    let expected_bytes_per_packet = u64::from(channels_raw) * u64::from(bits_raw / 8);
    if u64::from(bytes_per_packet) != expected_bytes_per_packet {
        return Err(CodecError::Decode(format!(
            "CAF lpcm bytesPerPacket {bytes_per_packet} does not match {channels_raw} channels of {bits_raw}-bit samples"
        )));
    }
    Ok(CafDesc {
        sample_rate,
        channels,
        bits_per_sample,
        is_float,
        little_endian,
    })
}

fn parse_caf(bytes: &[u8]) -> Result<CafParts, CodecError> {
    if bytes.len() > MAX_CAF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "CAF input exceeds the {MAX_CAF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 8 || &bytes[0..4] != b"caff" {
        return Err(CodecError::Decode("not a CAF stream".to_string()));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    let flags = u16::from_be_bytes([bytes[6], bytes[7]]);
    if version != 1 {
        return Err(CodecError::Unsupported(format!(
            "CAF version {version} is not supported"
        )));
    }
    if flags != 0 {
        return Err(CodecError::Unsupported(format!(
            "CAF header flags 0x{flags:04x} are not supported"
        )));
    }
    let mut offset = 8usize;
    let mut desc: Option<CafDesc> = None;
    let mut data: Option<(usize, usize)> = None;
    while offset < bytes.len() {
        if bytes.len() - offset < 12 {
            return Err(CodecError::Decode(
                "truncated CAF chunk header".to_string(),
            ));
        }
        let chunk_id = &bytes[offset..offset + 4];
        let size_raw = i64::from_be_bytes(
            bytes[offset + 4..offset + 12]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated CAF chunk size".to_string()))?,
        );
        let body_start = offset
            .checked_add(12)
            .ok_or_else(|| CodecError::Decode("CAF chunk offset overflows".to_string()))?;
        let remaining = bytes.len() - body_start;
        let body_len = if size_raw == -1 {
            remaining
        } else if size_raw < 0 {
            return Err(CodecError::Decode(format!(
                "invalid CAF chunk size {size_raw}"
            )));
        } else {
            let declared = u64::try_from(size_raw)
                .map_err(|_| CodecError::Decode("CAF chunk size overflows".to_string()))?;
            if declared > remaining as u64 {
                return Err(CodecError::Decode(format!(
                    "truncated CAF chunk '{}'",
                    String::from_utf8_lossy(chunk_id)
                )));
            }
            usize::try_from(declared)
                .map_err(|_| CodecError::Decode("CAF chunk size overflows".to_string()))?
        };
        let body_end = body_start
            .checked_add(body_len)
            .ok_or_else(|| CodecError::Decode("CAF chunk size overflows".to_string()))?;
        let body = &bytes[body_start..body_end];
        match chunk_id {
            b"desc" => {
                if desc.is_some() {
                    return Err(CodecError::Decode("duplicate CAF desc chunk".to_string()));
                }
                desc = Some(parse_caf_desc(body)?);
            }
            b"data" => {
                if data.is_some() {
                    return Err(CodecError::Decode("duplicate CAF data chunk".to_string()));
                }
                if body.len() < 4 {
                    return Err(CodecError::Decode("short CAF data chunk".to_string()));
                }
                data = Some((body_start + 4, body.len() - 4));
            }
            _ => {}
        }
        offset = body_end;
    }
    let desc = desc.ok_or_else(|| CodecError::Decode("CAF has no desc chunk".to_string()))?;
    let (data_start, data_len) =
        data.ok_or_else(|| CodecError::Decode("CAF has no data chunk".to_string()))?;
    let bytes_per_sample = usize::from(desc.bits_per_sample / 8);
    let block_align = usize::from(desc.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("CAF block alignment overflows".to_string()))?;
    if data_len % block_align != 0 {
        return Err(CodecError::Decode(
            "CAF data chunk is not a whole number of sample frames".to_string(),
        ));
    }
    let sample_frames = data_len / block_align;
    let total_samples = sample_frames
        .checked_mul(usize::from(desc.channels))
        .ok_or_else(|| CodecError::Decode("CAF sample count overflows".to_string()))?;
    if total_samples > MAX_CAF_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "CAF sample count exceeds the {MAX_CAF_SAMPLES}-sample limit"
        )));
    }
    Ok(CafParts {
        desc,
        data_start,
        data_len,
    })
}

fn decode_i16(bytes: [u8; 2], little_endian: bool) -> i32 {
    i32::from(if little_endian {
        i16::from_le_bytes(bytes)
    } else {
        i16::from_be_bytes(bytes)
    })
}

fn decode_i24(triple: &[u8], little_endian: bool) -> i32 {
    let mut value = if little_endian {
        i32::from(triple[0]) | (i32::from(triple[1]) << 8) | (i32::from(triple[2]) << 16)
    } else {
        (i32::from(triple[0]) << 16) | (i32::from(triple[1]) << 8) | i32::from(triple[2])
    };
    if value & 0x0080_0000 != 0 {
        value |= !0x00ff_ffff;
    }
    value
}

fn decode_i32(quad: [u8; 4], little_endian: bool) -> i32 {
    if little_endian {
        i32::from_le_bytes(quad)
    } else {
        i32::from_be_bytes(quad)
    }
}

fn decode_f32(quad: [u8; 4], little_endian: bool) -> f32 {
    if little_endian {
        f32::from_le_bytes(quad)
    } else {
        f32::from_be_bytes(quad)
    }
}

fn decode_f64(octet: [u8; 8], little_endian: bool) -> f64 {
    if little_endian {
        f64::from_le_bytes(octet)
    } else {
        f64::from_be_bytes(octet)
    }
}

fn decode_integer_samples(data: &[u8], desc: &CafDesc) -> Result<Vec<i32>, CodecError> {
    match desc.bits_per_sample {
        8 => Ok(data.iter().map(|byte| i32::from(*byte as i8)).collect()),
        16 => Ok(data
            .chunks_exact(2)
            .map(|pair| decode_i16([pair[0], pair[1]], desc.little_endian))
            .collect()),
        24 => Ok(data
            .chunks_exact(3)
            .map(|triple| decode_i24(triple, desc.little_endian))
            .collect()),
        32 => Ok(data
            .chunks_exact(4)
            .map(|quad| decode_i32([quad[0], quad[1], quad[2], quad[3]], desc.little_endian))
            .collect()),
        other => Err(CodecError::Unsupported(format!(
            "CAF bit depth {other} is not 8, 16, 24, or 32"
        ))),
    }
}

fn decode_float_values(data: &[u8], desc: &CafDesc) -> Result<Vec<f64>, CodecError> {
    match desc.bits_per_sample {
        32 => {
            let mut samples = Vec::with_capacity(data.len() / 4);
            for quad in data.chunks_exact(4) {
                let value = f64::from(decode_f32(
                    [quad[0], quad[1], quad[2], quad[3]],
                    desc.little_endian,
                ));
                if !value.is_finite() {
                    return Err(CodecError::Decode(
                        "CAF float sample is not finite".to_string(),
                    ));
                }
                samples.push(value);
            }
            Ok(samples)
        }
        64 => {
            let mut samples = Vec::with_capacity(data.len() / 8);
            for octet in data.chunks_exact(8) {
                let value = decode_f64(
                    [
                        octet[0], octet[1], octet[2], octet[3], octet[4], octet[5], octet[6],
                        octet[7],
                    ],
                    desc.little_endian,
                );
                if !value.is_finite() {
                    return Err(CodecError::Decode(
                        "CAF float sample is not finite".to_string(),
                    ));
                }
                samples.push(value);
            }
            Ok(samples)
        }
        other => Err(CodecError::Unsupported(format!(
            "CAF IEEE float bit depth {other} is not 32 or 64"
        ))),
    }
}

/// Decode a CAF lpcm stream as extended interleaved audio.
///
/// Integer lpcm keeps its bit depth; IEEE float lpcm is converted to signed
/// 32-bit PCM (clamp [-1, 1], scale by 2^31, round half away from zero,
/// clamp to i32, bits_per_sample = 32) and rejects non-finite samples.
pub fn decode_caf_pcm_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    let parts = parse_caf(bytes)?;
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let (bits_per_sample, samples) = if parts.desc.is_float {
        let floats = decode_float_values(data, &parts.desc)?;
        let samples = floats.into_iter().map(float_to_pcm32).collect();
        (32u8, samples)
    } else {
        (
            parts.desc.bits_per_sample,
            decode_integer_samples(data, &parts.desc)?,
        )
    };
    Ok(FlacAudio {
        sample_rate: parts.desc.sample_rate,
        channels: parts.desc.channels,
        bits_per_sample,
        samples_interleaved_i32: samples,
    })
}

/// Decode a CAF IEEE-float lpcm stream preserving finite f32/f64 samples.
///
/// Integer lpcm streams return a typed unsupported error; use
/// decode_caf_pcm_extended for integer PCM or converted float values.
pub fn decode_caf_float(bytes: &[u8]) -> Result<FloatAudio, CodecError> {
    let parts = parse_caf(bytes)?;
    if !parts.desc.is_float {
        return Err(CodecError::Unsupported(
            "CAF format is not IEEE float".to_string(),
        ));
    }
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples = decode_float_values(data, &parts.desc)?;
    Ok(FloatAudio {
        sample_rate: parts.desc.sample_rate,
        channels: parts.desc.channels,
        bits_per_sample: parts.desc.bits_per_sample,
        samples_interleaved_f64: samples,
    })
}

/// Decode a 16-bit signed integer lpcm CAF stream as PCM16 audio.
///
/// Other bit depths and float lpcm return a typed unsupported error.
pub fn decode_caf_pcm16(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let parts = parse_caf(bytes)?;
    if parts.desc.is_float || parts.desc.bits_per_sample != 16 {
        return Err(CodecError::Unsupported(format!(
            "CAF bit depth {} is not 16-bit integer PCM",
            parts.desc.bits_per_sample
        )));
    }
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples: Vec<i16> = data
        .chunks_exact(2)
        .map(|pair| {
            if parts.desc.little_endian {
                i16::from_le_bytes([pair[0], pair[1]])
            } else {
                i16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    AudioBuffer::new(parts.desc.sample_rate, parts.desc.channels, samples)
}

fn validate_caf_pcm_input(audio: &FlacAudio) -> Result<(), CodecError> {
    if !matches!(audio.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "CAF bit depth {} is not 8, 16, 24, or 32",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > MAX_CAF_CHANNELS {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    if audio.sample_rate == 0 {
        return Err(CodecError::InvalidFrame(
            "sample rate must be greater than zero".to_string(),
        ));
    }
    let channels = usize::from(audio.channels);
    if audio.samples_interleaved_i32.len() % channels != 0 {
        return Err(CodecError::InvalidFrame(
            "sample count is not a whole number of frames".to_string(),
        ));
    }
    if audio.samples_interleaved_i32.len() > MAX_CAF_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "CAF sample count exceeds the {MAX_CAF_SAMPLES}-sample limit"
        )));
    }
    let (min_sample, max_sample) = match audio.bits_per_sample {
        8 => (-128i32, 127i32),
        16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
        24 => (-8_388_608i32, 8_388_607i32),
        32 => (i32::MIN, i32::MAX),
        _ => {
            return Err(CodecError::Unsupported(format!(
                "CAF bit depth {} is not 8, 16, 24, or 32",
                audio.bits_per_sample
            )));
        }
    };
    for &sample in &audio.samples_interleaved_i32 {
        if sample < min_sample || sample > max_sample {
            return Err(CodecError::Encode(format!(
                "CAF sample {sample} does not fit in {} bits",
                audio.bits_per_sample
            )));
        }
    }
    let data_len = audio
        .samples_interleaved_i32
        .len()
        .checked_mul(usize::from(audio.bits_per_sample / 8))
        .ok_or_else(|| CodecError::Encode("CAF data size overflows".to_string()))?;
    let total_size = data_len
        .checked_add(68)
        .ok_or_else(|| CodecError::Encode("CAF file size overflows".to_string()))?;
    if data_len > MAX_CAF_OUTPUT_BYTES || total_size > MAX_CAF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "CAF output exceeds the {MAX_CAF_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_caf_float_input(audio: &FloatAudio) -> Result<usize, CodecError> {
    if !matches!(audio.bits_per_sample, 32 | 64) {
        return Err(CodecError::Unsupported(format!(
            "CAF IEEE float bit depth {} is not 32 or 64",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > MAX_CAF_CHANNELS {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    if audio.sample_rate == 0 {
        return Err(CodecError::InvalidFrame(
            "sample rate must be greater than zero".to_string(),
        ));
    }
    let channels = usize::from(audio.channels);
    if audio.samples_interleaved_f64.len() % channels != 0 {
        return Err(CodecError::InvalidFrame(
            "sample count is not a whole number of frames".to_string(),
        ));
    }
    if audio.samples_interleaved_f64.len() > MAX_CAF_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "CAF sample count exceeds the {MAX_CAF_SAMPLES}-sample limit"
        )));
    }
    for &sample in &audio.samples_interleaved_f64 {
        if !sample.is_finite() {
            return Err(CodecError::Encode(
                "CAF float sample is not finite".to_string(),
            ));
        }
        if audio.bits_per_sample == 32 && !(sample as f32).is_finite() {
            return Err(CodecError::Encode(
                "CAF float sample is not finite as f32".to_string(),
            ));
        }
    }
    let bytes_per_sample = usize::from(audio.bits_per_sample / 8);
    let data_len = audio
        .samples_interleaved_f64
        .len()
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Encode("CAF data size overflows".to_string()))?;
    let total_size = data_len
        .checked_add(68)
        .ok_or_else(|| CodecError::Encode("CAF file size overflows".to_string()))?;
    if data_len > MAX_CAF_OUTPUT_BYTES || total_size > MAX_CAF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "CAF output exceeds the {MAX_CAF_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(data_len)
}

fn build_caf(
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u8,
    is_float: bool,
    payload: &[u8],
) -> Result<Vec<u8>, CodecError> {
    let bytes_per_sample = u64::from(bits_per_sample / 8);
    let bytes_per_packet = u64::from(channels)
        .checked_mul(bytes_per_sample)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| CodecError::Encode("CAF bytesPerPacket overflows".to_string()))?;
    let data_bytes = u64::try_from(payload.len())
        .map_err(|_| CodecError::Encode("CAF data size overflows".to_string()))?;
    let total_size = 68u64
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Encode("CAF file size overflows".to_string()))?;
    if data_bytes > MAX_CAF_OUTPUT_BYTES as u64 || total_size > MAX_CAF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "CAF output exceeds the {MAX_CAF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let data_chunk_size = i64::try_from(4u64.checked_add(data_bytes).ok_or_else(|| {
        CodecError::Encode("CAF data chunk size overflows".to_string())
    })?)
    .map_err(|_| CodecError::Encode("CAF data chunk size exceeds i64".to_string()))?;
    let total_usize = usize::try_from(total_size)
        .map_err(|_| CodecError::Encode("CAF file size overflows usize".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(b"caff");
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(b"desc");
    bytes.extend_from_slice(&32i64.to_be_bytes());
    bytes.extend_from_slice(&f64::from(sample_rate).to_be_bytes());
    bytes.extend_from_slice(b"lpcm");
    let mut format_flags = CAF_FLAG_IS_LITTLE_ENDIAN;
    if is_float {
        format_flags |= CAF_FLAG_IS_FLOAT;
    }
    bytes.extend_from_slice(&format_flags.to_be_bytes());
    bytes.extend_from_slice(&bytes_per_packet.to_be_bytes());
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&u32::from(channels).to_be_bytes());
    bytes.extend_from_slice(&u32::from(bits_per_sample).to_be_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_chunk_size.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Encode 8/16/24/32-bit signed PCM audio as canonical little-endian CAF lpcm.
pub fn encode_caf_pcm_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    validate_caf_pcm_input(audio)?;
    let bytes_per_sample = usize::from(audio.bits_per_sample / 8);
    let data_len = audio
        .samples_interleaved_i32
        .len()
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Encode("CAF data size overflows".to_string()))?;
    let mut payload = Vec::with_capacity(data_len);
    for &sample in &audio.samples_interleaved_i32 {
        match audio.bits_per_sample {
            8 => payload.push(sample as i8 as u8),
            16 => payload.extend_from_slice(&(sample as i16).to_le_bytes()),
            24 => {
                let raw = sample.to_le_bytes();
                payload.extend_from_slice(&raw[0..3]);
            }
            32 => payload.extend_from_slice(&sample.to_le_bytes()),
            _ => {
                return Err(CodecError::Unsupported(format!(
                    "CAF bit depth {} is not 8, 16, 24, or 32",
                    audio.bits_per_sample
                )));
            }
        }
    }
    build_caf(
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
        false,
        &payload,
    )
}

/// Encode PCM16 audio as canonical little-endian CAF lpcm.
pub fn encode_caf_pcm16(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    let extended = FlacAudio {
        sample_rate: audio.sample_rate(),
        channels: audio.channels(),
        bits_per_sample: 16,
        samples_interleaved_i32: audio.samples().iter().map(|s| i32::from(*s)).collect(),
    };
    encode_caf_pcm_extended(&extended)
}

/// Encode finite IEEE-float audio as canonical little-endian CAF lpcm.
///
/// Accepts FloatAudio with 32 or 64 bits per sample; f64 values are rounded
/// to f32 for 32-bit output and must remain finite after conversion.
pub fn encode_caf_float(audio: &FloatAudio) -> Result<Vec<u8>, CodecError> {
    let data_len = validate_caf_float_input(audio)?;
    let mut payload = Vec::with_capacity(data_len);
    if audio.bits_per_sample == 32 {
        for &sample in &audio.samples_interleaved_f64 {
            let value = sample as f32;
            if !value.is_finite() {
                return Err(CodecError::Encode(
                    "CAF float sample is not finite as f32".to_string(),
                ));
            }
            payload.extend_from_slice(&value.to_le_bytes());
        }
    } else {
        for &sample in &audio.samples_interleaved_f64 {
            payload.extend_from_slice(&sample.to_le_bytes());
        }
    }
    build_caf(
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
        true,
        &payload,
    )
}

fn caf_pcm_scale(bits_per_sample: u8) -> Option<f64> {
    match bits_per_sample {
        8 => Some(128.0),
        16 => Some(32_768.0),
        24 => Some(8_388_608.0),
        32 => Some(2_147_483_648.0),
        _ => None,
    }
}

fn caf_pcm_to_float_audio(audio: &FlacAudio, float_bits: u8) -> Result<FloatAudio, CodecError> {
    validate_caf_pcm_input(audio)?;
    let scale = caf_pcm_scale(audio.bits_per_sample).ok_or_else(|| {
        CodecError::Unsupported(format!(
            "CAF bit depth {} is not 8, 16, 24, or 32",
            audio.bits_per_sample
        ))
    })?;
    let samples = audio
        .samples_interleaved_i32
        .iter()
        .map(|sample| f64::from(*sample) / scale)
        .collect();
    Ok(FloatAudio {
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        bits_per_sample: float_bits,
        samples_interleaved_f64: samples,
    })
}

/// Encode PCM audio as canonical little-endian CAF IEEE-float32 lpcm.
pub fn encode_caf_float32(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_caf_float(&caf_pcm_to_float_audio(audio, 32)?)
}

/// Encode PCM audio as canonical little-endian CAF IEEE-float64 lpcm.
pub fn encode_caf_float64(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_caf_float(&caf_pcm_to_float_audio(audio, 64)?)
}

/// Probe a CAF lpcm stream without allocating samples.
pub(crate) fn probe_caf(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parts = parse_caf(bytes)?;
    let bytes_per_sample = usize::from(parts.desc.bits_per_sample / 8);
    let block_align = usize::from(parts.desc.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("CAF block alignment overflows".to_string()))?;
    let sample_frames = (parts.data_len / block_align) as u64;
    let duration_ms = u64::try_from(
        u128::from(sample_frames) * 1_000 / u128::from(parts.desc.sample_rate),
    )
    .ok();
    let mut info = MediaInfo::empty(ContainerFormat::Caf);
    info.has_audio = true;
    info.audio_codec = Some(
        if parts.desc.is_float {
            "float"
        } else {
            "pcm"
        }
        .to_string(),
    );
    info.audio_sample_rate = Some(parts.desc.sample_rate);
    info.audio_channels = Some(parts.desc.channels);
    info.audio_sample_frames = Some(sample_frames);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
