//! M35 codec coverage: DPX (Digital Picture Exchange, .dpx) still-image
//! decode/encode, probe metadata, endianness, 8/10/16-bit descriptors,
//! 10-bit packed/filled packings, padding, malformed/unsupported errors, and
//! bounds.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_DPX_DIMENSION, MAX_DPX_INPUT_BYTES,
    MAX_DPX_OUTPUT_BYTES, MAX_DPX_PIXELS, MAX_DPX_WORKING_BYTES, decode_dpx, encode_dpx,
    probe_media, probe_media_path, probe_path,
};

const DESCRIPTOR_OFFSET: usize = 780;

#[derive(Clone)]
struct Spec {
    big_endian: bool,
    image_offset: u32,
    version: [u8; 8],
    file_size: u32,
    ditto_key: u32,
    generic_size: u32,
    industry_size: u32,
    user_size: u32,
    encryption_key: u32,
    orientation: u16,
    number_elements: u16,
    width: u32,
    height: u32,
    data_sign: u32,
    low_data: u32,
    low_quantity: u32,
    high_data: u32,
    high_quantity: u32,
    descriptor: u8,
    transfer: u8,
    colorimetric: u8,
    bit_size: u8,
    packing: u16,
    encoding: u16,
    data_offset: u32,
    eol_padding: u32,
    eoa_padding: u32,
    image_data: Vec<u8>,
    tail: Vec<u8>,
    header_len_override: Option<usize>,
}

