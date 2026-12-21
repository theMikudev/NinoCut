//! M35 codec coverage: Netpbm P1-P7 decode (ASCII/binary PBM/PGM/PPM/PAM,
//! scaling, comments, padding, tuple types, straight alpha), deterministic
//! PPM P6 encode (alpha drop), probe, malformed/truncated/trailing/16-bit and
//! limit typed errors.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_NETPBM_DIMENSION, MAX_NETPBM_INPUT_BYTES,
    MAX_NETPBM_OUTPUT_BYTES, MAX_NETPBM_PIXELS, decode_netpbm, encode_netpbm, probe_media,
    probe_media_path, probe_path,
};

fn rgba_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 7 % 256) as u8,
                (index * 13 % 256) as u8,
                (index * 29 % 256) as u8,
                match index % 4 {
                    0 => 0,
                    1 => 64,
                    2 => 200,
                    _ => 255,
                },
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

#[test]
fn netpbm_ppm_encode_roundtrip_determinism_alpha_policy_and_probe() {
    assert_eq!(MAX_NETPBM_DIMENSION, 16_384);
    assert_eq!(MAX_NETPBM_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_NETPBM_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_NETPBM_OUTPUT_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (3, 2), (17, 9)] {
        let frame = rgba_frame(width, height);
        let first = encode_netpbm(&frame).expect("encode PPM");
        let second = encode_netpbm(&frame).expect("encode PPM again");
        assert_eq!(first, second, "PPM encoding must be deterministic");
        let header = format!("P6\n{width} {height}\n255\n");
        assert!(first.starts_with(header.as_bytes()));
        assert_eq!(first.len(), header.len() + (width * height * 3) as usize);
        let decoded = decode_netpbm(&first).expect("decode PPM");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        // Alpha is dropped by PPM P6 encode; RGB bytes roundtrip exactly.
        for (actual, source) in decoded.rgba().chunks_exact(4).zip(frame.rgba().chunks_exact(4)) {
            assert_eq!(&actual[..3], &source[..3]);
            assert_eq!(actual[3], 255);
        }
        let info = probe_media(&first).expect("probe PPM");
        assert_eq!(info.container, ContainerFormat::Netpbm);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("netpbm"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_colorspace, None);
    }

    let opaque = Frame::new(2, 2, vec![10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255]).unwrap();
    let encoded = encode_netpbm(&opaque).unwrap();
    assert_eq!(decode_netpbm(&encoded).unwrap().rgba(), opaque.rgba());

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-netpbm-probe-{}.ppm",
        std::process::id()
    ));
    std::fs::write(&path, &encoded).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Netpbm);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Netpbm);
    assert_eq!((path_info.width, path_info.height), (Some(2), Some(2)));
    let _ = std::fs::remove_file(&path);

    let wide = Frame::new(
        MAX_NETPBM_DIMENSION + 1,
        1,
        vec![255u8; ((MAX_NETPBM_DIMENSION + 1) * 4) as usize],
    )
    .unwrap();
    assert!(matches!(encode_netpbm(&wide), Err(CodecError::Unsupported(_))));
}

