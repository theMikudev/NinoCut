//! M35 codec coverage: Cineon (.cin) still-image decode/encode, probe
//! metadata, 10-bit big-endian word packing, padding, metadata safety,
//! malformed/unsupported errors, roundtrip determinism, and bounds.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_CINEON_DIMENSION, MAX_CINEON_INPUT_BYTES,
    MAX_CINEON_OUTPUT_BYTES, MAX_CINEON_PIXELS, MAX_CINEON_WORKING_BYTES, decode_cineon,
    encode_cineon, probe_media, probe_media_path, probe_path,
};

const CHANNEL_BASE: usize = 196;
const CHANNEL_STRIDE: usize = 28;

#[derive(Clone)]
struct Spec {
    image_offset: u32,
    generic_length: u32,
    industry_length: u32,
    user_length: u32,
    file_size: u32,
    version: [u8; 8],
    orientation: u8,
    channels: u8,
    channel_bits: [u8; 3],
    channel_widths: [u32; 3],
    channel_heights: [u32; 3],
    channel_descriptors: [u8; 3],
    interleave: u8,
    packing: u8,
    data_sign: u8,
    image_sense: u8,
    eol_padding: u32,
    eoi_padding: u32,
    image_data: Vec<u8>,
    tail: Vec<u8>,
    header_len_override: Option<usize>,
}

impl Spec {
    fn new(width: u32, height: u32, image_data: Vec<u8>) -> Self {
        Self {
            image_offset: 2048,
            generic_length: 1024,
            industry_length: 1024,
            user_length: 0,
            file_size: (2048 + image_data.len()) as u32,
            version: *b"V4.5\0\0\0\0",
            orientation: 0,
            channels: 3,
            channel_bits: [10; 3],
            channel_widths: [width; 3],
            channel_heights: [height; 3],
            channel_descriptors: [1, 2, 3],
            interleave: 0,
            packing: 5,
            data_sign: 0,
            image_sense: 0,
            eol_padding: 0,
            eoi_padding: 0,
            image_data,
            tail: Vec::new(),
            header_len_override: None,
        }
    }

    fn build(&self) -> Vec<u8> {
        let header_len = self
            .header_len_override
            .unwrap_or(self.image_offset as usize);
        let mut bytes = vec![0u8; header_len];
        put_u32(&mut bytes, 0, 0x802A_5FD7);
        put_u32(&mut bytes, 4, self.image_offset);
        put_u32(&mut bytes, 8, self.generic_length);
        put_u32(&mut bytes, 12, self.industry_length);
        put_u32(&mut bytes, 16, self.user_length);
        put_u32(&mut bytes, 20, self.file_size);
        bytes[24..32].copy_from_slice(&self.version);
        bytes[192] = self.orientation;
        bytes[193] = self.channels;
        for channel in 0..3 {
            let base = CHANNEL_BASE + channel * CHANNEL_STRIDE;
            bytes[base] = 0; // metric
            bytes[base + 1] = self.channel_descriptors[channel];
            bytes[base + 2] = self.channel_bits[channel];
            put_u32(&mut bytes, base + 4, self.channel_widths[channel]);
            put_u32(&mut bytes, base + 8, self.channel_heights[channel]);
            put_u32(&mut bytes, base + 12, 0.0f32.to_bits());
            put_u32(&mut bytes, base + 16, 0.0f32.to_bits());
            put_u32(&mut bytes, base + 20, 1023.0f32.to_bits());
            put_u32(&mut bytes, base + 24, 2.048f32.to_bits());
        }
        bytes[680] = self.interleave;
        bytes[681] = self.packing;
        bytes[682] = self.data_sign;
        bytes[683] = self.image_sense;
        put_u32(&mut bytes, 684, self.eol_padding);
        put_u32(&mut bytes, 688, self.eoi_padding);
        bytes.extend_from_slice(&self.image_data);
        bytes.extend_from_slice(&self.tail);
        bytes
    }
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn scale10(value: u32) -> u8 {
    ((value & 0x3FF) * 255 + 511).div_euclid(1023) as u8
}

fn word(red: u32, green: u32, blue: u32) -> u32 {
    ((red & 0x3FF) << 22) | ((green & 0x3FF) << 12) | ((blue & 0x3FF) << 2)
}

fn word_bytes(red: u32, green: u32, blue: u32) -> [u8; 4] {
    word(red, green, blue).to_be_bytes()
}

fn pixels_to_data(pixels: &[[u32; 3]]) -> Vec<u8> {
    let mut data = Vec::with_capacity(pixels.len() * 4);
    for [r, g, b] in pixels {
        data.extend_from_slice(&word_bytes(*r, *g, *b));
    }
    data
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x}, {y})"
    );
}

