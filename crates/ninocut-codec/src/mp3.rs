//! MP3 encoding/decoding on top of the pure-Rust `rusty_mp3` crate.

use crate::{AudioBuffer, CodecError};

const MAX_MP3_CODED_BYTES: usize = 256 * 1024 * 1024;
const MAX_MP3_PCM_SAMPLES: usize = 64_000_000;
const MIN_MP3_BITRATE_KBPS: u32 = 32;
const MAX_MP3_BITRATE_KBPS: u32 = 320;
const MP3_SAMPLE_RATES: [u32; 9] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
];

fn map_encode_error(error: rusty_mp3::Error) -> CodecError {
    match error {
        rusty_mp3::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("MP3 encode: {message}"))
        }
        other => CodecError::Encode(format!("MP3 encode failed: {other}")),
    }
}

fn map_decode_error(error: rusty_mp3::Error) -> CodecError {
    match error {
        rusty_mp3::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("MP3 decode: {message}"))
        }
        other => CodecError::Decode(format!("MP3 decode failed: {other}")),
    }
}

/// Encode PCM16 audio as MP3 (MPEG Layer III, CBR).
///
/// Supports mono and stereo at the nine MPEG Layer III sample rates (8000,
/// 11025, 12000, 16000, 22050, 24000, 32000, 44100, and 48000 Hz) and a CBR
/// bitrate of 32 through 320 kbps. The encoder snaps the requested bitrate to
/// the nearest legal bitrate for the stream's MPEG version (MPEG-2/2.5 cap at
/// 160 kbps), emits a leading LAME/Info tag frame, and is deterministic for the
/// same input. Empty input returns `InvalidFrame`; unsupported rates, channel
/// counts, bitrates, or size caps return `Unsupported`.
pub fn encode_mp3(audio: &AudioBuffer, bitrate_kbps: u32) -> Result<Vec<u8>, CodecError> {
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "MP3 encoding requires at least one sample".to_string(),
        ));
    }
    if audio.channels() != 1 && audio.channels() != 2 {
        return Err(CodecError::Unsupported(format!(
            "MP3 encoding supports mono or stereo, got {} channels",
            audio.channels()
        )));
    }
    if !MP3_SAMPLE_RATES.contains(&audio.sample_rate()) {
        return Err(CodecError::Unsupported(format!(
            "MP3 encoding does not support {} Hz; use an MPEG Layer III sample rate",
            audio.sample_rate()
        )));
    }
    if !(MIN_MP3_BITRATE_KBPS..=MAX_MP3_BITRATE_KBPS).contains(&bitrate_kbps) {
        return Err(CodecError::Unsupported(format!(
            "MP3 bitrate must be {MIN_MP3_BITRATE_KBPS}..={MAX_MP3_BITRATE_KBPS} kbps"
        )));
    }
    if audio.samples().len() > MAX_MP3_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "MP3 input exceeds the {MAX_MP3_PCM_SAMPLES}-sample limit"
        )));
    }
    let mut encoder = rusty_mp3::Mp3Encoder::new(rusty_mp3::Mp3EncoderConfig {
        bitrate_kbps,
        vbr_quality: None,
    });
    encoder
        .push_pcm_s16(audio.samples(), audio.channels(), audio.sample_rate())
        .map_err(map_encode_error)?;
    encoder.finish();
    let mut output = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => {
                let new_len = output
                    .len()
                    .checked_add(packet.len())
                    .ok_or_else(|| CodecError::Unsupported("MP3 output size overflows".to_string()))?;
                if new_len > MAX_MP3_CODED_BYTES {
                    return Err(CodecError::Unsupported(format!(
                        "MP3 output exceeds the {MAX_MP3_CODED_BYTES}-byte limit"
                    )));
                }
                output.extend_from_slice(&packet);
            }
            Err(rusty_mp3::Error::Again | rusty_mp3::Error::Eof) => break,
            Err(error) => return Err(map_encode_error(error)),
        }
    }
    if output.is_empty() {
        return Err(CodecError::Encode(
            "MP3 encoder produced no packets".to_string(),
        ));
    }
    Ok(output)
}

fn pcm_f32_to_i16(sample: f32) -> Result<i16, CodecError> {
    let scaled = f64::from(sample) * 32_768.0;
    let rounded = scaled.round();
    if !rounded.is_finite() {
        return Err(CodecError::Decode(
            "decoded MP3 sample is not finite".to_string(),
        ));
    }
    let clamped = rounded.clamp(-32_768.0, 32_767.0);
    Ok(clamped as i16)
}