#[test]
fn netpbm_decodes_ascii_binary_pbm_pgm_ppm_and_pam() {
    // P1 ASCII PBM: 1=black, 0=white, comments and whitespace in raster.
    let p1 = b"P1\n# comment\n3 2\n1 0 1\n010\n";
    let decoded = decode_netpbm(p1).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (3, 2));
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    assert_pixel(&decoded, 2, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 0, 1, [255, 255, 255, 255]);
    assert_pixel(&decoded, 1, 1, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 1, [255, 255, 255, 255]);
    let info = probe_media(p1).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
    assert_eq!(info.image_channels, Some(1));
    let p1_inline_comment = b"P1\n2 1\n1 # tail comment\n0\n";
    let decoded = decode_netpbm(p1_inline_comment).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);

    // P2 ASCII PGM with MAXVAL 15 scaling to 0..255.
    let p2 = b"P2\n# comment\n2 1\n15\n0 15\n";
    let decoded = decode_netpbm(p2).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    let p2_mid = b"P2\n1 1\n100\n50\n";
    assert_pixel(&decode_netpbm(p2_mid).unwrap(), 0, 0, [128, 128, 128, 255]);
    let info = probe_media(p2).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_channels, Some(1));

    // P3 ASCII PPM scaling MAXVAL 100 and opaque alpha.
    let p3 = b"P3\n# comment\n1 1\n100\n100 50 0\n";
    let decoded = decode_netpbm(p3).unwrap();
    assert_pixel(&decoded, 0, 0, [255, 128, 0, 255]);
    let info = probe_media(p3).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_channels, Some(3));

    // P4 binary PBM: MSB-first rows padded to bytes; padding bits ignored.
    let mut p4 = b"P4\n3 2\n".to_vec();
    p4.extend_from_slice(&[0b101_11111, 0b010_11111]);
    let decoded = decode_netpbm(&p4).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (3, 2));
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    assert_pixel(&decoded, 2, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 0, 1, [255, 255, 255, 255]);
    assert_pixel(&decoded, 1, 1, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 1, [255, 255, 255, 255]);
    assert_eq!(
        probe_media(&p4).unwrap().image_color_type.as_deref(),
        Some("blackandwhite")
    );

    // P5 binary PGM with MAXVAL 255 and MAXVAL 3 scaling.
    let mut p5 = b"P5\n2 1\n255\n".to_vec();
    p5.extend_from_slice(&[0, 255]);
    let decoded = decode_netpbm(&p5).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    let mut p5_scaled = b"P5\n4 1\n3\n".to_vec();
    p5_scaled.extend_from_slice(&[0, 1, 2, 3]);
    let decoded = decode_netpbm(&p5_scaled).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [85, 85, 85, 255]);
    assert_pixel(&decoded, 2, 0, [170, 170, 170, 255]);
    assert_pixel(&decoded, 3, 0, [255, 255, 255, 255]);

    // P6 binary PPM, comments, CRLF delimiter, and MAXVAL scaling.
    let mut p6 = b"P6\n# comment\n2 1 # after dims\n# maxval comment\n255\n".to_vec();
    p6.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    let decoded = decode_netpbm(&p6).unwrap();
    assert_pixel(&decoded, 0, 0, [1, 2, 3, 255]);
    assert_pixel(&decoded, 1, 0, [4, 5, 6, 255]);
    let mut p6_crlf = b"P6\r\n1 1\r\n255\r\n".to_vec();
    p6_crlf.extend_from_slice(&[10, 20, 30]);
    let decoded = decode_netpbm(&p6_crlf).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 255]);
    let mut p6_scaled = b"P6\n1 1\n15\n".to_vec();
    p6_scaled.extend_from_slice(&[15, 0, 7]);
    let decoded = decode_netpbm(&p6_scaled).unwrap();
    assert_pixel(&decoded, 0, 0, [255, 0, 119, 255]);

    // P7 PAM: BLACKANDWHITE (1=black).
    let bw = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 1\nMAXVAL 1\nTUPLTYPE BLACKANDWHITE\nENDHDR\n\x01\x00";
    let decoded = decode_netpbm(bw).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    let info = probe_media(bw).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
    assert_eq!(info.image_channels, Some(1));

    // P7 PAM: GRAYSCALE with maxval scaling, comments, and CRLF header.
    let gray = b"P7\r\n# comment\r\nWIDTH 2\r\nHEIGHT 1\r\nDEPTH 1\r\nMAXVAL 15\r\nTUPLTYPE GRAYSCALE\r\nENDHDR\r\n\x00\x0f";
    let decoded = decode_netpbm(gray).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    let info = probe_media(gray).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));

    // P7 PAM: RGB opaque.
    let rgb = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n\x0a\x14\x1e";
    assert_pixel(&decode_netpbm(rgb).unwrap(), 0, 0, [10, 20, 30, 255]);
    assert_eq!(
        probe_media(rgb).unwrap().image_color_type.as_deref(),
        Some("rgb")
    );

    // P7 PAM: RGB_ALPHA straight alpha preserved.
    let rgba = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n\x0a\x14\x1e\x80\xff\x00\x80\x00";
    let decoded = decode_netpbm(rgba).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 128]);
    assert_pixel(&decoded, 1, 0, [255, 0, 128, 0]);
    let info = probe_media(rgba).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_channels, Some(4));

    // P7 PAM: BLACKANDWHITE_ALPHA depth 2 maxval 1.
    let bwa = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 2\nMAXVAL 1\nTUPLTYPE BLACKANDWHITE_ALPHA\nENDHDR\n\x00\x01\x01\x00";
    let decoded = decode_netpbm(bwa).unwrap();
    assert_pixel(&decoded, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&decoded, 1, 0, [0, 0, 0, 0]);
    assert_eq!(
        probe_media(bwa).unwrap().image_color_type.as_deref(),
        Some("blackandwhite_alpha")
    );

    // P7 PAM: GRAYSCALE_ALPHA depth 2 with maxval scaling.
    let gray_alpha = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 2\nMAXVAL 3\nTUPLTYPE GRAYSCALE_ALPHA\nENDHDR\n\x01\x02";
    assert_pixel(
        &decode_netpbm(gray_alpha).unwrap(),
        0,
        0,
        [85, 85, 85, 170],
    );
    assert_eq!(
        probe_media(gray_alpha)
            .unwrap()
            .image_color_type
            .as_deref(),
        Some("grayscale_alpha")
    );

    // P7 PAM without TUPLTYPE infers tuple type from DEPTH (RGB).
    let inferred = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nENDHDR\n\x01\x02\x03";
    assert_pixel(&decode_netpbm(inferred).unwrap(), 0, 0, [1, 2, 3, 255]);

    // Binary header delimiter permits a single CRLF pair and ignores comments.
    let mut crlf_p5 = b"P5\r\n2 1\r\n255\r\n".to_vec();
    crlf_p5.extend_from_slice(&[10, 20]);
    let decoded = decode_netpbm(&crlf_p5).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 10, 10, 255]);
    assert_pixel(&decoded, 1, 0, [20, 20, 20, 255]);
}

