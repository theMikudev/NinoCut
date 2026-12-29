//! M35 KTX2 codec coverage: strict header/level-index/DFD/KVD validation,
//! supported uncompressed vkFormat subset including SRGB variants, encode
//! round-trip determinism, probe metadata, trailing mip handling, and
//! malformed/unsupported rejection with resource bounds.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_KTX2_DIMENSION, MAX_KTX2_INPUT_BYTES,
    MAX_KTX2_OUTPUT_BYTES, MAX_KTX2_PIXELS, decode_ktx2, encode_ktx2, probe_media,
};

const IDENTIFIER: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

const OFF_VK_FORMAT: usize = 12;
const OFF_TYPE_SIZE: usize = 16;
const OFF_WIDTH: usize = 20;
const OFF_HEIGHT: usize = 24;
const OFF_DEPTH: usize = 28;
const OFF_LAYERS: usize = 32;
const OFF_FACES: usize = 36;
const OFF_LEVELS: usize = 40;
const OFF_SCHEME: usize = 44;
const OFF_DFD_OFFSET: usize = 48;
const OFF_DFD_LENGTH: usize = 52;
const OFF_KVD_OFFSET: usize = 56;
const OFF_KVD_LENGTH: usize = 60;
const OFF_SGD_OFFSET: usize = 64;
const OFF_SGD_LENGTH: usize = 72;
const OFF_LEVEL0_OFFSET: usize = 80;
const OFF_LEVEL0_LENGTH: usize = 88;
const OFF_LEVEL0_UNCOMPRESSED: usize = 96;
const OFF_DFD_TOTAL: usize = 104;
const OFF_DFD_WORD0: usize = 108;
const OFF_DFD_WORD1: usize = 112;
const OFF_DFD_WORD2: usize = 116;
const OFF_DFD_WORD3: usize = 120;
const OFF_DFD_WORD4: usize = 124;
const OFF_DFD_WORD5: usize = 128;
const OFF_DFD_SAMPLE0: usize = 132;

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

#[derive(Clone, Copy)]
struct CompressedDfd {
    block_bytes: u8,
    color_model: u8,
    samples: &'static [(u32, u8, u8)],
}

struct FormatSpec {
    vk_format: u32,
    bytes_per_pixel: u8,
    channels: &'static [u8],
    srgb: bool,
    compressed: Option<CompressedDfd>,
}

fn compressed_format(
    vk_format: u32,
    block_bytes: u8,
    color_model: u8,
    samples: &'static [(u32, u8, u8)],
    srgb: bool,
) -> FormatSpec {
    FormatSpec {
        vk_format,
        bytes_per_pixel: block_bytes,
        channels: &[],
        srgb,
        compressed: Some(CompressedDfd {
            block_bytes,
            color_model,
            samples,
        }),
    }
}

fn format_spec(vk_format: u32) -> FormatSpec {
    match vk_format {
        9 => FormatSpec {
            vk_format,
            bytes_per_pixel: 1,
            channels: &[0],
            srgb: false,
            compressed: None,
        },
        16 => FormatSpec {
            vk_format,
            bytes_per_pixel: 2,
            channels: &[0, 1],
            srgb: false,
            compressed: None,
        },
        23 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[0, 1, 2],
            srgb: false,
            compressed: None,
        },
        29 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[0, 1, 2],
            srgb: true,
            compressed: None,
        },
        30 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[2, 1, 0],
            srgb: false,
            compressed: None,
        },
        36 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[2, 1, 0],
            srgb: true,
            compressed: None,
        },
        37 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[0, 1, 2, 15],
            srgb: false,
            compressed: None,
        },
        43 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[0, 1, 2, 15],
            srgb: true,
            compressed: None,
        },
        44 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[2, 1, 0, 15],
            srgb: false,
            compressed: None,
        },
        50 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[2, 1, 0, 15],
            srgb: true,
            compressed: None,
        },
        131 => compressed_format(131, 8, 128, &[(0, 64, 0)], false),
        132 => compressed_format(132, 8, 128, &[(0, 64, 0)], true),
        133 => compressed_format(133, 8, 128, &[(0, 64, 1)], false),
        134 => compressed_format(134, 8, 128, &[(0, 64, 1)], true),
        137 => compressed_format(137, 16, 130, &[(0, 64, 15), (64, 64, 0)], false),
        138 => compressed_format(138, 16, 130, &[(0, 64, 15), (64, 64, 0)], true),
        139 => compressed_format(139, 8, 131, &[(0, 64, 0)], false),
        141 => compressed_format(141, 16, 132, &[(0, 64, 0), (64, 64, 1)], false),
        143 => compressed_format(143, 16, 133, &[(0, 128, 0)], false),
        144 => compressed_format(144, 16, 133, &[(0, 128, 0)], false),
        145 => compressed_format(145, 16, 134, &[(0, 128, 0)], false),
        146 => compressed_format(146, 16, 134, &[(0, 128, 0)], true),
        _ => panic!("unsupported test vkFormat {vk_format}"),
    }
}

fn alignment(bytes_per_pixel: u8) -> usize {
    match bytes_per_pixel {
        3 => 12,
        8 => 8,
        16 => 16,
        _ => 4,
    }
}

fn build_dfd(spec: &FormatSpec) -> Vec<u8> {
    let sample_count = match spec.compressed {
        Some(compressed) => compressed.samples.len(),
        None => spec.channels.len(),
    };
    let block_bytes = 24 + 16 * sample_count;
    let mut dfd = Vec::new();
    push_u32(&mut dfd, (4 + block_bytes) as u32);
    push_u32(&mut dfd, 0); // vendorId 0, descriptorType 0
    push_u32(&mut dfd, 2 | ((block_bytes as u32) << 16));
    let transfer = if spec.srgb { 2u32 } else { 1u32 };
    if let Some(compressed) = spec.compressed {
        push_u32(
            &mut dfd,
            u32::from(compressed.color_model) | (1 << 8) | (transfer << 16),
        );
        push_u32(&mut dfd, 0x0000_0303);
        push_u32(&mut dfd, u32::from(compressed.block_bytes));
        push_u32(&mut dfd, 0);
        for &(bit_offset, bit_length, channel) in compressed.samples {
            let (channel_byte, sample_lower, sample_upper) = match spec.vk_format {
                // Canonical Khronos KTX-Software BC6H DFDs: FLOAT for UFLOAT
                // (0..=1.0) and FLOAT|SIGNED for SFLOAT (-1.0..=1.0).
                143 => (channel | 0x80, 0, 0x3F80_0000u32),
                144 => (channel | 0xC0, 0xBF80_0000u32, 0x3F80_0000),
                _ => (
                    if channel == 15 && spec.srgb {
                        channel | 0x10
                    } else {
                        channel
                    },
                    0,
                    u32::MAX,
                ),
            };
            push_u32(
                &mut dfd,
                bit_offset
                    | ((u32::from(bit_length) - 1) << 16)
                    | (u32::from(channel_byte) << 24),
            );
            push_u32(&mut dfd, 0);
            push_u32(&mut dfd, sample_lower);
            push_u32(&mut dfd, sample_upper);
        }
    } else {
        push_u32(&mut dfd, 1 | (1 << 8) | (transfer << 16));
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, u32::from(spec.bytes_per_pixel));
        push_u32(&mut dfd, 0);
        for (byte_index, channel) in spec.channels.iter().enumerate() {
            let channel_byte = if *channel == 15 && spec.srgb {
                *channel | 0x10
            } else {
                *channel
            };
            push_u32(
                &mut dfd,
                (byte_index as u32 * 8) | (7 << 16) | (u32::from(channel_byte) << 24),
            );
            push_u32(&mut dfd, 0);
            push_u32(&mut dfd, 0);
            push_u32(&mut dfd, 255);
        }
    }
    assert_eq!(dfd.len(), 4 + block_bytes);
    dfd
}

