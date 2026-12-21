//! M35 codec coverage: PSD v1 composite decode/encode (RGB/RGBA/grayscale/CMYK,
//! 8/16-bit, Raw/RLE PackBits, skipped sections, probe, malformed/truncated/
//! trailing/unsupported/limit typed errors).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_PSD_DIMENSION, MAX_PSD_INPUT_BYTES,
    MAX_PSD_OUTPUT_BYTES, MAX_PSD_PIXELS, decode_psd, encode_psd, probe_media, probe_media_path,
    probe_path,
};

fn header(width: u32, height: u32, channels: u16, depth: u16, mode: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"8BPS");
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 6]);
    bytes.extend_from_slice(&channels.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&depth.to_be_bytes());
    bytes.extend_from_slice(&mode.to_be_bytes());
    bytes
}

fn build_psd(
    header_bytes: &[u8],
    color_mode_data: &[u8],
    resources: &[u8],
    layers: &[u8],
    compression: u16,
    image_data: &[u8],
) -> Vec<u8> {
    let mut bytes = header_bytes.to_vec();
    bytes.extend_from_slice(&(color_mode_data.len() as u32).to_be_bytes());
    bytes.extend_from_slice(color_mode_data);
    bytes.extend_from_slice(&(resources.len() as u32).to_be_bytes());
    bytes.extend_from_slice(resources);
    bytes.extend_from_slice(&(layers.len() as u32).to_be_bytes());
    bytes.extend_from_slice(layers);
    bytes.extend_from_slice(&compression.to_be_bytes());
    bytes.extend_from_slice(image_data);
    bytes
}

fn raw_psd(
    width: u32,
    height: u32,
    channels: u16,
    depth: u16,
    mode: u16,
    planes: &[&[u8]],
) -> Vec<u8> {
    assert_eq!(planes.len(), usize::from(channels));
    let mut data = Vec::new();
    for plane in planes {
        data.extend_from_slice(plane);
    }
    build_psd(&header(width, height, channels, depth, mode), &[], &[], &[], 0, &data)
}

fn rle_psd(
    width: u32,
    height: u32,
    channels: u16,
    depth: u16,
    mode: u16,
    rows: &[Vec<u8>],
) -> Vec<u8> {
    assert_eq!(rows.len(), usize::from(channels) * height as usize);
    let mut data = Vec::new();
    for row in rows {
        data.extend_from_slice(&(row.len() as u16).to_be_bytes());
    }
    for row in rows {
        data.extend_from_slice(row);
    }
    build_psd(&header(width, height, channels, depth, mode), &[], &[], &[], 1, &data)
}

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

#[test]
fn psd_encode_decode_roundtrip_rgb_rgba_odd_tiny_determinism_and_probe() {
    assert_eq!(MAX_PSD_DIMENSION, 16_384);
    assert_eq!(MAX_PSD_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_PSD_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_PSD_OUTPUT_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (2, 1), (3, 2), (17, 9), (9, 17)] {
        let opaque = smooth_frame(width, height);
        let first = encode_psd(&opaque).expect("encode opaque PSD");
        let second = encode_psd(&opaque).expect("encode opaque PSD again");
        assert_eq!(first, second, "PSD encoding must be deterministic");
        assert_eq!(&first[0..4], b"8BPS");
        assert_eq!(&first[4..6], &[0u8, 1], "version 1");
        assert_eq!(&first[6..12], &[0u8; 6], "reserved bytes zero");
        assert_eq!(u16::from_be_bytes(first[12..14].try_into().unwrap()), 3);
        assert_eq!(
            u32::from_be_bytes(first[14..18].try_into().unwrap()),
            height
        );
        assert_eq!(
            u32::from_be_bytes(first[18..22].try_into().unwrap()),
            width
        );
        assert_eq!(u16::from_be_bytes(first[22..24].try_into().unwrap()), 8);
        assert_eq!(u16::from_be_bytes(first[24..26].try_into().unwrap()), 3);
        assert_eq!(&first[26..38], &[0u8; 12], "empty helper sections");
        assert_eq!(
            u16::from_be_bytes(first[38..40].try_into().unwrap()),
            0,
            "Raw compression"
        );
        let pixels = (width * height) as usize;
        assert_eq!(first.len(), 40 + pixels * 3);
        for channel in 0..3usize {
            for index in 0..pixels {
                assert_eq!(
                    first[40 + channel * pixels + index],
                    opaque.rgba()[index * 4 + channel],
                    "planar channel {channel} pixel {index}"
                );
            }
        }
        let decoded = decode_psd(&first).expect("decode opaque PSD");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        assert_eq!(decoded.rgba(), opaque.rgba(), "opaque PSD roundtrip");
        assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

        let alpha = alpha_frame(width, height);
        let first = encode_psd(&alpha).expect("encode RGBA PSD");
        let second = encode_psd(&alpha).expect("encode RGBA PSD again");
        assert_eq!(first, second, "RGBA PSD encoding must be deterministic");
        assert_eq!(u16::from_be_bytes(first[12..14].try_into().unwrap()), 4);
        assert_eq!(first.len(), 40 + pixels * 4);
        let decoded = decode_psd(&first).expect("decode RGBA PSD");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        assert_eq!(
            decoded.rgba(),
            alpha.rgba(),
            "straight-alpha PSD roundtrip is lossless"
        );

        let info = probe_media(&first).expect("probe RGBA PSD");
        assert_eq!(info.container, ContainerFormat::Psd);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("psd"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(4));
        assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
        assert_eq!(info.image_color_mode.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.image_colorspace, None);
        assert_eq!(info.video_pixel_format, None);
    }

    let single = Frame::new(1, 1, vec![9, 8, 7, 255]).unwrap();
    let encoded = encode_psd(&single).unwrap();
    assert_eq!(decode_psd(&encoded).unwrap().rgba(), single.rgba());

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-psd-probe-{}.psd",
        std::process::id()
    ));
    std::fs::write(&path, &encoded).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Psd);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Psd);
    assert_eq!((path_info.width, path_info.height), (Some(1), Some(1)));
    let _ = std::fs::remove_file(&path);

    let wide = Frame::new(
        MAX_PSD_DIMENSION + 1,
        1,
        vec![0u8; ((MAX_PSD_DIMENSION + 1) * 4) as usize],
    )
    .unwrap();
    assert!(matches!(encode_psd(&wide), Err(CodecError::Unsupported(_))));
}

