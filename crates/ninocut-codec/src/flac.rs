//! FLAC encoding/decoding on top of pure-Rust `flacenc` and `claxon`.
//!
//! The legacy PCM16 `encode_flac`/`decode_flac` wrappers cover mono/stereo
//! 16-bit audio at 8-96 kHz. The extended `FlacAudio` API covers 8/16/24/32-bit
//! PCM, 1-8 channels, and 8-192 kHz sample rates with exact lossless
//! round-trips.

use std::io::Cursor;

use flacenc::error::Verify;

use crate::{AudioBuffer, CodecError};

pub(crate) const MAX_FLAC_CODED_BYTES: usize = 256 * 1024 * 1024;
pub(crate) const MAX_FLAC_PCM_SAMPLES: usize = 32_000_000;
const MIN_FLAC_SAMPLE_RATE: u32 = 8_000;
const MAX_FLAC_WRAPPER_SAMPLE_RATE: u32 = 96_000;
const MAX_FLAC_EXTENDED_SAMPLE_RATE: u32 = 192_000;
const MIN_FLAC_CHANNELS: u16 = 1;
const MAX_FLAC_CHANNELS: u16 = 8;
const FLAC_BITS_PER_SAMPLE: u32 = 16;

/// Extended FLAC audio: 8/16/24/32-bit PCM, 1-8 channels, interleaved i32 samples.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlacAudio {
    /// Sample rate in Hz (8000 through 192000 for the extended API).
    pub sample_rate: u32,
    /// Channel count (1 through 8).
    pub channels: u16,
    /// Bit depth per sample: 8, 16, 24, or 32.
    pub bits_per_sample: u8,
    /// Interleaved signed samples in the range of `bits_per_sample`.
    pub samples_interleaved_i32: Vec<i32>,
}