fn build_ktx2_with_metadata(
    vk_format: u32,
    width: u32,
    height: u32,
    level0: &[u8],
    kvd: &[u8],
    trailing_levels: &[&[u8]],
) -> Vec<u8> {
    let spec = format_spec(vk_format);
    let expected_level0 = match spec.compressed {
        Some(compressed) => {
            let blocks_x = (width as usize + 3) / 4;
            let blocks_y = (height as usize + 3) / 4;
            blocks_x * blocks_y * compressed.block_bytes as usize
        }
        None => width as usize * height as usize * spec.bytes_per_pixel as usize,
    };
    assert_eq!(level0.len(), expected_level0);
    let level_count = 1 + trailing_levels.len() as u32;
    let index_end = 80 + 24 * level_count as usize;
    let dfd = build_dfd(&spec);
    let dfd_offset = index_end;
    let dfd_end = dfd_offset + dfd.len();
    let kvd_offset = if kvd.is_empty() { 0 } else { dfd_end };
    let metadata_end = if kvd.is_empty() {
        dfd_end
    } else {
        dfd_end + kvd.len()
    };
    let align = alignment(spec.bytes_per_pixel);
    let level0_offset = (metadata_end + align - 1) / align * align;
    let mut level_entries: Vec<(usize, &[u8])> = vec![(level0_offset, level0)];
    let mut cursor = level0_offset + level0.len();
    for &data in trailing_levels {
        let offset = (cursor + align - 1) / align * align;
        level_entries.push((offset, data));
        cursor = offset + data.len();
    }
    let file_len = cursor;
    let mut bytes = Vec::with_capacity(file_len);
    bytes.extend_from_slice(&IDENTIFIER);
    push_u32(&mut bytes, vk_format);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, width);
    push_u32(&mut bytes, height);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, level_count);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, dfd_offset as u32);
    push_u32(&mut bytes, dfd.len() as u32);
    push_u32(&mut bytes, kvd_offset as u32);
    push_u32(&mut bytes, kvd.len() as u32);
    push_u64(&mut bytes, 0);
    push_u64(&mut bytes, 0);
    for (offset, data) in &level_entries {
        push_u64(&mut bytes, *offset as u64);
        push_u64(&mut bytes, data.len() as u64);
        push_u64(&mut bytes, data.len() as u64);
    }
    bytes.extend_from_slice(&dfd);
    bytes.extend_from_slice(kvd);
    for (offset, data) in &level_entries {
        while bytes.len() < *offset {
            bytes.push(0);
        }
        bytes.extend_from_slice(data);
    }
    assert_eq!(bytes.len(), file_len);
    bytes
}

fn build_ktx2(vk_format: u32, width: u32, height: u32, level0: &[u8]) -> Vec<u8> {
    build_ktx2_with_metadata(vk_format, width, height, level0, &[], &[])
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

fn from_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "hex string must have even length");
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex"))
        .collect()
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
fn ktx2_encode_decode_round_trips_alpha_and_is_deterministic() {
    assert_eq!(MAX_KTX2_DIMENSION, 16_384);
    assert_eq!(MAX_KTX2_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_KTX2_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_KTX2_OUTPUT_BYTES, 256 * 1024 * 1024);

    let frame = varied_frame(5, 3);
    let first = encode_ktx2(&frame).expect("encode KTX2");
    let second = encode_ktx2(&frame).expect("encode KTX2 again");
    assert_eq!(first, second, "KTX2 encoding must be deterministic");
    assert_eq!(first.len(), 196 + 5 * 3 * 4);
    assert_eq!(&first[0..12], &IDENTIFIER);
    assert_eq!(
        u32::from_le_bytes(first[OFF_VK_FORMAT..OFF_VK_FORMAT + 4].try_into().unwrap()),
        37
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_TYPE_SIZE..OFF_TYPE_SIZE + 4].try_into().unwrap()),
        1
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_WIDTH..OFF_WIDTH + 4].try_into().unwrap()),
        5
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_HEIGHT..OFF_HEIGHT + 4].try_into().unwrap()),
        3
    );
    for offset in [OFF_DEPTH, OFF_LAYERS, OFF_SCHEME, OFF_KVD_OFFSET, OFF_KVD_LENGTH] {
        assert_eq!(
            u32::from_le_bytes(first[offset..offset + 4].try_into().unwrap()),
            0,
            "header field at {offset} must be zero"
        );
    }
    for offset in [OFF_SGD_OFFSET, OFF_SGD_LENGTH] {
        assert_eq!(
            u64::from_le_bytes(first[offset..offset + 8].try_into().unwrap()),
            0
        );
    }
    for offset in [OFF_FACES, OFF_LEVELS] {
        assert_eq!(
            u32::from_le_bytes(first[offset..offset + 4].try_into().unwrap()),
            1
        );
    }
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_OFFSET..OFF_DFD_OFFSET + 4].try_into().unwrap()),
        104
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_LENGTH..OFF_DFD_LENGTH + 4].try_into().unwrap()),
        92
    );
    assert_eq!(
        u64::from_le_bytes(first[OFF_LEVEL0_OFFSET..OFF_LEVEL0_OFFSET + 8].try_into().unwrap()),
        196
    );
    assert_eq!(
        u64::from_le_bytes(first[OFF_LEVEL0_LENGTH..OFF_LEVEL0_LENGTH + 8].try_into().unwrap()),
        60
    );
    assert_eq!(
        u64::from_le_bytes(
            first[OFF_LEVEL0_UNCOMPRESSED..OFF_LEVEL0_UNCOMPRESSED + 8]
                .try_into()
                .unwrap()
        ),
        60
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_TOTAL..OFF_DFD_TOTAL + 4].try_into().unwrap()),
        92
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD0..OFF_DFD_WORD0 + 4].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD1..OFF_DFD_WORD1 + 4].try_into().unwrap()),
        2 | (88 << 16)
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD2..OFF_DFD_WORD2 + 4].try_into().unwrap()),
        0x0001_0101
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD3..OFF_DFD_WORD3 + 4].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD4..OFF_DFD_WORD4 + 4].try_into().unwrap()),
        4
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_WORD5..OFF_DFD_WORD5 + 4].try_into().unwrap()),
        0
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_SAMPLE0..OFF_DFD_SAMPLE0 + 4].try_into().unwrap()),
        0x0007_0000
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_SAMPLE0 + 16..OFF_DFD_SAMPLE0 + 20].try_into().unwrap()),
        8 | (7 << 16) | (1 << 24)
    );
    assert_eq!(
        u32::from_le_bytes(first[OFF_DFD_SAMPLE0 + 48..OFF_DFD_SAMPLE0 + 52].try_into().unwrap()),
        24 | (7 << 16) | (15 << 24)
    );
    assert_eq!(&first[196..], frame.rgba());

    let decoded = decode_ktx2(&first).expect("decode KTX2");
    assert_eq!(decoded, frame, "R8G8B8A8_UNORM KTX2 must preserve straight alpha exactly");
    let info = probe_media(&first).expect("probe KTX2");
    assert_eq!(info.container, ContainerFormat::Ktx2);
    assert_eq!(info.width, Some(5));
    assert_eq!(info.height, Some(3));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("ktx2"));
    assert_eq!(info.image_vk_format, Some(37));
    assert_eq!(info.image_type_size, Some(1));
    assert_eq!(info.image_mip_levels, Some(1));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    let single = Frame::new(1, 1, vec![1, 2, 3, 0]).unwrap();
    let encoded = encode_ktx2(&single).unwrap();
    assert_eq!(encoded.len(), 200);
    assert_eq!(decode_ktx2(&encoded).unwrap(), single);
}