/// Decode an MP3 byte stream into interleaved PCM16 audio.
///
/// Leading ID3v2 tags are skipped by the underlying decoder. Decoded floating
/// point samples are converted to signed 16-bit PCM by rounding `sample *
/// 32768` and clamping to the PCM16 range. Decoder output is not gapless
/// trimmed: it contains every decoded frame, including the encoder delay and
/// end padding. Input bytes and output samples are bounded; streams without
/// decodable frames, format changes between frames, or malformed input return
/// `CodecError::Decode`, while size caps return `CodecError::Unsupported`.
pub fn decode_mp3(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("MP3 input is empty".to_string()));
    }
    if bytes.len() > MAX_MP3_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "MP3 input exceeds the {MAX_MP3_CODED_BYTES}-byte limit"
        )));
    }
    let mut decoder = rusty_mp3::Mp3Decoder::new();
    decoder.push(bytes);
    decoder.flush();
    let mut format: Option<(u32, u16)> = None;
    let mut samples: Vec<i16> = Vec::new();
    loop {
        match decoder.next_frame() {
            Ok(frame) => {
                if frame.channels == 0 || frame.channels > 2 {
                    return Err(CodecError::Unsupported(format!(
                        "MP3 decode supports mono or stereo, got {} channels",
                        frame.channels
                    )));
                }
                if frame.sample_rate == 0 {
                    return Err(CodecError::Decode(
                        "MP3 frame has a zero sample rate".to_string(),
                    ));
                }
                match format {
                    Some((rate, channels))
                        if rate == frame.sample_rate && channels == frame.channels => {}
                    Some((rate, channels)) => {
                        return Err(CodecError::Decode(format!(
                            "MP3 stream changes format from {rate} Hz/{channels} channels to {} Hz/{} channels",
                            frame.sample_rate, frame.channels
                        )));
                    }
                    None => format = Some((frame.sample_rate, frame.channels)),
                }
                if frame.samples.len() % usize::from(frame.channels) != 0 {
                    return Err(CodecError::Decode(
                        "MP3 frame sample count is not a whole number of frames".to_string(),
                    ));
                }
                let new_len = samples
                    .len()
                    .checked_add(frame.samples.len())
                    .ok_or_else(|| CodecError::Unsupported("MP3 sample count overflows".to_string()))?;
                if new_len > MAX_MP3_PCM_SAMPLES {
                    return Err(CodecError::Unsupported(format!(
                        "decoded MP3 exceeds the {MAX_MP3_PCM_SAMPLES}-sample limit"
                    )));
                }
                samples.reserve(frame.samples.len());
                for sample in frame.samples {
                    samples.push(pcm_f32_to_i16(sample)?);
                }
            }
            Err(rusty_mp3::Error::Again | rusty_mp3::Error::Eof) => break,
            Err(error) => return Err(map_decode_error(error)),
        }
    }
    let (sample_rate, channels) = format.ok_or_else(|| {
        CodecError::Decode("MP3 stream contains no decodable audio frames".to_string())
    })?;
    if samples.is_empty() {
        return Err(CodecError::Decode(
            "MP3 stream contains no audio samples".to_string(),
        ));
    }
    AudioBuffer::new(sample_rate, channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

#[derive(Clone, Copy)]
struct Mp3FrameHeader {
    frame_len: usize,
    sample_rate: u32,
    channels: u16,
    samples_per_frame: u32,
    version_bits: u8,
}

fn parse_mp3_frame_header(bytes: &[u8], offset: usize) -> Option<Mp3FrameHeader> {
    let end = offset.checked_add(4)?;
    let header = bytes.get(offset..end)?;
    if header[0] != 0xff || (header[1] & 0xe0) != 0xe0 {
        return None;
    }
    let version_bits = (header[1] >> 3) & 0x03;
    if version_bits == 0x01 {
        return None;
    }
    let layer_bits = (header[1] >> 1) & 0x03;
    if layer_bits != 0x01 {
        return None;
    }
    let bitrate_index = (header[2] >> 4) & 0x0f;
    let sample_rate_index = (header[2] >> 2) & 0x03;
    if bitrate_index == 0 || bitrate_index == 15 || sample_rate_index == 3 {
        return None;
    }
    let padding = (header[2] >> 1) & 0x01;
    let (bitrate_kbps, sample_rate, samples_per_frame, mpeg1) = match version_bits {
        0x03 => {
            const BITRATES: [u32; 16] = [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
            ];
            const RATES: [u32; 3] = [44_100, 48_000, 32_000];
            (
                BITRATES[usize::from(bitrate_index)],
                RATES[usize::from(sample_rate_index)],
                1152u32,
                true,
            )
        }
        0x02 | 0x00 => {
            const BITRATES: [u32; 16] = [
                0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
            ];
            const RATES_V2: [u32; 3] = [22_050, 24_000, 16_000];
            const RATES_V25: [u32; 3] = [11_025, 12_000, 8_000];
            let rates = if version_bits == 0x02 {
                &RATES_V2
            } else {
                &RATES_V25
            };
            (
                BITRATES[usize::from(bitrate_index)],
                rates[usize::from(sample_rate_index)],
                576u32,
                false,
            )
        }
        _ => return None,
    };
    let coefficient: u64 = if mpeg1 { 144 } else { 72 };
    let frame_len = (coefficient * u64::from(bitrate_kbps) * 1000 / u64::from(sample_rate)
        + u64::from(padding)) as usize;
    if frame_len < 4 {
        return None;
    }
    let channel_mode = (header[3] >> 6) & 0x03;
    let channels = if channel_mode == 0x03 { 1 } else { 2 };
    Some(Mp3FrameHeader {
        frame_len,
        sample_rate,
        channels,
        samples_per_frame,
        version_bits,
    })
}

/// Whether a byte prefix looks like an ID3v2-tagged or raw MPEG Layer III stream.
pub(crate) fn looks_like_mp3(prefix: &[u8]) -> bool {
    if prefix.len() >= 10
        && &prefix[0..3] == b"ID3"
        && prefix[3] != 0xff
        && prefix[4] != 0xff
        && prefix[6..10].iter().all(|byte| byte & 0x80 == 0)
    {
        return true;
    }
    parse_mp3_frame_header(prefix, 0).is_some()
}

fn skip_id3v2(bytes: &[u8]) -> Result<usize, CodecError> {
    if bytes.len() < 3 || &bytes[0..3] != b"ID3" {
        return Ok(0);
    }
    if bytes.len() < 10 || bytes[3] == 0xff || bytes[4] == 0xff {
        return Err(CodecError::Decode("invalid ID3v2 header".to_string()));
    }
    if bytes[6..10].iter().any(|byte| byte & 0x80 != 0) {
        return Err(CodecError::Decode(
            "invalid ID3v2 syncsafe tag size".to_string(),
        ));
    }
    let size = (usize::from(bytes[6]) << 21)
        | (usize::from(bytes[7]) << 14)
        | (usize::from(bytes[8]) << 7)
        | usize::from(bytes[9]);
    let footer = if bytes[5] & 0x10 != 0 { 10usize } else { 0 };
    let total = 10usize
        .checked_add(size)
        .and_then(|value| value.checked_add(footer))
        .ok_or_else(|| CodecError::Decode("ID3v2 tag size overflows".to_string()))?;
    if total > bytes.len() {
        return Err(CodecError::Decode("truncated ID3v2 tag".to_string()));
    }
    Ok(total)
}

/// Probe MP3 metadata by walking MPEG Layer III frame headers.
pub(crate) fn probe_mp3(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() > MAX_MP3_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "MP3 input exceeds the {MAX_MP3_CODED_BYTES}-byte limit"
        )));
    }
    if bytes.is_empty() {
        return Err(CodecError::Decode("MP3 input is empty".to_string()));
    }
    let tag_len = skip_id3v2(bytes)?;
    let scan_limit = tag_len.saturating_add(64 * 1024).min(bytes.len());
    let mut position = tag_len;
    let mut found: Option<(usize, Mp3FrameHeader)> = None;
    while position < scan_limit {
        if let Some(header) = parse_mp3_frame_header(bytes, position) {
            let next = position.checked_add(header.frame_len);
            let confirmed = if position == tag_len {
                next.map_or(false, |next| next <= bytes.len())
            } else if let Some(next_position) = next {
                if next_position == bytes.len() {
                    true
                } else if let Some(next_header) = parse_mp3_frame_header(bytes, next_position) {
                    next_header.version_bits == header.version_bits
                        && next_header.sample_rate == header.sample_rate
                } else {
                    false
                }
            } else {
                false
            };
            if confirmed {
                found = Some((position, header));
                break;
            }
        }
        position = position.saturating_add(1);
    }
    let (first_position, first_header) = found.ok_or_else(|| {
        CodecError::Decode("MP3 stream contains no valid Layer III frames".to_string())
    })?;
    let mut frames: u64 = 0;
    let mut total_samples: u64 = 0;
    let mut position = first_position;
    while position < bytes.len() {
        let header = match parse_mp3_frame_header(bytes, position) {
            Some(header)
                if header.version_bits == first_header.version_bits
                    && header.sample_rate == first_header.sample_rate
                    && header.channels == first_header.channels =>
            {
                header
            }
            _ => break,
        };
        let next = position.checked_add(header.frame_len).ok_or_else(|| {
            CodecError::Decode("MP3 frame offset overflows".to_string())
        })?;
        if next > bytes.len() {
            break;
        }
        frames = frames
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("MP3 frame count overflows".to_string()))?;
        total_samples = total_samples
            .checked_add(u64::from(header.samples_per_frame))
            .ok_or_else(|| CodecError::Unsupported("MP3 sample count overflows".to_string()))?;
        position = next;
    }
    if frames == 0 {
        return Err(CodecError::Decode(
            "MP3 stream contains no complete frames".to_string(),
        ));
    }
    if total_samples > MAX_MP3_PCM_SAMPLES as u64 {
        return Err(CodecError::Unsupported(format!(
            "MP3 stream exceeds the {MAX_MP3_PCM_SAMPLES}-sample limit"
        )));
    }
    let duration_ms = u64::try_from(
        u128::from(total_samples) * 1_000 / u128::from(first_header.sample_rate),
    )
    .ok();
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Mp3);
    info.has_audio = true;
    info.audio_codec = Some("mp3".to_string());
    info.audio_sample_rate = Some(first_header.sample_rate);
    info.audio_channels = Some(first_header.channels);
    info.audio_sample_frames = Some(total_samples);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}
