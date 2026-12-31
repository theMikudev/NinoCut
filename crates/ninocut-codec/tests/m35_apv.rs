//! M35 codec coverage: raw APV (Advanced Professional Video, RFC 9924)
//! Access Units (.apv).
//!
//! Covers deterministic encode/probe/decode for every RFC 9924 profile,
//! direct and au_size-prefixed Access Unit framing, profile/chroma/depth and
//! raster rules, QP validation, alpha/monochrome handling, typed malformed /
//! truncated / trailing / unsupported errors, and bounded budgets.

use std::path::PathBuf;

use ninocut_codec::{
    ApvProfile, CodecError, ContainerFormat, Frame, MAX_APV_BYTES, MAX_APV_FRAMES,
    MAX_APV_PIXELS, MAX_APV_PBUS_PER_AU, decode_apv, encode_apv, probe_apv, probe_media,
    probe_media_path, probe_path,
};

fn make_frame(width: u32, height: u32, index: u32, with_alpha: bool) -> Frame {
    let w = width as usize;
    let h = height as usize;
    let mut rgba = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let xf = if w > 1 { x * 255 / (w - 1) } else { 128 };
            let yf = if h > 1 { y * 255 / (h - 1) } else { 128 };
            let r = (xf / 2 + 40 + index as usize * 5) as u8;
            let g = (yf / 2 + 50 + index as usize * 3) as u8;
            let b = (((xf + yf) / 4 + 60) % 256) as u8;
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
    Frame::new(width, height, rgba).expect("frame")
}

fn solid_frame(width: u32, height: u32, rgba: [u8; 4]) -> Frame {
    Frame::new(width, height, rgba.repeat((width * height) as usize)).expect("frame")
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
        "ninocut-m35-apv-{}-{label}.apv",
        std::process::id()
    ))
}

/// Offset of the primary frame header payload from the start of an
/// au_size-prefixed single-Access-Unit stream.
fn primary_payload_offset(bytes: &[u8]) -> usize {
    assert_eq!(&bytes[4..8], b"aPv1");
    let au = &bytes[4..];
    let mut pos = 4usize;
    loop {
        let pbu_size =
            u32::from_be_bytes(au[pos..pos + 4].try_into().unwrap()) as usize;
        let pbu_type = au[pos + 4];
        if matches!(pbu_type, 1 | 2 | 25) {
            return 4 + pos + 8;
        }
        pos += 4 + pbu_size;
    }
}

fn mutate_payload(bytes: &[u8], offset: usize, value: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let base = primary_payload_offset(&out) + offset;
    out[base..base + value.len()].copy_from_slice(value);
    out
}

fn wrap_au(au: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + au.len());
    out.extend_from_slice(&(au.len() as u32).to_be_bytes());
    out.extend_from_slice(au);
    out
}

fn assert_decode_error(bytes: &[u8], code: &str) {
    let error = decode_apv(bytes).expect_err("expected typed error");
    assert_eq!(error.code(), code, "unexpected error: {error}");
}

