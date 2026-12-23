//! M35 codec coverage: PCX (ZSoft PC Paintbrush) still-image decode/encode,
//! probe metadata, deterministic roundtrips, indexed/palette layouts, malformed/
//! truncated/trailing/unsupported errors, and resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_PCX_DIMENSION, MAX_PCX_INPUT_BYTES,
    MAX_PCX_OUTPUT_BYTES, MAX_PCX_PIXELS, MAX_PCX_WORKING_BYTES, decode_pcx, encode_pcx,
    probe_media, probe_media_path, probe_path,
};

const HEADER_BYTES: usize = 128;

fn header_bounds(
    version: u8,
    encoding: u8,
    bits_per_pixel: u8,
    planes: u8,
    xmin: u16,
    ymin: u16,
    xmax: u16,
    ymax: u16,
    bytes_per_line: u16,
    palette16: &[u8; 48],
) -> Vec<u8> {
    let mut header = vec![0u8; HEADER_BYTES];
    header[0] = 0x0A;
    header[1] = version;
    header[2] = encoding;
    header[3] = bits_per_pixel;
    header[4..6].copy_from_slice(&xmin.to_le_bytes());
    header[6..8].copy_from_slice(&ymin.to_le_bytes());
    header[8..10].copy_from_slice(&xmax.to_le_bytes());
    header[10..12].copy_from_slice(&ymax.to_le_bytes());
    header[16..64].copy_from_slice(palette16);
    header[65] = planes;
    header[66..68].copy_from_slice(&bytes_per_line.to_le_bytes());
    header
}

fn rle_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < data.len() {
        let value = data[index];
        let mut run = 1usize;
        while run < 63 && index + run < data.len() && data[index + run] == value {
            run += 1;
        }
        if run > 1 || value >= 0xC0 {
            out.push(0xC0 | run as u8);
            out.push(value);
        } else {
            out.push(value);
        }
        index += run;
    }
    out
}

fn palette16(color_for: impl Fn(u8) -> [u8; 3]) -> [u8; 48] {
    let mut palette = [0u8; 48];
    for index in 0..16u8 {
        let rgb = color_for(index);
        let offset = usize::from(index) * 3;
        palette[offset] = rgb[0];
        palette[offset + 1] = rgb[1];
        palette[offset + 2] = rgb[2];
    }
    palette
}

