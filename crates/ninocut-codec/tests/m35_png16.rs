//! M35 codec coverage: bounded 16-bit PNG decode/encode, linear HdrFrame
//! conversion, color types, interlacing, limits, and typed errors.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, HdrFrame, MAX_PNG_DIMENSION, MAX_PNG_INPUT_BYTES,
    MAX_PNG_INTERMEDIATE_BYTES, MAX_PNG_OUTPUT_BYTES, MAX_PNG_PIXELS, Png16Frame,
    decode_png, decode_png16, decode_png_hdr, encode_png, encode_png16, encode_png_hdr,
    hdr_to_frame, probe_media,
};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const ADAM7: [(u32, u32, u32, u32); 7] = [
    (0, 0, 8, 8),
    (4, 0, 8, 8),
    (0, 4, 4, 8),
    (2, 0, 4, 4),
    (0, 2, 2, 4),
    (1, 0, 2, 2),
    (0, 1, 1, 2),
];

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut offset = 0usize;
    loop {
        let remaining = data.len() - offset;
        let chunk_len = remaining.min(65_535);
        let final_block = offset + chunk_len == data.len();
        out.push(u8::from(final_block));
        let len = chunk_len as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + chunk_len]);
        offset += chunk_len;
        if final_block {
            break;
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn build_png_from_raw(
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
    interlace: bool,
    raw: &[u8],
    extra_chunks: &[(&[u8; 4], Vec<u8>)],
) -> Vec<u8> {
    let mut out = PNG_MAGIC.to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(bit_depth);
    ihdr.push(color_type);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(u8::from(interlace));
    push_chunk(&mut out, b"IHDR", &ihdr);
    for (kind, data) in extra_chunks {
        push_chunk(&mut out, *kind, data);
    }
    push_chunk(&mut out, b"IDAT", &zlib_stored(raw));
    push_chunk(&mut out, b"IEND", &[]);
    out
}

fn png_scanlines(
    width: u32,
    height: u32,
    interlace: bool,
    mut pixel: impl FnMut(u32, u32) -> Vec<u8>,
) -> Vec<u8> {
    let single = [(0u32, 0u32, 1u32, 1u32)];
    let passes: &[(u32, u32, u32, u32)] = if interlace { &ADAM7 } else { &single };
    let mut raw = Vec::new();
    for &(x0, y0, dx, dy) in passes {
        if width <= x0 || height <= y0 {
            continue;
        }
        let pass_width = (width - x0).div_ceil(dx);
        let pass_height = (height - y0).div_ceil(dy);
        for py in 0..pass_height {
            let y = y0 + py * dy;
            raw.push(0);
            for px in 0..pass_width {
                let x = x0 + px * dx;
                raw.extend_from_slice(&pixel(x, y));
            }
        }
    }
    raw
}

fn png_scanlines_packed(
    width: u32,
    height: u32,
    bit_depth: u8,
    interlace: bool,
    mut sample: impl FnMut(u32, u32) -> u8,
) -> Vec<u8> {
    let single = [(0u32, 0u32, 1u32, 1u32)];
    let passes: &[(u32, u32, u32, u32)] = if interlace { &ADAM7 } else { &single };
    let mask = ((1u16 << bit_depth) - 1) as u8;
    let mut raw = Vec::new();
    for &(x0, y0, dx, dy) in passes {
        if width <= x0 || height <= y0 {
            continue;
        }
        let pass_width = (width - x0).div_ceil(dx);
        let pass_height = (height - y0).div_ceil(dy);
        for py in 0..pass_height {
            let y = y0 + py * dy;
            raw.push(0);
            let mut byte = 0u8;
            let mut bits = 0u8;
            for px in 0..pass_width {
                let x = x0 + px * dx;
                let value = sample(x, y) & mask;
                byte |= value << (8 - bit_depth - bits);
                bits += bit_depth;
                if bits == 8 {
                    raw.push(byte);
                    byte = 0;
                    bits = 0;
                }
            }
            if bits > 0 {
                raw.push(byte);
            }
        }
    }
    raw
}

fn header_only_png(width: u32, height: u32, bit_depth: u8, color_type: u8) -> Vec<u8> {
    build_png_from_raw(width, height, bit_depth, color_type, false, &[0u8], &[])
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn sample_rgba16(width: u32, height: u32) -> Vec<u16> {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let alpha_index = (index as usize) % 6;
            pixels.extend_from_slice(&[
                ((index * 1237 + 3) % 65536) as u16,
                ((index * 2347 + 17) % 65536) as u16,
                ((index * 3571 + 101) % 65536) as u16,
                [0u16, 1, 12_345, 32_768, 65_534, 65_535][alpha_index],
            ]);
        }
    }
    pixels
}

