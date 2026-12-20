//! M35 public-API coverage for Ogg FLAC mapping version 1.0.

use ninocut_codec::{
    AudioBuffer, ContainerFormat, FlacAudio, decode_ogg, decode_ogg_flac,
    decode_ogg_flac_extended, decode_ogg_flac_stream_extended, encode_ogg_flac,
    encode_ogg_flac_extended, encode_ogg_opus, ogg_stream_serials, probe_media, probe_ogg_flac,
};

fn tone_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            let index = frame * usize::from(channels) + channel;
            let value = ((index as f32 * 0.043).sin() * 12_345.0).round() as i32
                + ((frame as i32 * 31 + channel as i32 * 17) % 97)
                - 48;
            samples.push(value.clamp(-32768, 32767) as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).expect("valid audio buffer")
}

#[test]
fn ogg_flac_pcm16_roundtrips_deterministically_and_probes() {
    for (sample_rate, channels, frames) in [
        (44_100u32, 1u16, 10usize),
        (44_100, 2, 2_205),
        (48_000, 1, 9_000),
        (48_000, 2, 12_000),
        (8_000, 2, 800),
        (96_000, 2, 6_000),
    ] {
        let audio = tone_audio(sample_rate, channels, frames);
        let first = encode_ogg_flac(&audio).expect("encode ogg flac");
        let second = encode_ogg_flac(&audio).expect("encode ogg flac again");
        assert_eq!(first, second);
        assert!(first.starts_with(b"OggS"));
        assert_eq!(first[28], 0x7f);
        assert_eq!(&first[29..33], b"FLAC");
        assert_eq!(&first[33..35], &[1, 0]);
        assert_eq!(&first[37..41], b"fLaC");

        let decoded = decode_ogg_flac(&first).expect("decode ogg flac");
        assert_eq!(decoded, audio);
        let generic = decode_ogg(&first).expect("generic ogg decode");
        assert_eq!(generic, audio);
        let extended = decode_ogg_flac_extended(&first).expect("extended decode");
        assert_eq!(extended.sample_rate, sample_rate);
        assert_eq!(extended.channels, channels);
        assert_eq!(extended.bits_per_sample, 16);
        let serials = ogg_stream_serials(&first).expect("serials");
        assert_eq!(serials.len(), 1);
        let selected =
            decode_ogg_flac_stream_extended(&first, serials[0]).expect("selected stream");
        assert_eq!(selected, extended);

        let info = probe_media(&first).expect("probe media");
        assert_eq!(info.container, ContainerFormat::Ogg);
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        assert_eq!(info.stream_count, Some(1));
        assert!(info.has_audio);
        assert!(!info.has_video);
        let probe = probe_ogg_flac(&first).expect("probe ogg flac");
        assert_eq!(probe, info);
    }
}

#[test]
fn ogg_flac_extended_profiles_and_legacy_wrapper_boundary() {
    for (sample_rate, channels, bits, frames) in [
        (8_000u32, 1u16, 8u8, 250usize),
        (44_100, 2, 16, 900),
        (48_000, 3, 24, 600),
        (48_000, 1, 32, 400),
        (192_000, 2, 24, 500),
    ] {
        let audio = FlacAudio {
            sample_rate,
            channels,
            bits_per_sample: bits,
            samples_interleaved_i32: (0..frames * usize::from(channels))
                .map(|index| {
                    let scale = 1i64 << (bits - 2);
                    let value = ((index as f64 * 0.073).sin() * scale as f64) as i64
                        + ((index as i64 * 29) % 101)
                        - 50;
                    value.clamp(-scale, scale) as i32
                })
                .collect(),
        };
        let encoded = encode_ogg_flac_extended(&audio).expect("extended encode");
        let decoded = decode_ogg_flac_extended(&encoded).expect("extended decode");
        assert_eq!(decoded, audio);
        let info = probe_ogg_flac(&encoded).expect("extended probe");
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        if bits != 16 || channels > 2 || sample_rate > 96_000 {
            assert_eq!(
                decode_ogg_flac(&encoded).unwrap_err().code(),
                "unsupported"
            );
            assert_eq!(decode_ogg(&encoded).unwrap_err().code(), "unsupported");
        }
    }
}

#[test]
fn ogg_flac_rejects_invalid_inputs_and_preserves_existing_ogg_codecs() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).expect("empty buffer");
    assert_eq!(
        encode_ogg_flac(&empty).unwrap_err().code(),
        "invalid_frame"
    );
    let bad_format = FlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 12,
        samples_interleaved_i32: vec![0; 4],
    };
    assert_eq!(
        encode_ogg_flac_extended(&bad_format).unwrap_err().code(),
        "unsupported"
    );

    let audio = tone_audio(44_100, 1, 600);
    let good = encode_ogg_flac(&audio).expect("encode");
    assert_eq!(
        decode_ogg_flac(&good[..good.len() - 1]).unwrap_err().code(),
        "decode"
    );
    assert_eq!(decode_ogg_flac(b"not ogg").unwrap_err().code(), "decode");
    assert_eq!(decode_ogg_flac(&[]).unwrap_err().code(), "decode");
    assert_eq!(probe_ogg_flac(&[]).unwrap_err().code(), "decode");
    let mut bad_crc = good.clone();
    bad_crc[28] ^= 0x01;
    assert_eq!(decode_ogg_flac(&bad_crc).unwrap_err().code(), "decode");
    assert_eq!(probe_ogg_flac(&bad_crc).unwrap_err().code(), "decode");
    let truncated = &good[..40];
    assert_eq!(decode_ogg_flac(truncated).unwrap_err().code(), "decode");

    let opus = encode_ogg_opus(&tone_audio(48_000, 1, 4_800), 60).expect("opus");
    assert_eq!(
        probe_ogg_flac(&opus).unwrap_err().code(),
        "unsupported"
    );
    assert_eq!(
        decode_ogg_flac(&opus).unwrap_err().code(),
        "unsupported"
    );
    assert_eq!(
        decode_ogg_flac_extended(&opus).unwrap_err().code(),
        "unsupported"
    );
    assert!(decode_ogg(&opus).is_ok());
    let encoded = encode_ogg_flac(&audio).expect("encode again");
    assert_eq!(
        decode_ogg_flac_stream_extended(&encoded, 0xdead_beef)
            .unwrap_err()
            .code(),
        "decode"
    );
}