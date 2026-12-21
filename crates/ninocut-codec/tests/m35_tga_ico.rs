//! M35 codec coverage: TGA (uncompressed/RLE, origins, grayscale, palette)
//! and ICO (embedded PNG and BMP DIB entries, deterministic selection, limits).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, decode_ico, decode_tga, encode_ico, encode_png,
    encode_tga, encode_tga_rle, probe_media,
};

fn tga_header(
    id_length: u8,
    color_map_type: u8,
    image_type: u8,
    color_map_origin: u16,
    color_map_length: u16,
    color_map_depth: u8,
    width: u16,
    height: u16,
    pixel_depth: u8,
    descriptor: u8,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(18);
    bytes.push(id_length);
    bytes.push(color_map_type);
    bytes.push(image_type);
    bytes.extend_from_slice(&color_map_origin.to_le_bytes());
    bytes.extend_from_slice(&color_map_length.to_le_bytes());
    bytes.push(color_map_depth);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.push(pixel_depth);
    bytes.push(descriptor);
    bytes
}

fn varied_frame(width: u32, height: u32, with_alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let alpha = if with_alpha {
                match (x + y) % 4 {
                    0 => 0,
                    1 => 64,
                    2 => 200,
                    _ => 255,
                }
            } else {
                255
            };
            rgba.extend_from_slice(&[
                (x * 37 + y * 11 + 3) as u8,
                (y * 53 + x * 7 + 5) as u8,
                ((x + y) * 29 + 9) as u8,
                alpha,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn opaque_frame(width: u32, height: u32) -> Frame {
    varied_frame(width, height, false)
}

fn true_color_payload(
    frame: &Frame,
    right_origin: bool,
    top_origin: bool,
    with_alpha: bool,
) -> Vec<u8> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let mut out = Vec::new();
    for file_y in 0..height {
        for file_x in 0..width {
            let out_x = if right_origin {
                width - 1 - file_x
            } else {
                file_x
            };
            let out_y = if top_origin {
                file_y
            } else {
                height - 1 - file_y
            };
            let offset = (out_y * width + out_x) * 4;
            let pixel = &frame.rgba()[offset..offset + 4];
            out.push(pixel[2]);
            out.push(pixel[1]);
            out.push(pixel[0]);
            if with_alpha {
                out.push(pixel[3]);
            }
        }
    }
    out
}

#[test]
fn tga_encode_decode_round_trips_alpha_and_is_deterministic() {
    let frame = varied_frame(5, 3, true);
    let first = encode_tga(&frame).expect("encode TGA");
    let second = encode_tga(&frame).expect("encode TGA again");
    assert_eq!(first, second, "TGA encoding must be deterministic");
    assert_eq!(first.len(), 18 + (5 * 3 * 4));
    assert_eq!(first[2], 2, "uncompressed true-color image type");
    assert_eq!(first[16], 32, "non-opaque frames encode as 32-bit BGRA");
    assert_eq!(first[17], 0x28, "top-left origin with 8 alpha bits");
    let decoded = decode_tga(&first).expect("decode TGA");
    assert_eq!(decoded, frame, "32-bit BGRA TGA must preserve RGBA alpha");
    let info = probe_media(&first).expect("probe TGA");
    assert_eq!(info.container, ContainerFormat::Tga);
    assert_eq!(info.width, Some(5));
    assert_eq!(info.height, Some(3));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("tga"));

    let opaque = opaque_frame(3, 2);
    let encoded = encode_tga(&opaque).expect("encode opaque TGA");
    assert_eq!(encoded.len(), 18 + 3 * 2 * 3);
    assert_eq!(encoded[16], 24, "opaque frames encode as 24-bit BGR");
    assert_eq!(encoded[17], 0x20);
    assert_eq!(decode_tga(&encoded).unwrap(), opaque);

    let rle_alpha = encode_tga_rle(&frame).expect("encode RLE TGA");
    let rle_alpha_again = encode_tga_rle(&frame).expect("encode RLE TGA again");
    assert_eq!(rle_alpha, rle_alpha_again, "RLE TGA must be deterministic");
    assert_eq!(rle_alpha[2], 10, "RLE true-color image type");
    assert_eq!(rle_alpha[16], 32);
    assert_eq!(decode_tga(&rle_alpha).unwrap(), frame);
    let rle_opaque = encode_tga_rle(&opaque).expect("encode RLE opaque TGA");
    assert_eq!(rle_opaque[2], 10);
    assert_eq!(rle_opaque[16], 24);
    assert_eq!(decode_tga(&rle_opaque).unwrap(), opaque);

    let single = Frame::new(1, 1, vec![1, 2, 3, 0]).unwrap();
    let encoded = encode_tga(&single).unwrap();
    assert_eq!(decode_tga(&encoded).unwrap(), single);
}

#[test]
fn tga_uncompressed_true_color_24_32_and_orientations() {
    let opaque = opaque_frame(3, 2);
    for origin_bits in [0x00u8, 0x10, 0x20, 0x30] {
        let right = origin_bits & 0x10 != 0;
        let top = origin_bits & 0x20 != 0;
        let payload = true_color_payload(&opaque, right, top, false);
        let mut bytes = tga_header(0, 0, 2, 0, 0, 0, 3, 2, 24, origin_bits);
        bytes.extend_from_slice(&payload);
        assert_eq!(
            decode_tga(&bytes).unwrap(),
            opaque,
            "24-bit orientation descriptor 0x{origin_bits:02x}"
        );

        let alpha = varied_frame(3, 2, true);
        let payload = true_color_payload(&alpha, right, top, true);
        let mut bytes = tga_header(0, 0, 2, 0, 0, 0, 3, 2, 32, origin_bits | 8);
        bytes.extend_from_slice(&payload);
        assert_eq!(
            decode_tga(&bytes).unwrap(),
            alpha,
            "32-bit alpha orientation descriptor 0x{origin_bits:02x}"
        );
    }

    // 32-bit with zero descriptor alpha bits is treated as opaque BGRX.
    let alpha = varied_frame(2, 1, true);
    let payload = true_color_payload(&alpha, false, true, true);
    let mut bytes = tga_header(0, 0, 2, 0, 0, 0, 2, 1, 32, 0x20);
    bytes.extend_from_slice(&payload);
    let decoded = decode_tga(&bytes).unwrap();
    assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

    // 24-bit true-color ignores any alpha bits and stays opaque; image ID is skipped.
    let mut bytes = tga_header(3, 0, 2, 0, 0, 0, 2, 1, 24, 0x20 | 8);
    bytes.extend_from_slice(b"ID!");
    bytes.extend_from_slice(&true_color_payload(&opaque, false, true, false)[0..6]);
    assert!(decode_tga(&bytes)
        .unwrap()
        .rgba()
        .chunks_exact(4)
        .all(|pixel| pixel[3] == 255));
}

#[test]
fn tga_rle_true_color_grayscale_and_palette_decode() {
    // Manual RLE true-color stream: raw 3 pixels, RLE 2 copies, raw 1 pixel.
    let p0 = [1u8, 2, 3];
    let p1 = [10u8, 20, 30];
    let p2 = [40u8, 50, 60];
    let mut rle = tga_header(0, 0, 10, 0, 0, 0, 3, 2, 24, 0x20);
    rle.push(0x02);
    for pixel in [p0, p1, p2] {
        rle.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    rle.push(0x81);
    rle.extend_from_slice(&[p1[2], p1[1], p1[0]]);
    rle.push(0x00);
    rle.extend_from_slice(&[p2[2], p2[1], p2[0]]);
    let decoded = decode_tga(&rle).expect("decode RLE true-color TGA");
    let expected = Frame::new(
        3,
        2,
        vec![
            1, 2, 3, 255, 10, 20, 30, 255, 40, 50, 60, 255, 10, 20, 30, 255, 10, 20, 30, 255,
            40, 50, 60, 255,
        ],
    )
    .unwrap();
    assert_eq!(decoded, expected);

    // Uncompressed 8-bit grayscale top-left and bottom-left row order.
    let mut gray = tga_header(0, 0, 3, 0, 0, 0, 2, 2, 8, 0x20);
    gray.extend_from_slice(&[10, 20, 30, 40]);
    let decoded = decode_tga(&gray).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255, 40, 40, 40, 255]
    );
    let mut gray_bottom = tga_header(0, 0, 3, 0, 0, 0, 2, 2, 8, 0x00);
    gray_bottom.extend_from_slice(&[10, 20, 30, 40]);
    let decoded = decode_tga(&gray_bottom).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[30, 30, 30, 255, 40, 40, 40, 255, 10, 10, 10, 255, 20, 20, 20, 255]
    );

    // RLE grayscale.
    let mut gray_rle = tga_header(0, 0, 11, 0, 0, 0, 2, 2, 8, 0x20);
    gray_rle.push(0x83);
    gray_rle.push(77);
    let decoded = decode_tga(&gray_rle).unwrap();
    assert!(decoded
        .rgba()
        .chunks_exact(4)
        .all(|pixel| pixel == &[77u8, 77, 77, 255][..]));

    // 8-bit palette with non-zero origin and 24-bit entries.
    let mut palette = tga_header(2, 1, 1, 5, 3, 24, 3, 2, 8, 0x20);
    palette.extend_from_slice(b"ID");
    // Entry 5: RGB(30,20,10), entry 6: RGB(60,50,40), entry 7: RGB(90,80,70).
    for entry in [[10u8, 20, 30], [40, 50, 60], [70, 80, 90]] {
        palette.extend_from_slice(&entry);
    }
    palette.extend_from_slice(&[5, 6, 7, 7, 6, 5]);
    let decoded = decode_tga(&palette).expect("decode palette TGA");
    assert_eq!(
        decoded.rgba(),
        &[
            30, 20, 10, 255, 60, 50, 40, 255, 90, 80, 70, 255, 90, 80, 70, 255, 60, 50, 40, 255,
            30, 20, 10, 255,
        ]
    );
    let info = probe_media(&palette).unwrap();
    assert_eq!(info.container, ContainerFormat::Tga);
    assert_eq!((info.width, info.height), (Some(3), Some(2)));

    // RLE color-mapped with 32-bit palette entries preserving alpha.
    let mut palette_rle = tga_header(0, 1, 9, 0, 2, 32, 2, 2, 8, 0x20);
    palette_rle.extend_from_slice(&[10, 20, 30, 0]); // BGRA -> RGBA(30,20,10,0)
    palette_rle.extend_from_slice(&[40, 50, 60, 128]); // BGRA -> RGBA(60,50,40,128)
    palette_rle.push(0x81);
    palette_rle.push(1);
    palette_rle.push(0x01);
    palette_rle.extend_from_slice(&[0, 1]);
    let decoded = decode_tga(&palette_rle).expect("decode RLE palette TGA");
    assert_eq!(
        decoded.rgba(),
        &[
            60, 50, 40, 128, 60, 50, 40, 128, 30, 20, 10, 0, 60, 50, 40, 128,
        ]
    );

    // Palette index below origin and above origin+length are decode errors.
    let mut below = tga_header(0, 1, 1, 5, 2, 24, 1, 1, 8, 0x20);
    below.extend_from_slice(&[0; 6]);
    below.push(4);
    assert!(matches!(decode_tga(&below).unwrap_err(), CodecError::Decode(_)));
    let mut above = tga_header(0, 1, 1, 5, 2, 24, 1, 1, 8, 0x20);
    above.extend_from_slice(&[0; 6]);
    above.push(7);
    assert!(matches!(decode_tga(&above).unwrap_err(), CodecError::Decode(_)));
}

