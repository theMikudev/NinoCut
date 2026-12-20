//! M35 codec coverage: AVIF still images (roundtrip opaque/alpha/odd/tiny,
//! determinism, probe, malformed/truncated/unsupported/limits typed errors).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_AVIF_DIMENSION, decode_avif, encode_avif, probe_media,
    probe_path,
};

fn smooth_frame(width: u32, height: u32, alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (80 + (x * 60) / width.max(1)).min(255) as u8;
            let g = (70 + (y * 60) / height.max(1)).min(255) as u8;
            let b = (110 + ((x + y) * 50) / (width + height).max(2)).min(255) as u8;
            let a = if alpha {
                (70 + ((x + y) * 70) / (width + height).max(2)).min(200) as u8
            } else {
                255
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn max_channel_error(actual: &Frame, expected: &Frame) -> u8 {
    assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
    actual
        .rgba()
        .iter()
        .zip(expected.rgba())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn replace_first(bytes: &mut [u8], needle: &[u8], replacement: &[u8]) {
    let index = find_bytes(bytes, needle).expect("needle present");
    bytes[index..index + replacement.len()].copy_from_slice(replacement);
}

fn ftyp_box(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(major);
    payload.extend_from_slice(&0u32.to_be_bytes());
    for brand in compatible {
        payload.extend_from_slice(*brand);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(b"ftyp");
    out.extend_from_slice(&payload);
    out
}

#[test]
fn avif_roundtrip_opaque_alpha_odd_tiny_and_determinism() {
    for (width, height, alpha) in [
        (32, 24, false),
        (17, 9, false),
        (17, 9, true),
        (1, 1, false),
        (3, 2, true),
    ] {
        let frame = smooth_frame(width, height, alpha);
        let first = encode_avif(&frame, 90).expect("encode AVIF");
        let second = encode_avif(&frame, 90).expect("encode AVIF again");
        assert_eq!(first, second, "AVIF encoding must be deterministic");
        assert_eq!(&first[0..4], &28u32.to_be_bytes());
        assert_eq!(&first[4..8], b"ftyp");
        assert_eq!(&first[8..12], b"avif");
        assert!(find_bytes(&first, b"av1C").is_some());
        assert!(find_bytes(&first, b"colr").is_some());
        assert!(find_bytes(&first, b"nclx").is_some());
        assert!(find_bytes(&first, b"mdat").is_some());
        let has_aux = find_bytes(
            &first,
            b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
        )
        .is_some();
        assert_eq!(has_aux, alpha, "alpha auxiliary item only for non-opaque frames");

        let decoded = decode_avif(&first).expect("decode AVIF");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        let error = max_channel_error(&decoded, &frame);
        assert!(
            error <= 40,
            "{width}x{height} alpha={alpha} max channel error {error} exceeds tolerance"
        );
        if !alpha {
            assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        } else {
            assert!(decoded.rgba().chunks_exact(4).any(|pixel| pixel[3] != 255));
        }

        let info = probe_media(&first).expect("probe AVIF");
        assert_eq!(info.container, ContainerFormat::Avif);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("avif"));
    }

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-avif-probe-{}.avif",
        std::process::id()
    ));
    let frame = smooth_frame(12, 10, true);
    std::fs::write(&path, encode_avif(&frame, 80).unwrap()).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Avif);
    let path_info = ninocut_codec::probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Avif);
    assert_eq!((path_info.width, path_info.height), (Some(12), Some(10)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn avif_rejects_malformed_truncated_unsupported_and_limits() {
    assert!(matches!(decode_avif(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_avif(b"not an avif container"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(b"not an avif container"),
        Err(CodecError::Unsupported(_))
    ));

    let frame = smooth_frame(16, 12, false);
    let valid = encode_avif(&frame, 80).expect("encode valid AVIF");

    // Truncation at several boundaries is a typed decode error.
    let mut truncated_tail = valid.clone();
    truncated_tail.pop();
    assert!(matches!(
        decode_avif(&truncated_tail),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(&truncated_tail),
        Err(CodecError::Decode(_))
    ));
    let truncated_meta = valid[..valid.len() / 2].to_vec();
    assert!(matches!(
        decode_avif(&truncated_meta),
        Err(CodecError::Decode(_))
    ));
    let mut short_header = valid.clone();
    short_header.truncate(4);
    assert!(matches!(
        decode_avif(&short_header),
        Err(CodecError::Decode(_))
    ));

    // Animated AVIF brand (avis) is rejected as unsupported by probe/decode.
    let mut avis = valid.clone();
    avis[8..12].copy_from_slice(b"avis");
    assert!(matches!(decode_avif(&avis), Err(CodecError::Unsupported(_))));
    assert!(matches!(
        probe_media(&avis),
        Err(CodecError::Unsupported(_))
    ));

    // HEIF/HEIC brands are rejected by AVIF and classify as HEIF (never AVIF).
    let heif = ftyp_box(b"mif1", &[b"mif1", b"heic"]);
    assert!(matches!(decode_avif(&heif), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&heif), Err(CodecError::Decode(_))));
    let heif_path = std::env::temp_dir().join(format!(
        "ninocut-m35-avif-heif-classify-{}.heif",
        std::process::id()
    ));
    std::fs::write(&heif_path, &heif).unwrap();
    assert_eq!(probe_path(&heif_path).unwrap(), ContainerFormat::Heif);
    let _ = std::fs::remove_file(&heif_path);

    // Unsupported derived item type (av01 -> grid).
    let mut derived = valid.clone();
    replace_first(&mut derived, b"av01", b"grid");
    assert!(matches!(
        decode_avif(&derived),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&derived),
        Err(CodecError::Unsupported(_))
    ));

    // 10-bit av1C flag is unsupported.
    let mut ten_bit = valid.clone();
    let av1c = find_bytes(&ten_bit, b"av1C").expect("av1C box");
    ten_bit[av1c + 4 + 2] |= 0x40; // high_bitdepth in byte 2 of the record
    assert!(matches!(
        decode_avif(&ten_bit),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&ten_bit),
        Err(CodecError::Unsupported(_))
    ));

    // HDR transfer characteristics (PQ 16) are unsupported.
    let mut hdr = valid.clone();
    let colr = find_bytes(&hdr, b"colr").expect("colr box");
    let transfer_offset = colr + 4 + 4 + 2; // colr uuid + "nclx" + primaries
    hdr[transfer_offset..transfer_offset + 2].copy_from_slice(&16u16.to_be_bytes());
    assert!(matches!(decode_avif(&hdr), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&hdr), Err(CodecError::Unsupported(_))));

    // Oversized ispe side and pixel budget limits are unsupported.
    let mut oversized_side = valid.clone();
    let ispe = find_bytes(&oversized_side, b"ispe").expect("ispe box");
    let width_offset = ispe + 4 + 4;
    oversized_side[width_offset..width_offset + 4]
        .copy_from_slice(&(MAX_AVIF_DIMENSION + 1).to_be_bytes());
    assert!(matches!(
        decode_avif(&oversized_side),
        Err(CodecError::Unsupported(_))
    ));
    let mut oversized_pixels = valid.clone();
    let ispe = find_bytes(&oversized_pixels, b"ispe").expect("ispe box");
    oversized_pixels[ispe + 8..ispe + 12].copy_from_slice(&16_384u32.to_be_bytes());
    oversized_pixels[ispe + 12..ispe + 16].copy_from_slice(&8_192u32.to_be_bytes());
    assert!(matches!(
        decode_avif(&oversized_pixels),
        Err(CodecError::Unsupported(_))
    ));

    // Item extent pointing outside mdat is a typed decode error.
    let mut bad_extent = valid.clone();
    let iloc = find_bytes(&bad_extent, b"iloc").expect("iloc box");
    let extent_offset = iloc + 4 + 14;
    bad_extent[extent_offset..extent_offset + 4].copy_from_slice(&0u32.to_be_bytes());
    assert!(matches!(
        decode_avif(&bad_extent),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(&bad_extent),
        Err(CodecError::Decode(_))
    ));

    // Unknown hdlr handler is a typed decode error.
    let mut wrong_handler = valid.clone();
    replace_first(&mut wrong_handler, b"pict", b"vide");
    assert!(matches!(
        decode_avif(&wrong_handler),
        Err(CodecError::Decode(_))
    ));

    // Quality and frame-dimension encode limits are typed.
    assert!(matches!(
        encode_avif(&frame, 0),
        Err(CodecError::Encode(_))
    ));
    assert!(matches!(
        encode_avif(&frame, 101),
        Err(CodecError::Encode(_))
    ));
    let wide = Frame::new(MAX_AVIF_DIMENSION + 1, 1, vec![0u8; (MAX_AVIF_DIMENSION as usize + 1) * 4]).unwrap();
    assert!(matches!(
        encode_avif(&wide, 80),
        Err(CodecError::Unsupported(_))
    ));
}
