//! M35 KTX2 ETC2 compressed texture decode v1 coverage: pure-Rust ETC1
//! individual/differential, ETC2 T/H/planar, EAC alpha, partial-block crop,
//! sRGB raw-byte passthrough, probe metadata, typed unsupported and malformed
//! errors, trailing mip validation, and determinism.

use ninocut_codec::{CodecError, Frame, decode_ktx2, probe_media};

const IDENTIFIER: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

const OFF_VK_FORMAT: usize = 12;
const OFF_TYPE_SIZE: usize = 16;
const OFF_LEVELS: usize = 40;
const OFF_DFD_OFFSET: usize = 48;
const OFF_DFD_LENGTH: usize = 52;
const OFF_LEVEL0_OFFSET: usize = 80;
const OFF_LEVEL0_LENGTH: usize = 88;
const OFF_LEVEL0_UNCOMPRESSED: usize = 96;
const OFF_DFD_WORD1: usize = 112;
const OFF_DFD_WORD2: usize = 116;
const OFF_DFD_WORD3: usize = 120;
const OFF_DFD_WORD4: usize = 124;
const OFF_DFD_SAMPLE0: usize = 132;

const INDIV_REF_WORD: &str = "4eb39881ccccaaaa";
const INDIV_REF_EXPECTED: &str =
    "56cdabff56cdabff56cdabff56cdabff80f7d5ff80f7d5ff80f7d5ff80f7d5ff\
     ec3186ffec3186ffec3186ffec3186ffe62b80ffe62b80ffe62b80ffe62b80ff";
const EAC_REF_WORD: &str = "672d053977053977";
const EAC_REF_ALPHA: [u8; 16] = [
    101, 103, 101, 103, 99, 105, 99, 105, 97, 107, 97, 107, 83, 121, 83, 121,
];
const EAC_MULT0_ALPHA: [u8; 16] = [103; 16];
const EAC_CLAMP_LOW_ALPHA: [u8; 16] = [
    0, 35, 0, 35, 0, 80, 0, 80, 0, 125, 0, 125, 0, 215, 0, 215,
];
const EAC_CLAMP_HIGH_ALPHA: [u8; 16] = [
    205, 255, 205, 255, 160, 255, 160, 255, 115, 255, 115, 255, 25, 255, 25, 255,
];
const YELLOW_T_WORD: &str = "fbf000fb00000000";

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
    block_bytes: u8,
    srgb: bool,
    samples: &'static [(u32, u8, u8)],
}

fn format_spec(vk_format: u32) -> FormatSpec {
    match vk_format {
        147 => FormatSpec {
            block_bytes: 8,
            srgb: false,
            samples: &[(0, 64, 2)],
        },
        148 => FormatSpec {
            block_bytes: 8,
            srgb: true,
            samples: &[(0, 64, 2)],
        },
        151 => FormatSpec {
            block_bytes: 16,
            srgb: false,
            samples: &[(0, 64, 15), (64, 64, 2)],
        },
        152 => FormatSpec {
            block_bytes: 16,
            srgb: true,
            samples: &[(0, 64, 15), (64, 64, 2)],
        },
        _ => panic!("unsupported test vkFormat {vk_format}"),
    }
}

fn build_dfd(spec: &FormatSpec) -> Vec<u8> {
    let block_bytes = 24 + 16 * spec.samples.len();
    let mut dfd = Vec::new();
    push_u32(&mut dfd, (4 + block_bytes) as u32);
    push_u32(&mut dfd, 0); // vendorId 0, descriptorType 0
    push_u32(&mut dfd, 2 | ((block_bytes as u32) << 16));
    let transfer = if spec.srgb { 2u32 } else { 1u32 };
    push_u32(&mut dfd, 161 | (1 << 8) | (transfer << 16));
    push_u32(&mut dfd, 0x0000_0303);
    push_u32(&mut dfd, u32::from(spec.block_bytes));
    push_u32(&mut dfd, 0);
    for &(bit_offset, bit_length, channel) in spec.samples {
        let channel_byte = if channel == 15 && spec.srgb {
            channel | 0x10
        } else {
            channel
        };
        push_u32(
            &mut dfd,
            bit_offset
                | ((u32::from(bit_length) - 1) << 16)
                | (u32::from(channel_byte) << 24),
        );
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, u32::MAX);
    }
    assert_eq!(dfd.len(), 4 + block_bytes);
    dfd
}

