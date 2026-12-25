//! MP3 encoding/decoding on top of the pure-Rust `rusty_mp3` crate.
//!
//! Encoding writes a LAME-style Info (CBR) / Xing (VBR) tag frame with the
//! encoder delay and end padding. Decoding detects that tag and trims the
//! decoder output back to the presented samples; streams without a valid tag
//! are returned untrimmed, preserving the historical behavior for arbitrary
//! MP3 input.

use crate::{AudioBuffer, CodecError};

const MAX_MP3_CODED_BYTES: usize = 256 * 1024 * 1024;
const MAX_MP3_PCM_SAMPLES: usize = 64_000_000;
const MIN_MP3_BITRATE_KBPS: u32 = 32;
const MAX_MP3_BITRATE_KBPS: u32 = 320;
/// FFmpeg's and LAME's decoder delay (528 synthesis + 1).
const MP3_DECODER_DELAY: usize = 529;
/// Highest LAME-style VBR quality index (0 = best ..= 9 = smallest).
const MAX_MP3_VBR_QUALITY: u8 = 9;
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

fn validate_mp3_encode_input(audio: &AudioBuffer) -> Result<(), CodecError> {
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
    if audio.samples().len() > MAX_MP3_PCM_SAMPLES {
        return Err(CodecError::Unsupported(format!(
            "MP3 input exceeds the {MAX_MP3_PCM_SAMPLES}-sample limit"
        )));
    }
    Ok(())
}

