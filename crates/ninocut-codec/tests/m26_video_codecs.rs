use std::path::PathBuf;

use ninocut_codec::{
    ContainerFormat, Frame, ProResProfile, decode_hevc_annexb, decode_prores_mov,
    decode_theora_ogv, encode_hevc_annexb, encode_prores_mov, encode_theora_ogv, probe_media,
    probe_media_path, probe_path,
};

fn make_frame(width: u32, height: u32, index: u32, with_alpha: bool) -> Frame {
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
            let alpha = if with_alpha {
                ((x * 7 + y * 5 + index as usize * 11) % 256) as u8
            } else {
                255
            };
            let offset = (y * w + x) * 4;
            rgba[offset] = r;
            rgba[offset + 1] = g;
            rgba[offset + 2] = b;
            rgba[offset + 3] = alpha;
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn channel_mae(left: &Frame, right: &Frame, channels: &[usize]) -> f64 {
    assert_eq!((left.width(), left.height()), (right.width(), right.height()));
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in left.rgba().chunks_exact(4).zip(right.rgba().chunks_exact(4)) {
        for &channel in channels {
            total += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    total as f64 / count.max(1) as f64
}

fn rgb_channels() -> [usize; 3] {
    [0, 1, 2]
}

fn rgba_channels() -> [usize; 4] {
    [0, 1, 2, 3]
}

fn unique_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m26-{tag}-{}-{}.bin",
        std::process::id(),
        std::thread::current().name().unwrap_or("test").replace("::", "-")
    ))
}

