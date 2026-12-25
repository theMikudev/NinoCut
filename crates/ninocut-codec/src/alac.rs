//! Pure-Rust ALAC (Apple Lossless Audio Codec) frame and magic-cookie codec.
//!
//! The bounded ALAC profile covers mono/stereo 16-bit and 24-bit PCM at
//! 8000..=192000 Hz using the canonical 24-byte `ALACSpecificConfig` (raw or
//! wrapped in the 36-byte `alac` FullBox atom used by M4A/MP4). Decoding
//! accepts verbatim and compressed frames (first-order/fixed predictor,
//! adaptive LPC coefficients, Rice/escape residuals with zero-run blocks,
//! stereo decorrelation, and 16/24-bit extra-bit handling). Encoding emits a
//! deterministic valid stream that chooses per frame between compressed
//! first-order Rice coding and verbatim samples.

use crate::{AudioBuffer, CodecError};

/// Maximum accepted encoded ALAC byte count (256 MiB).
pub const MAX_ALAC_CODED_BYTES: usize = 256 * 1024 * 1024;
/// Maximum accepted interleaved PCM sample count (32 million).
pub const MAX_ALAC_PCM_SAMPLES: usize = 32_000_000;
/// Maximum accepted ALAC frame length in samples per channel.
pub const MAX_ALAC_FRAME_LENGTH: u32 = 65_536;
/// Minimum accepted ALAC sample rate in Hz.
pub const MIN_ALAC_SAMPLE_RATE: u32 = 8_000;
/// Maximum accepted ALAC sample rate in Hz.
pub const MAX_ALAC_SAMPLE_RATE: u32 = 192_000;
/// Default ALAC frame length emitted by the encoder.
pub const DEFAULT_ALAC_FRAME_LENGTH: u32 = 4096;
const MAX_ALAC_WRAPPER_SAMPLE_RATE: u32 = 96_000;
const ALAC_WRAPPER_BITS_PER_SAMPLE: u32 = 16;
const ALAC_DEFAULT_PB: u8 = 40;
const ALAC_DEFAULT_MB: u8 = 10;
const ALAC_DEFAULT_KB: u8 = 14;
const ALAC_DEFAULT_MAX_RUN: u16 = 255;
const ALAC_MIN_MAGIC_COOKIE_BYTES: usize = 24;
const ALAC_ATOM_BYTES: usize = 36;
const ALAC_TYPE_END: u32 = 7;
const ALAC_TYPE_SCE: u32 = 0;
const ALAC_TYPE_CPE: u32 = 1;

/// Extended ALAC audio: 16-bit or 24-bit PCM, mono or stereo, interleaved i32 samples.
///
/// Samples are low-aligned signed values in the range of `bits_per_sample`
/// (for example -8388608..=8388607 for 24-bit audio).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlacAudio {
    /// Sample rate in Hz (8000 through 192000).
    pub sample_rate: u32,
    /// Channel count (1 for mono or 2 for stereo).
    pub channels: u16,
    /// Bit depth per sample: 16 or 24.
    pub bits_per_sample: u8,
    /// Interleaved signed samples in the range of `bits_per_sample`.
    pub samples_interleaved_i32: Vec<i32>,
}

/// Decoded ALAC magic cookie (`ALACSpecificConfig`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlacConfig {
    /// Maximum samples per channel in one ALAC frame.
    pub frame_length: u32,
    /// ALAC compatible version (must be 0).
    pub compatible_version: u8,
    /// Source bit depth (16 or 24).
    pub bit_depth: u8,
    /// Rice history multiplier parameter `pb`.
    pub pb: u8,
    /// Initial Rice history parameter `mb`.
    pub mb: u8,
    /// Rice history limit / k modifier `kb`.
    pub kb: u8,
    /// Channel count (1 or 2).
    pub channels: u8,
    /// Maximum zero-run length field, or 0 when absent; nonzero values must
    /// not exceed `frame_length`.
    pub max_run: u16,
    /// Maximum coded frame size in bytes, or 0 when unknown.
    pub max_frame_bytes: u32,
    /// Average bit rate field, or 0 when unknown.
    pub avg_bit_rate: u32,
    /// Sample rate in Hz (8000 through 192000).
    pub sample_rate: u32,
}

