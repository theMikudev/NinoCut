//! M35 codec coverage: SGI RGB (.sgi/.rgb/.bw/.rgba) still-image
//! decode/encode, probe metadata, deterministic roundtrips, planar layouts,
//! strict per-row RLE packets/tables/shared rows, malformed/unsupported
//! errors, and resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_SGI_DIMENSION, MAX_SGI_INPUT_BYTES,
    MAX_SGI_OUTPUT_BYTES, MAX_SGI_PIXELS, MAX_SGI_WORKING_BYTES, decode_sgi_rgb,
    encode_sgi_rgb, probe_media, probe_media_path, probe_path,
};

const HEADER_BYTES: usize = 512;
const MAGIC: [u8; 2] = [0x01, 0xDA];

fn header_with(
    storage: u8,
    bpc: u8,
    dimension: u16,
    width: u16,
    height: u16,
    zsize: u16,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES);
    bytes.extend_from_slice(&474u16.to_be_bytes());
    bytes.push(storage);
    bytes.push(bpc);
    bytes.extend_from_slice(&dimension.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&zsize.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&255u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&[0u8; 80]);
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 404]);
    assert_eq!(bytes.len(), HEADER_BYTES);
    bytes
}

fn raw_sgi(dimension: u16, zsize: u16, width: u16, height: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = header_with(0, 1, dimension, width, height, zsize);
    bytes.extend_from_slice(data);
    bytes
}

fn rle_sgi_layout(
    dimension: u16,
    width: u16,
    height: u16,
    zsize: u16,
    data: &[u8],
    entries: &[(usize, usize)],
) -> Vec<u8> {
    let row_count = usize::from(height) * usize::from(zsize);
    assert_eq!(entries.len(), row_count);
    let mut bytes = header_with(1, 1, dimension, width, height, zsize);
    let data_start = HEADER_BYTES + row_count * 8;
    for (relative, length) in entries {
        let start = (data_start + relative) as u32;
        bytes.extend_from_slice(&start.to_be_bytes());
    }
    for (_, length) in entries {
        bytes.extend_from_slice(&(*length as u32).to_be_bytes());
    }
    bytes.extend_from_slice(data);
    bytes
}

fn rle_sgi(
    dimension: u16,
    width: u16,
    height: u16,
    zsize: u16,
    rows: &[Vec<u8>],
) -> Vec<u8> {
    let mut data = Vec::new();
    let mut entries = Vec::new();
    for row in rows {
        entries.push((data.len(), row.len()));
        data.extend_from_slice(row);
    }
    rle_sgi_layout(dimension, width, height, zsize, &data, &entries)
}

