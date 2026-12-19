//! M35 codec coverage: TIFF stills (decode/encode) and OpenEXR HDR
//! (linear f32 decode/encode, RGBA8 conversion, limits, typed errors).

use std::io::Cursor;

use exr::prelude::{
    f16, AnyChannel, AnyChannels, Blocks, Compression as ExrCompression, Encoding,
    FlatSamples, Image as ExrImage, Layer as ExrLayer, LineOrder, SmallVec, Vec2,
    WritableImage,
};
use ninocut_codec::{
    CodecError, ContainerFormat, Frame, HdrFrame, MAX_EXR_DIMENSION, MAX_EXR_INPUT_BYTES,
    MAX_EXR_OUTPUT_BYTES, MAX_EXR_PIXELS, MAX_TIFF_DIMENSION, MAX_TIFF_INPUT_BYTES,
    MAX_TIFF_OUTPUT_BYTES, MAX_TIFF_PIXELS, decode_exr, decode_exr_rgba8, decode_tiff,
    encode_exr, encode_exr_rgba8, encode_tiff, hdr_to_frame, probe_media,
};
use tiff::encoder::colortype::{Gray8, Gray16, RGB8, RGBA8};
use tiff::encoder::{Compression as TiffCompression, DeflateLevel, TiffEncoder};

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// TIFF
// ---------------------------------------------------------------------------

fn sample_rgba_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 37 + 11) as u8,
                (y * 53 + 7) as u8,
                ((x + y) * 29) as u8,
                match (x + y) % 4 {
                    0 => 255,
                    1 => 128,
                    2 => 0,
                    _ => 64,
                },
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn encode_tiff_fixture_gray8(width: u32, height: u32, data: &[u8]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor).unwrap();
        encoder.write_image::<Gray8>(width, height, data).unwrap();
    }
    cursor.into_inner()
}

fn encode_tiff_fixture_rgb8(width: u32, height: u32, data: &[u8]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor).unwrap();
        encoder.write_image::<RGB8>(width, height, data).unwrap();
    }
    cursor.into_inner()
}

fn encode_tiff_fixture_rgba8(
    width: u32,
    height: u32,
    data: &[u8],
    compression: TiffCompression,
) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor)
            .unwrap()
            .with_compression(compression);
        encoder.write_image::<RGBA8>(width, height, data).unwrap();
    }
    cursor.into_inner()
}

fn encode_tiff_fixture_gray16(width: u32, height: u32, data: &[u16]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor).unwrap();
        encoder.write_image::<Gray16>(width, height, data).unwrap();
    }
    cursor.into_inner()
}

fn patch_tiff_ifd_short_1(bytes: &mut [u8], tag: u16, value: u16) -> bool {
    if bytes.len() < 10 || &bytes[0..2] != b"II" {
        return false;
    }
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if ifd + 2 > bytes.len() {
        return false;
    }
    let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    for index in 0..count {
        let entry = ifd + 2 + index * 12;
        if entry + 12 > bytes.len() {
            return false;
        }
        let entry_tag = u16::from_le_bytes(bytes[entry..entry + 2].try_into().unwrap());
        if entry_tag == tag {
            bytes[entry + 8..entry + 10].copy_from_slice(&value.to_le_bytes());
            return true;
        }
    }
    false
}

