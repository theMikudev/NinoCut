use std::io::Cursor;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, decode_flac, decode_gif,
    decode_gif_animation, decode_mp3, decode_native_mp4, decode_webp, encode_flac, encode_gif,
    encode_h264_aac_mp4_with_bitrate,
    encode_mp3, encode_webp, probe_media, probe_path,
};

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-expanded-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        rgba.extend_from_slice(&pixel);
    }
    Frame::new(width, height, rgba).unwrap()
}

fn thresholded_frame(frame: &Frame) -> Frame {
    let mut rgba = frame.rgba().to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        if pixel[3] < 128 {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 0;
            pixel[3] = 0;
        } else {
            pixel[3] = 255;
        }
    }
    Frame::new(frame.width(), frame.height(), rgba).unwrap()
}

fn pixel_at(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let pixel = &frame.rgba()[offset..offset + 4];
    [pixel[0], pixel[1], pixel[2], pixel[3]]
}

#[test]
fn gif_round_trips_frames_transparency_and_loop_metadata() {
    let mut first_pixels = Vec::new();
    for y in 0..3u8 {
        for x in 0..4u8 {
            first_pixels.extend_from_slice(&[x * 40, y * 60, 120, 255]);
        }
    }
    let first = Frame::new(4, 3, first_pixels).unwrap();
    let second = Frame::new(
        4,
        3,
        vec![
            [200, 10, 20, 255],
            [0, 0, 0, 0],
            [10, 20, 30, 127],
            [40, 50, 60, 128],
            [70, 80, 90, 64],
            [100, 110, 120, 200],
            [255, 0, 255, 255],
            [0, 255, 0, 0],
            [1, 2, 3, 255],
            [4, 5, 6, 1],
            [7, 8, 9, 254],
            [250, 251, 252, 255],
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
    .unwrap();
    let third = solid_frame(4, 3, [90, 80, 70, 255]);
    let frames = vec![first, second, third];

    let first_bytes = encode_gif(&frames, 30, 1, true).unwrap();
    let second_bytes = encode_gif(&frames, 30, 1, true).unwrap();
    assert_eq!(first_bytes, second_bytes, "GIF encoding must be deterministic");
    assert!(first_bytes.starts_with(b"GIF89a"));
    assert!(
        first_bytes
            .windows(b"NETSCAPE2.0".len())
            .any(|window| window == b"NETSCAPE2.0"),
        "loop_forever must emit the NETSCAPE2.0 extension"
    );

    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(Cursor::new(&first_bytes)).unwrap();
    assert_eq!(decoder.width(), 4);
    assert_eq!(decoder.height(), 3);
    assert_eq!(decoder.repeat(), gif::Repeat::Infinite);
    let mut delays = Vec::new();
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        delays.push(frame.delay);
        assert_eq!(frame.dispose, gif::DisposalMethod::Background);
    }
    assert_eq!(delays, vec![3, 3, 3]);

    let expected: Vec<Frame> = frames.iter().map(thresholded_frame).collect();
    let decoded = decode_gif(&first_bytes).unwrap();
    assert_eq!(decoded, expected);

    let once = encode_gif(&frames, 10, 1, false).unwrap();
    assert!(
        !once
            .windows(b"NETSCAPE2.0".len())
            .any(|window| window == b"NETSCAPE2.0"),
        "play-once encoding must not emit a loop extension"
    );
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(Cursor::new(&once)).unwrap();
    assert_eq!(decoder.repeat(), gif::Repeat::Finite(0));
    let mut delays = Vec::new();
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        delays.push(frame.delay);
    }
    assert_eq!(delays, vec![10, 10, 10]);
    assert_eq!(decode_gif(&once).unwrap(), expected);

    let minimum_delay = encode_gif(&frames[..1], 1000, 1, false).unwrap();
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    let mut decoder = options.read_info(Cursor::new(&minimum_delay)).unwrap();
    let frame = decoder.read_next_frame().unwrap().unwrap();
    assert_eq!(frame.delay, 1);
}

