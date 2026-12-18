use crate::flac::FlacAudio;
use crate::CodecError;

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

/// Decode a canonical or chunked RIFF/WAVE PCM16 stream.
pub fn decode_wav_pcm16(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(CodecError::Decode("not a RIFF/WAVE stream".to_string()));
    }
    let mut offset = 12usize;
    let mut format = None;
    let mut data = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("chunk size overflows".to_string()))?;
        if body_end > bytes.len() {
            return Err(CodecError::Decode("truncated WAV chunk".to_string()));
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err(CodecError::Decode("short fmt chunk".to_string()));
                }
                let format_tag = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
                let channels =
                    u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
                let sample_rate = u32::from_le_bytes(
                    bytes[body_start + 4..body_start + 8]
                        .try_into()
                        .map_err(|_| CodecError::Decode("truncated sample rate".to_string()))?,
                );
                let bits = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
                if format_tag != 1 {
                    return Err(CodecError::Unsupported(format!(
                        "WAV format tag {format_tag} is not PCM"
                    )));
                }
                if bits != 16 {
                    return Err(CodecError::Unsupported(format!(
                        "WAV bit depth {bits} is not 16"
                    )));
                }
                format = Some((channels, sample_rate));
            }
            b"data" => data = Some(&bytes[body_start..body_end]),
            _ => {}
        }
        offset = body_end + (size & 1);
    }
    let (channels, sample_rate) = format
        .ok_or_else(|| CodecError::Decode("WAV has no fmt chunk".to_string()))?;
    let data = data.ok_or_else(|| CodecError::Decode("WAV has no data chunk".to_string()))?;
    if data.len() % 2 != 0 {
        return Err(CodecError::Decode("odd WAV data chunk size".to_string()));
    }
    let samples: Vec<i16> = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    AudioBuffer::new(sample_rate, channels, samples)
}