fn rgba_pattern(width: u32, height: u32, vary_alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for index in 0..width * height {
        let alpha = if vary_alpha {
            (index * 13 % 256) as u8
        } else {
            255
        };
        rgba.extend_from_slice(&[
            (index * 29 % 256) as u8,
            (index * 53 + 7) as u8,
            (index * 97 + 19) as u8,
            alpha,
        ]);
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

fn assert_decode_error(bytes: &[u8], needle: &str) {
    match decode_cineon(bytes) {
        Err(CodecError::Decode(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "decode error message {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Decode error containing {needle:?}, got {other:?}"),
    }
}

fn assert_unsupported_error(bytes: &[u8], needle: &str) {
    match decode_cineon(bytes) {
        Err(CodecError::Unsupported(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "unsupported message {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Unsupported error containing {needle:?}, got {other:?}"),
    }
}

fn simple_spec(width: u32, height: u32) -> Spec {
    let pixels = vec![[0u32, 0, 0]; (width * height) as usize];
    Spec::new(width, height, pixels_to_data(&pixels))
}

fn empty_spec(width: u32, height: u32) -> Spec {
    let mut spec = Spec::new(width, height, Vec::new());
    spec.file_size = 2048;
    spec
}

#[test]
fn cineon_encode_decode_roundtrip_determinism_probe_and_limits() {
    assert_eq!(MAX_CINEON_DIMENSION, 16_384);
    assert_eq!(MAX_CINEON_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_CINEON_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_CINEON_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_CINEON_WORKING_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (2, 2), (3, 2), (7, 5), (17, 3), (32, 16)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_cineon(&source).expect("encode Cineon");
        let second = encode_cineon(&source).expect("encode Cineon again");
        assert_eq!(first, second, "Cineon encoding must be deterministic");

        assert_eq!(get_u32(&first, 0), 0x802A_5FD7, "magic");
        assert_eq!(get_u32(&first, 4), 2048, "image offset");
        assert_eq!(get_u32(&first, 8), 1024, "generic header length");
        assert_eq!(get_u32(&first, 12), 1024, "industry header length");
        assert_eq!(get_u32(&first, 16), 0, "user header length");
        assert_eq!(get_u32(&first, 20) as usize, first.len(), "file size");
        assert_eq!(&first[24..32], b"V4.5\0\0\0\0", "version");
        assert!(first[32..192].iter().all(|byte| *byte == 0));
        assert_eq!(first[192], 0, "orientation");
        assert_eq!(first[193], 3, "channels");
        assert!(first[194..196].iter().all(|byte| *byte == 0));
        for channel in 0..3 {
            let base = CHANNEL_BASE + channel * CHANNEL_STRIDE;
            assert_eq!(first[base], 0, "channel metric");
            assert_eq!(first[base + 1], (channel + 1) as u8, "channel descriptor");
            assert_eq!(first[base + 2], 10, "bit size");
            assert_eq!(first[base + 3], 0, "channel reserve");
            assert_eq!(get_u32(&first, base + 4), width);
            assert_eq!(get_u32(&first, base + 8), height);
            assert_eq!(get_u32(&first, base + 12), 0.0f32.to_bits());
            assert_eq!(get_u32(&first, base + 16), 0.0f32.to_bits());
            assert_eq!(get_u32(&first, base + 20), 1023.0f32.to_bits());
            assert_eq!(get_u32(&first, base + 24), 2.048f32.to_bits());
        }
        assert!(first[CHANNEL_BASE + 3 * CHANNEL_STRIDE..680].iter().all(|byte| *byte == 0));
        assert_eq!(first[680], 0, "pixel interleave");
        assert_eq!(first[681], 5, "32-bit left-justified packing");
        assert_eq!(first[682], 0, "unsigned data");
        assert_eq!(first[683], 0, "positive image sense");
        assert_eq!(get_u32(&first, 684), 0, "end-of-line padding");
        assert_eq!(get_u32(&first, 688), 0, "end-of-image padding");
        assert!(first[692..2048].iter().all(|byte| *byte == 0));
        assert_eq!(first.len(), 2048 + (width * height * 4) as usize);

        let decoded = decode_cineon(&first).expect("decode Cineon");
        assert_eq!(decoded.width(), width);
        assert_eq!(decoded.height(), height);
        assert_eq!(decoded.rgba(), expected.rgba());
        for (index, pixel) in source.rgba().chunks_exact(4).enumerate() {
            let r = (u32::from(pixel[0]) * 1023 + 127) / 255;
            let g = (u32::from(pixel[1]) * 1023 + 127) / 255;
            let b = (u32::from(pixel[2]) * 1023 + 127) / 255;
            let offset = 2048 + index * 4;
            assert_eq!(get_u32(&first, offset), word(r, g, b));
            assert_eq!(get_u32(&first, offset) & 0b11, 0, "word padding bits");
        }

        let info = probe_media(&first).expect("probe Cineon");
        assert_eq!(info.container, ContainerFormat::Cineon);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("cineon"));
        assert_eq!(info.image_bits_per_channel, Some(10));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.video_bits_per_pixel, Some(30));
        if width == 32 {
            let path = std::env::temp_dir().join(format!(
                "ninocut-m35-cineon-{}-{width}x{height}.cin",
                std::process::id()
            ));
            std::fs::write(&path, &first).expect("write Cineon fixture");
            assert_eq!(probe_path(&path).expect("probe Cineon path"), ContainerFormat::Cineon);
            let path_info = probe_media_path(&path).expect("probe Cineon media path");
            assert_eq!(path_info.container, ContainerFormat::Cineon);
            assert_eq!(path_info.width, Some(width));
            assert_eq!(path_info.height, Some(height));
            assert_eq!(path_info.image_bits_per_channel, Some(10));
            let _ = std::fs::remove_file(&path);
        }
    }

    // Every 8-bit value roundtrips exactly through the 10-bit encoder/decoder.
    let mut all_levels = Vec::with_capacity(256 * 4);
    for value in 0..=255u8 {
        all_levels.extend_from_slice(&[value, 255 - value, value.wrapping_mul(37), value]);
    }
    let levels = Frame::new(16, 16, all_levels).unwrap();
    let encoded_levels = encode_cineon(&levels).unwrap();
    assert_eq!(decode_cineon(&encoded_levels).unwrap().rgba(), opaque_copy(&levels).rgba());

    let mut max_rgba = Vec::with_capacity(16_384 * 4);
    for index in 0..16_384u32 {
        max_rgba.extend_from_slice(&[(index % 256) as u8, 77, 177, 255]);
    }
    let max_side = Frame::new(16_384, 1, max_rgba).unwrap();
    let encoded_max = encode_cineon(&max_side).expect("encode 16,384-wide Cineon");
    assert_eq!(encoded_max.len(), 2048 + 16_384 * 4);
    assert_eq!(decode_cineon(&encoded_max).unwrap().rgba(), max_side.rgba());
    let too_wide = Frame::new(16_385, 1, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_cineon(&too_wide), Err(CodecError::Unsupported(_))));
    let too_tall = Frame::new(1, 16_385, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_cineon(&too_tall), Err(CodecError::Unsupported(_))));

    let huge_side = empty_spec(16_385, 1);
    assert_unsupported_error(&huge_side.build(), "side limit");
    let huge_pixels = empty_spec(16_384,4_097);
    assert_unsupported_error(&huge_pixels.build(), "pixel limit");
    let mut huge_working = empty_spec(1, 1);
    huge_working.eol_padding = 0x8000_0000;
    assert_unsupported_error(&huge_working.build(), "image data");
}