#[test]
fn gif_composites_keep_background_previous_and_transparency() {
    let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255, 1, 2, 3];
    let mut bytes = Vec::new();
    let mut encoder = gif::Encoder::new(&mut bytes, 4, 2, &palette).unwrap();
    let mut frame0 = gif::Frame::from_indexed_pixels(4, 2, vec![0u8; 8], None);
    frame0.dispose = gif::DisposalMethod::Keep;
    frame0.delay = 5;
    encoder.write_frame(&frame0).unwrap();
    let mut frame1 = gif::Frame::from_indexed_pixels(2, 1, vec![1u8, 3u8], Some(3));
    frame1.left = 1;
    frame1.top = 0;
    frame1.dispose = gif::DisposalMethod::Background;
    frame1.delay = 5;
    encoder.write_frame(&frame1).unwrap();
    let mut frame2 = gif::Frame::from_indexed_pixels(1, 1, vec![2u8], None);
    frame2.left = 0;
    frame2.top = 0;
    frame2.dispose = gif::DisposalMethod::Previous;
    frame2.delay = 5;
    encoder.write_frame(&frame2).unwrap();
    let mut frame3 = gif::Frame::from_indexed_pixels(1, 1, vec![1u8], None);
    frame3.left = 0;
    frame3.top = 1;
    frame3.dispose = gif::DisposalMethod::Keep;
    frame3.delay = 5;
    encoder.write_frame(&frame3).unwrap();
    let _ = encoder.into_inner().unwrap();

    let decoded = decode_gif(&bytes).unwrap();
    assert_eq!(decoded.len(), 4);
    let animation = decode_gif_animation(&bytes).unwrap();
    assert_eq!((animation.width, animation.height), (4, 2));
    assert_eq!(animation.frames, decoded);
    assert_eq!(animation.delays_ms, vec![50, 50, 50, 50]);
    assert_eq!(animation.loop_count, 1);
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    let clear = [0, 0, 0, 0];

    // Frame 0: full red canvas.
    for y in 0..2 {
        for x in 0..4 {
            assert_eq!(pixel_at(&decoded[0], x, y), red);
        }
    }

    // Frame 1: green at (1,0), transparent at (2,0) leaves red underneath.
    assert_eq!(pixel_at(&decoded[1], 0, 0), red);
    assert_eq!(pixel_at(&decoded[1], 1, 0), green);
    assert_eq!(pixel_at(&decoded[1], 2, 0), red);
    assert_eq!(pixel_at(&decoded[1], 3, 0), red);
    assert_eq!(pixel_at(&decoded[1], 1, 1), red);

    // Frame 1's Background disposal cleared its rectangle; Frame 2 drew blue at
    // (0,0) and Previous disposal restores the canvas afterwards.
    assert_eq!(pixel_at(&decoded[2], 0, 0), blue);
    assert_eq!(pixel_at(&decoded[2], 1, 0), clear);
    assert_eq!(pixel_at(&decoded[2], 2, 0), clear);
    assert_eq!(pixel_at(&decoded[2], 3, 0), red);
    assert_eq!(pixel_at(&decoded[2], 0, 1), red);

    // Frame 3 starts from the canvas restored by Previous.
    assert_eq!(pixel_at(&decoded[3], 0, 0), red);
    assert_eq!(pixel_at(&decoded[3], 1, 0), clear);
    assert_eq!(pixel_at(&decoded[3], 2, 0), clear);
    assert_eq!(pixel_at(&decoded[3], 3, 0), red);
    assert_eq!(pixel_at(&decoded[3], 0, 1), green);
    assert_eq!(pixel_at(&decoded[3], 1, 1), red);
}

