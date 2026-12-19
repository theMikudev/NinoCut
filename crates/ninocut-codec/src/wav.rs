//! Native RIFF/WAVE and RF64 PCM/float audio encoder and decoder.
//!
//! Standard RIFF/WAVE decoding supports:
//! - PCM format tag 1 at 8-bit unsigned, and 16/24/32-bit signed
//!   little-endian samples, 1-8 channels.
//! - IEEE-754 float format tag 3 at 32-bit or 64-bit little-endian samples.
//! - WAVE_FORMAT_EXTENSIBLE (tag 0xFFFE) with the PCM or IEEE float subformat
//!   GUID, exact container-width valid bits (0 is treated as the container
//!   width), and an optional channel mask whose non-zero value must use only
//!   defined speaker bits (bits 0-17) and match the channel count.
//! - RF64 (RF64/WAVE) with a leading ds64 chunk carrying 64-bit riff/data
//!   sizes and an optional chunk-size table.
//!
//! IEEE float decoding into extended PCM (FlacAudio) rejects non-finite
//! samples, clamps to [-1.0, 1.0], multiplies by 2^31 (2147483648.0), rounds
//! half away from zero, and clamps to the signed 32-bit range, returning
//! bits_per_sample = 32. FloatAudio decoding preserves finite 32/64-bit
//! values as f64. Encoding PCM to float uses sample / 2^(bits-1), rounded to
//! IEEE-754 f32 for 32-bit output. Audio is sample-only (no alpha channel).
//!
//! Inputs are bounded to 256 MiB and 64,000,000 interleaved samples; new
//! float encoders and extended PCM encoding are bounded to 256 MiB output.
//! Existing canonical PCM16 and extensible PCM byte layouts are preserved.

use crate::flac::FlacAudio;
use crate::CodecError;

/// Maximum accepted WAV/RF64 input size in bytes (256 MiB).
pub const MAX_WAV_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced WAV output size in bytes (256 MiB).
pub const MAX_WAV_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum interleaved sample count decoded or encoded.
pub const MAX_WAV_SAMPLES: usize = 64_000_000;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const WAVE_SUBFORMAT_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];
const WAVE_SUBFORMAT_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];
const WAVE_CHANNEL_MASK_DEFINED_BITS: u32 = 0x0003_ffff;

/// Interleaved signed 16-bit PCM audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioBuffer {
    sample_rate: u32,
    channels: u16,
    samples: Vec<i16>,
}

impl AudioBuffer {
    /// Create a PCM buffer. Samples are interleaved by channel.
    pub fn new(sample_rate: u32, channels: u16, samples: Vec<i16>) -> Result<Self, CodecError> {
        if sample_rate == 0 {
            return Err(CodecError::InvalidFrame(
                "sample rate must be greater than zero".to_string(),
            ));
        }
        if channels == 0 || channels > 8 {
            return Err(CodecError::InvalidFrame(
                "channel count must be 1 to 8".to_string(),
            ));
        }
        if samples.len() % usize::from(channels) != 0 {
            return Err(CodecError::InvalidFrame(
                "sample count is not a whole number of frames".to_string(),
            ));
        }
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Sample rate in Hz.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count.
    #[must_use]
    pub const fn channels(&self) -> u16 {
        self.channels
    }

    /// Interleaved samples.
    #[must_use]
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }
}

/// Interleaved IEEE-754 floating-point audio decoded from WAV or CAF.
///
/// Values are stored as f64 (f32 samples widen exactly). Samples are not
/// required to be inside [-1.0, 1.0]; integer conversion clamps to that range.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatAudio {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Channel count (1 through 8).
    pub channels: u16,
    /// Float bit depth: 32 or 64.
    pub bits_per_sample: u8,
    /// Interleaved finite IEEE-754 samples.
    pub samples_interleaved_f64: Vec<f64>,
}