impl Spec {
    fn new(
        big_endian: bool,
        width: u32,
        height: u32,
        descriptor: u8,
        bit_size: u8,
        packing: u16,
        image_data: Vec<u8>,
    ) -> Self {
        Self {
            big_endian,
            image_offset: 2048,
            version: *b"V2.0\0\0\0\0",
            file_size: 0,
            ditto_key: 1,
            generic_size: 1664,
            industry_size: 384,
            user_size: 0,
            encryption_key: 0xFFFF_FFFF,
            orientation: 0,
            number_elements: 1,
            width,
            height,
            data_sign: 0,
            low_data: 0,
            low_quantity: 0,
            high_data: 1023,
            high_quantity: 1.0f32.to_bits(),
            descriptor,
            transfer: 0,
            colorimetric: 0,
            bit_size,
            packing,
            encoding: 0,
            data_offset: 2048,
            eol_padding: 0,
            eoa_padding: 0,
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
        if self.big_endian {
            bytes[0..4].copy_from_slice(b"SDPX");
        } else {
            bytes[0..4].copy_from_slice(b"XPDS");
        }
        bytes[8..16].copy_from_slice(&self.version);
        put_u32(&mut bytes, 4, self.image_offset, self.big_endian);
        put_u32(&mut bytes, 16, self.file_size, self.big_endian);
        put_u32(&mut bytes, 20, self.ditto_key, self.big_endian);
        put_u32(&mut bytes, 24, self.generic_size, self.big_endian);
        put_u32(&mut bytes, 28, self.industry_size, self.big_endian);
        put_u32(&mut bytes, 32, self.user_size, self.big_endian);
        put_u32(&mut bytes, 660, self.encryption_key, self.big_endian);
        put_u16(&mut bytes, 768, self.orientation, self.big_endian);
        put_u16(&mut bytes, 770, self.number_elements, self.big_endian);
        put_u32(&mut bytes, 772, self.width, self.big_endian);
        put_u32(&mut bytes, 776, self.height, self.big_endian);
        let d = DESCRIPTOR_OFFSET;
        put_u32(&mut bytes, d, self.data_sign, self.big_endian);
        put_u32(&mut bytes, d + 4, self.low_data, self.big_endian);
        put_u32(&mut bytes, d + 8, self.low_quantity, self.big_endian);
        put_u32(&mut bytes, d + 12, self.high_data, self.big_endian);
        put_u32(&mut bytes, d + 16, self.high_quantity, self.big_endian);
        bytes[d + 20] = self.descriptor;
        bytes[d + 21] = self.transfer;
        bytes[d + 22] = self.colorimetric;
        bytes[d + 23] = self.bit_size;
        put_u16(&mut bytes, d + 24, self.packing, self.big_endian);
        put_u16(&mut bytes, d + 26, self.encoding, self.big_endian);
        put_u32(&mut bytes, d + 28, self.data_offset, self.big_endian);
        put_u32(&mut bytes, d + 32, self.eol_padding, self.big_endian);
        put_u32(&mut bytes, d + 36, self.eoa_padding, self.big_endian);
        bytes.extend_from_slice(&self.image_data);
        bytes.extend_from_slice(&self.tail);
        bytes
    }
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16, big_endian: bool) {
    let raw = if big_endian {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    };
    bytes[offset..offset + 2].copy_from_slice(&raw);
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32, big_endian: bool) {
    let raw = if big_endian {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    };
    bytes[offset..offset + 4].copy_from_slice(&raw);
}

fn write_words(words: &[u32], big_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for word in words {
        if big_endian {
            out.extend_from_slice(&word.to_be_bytes());
        } else {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

fn write_u16_samples(samples: &[u16], big_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        if big_endian {
            out.extend_from_slice(&sample.to_be_bytes());
        } else {
            out.extend_from_slice(&sample.to_le_bytes());
        }
    }
    out
}

fn build_filled_row_10(samples: &[u16], method: u16, big_endian: bool) -> Vec<u8> {
    let mut words = Vec::new();
    for chunk in samples.chunks(3) {
        let c0 = u32::from(*chunk.first().unwrap_or(&0)) & 0x3FF;
        let c1 = u32::from(*chunk.get(1).unwrap_or(&0)) & 0x3FF;
        let c2 = u32::from(*chunk.get(2).unwrap_or(&0)) & 0x3FF;
        let word = if method == 1 {
            (c0 << 22) | (c1 << 12) | (c2 << 2)
        } else {
            (c0 << 20) | (c1 << 10) | c2
        };
        words.push(word);
    }
    write_words(&words, big_endian)
}

fn build_packed_row_10(samples: &[u16], big_endian: bool) -> Vec<u8> {
    let total_bits = samples.len() * 10;
    let word_count = (total_bits + 31) / 32;
    let mut words = vec![0u32; word_count];
    for (index, sample) in samples.iter().enumerate() {
        let bit_offset = index * 10;
        let word_index = bit_offset / 32;
        let bit_in_word = bit_offset % 32;
        let value = u32::from(*sample) & 0x3FF;
        if bit_in_word + 10 <= 32 {
            words[word_index] |= value << bit_in_word;
        } else {
            let low_bits = 32 - bit_in_word;
            let low_mask = (1u32 << low_bits) - 1;
            words[word_index] |= (value & low_mask) << bit_in_word;
            words[word_index + 1] |= value >> low_bits;
        }
    }
    write_words(&words, big_endian)
}

fn scale10(value: u16) -> u8 {
    let value = u32::from(value) & 0x3FF;
    ((value * 255 + 511) / 1023) as u8
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

fn rgba_pattern(width: u32, height: u32, vary_alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 53 % 256) as u8,
                (index * 29 % 256) as u8,
                (index * 97 % 256) as u8,
                if vary_alpha { (index * 7 % 256) as u8 } else { 255 },
            ]);
        }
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
    match decode_dpx(bytes) {
        Err(CodecError::Decode(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "decode error message {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Decode error containing {needle:?}, got {other:?}"),
    }
}

fn assert_unsupported_error(bytes: &[u8], needle: &str) {
    match decode_dpx(bytes) {
        Err(CodecError::Unsupported(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "unsupported message {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Unsupported error containing {needle:?}, got {other:?}"),
    }
}

fn rgb8_spec(width: u32, height: u32, data: Vec<u8>) -> Spec {
    Spec::new(true, width, height, 50, 8, 0, data)
}

#[test]
fn dpx_encode_decode_roundtrip_determinism_probe_and_limits() {
    assert_eq!(MAX_DPX_DIMENSION, 16_384);
    assert_eq!(MAX_DPX_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_DPX_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_DPX_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_DPX_WORKING_BYTES, 256 * 1024 * 1024);

    for (width, height) in [(1, 1), (3, 2), (7, 5), (16, 2), (17, 3), (32, 32)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_dpx(&source).expect("encode DPX");
        let second = encode_dpx(&source).expect("encode DPX again");
        assert_eq!(first, second, "DPX encoding must be deterministic");
        let field16 = |offset: usize| -> u16 {
            u16::from_be_bytes(first[offset..offset + 2].try_into().unwrap())
        };
        let field32 = |offset: usize| -> u32 {
            u32::from_be_bytes(first[offset..offset + 4].try_into().unwrap())
        };
        assert_eq!(&first[0..4], b"SDPX");
        assert_eq!(field32(4), 2048, "image offset");
        assert_eq!(&first[8..16], b"V2.0\0\0\0\0");
        assert_eq!(field32(16) as usize, first.len(), "file size");
        assert_eq!(field32(20), 1, "ditto key");
        assert_eq!(field32(24), 1664, "generic header size");
        assert_eq!(field32(28), 384, "industry header size");
        assert_eq!(field32(32), 0, "user data size");
        assert!(first[36..660].iter().all(|byte| *byte == 0));
        assert_eq!(field32(660), 0xFFFF_FFFF, "encryption key");
        assert!(first[664..768].iter().all(|byte| *byte == 0));
        assert_eq!(field16(768), 0, "orientation");
        assert_eq!(field16(770), 1, "number of elements");
        assert_eq!(field32(772), width);
        assert_eq!(field32(776), height);
        let d = DESCRIPTOR_OFFSET;
        assert_eq!(field32(d), 0, "data sign");
        assert_eq!(field32(d + 4), 0, "reference low data");
        assert_eq!(field32(d + 8), 0, "reference low quantity");
        assert_eq!(field32(d + 12), 1023, "reference high data");
        assert_eq!(field32(d + 16), 1.0f32.to_bits());
        assert_eq!(first[d + 20], 50, "RGB descriptor");
        assert_eq!(first[d + 21], 0, "transfer characteristic");
        assert_eq!(first[d + 22], 0, "colorimetric");
        assert_eq!(first[d + 23], 10, "bit size");
        assert_eq!(field16(d + 24), 1, "filled Method A packing");
        assert_eq!(field16(d + 26), 0, "raw encoding");
        assert_eq!(field32(d + 28), 2048, "element data offset");
        assert_eq!(field32(d + 32), 0, "end of line padding");
        assert_eq!(field32(d + 36), 0, "end of image padding");
        assert!(first[1408..2048].iter().all(|byte| *byte == 0));
        assert_eq!(first.len(), 2048 + (width * height * 4) as usize);
        let decoded = decode_dpx(&first).expect("decode DPX");
        assert_eq!(decoded.width(), width);
        assert_eq!(decoded.height(), height);
        assert_eq!(decoded.rgba(), expected.rgba());
        for (index, pixel) in source.rgba().chunks_exact(4).enumerate() {
            let r = ((u32::from(pixel[0]) * 1023 + 127) / 255) & 0x3FF;
            let g = ((u32::from(pixel[1]) * 1023 + 127) / 255) & 0x3FF;
            let b = ((u32::from(pixel[2]) * 1023 + 127) / 255) & 0x3FF;
            let expected_word = (r << 22) | (g << 12) | (b << 2);
            let offset = 2048 + index * 4;
            assert_eq!(
                u32::from_be_bytes(first[offset..offset + 4].try_into().unwrap()),
                expected_word
            );
        }
        let info = probe_media(&first).expect("probe DPX");
        assert_eq!(info.container, ContainerFormat::Dpx);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("dpx"));
        assert_eq!(info.image_bits_per_channel, Some(10));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.video_bits_per_pixel, Some(30));
        if width == 32 {
            let path = std::env::temp_dir().join(format!(
                "ninocut-m35-dpx-{}-{width}x{height}.dpx",
                std::process::id()
            ));
            std::fs::write(&path, &first).expect("write DPX fixture");
            assert_eq!(probe_path(&path).expect("probe DPX path"), ContainerFormat::Dpx);
            let path_info = probe_media_path(&path).expect("probe DPX media path");
            assert_eq!(path_info.container, ContainerFormat::Dpx);
            assert_eq!(path_info.width, Some(width));
            assert_eq!(path_info.height, Some(height));
            assert_eq!(path_info.image_bits_per_channel, Some(10));
            let _ = std::fs::remove_file(&path);
        }
    }