#[test]
fn gif_rejects_invalid_empty_and_oversized_inputs() {
    let frame = Frame::black(2, 2).unwrap();
    assert_eq!(
        encode_gif(&[], 30, 1, true).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_gif(&[frame.clone(), Frame::black(3, 2).unwrap()], 30, 1, true)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_gif(&[frame.clone()], 0, 1, true).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_gif(&[frame.clone()], 30, 0, true).unwrap_err().code(),
        "invalid_frame"
    );
    let too_many = vec![Frame::black(1, 1).unwrap(); 4097];
    assert_eq!(
        encode_gif(&too_many, 30, 1, true).unwrap_err().code(),
        "unsupported"
    );

    assert_eq!(decode_gif(&[]).unwrap_err().code(), "decode");
    assert_eq!(decode_gif(b"not a gif").unwrap_err().code(), "decode");
    assert_eq!(decode_gif(b"GIF89a").unwrap_err().code(), "decode");

    let mut oversized = Vec::new();
    oversized.extend_from_slice(b"GIF89a");
    oversized.extend_from_slice(&u16::MAX.to_le_bytes());
    oversized.extend_from_slice(&u16::MAX.to_le_bytes());
    oversized.extend_from_slice(&[0, 0, 0]);
    oversized.push(0x3b);
    let error = decode_gif(&oversized).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
    let error = probe_media(&oversized).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
}

#[test]
fn webp_lossless_round_trip_is_exact_and_deterministic() {
    let mut opaque_pixels = Vec::new();
    for y in 0..16u32 {
        for x in 0..16u32 {
            opaque_pixels.extend_from_slice(&[
                (x * 13) as u8,
                (y * 17) as u8,
                ((x + y) * 7) as u8,
                255,
            ]);
        }
    }
    let mut alpha_pixels = Vec::new();
    let alphas = [0u8, 1, 7, 64, 127, 128, 200, 254, 255];
    for y in 0..8u32 {
        for x in 0..8u32 {
            let index = ((y * 8 + x) as usize) % alphas.len();
            alpha_pixels.extend_from_slice(&[
                (x * 29 + 3) as u8,
                (y * 31 + 5) as u8,
                (x * 11 + y * 19) as u8,
                alphas[index],
            ]);
        }
    }
    for frame in [
        Frame::new(16, 16, opaque_pixels).unwrap(),
        Frame::new(8, 8, alpha_pixels).unwrap(),
    ] {
        let first = encode_webp(&frame).unwrap();
        let second = encode_webp(&frame).unwrap();
        assert_eq!(first, second, "WebP encoding must be deterministic");
        assert!(first.starts_with(b"RIFF"));
        assert_eq!(&first[8..12], b"WEBP");
        let decoded = decode_webp(&first).unwrap();
        assert_eq!(decoded, frame);
    }
}