impl AlacConfig {
    /// Build a canonical encoder configuration for mono/stereo 16/24-bit audio.
    pub fn new(sample_rate: u32, channels: u16, bit_depth: u8) -> Result<Self, CodecError> {
        if channels != 1 && channels != 2 {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports mono or stereo, got {channels} channels"
            )));
        }
        if !matches!(bit_depth, 16 | 24) {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports 16-bit or 24-bit samples, got {bit_depth}"
            )));
        }
        if !(MIN_ALAC_SAMPLE_RATE..=MAX_ALAC_SAMPLE_RATE).contains(&sample_rate) {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports sample rates {MIN_ALAC_SAMPLE_RATE}..={MAX_ALAC_SAMPLE_RATE} Hz, got {sample_rate} Hz"
            )));
        }
        let channels_u32 = u32::from(channels);
        let bit_depth_u32 = u32::from(bit_depth);
        let max_frame_bytes = theoretical_max_frame_bytes(
            DEFAULT_ALAC_FRAME_LENGTH,
            channels_u32,
            bit_depth_u32,
        )?;
        let avg_bit_rate = sample_rate
            .checked_mul(channels_u32)
            .and_then(|value| value.checked_mul(bit_depth_u32))
            .ok_or_else(|| {
                CodecError::Unsupported("ALAC average bit rate overflows 32 bits".to_string())
            })?;
        let config = Self {
            frame_length: DEFAULT_ALAC_FRAME_LENGTH,
            compatible_version: 0,
            bit_depth,
            pb: ALAC_DEFAULT_PB,
            mb: ALAC_DEFAULT_MB,
            kb: ALAC_DEFAULT_KB,
            channels: channels as u8,
            max_run: ALAC_DEFAULT_MAX_RUN,
            max_frame_bytes,
            avg_bit_rate,
            sample_rate,
        };
        config.validate()?;
        Ok(config)
    }

    /// Parse and validate a 24-byte raw `ALACSpecificConfig` or a canonical
    /// 36-byte `alac` FullBox atom (size=36, type='alac', version/flags=0).
    pub fn parse(bytes: &[u8]) -> Result<Self, CodecError> {
        let config = match bytes.len() {
            ALAC_MIN_MAGIC_COOKIE_BYTES => bytes,
            ALAC_ATOM_BYTES => {
                let declared = u32::from_be_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3],
                ]) as usize;
                if declared != ALAC_ATOM_BYTES {
                    return Err(CodecError::Decode(format!(
                        "ALAC magic cookie atom size must be {ALAC_ATOM_BYTES}, got {declared}"
                    )));
                }
                if &bytes[4..8] != b"alac" {
                    return Err(CodecError::Decode(
                        "ALAC magic cookie atom type is not 'alac'".to_string(),
                    ));
                }
                if bytes[8] != 0 {
                    return Err(CodecError::Unsupported(format!(
                        "ALAC magic cookie atom version {} is not supported",
                        bytes[8]
                    )));
                }
                let flags = (u32::from(bytes[9]) << 16)
                    | (u32::from(bytes[10]) << 8)
                    | u32::from(bytes[11]);
                if flags != 0 {
                    return Err(CodecError::Decode(
                        "ALAC magic cookie atom flags must be zero".to_string(),
                    ));
                }
                &bytes[12..36]
            }
            other => {
                return Err(CodecError::Decode(format!(
                    "ALAC magic cookie must be {ALAC_MIN_MAGIC_COOKIE_BYTES} raw config bytes or a {ALAC_ATOM_BYTES}-byte alac atom, got {other} bytes"
                )));
            }
        };
        let config = Self {
            frame_length: u32::from_be_bytes([
                config[0], config[1], config[2], config[3],
            ]),
            compatible_version: config[4],
            bit_depth: config[5],
            pb: config[6],
            mb: config[7],
            kb: config[8],
            channels: config[9],
            max_run: u16::from_be_bytes([config[10], config[11]]),
            max_frame_bytes: u32::from_be_bytes([
                config[12], config[13], config[14], config[15],
            ]),
            avg_bit_rate: u32::from_be_bytes([
                config[16], config[17], config[18], config[19],
            ]),
            sample_rate: u32::from_be_bytes([
                config[20], config[21], config[22], config[23],
            ]),
        };
        config.validate()?;
        Ok(config)
    }

    /// Validate every structural and profile bound of this configuration.
    pub fn validate(&self) -> Result<(), CodecError> {
        if self.frame_length == 0 {
            return Err(CodecError::Decode(
                "ALAC frame length must be positive".to_string(),
            ));
        }
        if self.frame_length > MAX_ALAC_FRAME_LENGTH {
            return Err(CodecError::Unsupported(format!(
                "ALAC frame length {} exceeds the {MAX_ALAC_FRAME_LENGTH}-sample frame limit",
                self.frame_length
            )));
        }
        if self.compatible_version != 0 {
            return Err(CodecError::Unsupported(format!(
                "ALAC compatible version {} is not supported",
                self.compatible_version
            )));
        }
        if !matches!(self.bit_depth, 16 | 24) {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports 16-bit or 24-bit samples, got {}",
                self.bit_depth
            )));
        }
        if self.channels == 0 {
            return Err(CodecError::Decode(
                "ALAC channel count must be positive".to_string(),
            ));
        }
        if self.channels > 2 {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports mono or stereo, got {} channels",
                self.channels
            )));
        }
        if self.sample_rate == 0 {
            return Err(CodecError::Decode(
                "ALAC sample rate must be positive".to_string(),
            ));
        }
        if !(MIN_ALAC_SAMPLE_RATE..=MAX_ALAC_SAMPLE_RATE).contains(&self.sample_rate) {
            return Err(CodecError::Unsupported(format!(
                "ALAC supports sample rates {MIN_ALAC_SAMPLE_RATE}..={MAX_ALAC_SAMPLE_RATE} Hz, got {} Hz",
                self.sample_rate
            )));
        }
        let max_frame_bytes = self.max_frame_bytes as usize;
        if max_frame_bytes > MAX_ALAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "ALAC maxFrameBytes {} exceeds the {MAX_ALAC_CODED_BYTES}-byte limit",
                self.max_frame_bytes
            )));
        }
        if self.max_frame_bytes != 0 && self.max_frame_bytes < 4 {
            return Err(CodecError::Decode(format!(
                "ALAC maxFrameBytes {} is too small for an ALAC frame",
                self.max_frame_bytes
            )));
        }
        if self.max_run != 0 && u32::from(self.max_run) > self.frame_length {
            return Err(CodecError::Decode(format!(
                "ALAC maxRun {} exceeds the frame length {}",
                self.max_run, self.frame_length
            )));
        }
        if self.kb > 24 {
            return Err(CodecError::Unsupported(format!(
                "ALAC Rice parameter limit kb {} exceeds 24",
                self.kb
            )));
        }
        let uncompressed_bit_rate = u64::from(self.sample_rate)
            .checked_mul(u64::from(self.channels))
            .and_then(|value| value.checked_mul(u64::from(self.bit_depth)))
            .ok_or_else(|| {
                CodecError::Unsupported("ALAC PCM bit rate overflows".to_string())
            })?;
        let max_average_bit_rate = uncompressed_bit_rate.saturating_mul(2);
        if self.avg_bit_rate != 0 && u64::from(self.avg_bit_rate) > max_average_bit_rate {
            return Err(CodecError::Decode(format!(
                "ALAC average bit rate {} exceeds the {max_average_bit_rate} bit/s bound",
                self.avg_bit_rate
            )));
        }
        Ok(())
    }

    /// Serialize the raw 24-byte `ALACSpecificConfig`.
    pub fn config_bytes(&self) -> Result<[u8; 24], CodecError> {
        self.validate()?;
        let mut out = [0u8; 24];
        out[0..4].copy_from_slice(&self.frame_length.to_be_bytes());
        out[4] = self.compatible_version;
        out[5] = self.bit_depth;
        out[6] = self.pb;
        out[7] = self.mb;
        out[8] = self.kb;
        out[9] = self.channels;
        out[10..12].copy_from_slice(&self.max_run.to_be_bytes());
        out[12..16].copy_from_slice(&self.max_frame_bytes.to_be_bytes());
        out[16..20].copy_from_slice(&self.avg_bit_rate.to_be_bytes());
        out[20..24].copy_from_slice(&self.sample_rate.to_be_bytes());
        Ok(out)
    }

    /// Serialize the canonical 36-byte `alac` FullBox atom.
    pub fn to_atom(&self) -> Result<Vec<u8>, CodecError> {
        let config = self.config_bytes()?;
        let mut out = Vec::with_capacity(ALAC_ATOM_BYTES);
        out.extend_from_slice(&(ALAC_ATOM_BYTES as u32).to_be_bytes());
        out.extend_from_slice(b"alac");
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&config);
        Ok(out)
    }
}

