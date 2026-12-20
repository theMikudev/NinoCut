use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, decode_native_webm, encode_av1_opus_webm,
    encode_av1_webm, encode_wav_pcm16, probe_media, probe_media_path, probe_path,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-av1-webm-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn gradient_frame(width: u32, height: u32, phase: u8) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = ((x * 255 / width.max(1)) as u8).wrapping_add(phase);
            let g = ((y * 255 / height.max(1)) as u8).wrapping_add(phase.wrapping_mul(2));
            let b = (((x + y) * 127 / (width + height).max(1)) as u8)
                .wrapping_add(phase.wrapping_mul(3));
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn color_block_frame(width: u32, height: u32, flip: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let left = if flip { x >= width / 2 } else { x < width / 2 };
            let top = if flip { y >= height / 2 } else { y < height / 2 };
            let r = if left { 210 } else { 48 };
            let g = if top { 196 } else { 60 };
            let b = if left == top { 204 } else { 72 };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn synthetic_frames(width: u32, height: u32) -> Vec<Frame> {
    vec![
        gradient_frame(width, height, 0),
        color_block_frame(width, height, false),
        color_block_frame(width, height, true),
    ]
}

fn test_audio(channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
        let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
        samples.push((left * 10_000.0).round() as i16);
        if channels == 2 {
            samples.push((right * 10_000.0).round() as i16);
        }
    }
    AudioBuffer::new(48_000, channels, samples).unwrap()
}

fn mean_abs_error(original: &Frame, decoded: &Frame) -> f64 {
    let mut total = 0u64;
    for (left, right) in original
        .rgba()
        .chunks_exact(4)
        .zip(decoded.rgba().chunks_exact(4))
    {
        for channel in 0..3 {
            total += (i32::from(left[channel]) - i32::from(right[channel])).unsigned_abs() as u64;
        }
    }
    total as f64 / (original.width() as f64 * original.height() as f64 * 3.0)
}

fn mean_channel_difference(original: &Frame, decoded: &Frame) -> f64 {
    let pixels = f64::from(original.width() * original.height());
    let mut worst = 0.0f64;
    for channel in 0..3 {
        let mut source_sum = 0u64;
        let mut target_sum = 0u64;
        for pixel in original.rgba().chunks_exact(4) {
            source_sum += u64::from(pixel[channel]);
        }
        for pixel in decoded.rgba().chunks_exact(4) {
            target_sum += u64::from(pixel[channel]);
        }
        let difference = (source_sum as f64 / pixels - target_sum as f64 / pixels).abs();
        worst = worst.max(difference);
    }
    worst
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Offset of the 4-byte av1C record inside our deterministic V_AV1 track.
fn av1c_offset(bytes: &[u8]) -> usize {
    let codec = find_subslice(bytes, b"V_AV1").expect("V_AV1 CodecID");
    let prefix = [0x63, 0xA2, 0x84, 0x81];
    let relative = find_subslice(&bytes[codec + 5..], &prefix).expect("CodecPrivate av1C");
    codec + 5 + relative + 3
}

#[test]
fn av1_webm_round_trips_odd_multiframe_and_probes() {
    let frames = synthetic_frames(17, 9);
    let first = encode_av1_webm(&frames, 24, 1, 85).unwrap();
    let second = encode_av1_webm(&frames, 24, 1, 85).unwrap();
    assert_eq!(first, second, "AV1 WebM encoding must be deterministic");
    assert_eq!(&first[0..4], &[0x1a, 0x45, 0xdf, 0xa3]);
    assert!(find_subslice(&first, b"webm").is_some());
    assert!(find_subslice(&first, b"V_AV1").is_some());
    assert!(find_subslice(&first, b"V_VP9").is_none());
    let av1c = av1c_offset(&first);
    assert_eq!(first[av1c] & 0x80, 0x80, "av1C marker bit");
    assert_eq!(first[av1c] & 0x7F, 1, "av1C version 1");
    assert_eq!((first[av1c + 1] >> 5) & 0x07, 0, "Main profile 0");
    assert_eq!(first[av1c + 2] & 0x78, 0x18, "8-bit 4:2:0 non-monochrome");

    let (decoded, audio) = decode_native_webm(&first).unwrap();
    assert!(audio.is_none());
    assert_eq!(decoded.len(), frames.len());
    let (decoded_again, _) = decode_native_webm(&first).unwrap();
    assert_eq!(decoded, decoded_again, "AV1 WebM decoding must be deterministic");
    for (index, (original, output)) in frames.iter().zip(decoded.iter()).enumerate() {
        assert_eq!((output.width(), output.height()), (17, 9));
        assert_eq!(output.rgba().len(), original.rgba().len());
        assert!(output.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        let mean_error = mean_abs_error(original, output);
        assert!(
            mean_error < 30.0,
            "AV1 WebM frame {index} mean error too high: {mean_error}"
        );
        let color_difference = mean_channel_difference(original, output);
        assert!(
            color_difference < 12.0,
            "AV1 WebM frame {index} mean colour difference too high: {color_difference}"
        );
    }

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::Webm);
    assert_eq!((info.width, info.height), (Some(17), Some(9)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert!(info.audio_codec.is_none());

    let directory = temp_dir("probe");
    let path = directory.join("clip.webm");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Webm);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info, info);
    assert_eq!(path_info.container, ContainerFormat::Webm);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn av1_opus_webm_round_trips_audio_and_video() {
    let frame = color_block_frame(32, 32, false);
    let frames = [frame.clone(), color_block_frame(32, 32, true)];
    let audio = test_audio(2, 4_800);
    let first = encode_av1_opus_webm(&frames, 30, 1, 90, &audio, 75).unwrap();
    let second = encode_av1_opus_webm(&frames, 30, 1, 90, &audio, 75).unwrap();
    assert_eq!(first, second, "AV1+Opus WebM encoding must be deterministic");
    assert!(find_subslice(&first, b"V_AV1").is_some());
    assert!(find_subslice(&first, b"A_OPUS").is_some());

    let (decoded_frames, decoded_audio) = decode_native_webm(&first).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    for frame in &decoded_frames {
        assert_eq!((frame.width(), frame.height()), (32, 32));
    }
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert_eq!(decoded_audio.samples().len(), audio.samples().len());
    assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::Webm);
    assert_eq!((info.width, info.height), (Some(32), Some(32)));
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert_eq!(info.duration_ms, Some(100));
    assert!(info.has_audio);
    assert_eq!(info.audio_codec.as_deref(), Some("opus"));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_duration_ms, Some(100));
}