#[test]
fn ktx2_decodes_supported_formats_and_srgb_variants() {
    // 3x2 varied pixel patterns cover odd width and pixel ordering.
    let width = 3u32;
    let height = 2u32;
    let formats = [
        (9u32, vec![10u8, 20, 30, 40, 50, 60]),
        (16u32, vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]),
        (
            23u32,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18],
        ),
        (
            29u32,
            vec![11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28],
        ),
        (
            30u32,
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18],
        ),
        (
            36u32,
            vec![21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38],
        ),
        (
            37u32,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
                22, 23, 24,
            ],
        ),
        (
            43u32,
            vec![
                31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49,
                50, 51, 52, 53, 54,
            ],
        ),
        (
            44u32,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
                22, 23, 24,
            ],
        ),
        (
            50u32,
            vec![
                41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59,
                60, 61, 62, 63, 64,
            ],
        ),
    ];
    for (vk_format, pixels) in formats {
        let spec = format_spec(vk_format);
        let fixture = build_ktx2(vk_format, width, height, &pixels);
        let frame = decode_ktx2(&fixture).unwrap_or_else(|error| {
            panic!("decode vkFormat {vk_format} failed: {error:?}")
        });
        assert_eq!((frame.width(), frame.height()), (width, height));
        let mut expected = Vec::new();
        for chunk in pixels.chunks_exact(spec.bytes_per_pixel as usize) {
            let pixel = match vk_format {
                9 => [chunk[0], 0, 0, 255],
                16 => [chunk[0], chunk[1], 0, 255],
                23 | 29 => [chunk[0], chunk[1], chunk[2], 255],
                30 | 36 => [chunk[2], chunk[1], chunk[0], 255],
                37 | 43 => [chunk[0], chunk[1], chunk[2], chunk[3]],
                44 | 50 => [chunk[2], chunk[1], chunk[0], chunk[3]],
                _ => unreachable!(),
            };
            expected.extend_from_slice(&pixel);
        }
        assert_eq!(frame.rgba(), expected.as_slice(), "vkFormat {vk_format}");
        let info = probe_media(&fixture).unwrap();
        assert_eq!(info.container, ContainerFormat::Ktx2);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.video_codec.as_deref(), Some("ktx2"));
        assert_eq!(info.image_vk_format, Some(vk_format));
        assert_eq!(info.image_type_size, Some(1));
        assert_eq!(info.image_mip_levels, Some(1));
        assert_eq!(
            info.video_bits_per_pixel,
            Some(u16::from(spec.bytes_per_pixel) * 8)
        );
    }
}