impl FloatAudio {
    /// Create a floating-point audio buffer with finite samples.
    pub fn new(
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u8,
        samples: Vec<f64>,
    ) -> Result<Self, CodecError> {
        if sample_rate == 0 {
            return Err(CodecError::InvalidFrame(
                "sample rate must be greater than zero".to_string(),
            ));
        }
        if channels == 0 || channels > 8 {
            return Err(CodecError::InvalidFrame(
                "channel count must be 1 to 8".to_string(),
            ));
        }
        if !matches!(bits_per_sample, 32 | 64) {
            return Err(CodecError::Unsupported(format!(
                "IEEE float bit depth {bits_per_sample} is not 32 or 64"
            )));
        }
        if samples.len() % usize::from(channels) != 0 {
            return Err(CodecError::InvalidFrame(
                "sample count is not a whole number of frames".to_string(),
            ));
        }
        if samples.len() > MAX_WAV_SAMPLES {
            return Err(CodecError::Unsupported(format!(
                "float sample count exceeds the {MAX_WAV_SAMPLES}-sample limit"
            )));
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(CodecError::InvalidFrame(
                "IEEE float samples must be finite".to_string(),
            ));
        }
        Ok(Self {
            sample_rate,
            channels,
            bits_per_sample,
            samples_interleaved_f64: samples,
        })
    }

    /// Sample rate in Hz.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Channel count.
    #[must_use]
    pub const fn channels(&self) -> u16 {
        self.channels
    }

    /// Float bit depth (32 or 64).
    #[must_use]
    pub const fn bits_per_sample(&self) -> u8 {
        self.bits_per_sample
    }

    /// Interleaved float samples as f64.
    #[must_use]
    pub fn samples(&self) -> &[f64] {
        &self.samples_interleaved_f64
    }
}

/// Convert one finite float sample to signed 32-bit PCM.
///
/// Clamps to [-1.0, 1.0], scales by 2^31, rounds half away from zero, and
/// clamps to the signed 32-bit range.
pub(crate) fn float_to_pcm32(sample: f64) -> i32 {
    let scaled = (sample.clamp(-1.0, 1.0) * 2_147_483_648.0f64).round();
    scaled.clamp(-2_147_483_648.0, 2_147_483_647.0) as i32
}

fn pcm_to_f64_scale(bits_per_sample: u8) -> Option<f64> {
    match bits_per_sample {
        8 => Some(128.0),
        16 => Some(32_768.0),
        24 => Some(8_388_608.0),
        32 => Some(2_147_483_648.0),
        _ => None,
    }
}

