//! M35 codec coverage: DNxHD/DNxHR (VC-3) in QuickTime MOV.
//!
//! Covers deterministic multi-frame encode/probe/decode, all encoder profiles,
//! BT.709 Y'CbCr and 4:4:4 RGB conversion, alpha handling, odd-raster rules,
//! PCM16 audio mux/demux for sowt and lpcm v2, malformed/truncated/trailing
//! input rejection, limits, typed errors, AVdh parsing, and ProRes regression.

use std::path::PathBuf;

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, DnxProfile, Frame, ProResProfile,
    decode_dnx_mov, decode_dnx_mov_with_audio, decode_prores_mov, encode_dnx_mov,
    encode_dnx_mov_with_audio, encode_prores_mov, probe_media, probe_media_path, probe_path,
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

fn rgb_channels() -> [usize; 3] {
    [0, 1, 2]
}

fn channel_mae(actual: &Frame, expected: &Frame, channels: &[usize]) -> f64 {
    assert_eq!(actual.width(), expected.width());
    assert_eq!(actual.height(), expected.height());
    let mut sum = 0u64;
    let mut count = 0u64;
    for (a, b) in actual
        .rgba()
        .chunks_exact(4)
        .zip(expected.rgba().chunks_exact(4))
    {
        for &channel in channels {
            sum += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    sum as f64 / count as f64
}

fn unique_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m35-dnx-{}-{label}.mov",
        std::process::id()
    ))
}

fn find_fourcc(bytes: &[u8], tag: &[u8; 4]) -> usize {
    bytes
        .windows(4)
        .position(|window| window == tag)
        .unwrap_or_else(|| panic!("missing fourcc {tag:?}"))
}

fn read_be_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn patch_be_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn patch_be_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

#[test]
fn dnx_mov_multi_frame_roundtrip_probe_and_determinism() {
    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(32, 24, index, false))
        .collect();
    let bytes = encode_dnx_mov(&frames, 24, 1, DnxProfile::Hq).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"qt  ");
    assert!(bytes.windows(4).any(|window| window == b"AVdn"));
    assert!(bytes.windows(4).any(|window| window == b"fiel"));
    assert!(bytes.windows(4).any(|window| window == b"colr"));
    assert!(!bytes.windows(4).any(|window| window == b"apch"));
    assert!(!bytes.windows(4).any(|window| window == b"apcn"));

    let again = encode_dnx_mov(&frames, 24, 1, DnxProfile::Hq).unwrap();
    assert_eq!(bytes, again, "DNx encoding must be deterministic");

    let decoded = decode_dnx_mov(&bytes).unwrap();
    let (decoded_with_audio, audio) = decode_dnx_mov_with_audio(&bytes).unwrap();
    assert!(audio.is_none());
    assert_eq!(decoded_with_audio, decoded);
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(
            frame.rgba().chunks_exact(4).map(|pixel| pixel[3]).min(),
            Some(255)
        );
        let mae = channel_mae(frame, &frames[index], &rgb_channels());
        assert!(mae < 20.0, "DNx frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_dnx_mov(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Dnx);
    assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("roundtrip");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Dnx);
    assert_eq!(
        probe_media_path(&path).unwrap().container,
        ContainerFormat::Dnx
    );
    let _ = std::fs::remove_file(&path);

    // Decoding accepts AVdh sample entries in addition to the encoded AVdn.
    let mut avdh = bytes.clone();
    let entry = find_fourcc(&avdh, b"AVdn");
    avdh[entry..entry + 4].copy_from_slice(b"AVdh");
    assert_eq!(probe_media(&avdh).unwrap().container, ContainerFormat::Dnx);
    assert_eq!(decode_dnx_mov(&avdh).unwrap(), decoded);
}