pub(crate) fn validate_wrapper_format(sample_rate: u32, channels: u16) -> Result<(), CodecError> {
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding/decoding wrapper supports mono or stereo, got {channels} channels"
        )));
    }
    if !(MIN_FLAC_SAMPLE_RATE..=MAX_FLAC_WRAPPER_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "FLAC wrapper supports sample rates {MIN_FLAC_SAMPLE_RATE}..={MAX_FLAC_WRAPPER_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

fn validate_extended_format_encode(
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u8,
) -> Result<(), CodecError> {
    if !(MIN_FLAC_CHANNELS..=MAX_FLAC_CHANNELS).contains(&channels) {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding supports {MIN_FLAC_CHANNELS} to {MAX_FLAC_CHANNELS} channels, got {channels}"
        )));
    }
    if !matches!(bits_per_sample, 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding supports 8, 16, 24, or 32-bit samples, got {bits_per_sample}"
        )));
    }
    if !(MIN_FLAC_SAMPLE_RATE..=MAX_FLAC_EXTENDED_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding supports sample rates {MIN_FLAC_SAMPLE_RATE}..={MAX_FLAC_EXTENDED_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

pub(crate) fn validate_extended_format_decode(
    sample_rate: u32,
    channels: u32,
    bits_per_sample: u32,
) -> Result<(u16, u8), CodecError> {
    if channels == 0 {
        return Err(CodecError::Decode(
            "FLAC channel count must be positive".to_string(),
        ));
    }
    if channels > u32::from(MAX_FLAC_CHANNELS) {
        return Err(CodecError::Unsupported(format!(
            "FLAC decoding supports up to {MAX_FLAC_CHANNELS} channels, got {channels}"
        )));
    }
    let channels_u16 = u16::try_from(channels)
        .map_err(|_| CodecError::Unsupported(format!("FLAC channel count {channels} is invalid")))?;
    if sample_rate == 0 {
        return Err(CodecError::Decode(
            "FLAC sample rate must be positive".to_string(),
        ));
    }
    if !(MIN_FLAC_SAMPLE_RATE..=MAX_FLAC_EXTENDED_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "FLAC decoding supports sample rates {MIN_FLAC_SAMPLE_RATE}..={MAX_FLAC_EXTENDED_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    let bits = match bits_per_sample {
        8 | 16 | 24 | 32 => bits_per_sample as u8,
        other => {
            return Err(CodecError::Unsupported(format!(
                "FLAC decoding supports 8, 16, 24, or 32-bit samples, got {other}"
            )));
        }
    };
    Ok((channels_u16, bits))
}

fn map_decode_error(error: claxon::Error) -> CodecError {
    match error {
        claxon::Error::Unsupported(feature) => {
            CodecError::Unsupported(format!("FLAC decode: {feature}"))
        }
        other => CodecError::Decode(format!("FLAC decode failed: {other}")),
    }
}

fn sample_range(bits_per_sample: u8) -> (i64, i64) {
    if bits_per_sample >= 32 {
        (i64::from(i32::MIN), i64::from(i32::MAX))
    } else {
        let extent = 1i64 << (bits_per_sample - 1);
        (-extent, extent - 1)
    }
}

fn encode_flac_extended_inner(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    if audio.samples_interleaved_i32.is_empty() {
        return Err(CodecError::InvalidFrame(
            "FLAC encoding requires at least one sample".to_string(),
        ));
    }
    validate_extended_format_encode(
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
    )?;
    let channels_usize = usize::from(audio.channels);
    if audio.samples_interleaved_i32.len() % channels_usize != 0 {
        return Err(CodecError::InvalidFrame(
            "FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    if audio.samples_interleaved_i32.len() > MAX_FLAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let (min_sample, max_sample) = sample_range(audio.bits_per_sample);
    if let Some(&bad) = audio
        .samples_interleaved_i32
        .iter()
        .find(|&&sample| i64::from(sample) < min_sample || i64::from(sample) > max_sample)
    {
        return Err(CodecError::InvalidFrame(format!(
            "FLAC sample {bad} is outside the {}-bit signed range",
            audio.bits_per_sample
        )));
    }
    let bytes = if audio.sample_rate <= MAX_FLAC_WRAPPER_SAMPLE_RATE
        && audio.bits_per_sample <= 24
    {
        let mut config = flacenc::config::Encoder::default();
        config.multithread = false;
        let config = config
            .into_verified()
            .map_err(|(_, error)| CodecError::Encode(format!("FLAC configuration is invalid: {error}")))?;
        let source = flacenc::source::MemSource::from_samples(
            &audio.samples_interleaved_i32,
            channels_usize,
            usize::from(audio.bits_per_sample),
            audio.sample_rate as usize,
        );
        let block_size = config.block_size;
        let stream = flacenc::encode_with_fixed_block_size(&config, source, block_size)
            .map_err(|error| CodecError::Encode(format!("FLAC encode failed: {error}")))?;
        let mut sink = flacenc::bitsink::ByteSink::new();
        flacenc::component::BitRepr::write(&stream, &mut sink)
            .map_err(|error| CodecError::Encode(format!("FLAC bitstream failed: {error}")))?;
        let mut bytes = sink.as_slice().to_vec();
        normalize_streaminfo_block_size(&mut bytes);
        bytes
    } else {
        // flacenc's verified encoder configuration caps sample_rate at 96 kHz
        // and bits_per_sample at 24; rusty_flac is the pure-Rust fallback for
        // the 96-192 kHz extended range and 32-bit PCM.
        let mut encoder = rusty_flac::Encoder::new(
            audio.sample_rate,
            u32::from(audio.channels),
            u32::from(audio.bits_per_sample),
        )
        .map_err(|error| CodecError::Encode(format!("FLAC encode failed: {error}")))?;
        encoder
            .push_interleaved(&audio.samples_interleaved_i32)
            .map_err(|error| CodecError::Encode(format!("FLAC encode failed: {error}")))?;
        encoder.finish()
    };
    if bytes.len() > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLAC output exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Encode interleaved PCM16 audio as a lossless FLAC stream.
///
/// Supports mono and stereo at sample rates from 8000 through 96000 Hz. The
/// encoder uses a fixed, single-threaded configuration so output is
/// deterministic, and preserves every PCM16 sample exactly. Empty input returns
/// `InvalidFrame`; unsupported channels/rates or size caps return
/// `Unsupported`. This wrapper keeps the original PCM16 mono/stereo 8-96 kHz
/// profile; use [`encode_flac_extended`] for 8/16/24/32-bit, 1-8 channels, and
/// rates up to 192 kHz.
pub fn encode_flac(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "FLAC encoding requires at least one sample".to_string(),
        ));
    }
    validate_wrapper_format(audio.sample_rate(), audio.channels())?;
    if audio.samples().len() > MAX_FLAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let samples: Vec<i32> = audio.samples().iter().map(|&sample| i32::from(sample)).collect();
    encode_flac_extended_inner(&FlacAudio {
        sample_rate: audio.sample_rate(),
        channels: audio.channels(),
        bits_per_sample: FLAC_BITS_PER_SAMPLE as u8,
        samples_interleaved_i32: samples,
    })
}

/// Encode 8/16/24/32-bit PCM with 1-8 channels at 8000-192000 Hz as lossless FLAC.
///
/// Sample rates up to 96 kHz with 8-24-bit samples use the fixed
/// single-threaded `flacenc` encoder; rates above 96 kHz or 32-bit samples use
/// the pure-Rust `rusty_flac` encoder. Output is deterministic and every
/// sample is preserved exactly. Empty input, a sample count that is not a
/// whole number of frames, or samples outside the declared bit depth return
/// `InvalidFrame`; unsupported channel counts, bit depths, sample rates, or
/// size caps return `Unsupported`.
pub fn encode_flac_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_flac_extended_inner(audio)
}

/// The FLAC specification requires STREAMINFO block sizes to be at least 16
/// even when the final (or only) frame is shorter. `flacenc` records the short
/// last-frame size directly, which strict decoders such as `claxon` reject, so
/// raise the STREAMINFO minimum to 16 after encoding.
fn normalize_streaminfo_block_size(bytes: &mut [u8]) {
    if bytes.len() < 12 || !bytes.starts_with(b"fLaC") {
        return;
    }
    if bytes[4] & 0x7f != 0 {
        return;
    }
    let min_block_size = u16::from_be_bytes([bytes[8], bytes[9]]);
    let max_block_size = u16::from_be_bytes([bytes[10], bytes[11]]);
    if min_block_size >= 16 && max_block_size >= 16 && min_block_size <= max_block_size {
        return;
    }
    let minimum = min_block_size.max(16);
    let maximum = max_block_size.max(minimum);
    bytes[8..10].copy_from_slice(&minimum.to_be_bytes());
    bytes[10..12].copy_from_slice(&maximum.to_be_bytes());
}

fn decode_flac_32bit_rusty(
    bytes: &[u8],
    sample_rate: u32,
    channels: u16,
) -> Result<FlacAudio, CodecError> {
    let mut decoder = rusty_flac::Decoder::new(bytes).map_err(|error| {
        CodecError::Decode(format!("FLAC 32-bit decode failed: {error}"))
    })?;
    let mut samples: Vec<i32> = Vec::new();
    loop {
        match decoder.next_frame_interleaved::<i32>(&mut samples) {
            Ok(Some(_)) => {
                if samples.len() > MAX_FLAC_PCM_SAMPLES {
                    return Err(CodecError::Unsupported(format!(
                        "decoded FLAC exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
                    )));
                }
            }
            Ok(None) => break,
            Err(error) => {
                return Err(CodecError::Decode(format!(
                    "FLAC 32-bit decode failed: {error}"
                )));
            }
        }
    }
    if samples.is_empty() {
        return Err(CodecError::Decode(
            "FLAC stream contains no samples".to_string(),
        ));
    }
    let channels_usize = usize::from(channels);
    if samples.len() % channels_usize != 0 {
        return Err(CodecError::Decode(
            "FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    Ok(FlacAudio {
        sample_rate,
        channels,
        bits_per_sample: 32,
        samples_interleaved_i32: samples,
    })
}

fn decode_flac_extended_inner(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("FLAC input is empty".to_string()));
    }
    if bytes.len() > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    if !bytes.starts_with(b"fLaC") {
        return Err(CodecError::Decode("not a FLAC stream".to_string()));
    }
    let mut reader = claxon::FlacReader::new(Cursor::new(bytes)).map_err(map_decode_error)?;
    let info = reader.streaminfo();
    let (channels, bits_per_sample) =
        validate_extended_format_decode(info.sample_rate, info.channels, info.bits_per_sample)?;
    if bits_per_sample == 32 {
        return decode_flac_32bit_rusty(bytes, info.sample_rate, channels);
    }
    let channels_usize = usize::from(channels);
    let max_frames = (MAX_FLAC_PCM_SAMPLES / channels_usize) as u64;
    if let Some(total_frames) = info.samples {
        if total_frames > max_frames {
            return Err(CodecError::Unsupported(format!(
                "decoded FLAC exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
            )));
        }
    }
    let (min_sample, max_sample) = sample_range(bits_per_sample);
    let mut samples: Vec<i32> = Vec::new();
    for sample in reader.samples() {
        let value = sample.map_err(map_decode_error)?;
        if i64::from(value) < min_sample || i64::from(value) > max_sample {
            return Err(CodecError::Decode(format!(
                "FLAC sample {value} does not fit in {bits_per_sample} bits"
            )));
        }
        if samples.len() >= MAX_FLAC_PCM_SAMPLES {
            return Err(CodecError::Unsupported(format!(
                "decoded FLAC exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
            )));
        }
        samples.push(value);
    }
    if samples.is_empty() {
        return Err(CodecError::Decode(
            "FLAC stream contains no samples".to_string(),
        ));
    }
    if samples.len() % channels_usize != 0 {
        return Err(CodecError::Decode(
            "FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    Ok(FlacAudio {
        sample_rate: info.sample_rate,
        channels,
        bits_per_sample,
        samples_interleaved_i32: samples,
    })
}

/// Decode a 16-bit FLAC stream into interleaved PCM16 audio.
///
/// Supports mono and stereo 16-bit streams at 8000 through 96000 Hz and
/// preserves every sample exactly. Input bytes, sample count and decoded
/// samples are bounded; malformed input returns `CodecError::Decode`, while
/// unsupported formats and size caps return `CodecError::Unsupported`. Use
/// [`decode_flac_extended`] for 8/16/24/32-bit, 1-8 channels, and rates up to
/// 192 kHz.
pub fn decode_flac(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("FLAC input is empty".to_string()));
    }
    if bytes.len() > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    if !bytes.starts_with(b"fLaC") {
        return Err(CodecError::Decode("not a FLAC stream".to_string()));
    }
    let extended = decode_flac_extended_inner(bytes)?;
    wrapper_audio_from_extended(extended)
}