    let mut max_rgba = Vec::with_capacity(16_384 * 4);
    for index in 0..16_384u32 {
        max_rgba.extend_from_slice(&[(index % 256) as u8, 77, 177, 255]);
    }
    let max_side = Frame::new(16_384, 1, max_rgba).unwrap();
    let encoded_max = encode_dpx(&max_side).expect("encode 16,384-wide DPX");
    assert_eq!(encoded_max.len(), 2048 + 16_384 * 4);
    assert_eq!(decode_dpx(&encoded_max).unwrap().rgba(), max_side.rgba());
    let too_wide = Frame::new(16_385, 1, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_dpx(&too_wide), Err(CodecError::Unsupported(_))));
    let too_tall = Frame::new(1, 16_385, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_dpx(&too_tall), Err(CodecError::Unsupported(_))));

    let mut huge_pixels = rgb8_spec(16_384, 4097, Vec::new());
    huge_pixels.generic_size = 1408;
    huge_pixels.industry_size = 0;
    huge_pixels.user_size = 0;
    huge_pixels.image_offset = 1408;
    huge_pixels.data_offset = 1408;
    huge_pixels.header_len_override = Some(1408);
    assert_unsupported_error(&huge_pixels.build(), "pixel limit");
    let mut huge_side = rgb8_spec(16_385, 1, Vec::new());
    huge_side.header_len_override = Some(2048);
    assert_unsupported_error(&huge_side.build(), "side limit");
    let mut huge_working = Spec::new(true, 16_384, 2049, 51, 16, 0, Vec::new());
    huge_working.header_len_override = Some(2048);
    assert_unsupported_error(&huge_working.build(), "exceeds the");
}

