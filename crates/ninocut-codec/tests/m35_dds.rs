//! M35 DDS codec coverage: strict header validation, uncompressed bitmask
//! formats, DXT1/DXT3/DXT5/ATI2 block decoding, DX10 formats, encode round-trip
//! determinism, alpha handling, probe metadata, and malformed/unsupported
//! rejection with resource bounds.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_DDS_DIMENSION, MAX_DDS_INPUT_BYTES,
    MAX_DDS_OUTPUT_BYTES, MAX_DDS_PIXELS, decode_dds, encode_dds, probe_media,
};

const OFF_FLAGS: usize = 8;
const OFF_HEIGHT: usize = 12;
const OFF_WIDTH: usize = 16;
const OFF_PITCH: usize = 20;
const OFF_DEPTH: usize = 24;
const OFF_MIPS: usize = 28;
const OFF_RESERVED1: usize = 32;
const OFF_PF_SIZE: usize = 76;
const OFF_PF_FLAGS: usize = 80;
const OFF_FOURCC: usize = 84;
const OFF_BIT_COUNT: usize = 88;
const OFF_R_MASK: usize = 92;
const OFF_G_MASK: usize = 96;
const OFF_B_MASK: usize = 100;
const OFF_A_MASK: usize = 104;
const OFF_CAPS: usize = 108;
const OFF_CAPS2: usize = 112;
const OFF_CAPS3: usize = 116;
const OFF_CAPS4: usize = 120;
const OFF_RESERVED2: usize = 124;

const DDPF_ALPHAPIXELS: u32 = 0x1;
const DDPF_ALPHA: u32 = 0x2;
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;
const DDPF_YUV: u32 = 0x200;
const DDPF_LUMINANCE: u32 = 0x2_0000;
const DDSD_PITCH: u32 = 0x8;
const DDSD_MIPMAPCOUNT: u32 = 0x2_0000;
const DDSD_LINEARSIZE: u32 = 0x8_0000;
const DDSD_DEPTH: u32 = 0x80_0000;

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn base_header(
    width: u32,
    height: u32,
    pf_flags: u32,
    fourcc: u32,
    bit_count: u32,
    masks: [u32; 4],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(b"DDS ");
    push_u32(&mut out, 124);
    push_u32(&mut out, 0x0000_1007);
    push_u32(&mut out, height);
    push_u32(&mut out, width);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 1);
    for _ in 0..11 {
        push_u32(&mut out, 0);
    }
    push_u32(&mut out, 32);
    push_u32(&mut out, pf_flags);
    push_u32(&mut out, fourcc);
    push_u32(&mut out, bit_count);
    for mask in masks {
        push_u32(&mut out, mask);
    }
    push_u32(&mut out, 0x1000);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    assert_eq!(out.len(), 128);
    out
}

fn legacy_dds(
    width: u32,
    height: u32,
    pf_flags: u32,
    fourcc: u32,
    bit_count: u32,
    masks: [u32; 4],
    data: &[u8],
) -> Vec<u8> {
    let mut out = base_header(width, height, pf_flags, fourcc, bit_count, masks);
    out.extend_from_slice(data);
    out
}

fn dx10_dds(
    width: u32,
    height: u32,
    dxgi_format: u32,
    resource_dimension: u32,
    misc_flag: u32,
    array_size: u32,
    misc_flags2: u32,
    data: &[u8],
) -> Vec<u8> {
    let mut out = base_header(
        width,
        height,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DX10"),
        0,
        [0; 4],
    );
    push_u32(&mut out, dxgi_format);
    push_u32(&mut out, resource_dimension);
    push_u32(&mut out, misc_flag);
    push_u32(&mut out, array_size);
    push_u32(&mut out, misc_flags2);
    out.extend_from_slice(data);
    out
}

fn expect_decode<T>(result: Result<T, CodecError>, fragment: &str) {
    match result {
        Err(CodecError::Decode(message)) => assert!(
            message.to_lowercase().contains(fragment),
            "decode error {message:?} does not contain {fragment:?}"
        ),
        Err(other) => panic!("expected decode error, got {other:?}"),
        Ok(_) => panic!("expected decode error, got success"),
    }
}

fn expect_unsupported<T>(result: Result<T, CodecError>, fragment: &str) {
    match result {
        Err(CodecError::Unsupported(message)) => assert!(
            message.to_lowercase().contains(fragment),
            "unsupported error {message:?} does not contain {fragment:?}"
        ),
        Err(other) => panic!("expected unsupported error, got {other:?}"),
        Ok(_) => panic!("expected unsupported error, got success"),
    }
}

fn bc1_block(color0: u16, color1: u16, indices: &[u8; 16]) -> Vec<u8> {
    let mut bits = 0u32;
    for (index, selector) in indices.iter().enumerate() {
        bits |= u32::from(*selector & 0x3) << (2 * index as u32);
    }
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&color0.to_le_bytes());
    out.extend_from_slice(&color1.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out
}

fn bc4_block(alpha0: u8, alpha1: u8, indices: &[u8; 16]) -> Vec<u8> {
    let mut bits = 0u64;
    for (index, selector) in indices.iter().enumerate() {
        bits |= u64::from(*selector & 0x7) << (3 * index as u32);
    }
    let mut out = Vec::with_capacity(8);
    out.push(alpha0);
    out.push(alpha1);
    out.extend_from_slice(&bits.to_le_bytes()[..6]);
    out
}

fn dxt3_block(alphas: &[u8; 16], color: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    let mut packed = [0u8; 8];
    for (index, alpha) in alphas.iter().enumerate() {
        let nibble = alpha & 0x0F;
        if index % 2 == 0 {
            packed[index / 2] |= nibble;
        } else {
            packed[index / 2] |= nibble << 4;
        }
    }
    out.extend_from_slice(&packed);
    out.extend_from_slice(color);
    out
}

fn from_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "hex string must have even length");
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex"))
        .collect()
}

