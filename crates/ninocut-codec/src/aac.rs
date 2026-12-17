//! Native AAC-LC adapter (pure Rust via `rusty_aac`).
//!
//! PCM16 is converted to interleaved f32 in [-1, 1], encoded as raw AAC-LC
//! access units with an AudioSpecificConfig for MP4 `esds`, and decoded back
//! to PCM16. AAC-LC has a 1024-sample encoder priming delay; callers can skip
//! that delay and trim to the original sample count using the MP4 edit list.

use rusty_aac::{
    audio_specific_config_bytes, AacDecoder, AacEncoder, AacEncoderConfig, Error as AacError,
};

use crate::{AudioBuffer, CodecError};

const AAC_FRAME_SAMPLES: usize = 1024;
const MAX_AAC_DECODED_BYTES: u64 = 1024 * 1024 * 1024;

/// Encoded AAC-LC access units and stream metadata.
pub(crate) struct AacEncoded {
    pub packets: Vec<Vec<u8>>,
    pub audio_specific_config: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u16,
    pub priming_samples: u32,
    pub input_samples: u64,
    pub bitrate: u32,
}

fn encode_error(error: AacError) -> CodecError {
    CodecError::Encode(format!("AAC encode failed: {error}"))
}

fn decode_error(error: AacError) -> CodecError {
    CodecError::Decode(format!("AAC decode failed: {error}"))
}

/// Encode a PCM16 buffer as AAC-LC access units.
pub(crate) fn encode_aac(audio: &AudioBuffer, quality: u8) -> Result<AacEncoded, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "AAC quality must be between 1 and 100".to_string(),
        ));
    }
    let bitrate = 32_000u32
        .saturating_add(u32::from(quality).saturating_mul(1_600))
        .clamp(32_000, 256_000);
    encode_aac_with_bitrate(audio, bitrate)
}

