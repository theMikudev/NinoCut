//! M35 codec coverage: QOI (roundtrip opaque/alpha/odd/tiny, determinism,
//! compression, all opcode families, probe, malformed/truncated/trailing and
//! limit typed errors).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_QOI_DIMENSION, MAX_QOI_INPUT_BYTES,
    MAX_QOI_OUTPUT_BYTES, MAX_QOI_PIXELS, decode_qoi, encode_qoi, probe_media, probe_media_path,
    probe_path,
};

const END_MARKER: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];

fn smooth_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (30 + (x * 17 + y * 5) % 220) as u8;
            let g = (40 + (y * 23 + x * 3) % 200) as u8;
            let b = (50 + ((x + y) * 11) % 180) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn alpha_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let alpha = match index % 5 {
                0 => 0,
                1 => 1,
                2 => 128,
                3 => 254,
                _ => 255,
            };
            rgba.extend_from_slice(&[
                (index * 7 % 256) as u8,
                (index * 13 % 256) as u8,
                (index * 29 % 256) as u8,
                alpha,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn header(width: u32, height: u32, channels: u8, colorspace: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"qoif");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.push(channels);
    bytes.push(colorspace);
    bytes
}

fn stream(width: u32, height: u32, channels: u8, colorspace: u8, chunks: &[u8]) -> Vec<u8> {
    let mut bytes = header(width, height, channels, colorspace);
    bytes.extend_from_slice(chunks);
    bytes.extend_from_slice(&END_MARKER);
    bytes
}

#[test]
fn qoi_roundtrip_odd_tiny_alpha_determinism_compression_and_probe() {
    assert_eq!(MAX_QOI_DIMENSION, 16_384);
    assert_eq!(MAX_QOI_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_QOI_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_QOI_OUTPUT_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (3, 2), (17, 9), (32, 24), (9, 17)] {
        let opaque = smooth_frame(width, height);
        let first = encode_qoi(&opaque).expect("encode opaque QOI");
        let second = encode_qoi(&opaque).expect("encode opaque QOI again");
        assert_eq!(first, second, "QOI encoding must be deterministic");
        assert_eq!(&first[0..4], b"qoif");
        assert_eq!(
            u32::from_be_bytes(first[4..8].try_into().unwrap()),
            width
        );
        assert_eq!(
            u32::from_be_bytes(first[8..12].try_into().unwrap()),
            height
        );
        assert_eq!(first[12], 3, "opaque frames use 3-channel header");
        assert_eq!(first[13], 0, "encoder writes sRGB colorspace 0");
        assert_eq!(&first[first.len() - 8..], &END_MARKER);
        let decoded = decode_qoi(&first).expect("decode opaque QOI");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        assert_eq!(decoded.rgba(), opaque.rgba(), "opaque QOI roundtrip is lossless");
        assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

        let alpha = alpha_frame(width, height);
        let first = encode_qoi(&alpha).expect("encode alpha QOI");
        let second = encode_qoi(&alpha).expect("encode alpha QOI again");
        assert_eq!(first, second, "alpha QOI encoding must be deterministic");
        assert_eq!(first[12], 4, "non-opaque frames use 4-channel header");
        assert_eq!(&first[first.len() - 8..], &END_MARKER);
        let decoded = decode_qoi(&first).expect("decode alpha QOI");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        assert_eq!(
            decoded.rgba(),
            alpha.rgba(),
            "straight alpha QOI roundtrip is lossless"
        );

        let info = probe_media(&first).expect("probe alpha QOI");
        assert_eq!(info.container, ContainerFormat::Qoi);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("qoi"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
        assert_eq!(info.image_channels, Some(4));
        assert_eq!(info.image_colorspace.as_deref(), Some("srgb"));
    }

    // A 1x1 opaque frame uses the RGB/RUN path and stays tiny.
    let single = Frame::new(1, 1, vec![9, 8, 7, 255]).unwrap();
    let encoded = encode_qoi(&single).unwrap();
    assert_eq!(decode_qoi(&encoded).unwrap().rgba(), single.rgba());

    // A solid 64x64 frame compresses via RUN chunks far below raw size.
    let solid = Frame::new(64, 64, [10, 20, 30, 255].repeat(64 * 64)).unwrap();
    let encoded = encode_qoi(&solid).unwrap();
    assert!(
        encoded.len() < 128,
        "solid QOI should use RUN compression, got {} bytes",
        encoded.len()
    );
    assert_eq!(decode_qoi(&encoded).unwrap().rgba(), solid.rgba());

    // Repetition exercises INDEX and mixed opcode families losslessly.
    let pattern = Frame::new(
        8,
        8,
        [
            [10, 20, 30, 255],
            [11, 22, 33, 255],
            [200, 10, 5, 128],
            [10, 20, 30, 255],
            [255, 255, 255, 0],
            [10, 20, 31, 255],
            [200, 10, 5, 128],
            [10, 20, 30, 255],
        ]
        .repeat(8)
        .concat(),
    )
    .unwrap();
    let encoded = encode_qoi(&pattern).unwrap();
    assert_eq!(decode_qoi(&encoded).unwrap().rgba(), pattern.rgba());

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-qoi-probe-{}.qoi",
        std::process::id()
    ));
    std::fs::write(&path, &encoded).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Qoi);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Qoi);
    assert_eq!((path_info.width, path_info.height), (Some(8), Some(8)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn qoi_decodes_all_chunk_types_and_linear_colorspace() {
    // 6 pixels: RGBA, DIFF(+1,+1,-1), LUMA(dg=+5, dr=-2, db=+3), RGB, RUN(2).
    let chunks = [
        0xFF, 10, 20, 30, 128, // RGBA
        0x7D, // DIFF: dr=+1, dg=+1, db=-1 -> [11,21,29,128]
        0xA5, 0x6B, // LUMA: dg=5, dr-dg=-2, db-dg=+3 -> [14,26,37,128]
        0xFE, 1, 2, 3, // RGB (alpha stays 128)
        0xC1, // RUN of 2 copies of [1,2,3,128]
    ];
    let bytes = stream(6, 1, 4, 1, &chunks);
    let decoded = decode_qoi(&bytes).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[
            10, 20, 30, 128, 11, 21, 29, 128, 14, 26, 37, 128, 1, 2, 3, 128, 1, 2, 3, 128, 1,
            2, 3, 128
        ]
    );
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_colorspace.as_deref(), Some("linear"));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));

    // INDEX + RGB + RUN(1) exercises the index table and single-pixel RUN.
    let hash = (1 * 3 + 2 * 5 + 3 * 7 + 4 * 11) % 64; // 14
    let chunks = [
        0xFF, 1, 2, 3, 4, // RGBA(1,2,3,4)
        0xFE, 5, 6, 7, // RGB(5,6,7), alpha 4
        0x00 | hash as u8, // INDEX(1,2,3,4)
        0xC0, // RUN 1 copy of current pixel
    ];
    let bytes = stream(4, 1, 4, 0, &chunks);
    let decoded = decode_qoi(&bytes).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[1, 2, 3, 4, 5, 6, 7, 4, 1, 2, 3, 4, 1, 2, 3, 4]
    );

    // RUN from the initial pixel (opaque black) with channels 3.
    let bytes = stream(2, 1, 3, 0, &[0xC1]);
    let decoded = decode_qoi(&bytes).unwrap();
    assert_eq!(decoded.rgba(), &[0, 0, 0, 255, 0, 0, 0, 255]);
    assert_eq!(probe_media(&bytes).unwrap().image_color_type.as_deref(), Some("rgb"));

    // DIFF negative deltas wrap at 0 (1-2 = 255 in u8 wrapping arithmetic).
    let wrapping = stream(2, 1, 3, 0, &[0xFE, 1, 1, 1, 0x40]);
    assert_eq!(
        decode_qoi(&wrapping).unwrap().rgba(),
        &[1, 1, 1, 255, 255, 255, 255, 255]
    );
}