fn varied_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let alpha = match (x + y) % 4 {
                0 => 0,
                1 => 64,
                2 => 200,
                _ => 255,
            };
            rgba.extend_from_slice(&[
                (x * 31 + y * 17 + 3) as u8,
                (y * 47 + x * 13 + 5) as u8,
                ((x + y) * 29 + 9) as u8,
                alpha,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

#[test]
fn dds_encode_decode_round_trips_alpha_and_is_deterministic() {
    assert_eq!(MAX_DDS_DIMENSION, 16_384);
    assert_eq!(MAX_DDS_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_DDS_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_DDS_OUTPUT_BYTES, 256 * 1024 * 1024);

    let frame = varied_frame(5, 3);
    let first = encode_dds(&frame).expect("encode DDS");
    let second = encode_dds(&frame).expect("encode DDS again");
    assert_eq!(first, second, "DDS encoding must be deterministic");
    assert_eq!(first.len(), 128 + 5 * 3 * 4);
    assert_eq!(&first[0..4], b"DDS ");
    assert_eq!(u32::from_le_bytes(first[4..8].try_into().unwrap()), 124);
    let flags = u32::from_le_bytes(first[OFF_FLAGS..OFF_FLAGS + 4].try_into().unwrap());
    assert_eq!(flags & 0x0000_100F, 0x0000_100F);
    assert_eq!(
        u32::from_le_bytes(first[OFF_HEIGHT..OFF_HEIGHT + 4].try_into().unwrap()),
        3
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_WIDTH..OFF_WIDTH + 4].try_into().unwrap()),
        5
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_PITCH..OFF_PITCH + 4].try_into().unwrap()),
        20
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_MIPS..OFF_MIPS + 4].try_into().unwrap()),
        1
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_PF_SIZE..OFF_PF_SIZE + 4].try_into().unwrap()),
        32
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_PF_FLAGS..OFF_PF_FLAGS + 4].try_into().unwrap()),
        DDPF_RGB | DDPF_ALPHAPIXELS
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_FOURCC..OFF_FOURCC + 4].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_BIT_COUNT..OFF_BIT_COUNT + 4].try_into().unwrap()),
        32
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_R_MASK..OFF_R_MASK + 4].try_into().unwrap()),
        0x00FF_0000
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_G_MASK..OFF_G_MASK + 4].try_into().unwrap()),
        0x0000_FF00
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_B_MASK..OFF_B_MASK + 4].try_into().unwrap()),
        0x0000_00FF
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_A_MASK..OFF_A_MASK + 4].try_into().unwrap()),
        0xFF00_0000
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_CAPS..OFF_CAPS + 4].try_into().unwrap()),
        0x1000
    );
    // First pixel is BGRA ordered in the data.
    let pixel = &frame.rgba()[0..4];
    assert_eq!(&first[128..132], &[pixel[2], pixel[1], pixel[0], pixel[3]]);

    let decoded = decode_dds(&first).expect("decode DDS");
    assert_eq!(decoded, frame, "A8R8G8B8 DDS must preserve straight alpha exactly");
    let info = probe_media(&first).expect("probe DDS");
    assert_eq!(info.container, ContainerFormat::Dds);
    assert_eq!(info.width, Some(5));
    assert_eq!(info.height, Some(3));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("dds"));
    assert_eq!(info.video_bits_per_pixel, Some(32));
    assert_eq!(info.video_pixel_format.as_deref(), Some("A8R8G8B8"));

    let single = Frame::new(1, 1, vec![1, 2, 3, 0]).unwrap();
    let encoded = encode_dds(&single).unwrap();
    assert_eq!(encoded.len(), 132);
    assert_eq!(decode_dds(&encoded).unwrap(), single);
}