#[test]
fn ktx2_handles_level_count_zero_trailing_mips_and_kvd() {
    // levelCount 0 means one base level.
    let mut level_zero = build_ktx2(37, 2, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    put_u32(&mut level_zero, OFF_LEVELS, 0);
    let decoded = decode_ktx2(&level_zero).unwrap();
    assert_eq!(decoded.rgba(), &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
    let info = probe_media(&level_zero).unwrap();
    assert_eq!(info.image_mip_levels, Some(1));

    // Multi-level files decode only level 0; level 1 bytes are ignored.
    let level0 = varied_frame(4, 4);
    let mut trailing = vec![0xEEu8; 16];
    trailing[0] = 1;
    let multi = build_ktx2_with_metadata(37, 4, 4, level0.rgba(), &[], &[trailing.as_slice()]);
    let decoded = decode_ktx2(&multi).unwrap();
    assert_eq!(decoded, level0);
    let info = probe_media(&multi).unwrap();
    assert_eq!(info.image_mip_levels, Some(2));

    // Out-of-bounds or overlapping trailing mip entries are rejected.
    let mut bad_trailing = multi.clone();
    let level1_offset = 80 + 24;
    put_u64(&mut bad_trailing, level1_offset, 999_999);
    expect_decode(decode_ktx2(&bad_trailing), "level 1");
    let mut overlapping = multi.clone();
    // Level 1 starts at the same offset as level 0.
    let level0_offset = u64::from_le_bytes(multi[80..88].try_into().unwrap());
    put_u64(&mut overlapping, level1_offset, level0_offset);
    expect_decode(decode_ktx2(&overlapping), "overlap");
    let mut mismatched = multi.clone();
    let level1_uncompressed = level1_offset + 16;
    put_u64(&mut mismatched, level1_uncompressed, 1);
    expect_decode(decode_ktx2(&mismatched), "uncompressedbytelength");

    // Valid KVD (KTXwriter) is accepted and level data follows it.
    let mut kvd = Vec::new();
    let key_value = b"KTXwriter\0test\0";
    push_u32(&mut kvd, key_value.len() as u32);
    kvd.extend_from_slice(key_value);
    while kvd.len() % 4 != 0 {
        kvd.push(0);
    }
    let with_kvd = build_ktx2_with_metadata(37, 2, 1, &[9, 8, 7, 6, 5, 4, 3, 2], &kvd, &[]);
    assert_eq!(
        decode_ktx2(&with_kvd).unwrap().rgba(),
        &[9, 8, 7, 6, 5, 4, 3, 2]
    );
    let info = probe_media(&with_kvd).unwrap();
    assert_eq!(info.image_vk_format, Some(37));

    // Malformed KVD combinations are rejected.
    let mut bad_offset = with_kvd.clone();
    let dfd_end = {
        let dfd_offset = u32::from_le_bytes(with_kvd[OFF_DFD_OFFSET..OFF_DFD_OFFSET + 4].try_into().unwrap()) as usize;
        let dfd_len = u32::from_le_bytes(with_kvd[OFF_DFD_LENGTH..OFF_DFD_LENGTH + 4].try_into().unwrap()) as usize;
        dfd_offset + dfd_len
    };
    put_u32(&mut bad_offset, OFF_KVD_OFFSET, (dfd_end + 4) as u32);
    expect_decode(decode_ktx2(&bad_offset), "key/value");
    let mut kvd_without_length = with_kvd.clone();
    put_u32(&mut kvd_without_length, OFF_KVD_LENGTH, 0);
    expect_decode(decode_ktx2(&kvd_without_length), "kvdbyteoffset");
    let mut kvd_short = with_kvd.clone();
    put_u32(&mut kvd_short, dfd_end, 1);
    expect_decode(decode_ktx2(&kvd_short), "key/value");
    let mut kvd_truncated = with_kvd.clone();
    let kvd_len = u32::from_le_bytes(with_kvd[OFF_KVD_LENGTH..OFF_KVD_LENGTH + 4].try_into().unwrap());
    put_u32(&mut kvd_truncated, OFF_KVD_LENGTH, kvd_len + 4);
    expect_decode(decode_ktx2(&kvd_truncated), "truncated");
    let mut no_kvd_offset = build_ktx2(37, 1, 1, &[1, 2, 3, 4]);
    put_u32(&mut no_kvd_offset, OFF_KVD_OFFSET, 196);
    expect_decode(decode_ktx2(&no_kvd_offset), "kvdbyteoffset");
}

#[test]
fn ktx2_validates_trailing_mip_dimensions_and_sizes() {
    // Valid uncompressed levels: 8x8 RGBA (256), 4x4 (64), 2x2 (16), 1x1 (4).
    let base = varied_frame(8, 8);
    let trailing_rgba = [vec![0x11u8; 64], vec![0x22u8; 16], vec![0x33u8; 4]];
    let trailing_refs: Vec<&[u8]> = trailing_rgba.iter().map(|data| data.as_slice()).collect();
    let multi = build_ktx2_with_metadata(37, 8, 8, base.rgba(), &[], &trailing_refs);
    assert_eq!(decode_ktx2(&multi).unwrap(), base);
    assert_eq!(probe_media(&multi).unwrap().image_mip_levels, Some(4));

    // Short and overlong uncompressed trailing mip sizes are typed Decode.
    let short_trailing = vec![0u8; 8];
    let short = build_ktx2_with_metadata(
        37,
        4,
        4,
        varied_frame(4, 4).rgba(),
        &[],
        &[short_trailing.as_slice()],
    );
    expect_decode(decode_ktx2(&short), "level 1 data size");
    expect_decode(probe_media(&short), "level 1 data size");
    let wrong_trailing = vec![0u8; 20];
    let wrong = build_ktx2_with_metadata(
        37,
        4,
        4,
        varied_frame(4, 4).rgba(),
        &[],
        &[wrong_trailing.as_slice()],
    );
    expect_decode(decode_ktx2(&wrong), "level 1 data size");

    // Valid block-compressed levels: 8x8 BC1 (32), 4x4/2x2/1x1 (8 each).
    let bc1_base = bc1_block(0xF800, 0x001F, &[0; 16]).repeat(4);
    let trailing_blocks = [vec![0xAAu8; 8], vec![0xBBu8; 8], vec![0xCCu8; 8]];
    let trailing_block_refs: Vec<&[u8]> =
        trailing_blocks.iter().map(|data| data.as_slice()).collect();
    let compressed =
        build_ktx2_with_metadata(133, 8, 8, &bc1_base, &[], &trailing_block_refs);
    let frame = decode_ktx2(&compressed).unwrap();
    assert_eq!((frame.width(), frame.height()), (8, 8));
    assert_eq!(probe_media(&compressed).unwrap().image_mip_levels, Some(4));

    // A block-multiple-sized but wrong compressed trailing mip is typed Decode.
    let wrong_compressed_trailing = vec![0xAAu8; 16];
    let wrong_compressed = build_ktx2_with_metadata(
        133,
        4,
        4,
        &bc1_base[..8],
        &[],
        &[wrong_compressed_trailing.as_slice()],
    );
    expect_decode(decode_ktx2(&wrong_compressed), "level 1 data size");
}

#[test]
fn ktx2_rejects_malformed_and_truncated_input() {
    let valid = encode_ktx2(&varied_frame(5, 3)).unwrap();

    expect_decode(decode_ktx2(&[]), "identifier");
    expect_decode(decode_ktx2(&IDENTIFIER[..8]), "identifier");
    let mut bad_identifier = valid.clone();
    bad_identifier[5] = b'1';
    expect_decode(decode_ktx2(&bad_identifier), "identifier");
    expect_decode(decode_ktx2(&valid[..79]), "truncated ktx2 header");
    expect_decode(decode_ktx2(&valid[..150]), "truncated ktx2 dfd");
    let mut truncated = valid.clone();
    truncated.pop();
    expect_decode(decode_ktx2(&truncated), "truncated");
    let mut truncated = valid.clone();
    truncated.truncate(140);
    expect_decode(decode_ktx2(&truncated), "truncated");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_TOTAL, 91);
    expect_decode(decode_ktx2(&bad), "dfd total size");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_OFFSET, 100);
    expect_decode(decode_ktx2(&bad), "dfd offset");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_LENGTH, 3);
    expect_decode(decode_ktx2(&bad), "dfd length");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2] = 2; // color model 2, not RGBSDA
    expect_decode(decode_ktx2(&bad), "color model");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 2] = 2; // SRGB transfer on UNORM vkFormat
    expect_decode(decode_ktx2(&bad), "transfer function");
    let mut srgb = build_ktx2(43, 1, 1, &[1, 2, 3, 4]);
    srgb[OFF_DFD_WORD2 + 2] = 1; // LINEAR on SRGB vkFormat
    expect_decode(decode_ktx2(&srgb), "transfer function");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 3] = 2; // reserved flag bit
    expect_decode(decode_ktx2(&bad), "flags");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD3] = 1; // texel block dimension 2, not 1
    expect_decode(decode_ktx2(&bad), "texel block dimensions");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD4] = 3; // bytesPlane0 mismatch
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD4 + 1] = 1; // bytesPlane1 must be zero
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 2 | (72 << 16)); // sample count 3
    expect_decode(decode_ktx2(&bad), "sample count");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 2] = 6; // bitLength stored 6 => 7 bits
    expect_decode(decode_ktx2(&bad), "bit length");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 1; // RED sample changed to GREEN
    expect_decode(decode_ktx2(&bad), "channel");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 4] = 1; // samplePosition not zero
    expect_decode(decode_ktx2(&bad), "sample positions");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 12] = 254; // sampleUpper not 255
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 16, (7 << 16) | (1 << 24)); // duplicate bit offset 0
    expect_decode(decode_ktx2(&bad), "duplicate");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_TYPE_SIZE, 4);
    expect_decode(decode_ktx2(&bad), "typesize");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 59);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 59);
    expect_decode(decode_ktx2(&bad), "level 0 data size");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 59);
    expect_decode(decode_ktx2(&bad), "uncompressedbytelength");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_SGD_LENGTH, 1);
    expect_decode(decode_ktx2(&bad), "global data");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_SGD_OFFSET, 1);
    expect_decode(decode_ktx2(&bad), "sgdbyteoffset");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_LEVELS, 20); // exceeds maximum mip levels for 5x5
    expect_decode(decode_ktx2(&bad), "levelcount");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 104); // overlaps DFD
    expect_decode(decode_ktx2(&bad), "overlaps");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 197);
    bad.push(0);
    expect_decode(decode_ktx2(&bad), "aligned");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_FACES, 2);
    expect_decode(decode_ktx2(&bad), "facecount");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_WIDTH, 0);
    expect_decode(decode_ktx2(&bad), "pixelwidth");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD0, 1); // vendorId 1 is not Khronos
    expect_decode(decode_ktx2(&bad), "vendorid");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 3 | (88 << 16)); // DFD version 3
    expect_decode(decode_ktx2(&bad), "dfd version");
}

