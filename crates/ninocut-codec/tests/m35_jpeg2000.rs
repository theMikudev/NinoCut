//! M35 codec coverage: JPEG 2000 (JP2/J2K) decode, deterministic lossless
//! encode, header-only probe, strict rejection, and resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_JPEG2000_DIMENSION, MAX_JPEG2000_INPUT_BYTES,
    MAX_JPEG2000_OUTPUT_BYTES, MAX_JPEG2000_PIXELS, MAX_JPEG2000_WORKING_BYTES,
    decode_jpeg2000, encode_jpeg2000, encode_jpeg2000_j2k, probe_media, probe_media_path,
    probe_path,
};

const RGB8_JP2: &[u8] = include_bytes!("fixtures/jpeg2000_rgb8.jp2");
const RGB8_J2K: &[u8] = include_bytes!("fixtures/jpeg2000_rgb8.j2k");
const RGBA8_JP2: &[u8] = include_bytes!("fixtures/jpeg2000_rgba8.jp2");
const GRAY8_JP2: &[u8] = include_bytes!("fixtures/jpeg2000_gray8.jp2");
const GRAY16_JP2: &[u8] = include_bytes!("fixtures/jpeg2000_gray16.jp2");
const LOSSY97_JP2: &[u8] = include_bytes!("fixtures/jpeg2000_lossy97.jp2");

const JP2_SIGNATURE: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a,
];
const J2K_SIGNATURE: [u8; 4] = [0xff, 0x4f, 0xff, 0x51];
const ALPHA_BY_X: [u8; 8] = [255, 128, 0, 64, 200, 17, 91, 255];
const GRAY16_8BIT: [u8; 8] = [0, 1, 2, 127, 254, 255, 50, 150];

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let raw = &frame.rgba()[offset..offset + 4];
    [raw[0], raw[1], raw[2], raw[3]]
}

fn expected_rgb(x: u32, y: u32) -> [u8; 3] {
    [
        ((x * 37 + y * 11) % 256) as u8,
        ((x * 13 + y * 53 + 40) % 256) as u8,
        ((x * 29 + y * 7 + 120) % 256) as u8,
    ]
}

fn assert_media_common(
    info: &ninocut_codec::MediaInfo,
    width: u32,
    height: u32,
    bits: u8,
    color_type: &str,
    channels: u8,
    colorspace: &str,
) {
    assert_eq!(info.container, ContainerFormat::Jpeg2000);
    assert_eq!((info.width, info.height), (Some(width), Some(height)));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("jpeg2000"));
    assert_eq!(info.audio_codec, None);
    assert_eq!(info.frame_rate, None);
    assert_eq!(info.duration_ms, None);
    assert_eq!(info.image_bits_per_channel, Some(bits));
    assert_eq!(info.image_color_type.as_deref(), Some(color_type));
    assert_eq!(info.image_channels, Some(channels));
    assert_eq!(info.image_colorspace.as_deref(), Some(colorspace));
}

fn find_jp2c_box(bytes: &[u8]) -> usize {
    let type_offset = bytes
        .windows(4)
        .position(|window| window == b"jp2c")
        .expect("fixture has a jp2c box");
    type_offset - 4
}

/// Insert one trailing byte into the JP2 codestream and grow the jp2c box so
/// the container itself remains well formed.
fn jp2_with_codestream_trailing_byte(bytes: &[u8]) -> Vec<u8> {
    let box_offset = find_jp2c_box(bytes);
    let box_len = u32::from_be_bytes(bytes[box_offset..box_offset + 4].try_into().unwrap());
    let mut out = bytes.to_vec();
    out[box_offset..box_offset + 4].copy_from_slice(&(box_len + 1).to_be_bytes());
    out.push(0x00);
    out
}

fn find_j2k_siz_offset(bytes: &[u8]) -> usize {
    bytes
        .windows(2)
        .position(|window| window == [0xff, 0x51])
        .expect("fixture has SIZ")
}

fn raw_header_only() -> Vec<u8> {
    let sot = RGB8_J2K
        .windows(2)
        .position(|window| window == [0xff, 0x90])
        .expect("fixture has SOT");
    let mut header = RGB8_J2K[..sot].to_vec();
    header.extend_from_slice(&[0xff, 0xd9]);
    header
}