#[test]
fn hevc_annexb_multi_frame_roundtrip_probe_and_determinism() {
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index, false)).collect();
    let bytes = encode_hevc_annexb(&frames, 30, 1, 90).unwrap();
    assert!(bytes.starts_with(&[0, 0, 0, 1]));
    assert!(bytes.windows(3).any(|window| window == [0, 0, 1]));
    let again = encode_hevc_annexb(&frames, 30, 1, 90).unwrap();
    assert_eq!(bytes, again, "HEVC encoding must be deterministic");

    let decoded = decode_hevc_annexb(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(frame.rgba().chunks_exact(4).map(|p| p[3]).min(), Some(255));
        let mae = channel_mae(&frame, &frames[index], &rgb_channels());
        assert!(mae < 15.0, "HEVC frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_hevc_annexb(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Hevc);
    assert_eq!(info.video_codec.as_deref(), Some("hevc"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("hevc");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Hevc);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Hevc);
    assert_eq!(path_info.frame_count, Some(3));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn hevc_annexb_odd_dimensions_roundtrip() {
    let frames = vec![make_frame(17, 13, 0, false)];
    let bytes = encode_hevc_annexb(&frames, 24, 1, 90).unwrap();
    let decoded = decode_hevc_annexb(&bytes).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!((decoded[0].width(), decoded[0].height()), (17, 13));
    let mae = channel_mae(&decoded[0], &frames[0], &rgb_channels());
    assert!(mae < 15.0, "odd HEVC RGB MAE {mae} is too high");
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
    assert_eq!(info.video_codec.as_deref(), Some("hevc"));
}

#[test]
fn hevc_annexb_rejects_malformed_input_and_invalid_arguments() {
    let bad_inputs: [&[u8]; 3] = [b"", b"not hevc", &[0u8; 32]];
    for bad in bad_inputs {
        let error = decode_hevc_annexb(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
    }
    let frames = vec![make_frame(16, 16, 0, false)];
    let valid = encode_hevc_annexb(&frames, 30, 1, 80).unwrap();
    let error = decode_hevc_annexb(&valid[..12]).unwrap_err();
    assert_eq!(error.code(), "decode");

    assert_eq!(encode_hevc_annexb(&[], 30, 1, 80).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_hevc_annexb(&frames, 0, 1, 80).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_hevc_annexb(&frames, 30, 0, 80).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_hevc_annexb(&frames, 30, 1, 0).unwrap_err().code(), "encode");
    assert_eq!(encode_hevc_annexb(&frames, 30, 1, 101).unwrap_err().code(), "encode");
    let other = vec![make_frame(16, 8, 0, false), make_frame(16, 16, 1, false)];
    assert_eq!(encode_hevc_annexb(&other, 30, 1, 80).unwrap_err().code(), "invalid_frame");

    let fake = [0u8, 0, 0, 1, 0x40, 0x01, 0x00, 0x00];
    assert_eq!(probe_media(&fake).unwrap_err().code(), "decode");
}

#[test]
fn prores_mov_multi_frame_roundtrip_probe_and_determinism() {
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index, false)).collect();
    let bytes = encode_prores_mov(&frames, 24, 1, ProResProfile::Hq).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"qt  ");
    assert!(bytes.windows(4).any(|window| window == b"apch"));
    let again = encode_prores_mov(&frames, 24, 1, ProResProfile::Hq).unwrap();
    assert_eq!(bytes, again, "ProRes encoding must be deterministic");

    let decoded = decode_prores_mov(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(frame.rgba().chunks_exact(4).map(|p| p[3]).min(), Some(255));
        let mae = channel_mae(&frame, &frames[index], &rgb_channels());
        assert!(mae < 15.0, "ProRes frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_prores_mov(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::ProRes);
    assert_eq!(info.video_codec.as_deref(), Some("prores"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("prores");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::ProRes);
    assert_eq!(probe_media_path(&path).unwrap().container, ContainerFormat::ProRes);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn prores_profiles_alpha_and_odd_dimensions() {
    for profile in ProResProfile::ALL {
        let parsed = ProResProfile::from_name(profile.name()).unwrap();
        assert_eq!(parsed, profile);
        assert_eq!(
            ProResProfile::from_fourcc(&profile.fourcc()),
            Some(profile)
        );
        let alpha = matches!(profile, ProResProfile::P4444 | ProResProfile::P4444Xq);
        let frame = make_frame(16, 16, 1, alpha);
        let frames = vec![frame.clone()];
        let bytes = encode_prores_mov(&frames, 30, 1, profile).unwrap();
        assert!(bytes.windows(4).any(|window| window == &profile.fourcc()[..]));
        let decoded = decode_prores_mov(&bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!((decoded[0].width(), decoded[0].height()), (16, 16));
        let mae = channel_mae(&decoded[0], &frame, &rgb_channels());
        let max_rgb_mae = match profile {
            ProResProfile::Proxy => 24.0,
            ProResProfile::Lt => 20.0,
            _ => 15.0,
        };
        assert!(
            mae < max_rgb_mae,
            "ProRes {profile:?} RGB MAE {mae} is too high"
        );
        if alpha {
            let alpha_mae = channel_mae(&decoded[0], &frame, &[3]);
            assert!(alpha_mae < 8.0, "ProRes {profile:?} alpha MAE {alpha_mae} is too high");
            assert!(decoded[0].rgba().chunks_exact(4).any(|pixel| pixel[3] < 255));
        }
    }

    assert_eq!(ProResProfile::from_name("422").unwrap(), ProResProfile::Standard);
    assert_eq!(ProResProfile::from_name("422hq").unwrap(), ProResProfile::Hq);
    assert_eq!(ProResProfile::from_name("4444xq").unwrap(), ProResProfile::P4444Xq);
    assert_eq!(
        ProResProfile::from_name("4444").unwrap(),
        ProResProfile::P4444
    );
    assert_eq!(ProResProfile::from_name("nope").unwrap_err().code(), "encode");

    let frames = vec![make_frame(17, 13, 0, false)];
    let bytes = encode_prores_mov(&frames, 30, 1, ProResProfile::Hq).unwrap();
    let decoded = decode_prores_mov(&bytes).unwrap();
    assert_eq!((decoded[0].width(), decoded[0].height()), (17, 13));
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
}

#[test]
fn prores_mov_rejects_malformed_input_and_invalid_arguments() {
    let bad_inputs: [&[u8]; 3] = [b"", b"not a movie", &[0u8; 64]];
    for bad in bad_inputs {
        let error = decode_prores_mov(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
    }
    let frames = vec![make_frame(16, 16, 0, false)];
    let valid = encode_prores_mov(&frames, 30, 1, ProResProfile::Standard).unwrap();
    let error = decode_prores_mov(&valid[..valid.len() / 2]).unwrap_err();
    assert_eq!(error.code(), "decode");

    assert_eq!(
        encode_prores_mov(&[], 30, 1, ProResProfile::Standard)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_prores_mov(&frames, 0, 1, ProResProfile::Standard)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_prores_mov(&frames, 30, 0, ProResProfile::Standard)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    let other = vec![make_frame(16, 8, 0, false), make_frame(16, 16, 1, false)];
    assert_eq!(
        encode_prores_mov(&other, 30, 1, ProResProfile::Standard)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );

    let mut fake = Vec::new();
    fake.extend_from_slice(&20u32.to_be_bytes());
    fake.extend_from_slice(b"ftypqt  ");
    fake.extend_from_slice(&0u32.to_be_bytes());
    fake.extend_from_slice(b"stsd");
    fake.extend_from_slice(&[0u8; 12]);
    fake.extend_from_slice(b"apcn");
    assert_eq!(probe_media(&fake).unwrap_err().code(), "decode");
}

#[test]
fn theora_ogv_multi_frame_roundtrip_probe_and_determinism() {
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index, false)).collect();
    let bytes = encode_theora_ogv(&frames, 30, 1, 85).unwrap();
    assert!(bytes.starts_with(b"OggS"));
    assert_eq!(bytes[5] & 0x02, 0x02);
    assert!(bytes.windows(7).any(|window| window == b"\x80theora"));
    let again = encode_theora_ogv(&frames, 30, 1, 85).unwrap();
    assert_eq!(bytes, again, "Theora encoding must be deterministic");

    let decoded = decode_theora_ogv(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(frame.rgba().chunks_exact(4).map(|p| p[3]).min(), Some(255));
        let mae = channel_mae(&frame, &frames[index], &rgb_channels());
        assert!(mae < 25.0, "Theora frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_theora_ogv(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::OggTheora);
    assert_eq!(info.video_codec.as_deref(), Some("theora"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("theora");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::OggTheora);
    assert_eq!(probe_media_path(&path).unwrap().container, ContainerFormat::OggTheora);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn theora_ogv_odd_dimensions_roundtrip() {
    let frames = vec![make_frame(17, 13, 0, false), make_frame(17, 13, 1, false)];
    let bytes = encode_theora_ogv(&frames, 30000, 1001, 85).unwrap();
    let decoded = decode_theora_ogv(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (17, 13));
        let mae = channel_mae(frame, &frames[index], &rgb_channels());
        assert!(mae < 25.0, "odd Theora frame {index} RGB MAE {mae} is too high");
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
    assert_eq!(info.frame_rate, Some((30000, 1001)));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.video_codec.as_deref(), Some("theora"));
}

#[test]
fn theora_ogv_rejects_malformed_input_and_invalid_arguments() {
    let bad_inputs: [&[u8]; 3] = [b"", b"not an ogg stream", &[0u8; 64]];
    for bad in bad_inputs {
        let error = decode_theora_ogv(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
    }
    let frames = vec![make_frame(16, 16, 0, false)];
    let valid = encode_theora_ogv(&frames, 30, 1, 80).unwrap();
    let error = decode_theora_ogv(&valid[..valid.len() / 2]).unwrap_err();
    assert_eq!(error.code(), "decode");
    let mut corrupted = valid.clone();
    corrupted[22] ^= 0xff;
    assert_eq!(decode_theora_ogv(&corrupted).unwrap_err().code(), "decode");

    assert_eq!(
        encode_theora_ogv(&[], 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_theora_ogv(&frames, 0, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_theora_ogv(&frames, 30, 0, 80).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_theora_ogv(&frames, 30, 1, 0).unwrap_err().code(),
        "encode"
    );
    assert_eq!(
        encode_theora_ogv(&frames, 30, 1, 101).unwrap_err().code(),
        "encode"
    );
    let other = vec![make_frame(16, 8, 0, false), make_frame(16, 16, 1, false)];
    assert_eq!(
        encode_theora_ogv(&other, 30, 1, 80).unwrap_err().code(),
        "invalid_frame"
    );
}

#[test]
fn prores_4444_alpha_roundtrip_is_preserved() {
    let frame = make_frame(24, 16, 2, true);
    let frames = vec![frame.clone()];
    let bytes = encode_prores_mov(&frames, 30, 1, ProResProfile::P4444).unwrap();
    let decoded = decode_prores_mov(&bytes).unwrap();
    let rgb_mae = channel_mae(&decoded[0], &frame, &rgb_channels());
    let alpha_mae = channel_mae(&decoded[0], &frame, &rgba_channels());
    assert!(rgb_mae < 15.0, "ProRes 4444 RGB MAE {rgb_mae} is too high");
    assert!(alpha_mae < 10.0, "ProRes 4444 RGBA MAE {alpha_mae} is too high");
    assert!(decoded[0].rgba().chunks_exact(4).any(|pixel| pixel[3] < 128));
}
