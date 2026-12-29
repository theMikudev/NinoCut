//! M35 codec coverage: JPEG XL decode-only v1 (raw codestream + box
//! container, RGB/RGBA/grayscale, straight and associated alpha, probe,
//! malformed/truncated/bad-box/CMYK/limit typed errors).

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_JXL_DIMENSION, MAX_JXL_INPUT_BYTES,
    MAX_JXL_OUTPUT_BYTES, MAX_JXL_PIXELS, MAX_JXL_WORKING_BYTES, decode_jxl, probe_media,
    probe_media_path, probe_path,
};

const RGB8_RAW: &[u8] = include_bytes!("fixtures/jxl_rgb8_raw.jxl");
const RGB8_BOX: &[u8] = include_bytes!("fixtures/jxl_rgb8_box.jxl");
const ALPHA_STRAIGHT: &[u8] = include_bytes!("fixtures/jxl_alpha_straight.jxl");
const ALPHA_ASSOCIATED: &[u8] = include_bytes!("fixtures/jxl_alpha_associated.jxl");
const GRAYSCALE8: &[u8] = include_bytes!("fixtures/jxl_grayscale8.jxl");

const CONTAINER_SIGNATURE: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a,
];

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let raw = &frame.rgba()[offset..offset + 4];
    [raw[0], raw[1], raw[2], raw[3]]
}

fn assert_pixel_near(frame: &Frame, x: u32, y: u32, expected: [u8; 4], tolerance: u8) {
    let actual = pixel(frame, x, y);
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "pixel ({x},{y}) = {actual:?}, expected {expected:?} +/- {tolerance}"
        );
    }
}

struct BitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: vec![0xff, 0x0a],
            bit_len: 16,
        }
    }

    fn push(&mut self, value: u32, bits: usize) {
        assert!(bits <= 32);
        for index in 0..bits {
            let byte_index = self.bit_len / 8;
            if byte_index == self.bytes.len() {
                self.bytes.push(0);
            }
            if (value >> index) & 1 != 0 {
                self.bytes[byte_index] |= 1 << (self.bit_len % 8);
            }
            self.bit_len += 1;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_len % 8 != 0 {
            self.bit_len += 8 - (self.bit_len % 8);
            self.bytes.resize(self.bit_len / 8, 0);
        }
        self.bytes
    }
}

fn push_dimension(writer: &mut BitWriter, value: u32) {
    assert!(value >= 1);
    let encoded = value - 1;
    if encoded < (1 << 9) {
        writer.push(0, 2);
        writer.push(encoded, 9);
    } else if encoded < (1 << 13) {
        writer.push(1, 2);
        writer.push(encoded, 13);
    } else if encoded < (1 << 18) {
        writer.push(2, 2);
        writer.push(encoded, 18);
    } else {
        writer.push(3, 2);
        writer.push(encoded, 30);
    }
}

/// Minimal valid codestream header (default all-RGB metadata) with the given
/// dimensions and no frame data. Used to exercise header-only dimension limits.
fn synthetic_rgb_header(width: u32, height: u32) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.push(0, 1); // div8 = false
    push_dimension(&mut writer, height);
    writer.push(0, 3); // ratio = 0 (explicit width)
    push_dimension(&mut writer, width);
    writer.push(1, 1); // metadata all_default = true
    writer.push(1, 1); // default_m = true
    writer.finish()
}

/// Codestream header declaring 1x1 RGB with one Black extra channel (CMYK) and
/// no frame data. Decoding must reject it as unsupported before rendering.
fn synthetic_cmyk_header() -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.push(0, 1); // div8 = false
    push_dimension(&mut writer, 1);
    writer.push(0, 3); // ratio = 0
    push_dimension(&mut writer, 1); // width = 1
    writer.push(0, 1); // metadata all_default = false
    writer.push(0, 1); // extra_fields = false
    writer.push(0, 1); // bit_depth: float_sample = false
    writer.push(0, 2); // bits_per_sample U32 selector 0 => 8
    writer.push(1, 1); // modular_16bit_buffers = true
    writer.push(1, 2); // num_extra U32 selector 1 => 1
    writer.push(0, 1); // ec_info[0].default_alpha_channel = false
    writer.push(2, 2); // ec_info[0].ty U32 selector 2: 2 + u(4)
    writer.push(2, 4); // ExtraChannelTypeRaw::Black = 4
    writer.push(0, 1); // ec_info[0].bit_depth float_sample = false
    writer.push(0, 2); // ec_info[0].bit_depth selector 0 => 8
    writer.push(0, 2); // ec_info[0].dim_shift selector 0 => 0
    writer.push(0, 2); // ec_info[0].name length U32 selector 0 => 0
    writer.push(0, 1); // xyb_encoded = false
    writer.push(1, 1); // colour_encoding all_default = true (RGB/sRGB)
    writer.push(0, 2); // extensions bitfield U64 selector 0 => 0
    writer.push(1, 1); // default_m = true
    writer.finish()
}