#[test]
fn ktx2_rejects_unsupported_features_and_oversized_dimensions() {
    let valid = encode_ktx2(&varied_frame(5, 3)).unwrap();

    for (scheme, fragment) in [
        (1u32, "basislz"),
        (2, "zstandard"),
        (3, "zlib"),
        (4, "supercompression scheme 4"),
    ] {
        let mut bytes = valid.clone();
        put_u32(&mut bytes, OFF_SCHEME, scheme);
        expect_unsupported(decode_ktx2(&bytes), fragment);
        expect_unsupported(probe_media(&bytes), fragment);
    }

    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_VK_FORMAT, 0);
    expect_unsupported(decode_ktx2(&bytes), "vkformat 0");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_VK_FORMAT, 98);
    expect_unsupported(decode_ktx2(&bytes), "vkformat 98 is not supported");
    let mut bytes = valid.clone();
    bytes[OFF_DFD_WORD2 + 3] = 1;
    expect_unsupported(decode_ktx2(&bytes), "premultiplied");

    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_LAYERS, 1);
    expect_unsupported(decode_ktx2(&bytes), "array");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_FACES, 6);
    expect_unsupported(decode_ktx2(&bytes), "cubemap");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_DEPTH, 1);
    expect_unsupported(decode_ktx2(&bytes), "3d");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_HEIGHT, 0);
    expect_unsupported(decode_ktx2(&bytes), "1d");

    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_WIDTH, MAX_KTX2_DIMENSION + 1);
    expect_unsupported(decode_ktx2(&bytes), "side limit");
    expect_unsupported(probe_media(&bytes), "side limit");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_WIDTH, 8192);
    put_u32(&mut bytes, OFF_HEIGHT, 8193);
    expect_unsupported(decode_ktx2(&bytes), "pixel limit");
    let mut bytes = valid.clone();
    put_u32(&mut bytes, OFF_WIDTH, 8192);
    put_u32(&mut bytes, OFF_HEIGHT, 8192);
    expect_decode(decode_ktx2(&bytes), "level 0 data size");

    let oversized = Frame::black(MAX_KTX2_DIMENSION + 1, 1).unwrap();
    expect_unsupported(encode_ktx2(&oversized), "side limit");
}

#[test]
fn ktx2_decodes_bc1_rgb_and_rgba_blocks_and_srgb() {
    let indices: [u8; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3];
    let four_color = bc1_block(0xF800, 0x001F, &indices);
    let palette = [
        [255u8, 0, 0, 255],
        [0, 0, 255, 255],
        [170, 0, 85, 255],
        [85, 0, 170, 255],
    ];
    for (vk_format, label) in [
        (131u32, "BC1_RGB_UNORM"),
        (132, "BC1_RGB_SRGB"),
        (133, "BC1_RGBA_UNORM"),
        (134, "BC1_RGBA_SRGB"),
    ] {
        let fixture = build_ktx2(vk_format, 4, 4, &four_color);
        let frame = decode_ktx2(&fixture)
            .unwrap_or_else(|error| panic!("decode vkFormat {vk_format}: {error:?}"));
        for index in 0..16usize {
            assert_eq!(
                &frame.rgba()[index * 4..index * 4 + 4],
                &palette[index % 4],
                "vkFormat {vk_format}"
            );
        }
        let info = probe_media(&fixture).unwrap();
        assert_eq!(info.image_vk_format, Some(vk_format));
        assert_eq!(info.image_type_size, Some(1));
        assert_eq!(info.image_mip_levels, Some(1));
        assert_eq!(info.video_bits_per_pixel, Some(4));
        assert_eq!(info.video_pixel_format.as_deref(), Some(label));
        assert_eq!(info.image_compression.as_deref(), Some("bc1"));
    }

    // 3-color mode: BC1_RGB uses opaque black, BC1_RGBA uses the 1-bit
    // transparent special value; SRGB variants preserve raw bytes.
    let three_color = bc1_block(0x001F, 0xF800, &indices);
    let rgb = decode_ktx2(&build_ktx2(131, 4, 4, &three_color)).unwrap();
    let rgba = decode_ktx2(&build_ktx2(133, 4, 4, &three_color)).unwrap();
    let srgb_rgb = decode_ktx2(&build_ktx2(132, 4, 4, &three_color)).unwrap();
    let srgb_rgba = decode_ktx2(&build_ktx2(134, 4, 4, &three_color)).unwrap();
    assert_eq!(srgb_rgb, rgb);
    assert_eq!(srgb_rgba, rgba);
    let base = [[0u8, 0, 255, 255], [255, 0, 0, 255], [127, 0, 127, 255]];
    for index in 0..16usize {
        let selector = index % 4;
        let offset = index * 4;
        if selector < 3 {
            assert_eq!(&rgb.rgba()[offset..offset + 4], &base[selector]);
            assert_eq!(&rgba.rgba()[offset..offset + 4], &base[selector]);
        } else {
            assert_eq!(&rgb.rgba()[offset..offset + 4], &[0, 0, 0, 255]);
            assert_eq!(&rgba.rgba()[offset..offset + 4], &[0, 0, 0, 0]);
        }
    }

    // Non-multiple-of-4 dimensions crop partial blocks.
    let mut grid = bc1_block(0xF800, 0x0000, &[0; 16]);
    grid.extend_from_slice(&bc1_block(0x001F, 0x0000, &[0; 16]));
    let odd = build_ktx2(133, 5, 3, &grid);
    let frame = decode_ktx2(&odd).unwrap();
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
}

