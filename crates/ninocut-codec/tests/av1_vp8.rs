use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, decode_av1_ivf, decode_vp8_ivf, encode_av1_ivf,
    encode_vp8_ivf, probe_media, probe_media_path, probe_path,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-av1-vp8-{label}-{}-{unique}",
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
        let difference =
            (source_sum as f64 / pixels - target_sum as f64 / pixels).abs();
        worst = worst.max(difference);
    }
    worst
}

fn manual_ivf(
    fourcc: &[u8; 4],
    width: u16,
    height: u16,
    fps_numerator: u32,
    fps_denominator: u32,
    declared_frame_count: u32,
    frames: &[&[u8]],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"DKIF");
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(fourcc);
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(&fps_numerator.to_le_bytes());
    bytes.extend_from_slice(&fps_denominator.to_le_bytes());
    bytes.extend_from_slice(&declared_frame_count.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for (index, frame) in frames.iter().enumerate() {
        bytes.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(index as u64).to_le_bytes());
        bytes.extend_from_slice(frame);
    }
    bytes
}

#[test]
fn vp8_ivf_round_trips_odd_multiframe_and_probes() {
    let frames = synthetic_frames(33, 17);
    let first = encode_vp8_ivf(&frames, 30_000, 1_001, 90).unwrap();
    let second = encode_vp8_ivf(&frames, 30_000, 1_001, 90).unwrap();
    assert_eq!(first, second, "VP8 IVF encoding must be deterministic");
    assert_eq!(&first[0..4], b"DKIF");
    assert_eq!(&first[8..12], b"VP80");

    let decoded = decode_vp8_ivf(&first).unwrap();
    assert_eq!(decoded.len(), frames.len());
    let decoded_again = decode_vp8_ivf(&first).unwrap();
    assert_eq!(decoded, decoded_again, "VP8 decoding must be deterministic");
    for (index, (original, output)) in frames.iter().zip(decoded.iter()).enumerate() {
        assert_eq!((output.width(), output.height()), (33, 17));
        assert_eq!(output.rgba().len(), original.rgba().len());
        assert!(output.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        let mean_error = mean_abs_error(original, output);
        assert!(
            mean_error < 30.0,
            "VP8 frame {index} mean error too high: {mean_error}"
        );
        let color_difference = mean_channel_difference(original, output);
        assert!(
            color_difference < 12.0,
            "VP8 frame {index} mean colour difference too high: {color_difference}"
        );
    }

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::IvfVp8);
    assert_eq!((info.width, info.height), (Some(33), Some(17)));
    assert_eq!(info.frame_rate, Some((30_000, 1_001)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("vp8"));

    let directory = temp_dir("vp8");
    let path = directory.join("clip.ivf");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::IvfVp8);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::IvfVp8);
    assert_eq!((path_info.width, path_info.height), (Some(33), Some(17)));
    assert_eq!(path_info.frame_count, Some(3));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn av1_ivf_round_trips_odd_multiframe_and_probes() {
    let frames = synthetic_frames(17, 9);
    let first = encode_av1_ivf(&frames, 24, 1, 85).unwrap();
    let second = encode_av1_ivf(&frames, 24, 1, 85).unwrap();
    assert_eq!(first, second, "AV1 IVF encoding must be deterministic");
    assert_eq!(&first[0..4], b"DKIF");
    assert_eq!(&first[8..12], b"AV01");

    let decoded = decode_av1_ivf(&first).unwrap();
    assert_eq!(decoded.len(), frames.len());
    let decoded_again = decode_av1_ivf(&first).unwrap();
    assert_eq!(decoded, decoded_again, "AV1 decoding must be deterministic");
    for (index, (original, output)) in frames.iter().zip(decoded.iter()).enumerate() {
        assert_eq!((output.width(), output.height()), (17, 9));
        assert_eq!(output.rgba().len(), original.rgba().len());
        assert!(output.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        let mean_error = mean_abs_error(original, output);
        assert!(
            mean_error < 30.0,
            "AV1 frame {index} mean error too high: {mean_error}"
        );
        let color_difference = mean_channel_difference(original, output);
        assert!(
            color_difference < 12.0,
            "AV1 frame {index} mean colour difference too high: {color_difference}"
        );
    }

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::IvfAv1);
    assert_eq!((info.width, info.height), (Some(17), Some(9)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("av1"));

    let directory = temp_dir("av1");
    let path = directory.join("clip.ivf");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::IvfAv1);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::IvfAv1);
    assert_eq!((path_info.width, path_info.height), (Some(17), Some(9)));
    assert_eq!(path_info.frame_count, Some(3));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn vp8_and_av1_reject_invalid_encode_inputs() {
    type EncodeFn = fn(&[Frame], u32, u32, u8) -> Result<Vec<u8>, CodecError>;
    let codecs: [EncodeFn; 2] = [encode_vp8_ivf, encode_av1_ivf];
    let frames = vec![gradient_frame(16, 16, 0), gradient_frame(16, 16, 20)];
    for encode in codecs {
        assert_eq!(
            encode(&[], 30, 1, 80).unwrap_err().code(),
            "invalid_frame"
        );
        assert_eq!(
            encode(&frames, 0, 1, 80).unwrap_err().code(),
            "invalid_frame"
        );
        assert_eq!(
            encode(&frames, 30, 0, 80).unwrap_err().code(),
            "invalid_frame"
        );
        assert_eq!(encode(&frames, 30, 1, 0).unwrap_err().code(), "encode");
        assert_eq!(encode(&frames, 30, 1, 101).unwrap_err().code(), "encode");

        let mismatched = vec![
            gradient_frame(16, 16, 0),
            gradient_frame(16, 17, 20),
        ];
        assert_eq!(
            encode(&mismatched, 30, 1, 80).unwrap_err().code(),
            "invalid_frame"
        );

        let oversized = vec![Frame::new(16_385, 1, vec![0; 16_385 * 4]).unwrap()];
        assert!(matches!(
            encode(&oversized, 30, 1, 80).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
}

fn assert_ivf_rejections(
    decode: fn(&[u8]) -> Result<Vec<Frame>, CodecError>,
    fourcc: [u8; 4],
) {
    let payload = [0u8; 4];
    let valid_shape = manual_ivf(&fourcc, 16, 16, 30, 1, 1, &[&payload]);
    assert!(matches!(
        decode(&valid_shape).unwrap_err(),
        CodecError::Decode(_) | CodecError::Unsupported(_)
    ));
    assert!(matches!(decode(&[]).unwrap_err(), CodecError::Decode(_)));
    assert!(matches!(
        decode(&valid_shape[..31]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut bad_magic = valid_shape.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        decode(&bad_magic).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut bad_version = valid_shape.clone();
    bad_version[4] = 1;
    assert!(matches!(
        decode(&bad_version).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut bad_header_len = valid_shape.clone();
    bad_header_len[6..8].copy_from_slice(&31u16.to_le_bytes());
    assert!(matches!(
        decode(&bad_header_len).unwrap_err(),
        CodecError::Decode(_)
    ));
    bad_header_len[6..8].copy_from_slice(&1000u16.to_le_bytes());
    assert!(matches!(
        decode(&bad_header_len).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut wrong_fourcc = valid_shape.clone();
    let other_fourcc = if &fourcc == b"VP80" { *b"AV01" } else { *b"VP80" };
    wrong_fourcc[8..12].copy_from_slice(&other_fourcc);
    assert!(matches!(
        decode(&wrong_fourcc).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let mut zero_width = valid_shape.clone();
    zero_width[12..14].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(
        decode(&zero_width).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut zero_height = valid_shape.clone();
    zero_height[14..16].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(
        decode(&zero_height).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut zero_timebase = valid_shape.clone();
    zero_timebase[16..20].copy_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        decode(&zero_timebase).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut zero_timebase_num = valid_shape.clone();
    zero_timebase_num[20..24].copy_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        decode(&zero_timebase_num).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut mismatched_count = valid_shape.clone();
    mismatched_count[24..28].copy_from_slice(&2u32.to_le_bytes());
    assert!(matches!(
        decode(&mismatched_count).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut oversize_count = valid_shape.clone();
    oversize_count[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        decode(&oversize_count).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let mut oversize_dimensions = valid_shape.clone();
    oversize_dimensions[12..14].copy_from_slice(&u16::MAX.to_le_bytes());
    oversize_dimensions[14..16].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(matches!(
        decode(&oversize_dimensions).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    assert!(matches!(
        decode(&valid_shape[..valid_shape.len() - 1]).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut trailing_header = valid_shape.clone();
    trailing_header.extend_from_slice(&[0u8; 3]);
    assert!(matches!(
        decode(&trailing_header).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut zero_payload = valid_shape.clone();
    zero_payload[32..36].copy_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        decode(&zero_payload).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut huge_payload = valid_shape.clone();
    huge_payload[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        decode(&huge_payload[..valid_shape.len()]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let no_frames = manual_ivf(&fourcc, 16, 16, 30, 1, 0, &[]);
    assert!(matches!(
        decode(&no_frames).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut probe_bad = valid_shape.clone();
    probe_bad[0] = b'X';
    assert!(probe_media(&probe_bad).is_err());
}

#[test]
fn vp8_ivf_rejects_malformed_and_oversized_inputs() {
    assert_ivf_rejections(decode_vp8_ivf, *b"VP80");
}

#[test]
fn av1_ivf_rejects_malformed_and_oversized_inputs() {
    assert_ivf_rejections(decode_av1_ivf, *b"AV01");
}