#[test]
fn dpx_decodes_8bit_16bit_descriptors_endianness_and_metadata() {
    // 8-bit RGB opaque, big-endian header; metadata fields ignored safely.
    let mut spec = rgb8_spec(
        2,
        2,
        vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
    );
    spec.transfer = 3;
    spec.colorimetric = 1;
    spec.data_sign = 1;
    spec.low_data = 0xDEAD_BEEF;
    spec.low_quantity = f32::NAN.to_bits();
    spec.high_data = 0x1234_5678;
    spec.high_quantity = 0xFFFF_FFFF;
    let mut bytes = spec.build();
    for byte in &mut bytes[36..660] {
        *byte = 0xFE;
    }
    for byte in &mut bytes[664..768] {
        *byte = 0xFD;
    }
    let decoded = decode_dpx(&bytes).expect("decode 8-bit RGB with metadata");
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 255]);
    assert_pixel(&decoded, 1, 0, [40, 50, 60, 255]);
    assert_pixel(&decoded, 0, 1, [70, 80, 90, 255]);
    assert_pixel(&decoded, 1, 1, [100, 110, 120, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Dpx);
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));
    assert_eq!(info.video_bits_per_pixel, Some(24));

    // Version V1.0, 0/0xFFFFFFFF element data offsets, encryption key 0, and
    // ignored version padding/file size/ditto key.
    let mut v1 = rgb8_spec(1, 1, vec![1, 2, 3]);
    v1.version = [b'V', b'1', b'.', b'0', 0xAA, 0xBB, 0xCC, 0xDD];
    v1.file_size = 0xFFFF_FFFF;
    v1.ditto_key = 0;
    v1.encryption_key = 0;
    v1.data_offset = 0;
    let bytes = v1.build();
    assert_pixel(&decode_dpx(&bytes).unwrap(), 0, 0, [1, 2, 3, 255]);
    let mut v2_offset_none = rgb8_spec(1, 1, vec![4, 5, 6]);
    v2_offset_none.data_offset = 0xFFFF_FFFF;
    assert_pixel(
        &decode_dpx(&v2_offset_none.build()).unwrap(),
        0,
        0,
        [4, 5, 6, 255],
    );

    // 8-bit RGBA straight alpha, little-endian header (XPDS).
    let rgba = Spec::new(
        false,
        3,
        1,
        51,
        8,
        0,
        vec![10, 20, 30, 0, 40, 50, 60, 128, 70, 80, 90, 255],
    );
    let decoded = decode_dpx(&rgba.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 0]);
    assert_pixel(&decoded, 1, 0, [40, 50, 60, 128]);
    assert_pixel(&decoded, 2, 0, [70, 80, 90, 255]);
    let info = probe_media(&rgba.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    // 8-bit ABGR: components A, B, G, R map to straight RGBA.
    let abgr = Spec::new(true, 2, 1, 52, 8, 0, vec![10, 20, 30, 40, 200, 150, 100, 50]);
    let decoded = decode_dpx(&abgr.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [40, 30, 20, 10]);
    assert_pixel(&decoded, 1, 0, [50, 100, 150, 200]);
    let info = probe_media(&abgr.build()).unwrap();
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(32));

    // 8-bit Luma expands to opaque grayscale.
    let luma = Spec::new(false, 3, 1, 6, 8, 0, vec![0, 128, 255]);
    let decoded = decode_dpx(&luma.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [128, 128, 128, 255]);
    assert_pixel(&decoded, 2, 0, [255, 255, 255, 255]);
    let info = probe_media(&luma.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.video_bits_per_pixel, Some(8));

    // 16-bit RGB big-endian samples with round-to-nearest scaling.
    let samples_rgb: [u16; 9] = [0, 0xFFFF, 0x8000, 0x7FFF, 0x0101, 0x4000, 0x8080, 1, 0xFFFE];
    let rgb16 = Spec::new(true, 3, 1, 50, 16, 0, write_u16_samples(&samples_rgb, true));
    let decoded = decode_dpx(&rgb16.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 255, 128, 255]);
    assert_pixel(&decoded, 1, 0, [127, 1, 64, 255]);
    assert_pixel(&decoded, 2, 0, [128, 0, 255, 255]);
    let info = probe_media(&rgb16.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(16));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.video_bits_per_pixel, Some(48));

    // 16-bit RGBA little-endian (XPDS), alpha scaled round-to-nearest.
    let samples_rgba: [u16; 8] = [0x0000, 0xFFFF, 0x8000, 0x7FFF, 0xFFFF, 0x0000, 0x0101, 0x8080];
    let rgba16 = Spec::new(false, 2, 1, 51, 16, 0, write_u16_samples(&samples_rgba, false));
    let decoded = decode_dpx(&rgba16.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [0, 255, 128, 127]);
    assert_pixel(&decoded, 1, 0, [255, 0, 1, 128]);
    let info = probe_media(&rgba16.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(16));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(64));

    // 16-bit Luma little-endian.
    let luma16 = Spec::new(
        false,
        2,
        1,
        6,
        16,
        0,
        write_u16_samples(&[0x8000, 0xFFFF], false),
    );
    let decoded = decode_dpx(&luma16.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [128, 128, 128, 255]);
    assert_pixel(&decoded, 1, 0, [255, 255, 255, 255]);
    let info = probe_media(&luma16.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(16));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.video_bits_per_pixel, Some(16));
}