fn theoretical_max_frame_bytes(
    frame_length: u32,
    channels: u32,
    bit_depth: u32,
) -> Result<u32, CodecError> {
    let sample_bits = bit_depth
        .checked_mul(channels)
        .and_then(|value| value.checked_mul(frame_length))
        .and_then(|value| value.checked_add(23 + 3))
        .ok_or_else(|| CodecError::Unsupported("ALAC maximum frame size overflows".to_string()))?;
    let bytes = u64::from(sample_bits).div_ceil(8);
    u32::try_from(bytes)
        .map_err(|_| CodecError::Unsupported("ALAC maximum frame size exceeds 32 bits".to_string()))
}

pub(crate) fn validate_wrapper_format(
    sample_rate: u32,
    channels: u16,
) -> Result<(), CodecError> {
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "ALAC encoding/decoding wrapper supports mono or stereo, got {channels} channels"
        )));
    }
    if !(MIN_ALAC_SAMPLE_RATE..=MAX_ALAC_WRAPPER_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "ALAC wrapper supports sample rates {MIN_ALAC_SAMPLE_RATE}..={MAX_ALAC_WRAPPER_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

fn validate_extended_format_encode(
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u8,
) -> Result<(), CodecError> {
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "ALAC encoding supports mono or stereo, got {channels} channels"
        )));
    }
    if !matches!(bits_per_sample, 16 | 24) {
        return Err(CodecError::Unsupported(format!(
            "ALAC encoding supports 16-bit or 24-bit samples, got {bits_per_sample}"
        )));
    }
    if !(MIN_ALAC_SAMPLE_RATE..=MAX_ALAC_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "ALAC encoding supports sample rates {MIN_ALAC_SAMPLE_RATE}..={MAX_ALAC_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

fn sample_range(bits_per_sample: u8) -> (i64, i64) {
    let extent = 1i64 << (bits_per_sample - 1);
    (-extent, extent - 1)
}

pub(crate) fn wrapper_audio_from_extended(extended: AlacAudio) -> Result<AudioBuffer, CodecError> {
    validate_wrapper_format(extended.sample_rate, extended.channels)?;
    if extended.bits_per_sample != ALAC_WRAPPER_BITS_PER_SAMPLE as u8 {
        return Err(CodecError::Unsupported(format!(
            "ALAC bit depth {} is not 16",
            extended.bits_per_sample
        )));
    }
    let mut samples: Vec<i16> = Vec::with_capacity(extended.samples_interleaved_i32.len());
    for value in extended.samples_interleaved_i32 {
        let sample = i16::try_from(value).map_err(|_| {
            CodecError::Decode(format!("ALAC sample {value} does not fit in 16 bits"))
        })?;
        samples.push(sample);
    }
    AudioBuffer::new(extended.sample_rate, extended.channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Result<Self, CodecError> {
        let total_bits = data
            .len()
            .checked_mul(8)
            .ok_or_else(|| CodecError::Unsupported("ALAC frame size overflows".to_string()))?;
        Ok(Self {
            data,
            bit_pos: 0,
            total_bits,
        })
    }

    fn remaining_bits(&self) -> usize {
        self.total_bits - self.bit_pos
    }

    fn read_bit(&mut self) -> Result<u32, CodecError> {
        if self.bit_pos >= self.total_bits {
            return Err(CodecError::Decode("truncated ALAC frame".to_string()));
        }
        let byte = self.data[self.bit_pos / 8];
        let bit = (byte >> (7 - (self.bit_pos % 8))) & 1;
        self.bit_pos += 1;
        Ok(u32::from(bit))
    }

    fn read_bits(&mut self, bits: u32) -> Result<u32, CodecError> {
        if bits > 32 {
            return Err(CodecError::Decode(format!(
                "invalid ALAC bit width {bits}"
            )));
        }
        let count = bits as usize;
        if self.remaining_bits() < count {
            return Err(CodecError::Decode("truncated ALAC frame".to_string()));
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.read_bit()?;
        }
        Ok(value)
    }

    fn peek_bits(&self, bits: u32) -> Result<u32, CodecError> {
        let mut copy = Self {
            data: self.data,
            bit_pos: self.bit_pos,
            total_bits: self.total_bits,
        };
        copy.read_bits(bits)
    }

    fn skip_bits(&mut self, bits: u32) -> Result<(), CodecError> {
        let count = bits as usize;
        if self.remaining_bits() < count {
            return Err(CodecError::Decode("truncated ALAC frame".to_string()));
        }
        self.bit_pos += count;
        Ok(())
    }
}

struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    used: u32,
}

impl BitWriter {
    fn with_capacity(bytes: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(bytes),
            current: 0,
            used: 0,
        }
    }

    fn write_bits(&mut self, value: u32, bits: u32) {
        for shift in (0..bits.min(32)).rev() {
            let bit = ((value >> shift) & 1) as u8;
            self.current = (self.current << 1) | bit;
            self.used += 1;
            if self.used == 8 {
                self.bytes.push(self.current);
                self.current = 0;
                self.used = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.current <<= 8 - self.used;
            self.bytes.push(self.current);
        }
        self.bytes
    }
}

fn av_log2(value: u32) -> u32 {
    if value == 0 {
        0
    } else {
        31 - value.leading_zeros()
    }
}

fn sign_extend_u32(value: u32, bits: u32) -> u32 {
    if bits >= 32 {
        value
    } else {
        let shift = 32 - bits;
        (((value << shift) as i32) >> shift) as u32
    }
}

fn sign_extend_i32(value: i32, bits: u32) -> i32 {
    sign_extend_u32(value as u32, bits) as i32
}

fn sign_only(value: i32) -> i32 {
    i32::from(value > 0) - i32::from(value < 0)
}

fn decode_scalar(reader: &mut BitReader<'_>, k: u32, bps: u32) -> Result<u32, CodecError> {
    let mut unary = 0u32;
    for _ in 0..9 {
        if reader.read_bit()? != 0 {
            unary += 1;
        } else {
            break;
        }
    }
    if unary == 9 {
        return reader.read_bits(bps);
    }
    if k != 1 {
        if k == 0 || k > 24 {
            return Err(CodecError::Decode(format!(
                "invalid ALAC Rice parameter {k}"
            )));
        }
        let extrabits = reader.peek_bits(k)?;
        let mut value = unary.wrapping_mul((1u32 << k) - 1);
        if extrabits > 1 {
            value = value.wrapping_add(extrabits - 1);
            reader.skip_bits(k)?;
        } else {
            reader.skip_bits(k - 1)?;
        }
        Ok(value)
    } else {
        Ok(unary)
    }
}

fn rice_decompress(
    reader: &mut BitReader<'_>,
    output: &mut [u32],
    samples: usize,
    bps: u32,
    initial_history: u32,
    kb: u32,
    history_mult: u32,
) -> Result<(), CodecError> {
    let mut history = initial_history;
    let mut sign_modifier = 0u32;
    let mut i = 0usize;
    while i < samples {
        if reader.remaining_bits() == 0 {
            return Err(CodecError::Decode(
                "truncated ALAC Rice residuals".to_string(),
            ));
        }
        let k = av_log2((history >> 9) + 3).min(kb);
        let mut x = decode_scalar(reader, k, bps)?;
        x = x.wrapping_add(sign_modifier);
        sign_modifier = 0;
        output[i] = (x >> 1) ^ 0u32.wrapping_sub(x & 1);
        if x > 0xffff {
            history = 0xffff;
        } else {
            let added = x.wrapping_mul(history_mult);
            let decayed = history.wrapping_mul(history_mult) >> 9;
            history = history.wrapping_add(added).wrapping_sub(decayed);
        }
        i += 1;
        if history < 128 && i < samples {
            let kz = (7 - av_log2(history) + ((history + 16) >> 6)).min(kb);
            let block_size = decode_scalar(reader, kz, 16)?;
            if block_size > 0 {
                let block = block_size as usize;
                if block > samples - i {
                    return Err(CodecError::Decode(format!(
                        "invalid ALAC zero block size {block_size} for {} remaining sample(s)",
                        samples - i
                    )));
                }
                for slot in &mut output[i..i + block] {
                    *slot = 0;
                }
                i += block;
            }
            sign_modifier = u32::from(block_size <= 0xffff);
            history = 0;
        }
    }
    Ok(())
}

fn lpc_predict(
    error: &[u32],
    samples: usize,
    bps: u32,
    coefficients: &[i32],
    order: usize,
    quant: u32,
) -> Result<Vec<u32>, CodecError> {
    if samples == 0 || error.len() < samples {
        return Err(CodecError::Decode(
            "invalid ALAC LPC buffer size".to_string(),
        ));
    }
    let mut out = vec![0u32; samples];
    out[0] = error[0];
    if samples <= 1 {
        return Ok(out);
    }
    if order == 0 {
        out[1..].copy_from_slice(&error[1..samples]);
        return Ok(out);
    }
    if order == 31 {
        for i in 1..samples {
            out[i] = sign_extend_u32(out[i - 1].wrapping_add(error[i]), bps);
        }
        return Ok(out);
    }
    if order > 30 || coefficients.len() < order {
        return Err(CodecError::Decode(format!(
            "invalid ALAC LPC order {order} or coefficient count {}",
            coefficients.len()
        )));
    }
    if quant == 0 || quant > 15 {
        return Err(CodecError::Decode(format!(
            "invalid ALAC LPC quantization {quant}"
        )));
    }
    let mut coeffs = coefficients[..order].to_vec();
    let warmup = order.min(samples - 1);
    for i in 1..=warmup {
        out[i] = sign_extend_u32(out[i - 1].wrapping_add(error[i]), bps);
    }
    for i in (order + 1)..samples {
        let d = out[i - order - 1] as i32;
        let mut val = 0i32;
        for j in 0..order {
            let predicted = out[i - order + j] as i32;
            val = val.wrapping_add(predicted.wrapping_sub(d).wrapping_mul(coeffs[j]));
        }
        let rounded = i64::from(val) + (1i64 << (quant - 1));
        val = (rounded >> quant) as i32;
        val = val.wrapping_add(d).wrapping_add(error[i] as i32);
        out[i] = sign_extend_u32(val as u32, bps);
        let mut error_val = error[i];
        let error_sign = sign_only(error_val as i32);
        if error_sign != 0 {
            for j in 0..order {
                if (error_val as i32).wrapping_mul(error_sign) <= 0 {
                    break;
                }
                let predicted = out[i - order + j] as i32;
                let difference = d.wrapping_sub(predicted);
                let sign = sign_only(difference).wrapping_mul(error_sign);
                coeffs[j] = coeffs[j].wrapping_sub(sign) as i16 as i32;
                let scaled = difference.wrapping_mul(sign);
                let shifted = scaled >> quant;
                error_val = error_val
                    .wrapping_sub((shifted as u32).wrapping_mul(j as u32 + 1));
            }
        }
    }
    Ok(out)
}

fn decode_alac_frame_inner(
    config: &AlacConfig,
    frame: &[u8],
) -> Result<(Vec<Vec<i32>>, usize), CodecError> {
    if frame.len() > MAX_ALAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "ALAC frame exceeds the {MAX_ALAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut reader = BitReader::new(frame)?;
    let expected_channels = usize::from(config.channels);
    let bit_depth = u32::from(config.bit_depth);
    let mut channel_outputs: Vec<Vec<i32>> = Vec::with_capacity(expected_channels);
    let mut frame_samples: Option<usize> = None;
    let mut got_end = false;

    while reader.remaining_bits() >= 3 {
        let tag = reader.read_bits(3)?;
        if tag == ALAC_TYPE_END {
            got_end = true;
            break;
        }
        let element_channels = match tag {
            ALAC_TYPE_SCE => 1usize,
            ALAC_TYPE_CPE => 2usize,
            other => {
                return Err(CodecError::Unsupported(format!(
                    "ALAC element tag {other} is not supported"
                )));
            }
        };
        let instance = reader.read_bits(4)?;
        if instance != 0 {
            return Err(CodecError::Decode(format!(
                "unsupported ALAC element instance {instance}"
            )));
        }
        let reserved = reader.read_bits(12)?;
        if reserved != 0 {
            return Err(CodecError::Decode(
                "ALAC element reserved bits must be zero".to_string(),
            ));
        }
        let has_size = reader.read_bits(1)? != 0;
        let extra_bits = reader.read_bits(2)? << 3;
        let verbatim = reader.read_bits(1)? != 0;
        let samples = if has_size {
            reader.read_bits(32)?
        } else {
            config.frame_length
        };
        if samples == 0 || samples > config.frame_length {
            return Err(CodecError::Decode(format!(
                "invalid ALAC frame sample count {samples} for frame length {}",
                config.frame_length
            )));
        }
        let samples_usize = samples as usize;
        if channel_outputs.len() + element_channels > expected_channels {
            return Err(CodecError::Decode(format!(
                "ALAC frame has more channels than the configured {expected_channels}"
            )));
        }
        match frame_samples {
            Some(previous) if previous != samples_usize => {
                return Err(CodecError::Decode(format!(
                    "ALAC element sample count {samples_usize} disagrees with {previous}"
                )));
            }
            Some(_) => {}
            None => frame_samples = Some(samples_usize),
        }

        let element_outputs: Vec<Vec<i32>>;
        if verbatim {
            if extra_bits != 0 {
                return Err(CodecError::Decode(
                    "ALAC verbatim element must not declare extra bits".to_string(),
                ));
            }
            let needed = (samples as u64)
                .checked_mul(element_channels as u64)
                .and_then(|value| value.checked_mul(u64::from(bit_depth)))
                .ok_or_else(|| {
                    CodecError::Decode("ALAC verbatim sample bit count overflows".to_string())
                })?;
            if needed > reader.remaining_bits() as u64 {
                return Err(CodecError::Decode(
                    "truncated ALAC verbatim element".to_string(),
                ));
            }
            let mut outputs = vec![vec![0i32; samples_usize]; element_channels];
            for i in 0..samples_usize {
                for output in outputs.iter_mut() {
                    let raw = reader.read_bits(bit_depth)?;
                    output[i] = sign_extend_u32(raw, bit_depth) as i32;
                }
            }
            element_outputs = outputs;
        } else {
            if config.kb == 0 {
                return Err(CodecError::Unsupported(
                    "ALAC compressed frames with rice limit kb=0 are not supported".to_string(),
                ));
            }
            let decorr_shift = reader.read_bits(8)?;
            let decorr_weight = reader.read_bits(8)?;
            if element_channels == 2 && decorr_weight != 0 && decorr_shift > 31 {
                return Err(CodecError::Decode(format!(
                    "invalid ALAC stereo decorrelation shift {decorr_shift}"
                )));
            }
            let bps = bit_depth
                .checked_sub(extra_bits)
                .and_then(|value| value.checked_add(element_channels as u32 - 1))
                .filter(|value| (1..=32).contains(value))
                .ok_or_else(|| {
                    CodecError::Decode(format!(
                        "invalid ALAC sample bit width for bit depth {bit_depth} and extra bits {extra_bits}"
                    ))
                })?;

            struct ChannelParameters {
                prediction_type: u32,
                quant: u32,
                rice_multiplier: u32,
                order: usize,
                coefficients: Vec<i32>,
            }
            let mut parameters = Vec::with_capacity(element_channels);
            for _ in 0..element_channels {
                let prediction_type = reader.read_bits(4)?;
                let quant = reader.read_bits(4)?;
                if quant == 0 {
                    return Err(CodecError::Decode(
                        "ALAC LPC quantization must be nonzero".to_string(),
                    ));
                }
                let rice_multiplier = reader.read_bits(3)?;
                let order = reader.read_bits(5)? as usize;
                if order as u32 >= config.frame_length {
                    return Err(CodecError::Decode(format!(
                        "ALAC LPC order {order} must be less than frame length {}",
                        config.frame_length
                    )));
                }
                let mut coefficients = vec![0i32; order];
                for index in (0..order).rev() {
                    let raw = reader.read_bits(16)?;
                    coefficients[index] = sign_extend_u32(raw, 16) as i32;
                }
                parameters.push(ChannelParameters {
                    prediction_type,
                    quant,
                    rice_multiplier,
                    order,
                    coefficients,
                });
            }

            let mut extra = vec![vec![0u32; samples_usize]; element_channels];
            if extra_bits > 0 {
                let needed = (samples as u64)
                    .checked_mul(element_channels as u64)
                    .and_then(|value| value.checked_mul(u64::from(extra_bits)))
                    .ok_or_else(|| {
                        CodecError::Decode("ALAC extra-bit count overflows".to_string())
                    })?;
                if needed > reader.remaining_bits() as u64 {
                    return Err(CodecError::Decode(
                        "truncated ALAC extra bits".to_string(),
                    ));
                }
                for i in 0..samples_usize {
                    for ch in 0..element_channels {
                        extra[ch][i] = reader.read_bits(extra_bits)?;
                    }
                }
            }

            let mut outputs: Vec<Vec<u32>> = Vec::with_capacity(element_channels);
            for (ch, parameter) in parameters.iter().enumerate() {
                let history_multiplier = parameter
                    .rice_multiplier
                    .wrapping_mul(u32::from(config.pb))
                    / 4;
                let mut residuals = vec![0u32; samples_usize];
                rice_decompress(
                    &mut reader,
                    &mut residuals,
                    samples_usize,
                    bps,
                    u32::from(config.mb),
                    u32::from(config.kb),
                    history_multiplier,
                )
                .map_err(|error| prefix_element_error(error, ch))?;
                if parameter.prediction_type == 15 {
                    residuals = lpc_predict(&residuals, samples_usize, bps, &[], 31, 0)
                        .map_err(|error| prefix_element_error(error, ch))?;
                }
                let output = lpc_predict(
                    &residuals,
                    samples_usize,
                    bps,
                    &parameter.coefficients,
                    parameter.order,
                    parameter.quant,
                )
                .map_err(|error| prefix_element_error(error, ch))?;
                outputs.push(output);
            }

            if element_channels == 2 && decorr_weight != 0 {
                let weight = u32::from(decorr_weight);
                for i in 0..samples_usize {
                    let mut a = outputs[0][i];
                    let b = outputs[1][i];
                    let product = b.wrapping_mul(weight);
                    let shifted = (product as i32) >> decorr_shift;
                    a = a.wrapping_sub(shifted as u32);
                    let new_b = b.wrapping_add(a);
                    outputs[0][i] = new_b;
                    outputs[1][i] = a;
                }
            }
            if extra_bits > 0 {
                for (ch, output) in outputs.iter_mut().enumerate() {
                    for (i, value) in output.iter_mut().enumerate() {
                        *value = value.wrapping_shl(extra_bits) | extra[ch][i];
                    }
                }
            }
            element_outputs = outputs
                .into_iter()
                .map(|channel| {
                    channel
                        .into_iter()
                        .map(|value| sign_extend_u32(value, bit_depth) as i32)
                        .collect()
                })
                .collect();
        }
        channel_outputs.extend(element_outputs);
    }

    if !got_end {
        return Err(CodecError::Decode(
            "ALAC frame is missing END element".to_string(),
        ));
    }
    if reader.remaining_bits() > 7 {
        return Err(CodecError::Decode(format!(
            "ALAC frame has {} trailing bit(s) after END element",
            reader.remaining_bits()
        )));
    }
    if channel_outputs.len() != expected_channels {
        return Err(CodecError::Decode(format!(
            "ALAC frame provides {} channel(s), expected {expected_channels}",
            channel_outputs.len()
        )));
    }
    let samples = frame_samples
        .ok_or_else(|| CodecError::Decode("ALAC frame contains no audio elements".to_string()))?;
    Ok((channel_outputs, samples))
}

fn prefix_element_error(error: CodecError, channel: usize) -> CodecError {
    match error {
        CodecError::Decode(message) => {
            CodecError::Decode(format!("ALAC element channel {channel}: {message}"))
        }
        other => other,
    }
}

/// Decode one ALAC frame into channel-major signed sample vectors.
///
/// The frame must contain exactly the configured channels and end with the
/// ALAC END element followed only by current-byte padding bits. Malformed or
/// truncated frames return `CodecError::Decode`; unsupported element tags,
/// profiles, or size limits return `CodecError::Unsupported`.
pub fn decode_alac_frame_channels(
    config: &AlacConfig,
    frame: &[u8],
) -> Result<Vec<Vec<i32>>, CodecError> {
    config.validate()?;
    decode_alac_frame_inner(config, frame).map(|(channels, _)| channels)
}

/// Decode a complete sequence of bounded ALAC frames into extended audio.
///
/// Each frame is decoded independently and interleaved in channel order.
/// Empty frame lists return a decode error; malformed frames return
/// `CodecError::Decode`, and inputs beyond the coded-byte or PCM-sample limits
/// return `CodecError::Unsupported`.
pub fn decode_alac_frames(config: &AlacConfig, frames: &[&[u8]]) -> Result<AlacAudio, CodecError> {
    config.validate()?;
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "ALAC stream contains no frames".to_string(),
        ));
    }
    if frames.len() > MAX_ALAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "decoded ALAC exceeds the {MAX_ALAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let mut total_bytes = 0usize;
    for frame in frames {
        total_bytes = total_bytes.checked_add(frame.len()).ok_or_else(|| {
            CodecError::Unsupported("ALAC stream size overflows".to_string())
        })?;
        if total_bytes > MAX_ALAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "ALAC stream exceeds the {MAX_ALAC_CODED_BYTES}-byte limit"
            )));
        }
    }
    let channels = usize::from(config.channels);
    let mut samples: Vec<i32> = Vec::new();
    let mut total_samples = 0usize;
    for (index, frame) in frames.iter().enumerate() {
        let (frame_channels, frame_samples) =
            decode_alac_frame_inner(config, frame).map_err(|error| match error {
                CodecError::Decode(message) => {
                    CodecError::Decode(format!("ALAC frame {index}: {message}"))
                }
                other => other,
            })?;
        let frame_interleaved = frame_samples.checked_mul(channels).ok_or_else(|| {
            CodecError::Unsupported("ALAC sample count overflows".to_string())
        })?;
        total_samples = total_samples
            .checked_add(frame_interleaved)
            .ok_or_else(|| CodecError::Unsupported("ALAC sample count overflows".to_string()))?;
        if total_samples > MAX_ALAC_PCM_SAMPLES {
            return Err(CodecError::Unsupported(format!(
                "decoded ALAC exceeds the {MAX_ALAC_PCM_SAMPLES}-sample limit"
            )));
        }
        for i in 0..frame_samples {
            for channel in 0..channels {
                samples.push(frame_channels[channel][i]);
            }
        }
    }
    Ok(AlacAudio {
        sample_rate: config.sample_rate,
        channels: u16::from(config.channels),
        bits_per_sample: config.bit_depth,
        samples_interleaved_i32: samples,
    })
}