fn indexed16_palette() -> [u8; 48] {
    palette16(|index| {
        [
            10u8.wrapping_add(index.wrapping_mul(30)),
            20u8.wrapping_add(index.wrapping_mul(15)),
            30u8.wrapping_add(index.wrapping_mul(12)),
        ]
    })
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

fn opaque_pattern(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 53 % 256) as u8,
                (index * 29 % 256) as u8,
                (index * 97 % 256) as u8,
                255,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn header_only_pcx(bits_per_pixel: u8, planes: u8, xmax: u16, ymax: u16, bytes_per_line: u16) -> Vec<u8> {
    header_bounds(
        5,
        1,
        bits_per_pixel,
        planes,
        0,
        0,
        xmax,
        ymax,
        bytes_per_line,
        &[0u8; 48],
    )
}

fn valid_tiny_rgb_pcx() -> Vec<u8> {
    let mut bytes = header_bounds(5, 1, 8, 3, 0, 0, 0, 0, 2, &[0u8; 48]);
    for plane_value in [5u8, 6, 7] {
        bytes.extend_from_slice(&rle_encode(&[plane_value, 0]));
    }
    bytes
}

#[test]
fn pcx_encode_decode_roundtrip_determinism_probe_and_bounds() {
    assert_eq!(MAX_PCX_DIMENSION, 16_384);
    assert_eq!(MAX_PCX_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_PCX_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_PCX_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_PCX_WORKING_BYTES, 256 * 1024 * 1024);

    // Odd width (5) requires even bytes_per_line padding (6) and includes
    // bytes >= 0xC0 that must be escaped by the RLE encoder.
    for (width, height) in [(1, 1), (5, 3), (16, 2), (17, 5)] {
        let frame = opaque_pattern(width, height);
        let first = encode_pcx(&frame).expect("encode PCX");
        let second = encode_pcx(&frame).expect("encode PCX again");
        assert_eq!(first, second, "PCX encoding must be deterministic");
        assert_eq!(first[0], 0x0A);
        assert_eq!(first[1], 5, "version 5");
        assert_eq!(first[2], 1, "RLE encoding");
        assert_eq!(first[3], 8, "8 bits per pixel");
        assert_eq!(u16::from_le_bytes([first[4], first[5]]), 0);
        assert_eq!(u16::from_le_bytes([first[6], first[7]]), 0);
        assert_eq!(
            u16::from_le_bytes([first[8], first[9]]),
            u16::try_from(width - 1).unwrap()
        );
        assert_eq!(
            u16::from_le_bytes([first[10], first[11]]),
            u16::try_from(height - 1).unwrap()
        );
        assert_eq!(first[65], 3, "3 planes RGB");
        let expected_bytes_per_line = (width + 1) & !1;
        assert_eq!(
            u16::from_le_bytes([first[66], first[67]]),
            u16::try_from(expected_bytes_per_line).unwrap(),
            "bytes_per_line rounded up to even"
        );
        assert_eq!(u16::from_le_bytes([first[68], first[69]]), 1);
        assert_eq!(decode_pcx(&first).expect("decode PCX"), frame);

        let info = probe_media(&first).expect("probe PCX");
        assert_eq!(info.container, ContainerFormat::Pcx);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("pcx"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("rle"));
        assert_eq!(info.image_color_mode, None);
        assert_eq!(info.image_colorspace, None);
    }

    // Alpha is dropped to opaque 255 on encode.
    let frame = Frame::new(
        4,
        1,
        vec![
            1, 2, 3, 0, 200, 100, 50, 64, 10, 20, 30, 200, 255, 255, 255, 255,
        ],
    )
    .unwrap();
    let encoded = encode_pcx(&frame).unwrap();
    let decoded = decode_pcx(&encoded).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[
            1, 2, 3, 255, 200, 100, 50, 255, 10, 20, 30, 255, 255, 255, 255, 255
        ]
    );

    // Long runs >63 bytes are split into multiple RLE runs, and runs of bytes
    // >= 0xC0 are escaped; the result is much smaller than raw RGB rows.
    let run_frame = Frame::new(70, 1, [0xC3, 0x11, 0x22, 255].repeat(70)).unwrap();
    let run_encoded = encode_pcx(&run_frame).unwrap();
    assert!(run_encoded.len() < HEADER_BYTES + 70 * 3);
    assert_eq!(decode_pcx(&run_encoded).unwrap(), run_frame);
    assert!(
        run_encoded[HEADER_BYTES..]
            .windows(2)
            .any(|pair| pair[0] == 0xFF && pair[1] == 0xC3)
    );

    // Maximum supported side roundtrips on a bounded single-row frame.
    let max_side = Frame::new(
        MAX_PCX_DIMENSION,
        1,
        [10, 20, 30, 255].repeat(MAX_PCX_DIMENSION as usize),
    )
    .unwrap();
    let max_encoded = encode_pcx(&max_side).unwrap();
    assert_eq!(decode_pcx(&max_encoded).unwrap(), max_side);

    // Probe paths.
    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-pcx-{}.pcx",
        std::process::id()
    ));
    std::fs::write(&path, &encoded).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Pcx);
    assert_eq!(
        probe_media_path(&path).unwrap().container,
        ContainerFormat::Pcx
    );
    let _ = std::fs::remove_file(&path);

    // Oversized encode sides/limits return typed unsupported.
    let wide = Frame::new(
        MAX_PCX_DIMENSION + 1,
        1,
        vec![0u8; ((MAX_PCX_DIMENSION + 1) * 4) as usize],
    )
    .unwrap();
    assert!(matches!(encode_pcx(&wide), Err(CodecError::Unsupported(_))));
    let tall = Frame::new(
        1,
        MAX_PCX_DIMENSION + 1,
        vec![0u8; ((MAX_PCX_DIMENSION + 1) * 4) as usize],
    )
    .unwrap();
    assert!(matches!(encode_pcx(&tall), Err(CodecError::Unsupported(_))));
}