/// Encode interleaved PCM16 as a canonical RIFF/WAVE byte stream.
pub fn encode_wav_pcm16(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    let data_bytes = audio
        .samples
        .len()
        .checked_mul(2)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| CodecError::Encode("WAV data exceeds 4 GiB".to_string()))?;
    let block_align = audio
        .channels
        .checked_mul(2)
        .ok_or_else(|| CodecError::Encode("channel block size overflows".to_string()))?;
    let byte_rate = audio
        .sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| CodecError::Encode("byte rate overflows".to_string()))?;
    let riff_size = 36u32
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Encode("RIFF size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(44 + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&audio.channels.to_le_bytes());
    bytes.extend_from_slice(&audio.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    for sample in &audio.samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WavSampleKind {
    Pcm,
    Float,
}

#[derive(Clone, Copy, Debug)]
struct WavFormat {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    kind: WavSampleKind,
}

#[derive(Clone, Debug)]
struct Ds64Chunk {
    riff_size: u64,
    data_size: u64,
    table: Vec<([u8; 4], u64)>,
}

struct WavParts {
    format: WavFormat,
    data_start: usize,
    data_len: usize,
}

fn parse_wav_fmt(body: &[u8]) -> Result<WavFormat, CodecError> {
    if body.len() < 16 {
        return Err(CodecError::Decode("short fmt chunk".to_string()));
    }
    let format_tag = u16::from_le_bytes([body[0], body[1]]);
    let channels = u16::from_le_bytes([body[2], body[3]]);
    let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let block_align = u16::from_le_bytes([body[12], body[13]]);
    let bits = u16::from_le_bytes([body[14], body[15]]);
    let mut extensible = false;
    let kind = match format_tag {
        WAVE_FORMAT_PCM => WavSampleKind::Pcm,
        WAVE_FORMAT_IEEE_FLOAT => WavSampleKind::Float,
        WAVE_FORMAT_EXTENSIBLE => {
            if body.len() < 18 {
                return Err(CodecError::Decode(
                    "short WAVE_FORMAT_EXTENSIBLE fmt chunk".to_string(),
                ));
            }
            let cb_size = u16::from_le_bytes([body[16], body[17]]);
            if cb_size < 22 {
                return Err(CodecError::Decode(
                    "WAVE_FORMAT_EXTENSIBLE cbSize must be at least 22".to_string(),
                ));
            }
            let required = 18usize + usize::from(cb_size);
            if body.len() < required || body.len() < 40 {
                return Err(CodecError::Decode(
                    "short WAVE_FORMAT_EXTENSIBLE fmt chunk".to_string(),
                ));
            }
            let valid_bits = u16::from_le_bytes([body[18], body[19]]);
            let channel_mask =
                u32::from_le_bytes([body[20], body[21], body[22], body[23]]);
            let guid = &body[24..40];
            let subformat_kind = if guid == &WAVE_SUBFORMAT_PCM[..] {
                WavSampleKind::Pcm
            } else if guid == &WAVE_SUBFORMAT_IEEE_FLOAT[..] {
                WavSampleKind::Float
            } else {
                return Err(CodecError::Unsupported(
                    "WAVE_FORMAT_EXTENSIBLE subformat GUID is not PCM or IEEE float"
                        .to_string(),
                ));
            };
            if valid_bits != 0 && valid_bits != bits {
                return Err(CodecError::Unsupported(format!(
                    "WAVE_FORMAT_EXTENSIBLE valid bits {valid_bits} do not match container width {bits}"
                )));
            }
            if channel_mask != 0 {
                if channel_mask & !WAVE_CHANNEL_MASK_DEFINED_BITS != 0 {
                    return Err(CodecError::Decode(
                        "WAVE_FORMAT_EXTENSIBLE channel mask contains undefined speaker bits"
                            .to_string(),
                    ));
                }
                if channel_mask.count_ones() != u32::from(channels) {
                    return Err(CodecError::Decode(
                        "WAVE_FORMAT_EXTENSIBLE channel mask does not match channel count"
                            .to_string(),
                    ));
                }
            }
            extensible = true;
            subformat_kind
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "WAV format tag {other} is not PCM or IEEE float"
            )));
        }
    };
    match kind {
        WavSampleKind::Pcm => {
            if !matches!(bits, 8 | 16 | 24 | 32) {
                return Err(CodecError::Unsupported(format!(
                    "WAV bit depth {bits} is not 8, 16, 24, or 32"
                )));
            }
        }
        WavSampleKind::Float => {
            if !matches!(bits, 32 | 64) {
                return Err(CodecError::Unsupported(format!(
                    "WAV IEEE float bit depth {bits} is not 32 or 64"
                )));
            }
        }
    }
    if channels == 0 || channels > 8 {
        return Err(CodecError::InvalidFrame(
            "channel count must be 1 to 8".to_string(),
        ));
    }
    if sample_rate == 0 {
        return Err(CodecError::InvalidFrame(
            "sample rate must be greater than zero".to_string(),
        ));
    }
    if extensible || kind == WavSampleKind::Float {
        let expected = u32::from(channels) * u32::from(bits / 8);
        if u32::from(block_align) != expected {
            return Err(CodecError::Decode(format!(
                "WAV block alignment {block_align} does not match {channels} channels of {bits}-bit samples"
            )));
        }
    }
    Ok(WavFormat {
        channels,
        sample_rate,
        bits_per_sample: bits,
        kind,
    })
}