fn set_raw_dimensions(bytes: &mut [u8], width: u32, height: u32) {
    let siz = find_j2k_siz_offset(bytes);
    bytes[siz + 6..siz + 10].copy_from_slice(&width.to_be_bytes());
    bytes[siz + 10..siz + 14].copy_from_slice(&height.to_be_bytes());
    bytes[siz + 22..siz + 26].copy_from_slice(&width.to_be_bytes());
    bytes[siz + 26..siz + 30].copy_from_slice(&height.to_be_bytes());
}

fn pattern_frame(width: u32, height: u32, seed: u8) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = ((x * 41 + y * 17 + u32::from(seed) * 13) % 256) as u8;
            let g = ((x * 7 + y * 59 + u32::from(seed) * 29) % 256) as u8;
            let b = ((x * 23 + y * 31 + u32::from(seed) * 47) % 256) as u8;
            let a = match (x + y + u32::from(seed)) % 5 {
                0 => 0,
                1 => 64,
                2 => 128,
                3 => 200,
                _ => 255,
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Frame::new(width, height, rgba).expect("valid pattern frame")
}

#[test]
fn jpeg2000_decodes_rgb_jp2_and_j2k_and_probes() {
    assert_eq!(MAX_JPEG2000_DIMENSION, 16_384);
    assert_eq!(MAX_JPEG2000_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_JPEG2000_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_JPEG2000_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_JPEG2000_WORKING_BYTES, 512 * 1024 * 1024);

    assert_eq!(&RGB8_JP2[..12], &JP2_SIGNATURE);
    assert_eq!(&RGB8_J2K[..4], &J2K_SIGNATURE);

    let jp2 = decode_jpeg2000(RGB8_JP2).expect("decode RGB8 JP2");
    let j2k = decode_jpeg2000(RGB8_J2K).expect("decode RGB8 raw J2K");
    assert_eq!((jp2.width(), jp2.height()), (8, 6));
    assert_eq!((j2k.width(), j2k.height()), (8, 6));
    assert_eq!(jp2.rgba(), j2k.rgba());
    for y in 0..6u32 {
        for x in 0..8u32 {
            let [r, g, b] = expected_rgb(x, y);
            assert_eq!(
                pixel(&jp2, x, y),
                [r, g, b, 255],
                "JP2 RGB fixture pixel ({x},{y})"
            );
        }
    }

    let jp2_info = probe_media(RGB8_JP2).expect("probe RGB8 JP2");
    assert_media_common(&jp2_info, 8, 6, 8, "rgb", 3, "rgb");
    let j2k_info = probe_media(RGB8_J2K).expect("probe RGB8 raw J2K");
    assert_media_common(&j2k_info, 8, 6, 8, "rgb", 3, "unspecified");

    let jp2_path = std::env::temp_dir().join(format!(
        "ninocut-m35-jpeg2000-probe-{}.jp2",
        std::process::id()
    ));
    let j2k_path = std::env::temp_dir().join(format!(
        "ninocut-m35-jpeg2000-probe-{}.j2k",
        std::process::id()
    ));
    std::fs::write(&jp2_path, RGB8_JP2).unwrap();
    std::fs::write(&j2k_path, RGB8_J2K).unwrap();
    assert_eq!(probe_path(&jp2_path).unwrap(), ContainerFormat::Jpeg2000);
    assert_eq!(probe_path(&j2k_path).unwrap(), ContainerFormat::Jpeg2000);
    let jp2_path_info = probe_media_path(&jp2_path).expect("probe JP2 path");
    assert_media_common(&jp2_path_info, 8, 6, 8, "rgb", 3, "rgb");
    let j2k_path_info = probe_media_path(&j2k_path).expect("probe J2K path");
    assert_media_common(&j2k_path_info, 8, 6, 8, "rgb", 3, "unspecified");
    let _ = std::fs::remove_file(&jp2_path);
    let _ = std::fs::remove_file(&j2k_path);
}

