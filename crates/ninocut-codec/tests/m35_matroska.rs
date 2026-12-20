//! M35 phase 4 codec coverage: native Matroska (MKV) deterministic
//! roundtrips, probe metadata, codec/audio matrix, odd dimensions, and limits.

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, MkvAudioCodec, MkvAudioConfig, MkvVideoCodec,
    decode_native_mkv, encode_mkv, probe_media,
};

fn test_frame(width: u32, height: u32) -> Frame {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for y in 0..height as usize {
        for x in 0..width as usize {
            let index = (y * width as usize + x) * 4;
            let half_x = usize::from(x >= width as usize / 2);
            let half_y = usize::from(y >= height as usize / 2);
            pixels[index] = if half_x == 0 { 48 } else { 208 };
            pixels[index + 1] = if half_y == 0 { 64 } else { 192 };
            pixels[index + 2] = if half_x == half_y { 200 } else { 72 };
            pixels[index + 3] = 255;
        }
    }
    Frame::new(width, height, pixels).unwrap()
}

fn test_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let left = (index as f32 * 440.0 / sample_rate as f32 * std::f32::consts::TAU).sin();
        let right = (index as f32 * 660.0 / sample_rate as f32 * std::f32::consts::TAU).sin();
        samples.push((left * 9_000.0).round() as i16);
        if channels == 2 {
            samples.push((right * 9_000.0).round() as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

#[test]
fn mkv_roundtrips_all_video_codecs_deterministically_and_probes_metadata() {
    let frame = test_frame(16, 16);
    let frames = [frame.clone(), frame.clone(), frame];
    for (codec, label) in [
        (MkvVideoCodec::H264, "h264"),
        (MkvVideoCodec::Hevc, "hevc"),
        (MkvVideoCodec::Av1, "av1"),
        (MkvVideoCodec::Vp9, "vp9"),
    ] {
        let first = encode_mkv(&frames, 30, 1, codec, 80, None).unwrap();
        let second = encode_mkv(&frames, 30, 1, codec, 80, None).unwrap();
        assert_eq!(first, second, "{label} MKV encoding must be deterministic");
        let info = probe_media(&first).unwrap();
        assert_eq!(info.container, ContainerFormat::Matroska);
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some(label));
        assert_eq!(info.width, Some(16));
        assert_eq!(info.height, Some(16));
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(3));
        assert_eq!(info.duration_ms, Some(100));
        let (decoded, audio) = decode_native_mkv(&first).unwrap();
        assert!(audio.is_none());
        assert_eq!(decoded.len(), 3);
        for decoded_frame in &decoded {
            assert_eq!(decoded_frame.width(), 16);
            assert_eq!(decoded_frame.height(), 16);
            assert!(!decoded_frame.rgba().is_empty());
        }
    }
}