fn write_element_header(
    writer: &mut BitWriter,
    tag: u32,
    sample_count: u32,
    frame_length: u32,
    extra_bits: u32,
    verbatim: bool,
) {
    let has_size = sample_count != frame_length;
    writer.write_bits(tag, 3);
    writer.write_bits(0, 4);
    writer.write_bits(0, 12);
    writer.write_bits(u32::from(has_size), 1);
    writer.write_bits((extra_bits >> 3) & 0b11, 2);
    writer.write_bits(u32::from(verbatim), 1);
    if has_size {
        writer.write_bits(sample_count, 32);
    }
}

fn encode_verbatim_frame(
    config: &AlacConfig,
    tag: u32,
    channels: &[Vec<i32>],
    samples: usize,
) -> Vec<u8> {
    let channel_count = channels.len();
    let bit_depth = u32::from(config.bit_depth);
    let approximate = (samples
        .saturating_mul(channel_count)
        .saturating_mul(bit_depth as usize)
        + 64)
        / 8;
    let mut writer = BitWriter::with_capacity(approximate);
    write_element_header(
        &mut writer,
        tag,
        samples as u32,
        config.frame_length,
        0,
        true,
    );
    for i in 0..samples {
        for channel in channels {
            writer.write_bits(channel[i] as u32, bit_depth);
        }
    }
    writer.write_bits(ALAC_TYPE_END, 3);
    writer.finish()
}