#[test]
fn cineon_decodes_word_layout_scaling_padding_offsets_and_metadata() {
    // The 10-bit layout is three big-endian samples per 32-bit word:
    // R bits 31..22, G bits 21..12, B bits 11..2, bits 1..0 ignored padding.
    let row0 = [
        word_bytes(100, 200, 300),
        word_bytes(500, 600, 700),
        word_bytes(1023, 0, 511),
    ];
    let row1 = [
        [0x7D, 0x25, 0x8A, 0xF3], // values 500,600,700 with pad bits 11 set
        word_bytes(1, 2, 3),
        word_bytes(512, 511, 1023),
    ];
    let mut data = Vec::new();
    for word in row0 {
        data.extend_from_slice(&word);
    }
    for word in row1 {
        data.extend_from_slice(&word);
    }
    let mut spec = Spec::new(3, 2, data);
    spec.channel_descriptors = [6, 5, 4]; // Rec709 descriptors are parsed/ignored
    // Non-UTF8 text, invalid float bit patterns, and arbitrary metadata bytes
    // are ignored safely.
    let mut bytes = spec.build();
    for byte in &mut bytes[32..192] {
        *byte = 0xFF;
    }
    for (index, byte) in bytes[420..680].iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }
    for byte in &mut bytes[420..452] {
        *byte = 0xFE;
    }
    for byte in &mut bytes[712..1024] {
        *byte = 0xFD;
    }
    for byte in &mut bytes[1024..2048] {
        *byte = 0xFC;
    }
    bytes[24..32].copy_from_slice(&[0xFF, 0x00, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
    put_u32(&mut bytes, 20, 0xFFFF_FFFF); // file size ignored
    let decoded = decode_cineon(&bytes).expect("decode Cineon with metadata");
    assert_pixel(&decoded, 0, 0, [scale10(100), scale10(200), scale10(300), 255]);
    assert_pixel(&decoded, 1, 0, [scale10(500), scale10(600), scale10(700), 255]);
    assert_pixel(&decoded, 2, 0, [255, 0, scale10(511), 255]);
    assert_pixel(&decoded, 0, 1, [scale10(500), scale10(600), scale10(700), 255]);
    assert_pixel(&decoded, 1, 1, [scale10(1), scale10(2), scale10(3), 255]);
    assert_pixel(&decoded, 2, 1, [scale10(512), scale10(511), 255, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Cineon);
    assert_eq!(info.width, Some(3));
    assert_eq!(info.height, Some(2));
    assert_eq!(info.image_bits_per_channel, Some(10));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));
    assert_eq!(info.video_bits_per_pixel, Some(30));

    // Scaling boundary values.
    let boundary = [0u32, 1, 2, 3, 511, 512, 1023];
    let mut data = Vec::new();
    for value in boundary {
        data.extend_from_slice(&word_bytes(value, value, value));
    }
    let spec = Spec::new(7, 1, data);
    let decoded = decode_cineon(&spec.build()).unwrap();
    let expected = [0u8, 0, 0, 1, 127, 128, 255];
    for (x, value) in expected.iter().enumerate() {
        assert_pixel(&decoded, x as u32, 0, [*value, *value, *value, 255]);
    }

    // End-of-line padding after each row and end-of-image padding are part of
    // the exact input span and ignored; row padding bytes may be arbitrary.
    let pixels = [[10u32, 20, 30], [40, 50, 60], [70, 80, 90], [100, 110, 120]];
    let raw = pixels_to_data(&pixels);
    let mut padded_data = Vec::new();
    padded_data.extend_from_slice(&raw[0..8]);
    padded_data.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    padded_data.extend_from_slice(&raw[8..16]);
    padded_data.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    padded_data.extend_from_slice(&[0x55, 0x66, 0x77]);
    let mut padded = Spec::new(2, 2, padded_data);
    padded.eol_padding = 4;
    padded.eoi_padding = 3;
    let bytes = padded.build();
    let decoded = decode_cineon(&bytes).unwrap();
    assert_pixel(&decoded, 0, 0, [scale10(10), scale10(20), scale10(30), 255]);
    assert_pixel(&decoded, 1, 0, [scale10(40), scale10(50), scale10(60), 255]);
    assert_pixel(&decoded, 0, 1, [scale10(70), scale10(80), scale10(90), 255]);
    assert_pixel(&decoded, 1, 1, [scale10(100), scale10(110), scale10(120), 255]);
    let mut truncated_padding = bytes.clone();
    truncated_padding.pop();
    assert_decode_error(&truncated_padding, "truncated");
    let mut missing_padding = padded.clone();
    missing_padding.eol_padding = 0;
    missing_padding.eoi_padding = 0;
    assert_decode_error(&missing_padding.build(), "trailing");
    let mut extra_tail = padded.clone();
    extra_tail.tail.push(0);
    assert_decode_error(&extra_tail.build(), "trailing");

    // 0xFFFFFFFF padding fields mean unspecified/zero.
    let mut unspecified = simple_spec(1, 1);
    unspecified.eol_padding = 0xFFFF_FFFF;
    unspecified.eoi_padding = 0xFFFF_FFFF;
    assert_pixel(&decode_cineon(&unspecified.build()).unwrap(), 0, 0, [0, 0, 0, 255]);

    // User header bytes and an image-offset gap are bounds-checked and ignored.
    let mut with_user = simple_spec(1, 1);
    with_user.user_length = 64;
    with_user.image_offset = 2048 + 64;
    with_user.file_size = 2048 + 64 + 4;
    let mut bytes = with_user.build();
    for byte in &mut bytes[2048..2112] {
        *byte = 0xAA;
    }
    assert_pixel(&decode_cineon(&bytes).unwrap(), 0, 0, [0, 0, 0, 255]);
    let mut with_gap = simple_spec(1, 1);
    with_gap.image_offset = 4096;
    let mut bytes = with_gap.build();
    for byte in &mut bytes[2048..4096] {
        *byte = 0x55;
    }
    assert_pixel(&decode_cineon(&bytes).unwrap(), 0, 0, [0, 0, 0, 255]);
    let mut extended_generic = simple_spec(1, 1);
    extended_generic.generic_length = 1536;
    extended_generic.image_offset = 1536 + 1024;
    assert_pixel(&decode_cineon(&extended_generic.build()).unwrap(), 0, 0, [0, 0, 0, 255]);
}