#[test]
fn mkv_roundtrips_all_audio_codecs_and_probes_audio_metadata() {
    let frame = test_frame(16, 16);
    let frames = [frame.clone(), frame];
    let audio_48 = test_audio(48_000, 2, 4_800);
    for (codec, label, expected_profile) in [
        (MkvAudioCodec::AacLc, "aac", Some("aac_lc")),
        (MkvAudioCodec::HeAacV1, "heaac", Some("heaac_v1")),
        (MkvAudioCodec::Opus, "opus", None),
        (MkvAudioCodec::Flac, "flac", None),
    ] {
        let first = encode_mkv(
            &frames,
            30,
            1,
            MkvVideoCodec::Vp9,
            80,
            Some(MkvAudioConfig {
                audio: &audio_48,
                codec,
                quality: 75,
                bitrate_kbps: None,
            }),
        )
        .unwrap();
        let second = encode_mkv(
            &frames,
            30,
            1,
            MkvVideoCodec::Vp9,
            80,
            Some(MkvAudioConfig {
                audio: &audio_48,
                codec,
                quality: 75,
                bitrate_kbps: None,
            }),
        )
        .unwrap();
        assert_eq!(first, second, "{label} MKV audio encoding must be deterministic");
        let info = probe_media(&first).unwrap();
        assert_eq!(info.container, ContainerFormat::Matroska);
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("vp9"));
        assert_eq!(info.audio_codec.as_deref(), Some(label));
        assert_eq!(info.audio_profile.as_deref(), expected_profile);
        assert_eq!(info.audio_sample_rate, Some(48_000));
        assert_eq!(info.audio_channels, Some(2));
        assert!(info.audio_duration_ms.is_some());
        assert!(info.audio_sample_frames.is_some_and(|value| value > 0));
        if codec == MkvAudioCodec::Flac {
            assert_eq!(info.audio_bits_per_sample, Some(16));
        }
        let (decoded_frames, decoded_audio) = decode_native_mkv(&first).unwrap();
        assert_eq!(decoded_frames.len(), 2);
        let decoded_audio = decoded_audio.unwrap();
        assert_eq!(decoded_audio.sample_rate(), 48_000);
        assert_eq!(decoded_audio.channels(), 2);
        assert!(!decoded_audio.samples().is_empty());
        assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));
        if codec == MkvAudioCodec::Opus {
            assert_eq!(decoded_audio.samples().len(), audio_48.samples().len());
        }
        if codec == MkvAudioCodec::Flac {
            assert_eq!(decoded_audio.samples(), audio_48.samples());
        }
    }
}

#[test]
fn mkv_roundtrips_odd_dimensions_and_mono_short_audio() {
    let odd_frames = [test_frame(17, 15), test_frame(17, 15)];
    for codec in [
        MkvVideoCodec::H264,
        MkvVideoCodec::Hevc,
        MkvVideoCodec::Av1,
        MkvVideoCodec::Vp9,
    ] {
        let bytes = encode_mkv(&odd_frames, 24, 1, codec, 80, None).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.width, Some(17));
        assert_eq!(info.height, Some(15));
        let (decoded, audio) = decode_native_mkv(&bytes).unwrap();
        assert!(audio.is_none());
        assert_eq!(decoded.len(), 2);
        assert_eq!((decoded[0].width(), decoded[0].height()), (17, 15));
    }
    let mono = test_audio(48_000, 1, 649);
    for codec in [
        MkvAudioCodec::AacLc,
        MkvAudioCodec::HeAacV1,
        MkvAudioCodec::Opus,
        MkvAudioCodec::Flac,
    ] {
        let frame = test_frame(16, 16);
        let bytes = encode_mkv(
            &[frame],
            24,
            1,
            MkvVideoCodec::Vp9,
            80,
            Some(MkvAudioConfig {
                audio: &mono,
                codec,
                quality: 60,
                bitrate_kbps: None,
            }),
        )
        .unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.audio_channels, Some(1));
        let (decoded_frames, decoded_audio) = decode_native_mkv(&bytes).unwrap();
        assert_eq!(decoded_frames.len(), 1);
        let decoded_audio = decoded_audio.unwrap();
        assert_eq!(decoded_audio.channels(), 1);
        assert_eq!(decoded_audio.sample_rate(), 48_000);
        assert!(!decoded_audio.samples().is_empty());
        if codec == MkvAudioCodec::Flac {
            assert_eq!(decoded_audio.samples(), mono.samples());
        }
    }
}