fn select_and_apply_stereo_decorrelation(
    left: &mut [i32],
    right: &mut [i32],
) -> Result<(u32, u32), CodecError> {
    if left.len() != right.len() {
        return Err(CodecError::Encode(
            "ALAC stereo channel lengths disagree".to_string(),
        ));
    }
    let samples = left.len();
    let mut sums = [0u64; 4];
    for i in 2..samples {
        let lt = left[i]
            .wrapping_sub(left[i - 1].wrapping_mul(2))
            .wrapping_add(left[i - 2]);
        let rt = right[i]
            .wrapping_sub(right[i - 1].wrapping_mul(2))
            .wrapping_add(right[i - 2]);
        let mid_second = lt.wrapping_add(rt) >> 1;
        let side_second = lt.wrapping_sub(rt);
        sums[2] = sums[2].saturating_add(u64::from(mid_second.unsigned_abs()));
        sums[3] = sums[3].saturating_add(u64::from(side_second.unsigned_abs()));
        sums[0] = sums[0].saturating_add(u64::from(lt.unsigned_abs()));
        sums[1] = sums[1].saturating_add(u64::from(rt.unsigned_abs()));
    }
    let scores = [
        sums[0].saturating_add(sums[1]),
        sums[0].saturating_add(sums[3]),
        sums[1].saturating_add(sums[3]),
        sums[2].saturating_add(sums[3]),
    ];
    let mut best = 0usize;
    for index in 1..4 {
        if scores[index] < scores[best] {
            best = index;
        }
    }
    let parameters = match best {
        0 => (0u32, 0u32),
        1 => {
            for i in 0..samples {
                right[i] = left[i].wrapping_sub(right[i]);
            }
            (0u32, 1u32)
        }
        2 => {
            for i in 0..samples {
                let original_right = right[i];
                let side = left[i].wrapping_sub(right[i]);
                right[i] = side;
                left[i] = original_right.wrapping_add(side >> 31);
            }
            (31u32, 1u32)
        }
        _ => {
            for i in 0..samples {
                let original_left = left[i];
                left[i] = original_left.wrapping_add(right[i]) >> 1;
                right[i] = original_left.wrapping_sub(right[i]);
            }
            (1u32, 1u32)
        }
    };
    Ok(parameters)
}