#[test]
fn dpx_decodes_10bit_packed_and_filled_packings() {
    // Filled Method A RGB: 3 pixels = 9 samples = 3 words per row.
    let row0: [u16; 9] = [0, 1, 3, 511, 512, 1023, 100, 200, 300];
    let row1: [u16; 9] = [7, 9, 11, 13, 15, 17, 19, 21, 23];
    let mut data = build_filled_row_10(&row0, 1, true);
    data.extend_from_slice(&build_filled_row_10(&row1, 1, true));
    // Nonzero Method A padding bits (bits 1..0) are ignored.
    data[3] |= 0x3;
    let spec = Spec::new(true, 3, 2, 50, 10, 1, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    for (pixel_index, chunk) in row0.chunks_exact(3).enumerate() {
        assert_pixel(
            &decoded,
            pixel_index as u32,
            0,
            [scale10(chunk[0]), scale10(chunk[1]), scale10(chunk[2]), 255],
        );
    }
    for (pixel_index, chunk) in row1.chunks_exact(3).enumerate() {
        assert_pixel(
            &decoded,
            pixel_index as u32,
            1,
            [scale10(chunk[0]), scale10(chunk[1]), scale10(chunk[2]), 255],
        );
    }
    let info = probe_media(&spec.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(10));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.video_bits_per_pixel, Some(30));

    // Filled Method B RGB with nonzero Method B padding bits (bits 31..30).
    let row: [u16; 6] = [1023, 0, 512, 3, 2, 1];
    let mut data = build_filled_row_10(&row, 2, true);
    let first_word = u32::from_be_bytes(data[0..4].try_into().unwrap());
    data[0..4].copy_from_slice(&(first_word | 0xC000_0000).to_be_bytes());
    let spec = Spec::new(true, 2, 1, 50, 10, 2, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [255, 0, 128, 255]);
    assert_pixel(&decoded, 1, 0, [1, 0, 0, 255]);

    // Filled Method A RGBA: 2 pixels = 8 samples -> 3 words (last has 2
    // components plus unused slot). Little-endian header XPDS.
    let samples: [u16; 8] = [0, 100, 200, 1023, 512, 600, 700, 800];
    let data = build_filled_row_10(&samples, 1, false);
    assert_eq!(data.len(), 12);
    let spec = Spec::new(false, 2, 1, 51, 10, 1, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [scale10(0), scale10(100), scale10(200), scale10(1023)]);
    assert_pixel(&decoded, 1, 0, [scale10(512), scale10(600), scale10(700), scale10(800)]);
    let info = probe_media(&spec.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(10));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.video_bits_per_pixel, Some(40));

    // Filled Method A Luma: 4 pixels -> 2 words, natural pixel order.
    let samples: [u16; 4] = [0, 1, 2, 3];
    let data = build_filled_row_10(&samples, 1, true);
    assert_eq!(data.len(), 8);
    let spec = Spec::new(true, 4, 1, 6, 10, 1, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    let expected = [scale10(0), scale10(1), scale10(2), scale10(3)];
    for (x, value) in expected.iter().enumerate() {
        assert_pixel(&decoded, x as u32, 0, [*value, *value, *value, 255]);
    }
    let info = probe_media(&spec.build()).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(10));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.video_bits_per_pixel, Some(10));

    // Packed 10-bit RGB: 4 pixels = 12 samples = 120 bits -> 4 words (128
    // bits), samples cross word boundaries; unused trailing bits ignored.
    let row: [u16; 12] = [0, 1, 3, 511, 512, 1023, 33, 66, 99, 1000, 500, 250];
    let mut data = build_packed_row_10(&row, true);
    assert_eq!(data.len(), 16);
    data[15] |= 0x3F; // unused high 6 bits of the last word ignored
    let spec = Spec::new(true, 4, 1, 50, 10, 0, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    for (pixel_index, chunk) in row.chunks_exact(3).enumerate() {
        assert_pixel(
            &decoded,
            pixel_index as u32,
            0,
            [scale10(chunk[0]), scale10(chunk[1]), scale10(chunk[2]), 255],
        );
    }

    // Packed 10-bit rows restart on a 32-bit word boundary: width 3 RGB is 90
    // bits -> 3 words per row with 6 padding bits between the two rows.
    let row_a: [u16; 9] = [1023, 1023, 1023, 0, 0, 0, 512, 512, 512];
    let row_b: [u16; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let mut data = build_packed_row_10(&row_a, false);
    assert_eq!(data.len(), 12);
    data.extend_from_slice(&build_packed_row_10(&row_b, false));
    assert_eq!(data.len(), 24);
    let spec = Spec::new(false, 3, 2, 50, 10, 0, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&decoded, 1, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 0, [128, 128, 128, 255]);
    for (pixel_index, chunk) in row_b.chunks_exact(3).enumerate() {
        assert_pixel(
            &decoded,
            pixel_index as u32,
            1,
            [scale10(chunk[0]), scale10(chunk[1]), scale10(chunk[2]), 255],
        );
    }

    // Packed 10-bit 10->8 bit scaling boundary values and ABGR mapping.
    let row: [u16; 7] = [0, 1, 2, 3, 511, 512, 1023];
    let data = build_packed_row_10(&row, true);
    let spec = Spec::new(true, 7, 1, 6, 10, 0, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    let expected = [0, 0, 0, 1, 127, 128, 255];
    for (x, value) in expected.iter().enumerate() {
        assert_pixel(&decoded, x as u32, 0, [*value, *value, *value, 255]);
    }
    let abgr_samples: [u16; 4] = [1023, 512, 256, 0];
    let data = build_filled_row_10(&abgr_samples, 2, true);
    let spec = Spec::new(true, 1, 1, 52, 10, 2, data);
    let decoded = decode_dpx(&spec.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [scale10(0), scale10(256), scale10(512), scale10(1023)]);
}

#[test]
fn dpx_headers_padding_limits_malformed_and_unsupported() {
    let valid = rgb8_spec(1, 1, vec![10, 20, 30]).build();
    let decoded = decode_dpx(&valid).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 255]);

    // Truncation, trailing bytes, bad magic.
    assert_decode_error(&[], "truncated");
    assert_decode_error(b"SDPX", "truncated");
    assert_decode_error(&valid[..767], "truncated");
    assert_decode_error(&valid[..1400], "exceed");
    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"XXXX");
    assert_decode_error(&bad_magic, "magic");
    let mut truncated = valid.clone();
    truncated.pop();
    assert_decode_error(&truncated, "truncated");
    let mut trailing = valid.clone();
    trailing.push(0);
    assert_decode_error(&trailing, "trailing");

    // Version validation and generic/industry/user header sizes.
    let mut bad_version = rgb8_spec(1, 1, vec![1, 2, 3]);
    bad_version.version = *b"V3.0\0\0\0\0";
    assert_unsupported_error(&bad_version.build(), "version");
    let mut small_generic = rgb8_spec(1, 1, vec![1, 2, 3]);
    small_generic.generic_size = 1407;
    assert_decode_error(&small_generic.build(), "generic header size");
    let mut huge_generic = rgb8_spec(1, 1, vec![1, 2, 3]);
    huge_generic.generic_size = 0xFFFF_FFFF;
    assert_decode_error(&huge_generic.build(), "exceed");
    let mut offset_before_headers = rgb8_spec(1, 1, vec![1, 2, 3]);
    offset_before_headers.image_offset = 2047;
    offset_before_headers.header_len_override = Some(2048);
    assert_decode_error(&offset_before_headers.build(), "precedes");
    let mut offset_past_input = rgb8_spec(1, 1, vec![1, 2, 3]);
    offset_past_input.image_offset = 5000;
    offset_past_input.header_len_override = Some(2048);
    assert_decode_error(&offset_past_input.build(), "exceeds");
    let mut offset_at_end = rgb8_spec(1, 1, Vec::new());
    offset_at_end.header_len_override = Some(2048);
    assert_decode_error(&offset_at_end.build(), "truncated");

    // Minimal generic header 1408 with zero industry/user sizes is accepted.
    let mut minimal = rgb8_spec(2, 1, vec![1, 2, 3, 4, 5, 6]);
    minimal.generic_size = 1408;
    minimal.industry_size = 0;
    minimal.user_size = 0;
    minimal.image_offset = 1408;
    minimal.data_offset = 1408;
    minimal.header_len_override = Some(1408);
    let decoded = decode_dpx(&minimal.build()).unwrap();
    assert_pixel(&decoded, 0, 0, [1, 2, 3, 255]);
    assert_pixel(&decoded, 1, 0, [4, 5, 6, 255]);

    // User data and image-offset gap are ignored; image data starts at the
    // declared image offset.
    let mut with_user = rgb8_spec(1, 1, vec![9, 8, 7]);
    with_user.user_size = 64;
    with_user.image_offset = 2048 + 64;
    with_user.data_offset = with_user.image_offset;
    let mut user_bytes = with_user.build();
    for byte in &mut user_bytes[2048..2112] {
        *byte = 0xAA;
    }
    assert_pixel(&decode_dpx(&user_bytes).unwrap(), 0, 0, [9, 8, 7, 255]);
    let mut with_gap = rgb8_spec(1, 1, vec![6, 5, 4]);
    with_gap.image_offset = 4096;
    with_gap.data_offset = 4096;
    with_gap.header_len_override = Some(4096);
    let mut gap_bytes = with_gap.build();
    for byte in &mut gap_bytes[2048..4096] {
        *byte = 0x55;
    }
    assert_pixel(&decode_dpx(&gap_bytes).unwrap(), 0, 0, [6, 5, 4, 255]);

    // End-of-line padding after each row and end-of-image padding are
    // validated as part of the exact input span and ignored.
    let mut padded = rgb8_spec(2, 2, Vec::new());
    padded.eol_padding = 2;
    padded.eoa_padding = 3;
    padded.image_data = vec![
        10, 20, 30, 40, 50, 60, 0xAA, 0xBB, // row 0 + eol padding
        70, 80, 90, 100, 110, 120, 0xCC, 0xDD, // row 1 + eol padding
        1, 2, 3, // end-of-image padding
    ];
    let bytes = padded.build();
    let decoded = decode_dpx(&bytes).unwrap();
    assert_pixel(&decoded, 0, 0, [10, 20, 30, 255]);
    assert_pixel(&decoded, 1, 1, [100, 110, 120, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(2), Some(2)));
    let mut truncated_padding = bytes.clone();
    truncated_padding.pop();
    assert_decode_error(&truncated_padding, "truncated");
    let mut missing_eol = padded.clone();
    missing_eol.eol_padding = 0;
    missing_eol.eoa_padding = 0;
    assert_decode_error(&missing_eol.build(), "trailing");
    let mut unspecified_padding = rgb8_spec(1, 1, vec![1, 2, 3]);
    unspecified_padding.eol_padding = 0xFFFF_FFFF;
    unspecified_padding.eoa_padding = 0xFFFF_FFFF;
    assert_pixel(
        &decode_dpx(&unspecified_padding.build()).unwrap(),
        0,
        0,
        [1, 2, 3, 255],
    );
    let mut excessive_padding = rgb8_spec(1, 1, vec![1, 2, 3]);
    excessive_padding.eol_padding = 0xFFFF_FFFE;
    assert_unsupported_error(&excessive_padding.build(), "exceeds the");

    // Element data offset mismatch.
    let mut mismatch = rgb8_spec(1, 1, vec![1, 2, 3]);
    mismatch.data_offset = 2049;
    assert_decode_error(&mismatch.build(), "does not match");

    // Orientation, number of elements, dimensions.
    for orientation in 1..=7u16 {
        let mut spec = rgb8_spec(1, 1, vec![1, 2, 3]);
        spec.orientation = orientation;
        assert_unsupported_error(&spec.build(), "orientation");
    }
    let mut bad_orientation = rgb8_spec(1, 1, vec![1, 2, 3]);
    bad_orientation.orientation = 8;
    assert_decode_error(&bad_orientation.build(), "orientation");
    let mut no_elements = rgb8_spec(1, 1, vec![1, 2, 3]);
    no_elements.number_elements = 0;
    assert_decode_error(&no_elements.build(), "number of elements");
    let mut multi_element = rgb8_spec(1, 1, vec![1, 2, 3]);
    multi_element.number_elements = 2;
    assert_unsupported_error(&multi_element.build(), "multi-element");
    let zero_width = rgb8_spec(0, 1, Vec::new());
    assert_decode_error(&zero_width.build(), "dimensions");
    let zero_height = rgb8_spec(1, 0, Vec::new());
    assert_decode_error(&zero_height.build(), "dimensions");

    // Encryption, encoding, descriptors, bit sizes, packing.
    let mut encrypted = rgb8_spec(1, 1, vec![1, 2, 3]);
    encrypted.encryption_key = 1;
    assert_unsupported_error(&encrypted.build(), "encrypted");
    let mut rle = rgb8_spec(1, 1, vec![1, 2, 3]);
    rle.encoding = 1;
    assert_unsupported_error(&rle.build(), "rle");
    let mut other_encoding = rgb8_spec(1, 1, vec![1, 2, 3]);
    other_encoding.encoding = 2;
    assert_unsupported_error(&other_encoding.build(), "encoding");
    for descriptor in [0u8, 1, 4, 100, 102, 103, 150, 255] {
        let mut spec = rgb8_spec(1, 1, vec![1, 2, 3]);
        spec.descriptor = descriptor;
        assert_unsupported_error(&spec.build(), "descriptor");
    }
    for bit_size in [0u8, 1, 12, 32, 64] {
        let mut spec = rgb8_spec(1, 1, vec![1, 2, 3]);
        spec.bit_size = bit_size;
        assert_unsupported_error(&spec.build(), "bit size");
    }
    let mut bad_packing = Spec::new(true, 1, 1, 50, 10, 3, vec![0; 4]);
    bad_packing.header_len_override = Some(2048);
    assert_unsupported_error(&bad_packing.build(), "packing");
    for packing in [1u16, 2] {
        let mut spec = rgb8_spec(1, 1, vec![1, 2, 3]);
        spec.packing = packing;
        assert_unsupported_error(&spec.build(), "packing");
        let mut spec16 = Spec::new(true, 1, 1, 50, 16, packing, vec![0; 6]);
        assert_unsupported_error(&spec16.build(), "packing");
    }

    // 10-bit truncated/trailing data for packed and filled rows.
    let mut packed = Spec::new(true, 3, 1, 50, 10, 0, build_packed_row_10(&[1; 9], true));
    let mut packed_bytes = packed.build();
    packed_bytes.pop();
    assert_decode_error(&packed_bytes, "truncated");
    let mut packed_trailing = packed.build();
    packed_trailing.push(0);
    assert_decode_error(&packed_trailing, "trailing");
    packed.image_data = build_filled_row_10(&[1; 9], 1, true);
    let mut filled_bytes = packed.build();
    filled_bytes.pop();
    assert_decode_error(&filled_bytes, "truncated");
}