#[test]
fn netpbm_rejects_malformed_truncated_trailing_unsupported_and_limits() {
    for bytes in [
        &b""[..],
        &b"P"[..],
        &b"P6"[..],
        &b"P6x 1 1\n"[..],
        &b"P0\n1 1\n"[..],
        &b"P8\n1 1\n"[..],
        &b"not a netpbm stream"[..],
        &b"P6\n2\n"[..],
        &b"P3\n1\n1\n255\n1 2\n"[..],
        &b"P1\n1 1\n"[..],
        &b"P2\n1 1\n255\n"[..],
    ] {
        assert!(
            matches!(decode_netpbm(bytes), Err(CodecError::Decode(_))),
            "expected decode error for {:?}",
            String::from_utf8_lossy(bytes)
        );
    }
    assert!(matches!(
        probe_media(b"not a netpbm stream"),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(b"P6\n2 1\n256\n"),
        Err(CodecError::Unsupported(_))
    ));

    // Zero/oversized dimensions and MAXVAL bounds.
    for header in [
        "P1\n0 1\n0",
        "P1\n1 0\n0",
        "P2\n0 1\n255\n0",
        "P5\n1 0\n255\n",
    ] {
        assert!(matches!(
            decode_netpbm(header.as_bytes()),
            Err(CodecError::Decode(_))
        ));
    }
    for header in [
        "P6\n16385 1\n255\n".to_string(),
        "P6\n1 1\n256\n".to_string(),
        "P5\n1 1\n65535\n".to_string(),
        format!("P2\n{} 1\n255\n0\n", MAX_NETPBM_DIMENSION + 1),
        "P2\n16384 4097\n255\n0\n".to_string(),
    ] {
        assert!(
            matches!(decode_netpbm(header.as_bytes()), Err(CodecError::Unsupported(_))),
            "expected unsupported for {header:?}"
        );
        assert!(matches!(
            probe_media(header.as_bytes()),
            Err(CodecError::Unsupported(_))
        ));
    }
    assert!(matches!(
        decode_netpbm(b"P2\n1 1\n0\n0\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P2\n999999999999999999999 1\n255\n0\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P2\n-1 1\n255\n0\n"),
        Err(CodecError::Decode(_))
    ));

    // ASCII raster content: bad P1 bit, sample > MAXVAL, trailing tokens.
    assert!(matches!(
        decode_netpbm(b"P1\n1 1\n2\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P1\n1 1\n10\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P2\n1 1\n10\n11\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P2\n1 1\n255\n255 1\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_netpbm(b"P3\n1 1\n255\n1 -2 3\n"),
        Err(CodecError::Decode(_))
    ));
    // Trailing ASCII whitespace/comments are accepted.
    assert!(decode_netpbm(b"P2\n1 1\n255\n42\n# trailing\n").is_ok());

    // Binary raster exactness: truncated, trailing, sample > MAXVAL.
    let mut p6 = b"P6\n1 1\n255\n".to_vec();
    p6.extend_from_slice(&[1, 2, 3]);
    assert!(decode_netpbm(&p6).is_ok());
    assert!(matches!(
        decode_netpbm(&p6[..p6.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut p6_extra = p6.clone();
    p6_extra.push(0);
    assert!(matches!(decode_netpbm(&p6_extra), Err(CodecError::Decode(_))));
    let mut p6_bad_sample = b"P6\n1 1\n10\n".to_vec();
    p6_bad_sample.extend_from_slice(&[1, 2, 11]);
    assert!(matches!(
        decode_netpbm(&p6_bad_sample),
        Err(CodecError::Decode(_))
    ));
    let mut p5_bad_sample = b"P5\n1 1\n10\n".to_vec();
    p5_bad_sample.push(11);
    assert!(matches!(
        decode_netpbm(&p5_bad_sample),
        Err(CodecError::Decode(_))
    ));
    let mut p4_short = b"P4\n3 2\n".to_vec();
    p4_short.push(0xFF);
    assert!(matches!(decode_netpbm(&p4_short), Err(CodecError::Decode(_))));
    let mut p4_extra = b"P4\n3 1\n".to_vec();
    p4_extra.extend_from_slice(&[0xFF, 0x00]);
    assert!(matches!(decode_netpbm(&p4_extra), Err(CodecError::Decode(_))));

    // PAM malformed headers and unsupported tuple/maxval cases.
    for header in [
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\n",
        "P7\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nFOO 1\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00\x00\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 2\nTUPLTYPE BLACKANDWHITE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 2\nMAXVAL 2\nTUPLTYPE BLACKANDWHITE_ALPHA\nENDHDR\n\x00\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 10\nTUPLTYPE GRAYSCALE\nENDHDR\n\x0b",
    ] {
        assert!(
            matches!(decode_netpbm(header.as_bytes()), Err(CodecError::Decode(_))),
            "expected PAM decode error for {header:?}"
        );
    }
    let unsupported_pam = [
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE CMY\nENDHDR\n\x00\x00\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 256\nTUPLTYPE GRAYSCALE\nENDHDR\n\x00",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 5\nMAXVAL 255\nENDHDR\n",
        "P7\nWIDTH 1\nHEIGHT 1\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE EXTRA\nENDHDR\n\x00",
    ];
    for pam in unsupported_pam {
        assert!(
            matches!(decode_netpbm(pam.as_bytes()), Err(CodecError::Unsupported(_))),
            "expected PAM unsupported error for {pam:?}"
        );
    }
    // PAM invalid UTF-8-like random bytes never panic.
    for length in 0..64usize {
        let junk = vec![b'P'; length];
        let _ = decode_netpbm(&junk);
        let mut mixed = b"P7\nWIDTH 1\n".to_vec();
        mixed.extend(std::iter::repeat(0xFF).take(length));
        let _ = decode_netpbm(&mixed);
    }
}
