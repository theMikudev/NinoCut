//! M35 codec coverage: Radiance HDR (RGBE/XYZE, RLE/raw, orientations,
//! roundtrip, limits, malformed input) and Apple ICNS (PNG and legacy entries,
//! deterministic selection, encode mapping, limits, malformed input).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, HdrFrame, MAX_HDR_DIMENSION, MAX_HDR_WORKING_BYTES,
    decode_hdr, decode_hdr_rgba8, decode_icns, encode_hdr, encode_hdr_rgba8, encode_icns,
    encode_png, hdr_to_frame, probe_media,
};

fn hdr_file(format: &str, resolution: &str, raster: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"#?RADIANCE\n");
    bytes.extend_from_slice(format!("FORMAT={format}\n").as_bytes());
    bytes.extend_from_slice(b"\n");
    bytes.extend_from_slice(resolution.as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(raster);
    bytes
}

fn map_x(index: usize, negative: bool, width: usize) -> usize {
    if negative {
        width - 1 - index
    } else {
        index
    }
}

fn map_y(index: usize, negative: bool, height: usize) -> usize {
    if negative {
        index
    } else {
        height - 1 - index
    }
}

fn orientation_raster(
    grid: &[[u8; 4]],
    width: usize,
    height: usize,
    resolution: &str,
) -> Vec<u8> {
    let tokens: Vec<&str> = resolution.split_ascii_whitespace().collect();
    assert_eq!(tokens.len(), 4);
    let first_axis = tokens[0].as_bytes()[1] as char;
    let first_negative = tokens[0].as_bytes()[0] == b'-';
    let second_axis = tokens[2].as_bytes()[1] as char;
    let second_negative = tokens[2].as_bytes()[0] == b'-';
    assert_ne!(first_axis, second_axis);
    let (scan_length, pixel_length) = if first_axis == 'Y' {
        (height, width)
    } else {
        (width, height)
    };
    let mut raster = Vec::with_capacity(width * height * 4);
    for scan in 0..scan_length {
        for pixel in 0..pixel_length {
            let (x, y) = if first_axis == 'Y' {
                (
                    map_x(pixel, second_negative, width),
                    map_y(scan, first_negative, height),
                )
            } else {
                (
                    map_x(scan, first_negative, width),
                    map_y(pixel, second_negative, height),
                )
            };
            raster.extend_from_slice(&grid[y * width + x]);
        }
    }
    raster
}