#[test]
fn webp_rejects_malformed_and_oversized_inputs() {
    assert_eq!(decode_webp(&[]).unwrap_err().code(), "decode");
    assert_eq!(decode_webp(b"not a webp").unwrap_err().code(), "decode");
    let frame = Frame::black(4, 4).unwrap();
    let valid = encode_webp(&frame).unwrap();
    assert_eq!(decode_webp(&valid[..10]).unwrap_err().code(), "decode");

    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"VP8L");
    chunk.extend_from_slice(&5u32.to_le_bytes());
    chunk.push(0x2f);
    let header: u32 = 0x3fff | (0x3fff << 14);
    chunk.extend_from_slice(&header.to_le_bytes());
    chunk.push(0);
    bytes.extend_from_slice(&((4 + chunk.len()) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(&chunk);
    let error = decode_webp(&bytes).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
    let error = probe_media(&bytes).unwrap_err();
    assert!(matches!(error, CodecError::Unsupported(_)));
}

fn sine_audio(
    sample_rate: u32,
    channels: u16,
    frames: usize,
    left_hz: f32,
    right_hz: f32,
    amplitude: f32,
) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let time = index as f32 / sample_rate as f32;
        let left = (std::f32::consts::TAU * left_hz * time).sin() * amplitude;
        let left_sample = (left * 32_767.0).round() as i16;
        if channels == 1 {
            samples.push(left_sample);
        } else {
            let right = (std::f32::consts::TAU * right_hz * time).sin() * amplitude;
            samples.push(left_sample);
            samples.push((right * 32_767.0).round() as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

fn channel_rms(audio: &AudioBuffer, channel: usize) -> f32 {
    let channels = usize::from(audio.channels());
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for frame in audio.samples().chunks_exact(channels) {
        let sample = f64::from(frame[channel]) / 32_768.0;
        sum += sample * sample;
        count += 1;
    }
    if count == 0 {
        return 0.0;
    }
    (sum / count as f64).sqrt() as f32
}

#[test]
fn mp3_round_trips_sine_mono_and_stereo() {
    let mono = sine_audio(44_100, 1, 13_230, 440.0, 0.0, 0.5);
    let mono_bytes = encode_mp3(&mono, 128).unwrap();
    let mono_again = encode_mp3(&mono, 128).unwrap();
    assert_eq!(mono_bytes, mono_again, "MP3 encoding must be deterministic");
    assert!(!mono_bytes.is_empty());
    let decoded = decode_mp3(&mono_bytes).unwrap();
    assert_eq!(decoded.sample_rate(), 44_100);
    assert_eq!(decoded.channels(), 1);
    let expected = 13_230usize;
    assert!(
        decoded.samples().len() >= expected
            && decoded.samples().len() <= expected + 4 * 1_152,
        "decoded mono MP3 length {} is outside duration tolerance",
        decoded.samples().len()
    );
    let rms = channel_rms(&decoded, 0);
    assert!(rms > 0.20 && rms < 0.45, "decoded mono RMS {rms}");
    assert!(decoded.samples().iter().any(|sample| sample.abs() > 8_000));

    let stereo = sine_audio(48_000, 2, 12_000, 440.0, 880.0, 0.4);
    let stereo_bytes = encode_mp3(&stereo, 192).unwrap();
    assert_eq!(
        stereo_bytes,
        encode_mp3(&stereo, 192).unwrap(),
        "stereo MP3 encoding must be deterministic"
    );
    let decoded = decode_mp3(&stereo_bytes).unwrap();
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 2);
    let expected = 12_000usize;
    let decoded_frames = decoded.samples().len() / 2;
    assert!(
        decoded_frames >= expected && decoded_frames <= expected + 4 * 1_152,
        "decoded stereo MP3 frames {decoded_frames} are outside duration tolerance"
    );
    let left_rms = channel_rms(&decoded, 0);
    let right_rms = channel_rms(&decoded, 1);
    assert!(left_rms > 0.15, "decoded left RMS {left_rms}");
    assert!(right_rms > 0.15, "decoded right RMS {right_rms}");
    assert!(
        decoded
            .samples()
            .chunks_exact(2)
            .any(|frame| frame[0] != frame[1]),
        "stereo channels must remain distinct"
    );

    let low_rate = sine_audio(22_050, 1, 4_410, 330.0, 0.0, 0.4);
    let low_bytes = encode_mp3(&low_rate, 64).unwrap();
    let decoded = decode_mp3(&low_bytes).unwrap();
    assert_eq!(decoded.sample_rate(), 22_050);
    assert_eq!(decoded.channels(), 1);
    let expected = 4_410usize;
    assert!(
        decoded.samples().len() >= expected
            && decoded.samples().len() <= expected + 4 * 576,
        "decoded MPEG-2 MP3 length {} is outside duration tolerance",
        decoded.samples().len()
    );
    assert!(channel_rms(&decoded, 0) > 0.15);

    let mut tagged = Vec::new();
    tagged.extend_from_slice(b"ID3");
    tagged.extend_from_slice(&[4, 0, 0]);
    let payload = [0u8; 16];
    tagged.extend_from_slice(&[0, 0, 0, payload.len() as u8]);
    tagged.extend_from_slice(&payload);
    tagged.extend_from_slice(&mono_bytes);
    let decoded_tagged = decode_mp3(&tagged).unwrap();
    let decoded_plain = decode_mp3(&mono_bytes).unwrap();
    assert_eq!(decoded_tagged, decoded_plain);

    let info = probe_media(&mono_bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Mp3);
    assert!(info.has_audio);
    assert!(!info.has_video);
    assert_eq!(info.audio_sample_rate, Some(44_100));
    assert_eq!(info.audio_channels, Some(1));
    assert!(info.audio_sample_frames.unwrap() > 0);
    assert!(info.audio_duration_ms.unwrap() > 0);
    assert_eq!(info.duration_ms, info.audio_duration_ms);
    let info_tagged = probe_media(&tagged).unwrap();
    assert_eq!(info_tagged.container, ContainerFormat::Mp3);
    assert_eq!(info_tagged.audio_sample_rate, Some(44_100));
    assert_eq!(info_tagged.audio_channels, Some(1));
    assert_eq!(info_tagged.audio_sample_frames, info.audio_sample_frames);
}

#[test]
fn mp3_rejects_invalid_inputs() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    assert_eq!(encode_mp3(&empty, 128).unwrap_err().code(), "invalid_frame");
    let pcm = AudioBuffer::new(44_100, 1, vec![0; 441]).unwrap();
    for bitrate in [0, 31, 321] {
        assert_eq!(
            encode_mp3(&pcm, bitrate).unwrap_err().code(),
            "unsupported"
        );
    }
    let bad_rate = AudioBuffer::new(44_101, 1, vec![0; 441]).unwrap();
    assert_eq!(
        encode_mp3(&bad_rate, 128).unwrap_err().code(),
        "unsupported"
    );
    let three_channels = AudioBuffer::new(44_100, 3, vec![0; 441]).unwrap();
    assert_eq!(
        encode_mp3(&three_channels, 128).unwrap_err().code(),
        "unsupported"
    );

    assert_eq!(decode_mp3(&[]).unwrap_err().code(), "decode");
    assert_eq!(
        decode_mp3(b"this is not an mp3 stream").unwrap_err().code(),
        "decode"
    );
    assert_eq!(
        decode_mp3(&[0xff, 0xfb, 0x90, 0x00]).unwrap_err().code(),
        "decode"
    );
}

#[test]
fn flac_round_trips_pcm16_exactly_and_is_deterministic() {
    let mono_samples: Vec<i16> = (0..257i32)
        .map(|index| match index {
            0 => -32_768,
            1 => 32_767,
            2 => 0,
            _ => ((index * 37) % 65_536 - 32_768) as i16,
        })
        .collect();
    let mono = AudioBuffer::new(44_100, 1, mono_samples).unwrap();
    let mono_bytes = encode_flac(&mono).unwrap();
    let mono_again = encode_flac(&mono).unwrap();
    assert_eq!(mono_bytes, mono_again, "FLAC encoding must be deterministic");
    assert!(mono_bytes.starts_with(b"fLaC"));
    assert_eq!(decode_flac(&mono_bytes).unwrap(), mono);

    let mut stereo_samples = Vec::new();
    for index in 0..300i32 {
        stereo_samples.push(((index * 101) % 65_536 - 32_768) as i16);
        stereo_samples.push(((index * 211 + 17) % 65_536 - 32_768) as i16);
    }
    let stereo = AudioBuffer::new(8_000, 2, stereo_samples).unwrap();
    let stereo_bytes = encode_flac(&stereo).unwrap();
    assert_eq!(
        stereo_bytes,
        encode_flac(&stereo).unwrap(),
        "stereo FLAC encoding must be deterministic"
    );
    assert_eq!(decode_flac(&stereo_bytes).unwrap(), stereo);

    let high_rate = AudioBuffer::new(96_000, 1, vec![-1, 0, 1, 32_767, -32_768]).unwrap();
    let high_bytes = encode_flac(&high_rate).unwrap();
    assert_eq!(decode_flac(&high_bytes).unwrap(), high_rate);

    let info = probe_media(&mono_bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Flac);
    assert!(info.has_audio);
    assert!(!info.has_video);
    assert_eq!(info.audio_sample_rate, Some(44_100));
    assert_eq!(info.audio_channels, Some(1));
    assert_eq!(info.audio_sample_frames, Some(257));
    assert_eq!(info.audio_duration_ms, Some(5));
    assert_eq!(info.duration_ms, Some(5));
    assert_eq!(info.frame_count, None);
    assert_eq!(info.width, None);
}

#[test]
fn flac_rejects_invalid_empty_and_truncated_inputs() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    assert_eq!(encode_flac(&empty).unwrap_err().code(), "invalid_frame");
    let low_rate = AudioBuffer::new(7_999, 1, vec![0, 0]).unwrap();
    assert_eq!(encode_flac(&low_rate).unwrap_err().code(), "unsupported");
    let high_rate = AudioBuffer::new(96_001, 1, vec![0, 0]).unwrap();
    assert_eq!(encode_flac(&high_rate).unwrap_err().code(), "unsupported");
    let three_channels = AudioBuffer::new(44_100, 3, vec![0, 0, 0]).unwrap();
    assert_eq!(
        encode_flac(&three_channels).unwrap_err().code(),
        "unsupported"
    );

    assert_eq!(decode_flac(&[]).unwrap_err().code(), "decode");
    assert_eq!(
        decode_flac(b"fLaC but not really a stream").unwrap_err().code(),
        "decode"
    );
    let valid = encode_flac(&AudioBuffer::new(44_100, 1, (0..512).map(|i| i as i16).collect()).unwrap()).unwrap();
    let truncated = &valid[..valid.len() / 2];
    assert_eq!(decode_flac(truncated).unwrap_err().code(), "decode");
}

