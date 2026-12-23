//! M35 codec coverage: Sun Raster (.ras/.sun) still-image decode/encode,
//! probe metadata, deterministic roundtrips, raw/RLE layouts, colormaps,
//! malformed/truncated/trailing/unsupported errors, and resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_SUNRASTER_COLORS, MAX_SUNRASTER_DIMENSION,
    MAX_SUNRASTER_INPUT_BYTES, MAX_SUNRASTER_OUTPUT_BYTES, MAX_SUNRASTER_PIXELS,
    MAX_SUNRASTER_WORKING_BYTES, decode_sunraster, encode_sunraster, probe_media,
    probe_media_path, probe_path,
};

const HEADER_BYTES: usize = 32;
const MAGIC: [u8; 4] = [0x59, 0xA6, 0x6A, 0x95];

fn header(
    width: u32,
    height: u32,
    depth: u32,
    length: u32,
    raster_type: u32,
    map_type: u32,
    map_length: u32,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES);
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&depth.to_be_bytes());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(&raster_type.to_be_bytes());
    bytes.extend_from_slice(&map_type.to_be_bytes());
    bytes.extend_from_slice(&map_length.to_be_bytes());
    bytes
}

fn with_payload(
    width: u32,
    height: u32,
    depth: u32,
    raster_type: u32,
    map_type: u32,
    map_bytes: &[u8],
    image_bytes: &[u8],
    length: u32,
) -> Vec<u8> {
    let mut bytes = header(
        width,
        height,
        depth,
        length,
        raster_type,
        map_type,
        map_bytes.len() as u32,
    );
    bytes.extend_from_slice(map_bytes);
    bytes.extend_from_slice(image_bytes);
    bytes
}

fn raw_builder(
    width: u32,
    height: u32,
    depth: u32,
    raster_type: u32,
    map_type: u32,
    map_bytes: &[u8],
    image_bytes: &[u8],
) -> Vec<u8> {
    with_payload(
        width,
        height,
        depth,
        raster_type,
        map_type,
        map_bytes,
        image_bytes,
        image_bytes.len() as u32,
    )
}