fn assert_hdr_pixel(hdr: &HdrFrame, index: usize, expected: [f32; 4]) {
    let actual = &hdr.pixels()[index * 4..index * 4 + 4];
    for channel in 0..4 {
        assert!(
            (actual[channel] - expected[channel]).abs() <= 1e-5,
            "pixel {index} channel {channel}: got {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
fn hdr_raw_rgbe_decodes_linear_rgba_and_rgba8() {
    // Width 2 is below the new-style RLE minimum, so these are raw RGBE pixels.
    let raster = [
        128u8, 0, 0, 129, // 1.0, 0.0, 0.0
        128, 128, 128, 128, // 0.5, 0.5, 0.5
    ];
    let bytes = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &raster);
    let hdr = decode_hdr(&bytes).expect("decode raw RGBE");
    assert_eq!((hdr.width(), hdr.height()), (2, 1));
    assert_hdr_pixel(&hdr, 0, [1.0, 0.0, 0.0, 1.0]);
    assert_hdr_pixel(&hdr, 1, [0.5, 0.5, 0.5, 1.0]);

    let frame = decode_hdr_rgba8(&bytes).expect("decode raw RGBE to RGBA8");
    assert_eq!(frame.width(), 2);
    assert_eq!(frame.height(), 1);
    assert_eq!(&frame.rgba()[0..4], &[255, 0, 0, 255]);
    assert_eq!(&frame.rgba()[4..8], &[188, 188, 188, 255]);

    // Zero exponent is black, and #?RGBE is accepted as an alternate signature.
    let mut alt = Vec::new();
    alt.extend_from_slice(b"#?RGBE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n");
    alt.extend_from_slice(&[0, 0, 0, 0, 0, 255, 0, 0]);
    let hdr = decode_hdr(&alt).expect("decode #?RGBE and zero exponent");
    assert_hdr_pixel(&hdr, 0, [0.0, 0.0, 0.0, 1.0]);
    assert_hdr_pixel(&hdr, 1, [0.0, 0.0, 0.0, 1.0]);

    let info = probe_media(&bytes).expect("probe HDR");
    assert_eq!(info.container, ContainerFormat::Hdr);
    assert_eq!((info.width, info.height), (Some(2), Some(1)));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("hdr"));
}

#[test]
fn hdr_new_style_rle_and_old_style_fallback_decode() {
    let mut raster = vec![2u8, 2, 0, 8];
    // R channel: run of five 10s then literal 1, 2, 3.
    raster.extend_from_slice(&[133, 10, 3, 1, 2, 3]);
    // G channel: run of eight 0s.
    raster.extend_from_slice(&[136, 0]);
    // B channel: run of eight 255s.
    raster.extend_from_slice(&[136, 255]);
    // E channel: run of eight 128s.
    raster.extend_from_slice(&[136, 128]);
    let bytes = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &raster);
    let hdr = decode_hdr(&bytes).expect("decode new-style RLE");
    assert_eq!((hdr.width(), hdr.height()), (8, 1));
    for index in 0..8usize {
        let r = match index {
            0..=4 => 10.0 / 256.0,
            5 => 1.0 / 256.0,
            6 => 2.0 / 256.0,
            _ => 3.0 / 256.0,
        };
        assert_hdr_pixel(&hdr, index, [r, 0.0, 255.0 / 256.0, 1.0]);
    }

    // Old-style 1 1 1 count repeats the previous pixel (width 3 -> legacy fallback).
    let raster = [128u8, 0, 0, 129, 1, 1, 1, 2];
    let bytes = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 3", &raster);
    let hdr = decode_hdr(&bytes).expect("decode old-style RLE");
    for index in 0..3 {
        assert_hdr_pixel(&hdr, index, [1.0, 0.0, 0.0, 1.0]);
    }

    // The pipeline should also accept raw RGBE scanlines in the 8..=32767 range
    // when they do not begin with the new-style marker.
    let raster = [128u8, 0, 0, 129].repeat(8);
    let bytes = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &raster);
    let hdr = decode_hdr(&bytes).expect("decode raw fallback width 8");
    for index in 0..8 {
        assert_hdr_pixel(&hdr, index, [1.0, 0.0, 0.0, 1.0]);
    }
}

#[test]
fn hdr_xyze_decodes_through_d65_matrix() {
    // XYZ = (1.0, 1.0, 1.0) encoded as RGBE mantissas/exponent.
    let raster = [128u8, 128, 128, 129, 0, 0, 0, 0];
    let bytes = hdr_file("32-bit_rle_xyze", "-Y 1 +X 2", &raster);
    let hdr = decode_hdr(&bytes).expect("decode XYZE");
    let pixel = &hdr.pixels()[0..4];
    assert!((pixel[0] - 1.204_784_3).abs() < 1e-5, "{pixel:?}");
    assert!((pixel[1] - 0.948_300_8).abs() < 1e-5, "{pixel:?}");
    assert!((pixel[2] - 0.908_842_7).abs() < 1e-5, "{pixel:?}");
    assert_eq!(pixel[3], 1.0);
    assert_hdr_pixel(&hdr, 1, [0.0, 0.0, 0.0, 1.0]);
    let frame = hdr_to_frame(&hdr).expect("convert XYZE HDR to RGBA8");
    assert_eq!(frame.width(), 2);
    assert_eq!(frame.rgba()[3], 255);
}