fn encode_scalar(
    writer: &mut BitWriter,
    value: u32,
    k: u32,
    bps: u32,
    kb: u32,
) -> Result<(), CodecError> {
    let k = k.min(kb);
    if k == 0 || k > 24 {
        return Err(CodecError::Encode(format!(
            "invalid ALAC Rice parameter {k}"
        )));
    }
    let divisor = (1u32 << k) - 1;
    let quantity = value / divisor;
    let remainder = value % divisor;
    if quantity > 8 {
        writer.write_bits(0x1ff, 9);
        writer.write_bits(value, bps);
    } else {
        if quantity > 0 {
            writer.write_bits((1u32 << quantity) - 1, quantity);
        }
        writer.write_bits(0, 1);
        if k != 1 {
            if remainder > 0 {
                writer.write_bits(remainder + 1, k);
            } else {
                writer.write_bits(0, k - 1);
            }
        }
    }
    Ok(())
}

fn encode_rice_residuals(
    writer: &mut BitWriter,
    residuals: &[i32],
    bps: u32,
    initial_history: u32,
    kb: u32,
    history_mult: u32,
) -> Result<(), CodecError> {
    let samples = residuals.len();
    let mut history = initial_history;
    let mut sign_modifier = 0u32;
    let mut i = 0usize;
    while i < samples {
        let mut zigzag = residuals[i].wrapping_mul(-2).wrapping_sub(1);
        zigzag ^= zigzag >> 31;
        let x = zigzag as u32;
        let k = av_log2((history >> 9) + 3).min(kb);
        if x < sign_modifier {
            return Err(CodecError::Encode(
                "ALAC Rice sign modifier underflow".to_string(),
            ));
        }
        encode_scalar(writer, x - sign_modifier, k, bps, kb)?;
        let added = x.wrapping_mul(history_mult);
        let decayed = history.wrapping_mul(history_mult) >> 9;
        history = history.wrapping_add(added).wrapping_sub(decayed);
        sign_modifier = 0;
        if x > 0xffff {
            history = 0xffff;
        }
        i += 1;
        if history < 128 && i < samples {
            let block_k = (7 - av_log2(history) + ((history + 16) >> 6)).min(kb);
            let mut block_size = 0u32;
            while i < samples && residuals[i] == 0 {
                i += 1;
                block_size += 1;
            }
            encode_scalar(writer, block_size, block_k, 16, kb)?;
            sign_modifier = u32::from(block_size <= 0xffff);
            history = 0;
        }
    }
    Ok(())
}