fn gray16_value(x: u32, y: u32) -> u16 {
    match (x, y) {
        (0, 0) => 0,
        (4, 2) => 65_535,
        _ => ((x * 4100 + y * 137) % 65536) as u16,
    }
}

fn ga16_value(x: u32, y: u32) -> (u16, u16) {
    let gray = gray16_value(x, y);
    let alpha = match (x + y) % 3 {
        0 => 0,
        1 => 32_768,
        _ => 65_535,
    };
    (gray, alpha)
}

fn rgb16_value(x: u32, y: u32) -> [u16; 3] {
    [
        ((x * 5000 + y * 77) % 65536) as u16,
        ((x * 123 + y * 7000) % 65536) as u16,
        ((x * 3000 + y * 3000 + 12) % 65536) as u16,
    ]
}

fn assert_unsupported(result: Result<impl std::fmt::Debug, CodecError>) {
    match result {
        Err(CodecError::Unsupported(message)) => {
            assert!(!message.is_empty(), "unsupported error must carry a message");
        }
        other => panic!("expected CodecError::Unsupported, got {other:?}"),
    }
}

fn assert_decode_error(result: Result<impl std::fmt::Debug, CodecError>) {
    match result {
        Err(CodecError::Decode(message)) => {
            assert!(!message.is_empty(), "decode error must carry a message");
        }
        other => panic!("expected CodecError::Decode, got {other:?}"),
    }
}

fn assert_linear(actual: f32, expected: f32, tolerance: f32, context: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: expected {expected}, got {actual}"
    );
}

fn expected_srgb16_to_linear(value: u16) -> f32 {
    let encoded = f64::from(value) / 65535.0;
    let linear = if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    };
    linear as f32
}

fn expected_linear_to_srgb16(value: f32) -> u16 {
    let linear = f64::from(value);
    let encoded = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 65535.0).round() as u16
}

#[test]
fn png16_round_trip_rgba_is_deterministic_and_probed() {
    let width = 5u32;
    let height = 3u32;
    let pixels = sample_rgba16(width, height);
    let frame = Png16Frame::new(width, height, pixels).unwrap();
    let first = encode_png16(&frame).expect("encode 16-bit PNG");
    let second = encode_png16(&frame).expect("encode 16-bit PNG again");
    assert_eq!(first, second, "16-bit PNG encode must be deterministic");
    assert_eq!(&first[0..8], &PNG_MAGIC);
    assert_eq!(&first[12..16], b"IHDR");
    assert_eq!(first[24], 16, "IHDR bit depth");
    assert_eq!(first[25], 6, "IHDR color type RGBA");
    assert_eq!(first[28], 0, "IHDR interlace method");

    let decoded = decode_png16(&first).expect("decode 16-bit PNG");
    assert_eq!(decoded, frame);
    assert_eq!((decoded.width(), decoded.height()), (width, height));
    assert_eq!(decoded.pixels().len(), (width * height * 4) as usize);

    // decode_png keeps its unchanged RGBA8 normalization contract: 16-bit
    // samples are stripped to their high byte (not rounded).
    let rgba8 = decode_png(&first).expect("decode 16-bit PNG as RGBA8");
    assert_eq!((rgba8.width(), rgba8.height()), (width, height));
    let expected_rgba8: Vec<u8> = frame
        .pixels()
        .iter()
        .map(|sample| (sample >> 8) as u8)
        .collect();
    assert_eq!(rgba8.rgba(), expected_rgba8.as_slice());

    let probed = probe_media(&first).expect("probe 16-bit PNG");
    assert_eq!(probed.container, ContainerFormat::Png);
    assert_eq!(probed.width, Some(width));
    assert_eq!(probed.height, Some(height));
    assert!(probed.has_video);
    assert!(!probed.has_audio);
    assert_eq!(probed.video_codec.as_deref(), Some("png"));
    assert_eq!(probed.image_bits_per_channel, Some(16));
    assert_eq!(probed.image_color_type.as_deref(), Some("rgba"));

    // Existing 8-bit encode/decode behavior is unchanged.
    let frame8 = Frame::new(
        3,
        2,
        vec![10, 20, 30, 255, 40, 50, 60, 128, 0, 0, 0, 0, 255, 255, 255, 255, 1, 2, 3, 4, 9, 8, 7, 6],
    )
    .unwrap();
    let png8_a = encode_png(&frame8).unwrap();
    let png8_b = encode_png(&frame8).unwrap();
    assert_eq!(png8_a, png8_b);
    assert_eq!(png8_a[24], 8);
    assert_eq!(png8_a[25], 6);
    assert_eq!(decode_png(&png8_a).unwrap(), frame8);
    let probed8 = probe_media(&png8_a).unwrap();
    assert_eq!(probed8.image_bits_per_channel, Some(8));
    assert_eq!(probed8.image_color_type.as_deref(), Some("rgba"));

    assert_eq!(
        (
            MAX_PNG_DIMENSION,
            MAX_PNG_PIXELS,
            MAX_PNG_INPUT_BYTES,
            MAX_PNG_OUTPUT_BYTES,
            MAX_PNG_INTERMEDIATE_BYTES,
        ),
        (
            16_384,
            64 * 1024 * 1024,
            256 * 1024 * 1024,
            256 * 1024 * 1024,
            64 * 1024 * 1024,
        )
    );
}