#[test]
fn jxl_decodes_rgb_raw_and_box_fixtures_and_probes() {
    assert_eq!(MAX_JXL_DIMENSION, 16_384);
    assert_eq!(MAX_JXL_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_JXL_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_JXL_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_JXL_WORKING_BYTES, 512 * 1024 * 1024);

    assert_eq!(&RGB8_RAW[..2], &[0xff, 0x0a]);
    assert_eq!(&RGB8_BOX[..12], &CONTAINER_SIGNATURE);

    let raw = decode_jxl(RGB8_RAW).expect("decode raw RGB8 JPEG XL");
    assert_eq!((raw.width(), raw.height()), (8, 8));
    assert!(raw.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    for y in 0..8u32 {
        for x in 0..8u32 {
            let expected = [
                (x * 32) as u8,
                (y * 32) as u8,
                (128 + x + y) as u8,
                255,
            ];
            assert_eq!(
                pixel(&raw, x, y),
                expected,
                "RGB fixture pixel ({x},{y})"
            );
        }
    }

    let boxed = decode_jxl(RGB8_BOX).expect("decode boxed RGB8 JPEG XL");
    assert_eq!((boxed.width(), boxed.height()), (8, 8));
    assert_eq!(boxed.rgba(), raw.rgba(), "box and raw fixtures decode identically");

    for bytes in [RGB8_RAW, RGB8_BOX] {
        let info = probe_media(bytes).expect("probe RGB8 JPEG XL");
        assert_eq!(info.container, ContainerFormat::Jxl);
        assert_eq!((info.width, info.height), (Some(8), Some(8)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("jxl"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_colorspace.as_deref(), Some("rgb"));
        assert_eq!(info.frame_rate, None);
        assert_eq!(info.duration_ms, None);
        assert_eq!(info.audio_codec, None);
    }

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-jxl-probe-{}.jxl",
        std::process::id()
    ));
    std::fs::write(&path, RGB8_BOX).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Jxl);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Jxl);
    assert_eq!((path_info.width, path_info.height), (Some(8), Some(8)));
    assert_eq!(path_info.image_color_type.as_deref(), Some("rgb"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn jxl_decodes_grayscale_and_straight_associated_alpha() {
    let gray = decode_jxl(GRAYSCALE8).expect("decode grayscale JPEG XL");
    assert_eq!((gray.width(), gray.height()), (200, 200));
    assert!(gray.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    assert_eq!(pixel(&gray, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&gray, 199, 199), [255, 255, 255, 255]);
    let info = probe_media(GRAYSCALE8).expect("probe grayscale JPEG XL");
    assert_eq!(info.container, ContainerFormat::Jxl);
    assert_eq!((info.width, info.height), (Some(200), Some(200)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_colorspace.as_deref(), Some("gray"));

    let straight = decode_jxl(ALPHA_STRAIGHT).expect("decode straight-alpha JPEG XL");
    assert_eq!((straight.width(), straight.height()), (1024, 1024));
    assert_pixel_near(&straight, 0, 0, [0, 0, 0, 0], 1);
    assert_pixel_near(&straight, 512, 512, [255, 128, 128, 128], 1);
    assert_pixel_near(&straight, 256, 256, [128, 64, 64, 64], 1);
    assert_pixel_near(&straight, 768, 256, [255, 191, 191, 64], 1);
    assert_pixel_near(&straight, 256, 768, [128, 64, 64, 191], 1);
    assert_pixel_near(&straight, 768, 768, [255, 191, 191, 191], 1);
    assert_pixel_near(&straight, 1023, 1023, [255, 255, 255, 255], 1);
    let info = probe_media(ALPHA_STRAIGHT).expect("probe straight-alpha JPEG XL");
    assert_eq!(info.container, ContainerFormat::Jxl);
    assert_eq!((info.width, info.height), (Some(1024), Some(1024)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.image_bits_per_channel, Some(12));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_colorspace.as_deref(), Some("rgb"));

    let associated = decode_jxl(ALPHA_ASSOCIATED).expect("decode associated-alpha JPEG XL");
    assert_eq!((associated.width(), associated.height()), (1024, 1024));
    // The stored color channels are premultiplied; decode_jxl must return
    // straight-alpha RGBA8.
    assert_pixel_near(&associated, 512, 512, [255, 128, 127, 128], 3);
    assert_pixel_near(&associated, 256, 256, [127, 65, 64, 64], 3);
    assert_pixel_near(&associated, 768, 256, [255, 193, 188, 64], 3);
    assert_pixel_near(&associated, 256, 768, [128, 64, 64, 191], 3);
    assert_pixel_near(&associated, 768, 768, [255, 192, 192, 191], 3);
    assert_pixel_near(&associated, 1023, 1023, [255, 255, 255, 255], 1);
    let info = probe_media(ALPHA_ASSOCIATED).expect("probe associated-alpha JPEG XL");
    assert_eq!(info.container, ContainerFormat::Jxl);
    assert_eq!((info.width, info.height), (Some(1024), Some(1024)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.image_bits_per_channel, Some(12));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_colorspace.as_deref(), Some("rgb"));
}

#[test]
fn jxl_rejects_malformed_truncated_cmyk_and_limits() {
    assert!(matches!(decode_jxl(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_jxl(&[0xff]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_jxl(&[0xff, 0x0a]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_jxl(b"not a jxl file at all"),
        Err(CodecError::Decode(_))
    ));
    for length in 1..CONTAINER_SIGNATURE.len() {
        if length < 4 {
            continue;
        }
        assert!(
            matches!(
                decode_jxl(&CONTAINER_SIGNATURE[..length]),
                Err(CodecError::Decode(_))
            ),
            "expected truncated container signature error at {length} bytes"
        );
        assert!(
            matches!(
                probe_media(&CONTAINER_SIGNATURE[..length]),
                Err(CodecError::Decode(_))
            ),
            "expected probe truncated container signature error at {length} bytes"
        );
    }
    assert!(matches!(
        decode_jxl(&CONTAINER_SIGNATURE),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        probe_media(&CONTAINER_SIGNATURE),
        Err(CodecError::Decode(_))
    ));

    for length in [2usize, 4, 8, 16, RGB8_RAW.len() - 1] {
        assert!(
            matches!(decode_jxl(&RGB8_RAW[..length]), Err(CodecError::Decode(_))),
            "expected truncated raw codestream error at {length} bytes"
        );
    }
    for length in [20usize, RGB8_BOX.len() - 1] {
        assert!(
            matches!(decode_jxl(&RGB8_BOX[..length]), Err(CodecError::Decode(_))),
            "expected truncated box container error at {length} bytes"
        );
    }

    let mut bad_box = CONTAINER_SIGNATURE.to_vec();
    bad_box.extend_from_slice(&[0, 0, 0, 4, b'f', b't', b'y', b'p']);
    assert!(matches!(decode_jxl(&bad_box), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&bad_box), Err(CodecError::Decode(_))));

    // Header-only codestream: probe succeeds from metadata; decode reports a
    // truncated bitstream because no frame is present.
    let header_1x1 = synthetic_rgb_header(1, 1);
    let info = probe_media(&header_1x1).expect("probe synthetic header");
    assert_eq!(info.container, ContainerFormat::Jxl);
    assert_eq!((info.width, info.height), (Some(1), Some(1)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_channels, Some(3));
    assert!(matches!(decode_jxl(&header_1x1), Err(CodecError::Decode(_))));

    // Oversized dimensions fail typed unsupported during header validation,
    // before any frame buffers are allocated.
    for (width, height) in [
        (MAX_JXL_DIMENSION + 1, 1),
        (1, MAX_JXL_DIMENSION + 1),
        (16_384, 4_097),
        (16_384, 16_384),
        (70_000, 1),
    ] {
        let header = synthetic_rgb_header(width, height);
        assert!(
            matches!(decode_jxl(&header), Err(CodecError::Unsupported(_))),
            "expected unsupported decode for {width}x{height}"
        );
        assert!(
            matches!(probe_media(&header), Err(CodecError::Unsupported(_))),
            "expected unsupported probe for {width}x{height}"
        );
    }

    // CMYK (Black extra channel) is rejected by decode with a clear message;
    // probing still reports the declared metadata.
    let cmyk = synthetic_cmyk_header();
    let info = probe_media(&cmyk).expect("probe synthetic CMYK header");
    assert_eq!(info.container, ContainerFormat::Jxl);
    assert_eq!((info.width, info.height), (Some(1), Some(1)));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_color_type.as_deref(), Some("cmyk"));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_colorspace.as_deref(), Some("cmyk"));
    match decode_jxl(&cmyk) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.to_ascii_lowercase().contains("cmyk"), "{message}");
        }
        other => panic!("expected unsupported CMYK error, got {other:?}"),
    }

    // Unknown media and truncated JXL signatures through the dispatcher.
    assert!(matches!(
        probe_media(b"not jxl"),
        Err(CodecError::Unsupported(_))
    ));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));
    for bytes in [&[0xffu8, 0x0a][..], &CONTAINER_SIGNATURE[..8]] {
        assert!(
            matches!(probe_media(bytes), Err(CodecError::Decode(_))),
            "expected decode error for truncated JXL prefix"
        );
    }
}