#[test]
fn dds_decodes_uncompressed_mask_formats() {
    // A8R8G8B8: BGRA bytes.
    let bgra = legacy_dds(
        2,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        &[30, 20, 10, 40, 1, 2, 3, 4],
    );
    assert_eq!(
        decode_dds(&bgra).unwrap(),
        Frame::new(2, 1, vec![10, 20, 30, 40, 3, 2, 1, 4]).unwrap()
    );
    assert_eq!(
        probe_media(&bgra).unwrap().video_pixel_format.as_deref(),
        Some("A8R8G8B8")
    );

    // X8R8G8B8: fourth byte ignored, opaque.
    let xrgb = legacy_dds(
        1,
        1,
        DDPF_RGB,
        0,
        32,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0],
        &[30, 20, 10, 99],
    );
    assert_eq!(
        decode_dds(&xrgb).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&xrgb).unwrap().video_pixel_format.as_deref(),
        Some("X8R8G8B8")
    );

    // A8B8G8R8 / X8B8G8R8: RGBA byte order.
    let rgba = legacy_dds(
        1,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000],
        &[10, 20, 30, 40],
    );
    assert_eq!(
        decode_dds(&rgba).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 40]).unwrap()
    );
    assert_eq!(
        probe_media(&rgba).unwrap().video_pixel_format.as_deref(),
        Some("A8B8G8R8")
    );
    let xbgr = legacy_dds(
        1,
        1,
        DDPF_RGB,
        0,
        32,
        [0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0],
        &[10, 20, 30, 0],
    );
    assert_eq!(
        decode_dds(&xbgr).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 255]).unwrap()
    );

    // 24-bit R8G8B8: BGR bytes, opaque.
    let rgb24 = legacy_dds(
        2,
        1,
        DDPF_RGB,
        0,
        24,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0],
        &[30, 20, 10, 1, 2, 3],
    );
    assert_eq!(
        decode_dds(&rgb24).unwrap(),
        Frame::new(2, 1, vec![10, 20, 30, 255, 3, 2, 1, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&rgb24).unwrap().video_pixel_format.as_deref(),
        Some("R8G8B8")
    );

    // 16-bit R5G6B5: 0xFFFF, 0xF800, 0x07E0, 0x001F.
    let mut rgb565_data = Vec::new();
    for value in [0xFFFFu16, 0xF800, 0x07E0, 0x001F] {
        rgb565_data.extend_from_slice(&value.to_le_bytes());
    }
    let rgb565 = legacy_dds(
        4,
        1,
        DDPF_RGB,
        0,
        16,
        [0xF800, 0x07E0, 0x001F, 0],
        &rgb565_data,
    );
    assert_eq!(
        decode_dds(&rgb565).unwrap(),
        Frame::new(
            4,
            1,
            vec![
                255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255
            ]
        )
        .unwrap()
    );
    assert_eq!(
        probe_media(&rgb565).unwrap().video_pixel_format.as_deref(),
        Some("R5G6B5")
    );
    assert_eq!(
        probe_media(&rgb565).unwrap().video_bits_per_pixel,
        Some(16)
    );

    // 16-bit A1R5G5B5: alpha bit + 5-bit channels.
    let mut a1555_data = Vec::new();
    for value in [0xFC00u16, 0x0000] {
        a1555_data.extend_from_slice(&value.to_le_bytes());
    }
    let a1555 = legacy_dds(
        2,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        16,
        [0x7C00, 0x03E0, 0x001F, 0x8000],
        &a1555_data,
    );
    assert_eq!(
        decode_dds(&a1555).unwrap(),
        Frame::new(2, 1, vec![255, 0, 0, 255, 0, 0, 0, 0]).unwrap()
    );
    assert_eq!(
        probe_media(&a1555).unwrap().video_pixel_format.as_deref(),
        Some("A1R5G5B5")
    );

    // 16-bit A4R4G4B4.
    let mut a4444_data = Vec::new();
    for value in [0xF842u16, 0x0123] {
        a4444_data.extend_from_slice(&value.to_le_bytes());
    }
    let a4444 = legacy_dds(
        2,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        16,
        [0x0F00, 0x00F0, 0x000F, 0xF000],
        &a4444_data,
    );
    assert_eq!(
        decode_dds(&a4444).unwrap(),
        Frame::new(
            2,
            1,
            vec![136, 68, 34, 255, 17, 34, 51, 0]
        )
        .unwrap()
    );
    assert_eq!(
        probe_media(&a4444).unwrap().video_pixel_format.as_deref(),
        Some("A4R4G4B4")
    );

    // 32-bit generic contiguous masks (R low, G mid, B high, A top).
    let generic = legacy_dds(
        1,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000],
        &[10, 20, 30, 40],
    );
    assert_eq!(
        decode_dds(&generic).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 40]).unwrap()
    );

    // 8-bit L8 grayscale expands opaque.
    let l8 = legacy_dds(3, 1, DDPF_LUMINANCE, 0, 8, [0xFF, 0, 0, 0], &[0, 77, 255]);
    assert_eq!(
        decode_dds(&l8).unwrap(),
        Frame::new(3, 1, vec![0, 0, 0, 255, 77, 77, 77, 255, 255, 255, 255, 255]).unwrap()
    );
    let l8_info = probe_media(&l8).unwrap();
    assert_eq!(l8_info.video_bits_per_pixel, Some(8));
    assert_eq!(l8_info.video_pixel_format.as_deref(), Some("L8"));

    // 8-bit A8 alpha-only decodes to [0, 0, 0, a].
    let a8 = legacy_dds(3, 1, DDPF_ALPHA, 0, 8, [0, 0, 0, 0xFF], &[0, 128, 255]);
    assert_eq!(
        decode_dds(&a8).unwrap(),
        Frame::new(3, 1, vec![0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&a8).unwrap().video_pixel_format.as_deref(),
        Some("A8")
    );
    // Standard zero-mask A8 (all masks zero) identifies the low byte as alpha.
    let a8_zero_mask = legacy_dds(3, 1, DDPF_ALPHA, 0, 8, [0, 0, 0, 0], &[0, 128, 255]);
    assert_eq!(
        decode_dds(&a8_zero_mask).unwrap(),
        Frame::new(3, 1, vec![0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&a8_zero_mask)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("A8")
    );

    // Tightly packed row pitch validation.
    let mut pitched = legacy_dds(
        2,
        2,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        &[0; 16],
    );
    put_u32(&mut pitched, OFF_FLAGS, 0x0000_1007 | DDSD_PITCH);
    put_u32(&mut pitched, OFF_PITCH, 8);
    assert!(decode_dds(&pitched).is_ok());
    put_u32(&mut pitched, OFF_PITCH, 12);
    expect_decode(decode_dds(&pitched), "pitch");
}

#[test]
fn dds_decodes_dxt1_dxt3_dxt5_and_bc5_blocks() {
    // DXT1 4-color mode: red (c0) > blue (c1).
    let indices: [u8; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3];
    let dxt1_block = bc1_block(0xF800, 0x001F, &indices);
    let dxt1 = legacy_dds(4, 4, DDPF_FOURCC, u32::from_le_bytes(*b"DXT1"), 0, [0; 4], &dxt1_block);
    let frame = decode_dds(&dxt1).unwrap();
    let palette = [
        [255u8, 0, 0, 255],
        [0, 0, 255, 255],
        [170, 0, 85, 255],
        [85, 0, 170, 255],
    ];
    for index in 0..16usize {
        assert_eq!(&frame.rgba()[index * 4..index * 4 + 4], &palette[index % 4]);
    }
    let info = probe_media(&dxt1).unwrap();
    assert_eq!(info.container, ContainerFormat::Dds);
    assert_eq!(info.video_codec.as_deref(), Some("dds"));
    assert_eq!(info.video_bits_per_pixel, Some(4));
    assert_eq!(info.video_pixel_format.as_deref(), Some("DXT1"));

    // DXT1 3-color + transparent mode: blue (c0) < red (c1).
    let three_indices: [u8; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3];
    let dxt1_alpha = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DXT1"),
        0,
        [0; 4],
        &bc1_block(0x001F, 0xF800, &three_indices),
    );
    let frame = decode_dds(&dxt1_alpha).unwrap();
    let palette = [
        [0u8, 0, 255, 255],
        [255, 0, 0, 255],
        [127, 0, 127, 255],
        [0, 0, 0, 0],
    ];
    for index in 0..16usize {
        assert_eq!(&frame.rgba()[index * 4..index * 4 + 4], &palette[index % 4]);
    }

    // DXT1 top-level block grid clips non-multiple-of-4 dimensions.
    let mut two_blocks = bc1_block(0xF800, 0xF800, &[0; 16]);
    two_blocks.extend_from_slice(&bc1_block(0x001F, 0x001F, &[0; 16]));
    let clipped = legacy_dds(
        5,
        3,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DXT1"),
        0,
        [0; 4],
        &two_blocks,
    );
    let frame = decode_dds(&clipped).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    for y in 0..3usize {
        for x in 0..5usize {
            let expected = if x < 4 {
                [255u8, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            let offset = (y * 5 + x) * 4;
            assert_eq!(&frame.rgba()[offset..offset + 4], &expected);
        }
    }

    // DXT3 explicit 4-bit alpha (low nibble first) and always 4-color mode
    // even with c0 <= c1.
    let alphas: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let color = bc1_block(0x001F, 0xF800, &[0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3]);
    let dxt3 = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DXT3"),
        0,
        [0; 4],
        &dxt3_block(&alphas, &color),
    );
    let frame = decode_dds(&dxt3).unwrap();
    let palette = [
        [0u8, 0, 255, 0],
        [255, 0, 0, 0],
        [85, 0, 170, 0],
        [170, 0, 85, 0],
    ];
    for index in 0..16usize {
        let mut expected = palette[index % 4];
        expected[3] = (index as u8) * 17;
        assert_eq!(&frame.rgba()[index * 4..index * 4 + 4], &expected);
    }
    let info = probe_media(&dxt3).unwrap();
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.video_pixel_format.as_deref(), Some("DXT3"));

    // DXT5 alpha 8-value mode (a0 > a1) and 6-value mode (a0 <= a1).
    let alpha_indices: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let white_indices = [0u8; 16];
    let white_color = bc1_block(0xFFFF, 0xFFFF, &white_indices);
    let mut dxt5_block = bc4_block(200, 100, &alpha_indices);
    dxt5_block.extend_from_slice(&white_color);
    let dxt5 = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DXT5"),
        0,
        [0; 4],
        &dxt5_block,
    );
    let frame = decode_dds(&dxt5).unwrap();
    let alpha_palette = [200u8, 100, 185, 171, 157, 142, 128, 114];
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &frame.rgba()[offset..offset + 4],
            &[255, 255, 255, alpha_palette[index % 8]]
        );
    }
    assert_eq!(
        probe_media(&dxt5).unwrap().video_pixel_format.as_deref(),
        Some("DXT5")
    );

    let mut dxt5_block_b = bc4_block(50, 200, &alpha_indices);
    dxt5_block_b.extend_from_slice(&white_color);
    let dxt5_b = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"DXT5"),
        0,
        [0; 4],
        &dxt5_block_b,
    );
    let frame = decode_dds(&dxt5_b).unwrap();
    let alpha_palette_b = [50u8, 200, 80, 110, 140, 170, 0, 255];
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &frame.rgba()[offset..offset + 4],
            &[255, 255, 255, alpha_palette_b[index % 8]]
        );
    }

    // ATI2 / BC5: two BC4 blocks decoded to R and G, B=0, A=255.
    let red_indices = [0u8, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let green_indices = [0u8, 2, 4, 6, 1, 3, 5, 7, 0, 2, 4, 6, 1, 3, 5, 7];
    let mut bc5_block = bc4_block(255, 0, &red_indices);
    bc5_block.extend_from_slice(&bc4_block(0, 255, &green_indices));
    let ati2 = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"ATI2"),
        0,
        [0; 4],
        &bc5_block,
    );
    let frame = decode_dds(&ati2).unwrap();
    let red_palette = [255u8, 0, 218, 182, 145, 109, 72, 36];
    let green_palette = [0u8, 255, 51, 102, 153, 204, 0, 255];
    for index in 0..16usize {
        let offset = index * 4;
        let expected = [
            red_palette[usize::from(red_indices[index])],
            green_palette[usize::from(green_indices[index])],
            0,
            255,
        ];
        assert_eq!(&frame.rgba()[offset..offset + 4], &expected);
    }
    assert_eq!(
        probe_media(&ati2).unwrap().video_pixel_format.as_deref(),
        Some("ATI2")
    );
    let bc5u = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"BC5U"),
        0,
        [0; 4],
        &bc5_block,
    );
    assert_eq!(decode_dds(&bc5u).unwrap(), frame);
    assert_eq!(
        probe_media(&bc5u).unwrap().video_pixel_format.as_deref(),
        Some("BC5U")
    );
}


