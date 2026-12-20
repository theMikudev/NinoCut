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

struct FormatSpec {
    vk_format: u32,
    bytes_per_pixel: u8,
    channels: &'static [u8],
    srgb: bool,
}

fn format_spec(vk_format: u32) -> FormatSpec {
    match vk_format {
        9 => FormatSpec {
            vk_format,
            bytes_per_pixel: 1,
            channels: &[0],
            srgb: false,
        },
        16 => FormatSpec {
            vk_format,
            bytes_per_pixel: 2,
            channels: &[0, 1],
            srgb: false,
        },
        23 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[0, 1, 2],
            srgb: false,
        },
        29 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[0, 1, 2],
            srgb: true,
        },
        30 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[2, 1, 0],
            srgb: false,
        },
        36 => FormatSpec {
            vk_format,
            bytes_per_pixel: 3,
            channels: &[2, 1, 0],
            srgb: true,
        },
        37 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[0, 1, 2, 15],
            srgb: false,
        },
        43 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[0, 1, 2, 15],
            srgb: true,
        },
        44 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[2, 1, 0, 15],
            srgb: false,
        },
        50 => FormatSpec {
            vk_format,
            bytes_per_pixel: 4,
            channels: &[2, 1, 0, 15],
            srgb: true,
        },
        _ => panic!("unsupported test vkFormat {vk_format}"),
    }
}

fn alignment(bytes_per_pixel: u8) -> usize {
    match bytes_per_pixel {
        3 => 12,
        _ => 4,
    }
}

fn build_dfd(spec: &FormatSpec) -> Vec<u8> {
    let block_bytes = 24 + 16 * spec.channels.len();
    let mut dfd = Vec::new();
    push_u32(&mut dfd, (4 + block_bytes) as u32);
    push_u32(&mut dfd, 0); // vendorId 0, descriptorType 0
    push_u32(&mut dfd, 2 | ((block_bytes as u32) << 16));
    let transfer = if spec.srgb { 2u32 } else { 1u32 };
    push_u32(&mut dfd, 1 | (1 << 8) | (transfer << 16));
    push_u32(&mut dfd, 0);
    push_u32(&mut dfd, u32::from(spec.bytes_per_pixel));
    push_u32(&mut dfd, 0);
    for (byte_index, channel) in spec.channels.iter().enumerate() {
        let channel_byte = if *channel == 15 && spec.srgb {
            channel | 0x10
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
    let expected_level0 = width as usize * height as usize * spec.bytes_per_pixel as usize;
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
    expect_unsupported(decode_ktx2(&bytes), "vkformat_undefined");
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