#[test]
fn av1_opus_webm_round_trips_mono_short_audio() {
    let frame = gradient_frame(16, 16, 0);
    let audio = test_audio(1, 649);
    let bytes = encode_av1_opus_webm(&[frame], 24, 1, 90, &audio, 60).unwrap();
    let (frames, decoded) = decode_native_webm(&bytes).unwrap();
    assert_eq!(frames.len(), 1);
    let decoded = decoded.unwrap();
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 1);
    assert_eq!(decoded.samples().len(), audio.samples().len());
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.audio_codec.as_deref(), Some("opus"));
    assert_eq!(info.audio_channels, Some(1));
    // Audio extraction through the WAV helper keeps the decoded length.
    let wav = encode_wav_pcm16(&decoded).unwrap();
    assert_eq!(&wav[0..4], b"RIFF");
}

#[test]
fn av1_webm_rejects_invalid_encode_inputs() {
    let frames = synthetic_frames(16, 16);
    assert_eq!(
        encode_av1_webm(&[], 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_webm(&frames, 0, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_webm(&frames, 30, 0, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(encode_av1_webm(&frames, 30, 1, 0).unwrap_err().code(), "encode");
    assert_eq!(
        encode_av1_webm(&frames, 30, 1, 101).unwrap_err().code(),
        "encode"
    );
    let mismatched = vec![gradient_frame(16, 16, 0), gradient_frame(16, 17, 20)];
    assert_eq!(
        encode_av1_webm(&mismatched, 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
}

#[test]
fn av1_webm_rejects_malformed_av1c_and_truncated_input() {
    let frames = synthetic_frames(16, 16);
    let base = encode_av1_webm(&frames, 30, 1, 80).unwrap();
    let offset = av1c_offset(&base);

    let expect_decode = |label: &str, mutate: &dyn Fn(&mut [u8])| {
        let mut bytes = base.clone();
        mutate(&mut bytes[offset..offset + 4]);
        let error = decode_native_webm(&bytes).unwrap_err();
        assert!(
            matches!(error, CodecError::Decode(_)),
            "{label}: expected decode error, got {error:?}"
        );
        assert!(probe_media(&bytes).is_err(), "{label}: probe must fail");
    };
    let expect_unsupported = |label: &str, mutate: &dyn Fn(&mut [u8])| {
        let mut bytes = base.clone();
        mutate(&mut bytes[offset..offset + 4]);
        let error = decode_native_webm(&bytes).unwrap_err();
        assert!(
            matches!(error, CodecError::Unsupported(_)),
            "{label}: expected unsupported error, got {error:?}"
        );
        assert!(probe_media(&bytes).is_err(), "{label}: probe must fail");
    };

    expect_decode("marker bit clear", &|record| record[0] &= 0x7F);
    expect_decode("version != 1", &|record| record[0] = 0x82);
    expect_decode("reserved byte3 bits", &|record| record[3] |= 0x20);
    expect_decode("reserved delay bits", &|record| record[3] = 0x01);
    expect_decode("reserved chroma_sample_position", &|record| record[2] |= 0x03);
    expect_decode("reserved level 24", &|record| {
        record[1] = (record[1] & 0xE0) | 24;
        record[2] &= 0x7F;
    });
    expect_decode("tier set below level 4.0", &|record| {
        record[1] = (record[1] & 0xE0) | 3;
        record[2] |= 0x80;
    });
    expect_unsupported("10-bit high_bitdepth", &|record| record[2] |= 0x40);
    expect_unsupported("12-bit flags", &|record| record[2] |= 0x60);
    expect_unsupported("profile 1", &|record| {
        record[1] = (record[1] & 0x1F) | (1 << 5);
    });
    expect_unsupported("profile 2", &|record| {
        record[1] = (record[1] & 0x1F) | (2 << 5);
    });
    expect_unsupported("monochrome", &|record| record[2] |= 0x10);
    expect_unsupported("4:2:2 / 4:4:4 subsampling", &|record| record[2] &= !0x08);
    expect_unsupported("4:4:4 subsampling", &|record| record[2] &= !0x04);

    // Truncated and corrupted EBML/WebM streams fail typed.
    let truncated = &base[..base.len() / 2];
    let error = decode_native_webm(truncated).unwrap_err();
    assert!(matches!(
        error,
        CodecError::Decode(_) | CodecError::Unsupported(_)
    ));
    let mut bad_codec = base.clone();
    let codec = find_subslice(&bad_codec, b"V_AV1").unwrap();
    bad_codec[codec..codec + 5].copy_from_slice(b"V_VP9");
    let error = decode_native_webm(&bad_codec).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)) || matches!(error, CodecError::Decode(_)));
}
