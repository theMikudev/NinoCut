//! M35 public-API coverage for AV1-in-MP4 (av01/av1C/colr) encode, probe,
//! decode, audio variants, av1C validation, and strict malformed-input rejection.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    AudioBuffer, Av1Mp4Colr, CodecError, ContainerFormat, Frame, decode_m4a, decode_mjpeg_mp4,
    decode_native_mp4, encode_av1_aac_mp4, encode_av1_aac_mp4_with_bitrate, encode_av1_heaac_mp4,
    encode_av1_mp4, extract_av1_mp4_config, probe_media, probe_media_path, probe_path,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-av1-mp4-{label}-{}-{unique}",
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

fn test_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let left = (index as f32 * 440.0 / sample_rate as f32 * std::f32::consts::TAU).sin();
        let right = (index as f32 * 660.0 / sample_rate as f32 * std::f32::consts::TAU).sin();
        samples.push((left * 10_000.0).round() as i16);
        if channels == 2 {
            samples.push((right * 10_000.0).round() as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn av1c_payload_offset(bytes: &[u8]) -> usize {
    find_subslice(bytes, b"av1C").expect("av1C box") + 4
}

#[test]
fn av1_mp4_round_trips_odd_multiframe_silent_and_probes() {
    let frames = synthetic_frames(17, 9);
    let first = encode_av1_mp4(&frames, 24, 1, 85, None).unwrap();
    let second = encode_av1_mp4(&frames, 24, 1, 85, None).unwrap();
    assert_eq!(first, second, "AV1 MP4 encoding must be deterministic");
    assert_eq!(&first[4..8], b"ftyp");
    assert_eq!(&first[8..12], b"isom");
    assert!(find_subslice(&first, b"mp42").is_some());
    assert!(find_subslice(&first, b"av01").is_some());
    assert!(find_subslice(&first, b"av1C").is_some());
    assert!(find_subslice(&first, b"colr").is_some());
    assert!(find_subslice(&first, b"nclx").is_some());
    assert!(find_subslice(&first, b"mdat").is_some());
    assert!(find_subslice(&first, b"avc1").is_none());
    assert!(find_subslice(&first, b"hvc1").is_none());
    assert!(find_subslice(&first, b"mp4a").is_none());
    let av1c = av1c_payload_offset(&first);
    assert_eq!(first[av1c], 0x81, "av1C marker bit + version 1");
    assert_eq!((first[av1c + 1] >> 5) & 0x07, 0, "Main profile 0");
    assert_eq!(first[av1c + 2] & 0x7C, 0x0C, "8-bit 4:2:0 non-monochrome");
    let nclx = find_subslice(&first, b"nclx").expect("nclx colr");
    assert_eq!(&first[nclx..nclx + 4], b"nclx");
    assert_eq!(u16::from_be_bytes([first[nclx + 4], first[nclx + 5]]), 1);
    assert_eq!(u16::from_be_bytes([first[nclx + 6], first[nclx + 7]]), 1);
    assert_eq!(u16::from_be_bytes([first[nclx + 8], first[nclx + 9]]), 1);
    assert_eq!(first[nclx + 10] & 0x80, 0, "limited range");

    let config = extract_av1_mp4_config(&first).unwrap();
    assert_eq!(config.profile, 0);
    assert!(!config.high_bitdepth);
    assert!(!config.twelve_bit);
    assert!(!config.monochrome);
    assert!(config.subsampling_x);
    assert!(config.subsampling_y);
    assert!(config.config_obus.is_empty());
    assert_eq!(config.raw.len(), 4);
    assert_eq!(
        config.colr,
        Some(Av1Mp4Colr {
            primaries: 1,
            transfer: 1,
            matrix: 1,
            full_range: false,
        })
    );

    let (decoded, audio) = decode_native_mp4(&first).unwrap();
    assert!(audio.is_none());
    assert_eq!(decoded.len(), frames.len());
    let (decoded_again, _) = decode_native_mp4(&first).unwrap();
    assert_eq!(decoded, decoded_again, "AV1 MP4 decoding must be deterministic");
    for (index, (original, output)) in frames.iter().zip(decoded.iter()).enumerate() {
        assert_eq!((output.width(), output.height()), (17, 9));
        assert_eq!(output.rgba().len(), original.rgba().len());
        assert!(output.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        let mean_error = mean_abs_error(original, output);
        assert!(
            mean_error < 30.0,
            "AV1 MP4 frame {index} mean error too high: {mean_error}"
        );
    }
    let error = decode_mjpeg_mp4(&first).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::Mp4);
    assert_eq!((info.width, info.height), (Some(17), Some(9)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert!(info.audio_codec.is_none());

    let directory = temp_dir("probe");
    let path = directory.join("clip.mp4");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Mp4);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info, info);
    assert_eq!(path_info.container, ContainerFormat::Mp4);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn av1_mp4_audio_variants_round_trip_deterministically() {
    let frames = [
        color_block_frame(32, 32, false),
        color_block_frame(32, 32, true),
    ];

    let pcm_audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
    let pcm_first = encode_av1_mp4(&frames, 30, 1, 80, Some(&pcm_audio)).unwrap();
    let pcm_second = encode_av1_mp4(&frames, 30, 1, 80, Some(&pcm_audio)).unwrap();
    assert_eq!(pcm_first, pcm_second);
    assert!(find_subslice(&pcm_first, b"av01").is_some());
    assert!(find_subslice(&pcm_first, b"sowt").is_some());
    let info = probe_media(&pcm_first).unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
    assert_eq!(info.audio_sample_rate, Some(8_000));
    assert_eq!(info.audio_channels, Some(1));
    assert_eq!(info.audio_sample_frames, Some(4));
    let (decoded_frames, decoded_audio) = decode_native_mp4(&pcm_first).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    assert_eq!(decoded_audio.unwrap(), pcm_audio);

    let aac_audio = test_audio(8_000, 1, 4_096);
    let aac_first = encode_av1_aac_mp4(&frames, 30, 1, 80, &aac_audio).unwrap();
    let aac_second = encode_av1_aac_mp4(&frames, 30, 1, 80, &aac_audio).unwrap();
    assert_eq!(
        aac_first, aac_second,
        "AV1/AAC MP4 output must be deterministic"
    );
    assert!(find_subslice(&aac_first, b"av01").is_some());
    assert!(find_subslice(&aac_first, b"mp4a").is_some());
    assert!(find_subslice(&aac_first, b"esds").is_some());
    assert!(find_subslice(&aac_first, b"elst").is_some());
    let info = probe_media(&aac_first).unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("aac_lc"));
    assert_eq!(info.audio_sample_rate, Some(8_000));
    assert_eq!(info.audio_channels, Some(1));
    let (decoded_frames, decoded_audio) = decode_native_mp4(&aac_first).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 8_000);
    assert_eq!(decoded_audio.channels(), 1);
    assert_eq!(decoded_audio.samples().len(), 4_096);
    assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));
    let extracted = decode_m4a(&aac_first).unwrap();
    assert_eq!(extracted, decoded_audio);
    let with_bitrate =
        encode_av1_aac_mp4_with_bitrate(&frames, 30, 1, 80, &aac_audio, 64_000).unwrap();
    assert_eq!(
        with_bitrate,
        encode_av1_aac_mp4_with_bitrate(&frames, 30, 1, 80, &aac_audio, 64_000).unwrap()
    );
    let info = probe_media(&with_bitrate).unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.audio_profile.as_deref(), Some("aac_lc"));
    assert_eq!(
        encode_av1_aac_mp4_with_bitrate(&frames, 30, 1, 80, &aac_audio, 8_000)
            .unwrap_err()
            .code(),
        "encode"
    );
    assert_eq!(
        encode_av1_aac_mp4_with_bitrate(&frames, 30, 1, 80, &aac_audio, 200_000)
            .unwrap_err()
            .code(),
        "encode"
    );

    let he_audio = test_audio(48_000, 1, 4_800);
    let he_first = encode_av1_heaac_mp4(&frames, 30, 1, 80, &he_audio, 32).unwrap();
    let he_second = encode_av1_heaac_mp4(&frames, 30, 1, 80, &he_audio, 32).unwrap();
    assert_eq!(he_first, he_second);
    assert!(find_subslice(&he_first, b"av01").is_some());
    assert!(find_subslice(&he_first, b"mp4a").is_some());
    let info = probe_media(&he_first).unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("av1"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
    let (decoded_frames, decoded_audio) = decode_native_mp4(&he_first).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert!(!decoded_audio.samples().is_empty());

    let high_rate = test_audio(70_000, 1, 64);
    assert_eq!(
        encode_av1_mp4(&frames, 30, 1, 80, Some(&high_rate))
            .unwrap_err()
            .code(),
        "unsupported"
    );
    assert_eq!(
        encode_av1_aac_mp4(&frames, 30, 1, 80, &high_rate)
            .unwrap_err()
            .code(),
        "unsupported"
    );
}