#[test]
fn dds_decodes_bc4_unorm_blocks() {
    let red_indices = [0u8, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let block = bc4_block(255, 0, &red_indices);
    let palette = [255u8, 0, 218, 182, 145, 109, 72, 36];
    let ati1 = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"ATI1"),
        0,
        [0; 4],
        &block,
    );
    let frame = decode_dds(&ati1).unwrap();
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &frame.rgba()[offset..offset + 4],
            &[palette[usize::from(red_indices[index])], 0, 0, 255]
        );
    }
    let info = probe_media(&ati1).unwrap();
    assert_eq!(info.video_bits_per_pixel, Some(4));
    assert_eq!(info.video_pixel_format.as_deref(), Some("ATI1"));
    assert_eq!(info.image_compression.as_deref(), Some("bc4"));

    let bc4u = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"BC4U"),
        0,
        [0; 4],
        &block,
    );
    assert_eq!(decode_dds(&bc4u).unwrap(), frame);
    let info = probe_media(&bc4u).unwrap();
    assert_eq!(info.video_bits_per_pixel, Some(4));
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC4U"));
    assert_eq!(info.image_compression.as_deref(), Some("bc4"));

    let dx10 = dx10_dds(4, 4, 80, 3, 0, 1, 0, &block);
    assert_eq!(decode_dds(&dx10).unwrap(), frame);
    let info = probe_media(&dx10).unwrap();
    assert_eq!(info.video_bits_per_pixel, Some(4));
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC4_UNORM"));
    assert_eq!(info.image_compression.as_deref(), Some("bc4"));

    // Non-multiple-of-4 grid requires two blocks and crops to 5x3.
    let mut grid = bc4_block(200, 0, &[0; 16]);
    grid.extend_from_slice(&bc4_block(50, 0, &[0; 16]));
    let odd = legacy_dds(
        5,
        3,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"ATI1"),
        0,
        [0; 4],
        &grid,
    );
    let frame = decode_dds(&odd).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    for y in 0..3usize {
        for x in 0..5usize {
            let expected = if x < 4 {
                [200u8, 0, 0, 255]
            } else {
                [50, 0, 0, 255]
            };
            let offset = (y * 5 + x) * 4;
            assert_eq!(&frame.rgba()[offset..offset + 4], &expected);
        }
    }

    // Short block payloads fail strictly; signed variants are unsupported.
    let short = legacy_dds(
        5,
        3,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"ATI1"),
        0,
        [0; 4],
        &grid[..8],
    );
    expect_decode(decode_dds(&short), "truncated");
    let short = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"BC4U"),
        0,
        [0; 4],
        &block[..7],
    );
    expect_decode(decode_dds(&short), "truncated");
    let bc4s = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"BC4S"),
        0,
        [0; 4],
        &block,
    );
    expect_unsupported(decode_dds(&bc4s), "signed bc4");
    expect_unsupported(decode_dds(&dx10_dds(4, 4, 81, 3, 0, 1, 0, &block)), "bc4_snorm");
    expect_unsupported(
        decode_dds(&dx10_dds(4, 4, 84, 3, 0, 1, 0, &[0; 16])),
        "bc5_snorm",
    );

    let mut compressed = legacy_dds(
        4,
        4,
        DDPF_FOURCC,
        u32::from_le_bytes(*b"BC4U"),
        0,
        [0; 4],
        &block,
    );
    put_u32(&mut compressed, OFF_FLAGS, 0x0000_1007 | DDSD_LINEARSIZE);
    put_u32(&mut compressed, OFF_PITCH, 8);
    assert!(decode_dds(&compressed).is_ok());
    put_u32(&mut compressed, OFF_PITCH, 16);
    expect_decode(decode_dds(&compressed), "linear size");
}

