use std::num::{NonZeroU8, NonZeroU32};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, FlacAudio, decode_flac, decode_flac_extended,
    decode_heaac_adts, decode_mp3, decode_ogg, decode_ogg_opus, decode_ogg_stream,
    decode_ogg_streams, decode_ogg_vorbis, encode_flac, encode_flac_extended, encode_heaac_adts,
    encode_mp3, encode_mp3_vbr, encode_ogg_opus, encode_ogg_vorbis, ogg_stream_serials,
    probe_media, probe_path,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-m26-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn tone_audio(channels: u16, frames: usize, sample_rate: u32, amplitude: f32) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let time = index as f32 / sample_rate as f32;
        for channel in 0..channels {
            let frequency = 220.0 + 110.0 * f32::from(channel);
            let sample = (std::f32::consts::TAU * frequency * time).sin() * amplitude;
            samples.push((sample * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

fn rms(audio: &AudioBuffer, channel: usize) -> f64 {
    let channels = usize::from(audio.channels());
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for frame in audio.samples().chunks_exact(channels) {
        let value = f64::from(frame[channel]) / 32_768.0;
        sum += value * value;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt()
    }
}

#[test]
fn vorbis_encode_round_trips_and_probes_public_api() {
    for (channels, sample_rate) in [(1u16, 48_000u32), (2, 44_100), (2, 48_000)] {
        let frames = 8_000usize;
        let audio = tone_audio(channels, frames, sample_rate, 0.4);
        let bytes = encode_ogg_vorbis(&audio, 50).unwrap();
        assert_eq!(
            bytes,
            encode_ogg_vorbis(&audio, 50).unwrap(),
            "Ogg Vorbis encoding must be deterministic"
        );
        let decoded = decode_ogg_vorbis(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), sample_rate);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        assert!(decoded.samples().iter().any(|sample| sample.abs() > 1000));
        assert_eq!(decode_ogg(&bytes).unwrap(), decoded);
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Ogg);
        assert_eq!(info.audio_codec.as_deref(), Some("vorbis"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
    }
}

#[test]
fn vorbis_multichannel_decodes_one_to_eight_channels() {
    for channels in 1u16..=8 {
        let sample_rate = 48_000u32;
        let frames = 2_400usize;
        let rate = NonZeroU32::new(sample_rate).unwrap();
        let channel_count = NonZeroU8::new(channels as u8).unwrap();
        let mut encoder = vorbis_enc::EncoderBuilder::new(rate, channel_count, Vec::<u8>::new())
            .bitrate_management_strategy(vorbis_enc::BitrateManagementStrategy::QualityVbr {
                target_quality: 0.4,
            })
            .stream_serial(0x4e43_0000 + i32::from(channels))
            .build()
            .unwrap();
        let planar: Vec<Vec<f32>> = (0..usize::from(channels))
            .map(|channel| {
                // 6-8 channel Vorbis layouts treat the last channel as LFE,
                // which the encoder low-passes; use a low tone there.
                let frequency = if channels >= 6 && channel + 1 == usize::from(channels) {
                    60.0
                } else {
                    220.0 + 110.0 * channel as f32
                };
                (0..frames)
                    .map(|index| {
                        let time = index as f32 / sample_rate as f32;
                        (std::f32::consts::TAU * frequency * time).sin() * 0.35
                    })
                    .collect()
            })
            .collect();
        encoder.encode_audio_block(planar.iter()).unwrap();
        let bytes: Vec<u8> = encoder.finish().unwrap();
        let decoded = decode_ogg_vorbis(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), sample_rate);
        assert_eq!(decoded.channels(), channels, "channel count for {channels} channels");
        assert_eq!(
            decoded.samples().len(),
            frames * usize::from(channels),
            "gapless frames for {channels} channels"
        );
        assert_eq!(decode_ogg(&bytes).unwrap(), decoded);
        for channel in 0..usize::from(channels) {
            let level = rms(&decoded, channel);
            assert!(
                level > 0.05,
                "channel {channel} of {channels} decoded too quiet: {level}"
            );
        }
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Ogg);
        assert_eq!(info.audio_codec.as_deref(), Some("vorbis"));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
    }
}

#[test]
fn opus_multichannel_round_trips_public_api() {
    for channels in 3u16..=8 {
        let audio = tone_audio(channels, 1_920, 48_000, 0.3);
        let bytes = encode_ogg_opus(&audio, 70).unwrap();
        assert_eq!(bytes, encode_ogg_opus(&audio, 70).unwrap());
        let decoded = decode_ogg_opus(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        assert!(decoded.samples().iter().any(|sample| sample.abs() > 1000));
        assert_eq!(decode_ogg(&bytes).unwrap(), decoded);
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Ogg);
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(1_920));
    }
}