#[test]
fn png16_decodes_gray_ga_rgb_rgba_interlaced_and_non_interlaced() {
    let width = 5u32;
    let height = 3u32;
    let extra_chunks: Vec<(&[u8; 4], Vec<u8>)> = vec![(b"sRGB", vec![0])];
    for interlace in [false, true] {
        // 16-bit grayscale: expands to R=G=B with opaque alpha.
        let raw_gray = png_scanlines(width, height, interlace, |x, y| {
            gray16_value(x, y).to_be_bytes().to_vec()
        });
        let png_gray = build_png_from_raw(width, height, 16, 0, interlace, &raw_gray, &[]);
        let decoded = decode_png16(&png_gray).expect("decode 16-bit grayscale");
        let expected: Vec<u16> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let value = gray16_value(x, y);
                [value, value, value, 65_535]
            })
            .collect();
        assert_eq!(decoded.pixels(), expected.as_slice());
        assert_eq!(&decode_png(&png_gray).unwrap().rgba()[0..4], &[0, 0, 0, 255]);

        // 16-bit grayscale+alpha preserves straight alpha.
        let raw_ga = png_scanlines(width, height, interlace, |x, y| {
            let (gray, alpha) = ga16_value(x, y);
            let mut bytes = gray.to_be_bytes().to_vec();
            bytes.extend_from_slice(&alpha.to_be_bytes());
            bytes
        });
        let png_ga = build_png_from_raw(width, height, 16, 4, interlace, &raw_ga, &[]);
        let decoded = decode_png16(&png_ga).expect("decode 16-bit grayscale+alpha");
        let expected: Vec<u16> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let (gray, alpha) = ga16_value(x, y);
                [gray, gray, gray, alpha]
            })
            .collect();
        assert_eq!(decoded.pixels(), expected.as_slice());

        // 16-bit RGB: opaque alpha and sRGB profile chunk is not applied.
        let raw_rgb = png_scanlines(width, height, interlace, |x, y| {
            let [red, green, blue] = rgb16_value(x, y);
            let mut bytes = red.to_be_bytes().to_vec();
            bytes.extend_from_slice(&green.to_be_bytes());
            bytes.extend_from_slice(&blue.to_be_bytes());
            bytes
        });
        let png_rgb = build_png_from_raw(
            width,
            height,
            16,
            2,
            interlace,
            &raw_rgb,
            &extra_chunks,
        );
        let decoded = decode_png16(&png_rgb).expect("decode 16-bit RGB");
        let expected: Vec<u16> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [red, green, blue] = rgb16_value(x, y);
                [red, green, blue, 65_535]
            })
            .collect();
        assert_eq!(decoded.pixels(), expected.as_slice());

        // 16-bit RGBA: exact sample + straight alpha preservation.
        let rgba_samples = sample_rgba16(width, height);
        let raw_rgba = png_scanlines(width, height, interlace, |x, y| {
            let base = ((y * width + x) * 4) as usize;
            let mut bytes = Vec::with_capacity(8);
            for sample in &rgba_samples[base..base + 4] {
                bytes.extend_from_slice(&sample.to_be_bytes());
            }
            bytes
        });
        let png_rgba = build_png_from_raw(width, height, 16, 6, interlace, &raw_rgba, &[]);
        let decoded = decode_png16(&png_rgba).expect("decode 16-bit RGBA");
        assert_eq!(decoded.pixels(), rgba_samples.as_slice());
    }
}