/// Encode a PCM16 buffer as AAC-LC access units with an explicit bitrate in
/// bits per second. The supported range is 16..=192 kbps.
pub(crate) fn encode_aac_with_bitrate(
    audio: &AudioBuffer,
    bitrate: u32,
) -> Result<AacEncoded, CodecError> {
    if !(16_000..=192_000).contains(&bitrate) {
        return Err(CodecError::Encode(
            "AAC bitrate must be between 16 and 192 kbps".to_string(),
        ));
    }
    let channels = audio.channels();
    if channels == 0 || channels > 6 {
        return Err(CodecError::Unsupported(
            "native AAC encoding supports 1 to 6 channels".to_string(),
        ));
    }
    let samples = audio.samples();
    if samples.is_empty() {
        return Err(CodecError::InvalidFrame(
            "AAC audio needs at least one sample".to_string(),
        ));
    }
    if samples.len() % usize::from(channels) != 0 {
        return Err(CodecError::InvalidFrame(
            "AAC audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let input_samples = (samples.len() / usize::from(channels)) as u64;
    let interleaved: Vec<f32> = samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect();
    let mut encoder = AacEncoder::new(AacEncoderConfig {
        bitrate_bps: bitrate,
        ..AacEncoderConfig::default()
    });
    encoder
        .push_pcm(&interleaved, channels, audio.sample_rate())
        .map_err(encode_error)?;
    encoder.finish();
    let priming_samples = encoder.priming_samples();
    let _padding_samples = encoder.padding_samples();
    let mut packets = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => {
                if packet.data.is_empty() {
                    return Err(CodecError::Encode(
                        "AAC encoder emitted an empty packet".to_string(),
                    ));
                }
                packets.push(packet.data);
            }
            Err(AacError::Eof) => break,
            Err(AacError::Again) => break,
            Err(error) => return Err(encode_error(error)),
        }
    }
    if packets.is_empty() {
        return Err(CodecError::Encode(
            "AAC encoder produced no access units".to_string(),
        ));
    }
    let audio_specific_config = audio_specific_config_bytes(audio.sample_rate(), channels);
    Ok(AacEncoded {
        packets,
        audio_specific_config,
        sample_rate: audio.sample_rate(),
        channels,
        priming_samples,
        input_samples,
        bitrate,
    })
}

fn write_descriptor_length(out: &mut Vec<u8>, length: usize) {
    let mut bytes = [0u8; 4];
    let mut count = 0usize;
    let mut remaining = length;
    loop {
        bytes[count] = (remaining & 0x7f) as u8;
        remaining >>= 7;
        count += 1;
        if remaining == 0 || count == 4 {
            break;
        }
    }
    for index in (0..count).rev() {
        let mut byte = bytes[index];
        if index != 0 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

fn write_descriptor(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
    out.push(tag);
    write_descriptor_length(out, payload.len());
    out.extend_from_slice(payload);
}

/// Build the `esds` descriptor payload for MP4 `mp4a` sample entries.
pub(crate) fn build_esds(audio_specific_config: &[u8], bitrate: u32) -> Vec<u8> {
    let mut decoder_specific = Vec::new();
    write_descriptor(&mut decoder_specific, 0x05, audio_specific_config);

    let mut decoder_config = Vec::new();
    decoder_config.push(0x40); // MPEG-4 Audio
    decoder_config.push(0x15); // audio stream
    decoder_config.extend_from_slice(&[0, 0, 0]); // bufferSizeDB
    decoder_config.extend_from_slice(&bitrate.to_be_bytes());
    decoder_config.extend_from_slice(&bitrate.to_be_bytes());
    decoder_config.extend_from_slice(&decoder_specific);
    let mut decoder_config_descriptor = Vec::new();
    write_descriptor(&mut decoder_config_descriptor, 0x04, &decoder_config);

    let mut sl_config = Vec::new();
    sl_config.push(0x02);
    let mut sl_config_descriptor = Vec::new();
    write_descriptor(&mut sl_config_descriptor, 0x06, &sl_config);

    let mut es_payload = Vec::new();
    es_payload.extend_from_slice(&[0, 1]); // ES_ID
    es_payload.push(0); // flags
    es_payload.extend_from_slice(&decoder_config_descriptor);
    es_payload.extend_from_slice(&sl_config_descriptor);
    let mut descriptor = Vec::new();
    write_descriptor(&mut descriptor, 0x03, &es_payload);
    descriptor
}

fn parse_descriptor<'a>(
    data: &'a [u8],
    offset: &mut usize,
) -> Result<(u8, &'a [u8]), CodecError> {
    let tag = *data
        .get(*offset)
        .ok_or_else(|| CodecError::Decode("truncated MP4 esds descriptor".to_string()))?;
    *offset += 1;
    let mut length = 0usize;
    let mut count = 0usize;
    loop {
        let byte = *data
            .get(*offset)
            .ok_or_else(|| CodecError::Decode("truncated MP4 esds length".to_string()))?;
        *offset += 1;
        length = length
            .checked_shl(7)
            .map(|value| value | usize::from(byte & 0x7f))
            .ok_or_else(|| CodecError::Decode("MP4 esds length overflows".to_string()))?;
        count += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if count >= 4 {
            return Err(CodecError::Decode(
                "MP4 esds length has more than 4 bytes".to_string(),
            ));
        }
    }
    let end = (*offset)
        .checked_add(length)
        .ok_or_else(|| CodecError::Decode("MP4 esds descriptor overflows".to_string()))?;
    let body = data
        .get(*offset..end)
        .ok_or_else(|| CodecError::Decode("truncated MP4 esds descriptor body".to_string()))?;
    *offset = end;
    Ok((tag, body))
}

/// Extract the AudioSpecificConfig from an `esds` descriptor payload (without
/// the full-box version/flags header).
pub(crate) fn parse_esds_audio_specific_config(payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut offset = 0usize;
    let (tag, es_payload) = parse_descriptor(payload, &mut offset)?;
    if tag != 0x03 {
        return Err(CodecError::Decode(
            "MP4 esds does not start with an ES descriptor".to_string(),
        ));
    }
    if es_payload.len() < 3 {
        return Err(CodecError::Decode("short MP4 ES descriptor".to_string()));
    }
    let flags = es_payload[2];
    let mut inner = 3usize;
    if flags & 0x80 != 0 {
        inner = inner
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 ES descriptor overflows".to_string()))?;
    }
    if flags & 0x40 != 0 {
        let url_length = *es_payload
            .get(inner)
            .ok_or_else(|| CodecError::Decode("truncated MP4 ES URL flag".to_string()))?;
        inner = inner
            .checked_add(1 + usize::from(url_length))
            .ok_or_else(|| CodecError::Decode("MP4 ES URL overflows".to_string()))?;
    }
    if flags & 0x20 != 0 {
        inner = inner
            .checked_add(2)
            .ok_or_else(|| CodecError::Decode("MP4 ES OCR overflows".to_string()))?;
    }
    if inner > es_payload.len() {
        return Err(CodecError::Decode(
            "MP4 ES descriptor flags exceed descriptor length".to_string(),
        ));
    }
    while inner < es_payload.len() {
        let (tag, body) = parse_descriptor(es_payload, &mut inner)?;
        if tag != 0x04 {
            continue;
        }
        if body.len() < 13 {
            return Err(CodecError::Decode(
                "short MP4 DecoderConfigDescriptor".to_string(),
            ));
        }
        let mut nested = 13usize;
        while nested < body.len() {
            let (nested_tag, nested_body) = parse_descriptor(body, &mut nested)?;
            if nested_tag == 0x05 {
                if nested_body.is_empty() {
                    return Err(CodecError::Decode(
                        "empty MP4 AudioSpecificConfig".to_string(),
                    ));
                }
                return Ok(nested_body.to_vec());
            }
        }
    }
    Err(CodecError::Decode(
        "MP4 esds has no AudioSpecificConfig".to_string(),
    ))
}

fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    let scaled = (sample * 32768.0).round();
    scaled.clamp(-32768.0, 32767.0) as i16
}

/// Decode raw AAC access units to PCM16, optionally skipping priming and
/// trimming to the edit-list sample count.
pub(crate) fn decode_aac_samples(
    samples: &[&[u8]],
    audio_specific_config: &[u8],
    skip_samples: usize,
    trim_samples: Option<usize>,
) -> Result<AudioBuffer, CodecError> {
    let mut decoder =
        AacDecoder::with_config_bytes(audio_specific_config).map_err(decode_error)?;
    let mut sample_rate: Option<u32> = None;
    let mut channels: Option<u16> = None;
    let mut pcm: Vec<i16> = Vec::new();
    let mut decoded_frames = 0usize;
    for (index, sample) in samples.iter().enumerate() {
        let decoded = decoder
            .decode(sample, Some((index as i64) * AAC_FRAME_SAMPLES as i64))
            .map_err(decode_error)?;
        if decoded.channels == 0 || decoded.channels > 6 {
            return Err(CodecError::Decode(
                "AAC decoder returned an invalid channel count".to_string(),
            ));
        }
        if decoded.samples.len() % usize::from(decoded.channels) != 0 {
            return Err(CodecError::Decode(
                "AAC decoder returned a partial sample frame".to_string(),
            ));
        }
        match sample_rate {
            Some(expected) if expected != decoded.sample_rate => {
                return Err(CodecError::Decode(
                    "AAC sample rate changed mid-stream".to_string(),
                ));
            }
            None => sample_rate = Some(decoded.sample_rate),
            _ => {}
        }
        match channels {
            Some(expected) if expected != decoded.channels => {
                return Err(CodecError::Decode(
                    "AAC channel count changed mid-stream".to_string(),
                ));
            }
            None => channels = Some(decoded.channels),
            _ => {}
        }
        let new_bytes = (pcm.len() + decoded.samples.len())
            .checked_mul(2)
            .map(|bytes| bytes as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded AAC size overflows".to_string()))?;
        if new_bytes > MAX_AAC_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded AAC audio exceeds the native size budget".to_string(),
            ));
        }
        pcm.extend(decoded.samples.iter().map(|sample| f32_to_i16(*sample)));
        decoded_frames = decoded_frames
            .checked_add(decoded.frames())
            .ok_or_else(|| CodecError::Unsupported("decoded AAC frame count overflows".to_string()))?;
    }
    if pcm.is_empty() {
        return Err(CodecError::Decode(
            "MP4 AAC stream contains no audio frames".to_string(),
        ));
    }
    let channels = channels.ok_or_else(|| CodecError::Decode("AAC channel count missing".to_string()))?;
    let sample_rate = sample_rate.ok_or_else(|| CodecError::Decode("AAC sample rate missing".to_string()))?;
    let skip = skip_samples.saturating_mul(usize::from(channels));
    let mut start = skip.min(pcm.len());
    // Keep the PCM16 buffer aligned to whole interleaved frames.
    let frame_bytes = usize::from(channels);
    if start % frame_bytes != 0 {
        start += frame_bytes - (start % frame_bytes);
    }
    let mut trimmed = pcm[start..].to_vec();
    if let Some(trim_samples) = trim_samples {
        let target = trim_samples.saturating_mul(usize::from(channels));
        if target < trimmed.len() {
            trimmed.truncate(target);
        }
    }
    if trimmed.len() % usize::from(channels) != 0 {
        trimmed.truncate(trimmed.len() - trimmed.len() % usize::from(channels));
    }
    let _ = decoded_frames;
    AudioBuffer::new(sample_rate, channels, trimmed)
}

