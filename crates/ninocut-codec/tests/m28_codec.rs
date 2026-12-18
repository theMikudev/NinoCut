//! M28 codec coverage: 32-bit FLAC/WAV extended profiles and the hardware
//! codec probe/fallback surface.

use ninocut_codec::{
    decode_flac, decode_flac_extended, decode_wav_pcm_extended, encode_flac_extended,
    encode_wav_pcm_extended, probe_hardware, probe_media, try_hardware_decode,
    try_hardware_encode, CodecError, ContainerFormat, FlacAudio, Frame, HardwareCodec,
};

#[test]
fn flac_and_wav_32bit_round_trip_exactly() {
    let mut samples = Vec::with_capacity(512);
    samples.extend_from_slice(&[
        i32::MIN,
        i32::MAX,
        -1_073_741_824,
        1_073_741_823,
        -1,
        0,
        1,
        123_456_789,
    ]);
    for index in 8..512i64 {
        let value = (index * 7_340_319 - 2_000_000_000) as i32;
        samples.push(value);
    }
    let audio = FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 32,
        samples_interleaved_i32: samples,
    };
    let bytes = encode_flac_extended(&audio).expect("encode 32-bit FLAC");
    assert_eq!(
        bytes,
        encode_flac_extended(&audio).expect("encode 32-bit FLAC again"),
        "32-bit FLAC encoding must be deterministic"
    );
    assert!(bytes.starts_with(b"fLaC"));
    let decoded = decode_flac_extended(&bytes).expect("decode 32-bit FLAC");
    assert_eq!(decoded, audio, "32-bit FLAC must round-trip exactly");
    assert!(matches!(
        decode_flac(&bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let info = probe_media(&bytes).expect("probe 32-bit FLAC");
    assert_eq!(info.container, ContainerFormat::Flac);
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(256));

    let wav = encode_wav_pcm_extended(&audio).expect("encode 32-bit WAV");
    let wav_audio = decode_wav_pcm_extended(&wav).expect("decode 32-bit WAV");
    assert_eq!(wav_audio, audio, "32-bit WAV must round-trip exactly");
    let wav_info = probe_media(&wav).expect("probe 32-bit WAV");
    assert_eq!(wav_info.container, ContainerFormat::Wav);
    assert_eq!(wav_info.audio_sample_rate, Some(48_000));
    assert_eq!(wav_info.audio_channels, Some(2));
    assert_eq!(wav_info.audio_sample_frames, Some(256));

    let other = FlacAudio {
        sample_rate: 192_000,
        channels: 1,
        bits_per_sample: 32,
        samples_interleaved_i32: vec![i32::MIN, -7, 0, 7, i32::MAX],
    };
    let other_bytes = encode_flac_extended(&other).expect("encode 192 kHz 32-bit FLAC");
    assert_eq!(
        decode_flac_extended(&other_bytes).expect("decode 192 kHz 32-bit FLAC"),
        other
    );
}

#[test]
fn hardware_probe_is_honest_and_software_fallback_is_unchanged() {
    let first = probe_hardware();
    let second = probe_hardware();
    assert_eq!(first, second, "hardware probe must be deterministic");
    assert_eq!(first.available, first.supported);
    assert!(first.reason.to_ascii_lowercase().contains("hardware"));
    assert!(!first.backends.is_empty());
    for backend in &first.backends {
        assert!(!backend.id.is_empty());
        assert!(!backend.name.is_empty());
        assert!(!backend.platform.is_empty());
        assert!(!backend.probe_detail.is_empty());
        if backend.available {
            assert!(
                cfg!(windows) && backend.id == "windows-media-foundation",
                "only the optional Windows Media Foundation backend may report available: {backend:?}"
            );
            assert_eq!(
                backend.codecs,
                vec![
                    HardwareCodec::H264Decode,
                    HardwareCodec::H264Encode,
                    HardwareCodec::HevcDecode,
                    HardwareCodec::HevcEncode
                ]
            );
        }
    }
    #[cfg(windows)]
    {
        let mf = first
            .backends
            .iter()
            .find(|backend| backend.id == "windows-media-foundation")
            .expect("Windows Media Foundation backend must be registered");
        assert_eq!(
            mf.codecs,
            vec![
                HardwareCodec::H264Decode,
                HardwareCodec::H264Encode,
                HardwareCodec::HevcDecode,
                HardwareCodec::HevcEncode
            ]
        );
        let detail = mf.probe_detail.to_ascii_lowercase();
        assert!(detail.contains("h.264") && detail.contains("hevc"));
    }
    if !first.available {
        assert!(first.reason.contains("no usable hardware"));
        assert!(
            first
                .backends
                .iter()
                .all(|backend| !backend.available),
            "no backend may be available when the aggregate probe is unavailable"
        );
    }
    for codec in ["h264", "hevc", "av1", "vp8", "prores", "theora", "opus", "vorbis", "flac"] {
        assert!(
            first.software_codecs.iter().any(|item| item == codec),
            "missing software codec {codec}"
        );
    }
    let frame = Frame::new(2, 2, vec![0; 16]).expect("frame");
    for codec in HardwareCodec::ALL {
        if first.available
            && matches!(
                codec,
                HardwareCodec::H264Decode
                    | HardwareCodec::H264Encode
                    | HardwareCodec::HevcDecode
                    | HardwareCodec::HevcEncode
            )
        {
            continue;
        }
        assert!(try_hardware_decode(codec, b"payload", None, None).is_none());
        assert!(try_hardware_encode(codec, &[frame.clone()], 30, 1, 80).is_none());
    }
    if first.available {
        let decode = try_hardware_decode(HardwareCodec::H264Decode, b"payload", None, None);
        assert!(
            matches!(decode, Some(Err(_))),
            "malformed H.264 input on an available hardware backend must report a dispatch error, not fake frames"
        );
        let hevc_decode = try_hardware_decode(HardwareCodec::HevcDecode, b"payload", None, None);
        assert!(
            matches!(hevc_decode, Some(Err(_))),
            "malformed HEVC input on an available hardware backend must report a dispatch error, not fake frames"
        );
    }
}