#[test]
fn png_hdr_conversion_round_trips_precision_and_clamps() {
    // Fixed 16-bit samples to linear -> sRGB HDR conversion (3x1).
    let samples: Vec<u16> = vec![
        0, 0, 0, 0, // transparent black
        65_535, 32_896, 8_224, 32_768, // opaque sRGB values
        257, 32_896, 65_535, 65_535, // alpha 1
    ];
    let source = Png16Frame::new(3, 1, samples.clone()).unwrap();
    let png16 = encode_png16(&source).unwrap();
    let hdr = decode_png_hdr(&png16).expect("decode 16-bit PNG to linear HDR");
    assert_eq!((hdr.width(), hdr.height()), (3, 1));
    assert_eq!(hdr.pixels().len(), 12);
    for (index, sample) in samples.iter().enumerate() {
        let channel = index % 4;
        let expected = if channel == 3 {
            f32::from(*sample) / 65535.0
        } else {
            expected_srgb16_to_linear(*sample)
        };
        let actual = hdr.pixels()[index];
        assert_linear(actual, expected, 2.0e-5, &format!("channel {index}"));
    }
    // Native hdr_to_frame round trip stays within one 8-bit step of the high byte.
    let rgba8 = hdr_to_frame(&hdr).expect("HDR to RGBA8");
    for (index, sample) in samples.iter().enumerate() {
        let channel = index % 4;
        let expected8 = if channel == 3 {
            (((f64::from(*sample) / 65535.0) * 255.0).round()) as u8
        } else {
            (((f64::from(*sample) / 65535.0) * 255.0).round()) as u8
        };
        assert!(rgba8.rgba()[index].abs_diff(expected8) <= 1);
    }

    // Linear HdrFrame -> 16-bit sRGB PNG: clamp out-of-range/NaN, linear alpha.
    let linear_pixels: Vec<f32> = vec![
        0.0, 0.0, 0.0, 0.0, // 0 -> 0
        1.0, 0.5, 0.214_041_14, 0.5, // 1.0 -> 65535, mid OETF, alpha 32768
        -1.0, f32::NAN, 1.5, -0.5, // clamped to 0/0/65535/0
        f32::INFINITY, f32::NEG_INFINITY, f32::MIN_POSITIVE, 1.5, // inf->65535, neg inf->0, ~0, alpha->65535
    ];
    let hdr_src = HdrFrame::new(4, 1, linear_pixels.clone()).unwrap();
    let encoded = encode_png_hdr(&hdr_src).expect("encode HDR as 16-bit PNG");
    let encoded_again = encode_png_hdr(&hdr_src).unwrap();
    assert_eq!(encoded, encoded_again, "HDR PNG encode must be deterministic");
    assert_eq!(encoded[24], 16);
    assert_eq!(encoded[25], 6);
    let decoded16 = decode_png16(&encoded).expect("decode encoded HDR PNG");
    assert_eq!(decoded16.pixels().len(), 16);
    // Pixel 0: exact black transparent.
    assert_eq!(&decoded16.pixels()[0..4], &[0, 0, 0, 0]);
    // Pixel 1: in-range linear values converted with sRGB OETF (+/- 1 LSB).
    let pixel1 = &decoded16.pixels()[4..8];
    assert_eq!(pixel1[0], 65_535);
    assert!(pixel1[1].abs_diff(expected_linear_to_srgb16(0.5)) <= 1, "{pixel1:?}");
    assert!(
        pixel1[2].abs_diff(expected_linear_to_srgb16(0.214_041_14)) <= 1,
        "{pixel1:?}"
    );
    assert_eq!(pixel1[3], 32_768);
    // Pixel 2: NaN/negative/above-one clamping.
    assert_eq!(&decoded16.pixels()[8..12], &[0, 0, 65_535, 0]);
    // Pixel 3: +inf -> 65535, -inf -> 0, tiny positive -> 0, alpha > 1 clamps.
    assert_eq!(&decoded16.pixels()[12..16], &[65_535, 0, 0, 65_535]);

    // Decode the encoded HdrFrame back to linear and check clamp/precision.
    let decoded_hdr = decode_png_hdr(&encoded).unwrap();
    let expected_linear = [
        0.0, 0.0, 0.0, 0.0,
        1.0, 0.5, 0.214_041_14, 32_768.0 / 65535.0,
        0.0, 0.0, 1.0, 0.0,
        1.0, 0.0, 0.0, 1.0,
    ];
    for (index, expected) in expected_linear.iter().enumerate() {
        assert_linear(
            decoded_hdr.pixels()[index],
            *expected,
            3.0e-4,
            &format!("linear round trip channel {index}"),
        );
    }
}