#[test]
fn ogg_multistream_public_api_routes_streams_and_serials() {
    let first_audio = tone_audio(1, 1_920, 48_000, 0.3);
    let second_audio = tone_audio(2, 1_440, 48_000, 0.3);
    let first = encode_ogg_opus(&first_audio, 60).unwrap();
    let second = encode_ogg_vorbis(&second_audio, 50).unwrap();
    // Pull one stream's pages out and change its serial by re-encoding bytes is
    // not needed: Opus and Vorbis streams already use distinct fixed serials
    // only when one is rewritten; instead build a chained/multiplexed file by
    // interleaving pages with the same serial? Both encoders use the fixed
    // serial, so rewrite the second stream's serial via a tiny page walker.
    let second = rewrite_page_serial(&second, 0x5151_5151);
    let multiplexed = interleave_ogg_pages(&[first.clone(), second]);
    let serials = ogg_stream_serials(&multiplexed).unwrap();
    assert_eq!(serials.len(), 2);
    let streams = decode_ogg_streams(&multiplexed).unwrap();
    assert_eq!(streams.len(), 2);
    assert_eq!(streams[0].channels(), 1);
    assert_eq!(streams[0].samples().len(), 1_920);
    assert_eq!(streams[1].channels(), 2);
    assert_eq!(streams[1].samples().len(), 1_440 * 2);
    assert_eq!(
        decode_ogg_stream(&multiplexed, serials[1]).unwrap(),
        streams[1]
    );
    assert!(matches!(
        decode_ogg(&multiplexed).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

fn ogg_crc(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn page_crc(page: &[u8]) -> u32 {
    let crc = ogg_crc(0, &page[..22]);
    let crc = ogg_crc(crc, &[0, 0, 0, 0]);
    ogg_crc(crc, &page[26..])
}

fn split_page_slices(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut pages = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        assert_eq!(&bytes[offset..offset + 4], b"OggS");
        let segment_count = usize::from(bytes[offset + 26]);
        let mut body_len = 0usize;
        for &segment in &bytes[offset + 27..offset + 27 + segment_count] {
            body_len += usize::from(segment);
        }
        let total = 27 + segment_count + body_len;
        pages.push((offset, total));
        offset += total;
    }
    pages
}

fn rewrite_page_serial(bytes: &[u8], serial: u32) -> Vec<u8> {
    let mut output = bytes.to_vec();
    for (offset, total) in split_page_slices(&output) {
        output[offset + 14..offset + 18].copy_from_slice(&serial.to_le_bytes());
        let crc = page_crc(&output[offset..offset + total]);
        output[offset + 22..offset + 26].copy_from_slice(&crc.to_le_bytes());
    }
    output
}

fn interleave_ogg_pages(streams: &[Vec<u8>]) -> Vec<u8> {
    let page_lists: Vec<Vec<Vec<u8>>> = streams
        .iter()
        .map(|bytes| {
            split_page_slices(bytes)
                .into_iter()
                .map(|(offset, total)| bytes[offset..offset + total].to_vec())
                .collect()
        })
        .collect();
    let max_pages = page_lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut output = Vec::new();
    for index in 0..max_pages {
        for pages in &page_lists {
            if let Some(page) = pages.get(index) {
                output.extend_from_slice(page);
            }
        }
    }
    output
}

#[test]
fn heaac_adts_round_trips_mono_and_stereo() {
    for (channels, sample_rate, bitrate) in [
        (1u16, 44_100u32, 32u32),
        (2, 44_100, 64),
        (1, 48_000, 32),
        (2, 48_000, 64),
    ] {
        let frames = sample_rate as usize / 4;
        let audio = tone_audio(channels, frames, sample_rate, 0.4);
        let bytes = encode_heaac_adts(&audio, bitrate).unwrap();
        assert_eq!(
            bytes,
            encode_heaac_adts(&audio, bitrate).unwrap(),
            "HE-AAC ADTS encoding must be deterministic"
        );
        assert_eq!(bytes[0], 0xff);
        assert_eq!(bytes[1] & 0xf6, 0xf0, "ADTS sync and zero layer");

        let decoded = decode_heaac_adts(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), sample_rate, "SBR output rate");
        assert_eq!(decoded.channels(), channels);
        let decoded_frames = decoded.samples().len() / usize::from(channels);
        assert!(
            decoded_frames >= frames && decoded_frames <= frames + 5 * 2048,
            "decoded HE-AAC frames {decoded_frames} out of range for input {frames}"
        );
        for channel in 0..usize::from(channels) {
            let level = rms(&decoded, channel);
            assert!(
                level > 0.04,
                "HE-AAC channel {channel} RMS too low: {level}"
            );
        }
        assert_eq!(decode_heaac_adts(&bytes).unwrap(), decoded);

        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::AacAdts);
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate / 2));
        assert_eq!(info.audio_channels, Some(channels));
        assert!(info.audio_sample_frames.unwrap() > 0);
        assert!(info.audio_duration_ms.unwrap() > 0);
    }
}