fn encode_compressed_frame(
    config: &AlacConfig,
    tag: u32,
    channels: &[Vec<i32>],
    samples: usize,
) -> Result<Vec<u8>, CodecError> {
    let channel_count = channels.len();
    if channel_count == 0 || channel_count > 2 {
        return Err(CodecError::Unsupported(format!(
            "ALAC encoding supports mono or stereo, got {channel_count} channels"
        )));
    }
    if config.bit_depth != 24 && config.bit_depth != 16 {
        return Err(CodecError::Unsupported(format!(
            "ALAC supports 16-bit or 24-bit samples, got {}",
            config.bit_depth
        )));
    }
    if config.kb == 0 {
        return Err(CodecError::Encode(
            "ALAC compressed encoding requires a nonzero kb".to_string(),
        ));
    }
    let bit_depth = u32::from(config.bit_depth);
    let extra_bits = if config.bit_depth == 24 { 8u32 } else { 0u32 };
    let mut extra = vec![vec![0u32; samples]; channel_count];
    let mut work: Vec<Vec<i32>> = Vec::with_capacity(channel_count);
    for (ch, samples_in) in channels.iter().enumerate() {
        if samples_in.len() != samples {
            return Err(CodecError::Encode(
                "ALAC channel lengths disagree".to_string(),
            ));
        }
        let mut channel_work = vec![0i32; samples];
        for i in 0..samples {
            let sample = samples_in[i];
            if extra_bits > 0 {
                extra[ch][i] = (sample as u32) & ((1u32 << extra_bits) - 1);
                channel_work[i] = sample >> extra_bits;
            } else {
                channel_work[i] = sample;
            }
        }
        work.push(channel_work);
    }
    let (decorr_shift, decorr_weight) = if channel_count == 2 {
        let (first, rest) = work.split_at_mut(1);
        select_and_apply_stereo_decorrelation(&mut first[0], &mut rest[0])?
    } else {
        (0u32, 0u32)
    };
    let bps = bit_depth
        .checked_sub(extra_bits)
        .and_then(|value| value.checked_add(channel_count as u32 - 1))
        .filter(|value| (1..=24).contains(value))
        .ok_or_else(|| CodecError::Encode("invalid ALAC sample bit width".to_string()))?;
    let mut residuals: Vec<Vec<i32>> = Vec::with_capacity(channel_count);
    for channel in &work {
        let mut channel_residuals = vec![0i32; samples];
        if samples > 0 {
            channel_residuals[0] = sign_extend_i32(channel[0], bps);
            for i in 1..samples {
                channel_residuals[i] =
                    sign_extend_i32(channel[i].wrapping_sub(channel[i - 1]), bps);
            }
        }
        residuals.push(channel_residuals);
    }
    let approximate = (samples
        .saturating_mul(channel_count)
        .saturating_mul(bit_depth as usize)
        + 256)
        / 8;
    let mut writer = BitWriter::with_capacity(approximate + 32);
    write_element_header(
        &mut writer,
        tag,
        samples as u32,
        config.frame_length,
        extra_bits,
        false,
    );
    writer.write_bits(decorr_shift, 8);
    writer.write_bits(decorr_weight, 8);
    for _ in 0..channel_count {
        writer.write_bits(0, 4); // prediction_type
        writer.write_bits(1, 4); // lpc_quant
        writer.write_bits(4, 3); // rice_history_mult
        writer.write_bits(31, 5); // lpc_order (first-order predictor)
        for _ in 0..31 {
            writer.write_bits(0, 16); // unused coefficient table for order 31
        }
    }
    if extra_bits > 0 {
        for i in 0..samples {
            for ch in 0..channel_count {
                writer.write_bits(extra[ch][i], extra_bits);
            }
        }
    }
    let history_mult = (4u32.wrapping_mul(u32::from(config.pb))) / 4;
    for channel_residuals in &residuals {
        encode_rice_residuals(
            &mut writer,
            channel_residuals,
            bps,
            u32::from(config.mb),
            u32::from(config.kb),
            history_mult,
        )?;
    }
    writer.write_bits(ALAC_TYPE_END, 3);
    Ok(writer.finish())
}