#[test]
fn qoi_rejects_malformed_truncated_trailing_and_limits() {
    assert!(matches!(decode_qoi(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_qoi(b"qoif"), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_qoi(b"not a qoi file at all"),
        Err(CodecError::Decode(_))
    ));
    let valid = encode_qoi(&smooth_frame(4, 3)).unwrap();
    assert!(matches!(
        decode_qoi(&valid[..valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut bad_marker = valid.clone();
    let last = bad_marker.len() - 1;
    bad_marker[last] = 2;
    assert!(matches!(decode_qoi(&bad_marker), Err(CodecError::Decode(_))));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(decode_qoi(&trailing), Err(CodecError::Decode(_))));

    for (width, height, channels, colorspace) in [
        (0, 1, 3, 0),
        (1, 0, 3, 0),
        (1, 1, 2, 0),
        (1, 1, 5, 0),
        (1, 1, 3, 2),
        (1, 1, 4, 255),
    ] {
        let bytes = stream(width, height, channels, colorspace, &[0xC0]);
        assert!(
            matches!(decode_qoi(&bytes), Err(CodecError::Decode(_))),
            "expected decode error for {width}x{height} channels={channels} colorspace={colorspace}"
        );
    }

    // RUN past the pixel count and truncated chunk payloads.
    assert!(matches!(
        decode_qoi(&stream(1, 1, 3, 0, &[0xC1])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_qoi(&stream(1, 1, 3, 0, &[0xFE, 1, 2])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_qoi(&stream(1, 1, 4, 0, &[0xFF, 1, 2, 3])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_qoi(&stream(1, 1, 3, 0, &[0x80])),
        Err(CodecError::Decode(_))
    ));
    // A 3-channel stream must decode opaque; alpha data is malformed.
    assert!(matches!(
        decode_qoi(&stream(1, 1, 3, 0, &[0xFF, 1, 2, 3, 128])),
        Err(CodecError::Decode(_))
    ));
    // Missing end marker, and extra opcode bytes before the marker.
    let mut no_marker = header(1, 1, 3, 0);
    no_marker.extend_from_slice(&[0xFE, 1, 2, 3]);
    assert!(matches!(decode_qoi(&no_marker), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_qoi(&stream(1, 1, 3, 0, &[0xFE, 1, 2, 3, 0xFE, 4, 5, 6])),
        Err(CodecError::Decode(_))
    ));

    // Oversized headers fail typed unsupported before allocation.
    for (width, height) in [
        (MAX_QOI_DIMENSION + 1, 1),
        (1, MAX_QOI_DIMENSION + 1),
        (16_384, 4_097),
        (u32::MAX, u32::MAX),
    ] {
        let bytes = header(width, height, 4, 0);
        assert!(
            matches!(decode_qoi(&bytes), Err(CodecError::Unsupported(_))),
            "expected unsupported for {width}x{height}"
        );
        assert!(matches!(
            probe_media(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }
    assert!(matches!(
        probe_media(b"qoif\x00\x00"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(b"not qoi"),
        Err(CodecError::Unsupported(_))
    ));

    let wide = Frame::new(
        MAX_QOI_DIMENSION + 1,
        1,
        vec![0u8; ((MAX_QOI_DIMENSION + 1) * 4) as usize],
    )
    .unwrap();
    assert!(matches!(encode_qoi(&wide), Err(CodecError::Unsupported(_))));
}