#[test]
fn av1_mp4_rejects_invalid_encode_inputs() {
    let frames = synthetic_frames(16, 16);
    assert_eq!(
        encode_av1_mp4(&[], 30, 1, 80, None).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_mp4(&frames, 0, 1, 80, None).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_mp4(&frames, 30, 0, 80, None).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_mp4(&frames, 30, 1, 0, None).unwrap_err().code(),
        "encode"
    );
    assert_eq!(
        encode_av1_mp4(&frames, 30, 1, 101, None).unwrap_err().code(),
        "encode"
    );
    let mismatched = vec![gradient_frame(16, 16, 0), gradient_frame(16, 17, 20)];
    assert_eq!(
        encode_av1_mp4(&mismatched, 30, 1, 80, None)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    let wide = Frame::black(16_385, 8).unwrap();
    assert_eq!(
        encode_av1_mp4(&[wide], 30, 1, 80, None)
            .unwrap_err()
            .code(),
        "unsupported"
    );
    assert_eq!(
        encode_av1_aac_mp4(&[], 30, 1, 80, &test_audio(8_000, 1, 4))
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_av1_heaac_mp4(&frames, 30, 1, 80, &test_audio(48_000, 1, 4_800), 32)
            .unwrap()
            .len()
            > 0,
        true
    );
}

#[test]
fn av1_mp4_rejects_malformed_av1c_and_truncated_input() {
    let frames = synthetic_frames(16, 16);
    let base = encode_av1_mp4(&frames, 30, 1, 80, None).unwrap();
    let offset = av1c_payload_offset(&base);

    let expect_decode = |label: &str, mutate: &dyn Fn(&mut [u8])| {
        let mut bytes = base.clone();
        mutate(&mut bytes[offset..offset + 4]);
        let error = decode_native_mp4(&bytes).unwrap_err();
        assert!(
            matches!(error, CodecError::Decode(_)),
            "{label}: expected decode error, got {error:?}"
        );
        assert!(probe_media(&bytes).is_err(), "{label}: probe must fail");
    };
    let expect_unsupported = |label: &str, mutate: &dyn Fn(&mut [u8])| {
        let mut bytes = base.clone();
        mutate(&mut bytes[offset..offset + 4]);
        let error = decode_native_mp4(&bytes).unwrap_err();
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

    let mut missing = base.clone();
    let tag = find_subslice(&missing, b"av1C").unwrap();
    missing[tag..tag + 4].copy_from_slice(b"av1X");
    assert!(matches!(
        decode_native_mp4(&missing).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(probe_media(&missing).is_err());

    let mut encrypted = base.clone();
    let tag = find_subslice(&encrypted, b"av01").unwrap();
    encrypted[tag..tag + 4].copy_from_slice(b"encv");
    assert!(matches!(
        decode_native_mp4(&encrypted).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        probe_media(&encrypted).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let mut hdr = base.clone();
    let nclx = find_subslice(&hdr, b"nclx").unwrap();
    hdr[nclx + 6..nclx + 8].copy_from_slice(&16u16.to_be_bytes());
    assert!(matches!(
        decode_native_mp4(&hdr).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        probe_media(&hdr).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut full_range = base.clone();
    let nclx = find_subslice(&full_range, b"nclx").unwrap();
    full_range[nclx + 10] |= 0x80;
    assert!(matches!(
        decode_native_mp4(&full_range).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    assert!(decode_native_mp4(&base[..base.len() - 1]).is_err());
    assert!(decode_native_mp4(&base[..base.len() / 2]).is_err());
    let mut corrupt_sample = base.clone();
    let mdat = find_subslice(&corrupt_sample, b"mdat").unwrap();
    corrupt_sample[mdat + 4] = 0x80;
    assert!(matches!(
        decode_native_mp4(&corrupt_sample).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_native_mp4(b"not an mp4").unwrap_err(),
        CodecError::Decode(_)
    ));
}