#[test]
fn dds_decodes_dx10_basic_formats() {
    let rgba = dx10_dds(
        2,
        1,
        28,
        3,
        0,
        1,
        0,
        &[10, 20, 30, 40, 50, 60, 70, 80],
    );
    assert_eq!(
        decode_dds(&rgba).unwrap(),
        Frame::new(2, 1, vec![10, 20, 30, 40, 50, 60, 70, 80]).unwrap()
    );
    let info = probe_media(&rgba).unwrap();
    assert_eq!(info.container, ContainerFormat::Dds);
    assert_eq!(info.video_codec.as_deref(), Some("dds"));
    assert_eq!(info.video_bits_per_pixel, Some(32));
    assert_eq!(info.video_pixel_format.as_deref(), Some("R8G8B8A8_UNORM"));

    let srgb_rgba = dx10_dds(1, 1, 29, 3, 0, 1, 1, &[1, 2, 3, 4]);
    assert_eq!(
        decode_dds(&srgb_rgba).unwrap(),
        Frame::new(1, 1, vec![1, 2, 3, 4]).unwrap()
    );
    assert_eq!(
        probe_media(&srgb_rgba)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("R8G8B8A8_UNORM_SRGB")
    );

    let bgra = dx10_dds(1, 1, 87, 3, 0, 1, 0, &[30, 20, 10, 40]);
    assert_eq!(
        decode_dds(&bgra).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 40]).unwrap()
    );
    assert_eq!(
        probe_media(&bgra).unwrap().video_pixel_format.as_deref(),
        Some("B8G8R8A8_UNORM")
    );

    // OPAQUE alpha mode ignores stored alpha.
    let opaque = dx10_dds(1, 1, 87, 3, 0, 1, 3, &[30, 20, 10, 0]);
    assert_eq!(
        decode_dds(&opaque).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 255]).unwrap()
    );

    let bgrx = dx10_dds(1, 1, 88, 3, 0, 1, 0, &[30, 20, 10, 7]);
    assert_eq!(
        decode_dds(&bgrx).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&bgrx).unwrap().video_pixel_format.as_deref(),
        Some("B8G8R8X8_UNORM")
    );

    let bgra_srgb = dx10_dds(1, 1, 91, 3, 0, 1, 0, &[30, 20, 10, 40]);
    assert_eq!(
        probe_media(&bgra_srgb)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("B8G8R8A8_UNORM_SRGB")
    );
    let bgrx_srgb = dx10_dds(1, 1, 93, 3, 0, 1, 0, &[30, 20, 10, 0]);
    assert_eq!(
        decode_dds(&bgrx_srgb).unwrap(),
        Frame::new(1, 1, vec![10, 20, 30, 255]).unwrap()
    );
    assert_eq!(
        probe_media(&bgrx_srgb)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("B8G8R8X8_UNORM_SRGB")
    );

    let bc1_bytes = bc1_block(0xF800, 0x001F, &[0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3]);
    let bc1_srgb = dx10_dds(4, 4, 72, 3, 0, 1, 0, &bc1_bytes);
    assert_eq!(
        probe_media(&bc1_srgb)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("BC1_UNORM_SRGB")
    );
    assert_eq!(probe_media(&bc1_srgb).unwrap().video_bits_per_pixel, Some(4));
    assert!(decode_dds(&bc1_srgb).is_ok());

    let mut bc3_bytes = bc4_block(200, 100, &[0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7]);
    let white = bc1_block(0xFFFF, 0xFFFF, &[0; 16]);
    bc3_bytes.extend_from_slice(&white);
    let bc3 = dx10_dds(4, 4, 78, 3, 0, 1, 0, &bc3_bytes);
    assert_eq!(
        probe_media(&bc3).unwrap().video_pixel_format.as_deref(),
        Some("BC3_UNORM_SRGB")
    );
    assert_eq!(decode_dds(&bc3).unwrap().rgba()[3], 200);

    let mut bc5_bytes = bc4_block(255, 0, &[0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7]);
    bc5_bytes.extend_from_slice(&bc4_block(0, 255, &[0, 2, 4, 6, 1, 3, 5, 7, 0, 2, 4, 6, 1, 3, 5, 7]));
    let bc5 = dx10_dds(4, 4, 83, 3, 0, 1, 0, &bc5_bytes);
    assert_eq!(
        probe_media(&bc5).unwrap().video_pixel_format.as_deref(),
        Some("BC5_UNORM")
    );
    let frame = decode_dds(&bc5).unwrap();
    assert_eq!(&frame.rgba()[0..4], &[255, 0, 0, 255]);
    assert_eq!(&frame.rgba()[4..8], &[0, 51, 0, 255]);
    assert_eq!(&frame.rgba()[12..16], &[182, 0, 0, 255]);

    let bc1 = dx10_dds(4, 4, 71, 3, 0, 1, 0, &bc1_bytes);
    assert_eq!(
        probe_media(&bc1).unwrap().video_pixel_format.as_deref(),
        Some("BC1_UNORM")
    );
    let bc2_bytes = dxt3_block(&[0; 16], &white);
    let bc2 = dx10_dds(4, 4, 74, 3, 0, 1, 0, &bc2_bytes);
    assert_eq!(
        probe_media(&bc2).unwrap().video_pixel_format.as_deref(),
        Some("BC2_UNORM")
    );
    let bc2_srgb = dx10_dds(4, 4, 75, 3, 0, 1, 0, &bc2_bytes);
    assert_eq!(
        probe_media(&bc2_srgb)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("BC2_UNORM_SRGB")
    );
    let bc3_unorm = dx10_dds(4, 4, 77, 3, 0, 1, 0, &bc3_bytes);
    assert_eq!(
        probe_media(&bc3_unorm)
            .unwrap()
            .video_pixel_format
            .as_deref(),
        Some("BC3_UNORM")
    );
}