/// Decode a canonical or chunked RIFF/WAVE PCM stream with 8, 16, 24, or 32-bit
/// samples, 1-8 channels, as extended FLAC-compatible interleaved i32 audio.
pub fn decode_wav_pcm_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(CodecError::Decode("not a RIFF/WAVE stream".to_string()));
    }
    let mut offset = 12usize;
    let mut format = None;
    let mut data = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("chunk size overflows".to_string()))?;
        if body_end > bytes.len() {
            return Err(CodecError::Decode("truncated WAV chunk".to_string()));
        }
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err(CodecError::Decode("short fmt chunk".to_string()));
                }
                let format_tag = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
                let channels =
                    u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
                let sample_rate = u32::from_le_bytes(
                    bytes[body_start + 4..body_start + 8]
                        .try_into()
                        .map_err(|_| CodecError::Decode("truncated sample rate".to_string()))?,
                );
                let bits = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
                if format_tag != 1 {
                    return Err(CodecError::Unsupported(format!(
                        "WAV format tag {format_tag} is not PCM"
                    )));
                }
                if !matches!(bits, 8 | 16 | 24 | 32) {
                    return Err(CodecError::Unsupported(format!(
                        "WAV bit depth {bits} is not 8, 16, 24, or 32"
                    )));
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
                format = Some((channels, sample_rate, bits as u8));
            }
            b"data" => data = Some(&bytes[body_start..body_end]),
            _ => {}
        }
        offset = body_end + (size & 1);
    }
    let (channels, sample_rate, bits_per_sample) = format
        .ok_or_else(|| CodecError::Decode("WAV has no fmt chunk".to_string()))?;
    let data = data.ok_or_else(|| CodecError::Decode("WAV has no data chunk".to_string()))?;
    let bytes_per_sample = usize::from(bits_per_sample / 8);
    let block_align = usize::from(channels)
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| CodecError::Decode("WAV block alignment overflows".to_string()))?;
    if data.len() % block_align != 0 {
        return Err(CodecError::Decode(
            "WAV data chunk is not a whole number of sample frames".to_string(),
        ));
    }
    let sample_count = data.len() / bytes_per_sample;
    let mut samples = Vec::with_capacity(sample_count);
    match bits_per_sample {
        8 => {
            for byte in data {
                samples.push(i32::from(*byte) - 128);
            }
        }
        16 => {
            for pair in data.chunks_exact(2) {
                samples.push(i32::from(i16::from_le_bytes([pair[0], pair[1]])));
            }
        }
        24 => {
            for triple in data.chunks_exact(3) {
                let mut value = i32::from(triple[0])
                    | (i32::from(triple[1]) << 8)
                    | (i32::from(triple[2]) << 16);
                if value & 0x0080_0000 != 0 {
                    value |= !0x00ff_ffff;
                }
                samples.push(value);
            }
        }
        32 => {
            for quad in data.chunks_exact(4) {
                samples.push(i32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]));
            }
        }
        _ => unreachable!("WAV bit depth was validated above"),
    }
    Ok(FlacAudio {
        sample_rate,
        channels,
        bits_per_sample,
        samples_interleaved_i32: samples,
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
    let byte_rate = audio
        .sample_rate
        .checked_mul(block_align)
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

#[derive(Clone, Copy)]
struct WavProbeFormat {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
}

/// Probe a RIFF/WAVE PCM stream without allocating its samples.
pub(crate) fn probe_wav(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(CodecError::Decode("not a RIFF/WAVE stream".to_string()));
    }
    let mut format: Option<WavProbeFormat> = None;
    let mut data_bytes: Option<u64> = None;
    let mut offset = 12usize;
    while bytes.len().saturating_sub(offset) >= 8 {
        let id = &bytes[offset..offset + 4];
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
        match id {
            b"fmt " => {
                if size < 16 {
                    return Err(CodecError::Decode("short fmt chunk".to_string()));
                }
                let format_tag = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
                let channels =
                    u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
                let sample_rate = u32::from_le_bytes(
                    bytes[body_start + 4..body_start + 8]
                        .try_into()
                        .map_err(|_| CodecError::Decode("truncated sample rate".to_string()))?,
                );
                let bits = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
                if format_tag != 1 {
                    return Err(CodecError::Unsupported(format!(
                        "WAV format tag {format_tag} is not PCM"
                    )));
                }
                if !matches!(bits, 8 | 16 | 24 | 32) {
                    return Err(CodecError::Unsupported(format!(
                        "WAV bit depth {bits} is not 8, 16, 24, or 32"
                    )));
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
                format = Some(WavProbeFormat {
                    channels,
                    sample_rate,
                    bits_per_sample: bits,
                });
            }
            b"data" => data_bytes = Some(size as u64),
            _ => {}
        }
        offset = body_end + (size & 1);
    }
    let format = format.ok_or_else(|| CodecError::Decode("WAV has no fmt chunk".to_string()))?;
    let data_bytes =
        data_bytes.ok_or_else(|| CodecError::Decode("WAV has no data chunk".to_string()))?;
    let bytes_per_sample = u64::from(format.bits_per_sample / 8);
    if data_bytes % bytes_per_sample != 0 {
        return Err(CodecError::Decode(
            "WAV data chunk is not a whole number of samples".to_string(),
        ));
    }
    let total_samples = data_bytes / bytes_per_sample;
    let channels = u64::from(format.channels);
    if total_samples % channels != 0 {
        return Err(CodecError::InvalidFrame(
            "sample count is not a whole number of frames".to_string(),
        ));
    }
    let sample_frames = total_samples / channels;
    let duration_ms = u64::try_from(
        u128::from(sample_frames)
            .checked_mul(1_000)
            .unwrap_or(u128::MAX)
            / u128::from(format.sample_rate),
    )
    .ok();
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Wav);
    info.has_audio = true;
    info.audio_codec = Some("pcm".to_string());
    info.audio_sample_rate = Some(format.sample_rate);
    info.audio_channels = Some(format.channels);
    info.audio_sample_frames = Some(sample_frames);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