#[test]
fn png16_rejects_unsupported_depths_indexed_and_malformed_input() {
    let width = 2u32;
    let height = 1u32;
    // 8-bit RGBA and RGB are valid PNGs but unsupported by the 16-bit APIs.
    let rgba8 = encode_png(&Frame::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap()).unwrap();
    assert_unsupported(decode_png16(&rgba8));
    assert_unsupported(decode_png_hdr(&rgba8));

    let raw_rgb8 = png_scanlines(width, height, false, |_x, _y| vec![10, 20, 30]);
    let rgb8 = build_png_from_raw(width, height, 8, 2, false, &raw_rgb8, &[]);
    assert_unsupported(decode_png16(&rgb8));
    assert_eq!(&decode_png(&rgb8).unwrap().rgba()[0..4], &[10, 20, 30, 255]);

    // Sub-8-bit grayscale (1/2/4-bit) and indexed 8-bit PNGs return unsupported
    // from the 16-bit decoder while decode_png still expands them.
    for bit_depth in [1u8, 2, 4] {
        let raw = png_scanlines_packed(width, height, bit_depth, false, |x, _y| {
            if x == 0 { 0 } else { ((1u16 << bit_depth) - 1) as u8 }
        });
        let gray = build_png_from_raw(width, height, bit_depth, 0, false, &raw, &[]);
        assert_unsupported(decode_png16(&gray));
        assert_unsupported(decode_png_hdr(&gray));
        let decoded = decode_png(&gray).expect("8-bit normalization handles low bit depth");
        assert_eq!((decoded.width(), decoded.height()), (width, height));
        let probed = probe_media(&gray).unwrap();
        assert_eq!(probed.image_bits_per_channel, Some(bit_depth));
        assert_eq!(probed.image_color_type.as_deref(), Some("grayscale"));
    }
    let raw_indexed = png_scanlines(width, height, false, |x, _y| vec![x as u8]);
    let indexed = build_png_from_raw(
        width,
        height,
        8,
        3,
        false,
        &raw_indexed,
        &[(&b"PLTE", vec![255, 0, 0, 0, 255, 0])],
    );
    assert_unsupported(decode_png16(&indexed));
    let expanded = decode_png(&indexed).expect("decode indexed PNG as RGBA8");
    assert_eq!(expanded.rgba(), &[255, 0, 0, 255, 0, 255, 0, 255]);
    let probed = probe_media(&indexed).unwrap();
    assert_eq!(probed.image_bits_per_channel, Some(8));
    assert_eq!(probed.image_color_type.as_deref(), Some("indexed"));

    // Malformed and truncated input returns typed decode errors.
    for malformed in [
        &b""[..],
        &b"not a png"[..],
        &PNG_MAGIC[..],
        &b"\x89PNG\r\n\x1a\n\0\0\0\rBAD!"[..],
    ] {
        assert_decode_error(decode_png16(malformed));
        assert_decode_error(decode_png(malformed));
    }
    let valid = encode_png16(&Png16Frame::new(3, 2, vec![1000; 24]).unwrap()).unwrap();
    for cut in [8usize, 20, 33, valid.len() / 2, valid.len() - 5] {
        assert_decode_error(decode_png16(&valid[..cut]));
        assert_decode_error(decode_png(&valid[..cut]));
    }
    let mut bad_crc = valid.clone();
    let idat = find_subslice(&bad_crc, b"IDAT").expect("IDAT chunk");
    bad_crc[idat + 5] ^= 0xFF;
    assert_decode_error(decode_png16(&bad_crc));
    assert_decode_error(decode_png(&bad_crc));
    let mut zero_width = valid.clone();
    zero_width[16..20].copy_from_slice(&0u32.to_be_bytes());
    assert_decode_error(decode_png16(&zero_width));
    let mut invalid_depth = valid.clone();
    invalid_depth[24] = 1;
    invalid_depth[25] = 2;
    assert_decode_error(decode_png16(&invalid_depth));
    let mut bad_interlace = valid.clone();
    bad_interlace[28] = 7;
    assert_decode_error(decode_png16(&bad_interlace));
    assert_decode_error(probe_media(&bad_interlace));
    assert_decode_error(probe_media(b"\x89PNG\r\n\x1a\n\0\0\0\rNOPE"));
}