fn push_ifd_entry(out: &mut Vec<u8>, tag: u16, field_type: u16, count: u32, value: u32) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&field_type.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    if field_type == 3 {
        out.extend_from_slice(&(value as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
    } else {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn craft_header_only_tiff(width: u32, height: u32) -> Vec<u8> {
    let entries: usize = 9;
    let pixel_offset = 8 + 2 + entries * 12 + 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(entries as u16).to_le_bytes());
    push_ifd_entry(&mut out, 256, 4, 1, width);
    push_ifd_entry(&mut out, 257, 4, 1, height);
    push_ifd_entry(&mut out, 258, 3, 1, 8);
    push_ifd_entry(&mut out, 259, 3, 1, 1);
    push_ifd_entry(&mut out, 262, 3, 1, 1);
    push_ifd_entry(&mut out, 273, 4, 1, pixel_offset as u32);
    push_ifd_entry(&mut out, 277, 3, 1, 1);
    push_ifd_entry(&mut out, 278, 4, 1, height);
    push_ifd_entry(&mut out, 279, 4, 1, 0);
    out.extend_from_slice(&0u32.to_le_bytes());
    debug_assert_eq!(out.len(), pixel_offset);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out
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

#[test]
fn tiff_round_trip_is_deterministic_and_preserves_rgba() {
    let frame = sample_rgba_frame(5, 3);
    let first = encode_tiff(&frame).expect("encode TIFF");
    let second = encode_tiff(&frame).expect("encode TIFF again");
    assert_eq!(first, second, "TIFF encode must be deterministic");
    assert_eq!(&first[0..2], b"II");
    assert_eq!(u16::from_le_bytes(first[2..4].try_into().unwrap()), 42);
    let decoded = decode_tiff(&first).expect("decode TIFF");
    assert_eq!(decoded, frame);

    let probed = probe_media(&first).expect("probe TIFF");
    assert_eq!(probed.container, ContainerFormat::Tiff);
    assert_eq!(probed.width, Some(5));
    assert_eq!(probed.height, Some(3));
    assert!(probed.has_video);
    assert!(!probed.has_audio);
    assert_eq!(probed.video_codec.as_deref(), Some("tiff"));

    let constants = (
        MAX_TIFF_DIMENSION,
        MAX_TIFF_PIXELS,
        MAX_TIFF_INPUT_BYTES,
        MAX_TIFF_OUTPUT_BYTES,
    );
    assert_eq!(constants, (16_384, 64 * 1024 * 1024, 256 * 1024 * 1024, 256 * 1024 * 1024));
}

#[test]
fn tiff_decodes_gray_rgb_rgba_and_compressions() {
    // 8-bit grayscale expands to opaque RGBA.
    let gray = encode_tiff_fixture_gray8(2, 2, &[0, 64, 128, 255]);
    let decoded = decode_tiff(&gray).expect("decode gray TIFF");
    assert_eq!(
        decoded,
        Frame::new(
            2,
            2,
            vec![
                0, 0, 0, 255, 64, 64, 64, 255, 128, 128, 128, 255, 255, 255, 255, 255
            ]
        )
        .unwrap()
    );

    // WhiteIsZero grayscale is inverted by the decoder.
    let mut white_is_zero = gray.clone();
    assert!(patch_tiff_ifd_short_1(&mut white_is_zero, 262, 0));
    let decoded = decode_tiff(&white_is_zero).expect("decode WhiteIsZero TIFF");
    assert_eq!(
        decoded,
        Frame::new(
            2,
            2,
            vec![
                255, 255, 255, 255, 191, 191, 191, 255, 127, 127, 127, 255, 0, 0, 0, 255
            ]
        )
        .unwrap()
    );

    // 8-bit RGB becomes opaque RGBA.
    let rgb = encode_tiff_fixture_rgb8(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30]);
    let decoded = decode_tiff(&rgb).expect("decode RGB TIFF");
    assert_eq!(
        decoded,
        Frame::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 10, 20, 30, 255
            ]
        )
        .unwrap()
    );

    // RGBA8 preserves alpha for uncompressed, Deflate, and LZW.
    let frame = sample_rgba_frame(4, 2);
    for compression in [
        TiffCompression::Uncompressed,
        TiffCompression::Deflate(DeflateLevel::Balanced),
        TiffCompression::Lzw,
    ] {
        let fixture = encode_tiff_fixture_rgba8(4, 2, frame.rgba(), compression);
        let decoded = decode_tiff(&fixture).expect("decode compressed RGBA TIFF");
        assert_eq!(decoded, frame);
        let probed = probe_media(&fixture).expect("probe compressed TIFF");
        assert_eq!(probed.width, Some(4));
        assert_eq!(probed.height, Some(2));
    }
}