fn build_ktx2_with_levels(
    vk_format: u32,
    width: u32,
    height: u32,
    level0: &[u8],
    trailing_levels: &[&[u8]],
) -> Vec<u8> {
    let spec = format_spec(vk_format);
    let expected_level0 = ((width as usize + 3) / 4)
        * ((height as usize + 3) / 4)
        * usize::from(spec.block_bytes);
    assert_eq!(level0.len(), expected_level0);
    let level_count = 1 + trailing_levels.len() as u32;
    let index_end = 80 + 24 * level_count as usize;
    let dfd = build_dfd(&spec);
    let dfd_offset = index_end;
    let dfd_end = dfd_offset + dfd.len();
    let align = usize::from(spec.block_bytes);
    let level0_offset = (dfd_end + align - 1) / align * align;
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
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u64(&mut bytes, 0);
    push_u64(&mut bytes, 0);
    for (offset, data) in &level_entries {
        push_u64(&mut bytes, *offset as u64);
        push_u64(&mut bytes, data.len() as u64);
        push_u64(&mut bytes, data.len() as u64);
    }
    bytes.extend_from_slice(&dfd);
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
    build_ktx2_with_levels(vk_format, width, height, level0, &[])
}

fn rgba_block(alpha_word_hex: &str, color_word_hex: &str) -> Vec<u8> {
    let mut block = from_hex(alpha_word_hex);
    block.extend_from_slice(&from_hex(color_word_hex));
    block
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

fn assert_rgba_from_alpha(frame: &Frame, alphas: &[u8]) {
    let mut expected = Vec::with_capacity(alphas.len() * 4);
    for &alpha in alphas {
        expected.extend_from_slice(&[255, 255, 0, alpha]);
    }
    assert_eq!(frame.rgba(), expected.as_slice());
}

#[test]
fn etc2_rgb_spec_reference_vectors() {
    let vectors: &[(&str, &str, &str)] = &[
        ("individual table 4 reference", "4eb39881ccccaaaa", "56cdabff56cdabff56cdabff56cdabff80f7d5ff80f7d5ff80f7d5ff80f7d5ffec3186ffec3186ffec3186ffec3186ffe62b80ffe62b80ffe62b80ffe62b80ff"),
        ("differential reference", "e42218ceccccaaaa", "ff4239ffff4239ffd33e25ffd33e25ffff8b82ffff8b82fff05b42fff05b42ffc60000ffc60000ffb9240bffb9240bff7d0000ff7d0000ff9c0700ff9c0700ff"),
        ("T mode reference", "f9184cdbccccaaaa", "dd1188ffdd1188ffdd1188ffdd1188ff64ecfdff64ecfdff64ecfdff64ecfdff44ccddff44ccddff44ccddff44ccddff24acbdff24acbdff24acbdff24acbdff"),
        ("H mode reference", "38f911a35a3c3c5a", "8721baff122334ff8721baff122334ff67019aff324354ff324354ff67019aff324354ff67019aff67019aff324354ff122334ff8721baff122334ff8721baff"),
        ("H mode ordering reference", "11f238d35a3c3c5a", "2d3e4fff6c069fff2d3e4fff6c069fff172839ff821cb5ff821cb5ff172839ff821cb5ff172839ff172839ff821cb5ff6c069fff2d3e4fff6c069fff2d3e4fff"),
        ("planar mode reference", "1901fb660b2d1c2d", "3081fbff5763e2ff7e46c9ffa428afff4d99eaff737bd1ff9a5eb7ffc1409eff69b1d9ff9093bfffb776a6ffdd588dff86c9c7ffacabaeffd38e95fffa707cff"),
        ("T solid yellow", "fbf000fb00000000", "ffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ffffff00ff"),
    ];
    for &(name, word, expected) in vectors {
        let bytes = build_ktx2(147, 4, 4, &from_hex(word));
        let frame = decode_ktx2(&bytes).expect(name);
        assert_eq!(frame.width(), 4, "{name}");
        assert_eq!(frame.height(), 4, "{name}");
        let expected_bytes = from_hex(expected);
        assert_eq!(frame.rgba(), expected_bytes.as_slice(), "{name}");
        let again = decode_ktx2(&bytes).expect(name);
        assert_eq!(frame, again, "{name} must decode deterministically");
    }

    // ETC1 individual mode across all eight modifier table indices.
    let table_vectors: &[(&str, &str)] = &[
        ("88888800ccccaaaa", "8a8a8aff8a8a8aff8a8a8aff8a8a8aff909090ff909090ff909090ff909090ff868686ff868686ff868686ff868686ff808080ff808080ff808080ff808080ff"),
        ("88888824ccccaaaa", "8d8d8dff8d8d8dff8d8d8dff8d8d8dff999999ff999999ff999999ff999999ff838383ff838383ff838383ff838383ff777777ff777777ff777777ff777777ff"),
        ("88888848ccccaaaa", "919191ff919191ff919191ff919191ffa5a5a5ffa5a5a5ffa5a5a5ffa5a5a5ff7f7f7fff7f7f7fff7f7f7fff7f7f7fff6b6b6bff6b6b6bff6b6b6bff6b6b6bff"),
        ("8888886cccccaaaa", "959595ff959595ff959595ff959595ffb2b2b2ffb2b2b2ffb2b2b2ffb2b2b2ff7b7b7bff7b7b7bff7b7b7bff7b7b7bff5e5e5eff5e5e5eff5e5e5eff5e5e5eff"),
        ("88888890ccccaaaa", "9a9a9aff9a9a9aff9a9a9aff9a9a9affc4c4c4ffc4c4c4ffc4c4c4ffc4c4c4ff767676ff767676ff767676ff767676ff4c4c4cff4c4c4cff4c4c4cff4c4c4cff"),
        ("888888b4ccccaaaa", "a0a0a0ffa0a0a0ffa0a0a0ffa0a0a0ffd8d8d8ffd8d8d8ffd8d8d8ffd8d8d8ff707070ff707070ff707070ff707070ff383838ff383838ff383838ff383838ff"),
        ("888888d8ccccaaaa", "a9a9a9ffa9a9a9ffa9a9a9ffa9a9a9fff2f2f2fff2f2f2fff2f2f2fff2f2f2ff676767ff676767ff676767ff676767ff1e1e1eff1e1e1eff1e1e1eff1e1e1eff"),
        ("888888fcccccaaaa", "b7b7b7ffb7b7b7ffb7b7b7ffb7b7b7ffffffffffffffffffffffffffffffffff595959ff595959ff595959ff595959ff000000ff000000ff000000ff000000ff"),
    ];
    for &(word, expected) in table_vectors {
        let frame = decode_ktx2(&build_ktx2(147, 4, 4, &from_hex(word))).unwrap();
        let expected_bytes = from_hex(expected);
        assert_eq!(
            frame.rgba(),
            expected_bytes.as_slice(),
            "ETC1 modifier table coverage {word}"
        );
    }
}

#[test]
fn etc2_rgba_eac_reference_clamp_and_crop() {
    let cases: &[(&str, &[u8])] = &[
        (EAC_REF_WORD, &EAC_REF_ALPHA[..]),
        ("670d053977053977", &EAC_MULT0_ALPHA[..]),
        ("05f0053977053977", &EAC_CLAMP_LOW_ALPHA[..]),
        ("faf0053977053977", &EAC_CLAMP_HIGH_ALPHA[..]),
    ];
    for &(alpha_word, expected_alpha) in cases {
        let block = rgba_block(alpha_word, YELLOW_T_WORD);
        let frame = decode_ktx2(&build_ktx2(151, 4, 4, &block)).unwrap();
        assert_eq!(frame.width(), 4);
        assert_eq!(frame.height(), 4);
        assert_rgba_from_alpha(&frame, expected_alpha);
    }

    // Partial blocks crop to the requested width/height.
    let block = rgba_block(EAC_REF_WORD, YELLOW_T_WORD);
    let crop = decode_ktx2(&build_ktx2(151, 3, 2, &block)).unwrap();
    assert_eq!((crop.width(), crop.height()), (3, 2));
    let mut expected = Vec::new();
    for y in 0..2usize {
        for x in 0..3usize {
            expected.extend_from_slice(&[255, 255, 0, EAC_REF_ALPHA[y * 4 + x]]);
        }
    }
    assert_eq!(crop.rgba(), expected.as_slice());
}

#[test]
fn etc2_rgb_partial_blocks_crop() {
    let mut level = from_hex("2222220000000000");
    level.extend_from_slice(&from_hex("3333330000000000"));
    let frame = decode_ktx2(&build_ktx2(147, 5, 3, &level)).unwrap();
    assert_eq!((frame.width(), frame.height()), (5, 3));
    let mut expected = Vec::new();
    for _y in 0..3 {
        for x in 0..5 {
            let value = if x < 4 { 0x24 } else { 0x35 };
            expected.extend_from_slice(&[value, value, value, 255]);
        }
    }
    assert_eq!(frame.rgba(), expected.as_slice());

    let small = decode_ktx2(&build_ktx2(147, 3, 2, &from_hex("1111110000000000"))).unwrap();
    assert_eq!((small.width(), small.height()), (3, 2));
    let expected_small: Vec<u8> = [0x13u8, 0x13, 0x13, 255].repeat(6);
    assert_eq!(small.rgba(), expected_small.as_slice());
}

#[test]
fn etc2_srgb_variants_and_probe_metadata() {
    let rgb_level = from_hex(INDIV_REF_WORD);
    let rgb_unorm = build_ktx2(147, 4, 4, &rgb_level);
    let rgb_srgb = build_ktx2(148, 4, 4, &rgb_level);
    let unorm = decode_ktx2(&rgb_unorm).unwrap();
    let srgb = decode_ktx2(&rgb_srgb).unwrap();
    assert_eq!(unorm, srgb, "sRGB bytes must be returned unchanged");
    let expected = from_hex(INDIV_REF_EXPECTED);
    assert_eq!(unorm.rgba(), expected.as_slice());
    assert_eq!(srgb.rgba(), expected.as_slice());

    for (bytes, vk_format, bits, compression, pixel_format) in [
        (&rgb_unorm, 147u32, 4u16, "etc2", "ETC2_R8G8B8_UNORM"),
        (&rgb_srgb, 148u32, 4u16, "etc2", "ETC2_R8G8B8_SRGB"),
    ] {
        let probe = probe_media(bytes).unwrap();
        assert_eq!(probe.width, Some(4));
        assert_eq!(probe.height, Some(4));
        assert!(probe.has_video);
        assert_eq!(probe.video_codec.as_deref(), Some("ktx2"));
        assert_eq!(probe.image_vk_format, Some(vk_format));
        assert_eq!(probe.image_type_size, Some(1));
        assert_eq!(probe.image_mip_levels, Some(1));
        assert_eq!(probe.video_bits_per_pixel, Some(bits));
        assert_eq!(probe.image_compression.as_deref(), Some(compression));
        assert_eq!(probe.video_pixel_format.as_deref(), Some(pixel_format));
    }

    let rgba_level = rgba_block(EAC_REF_WORD, YELLOW_T_WORD);
    let rgba_unorm = build_ktx2(151, 4, 4, &rgba_level);
    let rgba_srgb = build_ktx2(152, 4, 4, &rgba_level);
    let unorm_frame = decode_ktx2(&rgba_unorm).unwrap();
    let srgb_frame = decode_ktx2(&rgba_srgb).unwrap();
    assert_eq!(unorm_frame, srgb_frame);
    assert_rgba_from_alpha(&unorm_frame, &EAC_REF_ALPHA);
    assert_rgba_from_alpha(&srgb_frame, &EAC_REF_ALPHA);

    for (bytes, vk_format, bits, compression, pixel_format) in [
        (
            &rgba_unorm,
            151u32,
            8u16,
            "etc2a",
            "ETC2_R8G8B8A8_UNORM",
        ),
        (&rgba_srgb, 152u32, 8u16, "etc2a", "ETC2_R8G8B8A8_SRGB"),
    ] {
        let probe = probe_media(bytes).unwrap();
        assert_eq!(probe.width, Some(4));
        assert_eq!(probe.height, Some(4));
        assert!(probe.has_video);
        assert_eq!(probe.video_codec.as_deref(), Some("ktx2"));
        assert_eq!(probe.image_vk_format, Some(vk_format));
        assert_eq!(probe.image_type_size, Some(1));
        assert_eq!(probe.image_mip_levels, Some(1));
        assert_eq!(probe.video_bits_per_pixel, Some(bits));
        assert_eq!(probe.image_compression.as_deref(), Some(compression));
        assert_eq!(probe.video_pixel_format.as_deref(), Some(pixel_format));
    }
}

#[test]
fn etc2_rejects_unsupported_formats() {
    let rgb_level = from_hex(INDIV_REF_WORD);
    let valid = build_ktx2(147, 4, 4, &rgb_level);
    for vk_format in [149u32, 150] {
        let mut bad = valid.clone();
        put_u32(&mut bad, OFF_VK_FORMAT, vk_format);
        expect_unsupported(decode_ktx2(&bad), "149/150");
        expect_unsupported(decode_ktx2(&bad), "punchthrough");
        expect_unsupported(probe_media(&bad), "not supported");
    }
    for vk_format in [153u32, 154] {
        let mut bad = valid.clone();
        put_u32(&mut bad, OFF_VK_FORMAT, vk_format);
        expect_unsupported(decode_ktx2(&bad), "153/154");
        expect_unsupported(decode_ktx2(&bad), "r11");
        expect_unsupported(probe_media(&bad), "not supported");
    }
    for vk_format in [155u32, 156] {
        let mut bad = valid.clone();
        put_u32(&mut bad, OFF_VK_FORMAT, vk_format);
        expect_unsupported(decode_ktx2(&bad), "155/156");
        expect_unsupported(decode_ktx2(&bad), "r11g11");
        expect_unsupported(probe_media(&bad), "not supported");
    }
    for vk_format in [0u32, 100, 157, 158] {
        let mut bad = valid.clone();
        put_u32(&mut bad, OFF_VK_FORMAT, vk_format);
        expect_unsupported(decode_ktx2(&bad), "not supported");
        expect_unsupported(probe_media(&bad), "not supported");
    }
}

#[test]
fn etc2_rejects_malformed_dfd_and_levels() {
    let rgb_level = from_hex(INDIV_REF_WORD);
    let valid = build_ktx2(147, 4, 4, &rgb_level);
    assert_eq!(
        u32::from_le_bytes(valid[OFF_DFD_OFFSET..OFF_DFD_OFFSET + 4].try_into().unwrap()),
        104
    );
    assert_eq!(
        u32::from_le_bytes(valid[OFF_DFD_LENGTH..OFF_DFD_LENGTH + 4].try_into().unwrap()),
        44
    );
    assert_eq!(
        u64::from_le_bytes(
            valid[OFF_LEVEL0_OFFSET..OFF_LEVEL0_OFFSET + 8]
                .try_into()
                .unwrap()
        ),
        152
    );
    assert_eq!(
        u64::from_le_bytes(
            valid[OFF_LEVEL0_LENGTH..OFF_LEVEL0_LENGTH + 8]
                .try_into()
                .unwrap()
        ),
        8
    );

    let rgba_level = rgba_block(EAC_REF_WORD, YELLOW_T_WORD);
    let valid_rgba = build_ktx2(151, 4, 4, &rgba_level);
    assert_eq!(
        u32::from_le_bytes(
            valid_rgba[OFF_DFD_LENGTH..OFF_DFD_LENGTH + 4]
                .try_into()
                .unwrap()
        ),
        60
    );
    assert_eq!(
        u64::from_le_bytes(
            valid_rgba[OFF_LEVEL0_OFFSET..OFF_LEVEL0_OFFSET + 8]
                .try_into()
                .unwrap()
        ),
        176
    );
    assert_eq!(
        u64::from_le_bytes(
            valid_rgba[OFF_LEVEL0_LENGTH..OFF_LEVEL0_LENGTH + 8]
                .try_into()
                .unwrap()
        ),
        16
    );

    // DFD color model must be KHR_DF_MODEL_ETC2 (161).
    for model in [1u8, 128, 134, 160, 162] {
        let mut bad = valid.clone();
        bad[OFF_DFD_WORD2] = model;
        expect_decode(decode_ktx2(&bad), "color model");
    }

    // Transfer function must match the sRGB flag.
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 2] = 2;
    expect_decode(decode_ktx2(&bad), "transfer function");
    let srgb = build_ktx2(148, 4, 4, &rgb_level);
    assert!(decode_ktx2(&srgb).is_ok());
    let mut bad = srgb.clone();
    bad[OFF_DFD_WORD2 + 2] = 1;
    expect_decode(decode_ktx2(&bad), "transfer function");
    let mut bad = srgb.clone();
    bad[OFF_DFD_WORD2 + 2] = 0;
    expect_decode(decode_ktx2(&bad), "transfer function");

    // DFD flags: premultiplied is typed unsupported, reserved bits are Decode.
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 3] = 1;
    expect_unsupported(decode_ktx2(&bad), "premultiplied");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD2 + 3] = 2;
    expect_decode(decode_ktx2(&bad), "flags");

    // Texel block dimensions must be 4x4x1 (0x00000303).
    for dims in [0u32, 0x0000_0302, 0x0000_0304, 0x0001_0303] {
        let mut bad = valid.clone();
        put_u32(&mut bad, OFF_DFD_WORD3, dims);
        expect_decode(decode_ktx2(&bad), "texel block dimensions");
    }

    // bytesPlane0 must be 8 for ETC2_R8G8B8 and 16 for ETC2_R8G8B8A8.
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD4, 16);
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid.clone();
    bad[OFF_DFD_WORD4 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bytesplane");
    let mut bad = valid_rgba.clone();
    put_u32(&mut bad, OFF_DFD_WORD4, 8);
    expect_decode(decode_ktx2(&bad), "bytesplane");

    // Sample count must match one COLOR sample (RGB) or ALPHA+COLOR (RGBA).
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 2 | (24 << 16));
    expect_decode(decode_ktx2(&bad), "sample count");
    let mut bad = valid_rgba.clone();
    put_u32(&mut bad, OFF_DFD_WORD1, 2 | (24 << 16));
    expect_decode(decode_ktx2(&bad), "sample count");

    // Per-sample bit length, bit offset, channel/qualifiers, positions, range.
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 2] = 31;
    expect_decode(decode_ktx2(&bad), "bit length");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bit offset");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 16 + 1] = 1;
    expect_decode(decode_ktx2(&bad), "bit offset");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 0;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 16 + 3] = 0;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 2;
    bad[OFF_DFD_SAMPLE0 + 16 + 3] = 15;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 4] = 1;
    expect_decode(decode_ktx2(&bad), "sample positions");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 16 + 4] = 1;
    expect_decode(decode_ktx2(&bad), "sample positions");
    let mut bad = valid.clone();
    bad[OFF_DFD_SAMPLE0 + 8] = 1;
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_DFD_SAMPLE0 + 12, 255);
    expect_decode(decode_ktx2(&bad), "range");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 16 + 8] = 1;
    expect_decode(decode_ktx2(&bad), "range");

    // SRGB RGBA alpha sample must carry the LINEAR qualifier; UNORM must not.
    let srgb_rgba = build_ktx2(152, 4, 4, &rgba_level);
    assert!(decode_ktx2(&srgb_rgba).is_ok());
    let mut bad = srgb_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 15;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");
    let mut bad = valid_rgba.clone();
    bad[OFF_DFD_SAMPLE0 + 3] = 15 | 0x10;
    expect_decode(decode_ktx2(&bad), "channel/qualifiers");

    // typeSize, levelCount, level sizes, alignment, overlaps, bounds.
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_TYPE_SIZE, 2);
    expect_decode(decode_ktx2(&bad), "typesize");
    let mut bad = valid.clone();
    put_u32(&mut bad, OFF_LEVELS, 0);
    expect_decode(decode_ktx2(&bad), "levelcount 0");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 4);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 4);
    expect_decode(decode_ktx2(&bad), "multiple of the 8-byte block size");
    let mut bad = valid_rgba.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 24);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 24);
    expect_decode(decode_ktx2(&bad), "multiple of the 16-byte block size");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_LENGTH, 16);
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 16);
    expect_decode(decode_ktx2(&bad), "level 0 data size");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_UNCOMPRESSED, 16);
    expect_decode(decode_ktx2(&bad), "must equal uncompressedbytelength");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 148);
    expect_decode(decode_ktx2(&bad), "aligned to 8 bytes");
    let mut bad = valid_rgba.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 180);
    bad.resize(bad.len() + 16, 0);
    expect_decode(decode_ktx2(&bad), "aligned to 16 bytes");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 104);
    expect_decode(decode_ktx2(&bad), "overlaps");
    let mut bad = valid.clone();
    put_u64(&mut bad, OFF_LEVEL0_OFFSET, 999_999);
    expect_decode(decode_ktx2(&bad), "truncated");

    let mut truncated = valid.clone();
    truncated.pop();
    expect_decode(decode_ktx2(&truncated), "truncated");
    expect_decode(probe_media(&truncated), "truncated");
}