#[test]
fn probe_identifies_gif_webp_mp3_flac_and_media_metadata() {
    let gif_frames = vec![
        solid_frame(4, 2, [10, 20, 30, 255]),
        solid_frame(4, 2, [40, 50, 60, 255]),
    ];
    let gif_bytes = encode_gif(&gif_frames, 10, 1, true).unwrap();
    let info = probe_media(&gif_bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Gif);
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!((info.width, info.height), (Some(4), Some(2)));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.duration_ms, Some(200));
    assert_eq!(info.frame_rate, Some((10, 1)));

    let webp_frame = solid_frame(5, 3, [1, 2, 3, 255]);
    let webp_bytes = encode_webp(&webp_frame).unwrap();
    let info = probe_media(&webp_bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Webp);
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!((info.width, info.height), (Some(5), Some(3)));
    assert_eq!(info.frame_count, Some(1));

    let audio = sine_audio(44_100, 1, 4_410, 440.0, 0.0, 0.4);
    let mp3_bytes = encode_mp3(&audio, 128).unwrap();
    let flac_bytes = encode_flac(&audio).unwrap();

    let directory = temp_dir("probe");
    let cases = [
        ("media.gif", ContainerFormat::Gif, gif_bytes),
        ("media.webp", ContainerFormat::Webp, webp_bytes),
        ("media.mp3", ContainerFormat::Mp3, mp3_bytes),
        ("media.flac", ContainerFormat::Flac, flac_bytes),
    ];
    for (name, expected, bytes) in cases {
        let path = directory.join(name);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(probe_path(&path).unwrap(), expected);
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn aac_explicit_bitrate_api_validates_and_round_trips() {
    let frames = vec![solid_frame(16, 16, [32, 64, 128, 255])];
    let audio = sine_audio(48_000, 2, 9_600, 440.0, 880.0, 0.5);
    for bitrate in [16_000u32, 96_000, 192_000] {
        let bytes = encode_h264_aac_mp4_with_bitrate(&frames, 30, 1, 85, &audio, bitrate)
            .expect("explicit bitrate encode");
        let again = encode_h264_aac_mp4_with_bitrate(&frames, 30, 1, 85, &audio, bitrate)
            .expect("explicit bitrate encode repeat");
        assert_eq!(bytes, again, "AAC explicit bitrate encoding must be deterministic");
        let (decoded_frames, decoded_audio) = decode_native_mp4(&bytes).expect("decode mp4");
        assert_eq!(decoded_frames.len(), 1);
        assert_eq!(decoded_frames[0].width(), 16);
        let decoded_audio = decoded_audio.expect("decoded AAC audio");
        assert_eq!(decoded_audio.sample_rate(), 48_000);
        assert_eq!(decoded_audio.channels(), 2);
        assert!(decoded_audio.samples().len() >= 9_600 * 2);
    }
    for bitrate in [0u32, 15_999, 192_001] {
        let error = encode_h264_aac_mp4_with_bitrate(&frames, 30, 1, 85, &audio, bitrate)
            .expect_err("invalid bitrate must fail");
        assert_eq!(error.code(), "encode");
        assert!(matches!(error, CodecError::Encode(_)));
    }
}
