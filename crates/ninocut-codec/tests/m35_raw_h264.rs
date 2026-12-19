use std::path::PathBuf;

use ninocut_codec::{
    ContainerFormat, Frame, decode_h264_annexb, encode_h264_annexb, encode_hevc_annexb,
    probe_media, probe_media_path, probe_path,
};

fn make_frame(width: u32, height: u32, index: u32) -> Frame {
    let w = width as usize;
    let h = height as usize;
    let mut rgba = vec![255u8; w * h * 4];
    let box_x = (index as usize * 3) % w;
    let box_y = (index as usize * 2) % h;
    for y in 0..h {
        for x in 0..w {
            let xf = if w > 1 { x * 255 / (w - 1) } else { 128 };
            let yf = if h > 1 { y * 255 / (h - 1) } else { 128 };
            let mut r = (xf / 2 + 40) as u8;
            let mut g = (yf / 2 + 50) as u8;
            let mut b = ((xf + yf) / 4 + 60) as u8;
            if x >= box_x && x < box_x + 5 && y >= box_y && y < box_y + 4 {
                r = 225;
                g = 175;
                b = 90;
            }
            let offset = (y * w + x) * 4;
            rgba[offset] = r;
            rgba[offset + 1] = g;
            rgba[offset + 2] = b;
            rgba[offset + 3] = 255;
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn rgb_mae(left: &Frame, right: &Frame) -> f64 {
    assert_eq!((left.width(), left.height()), (right.width(), right.height()));
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in left.rgba().chunks_exact(4).zip(right.rgba().chunks_exact(4)) {
        for channel in 0..3 {
            total += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    total as f64 / count.max(1) as f64
}

fn unique_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m35-{tag}-{}-{}.h264",
        std::process::id(),
        std::thread::current().name().unwrap_or("test").replace("::", "-")
    ))
}

#[test]
fn h264_annexb_roundtrip_probe_determinism_and_even_dimensions() {
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index)).collect();
    let bytes = encode_h264_annexb(&frames, 30, 1, 90).unwrap();
    assert!(bytes.starts_with(&[0, 0, 0, 1]));
    assert_eq!(bytes[4] & 0x1f, 7, "stream must start with an SPS NAL");
    assert!(bytes.windows(4).any(|window| window == [0, 0, 0, 1]));
    let again = encode_h264_annexb(&frames, 30, 1, 90).unwrap();
    assert_eq!(bytes, again, "H.264 Annex-B encoding must be deterministic");

    let decoded = decode_h264_annexb(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(frame.rgba().chunks_exact(4).map(|pixel| pixel[3]).min(), Some(255));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 15.0, "H.264 frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_h264_annexb(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::H264);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("roundtrip");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::H264);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::H264);
    assert_eq!(path_info.frame_count, Some(3));
    let _ = std::fs::remove_file(&path);

    let single = vec![make_frame(16, 16, 0)];
    let ntsc = encode_h264_annexb(&single, 30_000, 1_001, 80).unwrap();
    let ntsc_info = probe_media(&ntsc).unwrap();
    assert_eq!(ntsc_info.frame_rate, Some((30_000, 1_001)));
}

#[test]
fn h264_annexb_odd_dimensions_roundtrip_via_dimension_sei() {
    let frames = vec![make_frame(17, 13, 0), make_frame(17, 13, 1)];
    let bytes = encode_h264_annexb(&frames, 24, 1, 90).unwrap();
    assert!(
        bytes.windows(16).any(|window| window == b"NINOCUT-H264DIM1"),
        "odd-dimension stream must carry the NinoCut dimension SEI"
    );
    let decoded = decode_h264_annexb(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (17, 13));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 15.0, "odd H.264 RGB MAE {mae} is too high");
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::H264);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(2));
}

#[test]
fn h264_annexb_rejects_malformed_truncated_and_invalid_arguments() {
    for bad in [&b""[..], &b"not h264"[..], &[0u8; 32][..]] {
        let error = decode_h264_annexb(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
    }
    let frames = vec![make_frame(16, 16, 0)];
    let valid = encode_h264_annexb(&frames, 30, 1, 80).unwrap();
    assert_eq!(decode_h264_annexb(&valid[..12]).unwrap_err().code(), "decode");
    let mut garbage_prefix = vec![1, 2, 3, 4];
    garbage_prefix.extend_from_slice(&valid);
    assert_eq!(
        decode_h264_annexb(&garbage_prefix).unwrap_err().code(),
        "decode"
    );
    let mut empty_unit = valid[..8].to_vec();
    empty_unit.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1]);
    assert_eq!(decode_h264_annexb(&empty_unit).unwrap_err().code(), "decode");

    assert_eq!(
        encode_h264_annexb(&[], 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_h264_annexb(&frames, 0, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_h264_annexb(&frames, 30, 0, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_h264_annexb(&frames, 30, 1, 0).unwrap_err().code(),
        "encode"
    );
    assert_eq!(
        encode_h264_annexb(&frames, 30, 1, 101).unwrap_err().code(),
        "encode"
    );
    let mismatched = vec![make_frame(16, 16, 0), make_frame(16, 8, 1)];
    assert_eq!(
        encode_h264_annexb(&mismatched, 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
}

#[test]
fn h264_annexb_detection_does_not_mislabel_hevc_or_garbage_annexb() {
    let frames = vec![make_frame(32, 24, 0)];
    let hevc = encode_hevc_annexb(&frames, 30, 1, 80).unwrap();
    let info = probe_media(&hevc).unwrap();
    assert_eq!(info.container, ContainerFormat::Hevc);
    assert!(decode_h264_annexb(&hevc).is_err());

    let garbage_annexb = [
        0u8, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80,
    ];
    let error = probe_media(&garbage_annexb).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert_eq!(decode_h264_annexb(&garbage_annexb).unwrap_err().code(), "decode");
}