#[test]
fn tiff_multipage_decodes_first_page_deterministically() {
    let first = sample_rgba_frame(3, 2);
    let second = sample_rgba_frame(2, 1);
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut cursor).unwrap();
        encoder
            .write_image::<RGBA8>(3, 2, first.rgba())
            .unwrap();
        encoder
            .write_image::<RGBA8>(2, 1, second.rgba())
            .unwrap();
    }
    let multi_page = cursor.into_inner();
    let decoded = decode_tiff(&multi_page).expect("decode first page of multipage TIFF");
    assert_eq!(decoded, first);
    assert_eq!(decode_tiff(&multi_page).unwrap(), decoded);
    let probed = probe_media(&multi_page).expect("probe multipage TIFF");
    assert_eq!(probed.width, Some(3));
    assert_eq!(probed.height, Some(2));
}

#[test]
fn tiff_rejects_malformed_unsupported_and_oversized_inputs() {
    assert_decode_error(decode_tiff(&[]));
    assert_decode_error(decode_tiff(b"II*\0"));
    assert_decode_error(decode_tiff(b"not a tiff file"));
    let good = encode_tiff(&sample_rgba_frame(4, 3)).unwrap();
    let mut truncated = good.clone();
    truncated.pop();
    assert_decode_error(decode_tiff(&truncated));

    // PackBits is intentionally outside the supported compression subset.
    let packed = encode_tiff_fixture_rgba8(
        3,
        2,
        sample_rgba_frame(3, 2).rgba(),
        TiffCompression::Packbits,
    );
    assert_unsupported(decode_tiff(&packed));

    // 16-bit samples are unsupported (only 8-bit grayscale/RGB/RGBA).
    let gray16 = encode_tiff_fixture_gray16(2, 1, &[0, 65_535]);
    assert_unsupported(decode_tiff(&gray16));

    // Dimension bounds are rejected before pixel allocation.
    let side = craft_header_only_tiff(16_385, 1);
    assert_unsupported(decode_tiff(&side));
    let pixels = craft_header_only_tiff(10_000, 7_000);
    assert_unsupported(decode_tiff(&pixels));
}

// ---------------------------------------------------------------------------
// OpenEXR
// ---------------------------------------------------------------------------

fn exr_channels(channels: Vec<(&str, FlatSamples)>) -> AnyChannels<FlatSamples> {
    AnyChannels::sort(SmallVec::from_vec(
        channels
            .into_iter()
            .map(|(name, samples)| AnyChannel::new(name, samples))
            .collect(),
    ))
}

fn encode_exr_fixture(
    width: usize,
    height: usize,
    channels: AnyChannels<FlatSamples>,
    compression: ExrCompression,
    blocks: Blocks,
) -> Vec<u8> {
    let encoding = Encoding {
        compression,
        blocks,
        line_order: LineOrder::Increasing,
    };
    let image: ExrImage<ExrLayer<AnyChannels<FlatSamples>>> =
        ExrImage::from_encoded_channels((width, height), encoding, channels);
    let mut cursor = Cursor::new(Vec::new());
    image
        .write()
        .non_parallel()
        .to_buffered(&mut cursor)
        .expect("write EXR fixture");
    cursor.into_inner()
}

fn patch_exr_data_window(bytes: &mut [u8], x_max: i32, y_max: i32) {
    let needle = b"dataWindow\0box2i\0";
    let position = find_subslice(bytes, needle).expect("dataWindow attribute");
    let value = position + needle.len() + 4;
    bytes[value + 8..value + 12].copy_from_slice(&x_max.to_le_bytes());
    bytes[value + 12..value + 16].copy_from_slice(&y_max.to_le_bytes());
}

fn patch_exr_compression(bytes: &mut [u8], compression: u8) {
    let needle = b"compression\0compression\0";
    let position = find_subslice(bytes, needle).expect("compression attribute");
    bytes[position + needle.len() + 4] = compression;
}

fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

fn assert_hdr_unsupported(result: Result<HdrFrame, CodecError>) {
    match result {
        Err(CodecError::Unsupported(message)) => assert!(!message.is_empty()),
        other => panic!("expected CodecError::Unsupported, got {other:?}"),
    }
}

fn assert_hdr_decode_error(result: Result<HdrFrame, CodecError>) {
    match result {
        Err(CodecError::Decode(message)) => assert!(!message.is_empty()),
        other => panic!("expected CodecError::Decode, got {other:?}"),
    }
}