#[test]
fn cineon_headers_padding_limits_malformed_and_unsupported() {
    let valid = simple_spec(1, 1).build();
    assert_pixel(&decode_cineon(&valid).unwrap(), 0, 0, [0, 0, 0, 255]);

    // Truncation, trailing bytes, and magic (big-endian only).
    assert_decode_error(&[], "truncated");
    assert_decode_error(&[0x80, 0x2A, 0x5F, 0xD7], "truncated");
    assert_decode_error(&valid[..1023], "truncated cineon header");
    assert_decode_error(&valid[..2049], "truncated");
    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(&[0; 4]);
    assert_decode_error(&bad_magic, "magic");
    let mut little_endian_magic = valid.clone();
    little_endian_magic[0..4].copy_from_slice(&[0xD7, 0x5F, 0x2A, 0x80]);
    assert_decode_error(&little_endian_magic, "magic");
    let mut trailing = valid.clone();
    trailing.push(0);
    assert_decode_error(&trailing, "trailing");

    // Header lengths and image offset bounds.
    let mut small_generic = simple_spec(1, 1);
    small_generic.generic_length = 1023;
    assert_decode_error(&small_generic.build(), "generic header length");
    let mut huge_generic = simple_spec(1, 1);
    huge_generic.generic_length = 0xFFFF_FFFF;
    assert_decode_error(&huge_generic.build(), "exceed");
    let mut huge_industry = simple_spec(1, 1);
    huge_industry.industry_length = 0xFFFF_FFFF;
    assert_decode_error(&huge_industry.build(), "exceed");
    let mut huge_user = simple_spec(1, 1);
    huge_user.user_length = 0xFFFF_FFFF;
    assert_decode_error(&huge_user.build(), "exceed");
    let mut offset_before = simple_spec(1, 1);
    offset_before.image_offset = 2047;
    offset_before.header_len_override = Some(2048);
    assert_decode_error(&offset_before.build(), "precedes");
    let mut offset_past = simple_spec(1, 1);
    offset_past.image_offset = 5000;
    offset_past.header_len_override = Some(2048);
    assert_decode_error(&offset_past.build(), "exceeds");
    // Header end exactly at input end leaves no room for image data.
    let mut no_data = simple_spec(1, 1);
    no_data.image_data.clear();
    assert_decode_error(&no_data.build(), "truncated");

    // Orientation, channel count, dimensions, and channel consistency.
    for orientation in 1..=7u8 {
        let mut spec = simple_spec(1, 1);
        spec.orientation = orientation;
        assert_unsupported_error(&spec.build(), "orientation");
    }
    let mut bad_orientation = simple_spec(1, 1);
    bad_orientation.orientation = 8;
    assert_decode_error(&bad_orientation.build(), "orientation");
    let mut undefined_orientation = simple_spec(1, 1);
    undefined_orientation.orientation = 0xFF;
    assert_decode_error(&undefined_orientation.build(), "orientation");
    for channels in [1u8, 2, 4, 5, 8] {
        let mut spec = simple_spec(1, 1);
        spec.channels = channels;
        assert_unsupported_error(&spec.build(), "channel");
    }
    let mut zero_channels = simple_spec(1, 1);
    zero_channels.channels = 0;
    assert_decode_error(&zero_channels.build(), "channel count");
    let mut nine_channels = simple_spec(1, 1);
    nine_channels.channels = 9;
    assert_decode_error(&nine_channels.build(), "channel count");
    let zero_width = simple_spec(0, 1);
    assert_decode_error(&zero_width.build(), "dimensions");
    let zero_height = simple_spec(1, 0);
    assert_decode_error(&zero_height.build(), "dimensions");
    let mut width_mismatch = simple_spec(2, 1);
    width_mismatch.channel_widths[1] = 3;
    assert_decode_error(&width_mismatch.build(), "disagree");
    let mut height_mismatch = simple_spec(1, 2);
    height_mismatch.channel_heights[2] = 1;
    assert_decode_error(&height_mismatch.build(), "disagree");

    // 10-bit only, 32-bit left-justified pixel-interleaved packing, unsigned
    // positive data.
    for bit_size in [0u8, 1, 8, 12, 16, 32, 64] {
        let mut spec = simple_spec(1, 1);
        spec.channel_bits[0] = bit_size;
        assert_unsupported_error(&spec.build(), "bit size");
        let mut second = simple_spec(1, 1);
        second.channel_bits[2] = bit_size;
        assert_unsupported_error(&second.build(), "bit size");
    }
    for interleave in [1u8, 2, 0xFF] {
        let mut spec = simple_spec(1, 1);
        spec.interleave = interleave;
        assert_unsupported_error(&spec.build(), "interleave");
    }
    for packing in [0u8, 1, 2, 3, 4, 6, 0x85, 0xFF] {
        let mut spec = simple_spec(1, 1);
        spec.packing = packing;
        assert_unsupported_error(&spec.build(), "packing");
    }
    for sign in [1u8, 0xFF] {
        let mut spec = simple_spec(1, 1);
        spec.data_sign = sign;
        assert_unsupported_error(&spec.build(), "signed");
    }
    for sense in [1u8, 0xFF] {
        let mut spec = simple_spec(1, 1);
        spec.image_sense = sense;
        assert_unsupported_error(&spec.build(), "image sense");
    }

    // Excessive padding hits the working-data limit rather than overflowing.
    let mut excessive = simple_spec(1, 1);
    excessive.image_data.clear();
    excessive.eol_padding = 0xFFFF_FFFE;
    assert_unsupported_error(&excessive.build(), "exceeds the");
    let mut excessive_eoi = simple_spec(1, 1);
    excessive_eoi.image_data.clear();
    excessive_eoi.eoi_padding = 0x1000_0001;
    assert_unsupported_error(&excessive_eoi.build(), "exceeds the");
}