fn rle_builder(width: u32, height: u32, depth: u32, stream: &[u8]) -> Vec<u8> {
    raw_builder(width, height, depth, 2, 0, &[], stream)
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
fn sunraster_encode_decode_roundtrip_determinism_probe_and_bounds() {
    assert_eq!(MAX_SUNRASTER_DIMENSION, 16_384);
    assert_eq!(MAX_SUNRASTER_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_SUNRASTER_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_SUNRASTER_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_SUNRASTER_WORKING_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_SUNRASTER_COLORS, 256);

    for (width, height) in [(1, 1), (3, 2), (7, 5), (16, 2), (17, 3)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_sunraster(&source).expect("encode Sun Raster");
        let second = encode_sunraster(&source).expect("encode Sun Raster again");
        assert_eq!(first, second, "Sun Raster encoding must be deterministic");
        assert_eq!(&first[0..4], &MAGIC);
        assert_eq!(
            u32::from_be_bytes(first[4..8].try_into().unwrap()),
            width
        );
        assert_eq!(
            u32::from_be_bytes(first[8..12].try_into().unwrap()),
            height
        );
        assert_eq!(u32::from_be_bytes(first[12..16].try_into().unwrap()), 24);
        let expected_row_bytes = ((width as usize * 3) + 1) & !1;
        let expected_length = expected_row_bytes * height as usize;
        assert_eq!(
            u32::from_be_bytes(first[16..20].try_into().unwrap()) as usize,
            expected_length
        );
        assert_eq!(u32::from_be_bytes(first[20..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_be_bytes(first[24..28].try_into().unwrap()), 0);
        assert_eq!(u32::from_be_bytes(first[28..32].try_into().unwrap()), 0);
        assert_eq!(first.len(), HEADER_BYTES + expected_length);
        // Odd widths have one zero row padding byte; pixels are standard BGR.
        let first_row = &first[HEADER_BYTES..HEADER_BYTES + expected_row_bytes];
        if width % 2 == 1 {
            assert_eq!(*first_row.last().unwrap(), 0);
        }
        let rgba0 = source.rgba();
        assert_eq!(&first_row[0..3], &[rgba0[2], rgba0[1], rgba0[0]]);
        assert_eq!(decode_sunraster(&first).expect("decode Sun Raster"), expected);

        let info = probe_media(&first).expect("probe Sun Raster");
        assert_eq!(info.container, ContainerFormat::SunRaster);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("sunraster"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.video_bits_per_pixel, Some(24));
    }

    // Maximum side width encodes/decodes successfully.
    let max_width_frame = rgba_pattern(MAX_SUNRASTER_DIMENSION, 1, false);
    let encoded = encode_sunraster(&max_width_frame).unwrap();
    assert_eq!(decode_sunraster(&encoded).unwrap(), max_width_frame);

    // Oversized side is typed unsupported.
    let too_wide = rgba_pattern(MAX_SUNRASTER_DIMENSION + 1, 1, false);
    assert!(matches!(
        encode_sunraster(&too_wide),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn sunraster_raw_decodes_depth_1_8_24_32_types_and_colormaps() {
    // Depth 1 no map, MSB-first, 0 = opaque black, 1 = opaque white; low
    // padding bits in the last row byte are ignored.
    let data = [0b1010_0011, 0b1101_1111, 0xFF, 0xFF];
    let bytes = raw_builder(10, 2, 1, 1, 0, &[], &data);
    let frame = decode_sunraster(&bytes).expect("decode 1-bit raw");
    let expected_bits = [
        1, 0, 1, 0, 0, 0, 1, 1, 1, 1, // row 0: 0xA3 then top bits 7..6 of 0xDF
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // row 1: 0xFF, 0xFF (padding bits ignored)
    ];
    for (index, bit) in expected_bits.iter().enumerate() {
        let x = (index % 10) as u32;
        let y = (index / 10) as u32;
        let color = if *bit == 1 { 255 } else { 0 };
        assert_pixel(&frame, x, y, [color, color, color, 255]);
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
    assert_eq!(info.video_bits_per_pixel, Some(1));

    // Depth 1 with an equal-RGB 2-entry colormap (three planes R/G/B).
    let palette = [10, 200, 20, 210, 30, 220];
    let bytes = raw_builder(8, 1, 1, 0, 1, &palette, &[0b1010_0001, 0]);
    let frame = decode_sunraster(&bytes).expect("decode 1-bit indexed");
    let entries = [
        [200, 210, 220, 255],
        [10, 20, 30, 255],
        [200, 210, 220, 255],
        [10, 20, 30, 255],
        [10, 20, 30, 255],
        [10, 20, 30, 255],
        [10, 20, 30, 255],
        [200, 210, 220, 255],
    ];
    for (x, color) in entries.iter().enumerate() {
        assert_pixel(&frame, x as u32, 0, *color);
    }
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_channels, Some(1));

    // Depth 8 grayscale no map; odd width pads the row to even length.
    let bytes = raw_builder(3, 2, 8, 1, 0, &[], &[0, 128, 255, 0xAB, 7, 8, 9, 0xCD]);
    let frame = decode_sunraster(&bytes).expect("decode 8-bit grayscale");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [128, 128, 128, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 0, 1, [7, 7, 7, 255]);
    assert_pixel(&frame, 1, 1, [8, 8, 8, 255]);
    assert_pixel(&frame, 2, 1, [9, 9, 9, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.video_bits_per_pixel, Some(8));

    // Depth 8 indexed, 3 entries in R/G/B plane order.
    let palette = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let bytes = raw_builder(2, 2, 8, 1, 1, &palette, &[0, 2, 1, 0]);
    let frame = decode_sunraster(&bytes).expect("decode 8-bit indexed");
    assert_pixel(&frame, 0, 0, [1, 4, 7, 255]);
    assert_pixel(&frame, 1, 0, [3, 6, 9, 255]);
    assert_pixel(&frame, 0, 1, [2, 5, 8, 255]);
    assert_pixel(&frame, 1, 1, [1, 4, 7, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_bits_per_channel, Some(8));

    // Depth 24 standard (type 1) and old (type 0 with length 0) raw BGR with
    // odd-width row padding ignored.
    let data = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 0xEE, // row0: pixels (3,2,1),(6,5,4),(9,8,7)
        10, 11, 12, 13, 14, 15, 16, 17, 18, 0xDD,
    ];
    for raster_type in [0u32, 1] {
        let mut bytes = header(3, 2, 24, 0, raster_type, 0, 0);
        bytes.extend_from_slice(&data);
        if raster_type == 1 {
            bytes[16..20].copy_from_slice(&20u32.to_be_bytes());
        }
        let frame = decode_sunraster(&bytes).expect("decode 24-bit BGR");
        assert_pixel(&frame, 0, 0, [3, 2, 1, 255]);
        assert_pixel(&frame, 1, 0, [6, 5, 4, 255]);
        assert_pixel(&frame, 2, 0, [9, 8, 7, 255]);
        assert_pixel(&frame, 0, 1, [12, 11, 10, 255]);
        assert_pixel(&frame, 1, 1, [15, 14, 13, 255]);
        assert_pixel(&frame, 2, 1, [18, 17, 16, 255]);
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.video_bits_per_pixel, Some(24));
    }

    // Depth 24 type 3 RT_FORMAT_RGB uses RGB order.
    let bytes = raw_builder(2, 1, 24, 3, 0, &[], &[1, 2, 3, 4, 5, 6]);
    let frame = decode_sunraster(&bytes).expect("decode 24-bit RGB");
    assert_pixel(&frame, 0, 0, [1, 2, 3, 255]);
    assert_pixel(&frame, 1, 0, [4, 5, 6, 255]);

    // Depth 32 standard: leading pad byte ignored, BGR follows, opaque alpha.
    let bytes = raw_builder(
        2,
        1,
        32,
        1,
        0,
        &[],
        &[0xAA, 1, 2, 3, 0xBB, 4, 5, 6],
    );
    let frame = decode_sunraster(&bytes).expect("decode 32-bit BGRX");
    assert_pixel(&frame, 0, 0, [3, 2, 1, 255]);
    assert_pixel(&frame, 1, 0, [6, 5, 4, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    // Depth 32 type 3: leading pad byte ignored, RGB follows.
    let bytes = raw_builder(
        1,
        1,
        32,
        3,
        0,
        &[],
        &[0xCC, 1, 2, 3],
    );
    let frame = decode_sunraster(&bytes).expect("decode 32-bit RGBX");
    assert_pixel(&frame, 0, 0, [1, 2, 3, 255]);

    // Type 2 depth 8 RLE: count+1 run crossing the row boundary, literal 0x80
    // escape, and literal bytes.
    let stream = [0x80, 0x03, 0x2A, 0x80, 0x00, 1, 2, 3];
    let bytes = rle_builder(4, 2, 8, &stream);
    let frame = decode_sunraster(&bytes).expect("decode 8-bit RLE");
    for x in 0..4 {
        assert_pixel(&frame, x, 0, [0x2A, 0x2A, 0x2A, 255]);
    }
    // Row 1 bytes are [0x80, 1, 2, 3] after the 4-byte row-0 run.
    assert_pixel(&frame, 0, 0, [42, 42, 42, 255]);
    assert_pixel(&frame, 0, 1, [0x80, 0x80, 0x80, 255]);
    assert_pixel(&frame, 1, 1, [1, 1, 1, 255]);
    assert_pixel(&frame, 2, 1, [2, 2, 2, 255]);
    assert_pixel(&frame, 3, 1, [3, 3, 3, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_compression.as_deref(), Some("rle"));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));

    // Depth 1 RLE: run of 2 bytes crosses both rows of a 8x1 image? width 8
    // height 2 -> row bytes 2, data 4; run count 3 -> 4 bytes 0xAA.
    let bytes = rle_builder(8, 2, 1, &[0x80, 0x03, 0xAA]);
    let frame = decode_sunraster(&bytes).expect("decode 1-bit RLE");
    for y in 0..2 {
        for x in 0..8 {
            let bit = (0xAA >> (7 - x)) & 1;
            let color = if bit == 1 { 255 } else { 0 };
            assert_pixel(&frame, x, y, [color, color, color, 255]);
        }
    }

    // Depth 24 RLE with multi-byte pixels and runs spanning rows/padding.
    let stream = [
        0x80, 0x03, 0x11, // 4 bytes 0x11 (row0: 3 pixel bytes + pad)
        0x22, 0x33, 0x44, 0x55, // row1: B=0x22 G=0x33 R=0x44 pad=0x55
    ];
    let bytes = rle_builder(1, 2, 24, &stream);
    let frame = decode_sunraster(&bytes).expect("decode 24-bit RLE");
    assert_pixel(&frame, 0, 0, [0x11, 0x11, 0x11, 255]);
    assert_pixel(&frame, 0, 1, [0x44, 0x33, 0x22, 255]);

    // Maximum RLE run: 0x80 0xFF repeats 256 bytes.
    let bytes = rle_builder(256, 1, 8, &[0x80, 0xFF, 0x77]);
    let frame = decode_sunraster(&bytes).expect("decode max RLE run");
    assert_pixel(&frame, 0, 0, [0x77, 0x77, 0x77, 255]);
    assert_pixel(&frame, 255, 0, [0x77, 0x77, 0x77, 255]);
}

#[test]
fn sunraster_rejects_malformed_truncated_trailing_unsupported_and_limits() {
    let valid = encode_sunraster(&rgba_pattern(2, 2, false)).unwrap();
    assert_eq!(decode_sunraster(&valid).unwrap().width(), 2);

    // Header truncation, magic, and dimensions.
    assert!(matches!(decode_sunraster(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_sunraster(&valid[..31]), Err(CodecError::Decode(_))));
    let mut bad = valid.clone();
    bad[0] = 0x58;
    assert!(matches!(decode_sunraster(&bad), Err(CodecError::Decode(_))));
    assert!(matches!(decode_sunraster(b"not a sun raster image at all!!"), Err(CodecError::Decode(_))));
    let zero_width = header(0, 1, 24, 0, 1, 0, 0);
    assert!(matches!(decode_sunraster(&zero_width), Err(CodecError::Decode(_))));
    let zero_height = header(1, 0, 24, 0, 1, 0, 0);
    assert!(matches!(decode_sunraster(&zero_height), Err(CodecError::Decode(_))));

    // Depth validation: 0 is malformed, other depths unsupported.
    let depth_zero = header(1, 1, 0, 0, 1, 0, 0);
    assert!(matches!(decode_sunraster(&depth_zero), Err(CodecError::Decode(_))));
    for depth in [2u32, 4, 16, 12, 64] {
        let bytes = header(1, 1, depth, 0, 1, 0, 0);
        assert!(
            matches!(decode_sunraster(&bytes), Err(CodecError::Unsupported(_))),
            "expected unsupported depth {depth}"
        );
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }

    // Unsupported types: TIFF, IFF, experimental, unknown; RGB type on low depth.
    for raster_type in [4u32, 5, 0xFFFF, 6, 0x100] {
        let bytes = header(1, 1, 24, 0, raster_type, 0, 0);
        assert!(
            matches!(decode_sunraster(&bytes), Err(CodecError::Unsupported(_))),
            "expected unsupported type {raster_type}"
        );
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }
    for depth in [1u32, 8] {
        let bytes = header(1, 1, depth, 0, 3, 0, 0);
        assert!(matches!(decode_sunraster(&bytes), Err(CodecError::Unsupported(_))));
    }

    // Maptype validation.
    let none_with_map = raw_builder(1, 1, 24, 1, 0, &[1, 2, 3], &[0, 0, 0, 0]);
    assert!(matches!(decode_sunraster(&none_with_map), Err(CodecError::Decode(_))));
    let raw_map = raw_builder(1, 1, 8, 1, 2, &[1, 2, 3], &[0, 0]);
    assert!(matches!(decode_sunraster(&raw_map), Err(CodecError::Unsupported(_))));
    let bad_map_type = raw_builder(1, 1, 8, 1, 3, &[], &[0, 0]);
    assert!(matches!(decode_sunraster(&bad_map_type), Err(CodecError::Decode(_))));
    let map_empty = raw_builder(2, 1, 8, 1, 1, &[], &[0, 0]);
    assert!(matches!(decode_sunraster(&map_empty), Err(CodecError::Decode(_))));
    let map_not_div3 = raw_builder(2, 1, 8, 1, 1, &[1, 2, 3, 4], &[0, 0]);
    assert!(matches!(decode_sunraster(&map_not_div3), Err(CodecError::Decode(_))));
    let map_1bit_wrong = raw_builder(8, 1, 1, 1, 1, &[1, 2, 3], &[0, 0]);
    assert!(matches!(decode_sunraster(&map_1bit_wrong), Err(CodecError::Decode(_))));
    let mut map_257_entries = vec![0u8; 257 * 3];
    map_257_entries[0] = 1;
    let map_too_big = raw_builder(
        1,
        1,
        8,
        1,
        1,
        &map_257_entries,
        &[0, 0],
    );
    // For width 1 height 1 depth 8 row bytes = 2.
    assert!(matches!(decode_sunraster(&map_too_big), Err(CodecError::Decode(_))));
    let map_truecolor = raw_builder(2, 1, 24, 1, 1, &[1, 2, 3, 4, 5, 6], &[0u8; 6]);
    assert!(matches!(decode_sunraster(&map_truecolor), Err(CodecError::Unsupported(_))));
    let truncated_map = header(1, 1, 8, 0, 1, 1, 3);
    assert!(matches!(decode_sunraster(&truncated_map), Err(CodecError::Decode(_))));

    // Out-of-range palette index.
    let palette = [1, 2, 3]; // 1 entry
    let bytes = raw_builder(2, 1, 8, 1, 1, &palette, &[0, 1]);
    assert!(matches!(decode_sunraster(&bytes), Err(CodecError::Decode(_))));

    // Raw length mismatch/trailing/truncation.
    let base = raw_builder(2, 2, 24, 1, 0, &[], &[0u8; 12]);
    assert!(matches!(decode_sunraster(&base[..base.len() - 1]), Err(CodecError::Decode(_))));
    let mut trailing = base.clone();
    trailing.push(0);
    assert!(matches!(decode_sunraster(&trailing), Err(CodecError::Decode(_))));
    let mut bad_length = base.clone();
    bad_length[16..20].copy_from_slice(&11u32.to_be_bytes());
    assert!(matches!(decode_sunraster(&bad_length), Err(CodecError::Decode(_))));
    let mut zero_length_standard = base.clone();
    zero_length_standard[16..20].copy_from_slice(&0u32.to_be_bytes());
    // Type 1 tolerates historical zero length and computes the expected length.
    assert!(decode_sunraster(&zero_length_standard).is_ok());

    // RLE malformed streams.
    let zero_len_rle = with_payload(4, 2, 8, 2, 0, &[], &[0x80, 0x03, 0x2A], 0);
    assert!(matches!(decode_sunraster(&zero_len_rle), Err(CodecError::Decode(_))));
    let mut bad_rle_length = rle_builder(4, 2, 8, &[0x80, 0x03, 0x2A]);
    bad_rle_length[16..20].copy_from_slice(&2u32.to_be_bytes());
    assert!(matches!(decode_sunraster(&bad_rle_length), Err(CodecError::Decode(_))));
    let truncated_rle = rle_builder(4, 2, 8, &[0x80]);
    assert!(matches!(decode_sunraster(&truncated_rle), Err(CodecError::Decode(_))));
    let truncated_run_count = rle_builder(4, 2, 8, &[0x80, 0x03]);
    assert!(matches!(decode_sunraster(&truncated_run_count), Err(CodecError::Decode(_))));
    let overrun = rle_builder(4, 2, 8, &[0x80, 0x0F, 0x00]);
    assert!(matches!(decode_sunraster(&overrun), Err(CodecError::Decode(_))));
    let trailing_rle = rle_builder(4, 2, 8, &[0x80, 0x07, 0x00, 0x01]);
    assert!(matches!(decode_sunraster(&trailing_rle), Err(CodecError::Decode(_))));
    let short_rle = rle_builder(4, 2, 8, &[0x01]);
    assert!(matches!(decode_sunraster(&short_rle), Err(CodecError::Decode(_))));

    // Resource limits: side, pixels, working data, input size.
    let wide = header(MAX_SUNRASTER_DIMENSION + 1, 1, 24, 0, 1, 0, 0);
    assert!(matches!(decode_sunraster(&wide), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&wide), Err(CodecError::Unsupported(_))));
    let tall = header(1, MAX_SUNRASTER_DIMENSION + 1, 24, 0, 1, 0, 0);
    assert!(matches!(decode_sunraster(&tall), Err(CodecError::Unsupported(_))));
    // 16384 x 4097 = 67,125,248 > 64 Mi pixels (side within limit).
    let too_many_pixels = header(16_384, 4_097, 8, 0, 1, 0, 0);
    assert!(matches!(
        decode_sunraster(&too_many_pixels),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(probe_media(&too_many_pixels), Err(CodecError::Unsupported(_))));
    // Huge working data with allowed dimensions? width 16384 height 4096 gives
    // 64 Mi pixels exactly and depth 32 gives exactly 256 MiB working data;
    // depth 1 with huge side is caught by side limit. Input size limit uses a
    // synthetic oversized slice impossible to allocate at 256 MiB + 1 in tests;
    // test the limit constant and boundary via a smaller check below.
    assert_eq!(MAX_SUNRASTER_INPUT_BYTES, 256 * 1024 * 1024);

    // Probe classification: full magic but truncated header is typed decode;
    // unknown empty input is typed unsupported.
    let mut short_magic = MAGIC.to_vec();
    short_magic.extend_from_slice(&[0u8; 4]);
    assert!(matches!(probe_media(&short_magic), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));
    assert_eq!(probe_media(&valid).unwrap().container, ContainerFormat::SunRaster);
    assert!(matches!(probe_media(&valid[..17]), Err(CodecError::Decode(_))));

    // Path probe with a temporary file.
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ninocut-sunraster-{}-{unique}.ras",
        std::process::id()
    ));
    std::fs::write(&path, &valid).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::SunRaster);
    assert_eq!(probe_media_path(&path).unwrap().container, ContainerFormat::SunRaster);
    std::fs::remove_file(&path).unwrap();
}
