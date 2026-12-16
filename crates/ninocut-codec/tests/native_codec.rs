use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    decode_native_webm, decode_png, decode_wav_pcm16, encode_png, encode_vp9_opus_webm,
    encode_vp9_webm, encode_wav_pcm16, probe_path, read_png_sequence, write_png_sequence,
    AudioBuffer, CodecError, ContainerFormat, Frame,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn frame_validation_and_alpha() {
    let error = Frame::new(2, 2, vec![0; 15]).unwrap_err();
    assert_eq!(error.code(), "invalid_frame");
    let frame = Frame::black(2, 2).unwrap();
    assert_eq!(frame.width(), 2);
    assert_eq!(frame.height(), 2);
    assert_eq!(frame.rgba().len(), 16);
    assert!(frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
}

#[test]
fn png_round_trip_preserves_rgba_and_is_deterministic() {
    let mut pixels = Vec::new();
    for index in 0..4u8 {
        pixels.extend_from_slice(&[index * 40, 255 - index * 30, index * 10, 200]);
    }
    let frame = Frame::new(2, 2, pixels).unwrap();
    let first = encode_png(&frame).unwrap();
    let second = encode_png(&frame).unwrap();
    assert_eq!(first, second, "PNG encoding must be deterministic");
    let decoded = decode_png(&first).unwrap();
    assert_eq!(decoded, frame);
}

#[test]
fn png_rgb_input_becomes_opaque_rgba() {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[10, 20, 30, 40, 50, 60])
            .unwrap();
        writer.finish().unwrap();
    }
    let frame = decode_png(&bytes).unwrap();
    assert_eq!(frame.rgba(), &[10, 20, 30, 255, 40, 50, 60, 255]);
}

#[test]
fn png_sequence_round_trips_in_order() {
    let directory = temp_dir("sequence");
    let frames = vec![Frame::black(3, 2).unwrap(), Frame::black(3, 2).unwrap()];
    let paths = write_png_sequence(&frames, &directory).unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].ends_with("frame-000000.png"));
    assert!(paths[1].ends_with("frame-000001.png"));
    let decoded = read_png_sequence(&directory).unwrap();
    assert_eq!(decoded, frames);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn png_sequence_rejects_empty_input() {
    let directory = temp_dir("empty-sequence");
    let error = write_png_sequence(&[], &directory).unwrap_err();
    assert_eq!(error.code(), "invalid_frame");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn wav_pcm16_round_trip_and_header() {
    let audio = AudioBuffer::new(48_000, 2, vec![-32768, 32767, 0, 1, -1, 2]).unwrap();
    let first = encode_wav_pcm16(&audio).unwrap();
    let second = encode_wav_pcm16(&audio).unwrap();
    assert_eq!(first, second, "WAV encoding must be deterministic");
    assert_eq!(&first[0..4], b"RIFF");
    assert_eq!(&first[8..12], b"WAVE");
    assert_eq!(&first[12..16], b"fmt ");
    assert_eq!(&first[36..40], b"data");
    let decoded = decode_wav_pcm16(&first).unwrap();
    assert_eq!(decoded, audio);
}

#[test]
fn wav_rejects_non_pcm16() {
    let audio = AudioBuffer::new(44_100, 1, vec![0, 1]).unwrap();
    let mut bytes = encode_wav_pcm16(&audio).unwrap();
    let bits_offset = 34;
    bytes[bits_offset..bits_offset + 2].copy_from_slice(&8u16.to_le_bytes());
    let error = decode_wav_pcm16(&bytes).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(matches!(error, CodecError::Unsupported(_)));
}

#[test]
fn probe_identifies_png_wav_and_sequence() {
    let directory = temp_dir("probe");
    let png_path = directory.join("one.png");
    let frame = Frame::black(1, 1).unwrap();
    std::fs::write(&png_path, encode_png(&frame).unwrap()).unwrap();
    assert_eq!(probe_path(&png_path).unwrap(), ContainerFormat::Png);
    assert_eq!(probe_path(&directory).unwrap(), ContainerFormat::PngSequence);

    let wav_path = directory.join("one.wav");
    let audio = AudioBuffer::new(8_000, 1, vec![0]).unwrap();
    std::fs::write(&wav_path, encode_wav_pcm16(&audio).unwrap()).unwrap();
    assert_eq!(probe_path(&wav_path).unwrap(), ContainerFormat::Wav);

    let avi_bytes = ninocut_codec::encode_mjpeg_avi(&[Frame::black(2, 2).unwrap()], 30, 1, 80)
        .unwrap();
    let avi_path = directory.join("one.avi");
    std::fs::write(&avi_path, avi_bytes).unwrap();
    assert_eq!(probe_path(&avi_path).unwrap(), ContainerFormat::Avi);

    let unknown = directory.join("unknown.bin");
    std::fs::write(&unknown, b"not a codec").unwrap();
    assert_eq!(probe_path(&unknown).unwrap(), ContainerFormat::Unknown);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn webm_vp9_opus_round_trips_and_probes() {
    let mut pixels = vec![0u8; 32 * 32 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            let index = (y * 32 + x) * 4;
            pixels[index] = if x < 16 { 48 } else { 208 };
            pixels[index + 1] = if y < 16 { 64 } else { 192 };
            pixels[index + 2] = if (x < 16) == (y < 16) { 200 } else { 72 };
            pixels[index + 3] = 255;
        }
    }
    let frame = Frame::new(32, 32, pixels).unwrap();
    let frames = vec![frame.clone(), frame];

    let video_only = encode_vp9_webm(&frames, 30, 1, 90).unwrap();
    let video_only_again = encode_vp9_webm(&frames, 30, 1, 90).unwrap();
    assert_eq!(
        video_only, video_only_again,
        "WebM encoding must be deterministic"
    );
    let (decoded_frames, decoded_audio) = decode_native_webm(&video_only).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    assert!(decoded_audio.is_none());
    assert_eq!(decoded_frames[0].width(), 32);
    assert_eq!(decoded_frames[0].height(), 32);
    let original = frames[0].rgba();
    let output = decoded_frames[0].rgba();
    for (left, right) in original.chunks_exact(4).zip(output.chunks_exact(4)) {
        for channel in 0..3 {
            assert!(
                (i32::from(left[channel]) - i32::from(right[channel])).abs() <= 32,
                "channel mismatch: {left:?} vs {right:?}"
            );
        }
    }

    let mut samples = Vec::new();
    for index in 0..4800usize {
        let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
        let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
        samples.push((left * 10_000.0).round() as i16);
        samples.push((right * 10_000.0).round() as i16);
    }
    let audio = AudioBuffer::new(48_000, 2, samples).unwrap();
    let with_audio = encode_vp9_opus_webm(&frames, 30, 1, 85, &audio, 75).unwrap();
    let with_audio_again = encode_vp9_opus_webm(&frames, 30, 1, 85, &audio, 75).unwrap();
    assert_eq!(
        with_audio, with_audio_again,
        "WebM encoding must be deterministic"
    );
    let (decoded_frames, decoded_audio) = decode_native_webm(&with_audio).unwrap();
    assert_eq!(decoded_frames.len(), 2);
    let decoded_audio = decoded_audio.unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert_eq!(decoded_audio.samples().len(), audio.samples().len());
    assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));

    let directory = temp_dir("webm");
    let webm_path = directory.join("one.webm");
    std::fs::write(&webm_path, &with_audio).unwrap();
    assert_eq!(probe_path(&webm_path).unwrap(), ContainerFormat::Webm);
    std::fs::remove_dir_all(directory).unwrap();
}