#[test]
fn png16_limits_and_encode_bounds_are_typed() {
    // Side limit (16385 > 16,384) rejected before allocation.
    let side_too_wide = header_only_png(MAX_PNG_DIMENSION + 1, 1, 16, 6);
    let error = decode_png16(&side_too_wide).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)), "{error:?}");
    assert!(error.to_string().contains("side limit"), "{error}");
    assert_unsupported(decode_png(&side_too_wide));

    // Pixel limit (16,384 * 4,097 > 64 Mi pixels).
    let too_many_pixels = header_only_png(MAX_PNG_DIMENSION, 4097, 16, 6);
    let error = decode_png16(&too_many_pixels).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)), "{error:?}");
    assert!(error.to_string().contains("pixel limit"), "{error}");

    // RGBA16 output > 256 MiB: 16,384 * 2,049 * 8 bytes > 256 MiB.
    let rgba16_overflow = header_only_png(MAX_PNG_DIMENSION, 2049, 16, 6);
    let error = decode_png16(&rgba16_overflow).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)), "{error:?}");
    assert!(error.to_string().contains("RGBA16 output"), "{error}");

    // Linear HDR output > 256 MiB: 16,384 * 1,025 * 16 bytes > 256 MiB,
    // even though the RGBA16 representation fits.
    let hdr_overflow = header_only_png(MAX_PNG_DIMENSION, 1025, 16, 6);
    let error = decode_png_hdr(&hdr_overflow).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)), "{error:?}");
    assert!(error.to_string().contains("linear HDR output"), "{error}");

    // Png16Frame validation and encode bounds.
    assert!(matches!(
        Png16Frame::new(0, 1, Vec::new()),
        Err(CodecError::InvalidFrame(_))
    ));
    assert!(matches!(
        Png16Frame::new(1, 1, vec![0; 3]),
        Err(CodecError::InvalidFrame(_))
    ));
    let oversized16 = Png16Frame::new(
        MAX_PNG_DIMENSION + 1,
        1,
        vec![0u16; (MAX_PNG_DIMENSION as usize + 1) * 4],
    )
    .unwrap();
    assert_unsupported(encode_png16(&oversized16));
    let oversized_hdr =
        HdrFrame::new(MAX_PNG_DIMENSION + 1, 1, vec![0.0f32; (MAX_PNG_DIMENSION as usize + 1) * 4])
            .unwrap();
    assert_unsupported(encode_png_hdr(&oversized_hdr));
    let oversized_frame = Frame::new(
        MAX_PNG_DIMENSION + 1,
        1,
        vec![0u8; (MAX_PNG_DIMENSION as usize + 1) * 4],
    )
    .unwrap();
    assert_unsupported(encode_png(&oversized_frame));

    // Wide-but-small HDR working bound is reached before decoding pixels.
    let hdr_working_overflow = header_only_png(4096, 4097, 16, 6);
    assert_unsupported(decode_png_hdr(&hdr_working_overflow));
}
