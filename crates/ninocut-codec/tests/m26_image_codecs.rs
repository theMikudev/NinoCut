use ninocut_codec::{
    CodecError, ContainerFormat, Frame, decode_jpeg, decode_webp_animation,
    decode_webp_animation_with_timing, decode_webp_frames, encode_webp,
    encode_webp_animation, encode_webp_lossy, probe_media,
};

const CMYK_ADOBE: &[u8] = include_bytes!("fixtures/cmyk_adobe.jpg");
const YCCK_ADOBE: &[u8] = include_bytes!("fixtures/ycck_adobe.jpg");
const L16_GRAY16: &[u8] = include_bytes!("fixtures/l16_gray16_lossless.jpg");
const L12_GRAY12: &[u8] = include_bytes!("fixtures/l12_gray12_lossless.jpg");

fn solid_frame(width: u32, height: u32, rgba: [u8; 4]) -> Frame {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&rgba);
    }
    Frame::new(width, height, pixels).unwrap()
}

fn gradient_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 255 / width.max(1)) as u8,
                (y * 255 / height.max(1)) as u8,
                ((x + y) * 127 / (width + height).max(1)) as u8,
                255,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn mean_channel_error(left: &Frame, right: &Frame) -> f64 {
    assert_eq!((left.width(), left.height()), (right.width(), right.height()));
    let mut total = 0u64;
    for (source, decoded) in left
        .rgba()
        .chunks_exact(4)
        .zip(right.rgba().chunks_exact(4))
    {
        for channel in 0..3 {
            total += (i32::from(source[channel]) - i32::from(decoded[channel]))
                .unsigned_abs() as u64;
        }
    }
    total as f64 / (left.width() as f64 * left.height() as f64 * 3.0)
}

fn pixel_at(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let pixel = &frame.rgba()[offset..offset + 4];
    [pixel[0], pixel[1], pixel[2], pixel[3]]
}

#[test]
fn webp_lossy_round_trip_is_deterministic_and_bounded() {
    let frame = gradient_frame(32, 24);
    let first = encode_webp_lossy(&frame, 80).unwrap();
    let second = encode_webp_lossy(&frame, 80).unwrap();
    assert_eq!(first, second, "lossy WebP encoding must be deterministic");
    assert!(first.starts_with(b"RIFF"));
    assert_eq!(&first[8..12], b"WEBP");

    let frames = decode_webp_frames(&first).unwrap();
    assert_eq!(frames.len(), 1);
    let decoded = &frames[0];
    assert_eq!((decoded.width(), decoded.height()), (32, 24));
    assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    let error = mean_channel_error(&frame, decoded);
    assert!(error < 25.0, "lossy WebP mean error too high: {error}");

    let solid = solid_frame(16, 16, [200, 120, 40, 255]);
    let encoded = encode_webp_lossy(&solid, 90).unwrap();
    let solid_frames = decode_webp_frames(&encoded).unwrap();
    let center = pixel_at(&solid_frames[0], 8, 8);
    for (channel, expected) in [200i32, 120, 40].into_iter().enumerate() {
        let difference = (i32::from(center[channel]) - expected).abs();
        assert!(difference <= 24, "solid WebP colour drifted: {difference}");
    }
    assert_eq!(center[3], 255);

    let alpha_source = solid_frame(8, 8, [20, 40, 60, 128]);
    let alpha_encoded = encode_webp_lossy(&alpha_source, 90).unwrap();
    let alpha_frames = decode_webp_frames(&alpha_encoded).unwrap();
    let alpha_pixel = pixel_at(&alpha_frames[0], 4, 4);
    assert_eq!(alpha_pixel[3], 128, "lossy WebP alpha must round-trip");
    for (channel, expected) in [20i32, 40, 60].into_iter().enumerate() {
        let difference = (i32::from(alpha_pixel[channel]) - expected).abs();
        assert!(difference <= 30, "lossy alpha colour drifted: {difference}");
    }

    assert!(matches!(
        encode_webp_lossy(&frame, 0).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        encode_webp_lossy(&frame, 101).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        encode_webp_lossy(&Frame::black(16_385, 1).unwrap(), 80).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let lossless_frame = solid_frame(4, 4, [10, 20, 30, 200]);
    let lossless = encode_webp(&lossless_frame).unwrap();
    let decoded = decode_webp_frames(&lossless).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0], lossless_frame);
}