#[test]
fn psd_decodes_raw_rle_grayscale_cmyk_depths_channels_and_skipped_sections() {
    // Non-empty color mode data, image resources, and layer/mask sections are
    // bounds-validated and skipped; only the flattened RGB composite is read.
    let rgba = build_psd(
        &header(2, 2, 3, 8, 3),
        &[1, 2, 3, 4, 5],
        &[9, 8, 7, 6],
        &[5, 4, 3, 2, 1, 0],
        0,
        &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
    );
    let decoded = decode_psd(&rgba).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[10, 50, 90, 255, 20, 60, 100, 255, 30, 70, 110, 255, 40, 80, 120, 255]
    );
    let info = probe_media(&rgba).unwrap();
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_color_mode.as_deref(), Some("rgb"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // RGB 4-channel straight alpha.
    let rgba4 = raw_psd(
        2,
        1,
        4,
        8,
        3,
        &[&[1, 2], &[3, 4], &[5, 6], &[7, 8]],
    );
    assert_eq!(
        decode_psd(&rgba4).unwrap().rgba(),
        &[1, 3, 5, 7, 2, 4, 6, 8]
    );

    // RGB extra channels beyond base+1 are ignored and output is opaque.
    let rgb5 = raw_psd(
        1,
        1,
        5,
        8,
        3,
        &[&[11], &[22], &[33], &[44], &[55]],
    );
    assert_eq!(decode_psd(&rgb5).unwrap().rgba(), &[11, 22, 33, 255]);
    let info = probe_media(&rgb5).unwrap();
    assert_eq!(info.image_channels, Some(5));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_color_mode.as_deref(), Some("rgb"));

    // Grayscale 1 channel, 2 channels (alpha), and 3 channels (extra ignored).
    let gray = raw_psd(2, 2, 1, 8, 1, &[&[10, 20, 30, 40]]);
    assert_eq!(
        decode_psd(&gray).unwrap().rgba(),
        &[10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255, 40, 40, 40, 255]
    );
    let gray_info = probe_media(&gray).unwrap();
    assert_eq!(gray_info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(gray_info.image_color_mode.as_deref(), Some("grayscale"));
    assert_eq!(gray_info.image_channels, Some(1));

    let gray_alpha = raw_psd(1, 2, 2, 8, 1, &[&[100, 150], &[128, 64]]);
    assert_eq!(
        decode_psd(&gray_alpha).unwrap().rgba(),
        &[100, 100, 100, 128, 150, 150, 150, 64]
    );
    let gra = probe_media(&gray_alpha).unwrap();
    assert_eq!(gra.image_color_type.as_deref(), Some("grayscale_alpha"));
    assert_eq!(gra.image_channels, Some(2));

    let gray3 = raw_psd(1, 1, 3, 8, 1, &[&[77], &[88], &[99]]);
    assert_eq!(decode_psd(&gray3).unwrap().rgba(), &[77, 77, 77, 255]);
    let gray3_info = probe_media(&gray3).unwrap();
    assert_eq!(gray3_info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(gray3_info.image_channels, Some(3));

    // CMYK naive conversion: (255 - c) * (255 - k) / 255 rounded to nearest.
    let cmyk = raw_psd(
        2,
        1,
        4,
        8,
        4,
        &[&[51, 0], &[102, 0], &[153, 0], &[51, 0]],
    );
    assert_eq!(
        decode_psd(&cmyk).unwrap().rgba(),
        &[163, 122, 82, 255, 255, 255, 255, 255]
    );
    let cmyk_info = probe_media(&cmyk).unwrap();
    assert_eq!(cmyk_info.image_color_type.as_deref(), Some("cmyk"));
    assert_eq!(cmyk_info.image_color_mode.as_deref(), Some("cmyk"));
    assert_eq!(cmyk_info.image_channels, Some(4));

    let cmyk_alpha = raw_psd(
        1,
        2,
        5,
        8,
        4,
        &[&[51, 51], &[102, 102], &[153, 153], &[51, 51], &[77, 200]],
    );
    assert_eq!(
        decode_psd(&cmyk_alpha).unwrap().rgba(),
        &[163, 122, 82, 77, 163, 122, 82, 200]
    );
    let cmyk_alpha_info = probe_media(&cmyk_alpha).unwrap();
    assert_eq!(
        cmyk_alpha_info.image_color_type.as_deref(),
        Some("cmyk_alpha")
    );
    assert_eq!(cmyk_alpha_info.image_channels, Some(5));

    let cmyk6 = raw_psd(
        1,
        1,
        6,
        8,
        4,
        &[&[51], &[102], &[153], &[51], &[1], &[2]],
    );
    assert_eq!(decode_psd(&cmyk6).unwrap().rgba(), &[163, 122, 82, 255]);
    let cmyk6_info = probe_media(&cmyk6).unwrap();
    assert_eq!(cmyk6_info.image_color_type.as_deref(), Some("cmyk"));
    assert_eq!(cmyk6_info.image_channels, Some(6));

    // 16-bit big-endian samples take the high byte; alpha also high byte.
    let rgb16 = raw_psd(
        1,
        1,
        4,
        16,
        3,
        &[
            &[0x12, 0x34],
            &[0xAB, 0xCD],
            &[0xFF, 0x00],
            &[0x80, 0x7F],
        ],
    );
    assert_eq!(decode_psd(&rgb16).unwrap().rgba(), &[0x12, 0xAB, 0xFF, 0x80]);
    let rgb16_info = probe_media(&rgb16).unwrap();
    assert_eq!(rgb16_info.image_bits_per_channel, Some(16));
    assert_eq!(rgb16_info.image_channels, Some(4));
    assert_eq!(rgb16_info.image_color_type.as_deref(), Some("rgba"));

    let cmyk16 = raw_psd(
        1,
        1,
        4,
        16,
        4,
        &[
            &[0x33, 0x00],
            &[0x66, 0x00],
            &[0x99, 0x00],
            &[0x33, 0x00],
        ],
    );
    assert_eq!(decode_psd(&cmyk16).unwrap().rgba(), &[163, 122, 82, 255]);

    // RLE RGBA 2x2: literal and repeat runs, all channels, alpha preserved.
    let rle_rgba = rle_psd(
        2,
        2,
        4,
        8,
        3,
        &[
            vec![0x01, 10, 20],
            vec![0x01, 30, 40],
            vec![0xFF, 50],
            vec![0x01, 60, 70],
            vec![0x01, 80, 90],
            vec![0xFF, 100],
            vec![0x01, 128, 255],
            vec![0x01, 0, 64],
        ],
    );
    assert_eq!(
        decode_psd(&rle_rgba).unwrap().rgba(),
        &[
            10, 50, 80, 128, 20, 50, 90, 255, 30, 60, 100, 0, 40, 70, 100, 64
        ]
    );
    let rle_info = probe_media(&rle_rgba).unwrap();
    assert_eq!(rle_info.image_compression.as_deref(), Some("rle"));
    assert_eq!(rle_info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(rle_info.image_channels, Some(4));

    // PackBits 0x80 no-op padding is accepted within a row.
    let rle_noop = rle_psd(2, 1, 1, 8, 1, &[vec![0x80, 0x01, 10, 20, 0x80]]);
    assert_eq!(
        decode_psd(&rle_noop).unwrap().rgba(),
        &[10, 10, 10, 255, 20, 20, 20, 255]
    );

    // RLE grayscale 16-bit uses byte rows of width*2 and takes high bytes.
    let rle_gray16 = rle_psd(2, 1, 1, 16, 1, &[vec![0x03, 0x12, 0x34, 0xAB, 0xCD]]);
    assert_eq!(
        decode_psd(&rle_gray16).unwrap().rgba(),
        &[0x12, 0x12, 0x12, 255, 0xAB, 0xAB, 0xAB, 255]
    );
    let gray16_info = probe_media(&rle_gray16).unwrap();
    assert_eq!(gray16_info.image_bits_per_channel, Some(16));
    assert_eq!(gray16_info.image_compression.as_deref(), Some("rle"));

    // RLE CMYK 5-channel preserves alpha decoded after CMYK conversion.
    let rle_cmyk_alpha = rle_psd(
        1,
        1,
        5,
        8,
        4,
        &[
            vec![0x00, 51],
            vec![0x00, 102],
            vec![0x00, 153],
            vec![0x00, 51],
            vec![0x00, 77],
        ],
    );
    assert_eq!(
        decode_psd(&rle_cmyk_alpha).unwrap().rgba(),
        &[163, 122, 82, 77]
    );
}

#[test]
fn psd_rejects_malformed_truncated_trailing_unsupported_and_limits() {
    assert!(matches!(decode_psd(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_psd(&[0u8; 25]),
        Err(CodecError::Decode(_))
    ));
    let mut bad_signature = encode_psd(&smooth_frame(1, 1)).unwrap();
    bad_signature[0] = b'X';
    assert!(matches!(
        decode_psd(&bad_signature),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_psd(b"not a psd stream at all, definitely not"),
        Err(CodecError::Decode(_))
    ));

    let mut reserved = header(1, 1, 3, 8, 3);
    reserved[11] = 1;
    assert!(matches!(
        decode_psd(&build_psd(&reserved, &[], &[], &[], 0, &[0u8; 3])),
        Err(CodecError::Decode(_))
    ));

    let mut psb = header(1, 1, 3, 8, 3);
    psb[4..6].copy_from_slice(&2u16.to_be_bytes());
    assert!(matches!(
        decode_psd(&psb),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(probe_media(&psb), Err(CodecError::Unsupported(_))));
    let mut version3 = header(1, 1, 3, 8, 3);
    version3[4..6].copy_from_slice(&3u16.to_be_bytes());
    assert!(matches!(
        decode_psd(&version3),
        Err(CodecError::Decode(_))
    ));

    for channels in [0u16, 57] {
        let bytes = build_psd(
            &header(1, 1, channels, 8, 3),
            &[],
            &[],
            &[],
            0,
            &[],
        );
        assert!(
            matches!(decode_psd(&bytes), Err(CodecError::Decode(_))),
            "channel count {channels}"
        );
    }
    for (width, height) in [(0, 1), (1, 0)] {
        let bytes = header(width, height, 3, 8, 3);
        assert!(matches!(decode_psd(&bytes), Err(CodecError::Decode(_))));
    }

    // Oversized dimensions/pixels fail typed unsupported before allocation.
    for (width, height) in [
        (MAX_PSD_DIMENSION + 1, 1),
        (1, MAX_PSD_DIMENSION + 1),
        (16_384, 4_097),
        (30_000, 1),
    ] {
        let bytes = header(width, height, 3, 8, 3);
        assert!(
            matches!(decode_psd(&bytes), Err(CodecError::Unsupported(_))),
            "dimensions {width}x{height}"
        );
        assert!(matches!(
            probe_media(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }

    for depth in [1u16, 32] {
        let bytes = header(1, 1, 3, depth, 3);
        assert!(matches!(
            decode_psd(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }
    for depth in [0u16, 7, 9] {
        let bytes = header(1, 1, 3, depth, 3);
        assert!(matches!(decode_psd(&bytes), Err(CodecError::Decode(_))));
    }

    for mode in [0u16, 2, 7, 8, 9] {
        let bytes = header(1, 1, 3, 8, mode);
        assert!(
            matches!(decode_psd(&bytes), Err(CodecError::Unsupported(_))),
            "mode {mode}"
        );
        assert!(matches!(
            probe_media(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }
    for mode in [5u16, 6, 10] {
        let bytes = header(1, 1, 3, 8, mode);
        assert!(matches!(decode_psd(&bytes), Err(CodecError::Decode(_))));
    }
    assert!(matches!(
        decode_psd(&header(1, 1, 2, 8, 3)),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_psd(&header(1, 1, 3, 8, 4)),
        Err(CodecError::Decode(_))
    ));

    // Truncated sections and missing compression.
    let valid = encode_psd(&smooth_frame(2, 2)).unwrap();
    assert!(matches!(
        decode_psd(&valid[..valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(
        decode_psd(&trailing),
        Err(CodecError::Decode(_))
    ));
    let mut section_truncated = header(1, 1, 3, 8, 3);
    section_truncated.extend_from_slice(&5u32.to_be_bytes());
    section_truncated.extend_from_slice(&[1, 2]);
    assert!(matches!(
        decode_psd(&section_truncated),
        Err(CodecError::Decode(_))
    ));
    let mut resources_truncated = header(1, 1, 3, 8, 3);
    resources_truncated.extend_from_slice(&0u32.to_be_bytes());
    resources_truncated.extend_from_slice(&3u32.to_be_bytes());
    resources_truncated.extend_from_slice(&[1]);
    assert!(matches!(
        decode_psd(&resources_truncated),
        Err(CodecError::Decode(_))
    ));
    let mut layers_truncated = header(1, 1, 3, 8, 3);
    layers_truncated.extend_from_slice(&0u32.to_be_bytes());
    layers_truncated.extend_from_slice(&0u32.to_be_bytes());
    layers_truncated.extend_from_slice(&4u32.to_be_bytes());
    layers_truncated.extend_from_slice(&[1, 2]);
    assert!(matches!(
        decode_psd(&layers_truncated),
        Err(CodecError::Decode(_))
    ));
    let mut missing_compression = header(1, 1, 3, 8, 3);
    missing_compression.extend_from_slice(&[0u8; 12]);
    assert!(matches!(
        decode_psd(&missing_compression),
        Err(CodecError::Decode(_))
    ));

    for compression in [2u16, 3, 4, u16::MAX] {
        let bytes = build_psd(&header(1, 1, 1, 8, 1), &[], &[], &[], compression, &[]);
        assert!(
            matches!(decode_psd(&bytes), Err(CodecError::Unsupported(_))),
            "compression {compression}"
        );
        assert!(matches!(
            probe_media(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }

    // Raw length exactness: truncated and trailing data.
    let mut raw_truncated = raw_psd(1, 1, 3, 8, 3, &[&[1], &[2], &[3]]);
    raw_truncated.pop();
    assert!(matches!(
        decode_psd(&raw_truncated),
        Err(CodecError::Decode(_))
    ));
    let raw_trailing = build_psd(
        &header(1, 1, 3, 8, 3),
        &[],
        &[],
        &[],
        0,
        &[1, 2, 3, 4],
    );
    assert!(matches!(
        decode_psd(&raw_trailing),
        Err(CodecError::Decode(_))
    ));

    // RLE table and payload strictness.
    let table_truncated = build_psd(&header(2, 1, 1, 8, 1), &[], &[], &[], 1, &[0]);
    assert!(matches!(
        decode_psd(&table_truncated),
        Err(CodecError::Decode(_))
    ));
    let table_overflow = build_psd(
        &header(2, 1, 1, 8, 1),
        &[],
        &[],
        &[],
        1,
        &[0, 5, 0x01, 1, 2],
    );
    assert!(matches!(
        decode_psd(&table_overflow),
        Err(CodecError::Decode(_))
    ));
    let rle_trailing = build_psd(
        &header(2, 1, 1, 8, 1),
        &[],
        &[],
        &[],
        1,
        &[0, 1, 0x00, 5, 99],
    );
    assert!(matches!(
        decode_psd(&rle_trailing),
        Err(CodecError::Decode(_))
    ));

    for (row, _label) in [
        (vec![0x01, 10], "truncated literal"),
        (vec![0xFF], "truncated repeat"),
        (vec![0x02, 1, 2, 3], "literal overflow"),
        (vec![0xFE, 1], "repeat overflow"),
        (vec![0x00, 5], "short row"),
        (vec![0x01, 1, 2, 0x00, 3], "trailing literal in row"),
        (vec![], "empty row"),
    ] {
        let bytes = rle_psd(2, 1, 1, 8, 1, &[row]);
        assert!(
            matches!(decode_psd(&bytes), Err(CodecError::Decode(_))),
            "expected decode error for {}",
            _label
        );
    }

    // Probe errors for truncated/non-PSD bytes.
    assert!(matches!(
        probe_media(b"8BPS\x00\x01"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(b"not psd"),
        Err(CodecError::Unsupported(_))
    ));
}