#[test]
fn jpeg2000_decodes_rgba_gray_16bit_and_lossy() {
    let rgba = decode_jpeg2000(RGBA8_JP2).expect("decode RGBA8 JP2");
    assert_eq!((rgba.width(), rgba.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let [r, g, b] = expected_rgb(x, y);
            assert_eq!(
                pixel(&rgba, x, y),
                [r, g, b, ALPHA_BY_X[x as usize]],
                "RGBA fixture pixel ({x},{y})"
            );
        }
    }
    let rgba_info = probe_media(RGBA8_JP2).expect("probe RGBA8 JP2");
    assert_media_common(&rgba_info, 8, 6, 8, "rgba", 4, "rgb");

    let gray = decode_jpeg2000(GRAY8_JP2).expect("decode grayscale8 JP2");
    assert_eq!((gray.width(), gray.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let value = ((x * 31 + y * 17) % 256) as u8;
            assert_eq!(pixel(&gray, x, y), [value, value, value, 255]);
        }
    }
    let gray_info = probe_media(GRAY8_JP2).expect("probe grayscale8 JP2");
    assert_media_common(&gray_info, 8, 6, 8, "grayscale", 1, "gray");

    let gray16 = decode_jpeg2000(GRAY16_JP2).expect("decode grayscale16 JP2");
    assert_eq!((gray16.width(), gray16.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let value = GRAY16_8BIT[((x + y * 8) % 8) as usize];
            assert_eq!(pixel(&gray16, x, y), [value, value, value, 255]);
        }
    }
    let gray16_info = probe_media(GRAY16_JP2).expect("probe grayscale16 JP2");
    assert_media_common(&gray16_info, 8, 6, 16, "grayscale", 1, "gray");

    let lossy = decode_jpeg2000(LOSSY97_JP2).expect("decode lossy 9-7 JP2");
    assert_eq!((lossy.width(), lossy.height()), (8, 8));
    for y in 0..8u32 {
        for x in 0..8u32 {
            let expected = [x * 30 + 10, y * 30 + 20, 128, 255];
            let actual = pixel(&lossy, x, y);
            for channel in 0..4 {
                let tolerance = if channel == 3 { 0 } else { 4 };
                assert!(
                    actual[channel].abs_diff(expected[channel] as u8) <= tolerance,
                    "lossy pixel ({x},{y}) = {actual:?}, expected {expected:?} +/- {tolerance}"
                );
            }
        }
    }
    let lossy_info = probe_media(LOSSY97_JP2).expect("probe lossy 9-7 JP2");
    assert_media_common(&lossy_info, 8, 8, 8, "rgb", 3, "rgb");
}

#[test]
fn jpeg2000_encodes_deterministic_lossless_jp2_and_j2k() {
    for (width, height, seed) in [(8u32, 6u32, 1u8), (3, 2, 7), (1, 1, 0)] {
        let frame = pattern_frame(width, height, seed);

        let jp2_first = encode_jpeg2000(&frame).expect("encode JP2");
        let jp2_second = encode_jpeg2000(&frame).expect("encode JP2 again");
        assert_eq!(jp2_first, jp2_second, "JP2 encode must be deterministic");
        assert_eq!(&jp2_first[..12], &JP2_SIGNATURE);
        assert_eq!(&jp2_first[16..20], b"ftyp");
        assert_eq!(&jp2_first[20..24], b"jp2 ");
        assert!(jp2_first.windows(4).any(|window| window == b"jp2c"));

        let j2k_first = encode_jpeg2000_j2k(&frame).expect("encode J2K");
        let j2k_second = encode_jpeg2000_j2k(&frame).expect("encode J2K again");
        assert_eq!(j2k_first, j2k_second, "J2K encode must be deterministic");
        assert_eq!(&j2k_first[..4], &J2K_SIGNATURE);
        assert!(!j2k_first.starts_with(&JP2_SIGNATURE));
        assert!(!j2k_first.windows(4).any(|window| window == b"jp2c"));
        assert_ne!(jp2_first, j2k_first);

        let jp2_decoded = decode_jpeg2000(&jp2_first).expect("round-trip JP2");
        assert_eq!(
            (jp2_decoded.width(), jp2_decoded.height()),
            (width, height)
        );
        assert_eq!(jp2_decoded.rgba(), frame.rgba(), "JP2 round-trip pixels");
        let j2k_decoded = decode_jpeg2000(&j2k_first).expect("round-trip J2K");
        assert_eq!(
            (j2k_decoded.width(), j2k_decoded.height()),
            (width, height)
        );
        assert_eq!(j2k_decoded.rgba(), frame.rgba(), "J2K round-trip pixels");

        let jp2_info = probe_media(&jp2_first).expect("probe encoded JP2");
        assert_media_common(&jp2_info, width, height, 8, "rgba", 4, "rgb");
        let j2k_info = probe_media(&j2k_first).expect("probe encoded J2K");
        assert_media_common(&j2k_info, width, height, 8, "rgba", 4, "unspecified");
    }
}