#[test]
fn hdr_orientations_normalize_to_top_left() {
    let grid = [
        [128u8, 0, 0, 129],
        [0, 128, 0, 129],
        [0, 0, 128, 129],
        [128, 128, 128, 128],
    ];
    let expected = [
        [1.0f32, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.5, 0.5, 0.5, 1.0],
    ];
    let resolutions = [
        "-Y 2 +X 2",
        "+Y 2 +X 2",
        "-Y 2 -X 2",
        "+Y 2 -X 2",
        "+X 2 -Y 2",
        "-X 2 -Y 2",
        "+X 2 +Y 2",
        "-X 2 +Y 2",
    ];
    for resolution in resolutions {
        let raster = orientation_raster(&grid, 2, 2, resolution);
        let bytes = hdr_file("32-bit_rle_rgbe", resolution, &raster);
        let hdr = decode_hdr(&bytes).unwrap_or_else(|error| {
            panic!("decode resolution {resolution}: {error}");
        });
        assert_eq!((hdr.width(), hdr.height()), (2, 2));
        for (index, pixel) in expected.iter().enumerate() {
            assert_hdr_pixel(&hdr, index, *pixel);
        }
    }

    // Explicit standard and flipped raw operand orders.
    let standard = [128u8, 0, 0, 129, 0, 128, 0, 129, 0, 0, 128, 129, 128, 128, 128, 128];
    let hdr = decode_hdr(&hdr_file("32-bit_rle_rgbe", "-Y 2 +X 2", &standard)).unwrap();
    for (index, pixel) in expected.iter().enumerate() {
        assert_hdr_pixel(&hdr, index, *pixel);
    }
    // For +Y 2 +X 2 the first stored scanline is the bottom row, so C then D.
    let flipped_rows = [
        0u8, 0, 128, 129, 128, 128, 128, 128, 128, 0, 0, 129, 0, 128, 0, 129,
    ];
    let hdr = decode_hdr(&hdr_file("32-bit_rle_rgbe", "+Y 2 +X 2", &flipped_rows)).unwrap();
    assert_hdr_pixel(&hdr, 0, expected[0]);
    assert_hdr_pixel(&hdr, 1, expected[1]);
    assert_hdr_pixel(&hdr, 2, expected[2]);
    assert_hdr_pixel(&hdr, 3, expected[3]);
}