#[test]
fn exr_decodes_half_float_gray_tiled_and_zip_fixtures() {
    // Half RGB without alpha -> alpha defaults to 1.0.
    let half_rgb = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            (
                "B",
                FlatSamples::F16(vec![f16::from_f32(0.75), f16::from_f32(-1.0)]),
            ),
            (
                "G",
                FlatSamples::F16(vec![f16::from_f32(0.5), f16::from_f32(0.0)]),
            ),
            (
                "R",
                FlatSamples::F16(vec![f16::from_f32(0.25), f16::from_f32(2.0)]),
            ),
        ]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    let hdr = decode_exr(&half_rgb).expect("decode half RGB EXR");
    assert_eq!((hdr.width(), hdr.height()), (2, 1));
    let pixels = hdr.pixels();
    assert_close(pixels[0], 0.25, 0.0);
    assert_close(pixels[1], 0.5, 0.0);
    assert_close(pixels[2], 0.75, 0.0);
    assert_close(pixels[3], 1.0, 0.0);
    assert_close(pixels[4], 2.0, 0.0);
    assert_close(pixels[5], 0.0, 0.0);
    assert_close(pixels[6], -1.0, 0.0);
    assert_close(pixels[7], 1.0, 0.0);

    // Float RGBA preserves alpha values.
    let float_rgba = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            ("A", FlatSamples::F32(vec![0.25, 0.0])),
            ("B", FlatSamples::F32(vec![0.1, 4.0])),
            ("G", FlatSamples::F32(vec![0.2, 5.5])),
            ("R", FlatSamples::F32(vec![0.3, -2.5])),
        ]),
        ExrCompression::ZIP16,
        Blocks::ScanLines,
    );
    let hdr = decode_exr(&float_rgba).expect("decode float RGBA ZIP EXR");
    assert_eq!(
        hdr.pixels(),
        &[0.3, 0.2, 0.1, 0.25, -2.5, 5.5, 4.0, 0.0]
    );

    // Single luminance Y half channel expands to R=G=B with alpha 1.0.
    let gray = encode_exr_fixture(
        2,
        2,
        exr_channels(vec![(
            "Y",
            FlatSamples::F16(vec![
                f16::from_f32(0.25),
                f16::from_f32(0.5),
                f16::from_f32(0.75),
                f16::from_f32(1.5),
            ]),
        )]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    let hdr = decode_exr(&gray).expect("decode grayscale EXR");
    let pixels = hdr.pixels();
    for (index, expected) in [0.25f32, 0.5, 0.75, 1.5].iter().enumerate() {
        let base = index * 4;
        assert_close(pixels[base], *expected, 0.0);
        assert_close(pixels[base + 1], *expected, 0.0);
        assert_close(pixels[base + 2], *expected, 0.0);
        assert_close(pixels[base + 3], 1.0, 0.0);
    }

    // Single-resolution tiled EXR (3x3 with 2x2 tiles).
    let mut red = Vec::new();
    let mut green = Vec::new();
    let mut blue = Vec::new();
    for y in 0..3 {
        for x in 0..3 {
            red.push((x + y) as f32 * 0.25);
            green.push(x as f32 * 0.5);
            blue.push(y as f32 * 0.75);
        }
    }
    let tiled = encode_exr_fixture(
        3,
        3,
        exr_channels(vec![
            ("B", FlatSamples::F32(blue)),
            ("G", FlatSamples::F32(green)),
            ("R", FlatSamples::F32(red)),
        ]),
        ExrCompression::Uncompressed,
        Blocks::Tiles(Vec2(2, 2)),
    );
    let hdr = decode_exr(&tiled).expect("decode tiled EXR");
    assert_eq!((hdr.width(), hdr.height()), (3, 3));
    for y in 0..3usize {
        for x in 0..3usize {
            let base = (y * 3 + x) * 4;
            assert_close(hdr.pixels()[base], (x + y) as f32 * 0.25, 0.0);
            assert_close(hdr.pixels()[base + 1], x as f32 * 0.5, 0.0);
            assert_close(hdr.pixels()[base + 2], y as f32 * 0.75, 0.0);
            assert_close(hdr.pixels()[base + 3], 1.0, 0.0);
        }
    }
}

#[test]
fn exr_hdr_round_trip_tone_map_and_rgba8_round_trip() {
    // Linear HDR round trip is exact and deterministic.
    let hdr = HdrFrame::new(
        2,
        2,
        vec![
            4.5, -0.5, 0.25, 0.5, 0.0, 0.5, 2.5, 1.0, -1.0, 0.125, 0.75, 0.0, 2.0, 4.0, 8.0,
            2.0,
        ],
    )
    .unwrap();
    let first = encode_exr(&hdr).expect("encode EXR");
    let second = encode_exr(&hdr).expect("encode EXR again");
    assert_eq!(first, second, "EXR encode must be deterministic");
    assert_eq!(&first[0..4], &[0x76, 0x2F, 0x31, 0x01]);
    let decoded = decode_exr(&first).expect("decode EXR");
    assert_eq!(decoded, hdr);

    let probed = probe_media(&first).expect("probe EXR");
    assert_eq!(probed.container, ContainerFormat::Exr);
    assert_eq!(probed.width, Some(2));
    assert_eq!(probed.height, Some(2));
    assert!(probed.has_video);
    assert!(!probed.has_audio);
    assert_eq!(probed.video_codec.as_deref(), Some("exr"));

    // Documented conversion: clamp linear RGB to [0,1] + sRGB OETF, linear
    // alpha clamp, highlights above linear 1.0 clip to 255.
    let frame = hdr_to_frame(&hdr).expect("convert HDR to RGBA8");
    assert_eq!(frame.width(), 2);
    assert_eq!(decode_exr_rgba8(&first).unwrap(), frame);
    assert_eq!(
        &frame.rgba()[0..8],
        &[255, 0, 137, 128, 0, 188, 255, 255]
    );
    assert_eq!(&frame.rgba()[12..16], &[255, 255, 255, 255]);

    // Special values map deterministically.
    let special = HdrFrame::new(
        2,
        1,
        vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2.0, 0.0, 0.001, 10.0, -1.0],
    )
    .unwrap();
    let frame = hdr_to_frame(&special).unwrap();
    assert_eq!(&frame.rgba()[0..4], &[0, 255, 0, 255]);
    assert_eq!(frame.rgba()[4], 0);
    assert!(frame.rgba()[5] > 0);
    assert_eq!(frame.rgba()[6], 255);
    assert_eq!(frame.rgba()[7], 0);

    // All 256 sRGB bytes round trip exactly through RGBA8 -> linear EXR ->
    // RGBA8.
    let mut rgba = Vec::new();
    for value in 0..=255u8 {
        rgba.extend_from_slice(&[value, value, value, 255 - value]);
    }
    let ramp = Frame::new(256, 1, rgba).unwrap();
    let exr = encode_exr_rgba8(&ramp).expect("encode RGBA8 EXR");
    let linear = decode_exr(&exr).expect("decode linear EXR");
    assert_eq!(decode_exr_rgba8(&exr).unwrap(), ramp);
    // sRGB 128 -> linear ~0.2158605; alpha 128/255 -> ~0.5019608.
    let srgb128 = f64::from(128u8) / 255.0;
    let srgb128 = if srgb128 <= 0.04045 {
        srgb128 / 12.92
    } else {
        ((srgb128 + 0.055) / 1.055).powf(2.4)
    } as f32;
    assert_close(linear.pixels()[128 * 4], srgb128, 1.0e-6);
    assert_close(linear.pixels()[128 * 4 + 1], srgb128, 1.0e-6);
    assert_close(linear.pixels()[128 * 4 + 2], srgb128, 1.0e-6);
    assert_close(linear.pixels()[128 * 4 + 3], 127.0 / 255.0, 1.0e-6);
    assert_eq!(
        (
            MAX_EXR_DIMENSION,
            MAX_EXR_PIXELS,
            MAX_EXR_INPUT_BYTES,
            MAX_EXR_OUTPUT_BYTES
        ),
        (16_384, 64 * 1024 * 1024, 256 * 1024 * 1024, 256 * 1024 * 1024)
    );
    assert!(HdrFrame::new(0, 1, Vec::new()).is_err());
    assert!(HdrFrame::new(1, 1, vec![0.0; 3]).is_err());
    assert!(encode_exr(&HdrFrame::new(16_385, 1, vec![0.0; 16_385 * 4]).unwrap()).is_err());
}