#[test]
fn webp_animation_lossless_round_trips_all_frames_and_timing() {
    let frames = vec![
        solid_frame(8, 8, [255, 0, 0, 255]),
        solid_frame(8, 8, [0, 255, 0, 128]),
        solid_frame(8, 8, [0, 0, 255, 0]),
    ];
    let first = encode_webp_animation(&frames, 10, 1, true, 80, true).unwrap();
    let second = encode_webp_animation(&frames, 10, 1, true, 80, true).unwrap();
    assert_eq!(first, second, "animated WebP encoding must be deterministic");
    assert!(first.starts_with(b"RIFF"));
    assert_eq!(&first[8..12], b"WEBP");

    let animation = decode_webp_animation(&first).unwrap();
    assert_eq!((animation.width, animation.height), (8, 8));
    assert_eq!(animation.loop_count, 0);
    assert_eq!(animation.delays_ms, vec![100, 100, 100]);
    assert_eq!(animation.frames, frames);
    assert_eq!(decode_webp_frames(&first).unwrap(), frames);
    assert_eq!(decode_webp_animation_with_timing(&first).unwrap(), animation);
    assert_eq!(animation.delays_ms.len(), animation.frames.len());

    let once = encode_webp_animation(&frames[..1], 4, 1, false, 50, true).unwrap();
    let animation = decode_webp_animation(&once).unwrap();
    assert_eq!(animation.loop_count, 1);
    assert_eq!(animation.delays_ms, vec![250]);
    assert_eq!(animation.frames.as_slice(), &frames[..1]);
}

#[test]
fn webp_animation_lossy_round_trips_frames_order_and_alpha() {
    let frames = vec![
        solid_frame(16, 16, [220, 30, 40, 255]),
        solid_frame(16, 16, [30, 200, 60, 128]),
        solid_frame(16, 16, [40, 60, 220, 64]),
    ];
    let first = encode_webp_animation(&frames, 30, 1, false, 85, false).unwrap();
    let second = encode_webp_animation(&frames, 30, 1, false, 85, false).unwrap();
    assert_eq!(first, second, "lossy animation encoding must be deterministic");
    let animation = decode_webp_animation(&first).unwrap();
    assert_eq!((animation.width, animation.height), (16, 16));
    assert_eq!(animation.loop_count, 1);
    assert_eq!(animation.delays_ms, vec![33, 33, 34]);
    assert_eq!(animation.frames.len(), frames.len());
    assert_eq!(animation.delays_ms.iter().sum::<u32>(), 100);

    for (source, decoded) in frames.iter().zip(&animation.frames) {
        assert_eq!((decoded.width(), decoded.height()), (16, 16));
        let error = mean_channel_error(source, decoded);
        assert!(error < 25.0, "lossy animation mean error too high: {error}");
        let source_pixel = pixel_at(source, 8, 8);
        let decoded_pixel = pixel_at(decoded, 8, 8);
        assert_eq!(
            decoded_pixel[3], source_pixel[3],
            "lossy WebP alpha plane must round-trip"
        );
        for channel in 0..3 {
            let difference =
                (i32::from(decoded_pixel[channel]) - i32::from(source_pixel[channel])).abs();
            assert!(difference <= 30, "animated colour drifted: {difference}");
        }
    }
}