#[test]
fn hdr_encode_roundtrip_is_deterministic_and_discards_alpha() {
    let hdr = HdrFrame::new(
        4,
        1,
        vec![
            1.0, 0.5, 0.25, 0.0,
            0.0, 0.0, 0.0, 1.0,
            8.0, 4.0, 2.0, 0.5,
            0.125, 0.0625, 0.031_25, 1.0,
        ],
    )
    .unwrap();
    let first = encode_hdr(&hdr).expect("encode HDR");
    let second = encode_hdr(&hdr).expect("encode HDR again");
    assert_eq!(first, second, "HDR encoding must be deterministic");
    assert!(first.starts_with(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 4\n"));
    let decoded = decode_hdr(&first).expect("decode encoded HDR");
    assert_eq!((decoded.width(), decoded.height()), (4, 1));
    assert_hdr_pixel(&decoded, 0, [1.0, 0.5, 0.25, 1.0]);
    assert_hdr_pixel(&decoded, 1, [0.0, 0.0, 0.0, 1.0]);
    assert_hdr_pixel(&decoded, 2, [8.0, 4.0, 2.0, 1.0]);
    assert_hdr_pixel(&decoded, 3, [0.125, 0.0625, 0.031_25, 1.0]);

    // Width 8 uses new-style RLE scanlines.
    let mut pixels = Vec::new();
    for x in 0..8u32 {
        let base = f32::from(x as u8) * 0.25 + 0.25;
        pixels.extend_from_slice(&[base, base * 0.5, base * 0.25, 0.75]);
    }
    let hdr = HdrFrame::new(8, 2, pixels.repeat(2)).unwrap();
    let encoded = encode_hdr(&hdr).unwrap();
    assert!(encoded.starts_with(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 8\n"));
    let header_len = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 8\n".len();
    assert_eq!(&encoded[header_len..header_len + 4], &[2, 2, 0, 8]);
    assert_eq!(encoded, encode_hdr(&hdr).unwrap());
    let decoded = decode_hdr(&encoded).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (8, 2));
    for (source, target) in hdr.pixels().chunks_exact(4).zip(decoded.pixels().chunks_exact(4)) {
        for channel in 0..3 {
            let tolerance = source[channel].abs() * 0.01 + 1e-6;
            assert!(
                (source[channel] - target[channel]).abs() <= tolerance,
                "source {source:?}, target {target:?}"
            );
        }
        assert_eq!(target[3], 1.0);
    }

    // Non-finite/negative channels are sanitized deterministically.
    let special = HdrFrame::new(
        3,
        1,
        vec![
            f32::NAN, -1.0, f32::INFINITY, 0.0,
            -5.0, 0.0, 0.0, 1.0,
            f32::NAN, f32::NAN, f32::NAN, 1.0,
        ],
    )
    .unwrap();
    let encoded = encode_hdr(&special).unwrap();
    let decoded = decode_hdr(&encoded).unwrap();
    let first = &decoded.pixels()[0..4];
    assert_eq!(first[0], 0.0);
    assert_eq!(first[1], 0.0);
    assert!(first[2].is_finite() && first[2] > 1.0e38, "{first:?}");
    assert_eq!(first[3], 1.0);
    assert_hdr_pixel(&decoded, 1, [0.0, 0.0, 0.0, 1.0]);
    assert_hdr_pixel(&decoded, 2, [0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn hdr_rgba8_encode_linearizes_srgb_and_is_opaque() {
    let frame = Frame::new(4, 1, vec![0, 0, 0, 0, 255, 255, 255, 128, 128, 128, 128, 64, 64, 192, 255, 200]).unwrap();
    let bytes = encode_hdr_rgba8(&frame).expect("encode HDR from RGBA8");
    let decoded = decode_hdr_rgba8(&bytes).expect("decode HDR RGBA8");
    assert_eq!((decoded.width(), decoded.height()), (4, 1));
    let pixels = decoded.rgba();
    for pixel in pixels.chunks_exact(4) {
        assert_eq!(pixel[3], 255, "HDR decode always has alpha 1.0");
    }
    assert_eq!(&pixels[0..3], &[0, 0, 0]);
    assert_eq!(&pixels[4..7], &[255, 255, 255]);
    assert!(pixels[8].abs_diff(128) <= 1, "{pixels:?}");
    assert!(pixels[9].abs_diff(128) <= 1, "{pixels:?}");
    assert!(pixels[10].abs_diff(128) <= 1, "{pixels:?}");
    assert!(pixels[12].abs_diff(64) <= 4, "{pixels:?}");
    assert!(pixels[13].abs_diff(192) <= 2, "{pixels:?}");
    assert_eq!(&pixels[15..16], &[255]);
}

#[test]
fn hdr_limits_and_errors_are_typed() {
    let limits = [
        ("-Y 16385 +X 1", false),
        ("-Y 1 +X 16385", false),
        ("-Y 16384 +X 16384", false),
        ("-Y 8192 +X 4096", false),
    ];
    for (resolution, _) in limits {
        let bytes = hdr_file("32-bit_rle_rgbe", resolution, &[]);
        match decode_hdr(&bytes) {
            Err(CodecError::Unsupported(message)) => {
                assert!(
                    message.contains("limit") || message.contains("working buffer"),
                    "{message}"
                );
            }
            other => panic!("expected unsupported for {resolution}: {other:?}"),
        }
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }
    let working_bytes = hdr_file("32-bit_rle_rgbe", "-Y 8192 +X 4096", &[]);
    let error = decode_hdr(&working_bytes).unwrap_err();
    assert!(error.to_string().contains("working buffer"), "{error}");
    assert!(MAX_HDR_WORKING_BYTES == 256 * 1024 * 1024);
    assert!(MAX_HDR_DIMENSION == 16_384);

    // Encoding rejects oversized dimensions.
    let oversized = HdrFrame::new(16_385, 1, vec![0.0; 16_385 * 4]).unwrap();
    assert!(matches!(encode_hdr(&oversized), Err(CodecError::Unsupported(_))));

    // Malformed headers/format/resolution.
    assert!(matches!(decode_hdr(b"not an hdr"), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_hdr(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_hdr(b"#?RADIANCE\n\n-Y 1 +X 1\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_hdr(&hdr_file("32-bit_rle_xyz", "-Y 1 +X 1", &[])),
        Err(CodecError::Unsupported(_))
    ));
    for resolution in [
        "+X 2 +X 2",
        "-Y 0 +X 2",
        "-Y 2 -Z 2",
        "-Y +X 2",
        "Y 2 +X 2",
        "-Y 2 +X 2 extra",
        "-Y 2",
    ] {
        assert!(
            matches!(
                decode_hdr(&hdr_file("32-bit_rle_rgbe", resolution, &[])),
                Err(CodecError::Decode(_))
            ),
            "expected decode error for {resolution}"
        );
    }
    assert!(matches!(
        decode_hdr(&hdr_file("32-bit_rle_rgbe", "-Y 999999999999999999999999999 +X 1", &[])),
        Err(CodecError::Unsupported(_))
    ));

    // Malformed new-style RLE streams.
    let zero_code = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &[2, 2, 0, 8, 0]);
    assert!(matches!(decode_hdr(&zero_code), Err(CodecError::Decode(_))));
    let truncated_literal = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &[2, 2, 0, 8, 8, 1, 2, 3]);
    assert!(matches!(decode_hdr(&truncated_literal), Err(CodecError::Decode(_))));
    let run_overflow = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &[2, 2, 0, 8, 137, 1]);
    assert!(matches!(decode_hdr(&run_overflow), Err(CodecError::Decode(_))));
    let width_mismatch = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &[2, 2, 0, 7, 136, 0, 136, 0, 136, 0, 136, 0]);
    assert!(matches!(decode_hdr(&width_mismatch), Err(CodecError::Decode(_))));
    let high_bit_width = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 8", &[2, 2, 0x80, 8, 136, 0, 136, 0, 136, 0, 136, 0]);
    assert!(matches!(decode_hdr(&high_bit_width), Err(CodecError::Decode(_))));

    // Malformed old-style/raw scanlines.
    let no_previous = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &[1, 1, 1, 1, 128, 0, 0, 129]);
    assert!(matches!(decode_hdr(&no_previous), Err(CodecError::Decode(_))));
    let zero_repeat = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &[128, 0, 0, 129, 1, 1, 1, 0]);
    assert!(matches!(decode_hdr(&zero_repeat), Err(CodecError::Decode(_))));
    let repeat_overflow = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &[128, 0, 0, 129, 1, 1, 1, 3]);
    assert!(matches!(decode_hdr(&repeat_overflow), Err(CodecError::Decode(_))));
    let truncated_raw = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &[128, 0, 0, 129]);
    assert!(matches!(decode_hdr(&truncated_raw), Err(CodecError::Decode(_))));
    let trailing = hdr_file("32-bit_rle_rgbe", "-Y 1 +X 2", &[128, 0, 0, 129, 128, 0, 0, 129, 0]);
    assert!(matches!(decode_hdr(&trailing), Err(CodecError::Decode(_))));

    // Truncated probe header is typed decode, unknown signature is unsupported.
    assert!(matches!(
        probe_media(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(probe_media(b"not media"), Err(CodecError::Unsupported(_))));
}

fn uniform_frame(side: u32, color: [u8; 4]) -> Frame {
    Frame::new(side, side, color.repeat((side * side) as usize)).unwrap()
}

fn varied_square_frame(side: u32) -> Frame {
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            rgba.push((x * 13 + y * 7 + 3) as u8);
            rgba.push((y * 17 + x * 5 + 9) as u8);
            rgba.push(((x + 2 * y) * 11 + 17) as u8);
            rgba.push(((x * 3 + y * 5) % 256) as u8);
        }
    }
    Frame::new(side, side, rgba).unwrap()
}