fn parse_ds64(body: &[u8]) -> Result<Ds64Chunk, CodecError> {
    if body.len() < 28 {
        return Err(CodecError::Decode("short RF64 ds64 chunk".to_string()));
    }
    let riff_size = u64::from_le_bytes(
        body[0..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated RF64 ds64 riff size".to_string()))?,
    );
    let data_size = u64::from_le_bytes(
        body[8..16]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated RF64 ds64 data size".to_string()))?,
    );
    let table_len = u32::from_le_bytes(
        body[24..28]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated RF64 ds64 table length".to_string()))?,
    );
    let table_len = usize::try_from(table_len)
        .map_err(|_| CodecError::Decode("RF64 ds64 table length overflows".to_string()))?;
    let table_bytes = table_len
        .checked_mul(12)
        .ok_or_else(|| CodecError::Decode("RF64 ds64 table size overflows".to_string()))?;
    let table_end = 28usize
        .checked_add(table_bytes)
        .ok_or_else(|| CodecError::Decode("RF64 ds64 table size overflows".to_string()))?;
    if table_end > body.len() {
        return Err(CodecError::Decode("truncated RF64 ds64 table".to_string()));
    }
    let mut table = Vec::with_capacity(table_len);
    for index in 0..table_len {
        let start = 28 + index * 12;
        let id: [u8; 4] = body[start..start + 4]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated RF64 ds64 table entry".to_string()))?;
        let size = u64::from_le_bytes(
            body[start + 4..start + 12]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated RF64 ds64 table entry".to_string()))?,
        );
        table.push((id, size));
    }
    Ok(Ds64Chunk {
        riff_size,
        data_size,
        table,
    })
}

fn parse_wav(bytes: &[u8]) -> Result<WavParts, CodecError> {
    if bytes.len() > MAX_WAV_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WAV input exceeds the {MAX_WAV_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 12 {
        return Err(CodecError::Decode("not a RIFF/WAVE stream".to_string()));
    }
    let is_rf64 = &bytes[0..4] == b"RF64";
    let is_riff = &bytes[0..4] == b"RIFF";
    if !(is_riff || is_rf64) || &bytes[8..12] != b"WAVE" {
        return Err(CodecError::Decode("not a RIFF/WAVE stream".to_string()));
    }
    let mut container_end = bytes.len();
    let mut ds64: Option<Ds64Chunk> = None;
    let mut offset = 12usize;
    if is_rf64 {
        if bytes.len() - offset < 8 || &bytes[offset..offset + 4] != b"ds64" {
            return Err(CodecError::Decode(
                "RF64 is missing its leading ds64 chunk".to_string(),
            ));
        }
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated chunk size".to_string()))?,
        ) as usize;
        let body_start = offset
            .checked_add(8)
            .ok_or_else(|| CodecError::Decode("chunk offset overflows".to_string()))?;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("chunk size overflows".to_string()))?;
        if body_end > bytes.len() {
            return Err(CodecError::Decode("truncated WAV chunk".to_string()));
        }
        let parsed = parse_ds64(&bytes[body_start..body_end])?;
        if parsed.data_size > MAX_WAV_INPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "RF64 data chunk exceeds the {MAX_WAV_INPUT_BYTES}-byte limit"
            )));
        }
        if parsed.riff_size < 4 {
            return Err(CodecError::Decode(
                "RF64 ds64 riff size is too small".to_string(),
            ));
        }
        if parsed.riff_size > MAX_WAV_INPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "RF64 file size exceeds the {MAX_WAV_INPUT_BYTES}-byte limit"
            )));
        }
        let end = 8u64
            .checked_add(parsed.riff_size)
            .ok_or_else(|| CodecError::Decode("RF64 ds64 riff size overflows".to_string()))?;
        if end > MAX_WAV_INPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "RF64 file size exceeds the {MAX_WAV_INPUT_BYTES}-byte limit"
            )));
        }
        if end > bytes.len() as u64 {
            return Err(CodecError::Decode(
                "truncated RF64: ds64 riff size exceeds input".to_string(),
            ));
        }
        container_end = end as usize;
        ds64 = Some(parsed);
        offset = body_end + (size & 1);
        if offset > container_end {
            return Err(CodecError::Decode("truncated RF64 ds64 chunk".to_string()));
        }
    }
    let mut format: Option<WavFormat> = None;
    let mut data: Option<(usize, usize)> = None;
    while offset < container_end {
        if container_end - offset < 8 {
            return Err(CodecError::Decode(
                "truncated WAV chunk header".to_string(),
            ));
        }
        let id = &bytes[offset..offset + 4];
        let raw_size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated chunk size".to_string()))?,
        );
        let mut size = u64::from(raw_size);
        if is_rf64 && raw_size == u32::MAX {
            let ds64 = ds64
                .as_ref()
                .ok_or_else(|| CodecError::Decode("RF64 chunk size requires ds64".to_string()))?;
            if let Some((_, table_size)) = ds64
                .table
                .iter()
                .find(|(chunk_id, _)| &chunk_id[..] == id)
            {
                size = *table_size;
            } else if id == b"data" {
                size = ds64.data_size;
            } else {
                return Err(CodecError::Decode(format!(
                    "RF64 chunk '{}' uses a placeholder size without a ds64 entry",
                    String::from_utf8_lossy(id)
                )));
            }
        }
        let body_start = offset
            .checked_add(8)
            .ok_or_else(|| CodecError::Decode("chunk offset overflows".to_string()))?;
        let body_end_u64 = (body_start as u64)
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("chunk size overflows".to_string()))?;
        if body_end_u64 > container_end as u64 {
            return Err(CodecError::Decode("truncated WAV chunk".to_string()));
        }
        let body_end = usize::try_from(body_end_u64)
            .map_err(|_| CodecError::Decode("chunk offset overflows".to_string()))?;
        let body = &bytes[body_start..body_end];
        match id {
            b"fmt " => {
                if format.is_some() {
                    return Err(CodecError::Decode("duplicate WAV fmt chunk".to_string()));
                }
                format = Some(parse_wav_fmt(body)?);
            }
            b"data" => {
                if data.is_some() {
                    return Err(CodecError::Decode("duplicate WAV data chunk".to_string()));
                }
                data = Some((body_start, body.len()));
            }
            b"ds64" if is_rf64 => {
                return Err(CodecError::Decode(
                    "duplicate RF64 ds64 chunk".to_string(),
                ));
            }
            _ => {}
        }
        let padded = if size & 1 != 0 { 1usize } else { 0usize };
        offset = body_end
            .checked_add(padded)
            .ok_or_else(|| CodecError::Decode("chunk offset overflows".to_string()))?;
    }
    let format = format.ok_or_else(|| CodecError::Decode("WAV has no fmt chunk".to_string()))?;
    let (data_start, data_len) =
        data.ok_or_else(|| CodecError::Decode("WAV has no data chunk".to_string()))?;
    let bytes_per_sample = usize::from(format.bits_per_sample / 8);
    let block_align = usize::from(format.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("WAV block alignment overflows".to_string()))?;
    if data_len % block_align != 0 {
        return Err(CodecError::Decode(
            "WAV data chunk is not a whole number of sample frames".to_string(),
        ));
    }
    let total_samples = data_len / bytes_per_sample;
    if total_samples > MAX_WAV_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "WAV sample count exceeds the {MAX_WAV_SAMPLES}-sample limit"
        )));
    }
    Ok(WavParts {
        format,
        data_start,
        data_len,
    })
}