#[test]
fn ktx2_decodes_bc3_bc4_and_bc5_blocks() {
    let alpha_indices: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let white = bc1_block(0xFFFF, 0x0000, &[0; 16]);

    // BC3: interpolated alpha (8-value mode) + white color block.
    let mut bc3 = bc4_block(200, 100, &alpha_indices);
    bc3.extend_from_slice(&white);
    let alpha_palette = [200u8, 100, 185, 171, 157, 142, 128, 114];
    for (vk_format, label) in [(137u32, "BC3_UNORM"), (138, "BC3_SRGB")] {
        let fixture = build_ktx2(vk_format, 4, 4, &bc3);
        let frame = decode_ktx2(&fixture).unwrap();
        for index in 0..16usize {
            let offset = index * 4;
            assert_eq!(
                &frame.rgba()[offset..offset + 4],
                &[255, 255, 255, alpha_palette[index % 8]]
            );
        }
        let info = probe_media(&fixture).unwrap();
        assert_eq!(info.image_vk_format, Some(vk_format));
        assert_eq!(info.video_bits_per_pixel, Some(8));
        assert_eq!(info.video_pixel_format.as_deref(), Some(label));
        assert_eq!(info.image_compression.as_deref(), Some("bc3"));
    }

    // BC3: 6-value alpha mode (a0 <= a1).
    let mut bc3_six = bc4_block(50, 200, &alpha_indices);
    bc3_six.extend_from_slice(&white);
    let frame = decode_ktx2(&build_ktx2(137, 4, 4, &bc3_six)).unwrap();
    let six = [50u8, 200, 80, 110, 140, 170, 0, 255];
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &frame.rgba()[offset..offset + 4],
            &[255, 255, 255, six[index % 8]]
        );
    }

    // BC3 odd 5x3 block grid crops partial blocks.
    let mut bc3_grid = bc4_block(200, 100, &[0; 16]);
    bc3_grid.extend_from_slice(&white);
    bc3_grid.extend_from_slice(&bc4_block(50, 10, &[0; 16]));
    bc3_grid.extend_from_slice(&white);
    let frame = decode_ktx2(&build_ktx2(137, 5, 3, &bc3_grid)).unwrap();
    for y in 0..3usize {
        for x in 0..5usize {
            let alpha = if x < 4 { 200 } else { 50 };
            let offset = (y * 5 + x) * 4;
            assert_eq!(&frame.rgba()[offset..offset + 4], &[255, 255, 255, alpha]);
        }
    }

    // BC4 single-channel: R only, G/B=0, A=255.
    let red_indices: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let red_palette = [255u8, 0, 218, 182, 145, 109, 72, 36];
    let bc4 = bc4_block(255, 0, &red_indices);
    let fixture = build_ktx2(139, 4, 4, &bc4);
    let frame = decode_ktx2(&fixture).unwrap();
    for index in 0..16usize {
        let offset = index * 4;
        assert_eq!(
            &frame.rgba()[offset..offset + 4],
            &[red_palette[usize::from(red_indices[index])], 0, 0, 255]
        );
    }
    let info = probe_media(&fixture).unwrap();
    assert_eq!(info.image_vk_format, Some(139));
    assert_eq!(info.video_bits_per_pixel, Some(4));
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC4_UNORM"));
    assert_eq!(info.image_compression.as_deref(), Some("bc4"));
    let mut bc4_grid = bc4_block(200, 0, &[0; 16]);
    bc4_grid.extend_from_slice(&bc4_block(50, 0, &[0; 16]));
    let frame = decode_ktx2(&build_ktx2(139, 5, 3, &bc4_grid)).unwrap();
    for y in 0..3usize {
        for x in 0..5usize {
            let red = if x < 4 { 200 } else { 50 };
            let offset = (y * 5 + x) * 4;
            assert_eq!(&frame.rgba()[offset..offset + 4], &[red, 0, 0, 255]);
        }
    }

    // BC5 dual-channel: R/G decoded, B=0, A=255.
    let green_indices: [u8; 16] = [0, 2, 4, 6, 1, 3, 5, 7, 0, 2, 4, 6, 1, 3, 5, 7];
    let green_palette = [0u8, 255, 51, 102, 153, 204, 0, 255];
    let mut bc5 = bc4_block(255, 0, &red_indices);
    bc5.extend_from_slice(&bc4_block(0, 255, &green_indices));
    let fixture = build_ktx2(141, 4, 4, &bc5);
    let frame = decode_ktx2(&fixture).unwrap();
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
    let info = probe_media(&fixture).unwrap();
    assert_eq!(info.image_vk_format, Some(141));
    assert_eq!(info.video_bits_per_pixel, Some(8));
    assert_eq!(info.video_pixel_format.as_deref(), Some("BC5_UNORM"));
    assert_eq!(info.image_compression.as_deref(), Some("bc5"));
    let mut bc5_grid = bc4_block(200, 0, &[0; 16]);
    bc5_grid.extend_from_slice(&bc4_block(100, 0, &[0; 16]));
    bc5_grid.extend_from_slice(&bc4_block(50, 0, &[0; 16]));
    bc5_grid.extend_from_slice(&bc4_block(25, 0, &[0; 16]));
    let frame = decode_ktx2(&build_ktx2(141, 5, 3, &bc5_grid)).unwrap();
    for y in 0..3usize {
        for x in 0..5usize {
            let (red, green) = if x < 4 { (200, 100) } else { (50, 25) };
            let offset = (y * 5 + x) * 4;
            assert_eq!(&frame.rgba()[offset..offset + 4], &[red, green, 0, 255]);
        }
    }
}