fn icns_container(entries: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let entry_bytes: usize = entries.iter().map(|(_, payload)| 8 + payload.len()).sum();
    let total = 8 + entry_bytes;
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(b"icns");
    bytes.extend_from_slice(&(total as u32).to_be_bytes());
    for (code, payload) in entries {
        bytes.extend_from_slice(code);
        bytes.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        bytes.extend_from_slice(payload);
    }
    bytes
}

fn rle_literal(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(128) {
        out.push((chunk.len() - 1) as u8);
        out.extend_from_slice(chunk);
    }
    out
}

fn frame_planes(frame: &Frame) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let count = (frame.width() * frame.height()) as usize;
    let mut r = Vec::with_capacity(count);
    let mut g = Vec::with_capacity(count);
    let mut b = Vec::with_capacity(count);
    let mut a = Vec::with_capacity(count);
    for pixel in frame.rgba().chunks_exact(4) {
        r.push(pixel[0]);
        g.push(pixel[1]);
        b.push(pixel[2]);
        a.push(pixel[3]);
    }
    (r, g, b, a)
}

fn legacy_rgb_payload(frame: &Frame) -> Vec<u8> {
    let (r, g, b, _) = frame_planes(frame);
    let mut payload = Vec::new();
    payload.extend_from_slice(&rle_literal(&r));
    payload.extend_from_slice(&rle_literal(&g));
    payload.extend_from_slice(&rle_literal(&b));
    payload
}

fn legacy_argb_payload(frame: &Frame) -> Vec<u8> {
    let (r, g, b, a) = frame_planes(frame);
    let mut payload = Vec::from(&b"ARGB"[..]);
    payload.extend_from_slice(&rle_literal(&a));
    payload.extend_from_slice(&rle_literal(&r));
    payload.extend_from_slice(&rle_literal(&g));
    payload.extend_from_slice(&rle_literal(&b));
    payload
}

fn fake_png_header(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 33];
    bytes[0..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    bytes[8..12].copy_from_slice(&13u32.to_be_bytes());
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes[24] = 8;
    bytes[25] = 6;
    bytes
}