#[test]
fn dds_decodes_dx10_bc6h_and_bc7_blocks() {
    let bc7_mode6_block = from_hex("4020f95f60e0075a1132547698badcfe");
    let bc7_mode6_expected = from_hex(
        "80fe180685ef26118adc371f8fcd442a93bd523498ae5f3f9e9b704da28c7e58\
         a77d8b63ab6e996eb15baa7cb64cb787ba3cc591bf2dd29cc41ae3aac90bf1b5",
    );

    let bc7_unorm = dx10_dds(4, 4, 98, 3, 0, 1, 0, &bc7_mode6_block);
    assert_eq!(
        decode_dds(&bc7_unorm).unwrap().rgba(),
        bc7_mode6_expected.as_slice()
    );
    let info = probe_media(&bc7_unorm).unwrap();
    assert_eq!(info.container, ContainerFormat::Dds);
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC7_UNORM"));
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.image_compression.as_deref(), Some("bc7"));

    let bc7_srgb = dx10_dds(4, 4, 99, 3, 0, 1, 0, &bc7_mode6_block);
    assert_eq!(
        decode_dds(&bc7_srgb).unwrap().rgba(),
        bc7_mode6_expected.as_slice()
    );
    let info = probe_media(&bc7_srgb).unwrap();
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC7_UNORM_SRGB"));
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.image_compression.as_deref(), Some("bc7"));

    let gradient_block = from_hex("032dbe20c38d34e67e77777777777777");
    let gradient_expected = from_hex(
        "656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff\
         656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff",
    );
    let bc6h_uf16 = dx10_dds(4, 4, 95, 3, 0, 1, 0, &gradient_block);
    assert_eq!(
        decode_dds(&bc6h_uf16).unwrap().rgba(),
        gradient_expected.as_slice()
    );
    let info = probe_media(&bc6h_uf16).unwrap();
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC6H_UF16"));
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.image_compression.as_deref(), Some("bc6h"));

    let sf16_negative_block = from_hex("83256420630919c89299999999999999");
    let sf16_negative_expected = from_hex(
        "ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff\
         ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff",
    );
    let bc6h_sf16 = dx10_dds(4, 4, 96, 3, 0, 1, 0, &sf16_negative_block);
    assert_eq!(
        decode_dds(&bc6h_sf16).unwrap().rgba(),
        sf16_negative_expected.as_slice()
    );
    let info = probe_media(&bc6h_sf16).unwrap();
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC6H_SF16"));
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.image_compression.as_deref(), Some("bc6h"));

    // Highlights above 1.0 clamp to opaque white for BC6H.
    let solid_mid = dx10_dds(
        4,
        4,
        95,
        3,
        0,
        1,
        0,
        &from_hex("03400001041040007f77777777777777"),
    );
    let frame = decode_dds(&solid_mid).unwrap();
    assert!(frame.rgba().iter().all(|&byte| byte == 255));

    // Two horizontal BC7 blocks: a 5x3 image crops the partial second block.
    let bc7_mode0_block = from_hex("6b5c1eedb22b9cc974c54aa33e0c7697");
    let bc7_mode0_expected = from_hex(
        "4c79b5ff667fa3ff80a383ff29de6bffba906dffd4965bfff752a5ff29de6bff\
         d4965bff3173c6ff749063ff6fad4dff818492ffef9c4aff805291ff805291ff",
    );
    let mut grid = bc7_mode6_block.clone();
    grid.extend_from_slice(&bc7_mode0_block);
    let odd = dx10_dds(5, 3, 98, 3, 0, 1, 0, &grid);
    let frame = decode_dds(&odd).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    for y in 0..3usize {
        for x in 0..5usize {
            let source = if x < 4 {
                &bc7_mode6_expected
            } else {
                &bc7_mode0_expected
            };
            let source_index = (y * 4 + x % 4) * 4;
            let offset = (y * 5 + x) * 4;
            assert_eq!(
                &frame.rgba()[offset..offset + 4],
                &source[source_index..source_index + 4],
                "pixel ({x},{y})"
            );
        }
    }

    // Bounds and linear-size validation apply to the 16-byte block formats.
    let truncated = dx10_dds(4, 4, 98, 3, 0, 1, 0, &bc7_mode6_block[..15]);
    expect_decode(decode_dds(&truncated), "truncated");
    let mut linear = dx10_dds(4, 4, 98, 3, 0, 1, 0, &bc7_mode6_block);
    put_u32(&mut linear, OFF_FLAGS, 0x0000_1007 | DDSD_LINEARSIZE);
    put_u32(&mut linear, OFF_PITCH, 16);
    assert!(decode_dds(&linear).is_ok());
    put_u32(&mut linear, OFF_PITCH, 8);
    expect_decode(decode_dds(&linear), "linear size");
}