fn literal_row(values: &[u8]) -> Vec<u8> {
    assert!((1..=127).contains(&values.len()));
    let mut row = vec![0x80 | values.len() as u8];
    row.extend_from_slice(values);
    row.push(0);
    row
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

fn rgba_pattern(width: u32, height: u32, vary_alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 53 % 256) as u8,
                (index * 29 % 256) as u8,
                (index * 97 % 256) as u8,
                if vary_alpha { (index * 7 % 256) as u8 } else { 255 },
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn opaque_copy(frame: &Frame) -> Frame {
    let mut rgba = frame.rgba().to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Frame::new(frame.width(), frame.height(), rgba).unwrap()
}

#[test]
fn sgi_encode_decode_roundtrip_determinism_probe_and_limits() {
    assert_eq!(MAX_SGI_DIMENSION, 16_384);
    assert_eq!(MAX_SGI_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_SGI_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_SGI_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_SGI_WORKING_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (3, 2), (7, 5), (16, 2), (17, 3)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_sgi_rgb(&source).expect("encode SGI RGB");
        let second = encode_sgi_rgb(&source).expect("encode SGI RGB again");
        assert_eq!(first, second, "SGI RGB encoding must be deterministic");
        assert_eq!(&first[0..2], &MAGIC);
        assert_eq!(first[2], 0, "storage is verbatim");
        assert_eq!(first[3], 1, "bpc is 1 (8-bit)");
        assert_eq!(u16::from_be_bytes(first[4..6].try_into().unwrap()), 3);
        assert_eq!(u16::from_be_bytes(first[6..8].try_into().unwrap()), width as u16);
        assert_eq!(u16::from_be_bytes(first[8..10].try_into().unwrap()), height as u16);
        assert_eq!(u16::from_be_bytes(first[10..12].try_into().unwrap()), 3);
        assert_eq!(u32::from_be_bytes(first[12..16].try_into().unwrap()), 0);
        assert_eq!(u32::from_be_bytes(first[16..20].try_into().unwrap()), 255);
        assert_eq!(&first[20..24], &[0; 4]);
        assert_eq!(&first[24..104], &[0; 80]);
        assert_eq!(u32::from_be_bytes(first[104..108].try_into().unwrap()), 0);
        assert_eq!(&first[108..512], &[0; 404]);
        let expected_data = width as usize * height as usize * 3;
        assert_eq!(first.len(), HEADER_BYTES + expected_data);
        // Planar channel order, bottom-to-top rows, no row padding.
        let rgba = source.rgba();
        for channel in 0..3usize {
            for stored_row in 0..height as usize {
                let y = height as usize - 1 - stored_row;
                for x in 0..width as usize {
                    let data_index =
                        HEADER_BYTES + (channel * height as usize + stored_row) * width as usize + x;
                    let pixel_index = (y * width as usize + x) * 4 + channel;
                    assert_eq!(
                        first[data_index], rgba[pixel_index],
                        "channel {channel} stored row {stored_row} x {x}"
                    );
                }
            }
        }
        assert_eq!(decode_sgi_rgb(&first).expect("decode SGI RGB"), expected);

        let info = probe_media(&first).expect("probe SGI RGB");
        assert_eq!(info.container, ContainerFormat::SgiRgb);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("sgi"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.video_bits_per_pixel, Some(24));
    }

    // Maximum side width encodes/decodes successfully.
    let max_width_frame = rgba_pattern(MAX_SGI_DIMENSION, 1, false);
    let encoded = encode_sgi_rgb(&max_width_frame).unwrap();
    assert_eq!(decode_sgi_rgb(&encoded).unwrap(), max_width_frame);

    // Oversized side is typed unsupported.
    let too_wide = rgba_pattern(MAX_SGI_DIMENSION + 1, 1, false);
    assert!(matches!(
        encode_sgi_rgb(&too_wide),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn sgi_raw_decodes_grayscale_alpha_rgb_rgba_dimensions_and_orientation() {
    // Dimension 2 single-channel grayscale, 3x2, exact no-padding rows stored
    // bottom row first: row 0 data is projection y=1, row 1 data is y=0.
    let data = [10, 20, 30, 40, 50, 60];
    let bytes = raw_sgi(2, 1, 3, 2, &data);
    assert_eq!(bytes.len(), HEADER_BYTES + data.len());
    let frame = decode_sgi_rgb(&bytes).expect("decode 2D grayscale");
    assert_pixel(&frame, 0, 0, [40, 40, 40, 255]);
    assert_pixel(&frame, 1, 0, [50, 50, 50, 255]);
    assert_pixel(&frame, 2, 0, [60, 60, 60, 255]);
    assert_pixel(&frame, 0, 1, [10, 10, 10, 255]);
    assert_pixel(&frame, 1, 1, [20, 20, 20, 255]);
    assert_pixel(&frame, 2, 1, [30, 30, 30, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));
    assert_eq!(info.video_bits_per_pixel, Some(8));

    // Dimension 1 is a single scanline of one channel per the spec.
    let bytes = raw_sgi(1, 1, 4, 1, &[1, 2, 3, 4]);
    let frame = decode_sgi_rgb(&bytes).expect("decode dimension 1 grayscale");
    assert_eq!(frame.width(), 4);
    assert_eq!(frame.height(), 1);
    assert_pixel(&frame, 0, 0, [1, 1, 1, 255]);
    assert_pixel(&frame, 3, 0, [4, 4, 4, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));

    // Dimension 3 with zsize 1 is a single-channel grayscale image too.
    let bytes = raw_sgi(3, 1, 1, 1, &[99]);
    let frame = decode_sgi_rgb(&bytes).expect("decode 3D zsize 1 grayscale");
    assert_pixel(&frame, 0, 0, [99, 99, 99, 255]);

    // Two channels (dimension 3, zsize 2): C0 gray, C1 straight alpha.
    let data = [10, 20, 30, 40, 50, 60, 70, 80];
    let bytes = raw_sgi(3, 2, 2, 2, &data);
    let frame = decode_sgi_rgb(&bytes).expect("decode grayscale+alpha");
    assert_pixel(&frame, 0, 0, [30, 30, 30, 70]);
    assert_pixel(&frame, 1, 0, [40, 40, 40, 80]);
    assert_pixel(&frame, 0, 1, [10, 10, 10, 50]);
    assert_pixel(&frame, 1, 1, [20, 20, 20, 60]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(2));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale_alpha"));
    assert_eq!(info.video_bits_per_pixel, Some(16));

    // Three channels: R/G/B planes, opaque alpha, bottom row first.
    let r = [1, 2, 3, 4];
    let g = [5, 6, 7, 8];
    let b = [9, 10, 11, 12];
    let mut data = Vec::new();
    data.extend_from_slice(&r);
    data.extend_from_slice(&g);
    data.extend_from_slice(&b);
    let bytes = raw_sgi(3, 3, 2, 2, &data);
    let frame = decode_sgi_rgb(&bytes).expect("decode RGB");
    assert_pixel(&frame, 0, 0, [3, 7, 11, 255]);
    assert_pixel(&frame, 1, 0, [4, 8, 12, 255]);
    assert_pixel(&frame, 0, 1, [1, 5, 9, 255]);
    assert_pixel(&frame, 1, 1, [2, 6, 10, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.video_bits_per_pixel, Some(24));

    // Four channels: R/G/B/A planes, odd width 3 with no padding, straight
    // alpha preserved exactly.
    let mut data = Vec::new();
    data.extend_from_slice(&[1, 2, 3]);
    data.extend_from_slice(&[4, 5, 6]);
    data.extend_from_slice(&[7, 8, 9]);
    data.extend_from_slice(&[10, 20, 30]);
    let bytes = raw_sgi(3, 4, 3, 1, &data);
    assert_eq!(bytes.len(), HEADER_BYTES + 12);
    let frame = decode_sgi_rgb(&bytes).expect("decode RGBA");
    assert_pixel(&frame, 0, 0, [1, 4, 7, 10]);
    assert_pixel(&frame, 1, 0, [2, 5, 8, 20]);
    assert_pixel(&frame, 2, 0, [3, 6, 9, 30]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    // pixmin/pixmax/dummy/imagename are ignored safely on valid data.
    let mut bytes = encode_sgi_rgb(&rgba_pattern(2, 1, false)).unwrap();
    bytes[12..16].copy_from_slice(&123u32.to_be_bytes());
    bytes[16..20].copy_from_slice(&7u32.to_be_bytes());
    bytes[20..24].copy_from_slice(b"JUNK");
    for byte in &mut bytes[24..104] {
        *byte = b'X';
    }
    assert_eq!(
        decode_sgi_rgb(&bytes).unwrap(),
        rgba_pattern(2, 1, false)
    );
}

#[test]
fn sgi_rle_decodes_channels_rows_shared_tables_and_packet_limits() {
    // Four-channel RGBA RLE, 5x2. Each compressed row mixes a literal packet of
    // 2 bytes and a run packet of 3 bytes:
    //   [0x82, a, b, 0x03, c, 0x00] -> [a, b, c, c, c].
    let width = 5u16;
    let height = 2u16;
    let channels = 4usize;
    let mut rows = Vec::new();
    let mut raw_rows = Vec::new();
    for channel in 0..channels {
        for stored_row in 0..height as usize {
            let a = (channel * 40 + stored_row * 10 + 1) as u8;
            let b = (channel * 40 + stored_row * 10 + 2) as u8;
            let c = (channel * 40 + stored_row * 10 + 3) as u8;
            rows.push(vec![0x82, a, b, 0x03, c, 0x00]);
            raw_rows.push([a, b, c, c, c]);
        }
    }
    let bytes = rle_sgi(3, width, height, channels as u16, &rows);
    let frame = decode_sgi_rgb(&bytes).expect("decode 4-channel RLE");
    for x in 0..width as usize {
        for stored_row in 0..height as usize {
            let y = height as usize - 1 - stored_row;
            let expected = [
                raw_rows[0 * height as usize + stored_row][x],
                raw_rows[1 * height as usize + stored_row][x],
                raw_rows[2 * height as usize + stored_row][x],
                raw_rows[3 * height as usize + stored_row][x],
            ];
            assert_pixel(&frame, x as u32, y as u32, expected);
        }
    }
    let info = probe_media(&bytes).expect("probe RLE");
    assert_eq!(info.image_compression.as_deref(), Some("rle"));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    // One-channel dimension 2 RLE with a literal+run row, and a literal row.
    let rows = vec![
        vec![0x81, 0xAA, 0x03, 0xBB, 0x00], // stored bottom -> [AA, BB, BB, BB]
        vec![0x84, 1, 2, 3, 4, 0x00],      // stored top -> [1, 2, 3, 4]
    ];
    let bytes = rle_sgi(2, 4, 2, 1, &rows);
    let frame = decode_sgi_rgb(&bytes).expect("decode grayscale RLE");
    assert_pixel(&frame, 0, 0, [1, 1, 1, 255]);
    assert_pixel(&frame, 1, 0, [2, 2, 2, 255]);
    assert_pixel(&frame, 2, 0, [3, 3, 3, 255]);
    assert_pixel(&frame, 3, 0, [4, 4, 4, 255]);
    assert_pixel(&frame, 0, 1, [0xAA, 0xAA, 0xAA, 255]);
    assert_pixel(&frame, 1, 1, [0xBB, 0xBB, 0xBB, 255]);
    assert_pixel(&frame, 3, 1, [0xBB, 0xBB, 0xBB, 255]);

    // Two-channel grayscale+alpha RLE.
    let rows = vec![
        vec![0x82, 100, 200, 0x00], // gray plane
        vec![0x02, 77, 0x00],       // alpha plane (run count 2)
    ];
    let bytes = rle_sgi(3, 2, 1, 2, &rows);
    let frame = decode_sgi_rgb(&bytes).expect("decode grayscale+alpha RLE");
    assert_pixel(&frame, 0, 0, [100, 100, 100, 77]);
    assert_pixel(&frame, 1, 0, [200, 200, 200, 77]);

    // Maximum packet counts (127 literal bytes and 127-byte run).
    let literal_values: Vec<u8> = (0..127).collect();
    let literal = literal_row(&literal_values);
    let run = vec![0x7F, 0xAB, 0x00];
    let bytes = rle_sgi(2, 127, 2, 1, &[literal.clone(), run.clone()]);
    let frame = decode_sgi_rgb(&bytes).expect("decode max-count RLE packets");
    for x in 0..127usize {
        assert_pixel(&frame, x as u32, 0, [0xAB, 0xAB, 0xAB, 255]);
        assert_pixel(
            &frame,
            x as u32,
            1,
            [
                literal_values[x],
                literal_values[x],
                literal_values[x],
                255,
            ],
        );
    }

    // Shared, non-monotonic row ranges are valid per spec. Data stores blob B
    // first, then blob A; bottom rows point to A (offset 4, length 3) and top
    // rows point to B (offset 0, length 4). All three channels share rows.
    let blob_b = vec![0x82, 0x22, 0x33, 0x00]; // [0x22, 0x33]
    let blob_a = vec![0x02, 0x11, 0x00]; // [0x11, 0x11]
    let mut data = Vec::new();
    data.extend_from_slice(&blob_b);
    data.extend_from_slice(&blob_a);
    let entries = vec![
        (4usize, blob_a.len()), // channel 0 stored row 0 (bottom)
        (0usize, blob_b.len()), // channel 0 stored row 1 (top)
        (4usize, blob_a.len()), // channel 1 bottom shares A
        (0usize, blob_b.len()), // channel 1 top shares B
        (4usize, blob_a.len()), // channel 2 bottom shares A
        (0usize, blob_b.len()), // channel 2 top shares B
    ];
    let bytes = rle_sgi_layout(3, 2, 2, 3, &data, &entries);
    let frame = decode_sgi_rgb(&bytes).expect("decode shared/reordered RLE rows");
    assert_pixel(&frame, 0, 0, [0x22, 0x22, 0x22, 255]);
    assert_pixel(&frame, 1, 0, [0x33, 0x33, 0x33, 255]);
    assert_pixel(&frame, 0, 1, [0x11, 0x11, 0x11, 255]);
    assert_pixel(&frame, 1, 1, [0x11, 0x11, 0x11, 255]);
    let info = probe_media(&bytes).expect("probe shared RLE rows");
    assert_eq!(info.image_compression.as_deref(), Some("rle"));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
}

#[test]
fn sgi_rejects_malformed_unsupported_and_rle_errors_and_probes_paths() {
    let valid = encode_sgi_rgb(&rgba_pattern(2, 2, false)).unwrap();
    assert_eq!(decode_sgi_rgb(&valid).unwrap().width(), 2);

    // Header truncation, magic, dimensions, storage.
    assert!(matches!(decode_sgi_rgb(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_sgi_rgb(&valid[..HEADER_BYTES - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut bad = valid.clone();
    bad[1] = 0xDB;
    assert!(matches!(decode_sgi_rgb(&bad), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_sgi_rgb(b"not an SGI RGB image at all"),
        Err(CodecError::Decode(_))
    ));
    let zero_width = raw_sgi(3, 3, 0, 1, &[]);
    assert!(matches!(decode_sgi_rgb(&zero_width), Err(CodecError::Decode(_))));
    let zero_height = raw_sgi(3, 3, 1, 0, &[]);
    assert!(matches!(decode_sgi_rgb(&zero_height), Err(CodecError::Decode(_))));
    let zero_zsize = header_with(0, 1, 3, 1, 1, 0);
    assert!(matches!(decode_sgi_rgb(&zero_zsize), Err(CodecError::Decode(_))));
    let storage_two = header_with(2, 1, 3, 1, 1, 3);
    assert!(matches!(decode_sgi_rgb(&storage_two), Err(CodecError::Decode(_))));

    // bpc: 2 is valid SGI but unsupported 16-bit; others are malformed.
    let bpc_two = header_with(0, 2, 3, 1, 1, 3);
    assert!(matches!(decode_sgi_rgb(&bpc_two), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&bpc_two), Err(CodecError::Unsupported(_))));
    for bpc in [0u8, 3, 255] {
        let bytes = header_with(0, bpc, 3, 1, 1, 3);
        assert!(
            matches!(decode_sgi_rgb(&bytes), Err(CodecError::Decode(_))),
            "expected decode error for bpc {bpc}"
        );
    }

    // Dimension/zsize validation.
    for dimension in [0u16, 4, 0xFFFF] {
        let bytes = header_with(0, 1, dimension, 1, 1, 1);
        assert!(
            matches!(decode_sgi_rgb(&bytes), Err(CodecError::Decode(_))),
            "expected decode error for dimension {dimension}"
        );
    }
    let dim1_tall = raw_sgi(1, 1, 2, 2, &[1, 2, 3, 4]);
    assert!(matches!(decode_sgi_rgb(&dim1_tall), Err(CodecError::Decode(_))));
    let dim1_rgb = header_with(0, 1, 1, 2, 1, 3);
    assert!(matches!(decode_sgi_rgb(&dim1_rgb), Err(CodecError::Decode(_))));
    let dim2_two = header_with(0, 1, 2, 2, 2, 2);
    assert!(matches!(decode_sgi_rgb(&dim2_two), Err(CodecError::Decode(_))));
    let dim2_rgb = header_with(0, 1, 2, 2, 2, 3);
    assert!(matches!(decode_sgi_rgb(&dim2_rgb), Err(CodecError::Decode(_))));
    let zsize_five = header_with(0, 1, 3, 1, 1, 5);
    assert!(matches!(decode_sgi_rgb(&zsize_five), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&zsize_five), Err(CodecError::Unsupported(_))));

    // Colormap IDs: 1/2/3 valid SGI modes but unsupported; >3 malformed.
    for colormap in [1u32, 2, 3] {
        let mut bytes = raw_sgi(3, 3, 1, 1, &[1, 2, 3]);
        bytes[104..108].copy_from_slice(&colormap.to_be_bytes());
        assert!(
            matches!(decode_sgi_rgb(&bytes), Err(CodecError::Unsupported(_))),
            "expected unsupported colormap {colormap}"
        );
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }
    let mut bad_colormap = raw_sgi(3, 3, 1, 1, &[1, 2, 3]);
    bad_colormap[104..108].copy_from_slice(&4u32.to_be_bytes());
    assert!(matches!(decode_sgi_rgb(&bad_colormap), Err(CodecError::Decode(_))));

    // Verbatim truncation/trailing and resource limits.
    assert!(matches!(
        decode_sgi_rgb(&valid[..valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(decode_sgi_rgb(&trailing), Err(CodecError::Decode(_))));
    let wide = header_with(0, 1, 3, (MAX_SGI_DIMENSION + 1) as u16, 1, 3);
    assert!(matches!(decode_sgi_rgb(&wide), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&wide), Err(CodecError::Unsupported(_))));
    let tall = header_with(0, 1, 2, 1, (MAX_SGI_DIMENSION + 1) as u16, 1);
    assert!(matches!(decode_sgi_rgb(&tall), Err(CodecError::Unsupported(_))));
    let too_many_pixels = header_with(0, 1, 2, 16_384, 4_097, 1);
    assert!(matches!(
        decode_sgi_rgb(&too_many_pixels),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(
        probe_media(&too_many_pixels),
        Err(CodecError::Unsupported(_))
    ));
    assert_eq!(MAX_SGI_INPUT_BYTES, 256 * 1024 * 1024);

    // RLE table validation.
    let row_ok = vec![0x04, 0xAA, 0x00];
    let valid_rle = rle_sgi(2, 4, 2, 1, &[row_ok.clone(), row_ok.clone()]);
    assert_eq!(decode_sgi_rgb(&valid_rle).unwrap().height(), 2);
    let rle_data_start = HEADER_BYTES + 2 * 8; // two rows, two tables
    let header_only = header_with(1, 1, 2, 4, 2, 1);
    assert!(matches!(decode_sgi_rgb(&header_only), Err(CodecError::Decode(_))));
    let mut zero_length = valid_rle.clone();
    zero_length[rle_data_start - 4..rle_data_start].copy_from_slice(&0u32.to_be_bytes());
    assert!(matches!(decode_sgi_rgb(&zero_length), Err(CodecError::Decode(_))));
    let mut offset_in_header = valid_rle.clone();
    offset_in_header[HEADER_BYTES..HEADER_BYTES + 4].copy_from_slice(&511u32.to_be_bytes());
    assert!(matches!(decode_sgi_rgb(&offset_in_header), Err(CodecError::Decode(_))));
    let mut overflow_range = valid_rle.clone();
    overflow_range[HEADER_BYTES + 4..HEADER_BYTES + 8]
        .copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(matches!(decode_sgi_rgb(&overflow_range), Err(CodecError::Decode(_))));
    let mut beyond_file = valid_rle.clone();
    beyond_file[rle_data_start - 4..rle_data_start].copy_from_slice(&99u32.to_be_bytes());
    assert!(matches!(decode_sgi_rgb(&beyond_file), Err(CodecError::Decode(_))));
    let mut trailing_rle = valid_rle.clone();
    trailing_rle.push(0);
    assert!(matches!(decode_sgi_rgb(&trailing_rle), Err(CodecError::Decode(_))));

    // RLE packet validation per row, plus probe_media packet validation.
    let malformed_rows: &[(&str, Vec<u8>)] = &[
        ("missing terminator", vec![0x02, 0xAA]),
        ("run missing value", vec![0x02]),
        ("literal truncated", vec![0x82, 0x01]),
        ("early terminator", vec![0x02, 0xAA, 0x00]),
        ("run overrun", vec![0x05, 0xAA, 0x00]),
        ("literal overrun", vec![0x85, 1, 2, 3, 4, 5, 0x00]),
        ("zero-count literal 0x80", vec![0x80, 0x00]),
        ("trailing after terminator", vec![0x04, 0xAA, 0x00, 0xFF]),
    ];
    for (label, row) in malformed_rows {
        let bytes = rle_sgi(2, 4, 1, 1, &[row.clone()]);
        assert!(
            matches!(decode_sgi_rgb(&bytes), Err(CodecError::Decode(_))),
            "expected decode error for malformed RLE row: {label}"
        );
        assert!(
            matches!(probe_media(&bytes), Err(CodecError::Decode(_))),
            "expected probe decode error for malformed RLE row: {label}"
        );
    }
    let width_two_overrun = rle_sgi(2, 2, 1, 1, &[vec![0x83, 1, 2, 3, 0x00]]);
    assert!(matches!(
        decode_sgi_rgb(&width_two_overrun),
        Err(CodecError::Decode(_))
    ));

    // Probe classification and path probes.
    let mut short_magic = MAGIC.to_vec();
    short_magic.extend_from_slice(&[0u8; 4]);
    assert!(matches!(probe_media(&short_magic), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));
    assert_eq!(
        probe_media(&valid).unwrap().container,
        ContainerFormat::SgiRgb
    );
    assert!(matches!(probe_media(&valid[..17]), Err(CodecError::Decode(_))));

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ninocut-sgi-{}-{unique}.sgi",
        std::process::id()
    ));
    std::fs::write(&path, &valid).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::SgiRgb);
    assert_eq!(
        probe_media_path(&path).unwrap().container,
        ContainerFormat::SgiRgb
    );
    std::fs::remove_file(&path).unwrap();
}