#[test]
fn icns_encode_mapping_and_roundtrip_preserve_alpha() {
    let mappings: [(u32, &[u8; 4]); 7] = [
        (16, b"icp4"),
        (32, b"icp5"),
        (64, b"icp6"),
        (128, b"ic07"),
        (256, b"ic08"),
        (512, b"ic09"),
        (1024, b"ic10"),
    ];
    for (side, icon_type) in mappings {
        let frame = uniform_frame(side, [11, 22, 33, 201]);
        let first = encode_icns(&frame).expect("encode ICNS");
        let second = encode_icns(&frame).expect("encode ICNS again");
        assert_eq!(first, second, "ICNS encoding must be deterministic");
        assert_eq!(&first[0..4], b"icns");
        assert_eq!(first.len(), u32::from_be_bytes(first[4..8].try_into().unwrap()) as usize);
        assert_eq!(&first[8..12], icon_type);
        let entry_length = u32::from_be_bytes(first[12..16].try_into().unwrap()) as usize;
        assert_eq!(entry_length + 8, first.len());
        let decoded = decode_icns(&first).expect("decode encoded ICNS");
        assert_eq!(decoded, frame, "ICNS side {side} must preserve RGBA exactly");
        let info = probe_media(&first).expect("probe encoded ICNS");
        assert_eq!(info.container, ContainerFormat::Icns);
        assert_eq!((info.width, info.height), (Some(side), Some(side)));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("icns"));
    }

    let varied = varied_square_frame(32);
    let encoded = encode_icns(&varied).unwrap();
    assert_eq!(decode_icns(&encoded).unwrap(), varied);

    for (width, height) in [(16, 32), (32, 16), (1, 1), (17, 17), (48, 48), (100, 100), (1025, 1025)] {
        let frame = Frame::new(width, height, vec![1, 2, 3, 4].repeat((width * height) as usize)).unwrap();
        match encode_icns(&frame) {
            Err(CodecError::Unsupported(message)) => {
                assert!(
                    message.contains("square") || message.contains("supports square sides"),
                    "{message}"
                );
            }
            other => panic!("expected unsupported for {width}x{height}: {other:?}"),
        }
    }
}

#[test]
fn icns_png_selection_uses_area_then_depth_then_index() {
    let red16 = uniform_frame(16, [255, 0, 0, 255]);
    let green32 = uniform_frame(32, [0, 255, 0, 255]);
    let blue32 = uniform_frame(32, [0, 0, 255, 255]);
    let red32 = uniform_frame(32, [255, 0, 0, 255]);

    // Same area and depth: lowest directory index wins.
    let bytes = icns_container(&[
        (*b"ic11", encode_png(&green32).unwrap()),
        (*b"icp4", encode_png(&red16).unwrap()),
        (*b"icp5", encode_png(&blue32).unwrap()),
    ]);
    assert_eq!(decode_icns(&bytes).unwrap(), green32);
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(32), Some(32)));
    assert_eq!(info.video_codec.as_deref(), Some("icns"));

    // Same area: 32-bit PNG beats earlier 24-bit legacy RGB.
    let legacy_red = icns_container(&[
        (*b"il32", legacy_rgb_payload(&red32)),
        (*b"icp5", encode_png(&green32).unwrap()),
    ]);
    assert_eq!(decode_icns(&legacy_red).unwrap(), green32);

    // Larger area beats higher depth.
    let larger_legacy = icns_container(&[
        (*b"icp4", encode_png(&red16).unwrap()),
        (*b"il32", legacy_rgb_payload(&green32)),
    ]);
    assert_eq!(decode_icns(&larger_legacy).unwrap(), green32);
}