#[test]
fn dds_dx10_opaque_alpha_mode_forces_block_alpha() {
    // BC1 3-color mode selector 3 is transparent by default; OPAQUE forces
    // alpha 255 while default and straight alpha modes preserve transparency.
    let transparent_indices = [3u8; 16];
    let bc1_bytes = bc1_block(0x001F, 0xF800, &transparent_indices);
    let bc1_default = dx10_dds(4, 4, 71, 3, 0, 1, 0, &bc1_bytes);
    let bc1_straight = dx10_dds(4, 4, 71, 3, 0, 1, 1, &bc1_bytes);
    let bc1_opaque = dx10_dds(4, 4, 71, 3, 0, 1, 3, &bc1_bytes);
    let default_frame = decode_dds(&bc1_default).unwrap();
    let straight_frame = decode_dds(&bc1_straight).unwrap();
    let opaque_frame = decode_dds(&bc1_opaque).unwrap();
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(default_frame.rgba()[offset + 3], 0, "BC1 default transparency");
        assert_eq!(straight_frame.rgba()[offset + 3], 0, "BC1 straight transparency");
        assert_eq!(opaque_frame.rgba()[offset + 3], 255, "BC1 OPAQUE alpha");
    }

    // BC2 explicit alpha and BC3 interpolated alpha both become 255 under OPAQUE.
    let white = bc1_block(0xFFFF, 0xFFFF, &[0; 16]);
    let bc2_bytes = dxt3_block(&[0; 16], &white);
    let bc2_default = dx10_dds(4, 4, 74, 3, 0, 1, 0, &bc2_bytes);
    let bc2_opaque = dx10_dds(4, 4, 74, 3, 0, 1, 3, &bc2_bytes);
    assert_eq!(decode_dds(&bc2_default).unwrap().rgba()[3], 0);
    let opaque = decode_dds(&bc2_opaque).unwrap();
    for index in 0..16usize {
        assert_eq!(opaque.rgba()[index * 4 + 3], 255, "BC2 OPAQUE alpha");
    }

    let alpha_indices = [0u8, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let mut bc3_bytes = bc4_block(200, 100, &alpha_indices);
    bc3_bytes.extend_from_slice(&white);
    let bc3_default = dx10_dds(4, 4, 77, 3, 0, 1, 0, &bc3_bytes);
    let bc3_opaque = dx10_dds(4, 4, 77, 3, 0, 1, 3, &bc3_bytes);
    assert_eq!(decode_dds(&bc3_default).unwrap().rgba()[3], 200);
    let opaque = decode_dds(&bc3_opaque).unwrap();
    for index in 0..16usize {
        assert_eq!(opaque.rgba()[index * 4 + 3], 255, "BC3 OPAQUE alpha");
    }

    // BC7 preserves straight alpha by default and becomes 255 under OPAQUE.
    let bc7_block = from_hex("108c62253dc0cb1be53638e574c72a87");
    let bc7_expected = from_hex(
        "63c6940079a0b4f38f78d78ca552f74479a0b4d1a552f72263c694af8f78d767\
         8f78d7f363c69400a552f76779a0b4afa552f7448f78d7d179a0b42263c6948c",
    );
    let bc7_default = dx10_dds(4, 4, 98, 3, 0, 1, 0, &bc7_block);
    let bc7_opaque = dx10_dds(4, 4, 98, 3, 0, 1, 3, &bc7_block);
    assert_eq!(
        decode_dds(&bc7_default).unwrap().rgba(),
        bc7_expected.as_slice()
    );
    let opaque = decode_dds(&bc7_opaque).unwrap();
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &opaque.rgba()[offset..offset + 3],
            &bc7_expected[offset..offset + 3],
            "BC7 OPAQUE RGB"
        );
        assert_eq!(opaque.rgba()[offset + 3], 255, "BC7 OPAQUE alpha");
    }
}

#[test]
fn dds_decodes_first_mip_only() {
    let mut bytes = legacy_dds(
        2,
        2,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        &[3, 2, 1, 4, 7, 6, 5, 8, 11, 10, 9, 12, 15, 14, 13, 16],
    );
    put_u32(&mut bytes, OFF_FLAGS, 0x0000_1007 | DDSD_MIPMAPCOUNT);
    put_u32(&mut bytes, OFF_MIPS, 2);
    put_u32(&mut bytes, OFF_CAPS, 0x1000 | 0x8 | 0x40_0000);
    // Trailing mip data must be ignored; level 0 is the 2x2 image above.
    bytes.extend_from_slice(&[0xAA; 37]);
    let frame = decode_dds(&bytes).unwrap();
    assert_eq!(
        frame,
        Frame::new(
            2,
            2,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        )
        .unwrap()
    );
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(2), Some(2)));
}