#[test]
fn ktx2_decodes_bc6h_and_bc7_blocks_and_validation() {
    let gradient_block = from_hex("032dbe20c38d34e67e77777777777777");
    let gradient_expected = from_hex(
        "656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff\
         656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff",
    );
    let sf16_block = from_hex("83256420630919c89299999999999999");
    let sf16_expected = from_hex(
        "ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff\
         ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff",
    );
    let bc7_block = from_hex("4020f95f60e0075a1132547698badcfe");
    let bc7_expected = from_hex(
        "80fe180685ef26118adc371f8fcd442a93bd523498ae5f3f9e9b704da28c7e58\
         a77d8b63ab6e996eb15baa7cb64cb787ba3cc591bf2dd29cc41ae3aac90bf1b5",
    );

    let cases: [(u32, &[u8], &[u8], &str, &str); 4] = [
        (143, &gradient_block, &gradient_expected, "BC6H_UFLOAT", "bc6h"),
        (144, &sf16_block, &sf16_expected, "BC6H_SFLOAT", "bc6h"),
        (145, &bc7_block, &bc7_expected, "BC7_UNORM", "bc7"),
        (146, &bc7_block, &bc7_expected, "BC7_SRGB", "bc7"),
    ];
    for (vk_format, block, expected, label, compression) in cases {
        let fixture = build_ktx2(vk_format, 4, 4, block);
        let frame = decode_ktx2(&fixture)
            .unwrap_or_else(|error| panic!("decode vkFormat {vk_format}: {error:?}"));
        assert_eq!(frame.rgba(), expected, "vkFormat {vk_format}");
        assert_eq!(decode_ktx2(&fixture).unwrap(), frame, "deterministic");
        let info = probe_media(&fixture).unwrap();
        assert_eq!(info.container, ContainerFormat::Ktx2);
        assert_eq!(info.image_vk_format, Some(vk_format));
        assert_eq!(info.image_type_size, Some(1));
        assert_eq!(info.image_mip_levels, Some(1));
        assert_eq!(info.video_bits_per_pixel, Some(8));
        assert_eq!(info.video_pixel_format.as_deref(), Some(label));
        assert_eq!(info.image_compression.as_deref(), Some(compression));
    }

    // BC7_SRGB returns the stored bytes unchanged, like the other sRGB formats.
    assert_eq!(
        decode_ktx2(&build_ktx2(146, 4, 4, &bc7_block)).unwrap(),
        decode_ktx2(&build_ktx2(145, 4, 4, &bc7_block)).unwrap()
    );

    // Odd 5x3 grids crop partial blocks for both 16-byte block formats.
    let solid_mid_block = from_hex("03400001041040007f77777777777777");
    let solid_mid_expected = from_hex(
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\
         ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
    );
    let bc7_mode0_block = from_hex("6b5c1eedb22b9cc974c54aa33e0c7697");
    let bc7_mode0_expected = from_hex(
        "4c79b5ff667fa3ff80a383ff29de6bffba906dffd4965bfff752a5ff29de6bff\
         d4965bff3173c6ff749063ff6fad4dff818492ffef9c4aff805291ff805291ff",
    );
    let mut bc7_grid = bc7_block.clone();
    bc7_grid.extend_from_slice(&bc7_mode0_block);
    let frame = decode_ktx2(&build_ktx2(145, 5, 3, &bc7_grid)).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    for y in 0..3usize {
        for x in 0..5usize {
            let source = if x < 4 {
                &bc7_expected
            } else {
                &bc7_mode0_expected
            };
            let source_index = (y * 4 + x % 4) * 4;
            let offset = (y * 5 + x) * 4;
            assert_eq!(
                &frame.rgba()[offset..offset + 4],
                &source[source_index..source_index + 4],
                "BC7 pixel ({x},{y})"
            );
        }
    }
    let mut bc6h_grid = gradient_block.clone();
    bc6h_grid.extend_from_slice(&solid_mid_block);
    let frame = decode_ktx2(&build_ktx2(143, 5, 3, &bc6h_grid)).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    for y in 0..3usize {
        for x in 0..5usize {
            let source = if x < 4 {
                &gradient_expected
            } else {
                &solid_mid_expected
            };
            let source_index = (y * 4 + x % 4) * 4;
            let offset = (y * 5 + x) * 4;
            assert_eq!(
                &frame.rgba()[offset..offset + 4],
                &source[source_index..source_index + 4],
                "BC6H pixel ({x},{y})"
            );
        }
    }

    // BC6H and BC7 DFD validation mirrors the other block formats.
    let bc6h = build_ktx2(143, 4, 4, &gradient_block);
    assert!(decode_ktx2(&bc6h).is_ok());
    let mut bad = bc6h.clone();
    bad[OFF_DFD_WORD2] = 134;
    expect_decode(decode_ktx2(&bad), "color model");
    let mut bad = bc6h.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = bc6h.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0xC0;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = bc6h.clone();
    bad[OFF_DFD_SAMPLE0 + 8] = 1;
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = bc6h.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 12, 0x3F80_0001);
    expect_decode(decode_ktx2(&bad), "range");

    let bc6h_sfloat = build_ktx2(144, 4, 4, &sf16_block);
    assert!(decode_ktx2(&bc6h_sfloat).is_ok());
    let mut bad = bc6h_sfloat.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0x80;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = bc6h_sfloat.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 8, 0);
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = bc6h_sfloat.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 8, 0xBF7F_FFFF);
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = bc6h_sfloat.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 12, u32::MAX);
    expect_decode(decode_ktx2(&bad), "range");

    let bc7_unorm = build_ktx2(145, 4, 4, &bc7_block);
    assert!(decode_ktx2(&bc7_unorm).is_ok());
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_WORD2] = 133;
    expect_decode(decode_ktx2(&bad), "color model");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_WORD2 + 2] = 2;
    expect_decode(decode_ktx2(&bad), "transfer function");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 2] = 63;
    expect_decode(decode_ktx2(&bad), "bit length");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 1;
    expect_decode(decode_ktx2(&bad), "channel");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bit offset");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 4] = 1;
    expect_decode(decode_ktx2(&bad), "sample positions");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 8] = 1;
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = bc7_unorm.clone();
    bad[OFF_DFD_SAMPLE0 + 12] = 0;
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = bc7_unorm.clone();
    put_u32(&mut bad, OFF_DFD_WORD4, 8);
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = bc7_unorm.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 2 | (24 << 16));
    expect_decode(decode_ktx2(&bad), "sample count");
    let mut bad = bc7_unorm.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 8);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 8);
    expect_decode(decode_ktx2(&bad), "multiple of the 16-byte block size");

    let bc7_srgb = build_ktx2(146, 4, 4, &bc7_block);
    let mut bad = bc7_srgb.clone();
    bad[OFF_DFD_WORD2 + 2] = 1;
    expect_decode(decode_ktx2(&bad), "transfer function");
    let mut bad = bc7_srgb.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0x10;
    expect_decode(decode_ktx2(&bad), "qualifiers");
}