fn decode_float_samples(data: &[u8], bits_per_sample: u16) -> Result<Vec<f64>, CodecError> {
    match bits_per_sample {
        32 => {
            let mut samples = Vec::with_capacity(data.len() / 4);
            for quad in data.chunks_exact(4) {
                let value = f32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]);
                if !value.is_finite() {
                    return Err(CodecError::Decode(
                        "WAV IEEE float sample is not finite".to_string(),
                    ));
                }
                samples.push(f64::from(value));
            }
            Ok(samples)
        }
        64 => {
            let mut samples = Vec::with_capacity(data.len() / 8);
            for octet in data.chunks_exact(8) {
                let value = f64::from_le_bytes([
                    octet[0], octet[1], octet[2], octet[3], octet[4], octet[5], octet[6],
                    octet[7],
                ]);
                if !value.is_finite() {
                    return Err(CodecError::Decode(
                        "WAV IEEE float sample is not finite".to_string(),
                    ));
                }
                samples.push(value);
            }
            Ok(samples)
        }
        other => Err(CodecError::Unsupported(format!(
            "WAV IEEE float bit depth {other} is not 32 or 64"
        ))),
    }
}

fn decode_pcm_samples(data: &[u8], bits_per_sample: u16) -> Result<Vec<i32>, CodecError> {
    match bits_per_sample {
        8 => Ok(data.iter().map(|byte| i32::from(*byte) - 128).collect()),
        16 => Ok(data
            .chunks_exact(2)
            .map(|pair| i32::from(i16::from_le_bytes([pair[0], pair[1]])))
            .collect()),
        24 => Ok(data
            .chunks_exact(3)
            .map(|triple| {
                let mut value = i32::from(triple[0])
                    | (i32::from(triple[1]) << 8)
                    | (i32::from(triple[2]) << 16);
                if value & 0x0080_0000 != 0 {
                    value |= !0x00ff_ffff;
                }
                value
            })
            .collect()),
        32 => Ok(data
            .chunks_exact(4)
            .map(|quad| i32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]))
            .collect()),
        other => Err(CodecError::Unsupported(format!(
            "WAV bit depth {other} is not 8, 16, 24, or 32"
        ))),
    }
}

