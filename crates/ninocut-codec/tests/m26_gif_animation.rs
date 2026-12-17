//! Animated GIF timing and loop metadata tests.

use std::io::Cursor;

use ninocut_codec::{
    CodecError, Frame, decode_gif, decode_gif_animation, encode_gif,
};

fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Frame {
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        bytes.extend_from_slice(&rgba);
    }
    Frame::new(width, height, bytes).unwrap()
}

#[test]
fn gif_animation_reports_delays_loop_metadata_and_still_frames() {
    let frames = vec![
        solid(2, 2, [255, 255, 255, 255]),
        solid(2, 2, [0, 0, 0, 255]),
        solid(2, 2, [128, 128, 128, 255]),
    ];
    let looping = encode_gif(&frames, 10, 1, true).unwrap();
    let animation = decode_gif_animation(&looping).unwrap();
    assert_eq!((animation.width, animation.height), (2, 2));
    assert_eq!(animation.loop_count, 0);
    assert_eq!(animation.delays_ms, vec![100, 100, 100]);
    assert_eq!(animation.frames.len(), 3);
    assert_eq!(animation.delays_ms.len(), animation.frames.len());
    assert_eq!(animation.frames, decode_gif(&looping).unwrap());

    let once = encode_gif(&frames, 10, 1, false).unwrap();
    let animation = decode_gif_animation(&once).unwrap();
    assert_eq!(animation.loop_count, 1);
    assert_eq!(animation.delays_ms, vec![100, 100, 100]);
    assert_eq!(animation.frames, decode_gif(&once).unwrap());

    let still = encode_gif(&frames[..1], 4, 1, false).unwrap();
    let animation = decode_gif_animation(&still).unwrap();
    assert_eq!(animation.frames.len(), 1);
    assert_eq!(animation.delays_ms, vec![250]);
    assert_eq!(animation.loop_count, 1);
    assert_eq!(decode_gif(&still).unwrap(), animation.frames);
}

#[test]
fn gif_animation_clamps_zero_delays_and_decodes_finite_loops() {
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255];
    let mut bytes = Vec::new();
    let mut encoder = gif::Encoder::new(&mut bytes, 2, 1, &palette).unwrap();
    encoder.set_repeat(gif::Repeat::Finite(2)).unwrap();
    let mut frame0 = gif::Frame::from_indexed_pixels(2, 1, vec![0u8, 0u8], None);
    frame0.delay = 0;
    encoder.write_frame(&frame0).unwrap();
    let mut frame1 = gif::Frame::from_indexed_pixels(2, 1, vec![1u8, 1u8], None);
    frame1.delay = 5;
    encoder.write_frame(&frame1).unwrap();
    let mut frame2 = gif::Frame::from_indexed_pixels(2, 1, vec![2u8, 2u8], None);
    frame2.delay = 1;
    encoder.write_frame(&frame2).unwrap();
    let _ = encoder.into_inner().unwrap();

    let animation = decode_gif_animation(&bytes).unwrap();
    assert_eq!(animation.delays_ms, vec![10, 50, 10]);
    assert_eq!(animation.loop_count, 3);
    assert_eq!(animation.frames.len(), 3);
    assert_eq!(animation.frames, decode_gif(&bytes).unwrap());
}

#[test]
fn gif_animation_uses_the_same_input_bounds_and_errors_as_decode_gif() {
    assert_eq!(
        decode_gif_animation(&[]).unwrap_err().code(),
        "decode"
    );
    assert!(matches!(
        decode_gif_animation(b"not a gif").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_gif_animation(b"GIF89a").unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut oversized = Vec::new();
    oversized.extend_from_slice(b"GIF89a");
    oversized.extend_from_slice(&u16::MAX.to_le_bytes());
    oversized.extend_from_slice(&u16::MAX.to_le_bytes());
    oversized.extend_from_slice(&[0, 0, 0]);
    oversized.push(0x3b);
    let error = decode_gif_animation(&oversized).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));

    // A valid truncated frame stream must fail with a decode error after
    // parsing the header rather than returning partial frames.
    let frame = solid(2, 2, [1, 2, 3, 255]);
    let valid = encode_gif(&[frame], 10, 1, false).unwrap();
    let truncated = &valid[..valid.len() / 2];
    assert!(decode_gif_animation(truncated).is_err());

    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let decoder = options.read_info(Cursor::new(&valid)).unwrap();
    assert!(decoder.width() >= 2);
}
