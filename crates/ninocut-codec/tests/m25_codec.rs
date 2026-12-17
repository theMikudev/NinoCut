use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, decode_jpeg, decode_ogg, decode_ogg_opus,
    decode_ogg_vorbis, encode_jpeg, encode_ogg_opus, probe_media, probe_path,
};

const TINY_VORBIS: &[u8] = include_bytes!("fixtures/tiny.ogg");
const VORBIS_FRAMES: usize = 11_025;

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-m25-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn gradient_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (x * 255 / width.max(1)) as u8;
            let g = (y * 255 / height.max(1)) as u8;
            let b = ((x + y) * 127 / (width + height).max(1)) as u8;
            rgba.extend_from_slice(&[r, g, b, 200]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn tone_audio(channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames {
        let left = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
        let right = (index as f32 * 660.0 / 48_000.0 * std::f32::consts::TAU).sin();
        samples.push((left * 12_000.0).round() as i16);
        if channels == 2 {
            samples.push((right * 12_000.0).round() as i16);
        }
    }
    AudioBuffer::new(48_000, channels, samples).unwrap()
}

fn ogg_crc(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn single_page_ogg(serial: u32, packet: &[u8]) -> Vec<u8> {
    assert!(packet.len() < 255);
    let lacing = [packet.len() as u8];
    let mut page = Vec::new();
    page.extend_from_slice(b"OggS");
    page.push(0);
    page.push(0x06); // BOS | EOS
    page.extend_from_slice(&0i64.to_le_bytes());
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.extend_from_slice(&[0, 0, 0, 0]);
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    page.extend_from_slice(packet);
    let mut crc = 0;
    crc = ogg_crc(crc, &page[..22]);
    crc = ogg_crc(crc, &[0, 0, 0, 0]);
    crc = ogg_crc(crc, &page[26..]);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

#[test]
fn jpeg_still_round_trips_gradient_and_probes() {
    let frame = gradient_frame(64, 48);
    let first = encode_jpeg(&frame, 85).unwrap();
    let second = encode_jpeg(&frame, 85).unwrap();
    assert_eq!(first, second, "JPEG encoding must be deterministic");
    assert!(first.starts_with(&[0xff, 0xd8, 0xff]));

    let decoded = decode_jpeg(&first).unwrap();
    assert_eq!(decoded.width(), 64);
    assert_eq!(decoded.height(), 48);
    assert_eq!(decoded.rgba().len(), frame.rgba().len());
    assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    let mut total_error = 0u64;
    for (source, target) in frame.rgba().chunks_exact(4).zip(decoded.rgba().chunks_exact(4)) {
        for channel in 0..3 {
            let difference = i32::from(source[channel]) - i32::from(target[channel]);
            total_error += difference.unsigned_abs() as u64;
        }
    }
    let mean_error = total_error as f64 / (64.0 * 48.0 * 3.0);
    assert!(mean_error < 18.0, "JPEG mean error too high: {mean_error}");
    assert_eq!(decoded.rgba(), decode_jpeg(&first).unwrap().rgba());

    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::Jpeg);
    assert_eq!((info.width, info.height), (Some(64), Some(48)));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("jpeg"));

    assert!(matches!(
        encode_jpeg(&frame, 0).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        encode_jpeg(&frame, 101).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        encode_jpeg(&Frame::black(16_385, 1).unwrap(), 80).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        decode_jpeg(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_jpeg(&first[..first.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));

    let directory = temp_dir("jpeg");
    let jpeg_path = directory.join("still.jpg");
    std::fs::write(&jpeg_path, &first).unwrap();
    assert_eq!(probe_path(&jpeg_path).unwrap(), ContainerFormat::Jpeg);
    let path_info = ninocut_codec::probe_media_path(&jpeg_path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Jpeg);
    assert_eq!((path_info.width, path_info.height), (Some(64), Some(48)));
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn ogg_opus_public_round_trip_and_probe() {
    for channels in [1u16, 2u16] {
        let audio = tone_audio(channels, 4_800);
        let first = encode_ogg_opus(&audio, 80).unwrap();
        let second = encode_ogg_opus(&audio, 80).unwrap();
        assert_eq!(first, second, "Ogg Opus encoding must be deterministic");
        assert!(first.starts_with(b"OggS"));

        let decoded = decode_ogg_opus(&first).unwrap();
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(decoded.samples().len(), audio.samples().len());
        assert!(decoded.samples().iter().any(|sample| *sample != 0));
        let mean_error: f64 = audio
            .samples()
            .iter()
            .zip(decoded.samples())
            .map(|(left, right)| f64::from((i32::from(*left) - i32::from(*right)).abs()))
            .sum::<f64>()
            / audio.samples().len() as f64;
        assert!(mean_error < 4_000.0, "Opus mean error too high: {mean_error}");
        assert_eq!(decode_ogg(&first).unwrap(), decoded);

        let info = probe_media(&first).unwrap();
        assert_eq!(info.container, ContainerFormat::Ogg);
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!(info.audio_sample_rate, Some(48_000));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(4_800));
        assert_eq!(info.audio_duration_ms, Some(100));
        assert!(info.has_audio);
        assert!(!info.has_video);
    }

    let short = tone_audio(2, 649);
    let bytes = encode_ogg_opus(&short, 60).unwrap();
    let decoded = decode_ogg_opus(&bytes).unwrap();
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.samples().len(), short.samples().len());

    let audio = tone_audio(1, 960);
    let wrong_rate = AudioBuffer::new(44_100, 1, audio.samples().to_vec()).unwrap();
    assert!(matches!(
        encode_ogg_opus(&wrong_rate, 50).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        encode_ogg_opus(&audio, 101).unwrap_err(),
        CodecError::Encode(_)
    ));
    assert!(matches!(
        decode_ogg_opus(&bytes[..bytes.len() - 1]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_ogg_opus(TINY_VORBIS).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn ogg_vorbis_fixture_decodes_gapless_deterministically() {
    let decoded = decode_ogg_vorbis(TINY_VORBIS).unwrap();
    assert_eq!(decoded.sample_rate(), 44_100);
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.samples().len(), VORBIS_FRAMES * 2);
    let energy: i64 = decoded
        .samples()
        .iter()
        .take(4_000)
        .map(|sample| i64::from(*sample) * i64::from(*sample))
        .sum();
    assert!(energy > 0, "decoded Vorbis fixture must not be silent");
    let second = decode_ogg_vorbis(TINY_VORBIS).unwrap();
    assert_eq!(decoded, second, "Vorbis decoding must be deterministic");
    let via_auto = decode_ogg(TINY_VORBIS).unwrap();
    assert_eq!(via_auto, decoded);

    let info = probe_media(TINY_VORBIS).unwrap();
    assert_eq!(info.container, ContainerFormat::Ogg);
    assert_eq!(info.audio_codec.as_deref(), Some("vorbis"));
    assert_eq!(info.audio_sample_rate, Some(44_100));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(VORBIS_FRAMES as u64));
    assert_eq!(info.audio_duration_ms, Some(250));
    assert_eq!(info.duration_ms, Some(250));
    assert!(info.has_audio);
    assert!(!info.has_video);

    let mut corrupt = TINY_VORBIS.to_vec();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0x01;
    assert!(matches!(
        decode_ogg_vorbis(&corrupt).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_ogg(&corrupt).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_ogg_vorbis(&TINY_VORBIS[..TINY_VORBIS.len() / 2]).unwrap_err(),
        CodecError::Decode(_)
    ));
    let opus_bytes = encode_ogg_opus(&tone_audio(1, 960), 50).unwrap();
    assert!(matches!(
        decode_ogg_vorbis(&opus_bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let directory = temp_dir("vorbis");
    let ogg_path = directory.join("tiny.ogg");
    std::fs::write(&ogg_path, TINY_VORBIS).unwrap();
    assert_eq!(probe_path(&ogg_path).unwrap(), ContainerFormat::Ogg);
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn ogg_unknown_codec_and_missing_header_are_typed() {
    let unknown = single_page_ogg(0x1234_5678, b"UnknownCodecHeader");
    assert!(matches!(
        decode_ogg(&unknown).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        decode_ogg_opus(&unknown).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        probe_media(&unknown).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let empty_packet = single_page_ogg(0x2222, b"");
    assert!(matches!(
        decode_ogg(&empty_packet).unwrap_err(),
        CodecError::Decode(_)
    ));
}