#[test]
fn mkv_aac_heaac_bitrate_options_and_validation_errors() {
    let frame = test_frame(16, 16);
    let frames = [frame];
    let audio = test_audio(44_100, 2, 2_048);
    let aac = encode_mkv(
        &frames,
        30,
        1,
        MkvVideoCodec::H264,
        80,
        Some(MkvAudioConfig {
            audio: &audio,
            codec: MkvAudioCodec::AacLc,
            quality: 80,
            bitrate_kbps: Some(64),
        }),
    )
    .unwrap();
    let info = probe_media(&aac).unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_sample_rate, Some(44_100));
    let (_, decoded) = decode_native_mkv(&aac).unwrap();
    assert_eq!(decoded.unwrap().sample_rate(), 44_100);

    let heaac_audio = test_audio(48_000, 2, 2_048);
    let heaac = encode_mkv(
        &frames,
        30,
        1,
        MkvVideoCodec::H264,
        80,
        Some(MkvAudioConfig {
            audio: &heaac_audio,
            codec: MkvAudioCodec::HeAacV1,
            quality: 80,
            bitrate_kbps: Some(32),
        }),
    )
    .unwrap();
    let info = probe_media(&heaac).unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("heaac"));
    assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));

    let error = encode_mkv(&frames, 30, 1, MkvVideoCodec::H264, 80, Some(MkvAudioConfig {
        audio: &audio,
        codec: MkvAudioCodec::AacLc,
        quality: 80,
        bitrate_kbps: Some(200),
    }))
    .err()
    .expect("AAC bitrate bounds");
    assert!(matches!(error, CodecError::Encode(_)));
    let error = encode_mkv(&frames, 30, 1, MkvVideoCodec::H264, 80, Some(MkvAudioConfig {
        audio: &heaac_audio,
        codec: MkvAudioCodec::HeAacV1,
        quality: 80,
        bitrate_kbps: Some(4),
    }))
    .err()
    .expect("HE-AAC bitrate bounds");
    assert!(matches!(error, CodecError::Encode(_)));
    for codec in [MkvAudioCodec::Opus, MkvAudioCodec::Flac] {
        let error = encode_mkv(&frames, 30, 1, MkvVideoCodec::H264, 80, Some(MkvAudioConfig {
            audio: &heaac_audio,
            codec,
            quality: 80,
            bitrate_kbps: Some(64),
        }))
        .err()
        .expect("bitrate rejected");
        assert!(matches!(error, CodecError::Unsupported(_)));
    }
    assert!(matches!(
        encode_mkv(&[], 30, 1, MkvVideoCodec::H264, 80, None),
        Err(CodecError::InvalidFrame(_))
    ));
    assert!(matches!(
        encode_mkv(&frames, 0, 1, MkvVideoCodec::H264, 80, None),
        Err(CodecError::InvalidFrame(_))
    ));
    assert!(matches!(
        encode_mkv(&frames, 30, 1, MkvVideoCodec::H264, 0, None),
        Err(CodecError::Encode(_))
    ));
    let wide = Frame::new(16_385, 1, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(
        encode_mkv(&[wide], 30, 1, MkvVideoCodec::H264, 80, None),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn mkv_rejects_truncated_and_corrupted_files() {
    let frame = test_frame(16, 16);
    let audio = test_audio(48_000, 2, 1_920);
    let bytes = encode_mkv(
        &[frame.clone(), frame],
        30,
        1,
        MkvVideoCodec::H264,
        80,
        Some(MkvAudioConfig {
            audio: &audio,
            codec: MkvAudioCodec::AacLc,
            quality: 80,
            bitrate_kbps: None,
        }),
    )
    .unwrap();
    assert!(decode_native_mkv(&[]).is_err());
    assert!(decode_native_mkv(&bytes[..bytes.len() / 2]).is_err());
    let mut bad_doctype = bytes.clone();
    let pos = bad_doctype
        .windows(8)
        .position(|window| window == b"matroska")
        .unwrap();
    bad_doctype[pos] = b'X';
    let error = decode_native_mkv(&bad_doctype).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
    assert!(probe_media(&bad_doctype).is_err());
    let mut bad_codec = bytes.clone();
    let aac_pos = bad_codec
        .windows(5)
        .position(|window| window == b"A_AAC")
        .unwrap();
    bad_codec[aac_pos + 4] = b'X';
    let error = decode_native_mkv(&bad_codec).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
}