#[test]
fn apv_profiles_roundtrip_probe_and_determinism() {
    assert_eq!(MAX_APV_BYTES, 1024 * 1024 * 1024);
    assert_eq!(MAX_APV_FRAMES, 100_000);
    assert_eq!(MAX_APV_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_APV_PBUS_PER_AU, 4096);

    let frames = vec![
        make_frame(16, 16, 0, true),
        make_frame(16, 16, 1, true),
    ];
    let mut encoded_by_profile = Vec::new();
    for profile in ApvProfile::ALL {
        let bytes = encode_apv(&frames, profile, Some(20)).expect("encode");
        let bytes_again = encode_apv(&frames, profile, Some(20)).expect("encode again");
        assert_eq!(bytes, bytes_again, "{} encode must be deterministic", profile.name());
        encoded_by_profile.push((profile, bytes.clone()));

        // Raw framing: 32-bit big-endian au_size followed by the aPv1
        // signature; the first Access Unit records the first frame.
        assert_eq!(&bytes[4..8], b"aPv1");
        let first_au_size =
            u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
        assert!(first_au_size > 4 && first_au_size + 4 < bytes.len());
        let second_size_offset = 4 + first_au_size;
        let second_au_size = u32::from_be_bytes(
            bytes[second_size_offset..second_size_offset + 4]
                .try_into()
                .unwrap(),
        ) as usize;
        assert_eq!(second_size_offset + 4 + second_au_size, bytes.len());
        assert_eq!(
            &bytes[second_size_offset + 4..second_size_offset + 8],
            b"aPv1"
        );

        // probe_apv / probe_media report the raw APV contract.
        let info = probe_apv(&bytes).expect("probe_apv");
        assert_eq!(info.container, ContainerFormat::Apv);
        assert_eq!(info.width, Some(16));
        assert_eq!(info.height, Some(16));
        assert_eq!(info.frame_rate, None);
        assert_eq!(info.frame_count, Some(2));
        assert_eq!(info.has_video, true);
        assert_eq!(info.has_audio, false);
        assert_eq!(info.video_codec.as_deref(), Some("apv"));
        assert_eq!(probe_media(&bytes).unwrap().container, ContainerFormat::Apv);
        assert_eq!(probe_media(&bytes).unwrap().frame_count, Some(2));

        // Decode roundtrip: dimensions, frame count, RGB closeness, and
        // straight-alpha handling.
        let decoded = decode_apv(&bytes).expect("decode");
        assert_eq!(decoded.len(), 2, "{} frame count", profile.name());
        let alpha_profile = matches!(
            profile,
            ApvProfile::P444410 | ApvProfile::P444412
        );
        for (index, output) in decoded.iter().enumerate() {
            assert_eq!(output.width(), 16);
            assert_eq!(output.height(), 16);
            let mae = channel_mae(output, &frames[index], &[0, 1, 2]);
            assert!(
                mae < 40.0,
                "{} frame {index} RGB MAE {mae}",
                profile.name()
            );
            if alpha_profile {
                let alpha_mae = channel_mae(output, &frames[index], &[3]);
                assert!(
                    alpha_mae < 20.0,
                    "{} frame {index} alpha MAE {alpha_mae}",
                    profile.name()
                );
            } else {
                assert!(
                    output.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255),
                    "{} frame {index} must decode opaque",
                    profile.name()
                );
            }
        }
    }

    // Every profile emits distinct profile_idc values, and the encoded
    // streams are not all identical.
    let mut unique = std::collections::BTreeSet::new();
    for (profile, bytes) in &encoded_by_profile {
        assert!(!bytes.is_empty(), "{} encoded empty", profile.name());
        unique.insert(profile.idc());
    }
    assert_eq!(unique.len(), ApvProfile::ALL.len());
    assert!(
        encoded_by_profile
            .windows(2)
            .all(|pair| pair[0].1 != pair[1].1)
    );

    // The direct 'aPv1' Access Unit form (without an au_size prefix) is
    // accepted as a single Access Unit.
    let single = encode_apv(&frames[..1], ApvProfile::P44410, Some(20)).expect("encode");
    let direct = &single[4..];
    assert_eq!(&direct[..4], b"aPv1");
    let direct_info = probe_media(direct).expect("probe direct AU");
    assert_eq!(direct_info.container, ContainerFormat::Apv);
    assert_eq!(direct_info.frame_count, Some(1));
    assert_eq!(probe_apv(direct).unwrap().frame_count, Some(1));
    let direct_decoded = decode_apv(direct).expect("decode direct AU");
    assert_eq!(direct_decoded.len(), 1);
    let direct_mae = channel_mae(&direct_decoded[0], &frames[0], &[0, 1, 2]);
    assert!(direct_mae < 40.0, "direct AU RGB MAE {direct_mae}");
    assert_eq!(probe_media(direct).unwrap().width, Some(16));

    // Path probes agree with in-memory probes.
    let path = unique_path("roundtrip");
    std::fs::write(&path, &single).expect("write temp apv");
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Apv);
    let path_info = probe_media_path(&path).expect("probe_media_path");
    assert_eq!(path_info.container, ContainerFormat::Apv);
    assert_eq!(path_info.width, Some(16));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn apv_profiles_aliases_and_qp_rules() {
    let expected = [
        (ApvProfile::P42210, "422-10", 33u8, 63u8),
        (ApvProfile::P42212, "422-12", 44, 75),
        (ApvProfile::P44410, "444-10", 55, 63),
        (ApvProfile::P44412, "444-12", 66, 75),
        (ApvProfile::P444410, "4444-10", 77, 63),
        (ApvProfile::P444412, "4444-12", 88, 75),
        (ApvProfile::P40010, "400-10", 99, 63),
    ];
    assert_eq!(ApvProfile::default(), ApvProfile::P42210);
    for (profile, name, idc, max_qp) in expected {
        assert_eq!(profile.name(), name);
        assert_eq!(profile.idc(), idc);
        for alias in [
            name.to_string(),
            format!("APV {name}"),
            format!("apv-{name}"),
            format!("p{}", name.replace('-', "_")),
            format!("P{}", name.replace('-', "")),
            idc.to_string(),
        ] {
            assert_eq!(
                ApvProfile::from_name(&alias).expect("alias"),
                profile,
                "alias {alias}"
            );
        }
        let max_frame = make_frame(16, 16, 0, false);
        let max_encoded = encode_apv(std::slice::from_ref(&max_frame), profile, Some(max_qp))
            .expect("profile max qp");
        assert_eq!(decode_apv(&max_encoded).expect("decode max qp").len(), 1);
        let max_above = encode_apv(
            std::slice::from_ref(&max_frame),
            profile,
            Some(max_qp + 1),
        )
        .expect_err("qp above profile max");
        assert_eq!(max_above.code(), "encode", "{name}");
    }
    for bogus in ["", "apv", "422", "422-8", "4444-8", "100", "apv-400-12"] {
        let error = ApvProfile::from_name(bogus).expect_err("unknown profile");
        assert_eq!(error.code(), "encode", "{bogus}");
    }

    let frame = make_frame(16, 16, 0, false);
    // QP is optional and deterministic; different QPs produce different bits.
    let automatic_a = encode_apv(std::slice::from_ref(&frame), ApvProfile::P42210, None)
        .expect("encode auto qp");
    let automatic_b = encode_apv(std::slice::from_ref(&frame), ApvProfile::P42210, None)
        .expect("encode auto qp again");
    assert_eq!(automatic_a, automatic_b);
    let low = encode_apv(std::slice::from_ref(&frame), ApvProfile::P42210, Some(4))
        .expect("encode qp 4");
    let high = encode_apv(std::slice::from_ref(&frame), ApvProfile::P42210, Some(51))
        .expect("encode qp 51");
    assert_ne!(low, high);
    // Max QP is accepted per bit depth (51 + 6 * (depth - 8)).
    let max10 = encode_apv(
        std::slice::from_ref(&frame),
        ApvProfile::P44410,
        Some(63),
    )
    .expect("10-bit max qp");
    assert_eq!(decode_apv(&max10).unwrap().len(), 1);
    let max12 = encode_apv(
        std::slice::from_ref(&frame),
        ApvProfile::P44412,
        Some(75),
    )
    .expect("12-bit max qp");
    assert_eq!(decode_apv(&max12).unwrap().len(), 1);
    let above10 = encode_apv(
        std::slice::from_ref(&frame),
        ApvProfile::P42210,
        Some(64),
    )
    .expect_err("10-bit qp 64");
    assert_eq!(above10.code(), "encode");
    assert!(above10.to_string().contains("0..=63"), "{above10}");
    let above12 = encode_apv(
        std::slice::from_ref(&frame),
        ApvProfile::P42212,
        Some(76),
    )
    .expect_err("12-bit qp 76");
    assert_eq!(above12.code(), "encode");
    assert!(above12.to_string().contains("0..=75"), "{above12}");
}