/// Encode extended mono/stereo 16-bit or 24-bit PCM as a deterministic
/// sequence of ALAC frames plus its canonical magic cookie.
///
/// Each frame is 4096 samples per channel (except the final short frame),
/// which is always signaled in its element header. The encoder picks the
/// smaller of compressed first-order Rice coding and verbatim samples per
/// frame, so output is deterministic and lossless. Empty input, counts that
/// are not whole frames, or samples outside the declared bit depth return
/// `InvalidFrame`; unsupported formats/limits return `Unsupported`.
pub fn encode_alac_frames(audio: &AlacAudio) -> Result<(AlacConfig, Vec<Vec<u8>>), CodecError> {
    if audio.samples_interleaved_i32.is_empty() {
        return Err(CodecError::InvalidFrame(
            "ALAC encoding requires at least one sample".to_string(),
        ));
    }
    validate_extended_format_encode(
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
    )?;
    let channel_count = usize::from(audio.channels);
    if audio.samples_interleaved_i32.len() % channel_count != 0 {
        return Err(CodecError::InvalidFrame(
            "ALAC sample count is not a whole number of frames".to_string(),
        ));
    }
    if audio.samples_interleaved_i32.len() > MAX_ALAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "ALAC input exceeds the {MAX_ALAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let (minimum, maximum) = sample_range(audio.bits_per_sample);
    if let Some(&bad) = audio
        .samples_interleaved_i32
        .iter()
        .find(|&&value| i64::from(value) < minimum || i64::from(value) > maximum)
    {
        return Err(CodecError::InvalidFrame(format!(
            "ALAC sample {bad} is outside the {}-bit signed range",
            audio.bits_per_sample
        )));
    }
    let mut config = AlacConfig::new(
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
    )?;
    let frame_length = config.frame_length as usize;
    let total_samples = audio.samples_interleaved_i32.len() / channel_count;
    let frame_count = total_samples.div_ceil(frame_length);
    let tag = if channel_count == 1 {
        ALAC_TYPE_SCE
    } else {
        ALAC_TYPE_CPE
    };
    let mut frames: Vec<Vec<u8>> = Vec::with_capacity(frame_count);
    let mut total_bytes = 0usize;
    let mut maximum_frame_bytes = 0usize;
    let mut frame_start = 0usize;
    while frame_start < total_samples {
        let samples = (total_samples - frame_start).min(frame_length);
        let mut channels = vec![vec![0i32; samples]; channel_count];
        for i in 0..samples {
            for ch in 0..channel_count {
                channels[ch][i] =
                    audio.samples_interleaved_i32[(frame_start + i) * channel_count + ch];
            }
        }
        let compressed = encode_compressed_frame(&config, tag, &channels, samples)?;
        let verbatim = encode_verbatim_frame(&config, tag, &channels, samples);
        let chosen = if compressed.len() < verbatim.len() {
            compressed
        } else {
            verbatim
        };
        if chosen.is_empty() {
            return Err(CodecError::Encode(
                "ALAC encoder produced an empty frame".to_string(),
            ));
        }
        maximum_frame_bytes = maximum_frame_bytes.max(chosen.len());
        total_bytes = total_bytes.checked_add(chosen.len()).ok_or_else(|| {
            CodecError::Unsupported("ALAC output size overflows".to_string())
        })?;
        if total_bytes > MAX_ALAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "ALAC output exceeds the {MAX_ALAC_CODED_BYTES}-byte limit"
            )));
        }
        frames.push(chosen);
        frame_start += samples;
    }
    config.max_frame_bytes = u32::try_from(maximum_frame_bytes).map_err(|_| {
        CodecError::Unsupported("ALAC maximum frame size exceeds 32 bits".to_string())
    })?;
    config.validate()?;
    Ok((config, frames))
}
