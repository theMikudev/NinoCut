//! 16-bit FLAC encoding/decoding on top of pure-Rust `flacenc` and `claxon`.

use std::io::Cursor;

use flacenc::error::Verify;

use crate::{AudioBuffer, CodecError};

const MAX_FLAC_CODED_BYTES: usize = 256 * 1024 * 1024;
const MAX_FLAC_PCM_SAMPLES: usize = 32_000_000;
const MIN_FLAC_SAMPLE_RATE: u32 = 8_000;
const MAX_FLAC_SAMPLE_RATE: u32 = 96_000;
const FLAC_BITS_PER_SAMPLE: u32 = 16;

fn validate_encode_format(sample_rate: u32, channels: u16) -> Result<(), CodecError> {
    if channels != 1 && channels != 2 {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding supports mono or stereo, got {channels} channels"
        )));
    }
    if !(MIN_FLAC_SAMPLE_RATE..=MAX_FLAC_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "FLAC encoding supports sample rates {MIN_FLAC_SAMPLE_RATE}..={MAX_FLAC_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

fn validate_decode_format(sample_rate: u32, channels: u16) -> Result<(), CodecError> {
    if channels == 0 {
        return Err(CodecError::Decode(
            "FLAC channel count must be positive".to_string(),
        ));
    }
    if channels > 2 {
        return Err(CodecError::Unsupported(format!(
            "FLAC decoding supports mono or stereo, got {channels} channels"
        )));
    }
    if sample_rate == 0 {
        return Err(CodecError::Decode(
            "FLAC sample rate must be positive".to_string(),
        ));
    }
    if !(MIN_FLAC_SAMPLE_RATE..=MAX_FLAC_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "FLAC decoding supports sample rates {MIN_FLAC_SAMPLE_RATE}..={MAX_FLAC_SAMPLE_RATE} Hz, got {sample_rate} Hz"
        )));
    }
    Ok(())
}

fn map_decode_error(error: claxon::Error) -> CodecError {
    match error {
        claxon::Error::Unsupported(feature) => {
            CodecError::Unsupported(format!("FLAC decode: {feature}"))
        }
        other => CodecError::Decode(format!("FLAC decode failed: {other}")),
    }
}

/// Encode interleaved PCM16 audio as a lossless FLAC stream.
///
/// Supports mono and stereo at sample rates from 8000 through 96000 Hz. The
/// encoder uses a fixed, single-threaded configuration so output is
/// deterministic, and preserves every PCM16 sample exactly. Empty input returns
/// `InvalidFrame`; unsupported channels/rates or size caps return
/// `Unsupported`.
pub fn encode_flac(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "FLAC encoding requires at least one sample".to_string(),
        ));
    }
    validate_encode_format(audio.sample_rate(), audio.channels())?;
    if audio.samples().len() > MAX_FLAC_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "FLAC input exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
        )));
    }
    let samples: Vec<i32> = audio.samples().iter().map(|&sample| i32::from(sample)).collect();
    let mut config = flacenc::config::Encoder::default();
    config.multithread = false;
    let config = config
        .into_verified()
        .map_err(|(_, error)| CodecError::Encode(format!("FLAC configuration is invalid: {error}")))?;
    let source = flacenc::source::MemSource::from_samples(
        &samples,
        usize::from(audio.channels()),
        FLAC_BITS_PER_SAMPLE as usize,
        audio.sample_rate() as usize,
    );
    let block_size = config.block_size;
    let stream = flacenc::encode_with_fixed_block_size(&config, source, block_size)
        .map_err(|error| CodecError::Encode(format!("FLAC encode failed: {error}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    flacenc::component::BitRepr::write(&stream, &mut sink)
        .map_err(|error| CodecError::Encode(format!("FLAC bitstream failed: {error}")))?;
    let mut bytes = sink.as_slice().to_vec();
    normalize_streaminfo_block_size(&mut bytes);
    if bytes.len() > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "FLAC output exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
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

/// Decode a 16-bit FLAC stream into interleaved PCM16 audio.
///
/// Supports mono and stereo 16-bit streams at 8000 through 96000 Hz and
/// preserves every sample exactly. Input bytes, sample count and decoded
/// samples are bounded; malformed input returns `CodecError::Decode`, while
/// unsupported formats and size caps return `CodecError::Unsupported`.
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
    let mut reader = claxon::FlacReader::new(Cursor::new(bytes)).map_err(map_decode_error)?;
    let info = reader.streaminfo();
    let channels = u16::try_from(info.channels).map_err(|_| {
        CodecError::Unsupported(format!("FLAC channel count {} is invalid", info.channels))
    })?;
    validate_decode_format(info.sample_rate, channels)?;
    if info.bits_per_sample != FLAC_BITS_PER_SAMPLE {
        return Err(CodecError::Unsupported(format!(
            "FLAC bit depth {} is not 16",
            info.bits_per_sample
        )));
    }
    let max_frames = (MAX_FLAC_PCM_SAMPLES / usize::from(channels)) as u64;
    if let Some(total_frames) = info.samples {
        if total_frames > max_frames {
            return Err(CodecError::Unsupported(format!(
                "decoded FLAC exceeds the {MAX_FLAC_PCM_SAMPLES}-sample limit"
            )));
        }
    }
    let mut samples: Vec<i16> = Vec::new();
    for sample in reader.samples() {
        let value = sample.map_err(map_decode_error)?;
        let value = i16::try_from(value).map_err(|_| {
            CodecError::Decode(format!("FLAC sample {value} does not fit in 16 bits"))
        })?;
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
    if samples.len() % usize::from(channels) != 0 {
        return Err(CodecError::Decode(
            "FLAC sample count is not a whole number of frames".to_string(),
        ));
    }
    AudioBuffer::new(info.sample_rate, channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Probe a 16-bit FLAC stream from its STREAMINFO metadata.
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
    let channels = u16::try_from(info.channels).map_err(|_| {
        CodecError::Unsupported(format!("FLAC channel count {} is invalid", info.channels))
    })?;
    validate_decode_format(info.sample_rate, channels)?;
    if info.bits_per_sample != FLAC_BITS_PER_SAMPLE {
        return Err(CodecError::Unsupported(format!(
            "FLAC bit depth {} is not 16",
            info.bits_per_sample
        )));
    }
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