/// Decode a canonical or chunked RIFF/WAVE PCM16 stream.
pub fn decode_wav_pcm16(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    let parts = parse_wav(bytes)?;
    if parts.format.kind != WavSampleKind::Pcm {
        return Err(CodecError::Unsupported(
            "WAV format tag is not PCM".to_string(),
        ));
    }
    if parts.format.bits_per_sample != 16 {
        return Err(CodecError::Unsupported(format!(
            "WAV bit depth {} is not 16",
            parts.format.bits_per_sample
        )));
    }
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples: Vec<i16> = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    AudioBuffer::new(parts.format.sample_rate, parts.format.channels, samples)
}

/// Decode a WAV/RF64 PCM or IEEE-float stream as extended interleaved audio.
///
/// Integer PCM keeps its bit depth. IEEE float32/float64 samples are
/// converted to signed 32-bit PCM as documented in the module header
/// (clamp to [-1, 1], scale by 2^31, round half away from zero, clamp to
/// i32), with bits_per_sample = 32; non-finite samples are rejected.
pub fn decode_wav_pcm_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    let parts = parse_wav(bytes)?;
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let (bits_per_sample, samples) = match parts.format.kind {
        WavSampleKind::Pcm => (
            parts.format.bits_per_sample as u8,
            decode_pcm_samples(data, parts.format.bits_per_sample)?,
        ),
        WavSampleKind::Float => {
            let floats = decode_float_samples(data, parts.format.bits_per_sample)?;
            let samples = floats.into_iter().map(float_to_pcm32).collect();
            (32u8, samples)
        }
    };
    Ok(FlacAudio {
        sample_rate: parts.format.sample_rate,
        channels: parts.format.channels,
        bits_per_sample,
        samples_interleaved_i32: samples,
    })
}

/// Decode a WAV/RF64 IEEE-float stream preserving finite f32/f64 samples.
///
/// Integer PCM streams return a typed unsupported error; use
/// decode_wav_pcm_extended for PCM or converted float values.
pub fn decode_wav_float(bytes: &[u8]) -> Result<FloatAudio, CodecError> {
    let parts = parse_wav(bytes)?;
    if parts.format.kind != WavSampleKind::Float {
        return Err(CodecError::Unsupported(
            "WAV format is not IEEE float".to_string(),
        ));
    }
    let data = &bytes[parts.data_start..parts.data_start + parts.data_len];
    let samples = decode_float_samples(data, parts.format.bits_per_sample)?;
    Ok(FloatAudio {
        sample_rate: parts.format.sample_rate,
        channels: parts.format.channels,
        bits_per_sample: parts.format.bits_per_sample as u8,
        samples_interleaved_f64: samples,
    })
}