#[test]
fn apv_alpha_monochrome_and_raster_rules() {
    // 4:4:4:4 profiles preserve straight alpha.
    let alpha_frame = make_frame(16, 16, 0, true);
    for profile in [ApvProfile::P444410, ApvProfile::P444412] {
        let bytes = encode_apv(std::slice::from_ref(&alpha_frame), profile, Some(10))
            .expect("encode alpha");
        let decoded = decode_apv(&bytes).expect("decode alpha");
        let mae = channel_mae(&decoded[0], &alpha_frame, &[3]);
        assert!(mae < 12.0, "{} alpha MAE {mae}", profile.name());
        let transparent = solid_frame(16, 16, [200, 100, 50, 0]);
        let bytes = encode_apv(std::slice::from_ref(&transparent), profile, Some(10))
            .expect("encode transparent");
        let decoded = decode_apv(&bytes).expect("decode transparent");
        for pixel in decoded[0].rgba().chunks_exact(4) {
            assert!(pixel[3] <= 4, "{} transparent alpha {}", profile.name(), pixel[3]);
        }
    }

    // Non-alpha profiles ignore input alpha and decode opaque.
    let transparent = solid_frame(16, 16, [200, 100, 50, 0]);
    for profile in [
        ApvProfile::P42210,
        ApvProfile::P42212,
        ApvProfile::P44410,
        ApvProfile::P44412,
        ApvProfile::P40010,
    ] {
        let bytes = encode_apv(std::slice::from_ref(&transparent), profile, Some(10))
            .expect("encode opaque");
        let decoded = decode_apv(&bytes).expect("decode opaque");
        assert!(
            decoded[0].rgba().chunks_exact(4).all(|pixel| pixel[3] == 255),
            "{} must decode opaque",
            profile.name()
        );
    }

    // 400-10 encodes monochrome luma: all decoded RGB channels are equal.
    let color = solid_frame(16, 16, [220, 80, 40, 255]);
    let bytes = encode_apv(std::slice::from_ref(&color), ApvProfile::P40010, Some(4))
        .expect("encode mono");
    let decoded = decode_apv(&bytes).expect("decode mono");
    for pixel in decoded[0].rgba().chunks_exact(4) {
        assert_eq!(pixel[0], pixel[1]);
        assert_eq!(pixel[1], pixel[2]);
        assert_eq!(pixel[3], 255);
    }
    let gray = solid_frame(16, 16, [128, 128, 128, 255]);
    let bytes = encode_apv(std::slice::from_ref(&gray), ApvProfile::P40010, Some(4))
        .expect("encode gray mono");
    let decoded = decode_apv(&bytes).expect("decode gray mono");
    let pixel = &decoded[0].rgba()[..4];
    assert!(
        (i32::from(pixel[0]) - 128).abs() < 16,
        "gray mono decoded {pixel:?}"
    );

    // 4:2:2 profiles require an even width; 4:4:4 and monochrome allow odd.
    let odd = make_frame(15, 15, 0, false);
    for profile in [ApvProfile::P42210, ApvProfile::P42212] {
        let error = encode_apv(std::slice::from_ref(&odd), profile, Some(20))
            .expect_err("odd 4:2:2 width");
        assert_eq!(error.code(), "unsupported", "{}", profile.name());
        assert!(error.to_string().contains("even width"), "{error}");
    }
    for profile in [
        ApvProfile::P44410,
        ApvProfile::P44412,
        ApvProfile::P444410,
        ApvProfile::P444412,
        ApvProfile::P40010,
    ] {
        let bytes = encode_apv(std::slice::from_ref(&odd), profile, Some(20))
            .expect("odd width supported");
        let decoded = decode_apv(&bytes).expect("decode odd");
        assert_eq!(decoded[0].width(), 15);
        assert_eq!(decoded[0].height(), 15);
    }

    // Encoder rejects empty, oversized and mismatched frame lists.
    let empty = encode_apv(&[], ApvProfile::P42210, None).expect_err("empty frames");
    assert_eq!(empty.code(), "invalid_frame");
    let mixed = vec![make_frame(16, 16, 0, false), make_frame(32, 16, 1, false)];
    let mismatch = encode_apv(&mixed, ApvProfile::P42210, None).expect_err("mismatched");
    assert_eq!(mismatch.code(), "invalid_frame");
    assert!(mismatch.to_string().contains("32x16"), "{mismatch}");
}