#[test]
fn exr_rejects_malformed_unsupported_and_oversized_inputs() {
    let valid = encode_exr(&HdrFrame::new(2, 1, vec![0.25; 8]).unwrap()).unwrap();
    assert_hdr_decode_error(decode_exr(&[]));
    assert_hdr_decode_error(decode_exr(b"not an exr"));
    assert_hdr_decode_error(decode_exr(&valid[..20]));
    let mut truncated = valid.clone();
    truncated.truncate(truncated.len() - 5);
    assert_hdr_decode_error(decode_exr(&truncated));

    // Non-version-2 files are unsupported.
    let mut wrong_version = valid.clone();
    wrong_version[4..8].copy_from_slice(&3u32.to_le_bytes());
    assert_hdr_unsupported(decode_exr(&wrong_version));

    // Deep data and multipart feature flags are typed unsupported.
    let mut deep = valid.clone();
    let flags = u32::from_le_bytes(deep[4..8].try_into().unwrap()) | (1 << 11);
    deep[4..8].copy_from_slice(&flags.to_le_bytes());
    assert_hdr_unsupported(decode_exr(&deep));
    let mut multipart = valid.clone();
    let flags = u32::from_le_bytes(multipart[4..8].try_into().unwrap()) | (1 << 12);
    multipart[4..8].copy_from_slice(&flags.to_le_bytes());
    assert_hdr_unsupported(decode_exr(&multipart));
    let mut reserved = valid.clone();
    let flags = u32::from_le_bytes(reserved[4..8].try_into().unwrap()) | (1 << 13);
    reserved[4..8].copy_from_slice(&flags.to_le_bytes());
    assert_hdr_unsupported(decode_exr(&reserved));

    // Unsupported compression code (B44 = 6) is rejected before decoding.
    let mut unsupported_compression = valid.clone();
    patch_exr_compression(&mut unsupported_compression, 6);
    assert_hdr_unsupported(decode_exr(&unsupported_compression));

    // Unsupported channel layouts: missing B, extra Z, U32 samples, Y+R.
    let missing_blue = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            ("G", FlatSamples::F32(vec![0.0, 0.0])),
            ("R", FlatSamples::F32(vec![0.0, 0.0])),
        ]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    assert_hdr_unsupported(decode_exr(&missing_blue));
    let extra_channel = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            ("B", FlatSamples::F32(vec![0.0, 0.0])),
            ("G", FlatSamples::F32(vec![0.0, 0.0])),
            ("R", FlatSamples::F32(vec![0.0, 0.0])),
            ("Z", FlatSamples::F32(vec![0.0, 0.0])),
        ]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    assert_hdr_unsupported(decode_exr(&extra_channel));
    let u32_channels = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            ("B", FlatSamples::U32(vec![0, 0])),
            ("G", FlatSamples::U32(vec![0, 0])),
            ("R", FlatSamples::U32(vec![0, 0])),
        ]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    assert_hdr_unsupported(decode_exr(&u32_channels));
    let mixed_gray_rgb = encode_exr_fixture(
        2,
        1,
        exr_channels(vec![
            ("B", FlatSamples::F32(vec![0.0, 0.0])),
            ("G", FlatSamples::F32(vec![0.0, 0.0])),
            ("R", FlatSamples::F32(vec![0.0, 0.0])),
            ("Y", FlatSamples::F32(vec![0.0, 0.0])),
        ]),
        ExrCompression::Uncompressed,
        Blocks::ScanLines,
    );
    assert_hdr_unsupported(decode_exr(&mixed_gray_rgb));

    // Header dimension/output bounds are rejected before pixel allocation.
    let mut side = valid.clone();
    patch_exr_data_window(&mut side, 16_384, 0);
    assert_hdr_unsupported(decode_exr(&side));
    let mut pixels = valid.clone();
    patch_exr_data_window(&mut pixels, 9_999, 6_999);
    assert_hdr_unsupported(decode_exr(&pixels));
    let mut hdr_output = valid.clone();
    patch_exr_data_window(&mut hdr_output, 8_191, 8_191);
    assert_hdr_unsupported(decode_exr(&hdr_output));
}