#[test]
fn icns_legacy_argb_rgb_masks_and_rle_decode() {
    let frame16 = varied_square_frame(16);
    let argb_bytes = icns_container(&[(*b"ic04", legacy_argb_payload(&frame16))]);
    assert_eq!(decode_icns(&argb_bytes).unwrap(), frame16);
    let info = probe_media(&argb_bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(16), Some(16)));

    let frame32 = varied_square_frame(32);
    let (_, _, _, alpha32) = frame_planes(&frame32);
    let rgb_masked = icns_container(&[
        (*b"il32", legacy_rgb_payload(&frame32)),
        (*b"l8mk", alpha32.clone()),
    ]);
    assert_eq!(decode_icns(&rgb_masked).unwrap(), frame32);

    // Without a mask the legacy RGB entry is opaque.
    let opaque32 = icns_container(&[(*b"il32", legacy_rgb_payload(&frame32))]);
    let mut expected_opaque = frame32.rgba().to_vec();
    for pixel in expected_opaque.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    assert_eq!(
        decode_icns(&opaque32).unwrap(),
        Frame::new(32, 32, expected_opaque).unwrap()
    );

    // it32 skips its four-byte header and pairs with t8mk.
    let frame128 = varied_square_frame(128);
    let (_, _, _, alpha128) = frame_planes(&frame128);
    let mut it32_payload = vec![1u8, 2, 3, 4];
    it32_payload.extend_from_slice(&legacy_rgb_payload(&frame128));
    let it32_bytes = icns_container(&[
        (*b"it32", it32_payload),
        (*b"t8mk", alpha128),
    ]);
    assert_eq!(decode_icns(&it32_bytes).unwrap(), frame128);

    // PNG payloads are accepted in legacy-capable keys too.
    let png_bytes = icns_container(&[(*b"is32", encode_png(&frame16).unwrap())]);
    assert_eq!(decode_icns(&png_bytes).unwrap(), frame16);

    // Literal/run RLE boundary: a 130-copy run then a 126-byte literal.
    let tail: Vec<u8> = (0..126u16).map(|value| (value as u8).wrapping_mul(3)).collect();
    let mut r_stream = vec![0xFF, 7, 125];
    r_stream.extend_from_slice(&tail);
    let channel_zero = vec![0u8; 256];
    let mut payload = r_stream;
    payload.extend_from_slice(&rle_literal(&channel_zero));
    payload.extend_from_slice(&rle_literal(&channel_zero));
    let run_bytes = icns_container(&[(*b"is32", payload)]);
    let decoded = decode_icns(&run_bytes).unwrap();
    let mut expected_rgba = Vec::with_capacity(256 * 4);
    for index in 0..256usize {
        let red = if index < 130 { 7 } else { tail[index - 130] };
        expected_rgba.extend_from_slice(&[red, 0, 0, 255]);
    }
    assert_eq!(decoded, Frame::new(16, 16, expected_rgba).unwrap());
}