#[test]
fn jpeg2000_rejects_malformed_truncated_trailing_ihdr_and_unsupported_tools() {
    assert!(matches!(decode_jpeg2000(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_jpeg2000(&[0xff, 0xd8, 0xff]),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_jpeg2000(b"not a JPEG 2000 file at all"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(probe_media(b"not JPEG 2000"), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));

    for length in 4..JP2_SIGNATURE.len() {
        assert!(
            matches!(decode_jpeg2000(&JP2_SIGNATURE[..length]), Err(CodecError::Decode(_))),
            "expected truncated JP2 signature decode error at {length} bytes"
        );
        assert!(
            matches!(probe_media(&JP2_SIGNATURE[..length]), Err(CodecError::Decode(_))),
            "expected truncated JP2 signature probe error at {length} bytes"
        );
    }
    for length in 2..J2K_SIGNATURE.len() {
        assert!(
            matches!(decode_jpeg2000(&J2K_SIGNATURE[..length]), Err(CodecError::Decode(_))),
            "expected truncated J2K signature decode error at {length} bytes"
        );
        assert!(
            matches!(probe_media(&J2K_SIGNATURE[..length]), Err(CodecError::Decode(_))),
            "expected truncated J2K signature probe error at {length} bytes"
        );
    }
    assert!(matches!(decode_jpeg2000(&JP2_SIGNATURE), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&JP2_SIGNATURE), Err(CodecError::Decode(_))));

    for length in [2usize, 3, 4, 8, 40, 51, 65, 77, 116, 200, RGB8_J2K.len() - 1] {
        assert!(
            matches!(decode_jpeg2000(&RGB8_J2K[..length]), Err(CodecError::Decode(_))),
            "expected truncated raw codestream decode error at {length} bytes"
        );
    }
    for length in [12usize, 20, 40, 77, 200, RGB8_JP2.len() - 1] {
        let truncated = &RGB8_JP2[..length];
        assert!(
            matches!(decode_jpeg2000(truncated), Err(CodecError::Decode(_))),
            "expected truncated JP2 decode error at {length} bytes"
        );
        assert!(
            matches!(probe_media(truncated), Err(CodecError::Decode(_))),
            "expected truncated JP2 probe error at {length} bytes"
        );
    }

    let mut raw_trailing = RGB8_J2K.to_vec();
    raw_trailing.push(0x00);
    match decode_jpeg2000(&raw_trailing) {
        Err(CodecError::Decode(message)) => {
            assert!(message.contains("trailing bytes"), "{message}");
        }
        other => panic!("expected trailing-byte decode error, got {other:?}"),
    }
    let jp2_trailing = jp2_with_codestream_trailing_byte(RGB8_JP2);
    match decode_jpeg2000(&jp2_trailing) {
        Err(CodecError::Decode(message)) => {
            assert!(message.contains("trailing bytes"), "{message}");
        }
        other => panic!("expected JP2 trailing-byte decode error, got {other:?}"),
    }
    let mut trailing_after_boxes = RGB8_JP2.to_vec();
    trailing_after_boxes.push(0x00);
    assert!(matches!(
        decode_jpeg2000(&trailing_after_boxes),
        Err(CodecError::Decode(_))
    ));

    let ihdr_offset = RGB8_JP2
        .windows(4)
        .position(|window| window == b"ihdr")
        .expect("fixture has ihdr");
    let mut wrong_width = RGB8_JP2.to_vec();
    wrong_width[ihdr_offset + 8..ihdr_offset + 12].copy_from_slice(&9u32.to_be_bytes());
    match decode_jpeg2000(&wrong_width) {
        Err(CodecError::Decode(message)) => {
            assert!(message.contains("disagrees with SIZ"), "{message}");
        }
        other => panic!("expected ihdr/SIZ mismatch decode error, got {other:?}"),
    }
    let mut wrong_components = RGB8_JP2.to_vec();
    wrong_components[ihdr_offset + 12..ihdr_offset + 14].copy_from_slice(&4u16.to_be_bytes());
    match decode_jpeg2000(&wrong_components) {
        Err(CodecError::Decode(message)) => {
            assert!(message.contains("disagrees with SIZ"), "{message}");
        }
        other => panic!("expected ihdr/SIZ component mismatch error, got {other:?}"),
    }

    let raw_siz = find_j2k_siz_offset(RGB8_J2K);
    for (label, component_offset) in [("signed", 0usize), ("mixed-precision", 1), ("over-16-bit", 0)] {
        let mut mutated = RGB8_J2K.to_vec();
        let offset = raw_siz + 40 + component_offset * 3;
        if label == "signed" {
            mutated[offset] |= 0x80;
        } else if label == "mixed-precision" {
            mutated[offset] = 15;
        } else {
            mutated[offset] = 16;
        }
        assert!(
            matches!(decode_jpeg2000(&mutated), Err(CodecError::Unsupported(_))),
            "expected unsupported {label} decode"
        );
        assert!(
            matches!(probe_media(&mutated), Err(CodecError::Unsupported(_))),
            "expected unsupported {label} probe"
        );
    }

    let cod_offset = RGB8_J2K
        .windows(2)
        .position(|window| window == [0xff, 0x52])
        .expect("fixture has COD");
    let transform_offset = cod_offset + 13;
    assert_eq!(RGB8_J2K[transform_offset], 0x01);
    let mut reserved_transform = RGB8_J2K.to_vec();
    reserved_transform[transform_offset] = 0x02;
    match decode_jpeg2000(&reserved_transform) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("not implemented"), "{message}");
        }
        other => panic!("expected unsupported coding-tool error, got {other:?}"),
    }
}