#[test]
fn webp_animation_rejects_invalid_inputs_and_malformed_streams() {
    let frame = solid_frame(4, 4, [1, 2, 3, 255]);
    assert!(matches!(
        encode_webp_animation(&[], 10, 1, true, 80, true).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone(), solid_frame(5, 4, [1, 2, 3, 255])], 10, 1, true, 80, true)
            .unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone()], 0, 1, true, 80, true).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone()], 10, 0, true, 80, true).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone()], 1001, 1, true, 80, true).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone()], 10, 1, true, 0, true).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        encode_webp_animation(&[frame.clone()], 10, 1, true, 101, false).unwrap_err(),
        CodecError::Encode(_)
    ));
    let too_many = vec![Frame::black(1, 1).unwrap(); 4097];
    assert!(matches!(
        encode_webp_animation(&too_many, 10, 1, true, 80, true).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    assert!(matches!(
        decode_webp_frames(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_webp_frames(b"not a webp").unwrap_err(),
        CodecError::Decode(_)
    ));
    let animation =
        encode_webp_animation(&[frame], 10, 1, true, 80, true).unwrap();
    assert!(matches!(
        decode_webp_animation(&animation[..animation.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn webp_probe_reports_animated_frame_metadata() {
    let frames = vec![
        solid_frame(8, 8, [10, 20, 30, 255]),
        solid_frame(8, 8, [40, 50, 60, 255]),
        solid_frame(8, 8, [70, 80, 90, 255]),
    ];
    let bytes = encode_webp_animation(&frames, 30, 1, true, 80, true).unwrap();
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Webp);
    assert_eq!((info.width, info.height), (Some(8), Some(8)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("webp"));
}

#[test]
fn jpeg_decodes_adobe_cmyk_fixture_to_expected_colours() {
    let frame = decode_jpeg(CMYK_ADOBE).unwrap();
    assert_eq!((frame.width(), frame.height()), (64, 48));
    assert!(frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    assert_eq!(frame, decode_jpeg(CMYK_ADOBE).unwrap());

    let expected = [
        [255u8, 255, 255],
        [0, 0, 0],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
        [0, 255, 255],
        [255, 0, 255],
        [128, 128, 128],
        [200, 120, 40],
        [40, 120, 200],
        [240, 230, 210],
    ];
    for (index, expected_rgb) in expected.iter().enumerate() {
        let x = ((index % 4) * 16 + 8) as u32;
        let y = ((index / 4) * 16 + 8) as u32;
        let pixel = pixel_at(&frame, x, y);
        for channel in 0..3 {
            let difference = (i32::from(pixel[channel]) - i32::from(expected_rgb[channel])).abs();
            assert!(
                difference <= 8,
                "CMYK patch {index} channel {channel} drifted by {difference}: {:?}",
                pixel
            );
        }
        assert_eq!(pixel[3], 255);
    }

    let info = probe_media(CMYK_ADOBE).unwrap();
    assert_eq!(info.container, ContainerFormat::Jpeg);
    assert_eq!((info.width, info.height), (Some(64), Some(48)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.video_codec.as_deref(), Some("jpeg"));
    assert!(info.has_video);
}

#[test]
fn jpeg_decodes_adobe_ycck_fixture_to_expected_colours() {
    let frame = decode_jpeg(YCCK_ADOBE).unwrap();
    assert_eq!((frame.width(), frame.height()), (16, 8));
    assert!(frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    assert_eq!(frame, decode_jpeg(YCCK_ADOBE).unwrap());

    let left = pixel_at(&frame, 4, 4);
    let right = pixel_at(&frame, 12, 4);
    for (pixel, expected) in [(left, [200u8, 120, 40]), (right, [40, 120, 200])] {
        for channel in 0..3 {
            let difference = (i32::from(pixel[channel]) - i32::from(expected[channel])).abs();
            assert!(
                difference <= 6,
                "YCCK channel {channel} drifted by {difference}: {:?}",
                pixel
            );
        }
        assert_eq!(pixel[3], 255);
    }
}

#[test]
fn jpeg_decodes_lossless_l16_and_l12_grayscale_fixtures() {
    let patch_levels = [
        255u8, 128, 64, 192, 255, 128, 64, 192, 192, 64, 128, 255,
    ];
    for (label, bytes) in [("L16", L16_GRAY16), ("L12", L12_GRAY12)] {
        let frame = decode_jpeg(bytes).unwrap();
        assert_eq!((frame.width(), frame.height()), (64, 48), "{label} dims");
        assert!(frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert_eq!(frame, decode_jpeg(bytes).unwrap(), "{label} determinism");
        for (index, expected) in patch_levels.iter().enumerate() {
            let x = ((index % 4) * 16 + 8) as u32;
            let y = ((index / 4) * 16 + 8) as u32;
            let pixel = pixel_at(&frame, x, y);
            assert_eq!(pixel[0], pixel[1], "{label} grayscale channel mismatch");
            assert_eq!(pixel[1], pixel[2], "{label} grayscale channel mismatch");
            let difference = (i32::from(pixel[0]) - i32::from(*expected)).abs();
            assert!(
                difference <= 1,
                "{label} patch {index} drifted by {difference}: {pixel:?}"
            );
        }
        let info = probe_media(bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Jpeg);
        assert_eq!((info.width, info.height), (Some(64), Some(48)));
        assert_eq!(info.frame_count, Some(1));
        assert_eq!(info.video_codec.as_deref(), Some("jpeg"));
    }
}

#[test]
fn jpeg_rejects_malformed_cmyk_ycck_and_l16_streams() {
    for bytes in [CMYK_ADOBE, YCCK_ADOBE, L16_GRAY16, L12_GRAY12] {
        assert!(matches!(
            decode_jpeg(&bytes[..bytes.len() / 2]).unwrap_err(),
            CodecError::Decode(_)
        ));
        assert!(matches!(
            decode_jpeg(&bytes[..bytes.len().saturating_sub(8)]).unwrap_err(),
            CodecError::Decode(_)
        ));
    }
}