#[test]
fn apv_rejects_malformed_truncated_trailing_and_unsupported_input() {
    let frame = make_frame(16, 16, 0, false);
    let valid = encode_apv(std::slice::from_ref(&frame), ApvProfile::P42210, Some(20))
        .expect("encode");
    let au = valid[4..].to_vec();

    // Empty and truncated inputs.
    assert_decode_error(&[], "decode");
    assert_decode_error(b"aPv1", "decode");
    assert_decode_error(&wrap_au(b"aPv1"), "decode");
    assert_decode_error(&valid[..valid.len() - 1], "decode");
    assert_decode_error(&valid[..4], "decode");

    // Trailing data (short tail, zero length record, and an extra AU whose
    // raster differs from the first frame).
    let mut short_tail = valid.clone();
    short_tail.extend_from_slice(&[0, 1, 2]);
    assert_decode_error(&short_tail, "decode");
    let mut zero_tail = valid.clone();
    zero_tail.extend_from_slice(&[0, 0, 0, 0, b'a', b'P', b'v', b'1']);
    assert_decode_error(&zero_tail, "decode");
    let other = encode_apv(
        &[make_frame(32, 16, 1, false)],
        ApvProfile::P42210,
        Some(20),
    )
    .expect("encode other raster");
    let mut mismatched = valid.clone();
    mismatched.extend_from_slice(&other);
    assert_decode_error(&mismatched, "decode");
    let mismatch_error = probe_apv(&mismatched).expect_err("probe mismatched");
    assert_eq!(mismatch_error.code(), "decode");
    assert!(mismatch_error.to_string().contains("32x16"), "{mismatch_error}");

    // Invalid au_size and signature records.
    assert_decode_error(&[0, 0, 0, 0, b'a', b'P', b'v', b'1'], "decode");
    assert_decode_error(
        &[0xFF, 0xFF, 0xFF, 0xFF, b'a', b'P', b'v', b'1'],
        "decode",
    );
    assert_decode_error(&[0, 0, 0, 100, b'a', b'P', b'v', b'1'], "decode");
    assert_decode_error(&wrap_au(b"xPv1"), "decode");
    let missing_sig = wrap_au(b"xPv1data");
    let error = decode_apv(&missing_sig).expect_err("missing signature");
    assert_eq!(error.code(), "decode");
    assert!(error.to_string().contains("aPv1"), "{error}");

    // Malformed PBU records.
    let mut bad_pbu_size = b"aPv1".to_vec();
    bad_pbu_size.extend_from_slice(&[0, 0, 0, 0]);
    assert_decode_error(&wrap_au(&bad_pbu_size), "decode");
    let mut max_pbu_size = b"aPv1".to_vec();
    max_pbu_size.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
    assert_decode_error(&wrap_au(&max_pbu_size), "decode");
    let mut short_pbu = b"aPv1".to_vec();
    short_pbu.extend_from_slice(&[0, 0, 0, 1]);
    assert_decode_error(&wrap_au(&short_pbu), "decode");
    let mut unknown_group = b"aPv1".to_vec();
    unknown_group.extend_from_slice(&8u32.to_be_bytes());
    unknown_group.extend_from_slice(&[1, 0xFF, 0xFF, 0]);
    unknown_group.extend_from_slice(&[0, 0, 0, 0]);
    let error = decode_apv(&wrap_au(&unknown_group)).expect_err("group id");
    assert_eq!(error.code(), "decode");
    assert!(error.to_string().contains("group_id"), "{error}");
    let mut zero_group = b"aPv1".to_vec();
    zero_group.extend_from_slice(&8u32.to_be_bytes());
    zero_group.extend_from_slice(&[1, 0, 0, 0]);
    zero_group.extend_from_slice(&[0, 0, 0, 0]);
    assert_decode_error(&wrap_au(&zero_group), "decode");
    let mut no_frame = b"aPv1".to_vec();
    no_frame.extend_from_slice(&8u32.to_be_bytes());
    no_frame.extend_from_slice(&[66, 0, 1, 0]);
    no_frame.extend_from_slice(&[0, 0, 0, 0]);
    let error = decode_apv(&wrap_au(&no_frame)).expect_err("no frame PBU");
    assert_eq!(error.code(), "decode");
    assert!(error.to_string().contains("frame PBU"), "{error}");

    // RFC 9924 section 5.3.3: PBUs with non-zero reserved_zero_8bits are
    // ignored, so a skipped PBU before the frame still decodes.
    let mut with_reserved = b"aPv1".to_vec();
    with_reserved.extend_from_slice(&4u32.to_be_bytes());
    with_reserved.extend_from_slice(&[1, 0xFF, 0xFF, 1]);
    with_reserved.extend_from_slice(&au[4..]);
    let decoded = decode_apv(&wrap_au(&with_reserved)).expect("skip reserved PBU");
    assert_eq!(decoded.len(), 1);

    // Unsupported profile_idc and profile/chroma/depth mismatches.
    let unsupported_profile = mutate_payload(&valid, 0, &[200]);
    let error = decode_apv(&unsupported_profile).expect_err("unsupported profile");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("profile_idc 200"), "{error}");
    let probe_error = probe_apv(&unsupported_profile).expect_err("probe unsupported");
    assert_eq!(probe_error.code(), "unsupported");
    let bad_chroma = mutate_payload(&valid, 9, &[(3 << 4) | 2]);
    let error = decode_apv(&bad_chroma).expect_err("profile mismatch");
    assert_eq!(error.code(), "unsupported");

    // Malformed frame header fields return decode errors.
    let bad_depth = mutate_payload(&valid, 9, &[(2 << 4) | 0]);
    assert_decode_error(&bad_depth, "decode");
    let zero_width = mutate_payload(&valid, 3, &[0, 0, 0]);
    assert_decode_error(&zero_width, "decode");
    let reserved_bits = mutate_payload(&valid, 2, &[0x01]);
    let error = decode_apv(&reserved_bits).expect_err("reserved frame header bits");
    assert_eq!(error.code(), "decode");

    // Dimensions over the 16,384 side limit and the 64 Mi pixel budget are
    // unsupported (reported before any tile decoding).
    let oversized = mutate_payload(&valid, 3, &[0x00, 0x40, 0x01]);
    let error = decode_apv(&oversized).expect_err("oversized dimensions");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("16384"), "{error}");
    let over_pixels = mutate_payload(&valid, 3, &[0x00, 0x40, 0x00]);
    let over_pixels = {
        let p = primary_payload_offset(&over_pixels);
        let mut out = over_pixels;
        out[p + 6..p + 9].copy_from_slice(&[0x00, 0x10, 0x01]);
        out
    };
    let error = decode_apv(&over_pixels).expect_err("pixel budget");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("pixel budget"), "{error}");

    // 33 frames at exactly 64 Mi pixels exceed the 8 GiB decoded RGBA budget
    // (33 * 256 MiB) during header-only validation.
    let big_frame = mutate_payload(&valid, 3, &[0x00, 0x40, 0x00]);
    let big_frame = {
        let p = primary_payload_offset(&big_frame);
        let mut out = big_frame;
        out[p + 6..p + 9].copy_from_slice(&[0x00, 0x10, 0x00]);
        out
    };
    assert_eq!(probe_apv(&big_frame).unwrap().frame_count, Some(1));
    let big_au = &big_frame[4..];
    let mut many_big = Vec::with_capacity((4 + big_au.len()) * 33);
    for _ in 0..33 {
        many_big.extend_from_slice(&(big_au.len() as u32).to_be_bytes());
        many_big.extend_from_slice(big_au);
    }
    let error = decode_apv(&many_big).expect_err("decoded RGBA budget");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("8 GiB"), "{error}");

    // More than 100,000 Access Units is rejected before header decoding.
    let tiny_au = wrap_au(b"aPv1");
    let mut too_many_frames = Vec::with_capacity(tiny_au.len() * (MAX_APV_FRAMES + 1));
    for _ in 0..=MAX_APV_FRAMES {
        too_many_frames.extend_from_slice(&tiny_au);
    }
    let error = decode_apv(&too_many_frames).expect_err("frame count budget");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("100000"), "{error}");

    // More than 4,096 PBUs in one Access Unit is rejected.
    let mut many_pbus = b"aPv1".to_vec();
    for _ in 0..=MAX_APV_PBUS_PER_AU {
        many_pbus.extend_from_slice(&4u32.to_be_bytes());
        many_pbus.extend_from_slice(&[1, 0, 1, 1]);
    }
    let error = decode_apv(&wrap_au(&many_pbus)).expect_err("PBU count budget");
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("4096"), "{error}");

    // Sanity: the error type is the codec typed error.
    let error: CodecError = decode_apv(&[]).unwrap_err();
    assert_eq!(error.code(), "decode");
}
