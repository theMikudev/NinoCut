//! M35 codec coverage: HEIF/HEIC still images (roundtrip opaque/odd/tiny,
//! determinism, probe, alpha behavior, malformed/truncated/unsupported/limits
//! typed errors).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_HEIF_DIMENSION, decode_heif, encode_heif, probe_media,
    probe_path,
};

fn smooth_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (80 + (x * 60) / width.max(1)).min(255) as u8;
            let g = (70 + (y * 60) / height.max(1)).min(255) as u8;
            let b = (110 + ((x + y) * 50) / (width + height).max(2)).min(255) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn opaque_frame_with_alpha(width: u32, height: u32, alpha: u8) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (60 + x * 3).min(255) as u8;
            let g = (40 + y * 5).min(255) as u8;
            rgba.extend_from_slice(&[r, g, 120, alpha]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn channel_mae(actual: &Frame, expected: &Frame) -> f64 {
    assert_eq!(
        (actual.width(), actual.height()),
        (expected.width(), expected.height())
    );
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in actual.rgba().chunks_exact(4).zip(expected.rgba().chunks_exact(4)) {
        for channel in 0..3 {
            total += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    total as f64 / count.max(1) as f64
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

fn split_boxes(bytes: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let mut boxes = Vec::new();
    let mut offset = 0usize;
    while offset + 8 <= bytes.len() {
        let size = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        if size < 8 || offset + size > bytes.len() {
            break;
        }
        let kind = [
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ];
        boxes.push((kind, bytes[offset + 8..offset + size].to_vec()));
        offset += size;
    }
    boxes
}

fn join_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(payload.len() + 8).expect("box fits");
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn full_box_bytes(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    let mut payload = vec![version, 0, 0, 0];
    payload.extend_from_slice(body);
    join_box(kind, &payload)
}

fn infe_v2(item_id: u16, item_type: &[u8; 4]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&item_id.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(item_type);
    body.push(0);
    full_box_bytes(b"infe", 2, &body)
}

/// Rebuild a valid HEIF so it carries `alpha_count` auxiliary items with the
/// alpha auxC property (sharing the primary hvcC/ispe/pixi properties).
fn heif_with_alpha_items(valid: &[u8], alpha_count: usize) -> Vec<u8> {
    let mut top = split_boxes(valid);
    let meta_index = top
        .iter()
        .position(|(kind, _)| kind == b"meta")
        .expect("meta box");
    let meta_payload = top[meta_index].1.clone();
    assert_eq!(&meta_payload[..4], &[0, 0, 0, 0]);
    let mut children = split_boxes(&meta_payload[4..]);
    let old_meta_len = meta_payload.len() + 8;

    // Append a second/further infe entry.
    for child in &mut children {
        if &child.0 == b"iinf" {
            let payload = &child.1;
            let mut rebuilt = payload[..4].to_vec();
            let count = u16::from_be_bytes([payload[4], payload[5]]) + alpha_count as u16;
            rebuilt.extend_from_slice(&count.to_be_bytes());
            rebuilt.extend_from_slice(&payload[6..]);
            for index in 0..alpha_count {
                rebuilt.extend_from_slice(&infe_v2(2 + index as u16, b"hvc1"));
            }
            child.1 = rebuilt;
        }
    }

    // Add the auxC property and ipma associations for the auxiliary items.
    for child in &mut children {
        if &child.0 == b"iprp" {
            let mut iprp_children = split_boxes(&child.1);
            let mut auxc_payload = vec![0u8; 4];
            auxc_payload.extend_from_slice(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha");
            auxc_payload.push(0);
            let auxc = full_box_bytes(b"auxC", 0, &auxc_payload[4..]);
            for iprp_child in &mut iprp_children {
                if &iprp_child.0 == b"ipco" {
                    iprp_child.1.extend_from_slice(&auxc);
                } else if &iprp_child.0 == b"ipma" {
                    let payload = &iprp_child.1;
                    let mut rebuilt = payload[..4].to_vec();
                    let count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]])
                        + alpha_count as u32;
                    rebuilt.extend_from_slice(&count.to_be_bytes());
                    rebuilt.extend_from_slice(&payload[8..]);
                    for index in 0..alpha_count {
                        rebuilt.extend_from_slice(&(2 + index as u16).to_be_bytes());
                        rebuilt.push(4);
                        rebuilt.extend_from_slice(&[0x01, 0x82, 0x03, 0x85]);
                    }
                    iprp_child.1 = rebuilt;
                }
            }
            let mut rebuilt = Vec::new();
            for (kind, payload) in iprp_children {
                rebuilt.extend_from_slice(&join_box(&kind, &payload));
            }
            child.1 = rebuilt;
        }
    }

    let children_len: usize = children
        .iter()
        .map(|(_, payload)| payload.len() + 8)
        .sum();
    let new_meta_len = 8 + 4 + children_len;
    let delta = new_meta_len - old_meta_len;
    assert!(new_meta_len > old_meta_len);
    for child in &mut children {
        if &child.0 == b"iloc" {
            let offset = u32::from_be_bytes([
                child.1[14],
                child.1[15],
                child.1[16],
                child.1[17],
            ]);
            let updated = offset + u32::try_from(delta).expect("delta fits u32");
            child.1[14..18].copy_from_slice(&updated.to_be_bytes());
        }
    }
    let mut meta_payload = vec![0, 0, 0, 0];
    for (kind, payload) in &children {
        meta_payload.extend_from_slice(&join_box(kind, payload));
    }
    assert_eq!(meta_payload.len() + 8, new_meta_len);
    top[meta_index].1 = meta_payload;
    let mut rebuilt = Vec::new();
    for (kind, payload) in top {
        rebuilt.extend_from_slice(&join_box(&kind, &payload));
    }
    rebuilt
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
fn heif_roundtrip_odd_tiny_determinism_quality_and_probe() {
    for (width, height) in [(32, 24), (17, 9), (1, 1), (3, 2)] {
        let frame = smooth_frame(width, height);
        let first = encode_heif(&frame, 90).expect("encode HEIF");
        let second = encode_heif(&frame, 90).expect("encode HEIF again");
        assert_eq!(first, second, "HEIF encoding must be deterministic");
        assert_eq!(&first[4..8], b"ftyp");
        assert_eq!(&first[8..12], b"heic");
        assert!(find_bytes(&first, b"mif1").is_some());
        assert!(find_bytes(&first, b"hvcC").is_some());
        assert!(find_bytes(&first, b"hvc1").is_some());
        assert!(find_bytes(&first, b"ispe").is_some());
        assert!(find_bytes(&first, b"pixi").is_some());
        assert!(find_bytes(&first, b"colr").is_some());
        assert!(find_bytes(&first, b"nclx").is_some());
        assert!(find_bytes(&first, b"mdat").is_some());
        assert!(
            find_bytes(&first, b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha").is_none(),
            "HEIC encode is opaque and writes no alpha auxiliary item"
        );

        let decoded = decode_heif(&first).expect("decode HEIF");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        assert!(
            decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255),
            "decoded HEIF must be opaque"
        );
        let mae = channel_mae(&decoded, &frame);
        assert!(
            mae < 15.0,
            "{width}x{height} HEIF RGB MAE {mae} exceeds tolerance"
        );

        let info = probe_media(&first).expect("probe HEIF");
        assert_eq!(info.container, ContainerFormat::Heif);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("heif"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.video_pixel_format.as_deref(), Some("yuv420p"));
    }

    let frame = smooth_frame(24, 18);
    let low = encode_heif(&frame, 10).expect("encode low quality");
    let high = encode_heif(&frame, 95).expect("encode high quality");
    assert_ne!(low, high, "quality must affect encoded HEIF bytes");
    assert_eq!(decode_heif(&low).unwrap().width(), 24);
    assert_eq!(decode_heif(&high).unwrap().height(), 18);
    let tiny_low = encode_heif(&smooth_frame(8, 8), 1).unwrap();
    let tiny_high = encode_heif(&smooth_frame(8, 8), 100).unwrap();
    assert_eq!(decode_heif(&tiny_low).unwrap().width(), 8);
    assert_eq!(decode_heif(&tiny_high).unwrap().height(), 8);

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-heif-probe-{}.heic",
        std::process::id()
    ));
    std::fs::write(&path, encode_heif(&smooth_frame(12, 10), 80).unwrap()).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Heif);
    let path_info = ninocut_codec::probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Heif);
    assert_eq!((path_info.width, path_info.height), (Some(12), Some(10)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn heif_alpha_behavior_and_encode_limits() {
    let opaque = opaque_frame_with_alpha(16, 12, 255);
    assert!(decode_heif(&encode_heif(&opaque, 80).unwrap()).is_ok());

    // Non-opaque alpha is rejected honestly instead of silently dropped.
    let translucent = opaque_frame_with_alpha(16, 12, 200);
    assert!(matches!(
        encode_heif(&translucent, 80),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        encode_heif(&opaque, 0),
        Err(CodecError::Encode(_))
    ));
    assert!(matches!(
        encode_heif(&opaque, 101),
        Err(CodecError::Encode(_))
    ));
    let wide = Frame::new(
        MAX_HEIF_DIMENSION + 1,
        1,
        vec![0u8; (MAX_HEIF_DIMENSION as usize + 1) * 4]
            .into_iter()
            .enumerate()
            .map(|(index, _)| if index % 4 == 3 { 255 } else { 0 })
            .collect(),
    )
    .unwrap();
    assert!(matches!(
        encode_heif(&wide, 80),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn heif_rejects_malformed_truncated_unsupported_and_limits() {
    assert!(matches!(decode_heif(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_heif(b"not a heif container"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(b"not a heif container"),
        Err(CodecError::Unsupported(_))
    ));

    let frame = smooth_frame(16, 12);
    let valid = encode_heif(&frame, 80).expect("encode valid HEIF");

    // Truncation at several boundaries is a typed decode error.
    let mut truncated_tail = valid.clone();
    truncated_tail.pop();
    assert!(matches!(
        decode_heif(&truncated_tail),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(&truncated_tail),
        Err(CodecError::Decode(_))
    ));
    let truncated_meta = valid[..valid.len() / 2].to_vec();
    assert!(matches!(
        decode_heif(&truncated_meta),
        Err(CodecError::Decode(_))
    ));
    let mut short_header = valid.clone();
    short_header.truncate(4);
    assert!(matches!(
        decode_heif(&short_header),
        Err(CodecError::Decode(_))
    ));

    // Unsupported brands: AVIF brands go to the AVIF codec, unknown ftyp
    // brands are unsupported, and avis-animated brands are unsupported.
    let mut avif = valid.clone();
    replace_first(&mut avif, b"heic", b"avif");
    assert!(matches!(decode_heif(&avif), Err(CodecError::Unsupported(_))));
    let mut unknown_brand = valid.clone();
    let ftyp = find_bytes(&unknown_brand, b"ftyp").expect("ftyp");
    unknown_brand[ftyp + 4..ftyp + 8].copy_from_slice(b"zzzz");
    unknown_brand[ftyp + 12..ftyp + 16].copy_from_slice(b"zzzz");
    unknown_brand[ftyp + 16..ftyp + 20].copy_from_slice(b"zzzz");
    assert!(matches!(
        decode_heif(&unknown_brand),
        Err(CodecError::Unsupported(_))
    ));
    let mut avis = valid.clone();
    replace_first(&mut avis, b"mif1", b"avis");
    assert!(matches!(decode_heif(&avis), Err(CodecError::Unsupported(_))));
    assert!(matches!(
        probe_media(&avis),
        Err(CodecError::Unsupported(_))
    ));
    // Generic mif1/heix/hevc/hevx/msf1 brands are accepted at ftyp level.
    for brand in [b"mif1", b"heix", b"hevc", b"hevx", b"msf1"] {
        let mut branded = valid.clone();
        branded[ftyp + 4..ftyp + 8].copy_from_slice(brand);
        let decoded = decode_heif(&branded).expect("HEIF brand accepted");
        assert_eq!((decoded.width(), decoded.height()), (16, 12));
    }
    let heif_ftyp = ftyp_box(b"mif1", &[b"mif1", b"heic"]);
    let mut with_ftyp = valid.clone();
    let old_ftyp = find_bytes(&valid, b"ftyp").expect("ftyp");
    let old_ftyp_size = u32::from_be_bytes([
        with_ftyp[old_ftyp - 4],
        with_ftyp[old_ftyp - 3],
        with_ftyp[old_ftyp - 2],
        with_ftyp[old_ftyp - 1],
    ]) as usize;
    assert_eq!(old_ftyp_size, 24);
    assert_eq!(heif_ftyp.len(), 24);
    with_ftyp[old_ftyp - 4..old_ftyp - 4 + 24].copy_from_slice(&heif_ftyp);
    assert!(decode_heif(&with_ftyp).is_ok());

    // Sequence tracks (moov) and image sequence brand avis are unsupported.
    let mut with_moov = valid.clone();
    with_moov.extend_from_slice(&[0, 0, 0, 8, b'm', b'o', b'o', b'v']);
    assert!(matches!(
        decode_heif(&with_moov),
        Err(CodecError::Unsupported(_))
    ));
    let mut with_moof = valid.clone();
    with_moof.extend_from_slice(&[0, 0, 0, 8, b'm', b'o', b'o', b'f']);
    assert!(matches!(
        decode_heif(&with_moof),
        Err(CodecError::Unsupported(_))
    ));

    // Unsupported derived item type (hvc1 -> grid) and other item types.
    let mut derived = valid.clone();
    replace_first(&mut derived, b"hvc1", b"grid");
    assert!(matches!(
        decode_heif(&derived),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&derived),
        Err(CodecError::Unsupported(_))
    ));
    let mut overlay = valid.clone();
    replace_first(&mut overlay, b"hvc1", b"iovl");
    assert!(matches!(
        decode_heif(&overlay),
        Err(CodecError::Unsupported(_))
    ));
    let mut av01 = valid.clone();
    replace_first(&mut av01, b"hvc1", b"av01");
    assert!(matches!(decode_heif(&av01), Err(CodecError::Unsupported(_))));

    // hev1 primary item type is accepted when the hvcC parameter sets are
    // present; hvc1 with in-band parameter sets is not produced by our encoder.
    let mut hev1 = valid.clone();
    replace_first(&mut hev1, b"hvc1", b"hev1");
    assert!(decode_heif(&hev1).is_ok());

    // 10-bit hvcC bit depth and 10-bit pixi are unsupported.
    let mut ten_bit_hvcc = valid.clone();
    let hvcc = find_bytes(&ten_bit_hvcc, b"hvcC").expect("hvcC box");
    ten_bit_hvcc[hvcc + 4 + 17] = 0xFA; // reserved 0xF8 | bitDepthLumaMinus8=2
    assert!(matches!(
        decode_heif(&ten_bit_hvcc),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&ten_bit_hvcc),
        Err(CodecError::Unsupported(_))
    ));
    let mut ten_bit_pixi = valid.clone();
    let pixi = find_bytes(&ten_bit_pixi, b"pixi").expect("pixi box");
    ten_bit_pixi[pixi + 4 + 4 + 1] = 10;
    assert!(matches!(
        decode_heif(&ten_bit_pixi),
        Err(CodecError::Unsupported(_))
    ));
    let mut wrong_chroma = valid.clone();
    let hvcc = find_bytes(&wrong_chroma, b"hvcC").expect("hvcC box");
    wrong_chroma[hvcc + 4 + 16] = 0xFC | 2; // 4:2:2
    assert!(matches!(
        decode_heif(&wrong_chroma),
        Err(CodecError::Unsupported(_))
    ));
    let mut bad_hvcc_reserved = valid.clone();
    let hvcc = find_bytes(&bad_hvcc_reserved, b"hvcC").expect("hvcC box");
    bad_hvcc_reserved[hvcc + 4 + 13] = 0x00;
    assert!(matches!(
        decode_heif(&bad_hvcc_reserved),
        Err(CodecError::Decode(_))
    ));

    // HDR transfer characteristics (PQ 16) and ICC/prof colour are unsupported.
    let mut hdr = valid.clone();
    let colr = find_bytes(&hdr, b"colr").expect("colr box");
    let transfer_offset = colr + 4 + 4 + 2;
    hdr[transfer_offset..transfer_offset + 2].copy_from_slice(&16u16.to_be_bytes());
    assert!(matches!(decode_heif(&hdr), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&hdr), Err(CodecError::Unsupported(_))));
    let mut icc = valid.clone();
    replace_first(&mut icc, b"nclx", b"prof");
    assert!(matches!(decode_heif(&icc), Err(CodecError::Unsupported(_))));
    let mut bt601_full = valid.clone();
    let colr = find_bytes(&bt601_full, b"colr").expect("colr box");
    bt601_full[colr + 4 + 4..colr + 4 + 6].copy_from_slice(&5u16.to_be_bytes());
    bt601_full[colr + 4 + 8..colr + 4 + 10].copy_from_slice(&6u16.to_be_bytes());
    bt601_full[colr + 4 + 10] = 0x80; // full range
    assert!(decode_heif(&bt601_full).is_ok());

    // Oversized ispe side and pixel budget limits are unsupported.
    let mut oversized_side = valid.clone();
    let ispe = find_bytes(&oversized_side, b"ispe").expect("ispe box");
    let width_offset = ispe + 4 + 4;
    oversized_side[width_offset..width_offset + 4]
        .copy_from_slice(&(MAX_HEIF_DIMENSION + 1).to_be_bytes());
    assert!(matches!(
        decode_heif(&oversized_side),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&oversized_side),
        Err(CodecError::Unsupported(_))
    ));
    let mut oversized_pixels = valid.clone();
    let ispe = find_bytes(&oversized_pixels, b"ispe").expect("ispe box");
    oversized_pixels[ispe + 8..ispe + 12].copy_from_slice(&16_384u32.to_be_bytes());
    oversized_pixels[ispe + 12..ispe + 16].copy_from_slice(&8_192u32.to_be_bytes());
    assert!(matches!(
        decode_heif(&oversized_pixels),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&oversized_pixels),
        Err(CodecError::Unsupported(_))
    ));

    // Item extent pointing outside mdat is a typed decode error.
    let mut bad_extent = valid.clone();
    let iloc = find_bytes(&bad_extent, b"iloc").expect("iloc box");
    let extent_offset = iloc + 4 + 14;
    bad_extent[extent_offset..extent_offset + 4].copy_from_slice(&0u32.to_be_bytes());
    assert!(matches!(
        decode_heif(&bad_extent),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(&bad_extent),
        Err(CodecError::Decode(_))
    ));

    // Wrong meta handler is a typed decode error.
    let mut wrong_handler = valid.clone();
    replace_first(&mut wrong_handler, b"pict", b"vide");
    assert!(matches!(
        decode_heif(&wrong_handler),
        Err(CodecError::Decode(_))
    ));

    // Truncated hvcC arrays and item payloads are typed decode errors.
    let mut truncated_hvcc = valid.clone();
    let hvcc = find_bytes(&truncated_hvcc, b"hvcC").expect("hvcC box");
    truncated_hvcc[hvcc - 4..hvcc - 4 + 4].copy_from_slice(&(12u32).to_be_bytes());
    assert!(matches!(
        decode_heif(&truncated_hvcc),
        Err(CodecError::Decode(_))
    ));
}

#[test]
fn heif_rejects_alpha_auxiliary_items() {
    let frame = smooth_frame(16, 12);
    let valid = encode_heif(&frame, 80).expect("encode valid HEIF");
    let single = heif_with_alpha_items(&valid, 1);
    let error = decode_heif(&single).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    let message = error.to_string().to_lowercase();
    assert!(message.contains("alpha"), "{error}");
    assert!(matches!(probe_media(&single), Err(CodecError::Unsupported(_))));

    let multiple = heif_with_alpha_items(&valid, 2);
    let error = decode_heif(&multiple).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    let message = error.to_string().to_lowercase();
    assert!(message.contains("multiple alpha"), "{error}");
    assert!(matches!(
        probe_media(&multiple),
        Err(CodecError::Unsupported(_))
    ));
}