#[test]
fn dds_rejects_malformed_truncated_unsupported_and_oversized_inputs() {
    let valid = legacy_dds(
        2,
        1,
        DDPF_RGB | DDPF_ALPHAPIXELS,
        0,
        32,
        [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        &[30, 20, 10, 40, 1, 2, 3, 4],
    );
    assert!(decode_dds(&valid).is_ok());

    expect_decode(decode_dds(b"not a dds"), "missing 'dds ' magic");
    expect_decode(decode_dds(b"DDS "), "truncated dds header");
    expect_decode(decode_dds(&valid[..127]), "truncated dds header");
    expect_decode(decode_dds(&valid[..valid.len() - 1]), "truncated dds pixel data");

    let mut bad = valid.clone();
    put_u32(&mut bad, 4, 123);
    expect_decode(decode_dds(&bad), "header size");
    put_u32(&mut bad, 4, 124);

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_FLAGS, 0x1000);
    expect_decode(decode_dds(&bad), "required");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_FLAGS, 0x0000_1007 | 0x10);
    expect_decode(decode_dds(&bad), "reserved");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_PF_SIZE, 31);
    expect_decode(decode_dds(&bad), "pixel format size");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_CAPS, 0);
    expect_decode(decode_dds(&bad), "ddscaps_texture");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_CAPS3, 1);
    expect_decode(decode_dds(&bad), "reserved");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_RESERVED1, 1);
    expect_decode(decode_dds(&bad), "reserved");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_RESERVED2, 1);
    expect_decode(decode_dds(&bad), "reserved");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_WIDTH, 0);
    expect_decode(decode_dds(&bad), "positive");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0);
    expect_decode(decode_dds(&bad), "non-zero");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0x0000_FF00);
    put_u32(&mut bad, OFF_G_MASK, 0x0000_FF00);
    expect_decode(decode_dds(&bad), "overlap");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0x0000_0F0F);
    expect_decode(decode_dds(&bad), "contiguous");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0x00FF_0000);
    put_u32(&mut bad, OFF_G_MASK, 0x0000_FF00);
    put_u32(&mut bad, OFF_B_MASK, 0x0000_00FF);
    put_u32(&mut bad, OFF_BIT_COUNT, 16);
    put_u32(&mut bad, OFF_A_MASK, 0);
    put_u32(&mut bad, OFF_PF_FLAGS, DDPF_RGB);
    expect_decode(decode_dds(&bad), "exceeds 16 bits");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0x00FF_0000);
    put_u32(&mut bad, OFF_G_MASK, 0x0000_FF00);
    put_u32(&mut bad, OFF_B_MASK, 0x0000_00FF);
    put_u32(&mut bad, OFF_BIT_COUNT, 32);
    put_u32(&mut bad, OFF_A_MASK, 0);
    put_u32(&mut bad, OFF_PF_FLAGS, DDPF_RGB);
    put_u32(&mut bad, OFF_FLAGS, 0x0000_1007 | DDSD_PITCH);
    put_u32(&mut bad, OFF_PITCH, 12);
    expect_decode(decode_dds(&bad), "pitch");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_A_MASK, 0);
    expect_decode(decode_dds(&bad), "alphapixels");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_R_MASK, 0x00FF_0000);
    put_u32(&mut bad, OFF_G_MASK, 0x0000_FF00);
    put_u32(&mut bad, OFF_B_MASK, 0x0000_00FF);
    put_u32(&mut bad, OFF_A_MASK, 0xFF00_0000);
    put_u32(&mut bad, OFF_PF_FLAGS, DDPF_RGB);
    expect_decode(decode_dds(&bad), "alpha mask");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_PF_FLAGS, 0x10 | DDPF_RGB | DDPF_ALPHAPIXELS);
    expect_decode(decode_dds(&bad), "reserved");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_PF_FLAGS, DDPF_RGB | DDPF_LUMINANCE);
    expect_decode(decode_dds(&bad), "exactly one");

    // Unsupported formats/features.
    let dxt2 = legacy_dds(4, 4, DDPF_FOURCC, u32::from_le_bytes(*b"DXT2"), 0, [0; 4], &[0; 16]);
    expect_unsupported(decode_dds(&dxt2), "dxt2");
    let bc4s = legacy_dds(4, 4, DDPF_FOURCC, u32::from_le_bytes(*b"BC4S"), 0, [0; 4], &[0; 8]);
    expect_unsupported(decode_dds(&bc4s), "signed bc4");
    let yuv = legacy_dds(1, 1, DDPF_YUV, 0, 0, [0; 4], &[0; 4]);
    expect_unsupported(decode_dds(&yuv), "yuv");
    let lum_alpha = legacy_dds(1, 1, DDPF_LUMINANCE | DDPF_ALPHAPIXELS, 0, 8, [0xFF, 0, 0, 0xFF], &[0, 0]);
    expect_unsupported(decode_dds(&lum_alpha), "luminance-alpha");

    // A8 keeps rejecting non-zero color masks and partial alpha masks.
    let bad_a8 = legacy_dds(1, 1, DDPF_ALPHA, 0, 8, [0xFF, 0, 0, 0], &[0]);
    expect_decode(decode_dds(&bad_a8), "a8");
    let bad_a8 = legacy_dds(1, 1, DDPF_ALPHA, 0, 8, [0, 0, 0, 0x0F], &[0]);
    expect_decode(decode_dds(&bad_a8), "a8");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_CAPS2, 0x200);
    expect_unsupported(decode_dds(&bad), "cubemap");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DEPTH, 2);
    expect_unsupported(decode_dds(&bad), "volume");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_FLAGS, 0x0000_1007 | DDSD_DEPTH);
    put_u32(&mut bad, OFF_DEPTH, 0);
    expect_decode(decode_dds(&bad), "zero depth");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_FLAGS, 0x0000_1007 | DDSD_MIPMAPCOUNT);
    put_u32(&mut bad, OFF_MIPS, 0);
    expect_decode(decode_dds(&bad), "mip count");

    // Compressed linear size mismatch and truncation.
    let block = bc1_block(0xF800, 0x001F, &[0; 16]);
    let mut compressed = legacy_dds(4, 4, DDPF_FOURCC, u32::from_le_bytes(*b"DXT1"), 0, [0; 4], &block);
    put_u32(&mut compressed, OFF_FLAGS, 0x0000_1007 | DDSD_LINEARSIZE);
    put_u32(&mut compressed, OFF_PITCH, 8);
    assert!(decode_dds(&compressed).is_ok());
    put_u32(&mut compressed, OFF_PITCH, 7);
    expect_decode(decode_dds(&compressed), "linear size");
    put_u32(&mut compressed, OFF_PITCH, 8);
    compressed.pop();
    expect_decode(decode_dds(&compressed), "truncated");

    // DX10 malformed/unsupported variants.
    let dx10 = dx10_dds(1, 1, 28, 3, 0, 1, 0, &[1, 2, 3, 4]);
    assert!(decode_dds(&dx10).is_ok());
    expect_decode(decode_dds(&dx10[..140]), "truncated dds dx10 header");

    let bad_dx10 = dx10_dds(1, 1, 97, 3, 0, 1, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "dxgi format 97");
    let bad_dx10 = dx10_dds(1, 1, 28, 2, 0, 1, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "1d");
    let bad_dx10 = dx10_dds(1, 1, 28, 4, 0, 1, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "volume");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0x4, 1, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "cubemap");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0x1, 1, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "misc flags");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0, 2, 0, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "arrays");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0, 0, 0, &[0; 4]);
    expect_decode(decode_dds(&bad_dx10), "array size");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0, 1, 2, &[0; 4]);
    expect_unsupported(decode_dds(&bad_dx10), "premultiplied");
    let bad_dx10 = dx10_dds(1, 1, 28, 3, 0, 1, 5, &[0; 4]);
    expect_decode(decode_dds(&bad_dx10), "alpha mode");
    let bad_dx10 = dx10_dds(1, 1, 28, 9, 0, 1, 0, &[0; 4]);
    expect_decode(decode_dds(&bad_dx10), "resource dimension");
    let bad_dx10 = dx10_dds(4, 4, 81, 3, 0, 1, 0, &[0; 8]);
    expect_unsupported(decode_dds(&bad_dx10), "bc4_snorm");
    let bad_dx10 = dx10_dds(4, 4, 84, 3, 0, 1, 0, &[0; 16]);
    expect_unsupported(decode_dds(&bad_dx10), "bc5_snorm");

    // Oversized dimensions and compressed bombs are rejected before decoding.
    let mut oversized_side = valid.clone();
    put_u32(&mut oversized_side, OFF_WIDTH, MAX_DDS_DIMENSION + 1);
    expect_unsupported(decode_dds(&oversized_side), "side limit");
    expect_unsupported(probe_media(&oversized_side), "side limit");
    let mut oversized_pixels = valid.clone();
    put_u32(&mut oversized_pixels, OFF_WIDTH, 8192);
    put_u32(&mut oversized_pixels, OFF_HEIGHT, 8193);
    expect_unsupported(decode_dds(&oversized_pixels), "pixel limit");
    let mut huge = valid.clone();
    put_u32(&mut huge, OFF_WIDTH, 8192);
    put_u32(&mut huge, OFF_HEIGHT, 8192);
    expect_decode(decode_dds(&huge), "truncated");
    let bomb = legacy_dds(8000, 8000, DDPF_FOURCC, u32::from_le_bytes(*b"DXT1"), 0, [0; 4], &[0; 8]);
    expect_decode(decode_dds(&bomb), "truncated");
    expect_decode(probe_media(&bomb), "truncated");

    let oversized = Frame::black(MAX_DDS_DIMENSION + 1, 1).unwrap();
    expect_unsupported(encode_dds(&oversized), "side limit");
}