/// Encode 8/16/24/32-bit PCM extended audio as a canonical RIFF/WAVE stream.
///
/// The layout mirrors the canonical PCM16 writer for 16-bit input and
/// preserves 8-bit unsigned and 24/32-bit signed little-endian WAV conventions.
pub fn encode_wav_pcm_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    if !matches!(audio.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "WAV bit depth {} is not 8, 16, 24, or 32",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > 8 {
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
    if audio.samples_interleaved_i32.len() > MAX_WAV_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "WAV sample count exceeds the {MAX_WAV_SAMPLES}-sample limit"
        )));
    }
    let (min_sample, max_sample) = match audio.bits_per_sample {
        8 => (-128i32, 127i32),
        16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
        24 => (-8_388_608i32, 8_388_607i32),
        32 => (i32::MIN, i32::MAX),
        _ => unreachable!("bit depth was validated above"),
    };
    for &sample in &audio.samples_interleaved_i32 {
        if sample < min_sample || sample > max_sample {
            return Err(CodecError::Encode(format!(
                "WAV sample {sample} does not fit in {} bits",
                audio.bits_per_sample
            )));
        }
    }
    let bytes_per_sample = u32::from(audio.bits_per_sample / 8);
    let block_align = u32::from(audio.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Encode("WAV block size overflows".to_string()))?;
    let data_bytes = u64::try_from(audio.samples_interleaved_i32.len())
        .ok()
        .and_then(|len| len.checked_mul(u64::from(bytes_per_sample)))
        .and_then(|bytes| u32::try_from(bytes).ok())
        .ok_or_else(|| CodecError::Encode("WAV data exceeds 4 GiB".to_string()))?;
    let total_size = 44usize
        .checked_add(data_bytes as usize)
        .ok_or_else(|| CodecError::Encode("WAV output size overflows".to_string()))?;
    if total_size > MAX_WAV_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WAV output exceeds the {MAX_WAV_OUTPUT_BYTES}-byte limit"
        )));
    }
    let byte_rate = audio
        .sample_rate
        .checked_mul(block_align)
        .ok_or_else(|| CodecError::Encode("byte rate overflows".to_string()))?;
    let riff_size = 36u32
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Encode("RIFF size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_size);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&audio.channels.to_le_bytes());
    bytes.extend_from_slice(&audio.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&(block_align as u16).to_le_bytes());
    bytes.extend_from_slice(&u16::from(audio.bits_per_sample).to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in &audio.samples_interleaved_i32 {
        match audio.bits_per_sample {
            8 => bytes.push((sample + 128) as u8),
            16 => bytes.extend_from_slice(&(sample as i16).to_le_bytes()),
            24 => {
                let raw = sample.to_le_bytes();
                bytes.extend_from_slice(&raw[0..3]);
            }
            32 => bytes.extend_from_slice(&sample.to_le_bytes()),
            _ => unreachable!("bit depth was validated above"),
        }
    }
    Ok(bytes)
}

/// Encode floating-point audio as a canonical RIFF/WAVE IEEE-float stream.
///
/// Format tag 3 with a 16-byte fmt chunk and 32-bit or 64-bit little-endian
/// samples. Samples must be finite; f64 values encoded as f32 must remain
/// finite after conversion.
pub fn encode_wav_float(audio: &FloatAudio) -> Result<Vec<u8>, CodecError> {
    if !matches!(audio.bits_per_sample, 32 | 64) {
        return Err(CodecError::Unsupported(format!(
            "WAV IEEE float bit depth {} is not 32 or 64",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > 8 {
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
    if audio.samples_interleaved_f64.len() > MAX_WAV_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "WAV sample count exceeds the {MAX_WAV_SAMPLES}-sample limit"
        )));
    }
    for &sample in &audio.samples_interleaved_f64 {
        if !sample.is_finite() {
            return Err(CodecError::Encode(
                "WAV float sample is not finite".to_string(),
            ));
        }
        if audio.bits_per_sample == 32 && !(sample as f32).is_finite() {
            return Err(CodecError::Encode(
                "WAV float sample is not finite as f32".to_string(),
            ));
        }
    }
    let bytes_per_sample = u32::from(audio.bits_per_sample / 8);
    let block_align = u32::from(audio.channels)
        .checked_mul(bytes_per_sample)
        .and_then(|value| u16::try_from(value).ok())
        .ok_or_else(|| CodecError::Encode("WAV block size overflows".to_string()))?;
    let data_bytes = u64::try_from(audio.samples_interleaved_f64.len())
        .ok()
        .and_then(|len| len.checked_mul(u64::from(bytes_per_sample)))
        .and_then(|bytes| u32::try_from(bytes).ok())
        .ok_or_else(|| CodecError::Encode("WAV data exceeds 4 GiB".to_string()))?;
    let total_size = 44usize
        .checked_add(data_bytes as usize)
        .ok_or_else(|| CodecError::Encode("WAV output size overflows".to_string()))?;
    if total_size > MAX_WAV_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "WAV output exceeds the {MAX_WAV_OUTPUT_BYTES}-byte limit"
        )));
    }
    let byte_rate = audio
        .sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| CodecError::Encode("byte rate overflows".to_string()))?;
    let riff_size = 36u32
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Encode("RIFF size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_size);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&WAVE_FORMAT_IEEE_FLOAT.to_le_bytes());
    bytes.extend_from_slice(&audio.channels.to_le_bytes());
    bytes.extend_from_slice(&audio.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&u16::from(audio.bits_per_sample).to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());
    if audio.bits_per_sample == 32 {
        for &sample in &audio.samples_interleaved_f64 {
            let value = sample as f32;
            if !value.is_finite() {
                return Err(CodecError::Encode(
                    "WAV float sample is not finite as f32".to_string(),
                ));
            }
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    } else {
        for &sample in &audio.samples_interleaved_f64 {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
    }
    Ok(bytes)
}

fn pcm_to_float_audio(audio: &FlacAudio, float_bits: u8) -> Result<FloatAudio, CodecError> {
    if !matches!(audio.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "WAV bit depth {} is not 8, 16, 24, or 32",
            audio.bits_per_sample
        )));
    }
    if audio.channels == 0 || audio.channels > 8 {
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
    if audio.samples_interleaved_i32.len() > MAX_WAV_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "WAV sample count exceeds the {MAX_WAV_SAMPLES}-sample limit"
        )));
    }
    let (min_sample, max_sample) = match audio.bits_per_sample {
        8 => (-128i32, 127i32),
        16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
        24 => (-8_388_608i32, 8_388_607i32),
        32 => (i32::MIN, i32::MAX),
        _ => {
            return Err(CodecError::Unsupported(format!(
                "WAV bit depth {} is not 8, 16, 24, or 32",
                audio.bits_per_sample
            )));
        }
    };
    for &sample in &audio.samples_interleaved_i32 {
        if sample < min_sample || sample > max_sample {
            return Err(CodecError::Encode(format!(
                "WAV sample {sample} does not fit in {} bits",
                audio.bits_per_sample
            )));
        }
    }
    let scale = pcm_to_f64_scale(audio.bits_per_sample).ok_or_else(|| {
        CodecError::Unsupported(format!(
            "WAV bit depth {} is not 8, 16, 24, or 32",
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

/// Encode PCM audio as canonical IEEE-float32 RIFF/WAVE using sample / 2^(bits-1).
pub fn encode_wav_float32(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_wav_float(&pcm_to_float_audio(audio, 32)?)
}

/// Encode PCM audio as canonical IEEE-float64 RIFF/WAVE using sample / 2^(bits-1).
pub fn encode_wav_float64(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_wav_float(&pcm_to_float_audio(audio, 64)?)
}

/// Probe a RIFF/WAVE or RF64 PCM/float stream without allocating samples.
pub(crate) fn probe_wav(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    let parts = parse_wav(bytes)?;
    let bytes_per_sample = usize::from(parts.format.bits_per_sample / 8);
    let block_align = usize::from(parts.format.channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("WAV block alignment overflows".to_string()))?;
    let sample_frames = (parts.data_len / block_align) as u64;
    let duration_ms = u64::try_from(
        u128::from(sample_frames)
            .checked_mul(1_000)
            .unwrap_or(u128::MAX)
            / u128::from(parts.format.sample_rate),
    )
    .ok();
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Wav);
    info.has_audio = true;
    info.audio_codec = Some(
        match parts.format.kind {
            WavSampleKind::Pcm => "pcm",
            WavSampleKind::Float => "float",
        }
        .to_string(),
    );
    info.audio_sample_rate = Some(parts.format.sample_rate);
    info.audio_channels = Some(parts.format.channels);
    info.audio_sample_frames = Some(sample_frames);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