#[test]
fn icns_malformed_unsupported_and_limits_are_typed() {
    let valid = encode_icns(&uniform_frame(16, [1, 2, 3, 255])).unwrap();

    assert!(matches!(decode_icns(b"not icns"), Err(CodecError::Decode(_))));
    assert!(matches!(decode_icns(b"icns"), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_icns(&icns_container(&[])),
        Err(CodecError::Decode(_))
    ));

    let mut truncated = valid.clone();
    truncated.pop();
    assert!(matches!(decode_icns(&truncated), Err(CodecError::Decode(_))));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(decode_icns(&trailing), Err(CodecError::Decode(_))));
    let mut short_total = valid.clone();
    short_total[4..8].copy_from_slice(&7u32.to_be_bytes());
    assert!(matches!(decode_icns(&short_total), Err(CodecError::Decode(_))));
    assert!(matches!(
        probe_media(&truncated),
        Err(CodecError::Decode(_))
    ));

    // Malformed entry headers/lengths.
    let mut entry_short = Vec::from(&b"icns"[..]);
    entry_short.extend_from_slice(&16u32.to_be_bytes());
    entry_short.extend_from_slice(b"s8mk");
    entry_short.extend_from_slice(&7u32.to_be_bytes());
    assert!(matches!(decode_icns(&entry_short), Err(CodecError::Decode(_))));
    let mut entry_truncated = Vec::from(&b"icns"[..]);
    entry_truncated.extend_from_slice(&16u32.to_be_bytes());
    entry_truncated.extend_from_slice(b"s8mk");
    entry_truncated.extend_from_slice(&100u32.to_be_bytes());
    assert!(matches!(decode_icns(&entry_truncated), Err(CodecError::Decode(_))));
    let mut header_truncated = Vec::from(&b"icns"[..]);
    header_truncated.extend_from_slice(&10u32.to_be_bytes());
    header_truncated.extend_from_slice(b"ic");
    assert!(matches!(decode_icns(&header_truncated), Err(CodecError::Decode(_))));

    // Unsupported entry types and metadata records reject typed unsupported.
    for code in [*b"TOC ", *b"icnV", *b"name", *b"icm#"] {
        let bytes = icns_container(&[(code, vec![0, 0, 0, 0])]);
        assert!(
            matches!(decode_icns(&bytes), Err(CodecError::Unsupported(_))),
            "entry {code:?}"
        );
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }
    let jpeg2000 = icns_container(&[
        (
            *b"ic07",
            vec![0x00, 0x00, 0x00, 0x0c, 0x6a, 0x50, 0x20, 0x20, 0x0d, 0x0a, 0x87, 0x0a],
        ),
    ]);
    assert!(matches!(decode_icns(&jpeg2000), Err(CodecError::Unsupported(_))));

    // Only mask entries: no selectable image.
    let only_mask = icns_container(&[(*b"s8mk", vec![0u8; 256])]);
    assert!(matches!(decode_icns(&only_mask), Err(CodecError::Decode(_))));

    // Entry count bound (MAX_ICNS_ENTRIES = 256).
    let mask_entry = (*b"s8mk", vec![0u8; 256]);
    let too_many = icns_container(&vec![mask_entry; 257]);
    match decode_icns(&too_many) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("entry count"), "{message}");
        }
        other => panic!("expected unsupported entry count: {other:?}"),
    }
    assert!(matches!(probe_media(&too_many), Err(CodecError::Unsupported(_))));

    // PNG dimension/type mismatches and malformed PNG headers.
    let wrong_size_png = icns_container(&[(*b"icp5", encode_png(&uniform_frame(16, [0, 0, 0, 255])).unwrap())]);
    assert!(matches!(decode_icns(&wrong_size_png), Err(CodecError::Decode(_))));
    let not_png = icns_container(&[(*b"ic07", vec![0u8; 64])]);
    assert!(matches!(decode_icns(&not_png), Err(CodecError::Decode(_))));
    let truncated_png = icns_container(&[(*b"icp5", vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])]);
    assert!(matches!(decode_icns(&truncated_png), Err(CodecError::Decode(_))));
    let header_only_png = icns_container(&[(*b"icp4", fake_png_header(16, 16))]);
    assert!(matches!(decode_icns(&header_only_png), Err(CodecError::Decode(_))));

    let oversized_side = icns_container(&[(*b"ic07", fake_png_header(20_000, 128))]);
    match decode_icns(&oversized_side) {
        Err(CodecError::Unsupported(message)) => assert!(message.contains("side limit"), "{message}"),
        other => panic!("expected unsupported side limit: {other:?}"),
    }
    let oversized_pixels = icns_container(&[(*b"ic07", fake_png_header(16_384, 8_192))]);
    match decode_icns(&oversized_pixels) {
        Err(CodecError::Unsupported(message)) => assert!(message.contains("pixel limit"), "{message}"),
        other => panic!("expected unsupported pixel limit: {other:?}"),
    }
    let oversized_decoded = icns_container(&[(*b"ic07", fake_png_header(128, 128))]);
    assert!(matches!(decode_icns(&oversized_decoded), Err(CodecError::Decode(_))));

    // Malformed legacy ARGB/RGB RLE streams and masks.
    let missing_argb = icns_container(&[(*b"ic04", vec![0u8; 32])]);
    assert!(matches!(decode_icns(&missing_argb), Err(CodecError::Decode(_))));
    let truncated_argb = icns_container(&[(*b"ic04", Vec::from(&b"ARGB"[..]))]);
    assert!(matches!(decode_icns(&truncated_argb), Err(CodecError::Decode(_))));
    let mut overflow_r = Vec::new();
    for _ in 0..8 {
        overflow_r.extend_from_slice(&[0xFF, 5]);
    }
    let overflow_rgb = icns_container(&[(*b"il32", overflow_r)]);
    assert!(matches!(decode_icns(&overflow_rgb), Err(CodecError::Decode(_))));
    let mut trailing_legacy = legacy_rgb_payload(&uniform_frame(32, [1, 2, 3, 255]));
    trailing_legacy.push(0);
    let trailing_rgb = icns_container(&[(*b"il32", trailing_legacy)]);
    assert!(matches!(decode_icns(&trailing_rgb), Err(CodecError::Decode(_))));
    let bad_mask = icns_container(&[
        (*b"il32", legacy_rgb_payload(&uniform_frame(32, [1, 2, 3, 255]))),
        (*b"l8mk", vec![0u8; 1023]),
    ]);
    assert!(matches!(decode_icns(&bad_mask), Err(CodecError::Decode(_))));
    let short_it32 = icns_container(&[(*b"it32", vec![0, 0, 0])]);
    assert!(matches!(decode_icns(&short_it32), Err(CodecError::Decode(_))));
}