#[test]
fn pcx_decodes_indexed256_vga_palette_variants() {
    let width = 3u16;
    let height = 2u16;
    let bytes_per_line = 4u16;
    let mut bytes = header_bounds(
        5,
        1,
        8,
        1,
        0,
        0,
        width - 1,
        height - 1,
        bytes_per_line,
        &[0xFFu8; 48],
    );
    let mut data = Vec::new();
    data.extend_from_slice(&rle_encode(&[0, 1, 192, 0]));
    data.extend_from_slice(&rle_encode(&[5, 1, 5, 0]));
    bytes.extend_from_slice(&data);
    let mut palette = vec![0u8; 768];
    for (index, rgb) in [
        (0usize, [1u8, 2, 3]),
        (1, [200, 100, 50]),
        (5, [255, 255, 255]),
        (192, [9, 8, 7]),
    ] {
        palette[index * 3..index * 3 + 3].copy_from_slice(&rgb);
    }
    bytes.push(0x0C);
    bytes.extend_from_slice(&palette);

    let frame = decode_pcx(&bytes).expect("decode 8-bit indexed PCX");
    assert_eq!((frame.width(), frame.height()), (3, 2));
    assert_pixel(&frame, 0, 0, [1, 2, 3, 255]);
    assert_pixel(&frame, 1, 0, [200, 100, 50, 255]);
    assert_pixel(&frame, 2, 0, [9, 8, 7, 255]);
    assert_pixel(&frame, 0, 1, [255, 255, 255, 255]);
    assert_pixel(&frame, 1, 1, [200, 100, 50, 255]);
    assert_pixel(&frame, 2, 1, [255, 255, 255, 255]);

    let info = probe_media(&bytes).expect("probe indexed PCX");
    assert_eq!(info.container, ContainerFormat::Pcx);
    assert_eq!(info.width, Some(3));
    assert_eq!(info.height, Some(2));
    assert_eq!(info.video_codec.as_deref(), Some("pcx"));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_compression.as_deref(), Some("rle"));

    // Versions 0/2/3/4/5 are accepted consistently.
    for version in [0u8, 2, 3, 4, 5] {
        let mut variant = bytes.clone();
        variant[1] = version;
        assert_eq!(decode_pcx(&variant).unwrap(), frame);
        assert_eq!(
            probe_media(&variant).unwrap().container,
            ContainerFormat::Pcx
        );
    }
}

#[test]
fn pcx_decodes_indexed16_planes_rgba_origins_raw_and_ignored_fields() {
    let palette = indexed16_palette();
    let expected = |index: u8| {
        [
            10u8.wrapping_add(index.wrapping_mul(30)),
            20u8.wrapping_add(index.wrapping_mul(15)),
            30u8.wrapping_add(index.wrapping_mul(12)),
            255,
        ]
    };

    // 4-bit 1 plane indexed16, raw encoding 0, odd bytes_per_line (3) with
    // padding nibble ignored.
    let mut bytes = header_bounds(3, 0, 4, 1, 0, 0, 4, 0, 3, &palette);
    bytes.extend_from_slice(&[0x01, 0x23, 0xF0]);
    let frame = decode_pcx(&bytes).expect("decode 4-bit raw PCX");
    for (x, index) in [0u8, 1, 2, 3, 15].into_iter().enumerate() {
        assert_pixel(&frame, x as u32, 0, expected(index));
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(4));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // 1-bit 4 planes (EGA-style bitplanes) with padding bits ignored; plane 0
    // supplies the least significant index bit.
    let mut bytes = header_bounds(5, 1, 1, 4, 0, 0, 4, 0, 1, &palette);
    for plane in [0x58u8, 0x38, 0x08, 0x08] {
        bytes.extend_from_slice(&rle_encode(&[plane]));
    }
    let frame = decode_pcx(&bytes).expect("decode 1-bit 4-plane PCX");
    for (x, index) in [0u8, 1, 4, 3, 15].into_iter().enumerate() {
        assert_pixel(&frame, x as u32, 0, expected(index));
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));

    // 2-bit 2 planes combined into a 4-bit index.
    let mut bytes = header_bounds(5, 0, 2, 2, 0, 0, 1, 0, 1, &palette);
    bytes.extend_from_slice(&[0x40, 0x10]);
    let frame = decode_pcx(&bytes).expect("decode 2-bit 2-plane PCX");
    assert_pixel(&frame, 0, 0, expected(1));
    assert_pixel(&frame, 1, 0, expected(4));

    // 1-bit 1 plane with redundant padding bits set in the last byte.
    let mut bytes = header_bounds(2, 0, 1, 1, 0, 0, 4, 0, 1, &palette);
    bytes.push(0xAF); // pixels 1,0,1,0,1 with low padding bits set
    let frame = decode_pcx(&bytes).unwrap();
    for (x, index) in [1u8, 0, 1, 0, 1].into_iter().enumerate() {
        assert_pixel(&frame, x as u32, 0, expected(index));
    }

    // 8-bit 4-plane straight RGBA with RLE escapes.
    let mut bytes = header_bounds(5, 1, 8, 4, 0, 0, 1, 0, 2, &[0u8; 48]);
    bytes.extend_from_slice(&rle_encode(&[0xC0, 0xFF]));
    bytes.extend_from_slice(&rle_encode(&[0x10, 0x20]));
    bytes.extend_from_slice(&rle_encode(&[0x30, 0x40]));
    bytes.extend_from_slice(&rle_encode(&[0x00, 0x80]));
    let frame = decode_pcx(&bytes).expect("decode 8-bit 4-plane PCX");
    assert_pixel(&frame, 0, 0, [0xC0, 0x10, 0x30, 0x00]);
    assert_pixel(&frame, 1, 0, [0xFF, 0x20, 0x40, 0x80]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_compression.as_deref(), Some("rle"));

    // Nonzero xmin/ymin bounds, raw 3-plane RGB, and ignored hres/vres/
    // palette_info/screen/reserved header fields.
    let mut bytes = header_bounds(5, 0, 8, 3, 10, 20, 11, 21, 2, &[0xABu8; 48]);
    bytes[12..16].copy_from_slice(&[0x34, 0x12, 0x78, 0x56]);
    bytes[64] = 0xEE;
    bytes[68..128].fill(0xDD);
    // Row 0: R 1,2; G 3,4; B 5,6. Row 1: R 7,8; G 9,10; B 11,12.
    bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    let frame = decode_pcx(&bytes).expect("decode raw RGB with nonzero origin");
    assert_eq!((frame.width(), frame.height()), (2, 2));
    assert_pixel(&frame, 0, 0, [1, 3, 5, 255]);
    assert_pixel(&frame, 1, 0, [2, 4, 6, 255]);
    assert_pixel(&frame, 0, 1, [7, 9, 11, 255]);
    assert_pixel(&frame, 1, 1, [8, 10, 12, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.width, Some(2));
    assert_eq!(info.height, Some(2));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // All documented versions decode the same RLE RGB stream.
    let tiny = valid_tiny_rgb_pcx();
    let expected_tiny = decode_pcx(&tiny).unwrap();
    assert_pixel(&expected_tiny, 0, 0, [5, 6, 7, 255]);
    for version in [0u8, 2, 3, 4, 5] {
        let mut variant = tiny.clone();
        variant[1] = version;
        assert_eq!(decode_pcx(&variant).unwrap(), expected_tiny);
    }
}

