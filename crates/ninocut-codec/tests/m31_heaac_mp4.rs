use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, decode_m4a, decode_native_mp4,
    encode_h264_aac_mp4, encode_h264_heaac_mp4, encode_heaac_m4a, probe_media,
};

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

fn test_frames() -> Vec<Frame> {
    let mut pixels = vec![0u8; 16 * 16 * 4];
    for y in 0..16usize {
        for x in 0..16usize {
            let index = (y * 16 + x) * 4;
            pixels[index] = (x * 16) as u8;
            pixels[index + 1] = (y * 16) as u8;
            pixels[index + 2] = 128;
            pixels[index + 3] = 255;
        }
    }
    vec![
        Frame::new(16, 16, pixels).unwrap(),
        Frame::black(16, 16).unwrap(),
    ]
}

#[test]
fn heaac_m4a_round_trips_mono_and_stereo_and_is_deterministic() {
    for (channels, sample_rate, bitrate) in [
        (1u16, 44_100u32, 32u32),
        (2, 44_100, 64),
        (1, 48_000, 32),
        (2, 48_000, 64),
    ] {
        let audio = tone_audio(channels, sample_rate as usize / 8, sample_rate, 0.4);
        let bytes = encode_heaac_m4a(&audio, bitrate).unwrap();
        assert_eq!(
            bytes,
            encode_heaac_m4a(&audio, bitrate).unwrap(),
            "HE-AAC M4A encoding must be deterministic"
        );
        assert_eq!(&bytes[4..8], b"ftyp");
        assert_eq!(&bytes[8..12], b"M4A ");
        assert!(bytes.windows(4).any(|window| window == b"mp4a"));
        assert!(bytes.windows(4).any(|window| window == b"esds"));
        assert!(
            !bytes.windows(4).any(|window| window == b"elst"),
            "HE-AAC M4A carries no gapless edit list"
        );

        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        let sample_frames = info.audio_sample_frames.unwrap();
        assert!(sample_frames > 0);
        assert!(info.audio_duration_ms.unwrap() > 0);

        let decoded = decode_m4a(&bytes).unwrap();
        assert_eq!(decoded.sample_rate(), sample_rate);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(
            decoded.samples().len() as u64 / u64::from(channels),
            sample_frames,
            "decoded PCM frames must match the probed track duration"
        );
        for channel in 0..usize::from(channels) {
            let level = rms(&decoded, channel);
            assert!(
                level > 0.02,
                "HE-AAC M4A channel {channel} RMS too low: {level}"
            );
        }
        assert_eq!(decode_m4a(&bytes).unwrap(), decoded);
    }
}

#[test]
fn h264_heaac_mp4_round_trips_video_and_audio_and_is_deterministic() {
    let frames = test_frames();
    let audio = tone_audio(2, 9_600, 48_000, 0.4);
    let bytes = encode_h264_heaac_mp4(&frames, 30, 1, 80, &audio, 64).unwrap();
    assert_eq!(
        bytes,
        encode_h264_heaac_mp4(&frames, 30, 1, 80, &audio, 64).unwrap(),
        "H.264/HE-AAC MP4 encoding must be deterministic"
    );
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));
    assert!(!bytes.windows(4).any(|window| window == b"elst"));

    let info = probe_media(&bytes).unwrap();
    assert!(info.has_video);
    assert!(info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    let sample_frames = info.audio_sample_frames.unwrap();
    assert!(sample_frames > 0);

    let (decoded_frames, decoded_audio) = decode_native_mp4(&bytes).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    assert_eq!((decoded_frames[0].width(), decoded_frames[0].height()), (16, 16));
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert_eq!(decoded_audio.samples().len() as u64 / 2, sample_frames);
    assert!(rms(&decoded_audio, 0) > 0.02);
    assert_eq!(decode_m4a(&bytes).unwrap(), decoded_audio);
}

#[test]
fn heaac_m4a_supports_sbr_rates_above_16_bit_sample_entry_limit() {
    let audio = tone_audio(1, 4_800, 96_000, 0.3);
    let bytes = encode_heaac_m4a(&audio, 48).unwrap();
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
    assert_eq!(info.audio_sample_rate, Some(96_000));
    assert_eq!(info.audio_channels, Some(1));
    let decoded = decode_m4a(&bytes).unwrap();
    assert_eq!(decoded.sample_rate(), 96_000);
    assert_eq!(decoded.channels(), 1);
    assert!(decoded.samples().iter().any(|sample| sample.abs() > 500));
}

#[test]
fn heaac_mp4_rejects_invalid_inputs_and_malformed_containers() {
    let empty = AudioBuffer::new(48_000, 1, Vec::new()).unwrap();
    assert_eq!(
        encode_heaac_m4a(&empty, 32).unwrap_err().code(),
        "invalid_frame"
    );
    let mono = tone_audio(1, 4_096, 48_000, 0.4);
    let three = tone_audio(3, 2_048, 48_000, 0.4);
    assert!(matches!(
        encode_heaac_m4a(&three, 64).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let odd_rate = AudioBuffer::new(48_001, 1, mono.samples().to_vec()).unwrap();
    assert!(matches!(
        encode_heaac_m4a(&odd_rate, 32).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    for bitrate in [0u32, 7, 193] {
        assert!(matches!(
            encode_heaac_m4a(&mono, bitrate).unwrap_err(),
            CodecError::Encode(_)
        ));
    }
    let frames = test_frames();
    assert!(matches!(
        encode_h264_heaac_mp4(&[], 30, 1, 80, &mono, 32).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_h264_heaac_mp4(&frames, 30, 1, 80, &mono, 7).unwrap_err(),
        CodecError::Encode(_)
    ));

    assert!(matches!(
        decode_m4a(b"").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_m4a(b"not an mp4 stream").unwrap_err(),
        CodecError::Decode(_)
    ));
    let valid = encode_heaac_m4a(&mono, 32).unwrap();
    assert!(matches!(
        decode_m4a(&valid[..valid.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(probe_media(&valid[..valid.len() / 2]).is_err());
    let mut corrupt = valid.clone();
    corrupt[0] = 0;
    assert!(decode_m4a(&corrupt).is_err());
}

#[test]
fn aac_lc_mp4_behavior_is_unchanged() {
    let frames = test_frames();
    let audio = tone_audio(2, 4_800, 48_000, 0.4);
    let bytes = encode_h264_aac_mp4(&frames, 30, 1, 80, &audio).unwrap();
    assert!(bytes.windows(4).any(|window| window == b"elst"));
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("aac_lc"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    let (decoded_frames, decoded_audio) = decode_native_mp4(&bytes).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert!(decoded_audio.samples().len() >= 4_800 * 2);
}