#[test]
fn dnx_profiles_alias_alpha_and_raster_rules() {
    for (alias, expected) in [
        ("lb", DnxProfile::Lb),
        ("DNxHR LB", DnxProfile::Lb),
        ("1274", DnxProfile::Lb),
        ("sq", DnxProfile::Sq),
        ("dnxhr-sq", DnxProfile::Sq),
        ("1273", DnxProfile::Sq),
        ("hq", DnxProfile::Hq),
        ("DNxHR HQ", DnxProfile::Hq),
        ("1272", DnxProfile::Hq),
        ("hqx", DnxProfile::Hqx),
        ("DNxHR HQX", DnxProfile::Hqx),
        ("1271", DnxProfile::Hqx),
        ("444", DnxProfile::R444),
        ("dnxhr444", DnxProfile::R444),
        ("r444", DnxProfile::R444),
        ("1270", DnxProfile::R444),
    ] {
        assert_eq!(DnxProfile::from_name(alias).unwrap(), expected, "{alias}");
    }
    let unknown = DnxProfile::from_name("nope").unwrap_err();
    assert_eq!(unknown.code(), "encode");
    assert!(unknown.to_string().contains("unknown DNx profile 'nope'"));

    let mut cids = Vec::new();
    for profile in DnxProfile::ALL {
        assert_eq!(DnxProfile::from_name(profile.name()).unwrap(), profile);
        cids.push(profile.cid());
        let expected_depth = if matches!(profile, DnxProfile::Hqx | DnxProfile::R444) {
            10
        } else {
            8
        };
        assert_eq!(profile.bit_depth(), expected_depth);
        let frame = make_frame(16, 16, 7, true);
        let bytes = encode_dnx_mov(std::slice::from_ref(&frame), 30, 1, profile).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Dnx);
        assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
        let decoded = decode_dnx_mov(&bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert!(
            decoded[0].rgba().chunks_exact(4).all(|pixel| pixel[3] == 255),
            "alpha must be ignored and output opaque for {profile:?}"
        );
        let mae = channel_mae(&decoded[0], &frame, &rgb_channels());
        let limit = match profile {
            DnxProfile::Lb => 30.0,
            DnxProfile::Sq => 25.0,
            _ => 20.0,
        };
        assert!(
            mae < limit,
            "DNx {profile:?} RGB MAE {mae} is too high"
        );
    }
    assert_eq!(cids, vec![1274, 1273, 1272, 1271, 1270]);

    let odd = vec![make_frame(17, 13, 0, false)];
    for profile in [
        DnxProfile::Lb,
        DnxProfile::Sq,
        DnxProfile::Hq,
        DnxProfile::Hqx,
    ] {
        let error = encode_dnx_mov(&odd, 30, 1, profile).unwrap_err();
        assert_eq!(error.code(), "unsupported");
        assert!(
            error.to_string().contains("requires an even width"),
            "unexpected odd-width error: {error}"
        );
    }
    let bytes = encode_dnx_mov(&odd, 30, 1, DnxProfile::R444).unwrap();
    let decoded = decode_dnx_mov(&bytes).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!((decoded[0].width(), decoded[0].height()), (17, 13));
    let mae = channel_mae(&decoded[0], &odd[0], &rgb_channels());
    assert!(mae < 25.0, "DNx 444 odd RGB MAE {mae} is too high");
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));

    let wide = Frame::new(16_386, 2, vec![0u8; 16_386 * 2 * 4]).unwrap();
    let error = encode_dnx_mov(std::slice::from_ref(&wide), 30, 1, DnxProfile::Hq).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("16384"));

    let tiny = make_frame(2, 2, 0, false);
    let many = vec![tiny; 100_001];
    let error = encode_dnx_mov(&many, 30, 1, DnxProfile::Hq).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("100000"));

    let frame = vec![make_frame(16, 16, 0, false)];
    assert_eq!(
        encode_dnx_mov(&[], 30, 1, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_dnx_mov(&frame, 0, 1, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_dnx_mov(&frame, 30, 0, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    let mismatched = vec![
        make_frame(16, 16, 0, false),
        make_frame(16, 8, 1, false),
    ];
    assert_eq!(
        encode_dnx_mov(&mismatched, 30, 1, DnxProfile::Hq)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
}

#[test]
fn dnx_mov_audio_track_roundtrip_metadata_and_limits() {
    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(16, 16, index, false))
        .collect();
    let cases: [(u32, u16, &[u8; 4]); 4] = [
        (8_000, 1, b"sowt"),
        (44_100, 2, b"sowt"),
        (96_000, 2, b"lpcm"),
        (192_000, 1, b"lpcm"),
    ];
    for (sample_rate, channels, expected_tag) in cases {
        let samples: Vec<i16> = (0..1_000 * usize::from(channels))
            .map(|index| (((index as i32 * 137) % 60_001) - 30_000) as i16)
            .collect();
        let audio = AudioBuffer::new(sample_rate, channels, samples).unwrap();
        let bytes = encode_dnx_mov_with_audio(
            &frames,
            24,
            1,
            DnxProfile::Hqx,
            Some(&audio),
        )
        .unwrap();
        let again = encode_dnx_mov_with_audio(
            &frames,
            24,
            1,
            DnxProfile::Hqx,
            Some(&audio),
        )
        .unwrap();
        assert_eq!(bytes, again, "DNx audio mux must be deterministic");
        assert!(bytes.windows(4).any(|window| window == b"soun"));
        assert!(
            bytes.windows(4).any(|window| window == expected_tag),
            "missing expected audio sample entry for {sample_rate} Hz"
        );
        assert!(!bytes.windows(4).any(|window| window == b"elst"));

        let (decoded_frames, decoded_audio) = decode_dnx_mov_with_audio(&bytes).unwrap();
        assert_eq!(decoded_frames.len(), frames.len());
        assert_eq!(decoded_audio.as_ref(), Some(&audio));
        assert_eq!(decode_dnx_mov(&bytes).unwrap().len(), frames.len());

        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Dnx);
        assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, Some(16));
        assert_eq!(info.audio_sample_frames, Some(1_000));
        let audio_ms = 1_000u64 * 1_000 / u64::from(sample_rate);
        assert_eq!(info.audio_duration_ms, Some(audio_ms));
        assert_eq!(info.duration_ms, Some(125));
    }

    let too_slow = AudioBuffer::new(4_000, 1, vec![0; 16]).unwrap();
    let error = encode_dnx_mov_with_audio(
        &frames,
        30,
        1,
        DnxProfile::Hq,
        Some(&too_slow),
    )
    .unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(
        error.to_string().contains("sample rate"),
        "unexpected sample-rate error: {error}"
    );
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    let error = encode_dnx_mov_with_audio(
        &frames,
        30,
        1,
        DnxProfile::Hq,
        Some(&empty),
    )
    .unwrap_err();
    assert_eq!(error.code(), "encode");
}

#[test]
fn dnx_mov_rejects_malformed_truncated_trailing_and_unsupported_inputs() {
    for bad in [&b""[..], &b"not a movie"[..], &[0u8; 64][..]] {
        let error = decode_dnx_mov(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
    }

    let frames = vec![make_frame(16, 16, 0, false)];
    let valid = encode_dnx_mov(&frames, 30, 1, DnxProfile::Hq).unwrap();

    let error = decode_dnx_mov(&valid[..valid.len() / 2]).unwrap_err();
    assert_eq!(error.code(), "decode");

    let mut junk = valid.clone();
    junk.extend_from_slice(&[1, 2, 3]);
    assert_eq!(decode_dnx_mov(&junk).unwrap_err().code(), "decode");

    let stsz = find_fourcc(&valid, b"stsz");
    let sample_size = read_be_u32(&valid, stsz + 16);
    let mdat_tag = valid
        .windows(4)
        .rposition(|window| window == b"mdat")
        .expect("mdat tag");
    let mdat_start = mdat_tag - 4;
    let mdat_size = read_be_u32(&valid, mdat_start);

    let mut trailing = valid.clone();
    patch_be_u32(&mut trailing, stsz + 16, sample_size + 1);
    patch_be_u32(&mut trailing, mdat_start, mdat_size + 1);
    trailing.push(0xAA);
    let error = decode_dnx_mov(&trailing).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("trailing bytes"),
        "unexpected trailing sample error: {error}"
    );

    let mut truncated = valid.clone();
    patch_be_u32(&mut truncated, stsz + 16, sample_size - 1);
    let error = decode_dnx_mov(&truncated).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("truncated"),
        "unexpected truncated sample error: {error}"
    );

    let mut corrupt = valid.clone();
    let sample_start = mdat_tag + 4;
    for byte in &mut corrupt[sample_start..sample_start + 16] {
        *byte = 0;
    }
    let error = decode_dnx_mov(&corrupt).unwrap_err();
    assert_eq!(error.code(), "decode");

    let avdn = find_fourcc(&valid, b"AVdn");
    let mut mismatch = valid.clone();
    patch_be_u16(&mut mismatch, avdn + 28, 32);
    let error = decode_dnx_mov(&mismatch).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("expected 32x16"),
        "unexpected dimension mismatch error: {error}"
    );

    let mut no_dnx = valid.clone();
    no_dnx[avdn..avdn + 4].copy_from_slice(b"avc1");
    assert_eq!(decode_dnx_mov(&no_dnx).unwrap_err().code(), "decode");

    let audio = AudioBuffer::new(44_100, 1, vec![1, 2, 3, 4]).unwrap();
    let with_audio = encode_dnx_mov_with_audio(
        &frames,
        30,
        1,
        DnxProfile::Hq,
        Some(&audio),
    )
    .unwrap();
    let mut wrong_audio = with_audio;
    let sowt = find_fourcc(&wrong_audio, b"sowt");
    wrong_audio[sowt..sowt + 4].copy_from_slice(b"twos");
    let error = decode_dnx_mov(&wrong_audio).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("twos"), "{error}");

    for tag in [b"AVdn", b"AVdh"] {
        let mut fake = Vec::new();
        fake.extend_from_slice(&20u32.to_be_bytes());
        fake.extend_from_slice(b"ftyp");
        fake.extend_from_slice(b"qt  ");
        fake.extend_from_slice(&0u32.to_be_bytes());
        fake.extend_from_slice(b"stsd");
        fake.extend_from_slice(&[0u8; 12]);
        fake.extend_from_slice(tag);
        assert_eq!(probe_media(&fake).unwrap_err().code(), "decode");
    }
}

#[test]
fn prores_mov_regression_still_classifies_and_decodes() {
    let frames = vec![make_frame(16, 16, 0, false)];
    let bytes = encode_prores_mov(&frames, 30, 1, ProResProfile::Hq).unwrap();
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::ProRes);
    assert_eq!(info.video_codec.as_deref(), Some("prores"));
    assert_eq!(decode_prores_mov(&bytes).unwrap().len(), 1);
}