fn encode_mp3_with_config(
    audio: &AudioBuffer,
    config: rusty_mp3::Mp3EncoderConfig,
) -> Result<Vec<u8>, CodecError> {
    let mut encoder = rusty_mp3::Mp3Encoder::new(config);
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

/// Encode PCM16 audio as MP3 (MPEG Layer III, CBR).
///
/// Supports mono and stereo at the nine MPEG Layer III sample rates (8000,
/// 11025, 12000, 16000, 22050, 24000, 32000, 44100, and 48000 Hz) and a CBR
/// bitrate of 32 through 320 kbps. The encoder snaps the requested bitrate to
/// the nearest legal bitrate for the stream's MPEG version (MPEG-2/2.5 cap at
/// 160 kbps), emits a leading LAME/Info tag frame with encoder delay and end
/// padding, and is deterministic for the same input. [`decode_mp3`] trims that
/// tag back to the input sample count. Empty input returns `InvalidFrame`;
/// unsupported rates, channel counts, bitrates, or size caps return
/// `Unsupported`.
pub fn encode_mp3(audio: &AudioBuffer, bitrate_kbps: u32) -> Result<Vec<u8>, CodecError> {
    validate_mp3_encode_input(audio)?;
    if !(MIN_MP3_BITRATE_KBPS..=MAX_MP3_BITRATE_KBPS).contains(&bitrate_kbps) {
        return Err(CodecError::Unsupported(format!(
            "MP3 bitrate must be {MIN_MP3_BITRATE_KBPS}..={MAX_MP3_BITRATE_KBPS} kbps"
        )));
    }
    encode_mp3_with_config(
        audio,
        rusty_mp3::Mp3EncoderConfig {
            bitrate_kbps,
            vbr_quality: None,
        },
    )
}

/// Encode PCM16 audio as MP3 (MPEG Layer III, VBR).
///
/// `quality` is a LAME-style VBR quality index in `0..=9` (0 = best/highest
/// bitrate, 9 = smallest), mapped through `rusty_mp3::vbr_quality_index`.
/// Supports the same mono/stereo sample rates and size caps as [`encode_mp3`].
/// The encoder chooses per-frame bitrates and writes a leading Xing/LAME tag
/// frame with encoder delay and end padding, so [`decode_mp3`] trims back to
/// the input sample count. Output is deterministic. Empty input returns
/// `InvalidFrame`; unsupported formats return `Unsupported`; a quality index
/// above 9 returns `Encode`.
pub fn encode_mp3_vbr(audio: &AudioBuffer, quality: u8) -> Result<Vec<u8>, CodecError> {
    validate_mp3_encode_input(audio)?;
    if quality > MAX_MP3_VBR_QUALITY {
        return Err(CodecError::Encode(format!(
            "MP3 VBR quality must be between 0 and {MAX_MP3_VBR_QUALITY}"
        )));
    }
    encode_mp3_with_config(
        audio,
        rusty_mp3::Mp3EncoderConfig {
            bitrate_kbps: 0,
            vbr_quality: Some(rusty_mp3::vbr_quality_index(f32::from(quality))),
        },
    )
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
/// 32768` and clamping to the PCM16 range. When the stream starts with a
/// LAME/Info/Xing tag frame carrying valid delay/padding fields (as written by
/// [`encode_mp3`] and [`encode_mp3_vbr`]), the decoded samples are trimmed to
/// the gapless presented range by skipping the `encoder delay + 529` decoder
/// delay samples and removing the trailing end padding. Streams without a
/// valid LAME tag are returned untrimmed. Input bytes and output samples are
/// bounded; streams without decodable frames, format changes between frames,
/// or malformed input return `CodecError::Decode`, while size caps return
/// `CodecError::Unsupported`.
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
    let mut decoded_frames = 0usize;
    let mut samples_per_frame: Option<usize> = None;
    let mut consistent_frame_size = true;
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
                let frame_samples = frame.samples.len() / usize::from(frame.channels);
                match samples_per_frame {
                    Some(expected) if expected != frame_samples => consistent_frame_size = false,
                    None => samples_per_frame = Some(frame_samples),
                    _ => {}
                }
                decoded_frames = decoded_frames
                    .checked_add(1)
                    .ok_or_else(|| CodecError::Unsupported("MP3 frame count overflows".to_string()))?;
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
    let channels_usize = usize::from(channels);
    let total_frames = samples.len() / channels_usize;
    if let (Some(tag), Some(spf)) = (
        parse_lame_gapless_tag(bytes).ok().flatten(),
        samples_per_frame,
    ) {
        if consistent_frame_size {
            let tag_frames = tag.frames as usize;
            if tag_frames > 0
                && decoded_frames == tag_frames.saturating_add(1)
                && total_frames == decoded_frames.saturating_mul(spf)
            {
                let audio_total = tag_frames.saturating_mul(spf);
                let delay = usize::from(tag.delay);
                let padding = usize::from(tag.padding);
                let keep = audio_total
                    .checked_sub(delay)
                    .and_then(|value| value.checked_sub(padding));
                let start = spf
                    .checked_add(delay)
                    .and_then(|value| value.checked_add(MP3_DECODER_DELAY));
                if let (Some(keep), Some(start)) = (keep, start) {
                    if keep > 0 && start >= spf && start <= total_frames && keep <= total_frames - start {
                        let start_samples = start.saturating_mul(channels_usize);
                        let end_samples = start
                            .saturating_add(keep)
                            .saturating_mul(channels_usize);
                        if end_samples <= samples.len() && start_samples <= end_samples {
                            trim_samples_in_place(&mut samples, start_samples, end_samples);
                        }
                    }
                }
            }
        }
    }
    AudioBuffer::new(sample_rate, channels, samples)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn trim_samples_in_place(samples: &mut Vec<i16>, start_samples: usize, end_samples: usize) {
    let kept_samples = end_samples - start_samples;
    samples.copy_within(start_samples..end_samples, 0);
    samples.truncate(kept_samples);
}

#[derive(Clone, Copy)]
struct Mp3FrameHeader {
    frame_len: usize,
    sample_rate: u32,
    channels: u16,
    samples_per_frame: u32,
    version_bits: u8,
    side_info_len: usize,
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
    let side_info_len = if mpeg1 {
        if channels == 1 { 17 } else { 32 }
    } else if channels == 1 {
        9
    } else {
        17
    };
    Some(Mp3FrameHeader {
        frame_len,
        sample_rate,
        channels,
        samples_per_frame,
        version_bits,
        side_info_len,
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

fn find_first_mp3_frame(bytes: &[u8], tag_len: usize) -> Option<(usize, Mp3FrameHeader)> {
    let scan_limit = tag_len.saturating_add(64 * 1024).min(bytes.len());
    let mut position = tag_len;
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
                return Some((position, header));
            }
        }
        position = position.saturating_add(1);
    }
    None
}

#[derive(Clone, Copy, Debug)]
struct LameGaplessTag {
    frames: u32,
    delay: u16,
    padding: u16,
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Parse the leading LAME/Info/Xing tag frame's gapless fields, if present.
fn parse_lame_gapless_tag(bytes: &[u8]) -> Result<Option<LameGaplessTag>, CodecError> {
    let tag_len = skip_id3v2(bytes)?;
    let Some((position, header)) = find_first_mp3_frame(bytes, tag_len) else {
        return Ok(None);
    };
    let Some(frame_end) = position.checked_add(header.frame_len) else {
        return Ok(None);
    };
    let Some(frame) = bytes.get(position..frame_end) else {
        return Ok(None);
    };
    let Some(marker_offset) = 4usize.checked_add(header.side_info_len) else {
        return Ok(None);
    };
    let Some(marker_end) = marker_offset.checked_add(8) else {
        return Ok(None);
    };
    if marker_end > frame.len() {
        return Ok(None);
    }
    let marker = &frame[marker_offset..marker_offset + 4];
    if marker != b"Xing" && marker != b"Info" {
        return Ok(None);
    }
    let flags = read_be_u32(frame, marker_offset + 4).unwrap_or(0);
    let mut cursor = marker_end;
    let frames = if flags & 0x01 != 0 {
        let Some(value) = read_be_u32(frame, cursor) else {
            return Ok(None);
        };
        cursor = cursor.saturating_add(4);
        Some(value)
    } else {
        None
    };
    if flags & 0x02 != 0 {
        cursor = cursor.saturating_add(4);
    }
    if flags & 0x04 != 0 {
        cursor = cursor.saturating_add(100);
    }
    if flags & 0x08 != 0 {
        cursor = cursor.saturating_add(4);
    }
    let Some(frames) = frames else {
        return Ok(None);
    };
    let Some(lame_end) = cursor.checked_add(36) else {
        return Ok(None);
    };
    if lame_end > frame.len() {
        return Ok(None);
    }
    let Some(lame_marker) = frame.get(cursor..cursor + 4) else {
        return Ok(None);
    };
    if lame_marker != b"LAME" && lame_marker != b"Lavf" && lame_marker != b"Lavc" {
        return Ok(None);
    }
    let delay_padding_offset = cursor + 21;
    let Some(delay_padding) = frame.get(delay_padding_offset..delay_padding_offset + 3) else {
        return Ok(None);
    };
    let packed = (u32::from(delay_padding[0]) << 16)
        | (u32::from(delay_padding[1]) << 8)
        | u32::from(delay_padding[2]);
    Ok(Some(LameGaplessTag {
        frames,
        delay: (packed >> 12) as u16,
        padding: (packed & 0x0fff) as u16,
    }))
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
    let (first_position, first_header) = find_first_mp3_frame(bytes, tag_len).ok_or_else(|| {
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
    let mut presented_samples = total_samples;
    if let Some(tag) = parse_lame_gapless_tag(bytes).ok().flatten() {
        if u64::from(tag.frames)
            .checked_add(1)
            .is_some_and(|expected| expected == frames)
        {
            let audio_total = u64::from(tag.frames)
                .checked_mul(u64::from(first_header.samples_per_frame));
            if let Some(audio_total) = audio_total {
                let trim = u64::from(tag.delay).saturating_add(u64::from(tag.padding));
                if let Some(keep) = audio_total.checked_sub(trim) {
                    if keep > 0 {
                        presented_samples = keep;
                    }
                }
            }
        }
    }
    if presented_samples > MAX_MP3_PCM_SAMPLES as u64 {
        return Err(CodecError::Unsupported(format!(
            "MP3 stream exceeds the {MAX_MP3_PCM_SAMPLES}-sample limit"
        )));
    }
    let duration_ms = u64::try_from(
        u128::from(presented_samples) * 1_000 / u128::from(first_header.sample_rate),
    )
    .ok();
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Mp3);
    info.has_audio = true;
    info.audio_codec = Some("mp3".to_string());
    info.audio_sample_rate = Some(first_header.sample_rate);
    info.audio_channels = Some(first_header.channels);
    info.audio_sample_frames = Some(presented_samples);
    info.audio_duration_ms = duration_ms;
    info.duration_ms = duration_ms;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::{
        decode_mp3, encode_mp3, encode_mp3_vbr, parse_lame_gapless_tag, parse_mp3_frame_header,
        trim_samples_in_place,
    };
    use crate::AudioBuffer;

    fn dynamic_audio(channels: u16, sample_rate: u32, frames: usize) -> AudioBuffer {
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        let mut state = 0x1234_5678u32;
        for index in 0..frames {
            let silent = index < frames / 2;
            for channel in 0..channels {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((state >> 9) as f32 / (1u32 << 23) as f32 - 0.5) * 0.8;
                let time = index as f32 / sample_rate as f32;
                let frequency = if channel == 0 { 440.0 } else { 880.0 };
                let tone = (std::f32::consts::TAU * frequency * time).sin() * 0.3;
                let value = if silent {
                    0.0
                } else {
                    ((tone + noise) * 16_000.0).round()
                };
                samples.push(value.clamp(-32_768.0, 32_767.0) as i16);
            }
        }
        AudioBuffer::new(sample_rate, channels, samples).unwrap()
    }

    fn bitrate_indices(mp3: &[u8]) -> Vec<u8> {
        let mut indices = Vec::new();
        let mut position = 0usize;
        while position + 4 <= mp3.len() {
            let header = parse_mp3_frame_header(mp3, position).expect("valid frame");
            indices.push((mp3[position + 2] >> 4) & 0x0f);
            position += header.frame_len;
        }
        assert_eq!(position, mp3.len());
        indices
    }

    #[test]
    fn vbr_encodes_varying_frame_bitrates_and_trims_gapless() {
        for (channels, rate) in [(1u16, 44_100u32), (2, 44_100), (2, 48_000), (1, 22_050)] {
            let frames = 18_000usize;
            let audio = dynamic_audio(channels, rate, frames);
            let first = encode_mp3_vbr(&audio, 3).unwrap();
            let second = encode_mp3_vbr(&audio, 3).unwrap();
            assert_eq!(first, second, "MP3 VBR must be deterministic");
            let tag = parse_lame_gapless_tag(&first).unwrap().expect("LAME tag");
            assert!(tag.frames > 0);
            let indices = bitrate_indices(&first);
            // The tag frame plus audio frames.
            assert_eq!(indices.len(), tag.frames as usize + 1);
            let unique: std::collections::BTreeSet<u8> = indices[1..].iter().copied().collect();
            assert!(unique.len() > 1, "VBR frames should vary bitrate index: {unique:?}");
            let decoded = decode_mp3(&first).unwrap();
            assert_eq!(decoded.sample_rate(), rate);
            assert_eq!(decoded.channels(), channels);
            assert_eq!(
                decoded.samples().len(),
                audio.samples().len(),
                "gapless decode must restore the input sample count"
            );
        }
    }

    #[test]
    fn cbr_gapless_decode_keeps_exact_sample_count() {
        for (channels, rate) in [(1u16, 44_100u32), (2, 48_000)] {
            let audio = dynamic_audio(channels, rate, 12_000);
            let bytes = encode_mp3(&audio, 128).unwrap();
            let decoded = decode_mp3(&bytes).unwrap();
            assert_eq!(decoded.samples().len(), audio.samples().len());
            let tag = parse_lame_gapless_tag(&bytes).unwrap().unwrap();
            assert_eq!(
                (channels, rate),
                (decoded.channels(), decoded.sample_rate())
            );
            assert!(u64::from(tag.frames) * if rate >= 32_000 { 1152 } else { 576 } >= u64::from(tag.delay) + u64::from(tag.padding));
        }
    }

    #[test]
    fn in_place_trim_matches_slice_semantics_for_edge_cases() {
        let original = [10i16, 11, 12, 13, 14, 15];
        for (start, end) in [
            (0usize, 0usize),
            (0, 6),
            (6, 6),
            (2, 2),
            (0, 3),
            (3, 6),
            (2, 5),
            (1, 4),
            (5, 5),
        ] {
            let mut samples = original.to_vec();
            trim_samples_in_place(&mut samples, start, end);
            assert_eq!(
                samples,
                original[start..end].to_vec(),
                "trim range {start}..{end}"
            );
        }
    }
}