#[test]
fn tga_malformed_truncated_and_limit_errors_are_typed() {
    assert!(matches!(decode_tga(&[]).unwrap_err(), CodecError::Decode(_)));
    assert!(matches!(
        decode_tga(&[0u8; 10]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut good = encode_tga(&opaque_frame(2, 2)).unwrap();
    good.pop();
    assert!(matches!(decode_tga(&good).unwrap_err(), CodecError::Decode(_)));
    assert!(matches!(
        probe_media(&good).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Unsupported image types and depths.
    let unsupported_type = tga_header(0, 0, 4, 0, 0, 0, 2, 2, 24, 0x20);
    assert!(matches!(
        decode_tga(&unsupported_type).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let zero_type = tga_header(0, 0, 0, 0, 0, 0, 2, 2, 24, 0x20);
    assert!(matches!(
        decode_tga(&zero_type).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    for depth in [15u8, 16] {
        let bad_depth = tga_header(0, 0, 2, 0, 0, 0, 1, 1, depth, 0x20);
        assert!(matches!(
            decode_tga(&bad_depth).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
    let gray16 = tga_header(0, 0, 3, 0, 0, 0, 1, 1, 16, 0x20);
    assert!(matches!(
        decode_tga(&gray16).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let palette16_depth = tga_header(0, 1, 1, 0, 1, 16, 1, 1, 8, 0x20);
    assert!(matches!(
        decode_tga(&palette16_depth).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Malformed header/descriptor/map declarations.
    let bad_map_type = tga_header(0, 2, 2, 0, 0, 0, 1, 1, 24, 0x20);
    assert!(matches!(
        decode_tga(&bad_map_type).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mapped_without_map = tga_header(0, 0, 1, 0, 1, 24, 1, 1, 8, 0x20);
    assert!(matches!(
        decode_tga(&mapped_without_map).unwrap_err(),
        CodecError::Decode(_)
    ));
    let truecolor_with_map = tga_header(0, 1, 2, 0, 1, 24, 1, 1, 24, 0x20);
    assert!(matches!(
        decode_tga(&truecolor_with_map).unwrap_err(),
        CodecError::Decode(_)
    ));
    let reserved_descriptor = tga_header(0, 0, 2, 0, 0, 0, 1, 1, 24, 0x60);
    assert!(matches!(
        decode_tga(&reserved_descriptor).unwrap_err(),
        CodecError::Decode(_)
    ));
    let bad_alpha_bits = tga_header(0, 0, 2, 0, 0, 0, 1, 1, 32, 0x29);
    assert!(matches!(
        decode_tga(&bad_alpha_bits).unwrap_err(),
        CodecError::Decode(_)
    ));
    let zero_width = tga_header(0, 0, 2, 0, 0, 0, 0, 1, 24, 0x20);
    assert!(matches!(
        decode_tga(&zero_width).unwrap_err(),
        CodecError::Decode(_)
    ));
    let zero_height = tga_header(0, 0, 2, 0, 0, 0, 1, 0, 24, 0x20);
    assert!(matches!(
        decode_tga(&zero_height).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Truncated palette and truncated/overrunning RLE streams.
    let mut truncated_palette = tga_header(0, 1, 1, 0, 2, 24, 1, 1, 8, 0x20);
    truncated_palette.extend_from_slice(&[0, 0, 0]);
    assert!(matches!(
        decode_tga(&truncated_palette).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut truncated_rle = tga_header(0, 0, 10, 0, 0, 0, 2, 2, 24, 0x20);
    truncated_rle.push(0x83);
    truncated_rle.extend_from_slice(&[1, 2]);
    assert!(matches!(
        decode_tga(&truncated_rle).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut overrun_rle = tga_header(0, 0, 10, 0, 0, 0, 1, 1, 24, 0x20);
    overrun_rle.push(0x81);
    overrun_rle.extend_from_slice(&[1, 2, 3]);
    assert!(matches!(
        decode_tga(&overrun_rle).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Dimension limits.
    let too_wide = tga_header(0, 0, 2, 0, 0, 0, 16_385, 1, 24, 0x20);
    assert!(matches!(
        decode_tga(&too_wide).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let too_many_pixels = tga_header(0, 0, 2, 0, 0, 0, 10_000, 10_000, 24, 0x20);
    assert!(matches!(
        decode_tga(&too_many_pixels).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let oversized = Frame::black(16_385, 1).unwrap();
    assert!(matches!(
        encode_tga(&oversized).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        encode_tga_rle(&oversized).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

// ---------------------------------------------------------------------------
// ICO
// ---------------------------------------------------------------------------

fn assemble_ico(icon_type: u16, entries: &[(u8, u8, u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&icon_type.to_le_bytes());
    bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + entries.len() * 16;
    for (width, height, planes, bit_count, payload) in entries {
        bytes.push(*width);
        bytes.push(*height);
        bytes.push(0);
        bytes.push(0);
        bytes.extend_from_slice(&planes.to_le_bytes());
        bytes.extend_from_slice(&bit_count.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += payload.len();
    }
    for (.., payload) in entries {
        bytes.extend_from_slice(payload);
    }
    bytes
}

fn dib_payload(
    width: u32,
    height: u32,
    bits_per_pixel: u16,
    palette_bgra: &[[u8; 4]],
    xor_rows: &[u8],
    and_rows: Option<&[u8]>,
) -> Vec<u8> {
    let total_height = if and_rows.is_some() { height * 2 } else { height };
    let mut dib = Vec::new();
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(width as i32).to_le_bytes());
    dib.extend_from_slice(&(total_height as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&bits_per_pixel.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&2_835i32.to_le_bytes());
    dib.extend_from_slice(&2_835i32.to_le_bytes());
    dib.extend_from_slice(&(palette_bgra.len() as u32).to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    for entry in palette_bgra {
        dib.extend_from_slice(entry);
    }
    dib.extend_from_slice(xor_rows);
    if let Some(and) = and_rows {
        dib.extend_from_slice(and);
    }
    dib
}

fn solid_frame(width: u32, height: u32, rgba: [u8; 4]) -> Frame {
    Frame::new(width, height, rgba.repeat((width * height) as usize)).unwrap()
}

fn dib_xor_from_frame(frame: &Frame, with_alpha: bool) -> Vec<u8> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let mut out = Vec::new();
    for y in (0..height).rev() {
        for x in 0..width {
            let offset = (y * width + x) * 4;
            let pixel = &frame.rgba()[offset..offset + 4];
            out.push(pixel[2]);
            out.push(pixel[1]);
            out.push(pixel[0]);
            if with_alpha {
                out.push(pixel[3]);
            }
        }
    }
    out
}

#[test]
fn ico_encode_decode_round_trips_png_and_is_deterministic() {
    let frame = varied_frame(7, 5, true);
    let first = encode_ico(&frame).expect("encode ICO");
    let second = encode_ico(&frame).expect("encode ICO again");
    assert_eq!(first, second, "ICO encoding must be deterministic");
    assert_eq!(&first[0..6], &[0, 0, 1, 0, 1, 0]);
    assert_eq!(first[6], 7);
    assert_eq!(first[7], 5);
    assert_eq!(u16::from_le_bytes([first[10], first[11]]), 1, "planes");
    assert_eq!(
        u16::from_le_bytes([first[12], first[13]]),
        32,
        "32-bit PNG entry"
    );
    let offset = u32::from_le_bytes(first[18..22].try_into().unwrap()) as usize;
    assert_eq!(offset, 22);
    assert!(first[offset..].starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
    let decoded = decode_ico(&first).expect("decode ICO");
    assert_eq!(decoded, frame);
    let info = probe_media(&first).expect("probe ICO");
    assert_eq!(info.container, ContainerFormat::Ico);
    assert_eq!(info.width, Some(7));
    assert_eq!(info.height, Some(5));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("ico"));

    // 256x256 is encoded with zero width/height bytes and round-trips.
    let max = solid_frame(256, 256, [10, 20, 30, 200]);
    let encoded = encode_ico(&max).unwrap();
    assert_eq!(encoded[6], 0);
    assert_eq!(encoded[7], 0);
    assert_eq!(decode_ico(&encoded).unwrap(), max);
    let probed = probe_media(&encoded).unwrap();
    assert_eq!((probed.width, probed.height), (Some(256), Some(256)));

    assert!(matches!(
        encode_ico(&Frame::black(257, 1).unwrap()).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        encode_ico(&Frame::black(1, 257).unwrap()).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn ico_decodes_png_and_bmp_dib_entries_with_masks_and_palettes() {
    // 32-bit DIB with per-pixel alpha; rows are stored bottom-up.
    let top = [[10u8, 20, 30, 64], [40, 50, 60, 0]];
    let bottom = [[70u8, 80, 90, 128], [100, 110, 120, 255]];
    let mut xor = Vec::new();
    for row in [bottom, top] {
        for pixel in row {
            xor.extend_from_slice(&pixel);
        }
    }
    let payload = dib_payload(2, 2, 32, &[], &xor, None);
    // Without an AND mask the DIB height is the directory height (32-bit accepted).
    let ico = assemble_ico(1, &[(2, 2, 1, 32, payload)]);
    let expected = Frame::new(
        2,
        2,
        vec![
            30, 20, 10, 64, 60, 50, 40, 0, 90, 80, 70, 128, 120, 110, 100, 255,
        ],
    )
    .unwrap();
    assert_eq!(decode_ico(&ico).expect("decode 32-bit DIB ICO"), expected);

    // Standard 32-bit DIB with height*2 and all-zero alpha falls back to AND mask.
    let mut xor = Vec::new();
    for row in [[[1u8, 2, 3, 0], [4, 5, 6, 0]]] {
        for pixel in row {
            xor.extend_from_slice(&pixel);
        }
    }
    let and_rows = [0x40u8, 0, 0, 0];
    let payload = dib_payload(2, 1, 32, &[], &xor, Some(&and_rows));
    let ico = assemble_ico(1, &[(2, 1, 1, 32, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(decoded.rgba()[0..4], [3, 2, 1, 255]);
    assert_eq!(decoded.rgba()[4..8], [6, 5, 4, 0]);

    // Standard 32-bit DIB with non-zero alpha ignores the AND mask.
    let mut xor = Vec::new();
    for row in [[[1u8, 2, 3, 128], [4, 5, 6, 0]]] {
        for pixel in row {
            xor.extend_from_slice(&pixel);
        }
    }
    let payload = dib_payload(2, 1, 32, &[], &xor, Some(&[0xC0, 0, 0, 0]));
    let ico = assemble_ico(1, &[(2, 1, 1, 32, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(decoded.rgba()[0..4], [3, 2, 1, 128]);
    assert_eq!(decoded.rgba()[4..8], [6, 5, 4, 0]);

    // 24-bit DIB with 4-byte padded rows and AND-mask transparency.
    let mut xor = Vec::new();
    xor.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 0xAA, 0xBB, 0xCC]);
    let and_rows = [0x40u8, 0, 0, 0];
    let payload = dib_payload(3, 1, 24, &[], &xor, Some(&and_rows));
    let ico = assemble_ico(1, &[(3, 1, 1, 24, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[3, 2, 1, 255, 6, 5, 4, 0, 9, 8, 7, 255]
    );

    // 8-bit palette DIB, 2 pixels per padded 4-byte row.
    let palette = [[10, 20, 30, 0], [40, 50, 60, 0]];
    let palette16: Vec<[u8; 4]> = (0..16).map(|_| [0, 0, 0, 0]).collect();
    let payload = dib_payload(2, 1, 8, &palette, &[0, 1, 0, 0], Some(&[0, 0, 0, 0]));
    let ico = assemble_ico(1, &[(2, 1, 1, 8, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(decoded.rgba(), &[30, 20, 10, 255, 60, 50, 40, 255]);

    // 4-bit palette DIB with two nibbles per byte.
    let mut palette4 = palette16.clone();
    palette4[1] = [40, 50, 60, 0];
    palette4[2] = [70, 80, 90, 0];
    let payload = dib_payload(2, 1, 4, &palette4, &[0x12, 0, 0, 0], Some(&[0, 0, 0, 0]));
    let ico = assemble_ico(1, &[(2, 1, 1, 4, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(decoded.rgba(), &[60, 50, 40, 255, 90, 80, 70, 255]);

    // 1-bit palette DIB with MSB-first bits.
    let mut palette1 = vec![[0u8; 4]; 2];
    palette1[1] = [90, 80, 70, 0];
    let payload = dib_payload(3, 1, 1, &palette1, &[0x40, 0, 0, 0], Some(&[0, 0, 0, 0]));
    let ico = assemble_ico(1, &[(3, 1, 1, 1, payload)]);
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(
        decoded.rgba(),
        &[0, 0, 0, 255, 70, 80, 90, 255, 0, 0, 0, 255]
    );
}

#[test]
fn ico_selects_entry_deterministically_by_area_depth_and_index() {
    // Largest area wins: 16x16 PNG entry beats an 8x8 32-bit DIB.
    let small = solid_frame(8, 8, [255, 0, 0, 255]);
    let large = varied_frame(16, 16, true);
    let small_dib = dib_payload(8, 8, 32, &[], &dib_xor_from_frame(&small, true), None);
    let ico = assemble_ico(
        1,
        &[
            (8, 8, 1, 32, small_dib),
            (16, 16, 1, 32, encode_png(&large).unwrap()),
        ],
    );
    assert_eq!(decode_ico(&ico).unwrap(), large);
    let info = probe_media(&ico).unwrap();
    assert_eq!((info.width, info.height), (Some(16), Some(16)));

    // Same area: highest bit depth wins (32-bit DIB over 24-bit DIB).
    let rgb24 = Frame::new(2, 2, vec![1, 2, 3, 255].repeat(4)).unwrap();
    let mut xor24 = Vec::new();
    for _ in 0..2 {
        xor24.extend_from_slice(&[1, 2, 3, 1, 2, 3, 0, 0]);
    }
    let dib24 = dib_payload(2, 2, 24, &[], &xor24, Some(&[0u8; 8]));
    let dib32 = dib_payload(
        2,
        2,
        32,
        &[],
        &dib_xor_from_frame(&varied_frame(2, 2, true), true),
        None,
    );
    let ico = assemble_ico(
        1,
        &[
            (2, 2, 1, 24, dib24.clone()),
            (2, 2, 1, 32, dib32),
        ],
    );
    let decoded = decode_ico(&ico).unwrap();
    assert_eq!(decoded, varied_frame(2, 2, true));
    assert_ne!(decoded, rgb24);

    // Tie on area and depth: lowest directory index wins.
    let first = solid_frame(4, 4, [0, 255, 0, 255]);
    let second = solid_frame(4, 4, [0, 0, 255, 255]);
    let make_dib =
        |frame: &Frame| dib_payload(4, 4, 32, &[], &dib_xor_from_frame(frame, true), None);
    let ico = assemble_ico(
        1,
        &[
            (4, 4, 1, 32, make_dib(&first)),
            (4, 4, 1, 32, make_dib(&second)),
        ],
    );
    assert_eq!(decode_ico(&ico).unwrap(), first);
}

#[test]
fn ico_malformed_truncated_and_limit_errors_are_typed() {
    assert!(matches!(decode_ico(&[]).unwrap_err(), CodecError::Decode(_)));
    assert!(matches!(
        decode_ico(&[0u8, 0, 1, 0]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        probe_media(&[0u8, 0, 1, 0, 1, 0]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let valid_frame = solid_frame(2, 2, [10, 20, 30, 255]);
    let valid = encode_ico(&valid_frame).unwrap();

    let mut bad_reserved = valid.clone();
    bad_reserved[0..2].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(
        decode_ico(&bad_reserved).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut zero_entries = valid.clone();
    zero_entries[4..6].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(
        decode_ico(&zero_entries).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut too_many_entries = valid.clone();
    too_many_entries[4..6].copy_from_slice(&257u16.to_le_bytes());
    assert!(matches!(
        decode_ico(&too_many_entries).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        decode_ico(&valid[..10]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut entry_reserved = valid.clone();
    entry_reserved[6 + 3] = 1;
    assert!(matches!(
        decode_ico(&entry_reserved).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut zero_size = valid.clone();
    zero_size[6 + 8..6 + 12].copy_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        decode_ico(&zero_size).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut overlap = valid.clone();
    overlap[6 + 12..6 + 16].copy_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        decode_ico(&overlap).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut out_of_bounds = valid.clone();
    out_of_bounds[6 + 12..6 + 16].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    assert!(matches!(
        decode_ico(&out_of_bounds).unwrap_err(),
        CodecError::Decode(_)
    ));
    // A directory size that extends past the input is rejected while parsing.
    let mut file_truncated = valid.clone();
    file_truncated.pop();
    assert!(matches!(
        decode_ico(&file_truncated).unwrap_err(),
        CodecError::Decode(_)
    ));
    // An embedded PNG that is itself truncated fails typed decode.
    let mut truncated_png = valid[22..].to_vec();
    truncated_png.truncate(40);
    let ico_truncated_png = assemble_ico(1, &[(2, 2, 1, 32, truncated_png)]);
    assert!(matches!(
        decode_ico(&ico_truncated_png).unwrap_err(),
        CodecError::Decode(_)
    ));

    // CUR (type 2) entries carry hotspot x/y instead of planes/bit count; the
    // shared entry point decodes them and probes container/codec "cur".
    let cur = assemble_ico(2, &[(2, 2, 1, 1, valid[22..].to_vec())]);
    assert_eq!(decode_ico(&cur).expect("decode CUR via ICO entry"), valid_frame);
    let cur_info = probe_media(&cur).expect("probe CUR");
    assert_eq!(cur_info.container, ContainerFormat::Cur);
    assert_eq!(cur_info.video_codec.as_deref(), Some("cur"));
    assert_eq!((cur_info.width, cur_info.height), (Some(2), Some(2)));
    // A CUR hotspot outside the entry image is a typed decode error.
    let bad_cur_hotspot = assemble_ico(2, &[(2, 2, 2, 0, valid[22..].to_vec())]);
    assert!(matches!(
        decode_ico(&bad_cur_hotspot).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Unknown container types remain typed unsupported.
    let cur_type3 = assemble_ico(3, &[(2, 2, 1, 32, valid[22..].to_vec())]);
    assert!(matches!(
        decode_ico(&cur_type3).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Unsupported DIB header size, bit depth, compression, and negative height.
    let mut dib12 = vec![0u8; 40];
    dib12[0..4].copy_from_slice(&12u32.to_le_bytes());
    let ico12 = assemble_ico(1, &[(2, 2, 1, 32, dib12)]);
    assert!(matches!(
        decode_ico(&ico12).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let dib16 = dib_payload(2, 2, 16, &[], &[0u8; 32], Some(&[0u8; 8]));
    let ico16 = assemble_ico(1, &[(2, 2, 1, 16, dib16)]);
    assert!(matches!(
        decode_ico(&ico16).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut compressed = dib_payload(2, 2, 32, &[], &[0u8; 16], None);
    compressed[18..22].copy_from_slice(&1u32.to_le_bytes());
    let ico_compressed = assemble_ico(1, &[(2, 2, 1, 32, compressed)]);
    assert!(matches!(
        decode_ico(&ico_compressed).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut negative_height = dib_payload(2, 2, 32, &[], &[0u8; 16], None);
    negative_height[8..12].copy_from_slice(&(-4i32).to_le_bytes());
    let ico_negative = assemble_ico(1, &[(2, 2, 1, 32, negative_height)]);
    assert!(matches!(
        decode_ico(&ico_negative).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Dimension mismatches and truncated DIB pixel data are decode errors.
    let mut wrong_height = dib_payload(2, 2, 32, &[], &[0u8; 16], None);
    wrong_height[8..12].copy_from_slice(&3i32.to_le_bytes());
    let ico_wrong_height = assemble_ico(1, &[(2, 2, 1, 32, wrong_height)]);
    assert!(matches!(
        decode_ico(&ico_wrong_height).unwrap_err(),
        CodecError::Decode(_)
    ));
    let wrong_width = dib_payload(2, 2, 32, &[], &[0u8; 16], None);
    let ico_wrong_width = assemble_ico(1, &[(1, 2, 1, 32, wrong_width)]);
    assert!(matches!(
        decode_ico(&ico_wrong_width).unwrap_err(),
        CodecError::Decode(_)
    ));
    let truncated_dib = dib_payload(2, 2, 32, &[], &[0u8; 8], None);
    let ico_truncated_dib = assemble_ico(1, &[(2, 2, 1, 32, truncated_dib)]);
    assert!(matches!(
        decode_ico(&ico_truncated_dib).unwrap_err(),
        CodecError::Decode(_)
    ));

    // PNG entry validation: truncated, dimension mismatch, and >256 dimensions.
    let png = encode_png(&valid_frame).unwrap();
    let ico_truncated_png = assemble_ico(1, &[(2, 2, 1, 32, png[..20].to_vec())]);
    assert!(matches!(
        decode_ico(&ico_truncated_png).unwrap_err(),
        CodecError::Decode(_)
    ));
    let ico_mismatch_png = assemble_ico(1, &[(4, 4, 1, 32, png.clone())]);
    assert!(matches!(
        decode_ico(&ico_mismatch_png).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut big_png = Vec::new();
    big_png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    big_png.extend_from_slice(&13u32.to_be_bytes());
    big_png.extend_from_slice(b"IHDR");
    big_png.extend_from_slice(&300u32.to_be_bytes());
    big_png.extend_from_slice(&300u32.to_be_bytes());
    big_png.extend_from_slice(&[0u8; 13]);
    let ico_big_png = assemble_ico(1, &[(0, 0, 1, 32, big_png)]);
    assert!(matches!(
        decode_ico(&ico_big_png).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}