#[cfg(test)]
mod tests {
    use super::{
        build_esds, decode_aac_samples, encode_aac, parse_esds_audio_specific_config,
    };
    use crate::AudioBuffer;

    #[test]
    fn aac_round_trips_pcm_and_esds() {
        let mut samples = Vec::new();
        for index in 0..4096usize {
            let phase = (index as f32 * 440.0 / 8000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 16000.0).round() as i16);
        }
        let audio = AudioBuffer::new(8000, 1, samples).unwrap();
        let encoded = encode_aac(&audio, 80).unwrap();
        assert!(!encoded.packets.is_empty());
        assert_eq!(encoded.sample_rate, 8000);
        assert_eq!(encoded.channels, 1);
        let esds = build_esds(&encoded.audio_specific_config, encoded.bitrate);
        assert_eq!(
            parse_esds_audio_specific_config(&esds).unwrap(),
            encoded.audio_specific_config
        );
        let sample_refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
        let decoded = decode_aac_samples(
            &sample_refs,
            &encoded.audio_specific_config,
            encoded.priming_samples as usize,
            Some(encoded.input_samples as usize),
        )
        .unwrap();
        assert_eq!(decoded.sample_rate(), 8000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        let energy: f64 = decoded
            .samples()
            .iter()
            .map(|sample| f64::from(*sample).powi(2))
            .sum();
        assert!(energy > 0.0, "decoded AAC must not be silent");
    }

    #[test]
    fn aac_rejects_bad_esds() {
        assert!(parse_esds_audio_specific_config(&[]).is_err());
        assert!(parse_esds_audio_specific_config(&[0x03, 0x80]).is_err());
    }
}