#[test]
fn ktx2_rejects_compressed_dfd_and_level_index_errors() {
    let bc1 = bc1_block(0x001F, 0xF800, &[0; 16]);
    let valid = build_ktx2(133, 4, 4, &bc1);
    assert_eq!(
        u32::from_le_bytes(valid[OFF_DFD_OFFSET..OFF_DFD_OFFSET + 4].try_into().unwrap()),
        104
    );
    assert_eq!(
        u32::from_le_bytes(valid[OFF_DFD_LENGTH..OFF_DFD_LENGTH + 4].try_into().unwrap()),
        44
    );
    assert_eq!(
        u64::from_le_bytes(valid[OFF_LEVEL0_OFFSET..OFF_LEVEL0_OFFSET + 8].try_into().unwrap()),
        152
    );
    assert_eq!(
        u64::from_le_bytes(valid[OFF_LEVEL0_LENGTH..OFF_LEVEL0_LENGTH + 8].try_into().unwrap()),
        8
    );
    assert!(decode_ktx2(&valid).is_ok());
    let probe = probe_media(&valid).unwrap();
    assert_eq!(probe.image_vk_format, Some(133));
    assert_eq!(probe.video_bits_per_pixel, Some(4));

    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2] = 1;
    expect_decode(decode_ktx2(&bad), "color model");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2] = 130;
    expect_decode(decode_ktx2(&bad), "color model");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 2] = 2;
    expect_decode(decode_ktx2(&bad), "transfer function");
    let mut srgb = build_ktx2(134, 4, 4, &bc1);
    srgb[OFF_DFD_WORD2 + 2] = 1;
    expect_decode(decode_ktx2(&srgb), "transfer function");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 3] = 2;
    expect_decode(decode_ktx2(&bad), "flags");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 3] = 1;
    expect_unsupported(decode_ktx2(&bad), "premultiplied");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD3, 0);
    expect_decode(decode_ktx2(&bad), "texel block dimensions");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD3, 0x0000_0302);
    expect_decode(decode_ktx2(&bad), "texel block dimensions");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD4, 16);
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD4 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 2 | (24 << 16));
    expect_decode(decode_ktx2(&bad), "sample count");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 2] = 7;
    expect_decode(decode_ktx2(&bad), "bit length");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bit offset");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0;
    expect_decode(decode_ktx2(&bad), "channel");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 4] = 1;
    expect_decode(decode_ktx2(&bad), "sample positions");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 8] = 1;
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 12, 255);
    expect_decode(decode_ktx2(&bad), "range");

    // BC3 SRGB alpha samples must carry the LINEAR qualifier.
    let alpha_indices: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 0, 1, 2, 3, 4, 5, 6, 7];
    let mut bc3 = bc4_block(200, 100, &alpha_indices);
    bc3.extend_from_slice(&bc1_block(0xFFFF, 0x0000, &[0; 16]));
    let bc3_srgb = build_ktx2(138, 4, 4, &bc3);
    let mut bad = bc3_srgb.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 15;
    expect_decode(decode_ktx2(&bad), "channel");
    assert!(decode_ktx2(&bc3_srgb).is_ok());

    // BC5 channels must be red then green at offsets 0/64.
    let mut bc5 = bc4_block(255, 0, &[0; 16]);
    bc5.extend_from_slice(&bc4_block(0, 255, &[0; 16]));
    let mut bad = build_ktx2(141, 4, 4, &bc5);
    bad[OFF_DFD_SAMPLE0 + 3] = 1;
    bad[OFF_DFD_SAMPLE0 + 16 + 3] = 0;
    expect_decode(decode_ktx2(&bad), "channel");

    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_TYPE_SIZE, 2);
    expect_decode(decode_ktx2(&bad), "typesize");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_LEVELS, 0);
    expect_decode(decode_ktx2(&bad), "levelcount 0");

    let mut truncated = valid.clone();
    truncated.pop();
    expect_decode(decode_ktx2(&truncated), "truncated");
    expect_decode(probe_media(&truncated), "truncated");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 16);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 16);
    expect_decode(decode_ktx2(&bad), "level 0 data size");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 4);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 4);
    expect_decode(decode_ktx2(&bad), "multiple of the 8-byte block size");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 148);
    expect_decode(decode_ktx2(&bad), "aligned to 8 bytes");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 104);
    expect_decode(decode_ktx2(&bad), "overlaps");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 999_999);
    expect_decode(decode_ktx2(&bad), "truncated");

    let trailing = [0xAAu8; 8];
    let multi = build_ktx2_with_metadata(133, 4, 4, &bc1, &[], &[&trailing]);
    let frame = decode_ktx2(&multi).unwrap();
    assert_eq!(&frame.rgba()[0..4], &[0, 0, 255, 255]);
    assert_eq!(probe_media(&multi).unwrap().image_mip_levels, Some(2));
    let level1_length = 80 + 24 + 8;
    let mut bad = multi.clone();
    put_u64(&mut bad, level1_length, 3);
    put_u64(&mut bad, level1_length + 8, 3);
    expect_decode(decode_ktx2(&bad), "multiple of the 8-byte block size");
}

#[test]
fn ktx2_rejects_unsupported_compressed_formats() {
    let bc1 = bc1_block(0x001F, 0xF800, &[0; 16]);
    let valid = build_ktx2(133, 4, 4, &bc1);
    for vk_format in [135u32, 136, 140, 142, 147, 157] {
        let mut bytes = valid.clone();
        put_u32(&mut bytes, OFF_VK_FORMAT, vk_format);
        expect_unsupported(
            decode_ktx2(&bytes),
            &format!("vkformat {vk_format}"),
        );
        expect_unsupported(probe_media(&bytes), "not supported");
    }
    for (scheme, fragment) in [(1u32, "basislz"), (2, "zstandard"), (3, "zlib")] {
        let mut bytes = valid.clone();
        put_u32(&mut bytes, OFF_SCHEME, scheme);
        expect_unsupported(decode_ktx2(&bytes), fragment);
        expect_unsupported(probe_media(&bytes), fragment);
    }
}