#[test]
fn etc2_determinism_and_trailing_mip_validation() {
    let rgb_level = from_hex(INDIV_REF_WORD);
    let single = build_ktx2(147, 4, 4, &rgb_level);
    let trailing = [0u8; 8];
    let multi = build_ktx2_with_levels(147, 4, 4, &rgb_level, &[&trailing]);
    let first = decode_ktx2(&multi).unwrap();
    assert_eq!(first, decode_ktx2(&single).unwrap());
    assert_eq!(first, decode_ktx2(&multi).unwrap());
    let probe = probe_media(&multi).unwrap();
    assert_eq!(probe.image_mip_levels, Some(2));
    assert_eq!(probe.image_vk_format, Some(147));
    assert_eq!(probe.video_bits_per_pixel, Some(4));
    assert_eq!(probe.image_compression.as_deref(), Some("etc2"));
    assert_eq!(
        probe.video_pixel_format.as_deref(),
        Some("ETC2_R8G8B8_UNORM")
    );

    let level1_length_offset = 80 + 24 + 8;
    let mut bad = multi.clone();
    put_u64(&mut bad, level1_length_offset, 3);
    put_u64(&mut bad, level1_length_offset + 8, 3);
    expect_decode(decode_ktx2(&bad), "multiple of the 8-byte block size");

    let rgba_level = rgba_block(EAC_REF_WORD, YELLOW_T_WORD);
    let trailing_rgba = [0u8; 16];
    let multi_rgba = build_ktx2_with_levels(151, 4, 4, &rgba_level, &[&trailing_rgba]);
    let frame = decode_ktx2(&multi_rgba).unwrap();
    assert_eq!(
        frame,
        decode_ktx2(&build_ktx2(151, 4, 4, &rgba_level)).unwrap()
    );
    let mut bad = multi_rgba.clone();
    put_u64(&mut bad, level1_length_offset, 8);
    put_u64(&mut bad, level1_length_offset + 8, 8);
    expect_decode(decode_ktx2(&bad), "multiple of the 16-byte block size");
}