#[test]
fn heaac_adts_rejects_invalid_inputs_and_malformed_streams() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    assert_eq!(
        encode_heaac_adts(&empty, 32).unwrap_err().code(),
        "invalid_frame"
    );
    let mono = tone_audio(1, 4_096, 44_100, 0.4);
    let three = tone_audio(3, 2_048, 44_100, 0.4);
    assert!(matches!(
        encode_heaac_adts(&three, 64).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let odd_rate = AudioBuffer::new(44_101, 1, mono.samples().to_vec()).unwrap();
    assert!(matches!(
        encode_heaac_adts(&odd_rate, 32).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    for bitrate in [0u32, 7, 193] {
        assert!(matches!(
            encode_heaac_adts(&mono, bitrate).unwrap_err(),
            CodecError::Encode(_)
        ));
    }
    assert!(matches!(
        decode_heaac_adts(b"").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_heaac_adts(b"not an adts stream").unwrap_err(),
        CodecError::Decode(_)
    ));
    let valid = encode_heaac_adts(&mono, 32).unwrap();
    assert!(matches!(
        decode_heaac_adts(&valid[..valid.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut trailing = valid.clone();
    trailing.extend_from_slice(&[1, 2, 3]);
    assert!(matches!(
        decode_heaac_adts(&trailing).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut corrupt = valid.clone();
    corrupt[0] = 0;
    assert!(matches!(
        decode_heaac_adts(&corrupt).unwrap_err(),
        CodecError::Decode(_)
    ));

    let directory = temp_dir("adts");
    let path = directory.join("tone.aac");
    std::fs::write(&path, &valid).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::AacAdts);
    std::fs::remove_dir_all(directory).unwrap();
}

fn synthetic_flac_audio(
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u8,
    frames: usize,
) -> FlacAudio {
    let (min_sample, max_sample) = match bits_per_sample {
        8 => (-128i32, 127i32),
        16 => (-32_768, 32_767),
        _ => (-8_388_608, 8_388_607),
    };
    let span = i64::from(max_sample) - i64::from(min_sample) + 1;
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            if frame == 0 && channel == 0 {
                samples.push(min_sample);
            } else if frame == 1 && channel == 0 {
                samples.push(max_sample);
            } else {
                let mixed = (frame as i64 * 73 + channel as i64 * 29 + 11) % span;
                samples.push((i64::from(min_sample) + mixed) as i32);
            }
        }
    }
    FlacAudio {
        sample_rate,
        channels,
        bits_per_sample,
        samples_interleaved_i32: samples,
    }
}

#[test]
fn flac_extended_round_trips_exactly_across_formats() {
    let cases = [
        (1u16, 8_000u32, 8u8, 300usize),
        (2, 44_100, 8, 257),
        (1, 44_100, 16, 513),
        (2, 96_000, 16, 300),
        (3, 88_200, 24, 257),
        (6, 96_000, 24, 300),
        (8, 48_000, 24, 333),
        (2, 192_000, 24, 200),
        (8, 192_000, 16, 180),
    ];
    for (channels, sample_rate, bits, frames) in cases {
        let audio = synthetic_flac_audio(channels, sample_rate, bits, frames);
        let bytes = encode_flac_extended(&audio).unwrap();
        assert_eq!(
            bytes,
            encode_flac_extended(&audio).unwrap(),
            "FLAC extended encoding must be deterministic"
        );
        assert!(bytes.starts_with(b"fLaC"));
        let decoded = decode_flac_extended(&bytes).unwrap();
        assert_eq!(decoded, audio, "FLAC {bits}-bit {channels}ch {sample_rate}Hz");
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Flac);
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
    }

    // Existing PCM16 wrapper stays compatible for mono/stereo 16-bit.
    let wrapper_audio = tone_audio(2, 512, 44_100, 0.3);
    let wrapper_bytes = encode_flac(&wrapper_audio).unwrap();
    assert_eq!(decode_flac(&wrapper_bytes).unwrap(), wrapper_audio);
    // Extended streams outside the legacy wrapper profile are decoded by the
    // extended API and rejected by the legacy wrapper.
    let wide = synthetic_flac_audio(6, 96_000, 24, 128);
    let wide_bytes = encode_flac_extended(&wide).unwrap();
    assert!(matches!(
        decode_flac(&wide_bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn flac_extended_rejects_invalid_and_malformed_inputs() {
    let mut empty = synthetic_flac_audio(2, 44_100, 16, 4);
    empty.samples_interleaved_i32.clear();
    assert!(matches!(
        encode_flac_extended(&empty).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let mut partial = synthetic_flac_audio(2, 44_100, 16, 4);
    partial.samples_interleaved_i32.pop();
    assert!(matches!(
        encode_flac_extended(&partial).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let mut out_of_range = synthetic_flac_audio(1, 44_100, 8, 4);
    out_of_range.samples_interleaved_i32[1] = 128;
    assert!(matches!(
        encode_flac_extended(&out_of_range).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let mut bad_bits = synthetic_flac_audio(1, 44_100, 16, 4);
    bad_bits.bits_per_sample = 12;
    assert!(matches!(
        encode_flac_extended(&bad_bits).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut bad_channels = synthetic_flac_audio(1, 44_100, 16, 4);
    bad_channels.channels = 9;
    assert!(matches!(
        encode_flac_extended(&bad_channels).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut low_rate = synthetic_flac_audio(1, 44_100, 16, 4);
    low_rate.sample_rate = 7_999;
    assert!(matches!(
        encode_flac_extended(&low_rate).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut high_rate = synthetic_flac_audio(1, 44_100, 16, 4);
    high_rate.sample_rate = 192_001;
    assert!(matches!(
        encode_flac_extended(&high_rate).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    assert!(matches!(
        decode_flac_extended(b"").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_flac_extended(b"not a flac stream").unwrap_err(),
        CodecError::Decode(_)
    ));
    let valid = encode_flac_extended(&synthetic_flac_audio(2, 44_100, 24, 200)).unwrap();
    assert!(matches!(
        decode_flac_extended(&valid[..valid.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));
}

fn dynamic_mp3_audio(channels: u16, sample_rate: u32, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    let mut state = 0x1234_5678u32;
    for frame in 0..frames {
        let silent = frame < frames / 2;
        for channel in 0..channels {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((state >> 9) as f32 / (1u32 << 23) as f32 - 0.5) * 0.8;
            let time = frame as f32 / sample_rate as f32;
            let frequency = if channel == 0 { 440.0 } else { 880.0 };
            let tone = (std::f32::consts::TAU * frequency * time).sin() * 0.3;
            let value = if silent {
                0.0
            } else {
                ((tone + noise) * 0.7 * 16_000.0).round()
            };
            samples.push(value.clamp(-32_768.0, 32_767.0) as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

fn mp3_frame_bitrate_indices(bytes: &[u8]) -> Vec<(u8, usize)> {
    let mut frames = Vec::new();
    let mut position = 0usize;
    while position + 4 <= bytes.len() {
        assert_eq!(bytes[position], 0xff);
        assert_eq!(bytes[position + 1] & 0xe0, 0xe0);
        let version_bits = (bytes[position + 1] >> 3) & 0x03;
        let layer_bits = (bytes[position + 1] >> 1) & 0x03;
        assert_eq!(layer_bits, 1, "MPEG Layer III");
        let bitrate_index = (bytes[position + 2] >> 4) & 0x0f;
        assert_ne!(bitrate_index, 0);
        assert_ne!(bitrate_index, 15);
        let sample_rate_index = (bytes[position + 2] >> 2) & 0x03;
        let padding = (bytes[position + 2] >> 1) & 0x01;
        let (bitrate_kbps, sample_rate, coefficient) = match version_bits {
            0x03 => {
                const BITRATES: [u32; 16] = [
                    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
                ];
                const RATES: [u32; 3] = [44_100, 48_000, 32_000];
                (BITRATES[usize::from(bitrate_index)], RATES[usize::from(sample_rate_index)], 144u64)
            }
            0x02 | 0x00 => {
                const BITRATES: [u32; 16] = [
                    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
                ];
                let rates = if version_bits == 0x02 {
                    [22_050, 24_000, 16_000]
                } else {
                    [11_025, 12_000, 8_000]
                };
                (BITRATES[usize::from(bitrate_index)], rates[usize::from(sample_rate_index)], 72u64)
            }
            _ => panic!("bad MPEG version"),
        };
        let frame_len = (coefficient * u64::from(bitrate_kbps) * 1000 / u64::from(sample_rate)
            + u64::from(padding)) as usize;
        frames.push((bitrate_index, frame_len));
        position += frame_len;
    }
    assert_eq!(position, bytes.len(), "frame walk must end at end of stream");
    frames
}

#[test]
fn mp3_vbr_and_gapless_round_trips() {
    for (channels, sample_rate) in [(1u16, 44_100u32), (2, 44_100), (1, 48_000), (2, 48_000), (1, 22_050)] {
        let frames = 14_000usize;
        let audio = dynamic_mp3_audio(channels, sample_rate, frames);
        let first = encode_mp3_vbr(&audio, 2).unwrap();
        let second = encode_mp3_vbr(&audio, 2).unwrap();
        assert_eq!(first, second, "MP3 VBR must be deterministic");
        let parsed = mp3_frame_bitrate_indices(&first);
        assert!(parsed.len() >= 3);
        let unique: std::collections::BTreeSet<u8> =
            parsed.iter().skip(1).map(|&(index, _)| index).collect();
        assert!(
            unique.len() > 1,
            "MP3 VBR should vary bitrate indices, got {unique:?}"
        );
        let decoded = decode_mp3(&first).unwrap();
        assert_eq!(decoded.sample_rate(), sample_rate);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(
            decoded.samples().len(),
            audio.samples().len(),
            "MP3 VBR gapless decode must restore exact input sample count"
        );
        assert!(decoded.samples().iter().any(|sample| sample.abs() > 1_000));
        let info = probe_media(&first).unwrap();
        assert_eq!(info.container, ContainerFormat::Mp3);
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        let via_auto = decode_mp3(&first).unwrap();
        assert_eq!(via_auto, decoded);
    }

    // CBR gapless and leading ID3v2 handling.
    let audio = dynamic_mp3_audio(2, 48_000, 12_000);
    let cbr = encode_mp3(&audio, 192).unwrap();
    let decoded_cbr = decode_mp3(&cbr).unwrap();
    assert_eq!(decoded_cbr.samples().len(), audio.samples().len());
    let mut tagged = Vec::new();
    tagged.extend_from_slice(b"ID3");
    tagged.extend_from_slice(&[4, 0, 0]);
    tagged.extend_from_slice(&[0, 0, 0, 16]);
    tagged.extend_from_slice(&[0u8; 16]);
    tagged.extend_from_slice(&cbr);
    assert_eq!(decode_mp3(&tagged).unwrap(), decoded_cbr);
    let info_tagged = probe_media(&tagged).unwrap();
    let info_plain = probe_media(&cbr).unwrap();
    assert_eq!(info_tagged.audio_sample_frames, info_plain.audio_sample_frames);

    let mono = dynamic_mp3_audio(1, 44_100, 2_000);
    assert!(matches!(
        encode_mp3_vbr(&mono, 10).unwrap_err(),
        CodecError::Encode(_)
    ));
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    assert!(matches!(
        encode_mp3_vbr(&empty, 2).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let three = tone_audio(3, 1_000, 44_100, 0.3);
    assert!(matches!(
        encode_mp3_vbr(&three, 2).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        decode_mp3(b"not an mp3 stream").unwrap_err(),
        CodecError::Decode(_)
    ));
    let vbr = encode_mp3_vbr(&mono, 2).unwrap();
    assert!(matches!(
        decode_mp3(&vbr[..3]).unwrap_err(),
        CodecError::Decode(_)
    ));
}