#[test]
fn pcx_rejects_malformed_truncated_trailing_unsupported_and_limits() {
    let valid = valid_tiny_rgb_pcx();
    assert_eq!(decode_pcx(&valid).unwrap().width(), 1);

    // Magic/header truncation and malformed fields are typed decode errors.
    assert!(matches!(decode_pcx(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_pcx(&valid[..127]), Err(CodecError::Decode(_))));
    let mut bad = valid.clone();
    bad[0] = 0x0B;
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    for version in [1u8, 6, 255] {
        let mut bad = valid.clone();
        bad[1] = version;
        assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
        assert!(matches!(probe_media(&bad), Err(CodecError::Decode(_))));
    }
    let mut bad = valid.clone();
    bad[2] = 2;
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    for bits_per_pixel in [0u8, 3, 5, 6, 7] {
        let mut bad = valid.clone();
        bad[3] = bits_per_pixel;
        assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    }
    for bits_per_pixel in [9u8, 16, 255] {
        let mut bad = valid.clone();
        bad[3] = bits_per_pixel;
        assert!(matches!(decode_pcx(&bad), Err(CodecError::Unsupported(_))));
    }
    let mut bad = valid.clone();
    bad[65] = 0;
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    let mut bad = valid.clone();
    bad[65] = 5;
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = valid.clone();
    bad[4..6].copy_from_slice(&2u16.to_le_bytes());
    bad[8..10].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    let mut bad = valid.clone();
    bad[6..8].copy_from_slice(&2u16.to_le_bytes());
    bad[10..12].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));

    // bytes_per_line must be positive and cover width * bpp bits.
    let mut bad = valid.clone();
    bad[66..68].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(decode_pcx(&bad), Err(CodecError::Decode(_))));
    let too_small = header_bounds(5, 0, 8, 3, 0, 0, 4, 0, 4, &[0u8; 48]);
    assert!(matches!(decode_pcx(&too_small), Err(CodecError::Decode(_))));

    // Unsupported valid-header layout variants.
    for (bpp, planes) in [(8u8, 2u8), (4, 2), (4, 3), (4, 4), (2, 3), (2, 4)] {
        let bytes = header_bounds(5, 0, bpp, planes, 0, 0, 0, 0, 1, &[0u8; 48]);
        assert!(
            matches!(decode_pcx(&bytes), Err(CodecError::Unsupported(_))),
            "expected unsupported for {bpp}-bit {planes}-plane layout"
        );
        assert!(matches!(
            probe_media(&bytes),
            Err(CodecError::Unsupported(_))
        ));
    }

    // Oversized dimensions/pixels/working data fail typed unsupported before
    // allocation or decoding, including via probe.
    let wide = header_only_pcx(8, 3, 16_384, 0, 16_385);
    assert!(matches!(decode_pcx(&wide), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&wide), Err(CodecError::Unsupported(_))));
    let tall = header_only_pcx(8, 3, 0, 16_384, 2);
    assert!(matches!(decode_pcx(&tall), Err(CodecError::Unsupported(_))));
    let too_many_pixels = header_only_pcx(8, 3, 16_383, 4_096, 16_384);
    assert!(matches!(
        decode_pcx(&too_many_pixels),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&too_many_pixels),
        Err(CodecError::Unsupported(_))
    ));
    let huge_working = header_only_pcx(8, 4, 0, 16_383, 65_535);
    assert!(matches!(
        decode_pcx(&huge_working),
        Err(CodecError::Unsupported(_))
    ));

    // Probe classification: truncated PCX header is decoded as PCX and fails
    // typed decode; unknown empty input is unsupported.
    assert!(matches!(
        probe_media(&[0x0A; 10]),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));

    // RLE truncation, zero count, run overrun across a plane row, and trailing
    // data are typed decode errors.
    assert!(matches!(
        decode_pcx(&valid[..valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let truncated_run = {
        let mut bytes = header_only_pcx(8, 3, 0, 0, 2);
        bytes.push(0xC2);
        bytes
    };
    assert!(matches!(
        decode_pcx(&truncated_run),
        Err(CodecError::Decode(_))
    ));
    let zero_count = {
        let mut bytes = header_only_pcx(8, 3, 0, 0, 2);
        bytes.extend_from_slice(&[0xC0, 0x05]);
        bytes
    };
    assert!(matches!(decode_pcx(&zero_count), Err(CodecError::Decode(_))));
    let run_overrun = {
        let mut bytes = header_only_pcx(8, 3, 0, 0, 2);
        bytes.extend_from_slice(&[0xC3, 0x05]);
        bytes
    };
    assert!(matches!(
        decode_pcx(&run_overrun),
        Err(CodecError::Decode(_))
    ));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(decode_pcx(&trailing), Err(CodecError::Decode(_))));
    // Raw encoding truncation and trailing data.
    let raw_header = header_bounds(5, 0, 8, 3, 0, 0, 0, 0, 2, &[0u8; 48]);
    assert!(matches!(
        decode_pcx(&raw_header),
        Err(CodecError::Decode(_))
    ));
    let mut raw_valid = raw_header.clone();
    raw_valid.extend_from_slice(&[5, 0, 6, 0, 7, 0]);
    assert_pixel(&decode_pcx(&raw_valid).unwrap(), 0, 0, [5, 6, 7, 255]);
    assert!(matches!(
        decode_pcx(&raw_valid[..raw_valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut raw_trailing = raw_valid.clone();
    raw_trailing.push(0);
    assert!(matches!(
        decode_pcx(&raw_trailing),
        Err(CodecError::Decode(_))
    ));

    // 8-bit 1-plane indexed requires an exact trailing 0x0C + 768-byte VGA
    // palette: missing/truncated/bad marker/extra trailing bytes are errors.
    let mut indexed_header = header_only_pcx(8, 1, 0, 0, 1);
    indexed_header.push(5);
    let mut truncated_palette = indexed_header.clone();
    truncated_palette.extend_from_slice(&[0x0C]);
    truncated_palette.extend_from_slice(&[0u8; 767]);
    assert!(matches!(
        decode_pcx(&truncated_palette),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_pcx(&indexed_header),
        Err(CodecError::Decode(_))
    ));
    let mut bad_marker = indexed_header.clone();
    bad_marker.push(0x0D);
    bad_marker.extend_from_slice(&[0u8; 768]);
    assert!(matches!(
        decode_pcx(&bad_marker),
        Err(CodecError::Decode(_))
    ));
    let mut trailing_palette = indexed_header.clone();
    trailing_palette.push(0x0C);
    trailing_palette.extend_from_slice(&[0u8; 768]);
    trailing_palette.push(0);
    assert!(matches!(
        decode_pcx(&trailing_palette),
        Err(CodecError::Decode(_))
    ));
    let mut valid_palette = indexed_header;
    let mut neutral = vec![0u8; 768];
    neutral[5 * 3] = 9;
    neutral[5 * 3 + 1] = 8;
    neutral[5 * 3 + 2] = 7;
    valid_palette.push(0x0C);
    valid_palette.extend_from_slice(&neutral);
    assert_pixel(&decode_pcx(&valid_palette).unwrap(), 0, 0, [9, 8, 7, 255]);
}