#[test]
fn jpeg2000_enforces_limits_for_decode_probe_and_encode() {
    let base_header = raw_header_only();
    for (width, height) in [
        (MAX_JPEG2000_DIMENSION + 1, 1),
        (1, MAX_JPEG2000_DIMENSION + 1),
        (16_384, 4_097),
        (4_097, 16_384),
    ] {
        let mut header = base_header.clone();
        set_raw_dimensions(&mut header, width, height);
        match decode_jpeg2000(&header) {
            Err(CodecError::Unsupported(message)) => {
                assert!(message.contains("limit"), "{message}");
            }
            other => panic!("expected unsupported decode for {width}x{height}, got {other:?}"),
        }
        match probe_media(&header) {
            Err(CodecError::Unsupported(message)) => {
                assert!(message.contains("limit"), "{message}");
            }
            other => panic!("expected unsupported probe for {width}x{height}, got {other:?}"),
        }
    }

    let mut max_side = base_header.clone();
    set_raw_dimensions(&mut max_side, MAX_JPEG2000_DIMENSION, 1);
    let info = probe_media(&max_side).expect("probe at max side");
    assert_media_common(&info, MAX_JPEG2000_DIMENSION, 1, 8, "rgb", 3, "unspecified");
    match decode_jpeg2000(&max_side) {
        Ok(frame) => {
            assert_eq!(
                (frame.width(), frame.height()),
                (MAX_JPEG2000_DIMENSION, 1)
            );
        }
        Err(CodecError::Decode(_)) => {}
        other => panic!("decode at the max side must not report unsupported: {other:?}"),
    }

    let mut working_set_over = base_header.clone();
    set_raw_dimensions(&mut working_set_over, 16_384, 4_096);
    let info = probe_media(&working_set_over).expect("probe within side and pixel limits");
    assert_media_common(&info, 16_384, 4_096, 8, "rgb", 3, "unspecified");
    match decode_jpeg2000(&working_set_over) {
        Err(CodecError::Unsupported(message)) => {
            let lowered = message.to_lowercase();
            assert!(
                lowered.contains("limit") || lowered.contains("exceeds"),
                "{message}"
            );
        }
        other => panic!("expected working-set limit error, got {other:?}"),
    }

    for (width, height) in [
        (MAX_JPEG2000_DIMENSION + 1, 1),
        (1, MAX_JPEG2000_DIMENSION + 1),
    ] {
        let oversized = Frame::new(width, height, vec![0u8; (width * height * 4) as usize]).unwrap();
        assert!(
            matches!(encode_jpeg2000(&oversized), Err(CodecError::Unsupported(_))),
            "expected unsupported JP2 encode for {width}x{height}"
        );
        assert!(
            matches!(encode_jpeg2000_j2k(&oversized), Err(CodecError::Unsupported(_))),
            "expected unsupported J2K encode for {width}x{height}"
        );
    }
}