/// Convert extended decoded FLAC audio into the legacy PCM16 mono/stereo
/// 8-96 kHz wrapper buffer, preserving the native FLAC wrapper error codes.
pub(crate) fn wrapper_audio_from_extended(extended: FlacAudio) -> Result<AudioBuffer, CodecError> {
    validate_wrapper_format(extended.sample_rate, extended.channels)?;
    if extended.bits_per_sample != FLAC_BITS_PER_SAMPLE as u8 {
        return Err(CodecError::Unsupported(format!(
            "FLAC bit depth {} is not 16",
            extended.bits_per_sample
        )));
    }
    let mut samples: Vec<i16> = Vec::with_capacity(extended.samples_interleaved_i32.len());
    for value in extended.samples_interleaved_i32 {
        let sample = i16::try_from(value).map_err(|_| {
            CodecError::Decode(format!("FLAC sample {value} does not fit in 16 bits"))
        })?;
        samples.push(sample);
    }
    AudioBuffer::new(extended.sample_rate, extended.channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Decode an 8/16/24/32-bit, 1-8 channel, 8000-192000 Hz FLAC stream into
/// interleaved i32 samples in a [`FlacAudio`].
///
/// Malformed input returns `CodecError::Decode`; unsupported formats (channel
/// count above 8, unsupported bit depth, sample rate outside 8000-192000 Hz)
/// and size caps return `CodecError::Unsupported`. Output is deterministic and
/// lossless.
pub fn decode_flac_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    decode_flac_extended_inner(bytes)
}

/// Probe a FLAC stream from its STREAMINFO metadata.
pub(crate) fn probe_flac(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    if !bytes.starts_with(b"fLaC") {
        return Err(CodecError::Decode("not a FLAC stream".to_string()));
    }
    let options = claxon::FlacReaderOptions {
        metadata_only: true,
        read_vorbis_comment: false,
    };
    let reader = claxon::FlacReader::new_ext(Cursor::new(bytes), options)
        .map_err(map_decode_error)?;
    let info = reader.streaminfo();
    let (channels, _bits_per_sample) =
        validate_extended_format_decode(info.sample_rate, info.channels, info.bits_per_sample)?;
    let mut media = crate::MediaInfo::empty(crate::ContainerFormat::Flac);
    media.has_audio = true;
    media.audio_codec = Some("flac".to_string());
    media.audio_sample_rate = Some(info.sample_rate);
    media.audio_channels = Some(channels);
    media.audio_sample_frames = info.samples;
    let duration_ms = info.samples.and_then(|frames| {
        let milliseconds = u128::from(frames).checked_mul(1_000)? / u128::from(info.sample_rate);
        u64::try_from(milliseconds).ok()
    });
    media.audio_duration_ms = duration_ms;
    media.duration_ms = duration_ms;
    Ok(media)
}
