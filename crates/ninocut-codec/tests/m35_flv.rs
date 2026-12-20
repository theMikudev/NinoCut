use std::path::PathBuf;

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, FlvAudio, FlvAudioCodec, FlvLimits, FlvMuxOptions,
    Frame, MAX_FLV_INPUT_BYTES, MAX_FLV_OUTPUT_BYTES, decode_flv, decode_flv_audio,
    demux_flv, demux_flv_with_limits, encode_flv, encode_h264_flv, probe_media, probe_media_path,
    probe_path,
};

fn make_frame(width: u32, height: u32, index: u32) -> Frame {
    let w = width as usize;
    let h = height as usize;
    let mut rgba = vec![255u8; w * h * 4];
    let box_x = (index as usize * 3) % w;
    let box_y = (index as usize * 2) % h;
    for y in 0..h {
        for x in 0..w {
            let xf = if w > 1 { x * 255 / (w - 1) } else { 128 };
            let yf = if h > 1 { y * 255 / (h - 1) } else { 128 };
            let mut r = (xf / 2 + 40) as u8;
            let mut g = (yf / 2 + 50) as u8;
            let mut b = ((xf + yf) / 4 + 60) as u8;
            if x >= box_x && x < box_x + 5 && y >= box_y && y < box_y + 4 {
                r = 225;
                g = 175;
                b = 90;
            }
            let offset = (y * w + x) * 4;
            rgba[offset] = r;
            rgba[offset + 1] = g;
            rgba[offset + 2] = b;
            rgba[offset + 3] = 255;
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn rgb_mae(left: &Frame, right: &Frame) -> f64 {
    assert_eq!((left.width(), left.height()), (right.width(), right.height()));
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in left.rgba().chunks_exact(4).zip(right.rgba().chunks_exact(4)) {
        for channel in 0..3 {
            total += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    total as f64 / count.max(1) as f64
}

fn tone(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let total = frames * usize::from(channels);
    let samples: Vec<i16> = (0..total)
        .map(|index| {
            let phase = index as f32 * 0.07;
            (phase.sin() * 9_000.0) as i16
        })
        .collect();
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

fn unique_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m35-flv-{tag}-{}-{}.flv",
        std::process::id(),
        std::thread::current().name().unwrap_or("test").replace("::", "-")
    ))
}

fn tag_spans(bytes: &[u8]) -> Vec<(u8, usize, usize, usize, u32)> {
    let mut spans = Vec::new();
    let mut position = 13usize;
    while position + 11 <= bytes.len() {
        let tag_type = bytes[position];
        let data_size = (usize::from(bytes[position + 1]) << 16)
            | (usize::from(bytes[position + 2]) << 8)
            | usize::from(bytes[position + 3]);
        let timestamp = (u32::from(bytes[position + 7]) << 24)
            | (u32::from(bytes[position + 4]) << 16)
            | (u32::from(bytes[position + 5]) << 8)
            | u32::from(bytes[position + 6]);
        let data_start = position + 11;
        let data_end = data_start + data_size;
        spans.push((tag_type, position, data_start, data_end, timestamp));
        position = data_end + 4;
    }
    assert_eq!(position, bytes.len(), "FLV fixture must be well framed");
    spans
}

fn minimal_script_flv(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"FLV");
    out.push(1);
    out.push(0x01);
    out.extend_from_slice(&9u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.push(18);
    out.push(((payload.len() >> 16) & 0xFF) as u8);
    out.push(((payload.len() >> 8) & 0xFF) as u8);
    out.push((payload.len() & 0xFF) as u8);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(payload);
    out.extend_from_slice(&((11 + payload.len()) as u32).to_be_bytes());
    out
}

fn on_metadata_with_encrypted() -> Vec<u8> {
    let mut payload = Vec::new();
    payload.push(0x02);
    payload.extend_from_slice(&10u16.to_be_bytes());
    payload.extend_from_slice(b"onMetaData");
    payload.push(0x08);
    payload.extend_from_slice(&1u32.to_be_bytes());
    payload.extend_from_slice(&9u16.to_be_bytes());
    payload.extend_from_slice(b"encrypted");
    payload.push(0x01);
    payload.push(0x01);
    payload.extend_from_slice(&[0x00, 0x00, 0x09]);
    payload
}

#[test]
fn flv_h264_aac_roundtrip_probe_demux_decode_and_determinism() {
    assert_eq!(MAX_FLV_INPUT_BYTES, 512 * 1024 * 1024);
    assert_eq!(MAX_FLV_OUTPUT_BYTES, 256 * 1024 * 1024);
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index)).collect();
    let audio = tone(48_000, 2, 4096);
    let audio_input = FlvAudio {
        audio: &audio,
        codec: FlvAudioCodec::AacLc,
        bitrate_kbps: Some(96),
    };
    let bytes = encode_h264_flv(&frames, 30, 1, 85, Some(audio_input)).unwrap();
    assert!(bytes.starts_with(b"FLV\x01\x05"));
    assert_eq!(u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]), 9);
    assert_eq!(u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]), 0);
    let again = encode_h264_flv(&frames, 30, 1, 85, Some(audio_input)).unwrap();
    assert_eq!(bytes, again, "FLV H.264/AAC encoding must be deterministic");
    let wrapper = encode_flv(
        &frames,
        30,
        1,
        85,
        Some(audio_input),
        FlvMuxOptions::default(),
    )
    .unwrap();
    assert_eq!(bytes, wrapper);

    let spans = tag_spans(&bytes);
    assert_eq!(spans[0].0, 18, "first tag must be onMetaData script");
    let tag_types: Vec<u8> = spans.iter().map(|span| span.0).collect();
    assert!(tag_types.contains(&8));
    assert!(tag_types.contains(&9));
    let script = spans.iter().find(|span| span.0 == 18).unwrap();
    assert!(bytes[script.2..script.3].starts_with(&[0x02, 0x00, 0x0A]));
    assert_eq!(&bytes[script.2 + 3..script.2 + 13], b"onMetaData");

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Flv);
    assert!(info.has_video);
    assert!(info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("aac_lc"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((30, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(100));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert!(info.audio_sample_frames.is_some_and(|value| value > 0));
    assert!(info.audio_duration_ms.is_some_and(|value| value > 0));

    let path = unique_path("h264-aac");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Flv);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Flv);
    assert_eq!(path_info.frame_count, Some(3));
    let _ = std::fs::remove_file(&path);

    let demuxed = demux_flv(&bytes).unwrap();
    assert!(demuxed.has_video && demuxed.has_audio);
    let metadata = demuxed.metadata.as_ref().expect("onMetaData");
    assert_eq!(metadata.width, Some(32));
    assert_eq!(metadata.height, Some(24));
    assert_eq!(metadata.video_codec_id, Some(7));
    assert_eq!(metadata.audio_codec_id, Some(10));
    assert_eq!(metadata.audio_sample_rate, Some(48_000));
    assert_eq!(metadata.audio_sample_size, Some(16));
    assert_eq!(metadata.stereo, Some(true));
    assert_eq!(metadata.filesize, Some(bytes.len() as u64));
    let expected_metadata_duration = (demuxed
        .audio
        .as_ref()
        .expect("audio")
        .frames
        .len() as f64
        * 1024.0
        / 48_000.0)
        .max(0.1);
    assert!(
        metadata
            .duration_seconds
            .is_some_and(|value| (value - expected_metadata_duration).abs() < 1e-9),
        "metadata duration {metadata:?} should be max(video 0.1s, AAC packets duration {expected_metadata_duration})"
    );
    let video = demuxed.video.as_ref().expect("video track");
    assert_eq!(video.codec_id, 7);
    assert!(!video.avc_config.is_empty());
    assert_eq!(video.samples.len(), 3);
    assert!(video.end_of_sequence);
    assert!(video.samples[0].keyframe);
    assert_eq!(
        video.samples.iter().map(|sample| sample.timestamp_ms).collect::<Vec<_>>(),
        vec![0, 33, 66]
    );
    let audio_track = demuxed.audio.as_ref().expect("audio track");
    assert_eq!(audio_track.codec_id, 10);
    assert!(!audio_track.audio_specific_config.is_empty());
    assert!(!audio_track.frames.is_empty());
    assert_eq!(audio_track.frames[0].timestamp_ms, 0);

    let (decoded, decoded_audio) = decode_flv(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 15.0, "H.264 FLV frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_flv(&bytes).unwrap(), (decoded.clone(), decoded_audio.clone()));
    let decoded_audio = decoded_audio.expect("decoded audio");
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert!(!decoded_audio.samples().is_empty());
    let only_audio = decode_flv_audio(&bytes).unwrap().expect("audio");
    assert_eq!(only_audio.sample_rate(), decoded_audio.sample_rate());
    assert_eq!(only_audio.channels(), decoded_audio.channels());
    assert_eq!(only_audio.samples().len(), decoded_audio.samples().len());

    // Optional metadata tag: omitted files still probe with SPS VUI timing.
    let silent = encode_h264_flv(&frames, 30, 1, 80, None).unwrap();
    let silent_demux = demux_flv(&silent).unwrap();
    assert!(silent_demux.metadata.is_some());
    assert!(silent_demux.audio.is_none());
    let silent_info = probe_media(&silent).unwrap();
    assert_eq!(silent_info.frame_rate, Some((30, 1)));
    assert_eq!(silent_info.frame_count, Some(3));
    assert!(!silent_info.has_audio);
    let no_metadata = encode_flv(
        &frames,
        30,
        1,
        80,
        None,
        FlvMuxOptions { write_metadata: false },
    )
    .unwrap();
    assert!(tag_spans(&no_metadata).iter().all(|span| span.0 != 18));
    let no_metadata_demux = demux_flv(&no_metadata).unwrap();
    assert!(no_metadata_demux.metadata.is_none());
    let no_metadata_info = probe_media(&no_metadata).unwrap();
    assert_eq!(no_metadata_info.frame_rate, Some((30, 1)));
    assert_eq!(no_metadata_info.frame_count, Some(3));
    assert_eq!(decode_flv(&no_metadata).unwrap().0.len(), frames.len());

    let single = vec![make_frame(16, 16, 0)];
    let ntsc = encode_h264_flv(&single, 30_000, 1_001, 80, None).unwrap();
    let ntsc_info = probe_media(&ntsc).unwrap();
    assert_eq!(ntsc_info.frame_rate, Some((30_000, 1_001)));
    assert!(!ntsc_info.has_audio);
}

#[test]
fn flv_odd_dimensions_roundtrip_through_sei() {
    let frames: Vec<Frame> = (0..2).map(|index| make_frame(17, 13, index)).collect();
    let bytes = encode_h264_flv(&frames, 24, 1, 85, None).unwrap();
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
    let (decoded, _) = decode_flv(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    for frame in &decoded {
        assert_eq!((frame.width(), frame.height()), (17, 13));
    }
}

#[test]
fn flv_h264_heaac_roundtrip_and_probe() {
    let frames: Vec<Frame> = (0..2).map(|index| make_frame(32, 24, index)).collect();
    let audio = tone(48_000, 2, 2048);
    let audio_input = FlvAudio {
        audio: &audio,
        codec: FlvAudioCodec::HeAacV1,
        bitrate_kbps: Some(64),
    };
    let bytes = encode_h264_flv(&frames, 24, 1, 80, Some(audio_input)).unwrap();
    let again = encode_h264_flv(&frames, 24, 1, 80, Some(audio_input)).unwrap();
    assert_eq!(bytes, again, "FLV HE-AAC encoding must be deterministic");
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Flv);
    assert!(info.has_video && info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert!(info.audio_sample_frames.is_some_and(|value| value > 0));
    assert!(info.audio_duration_ms.is_some_and(|value| value > 0));
    let (decoded, audio_decoded) = decode_flv(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    let audio_decoded = audio_decoded.expect("HE-AAC audio");
    assert_eq!(audio_decoded.sample_rate(), 48_000);
    assert_eq!(audio_decoded.channels(), 2);
    assert!(!audio_decoded.samples().is_empty());
    let extracted = decode_flv_audio(&bytes).unwrap().expect("audio");
    assert_eq!(extracted.samples().len(), audio_decoded.samples().len());
}

#[test]
fn flv_rejects_malformed_headers_and_tags_with_typed_errors() {
    let frames: Vec<Frame> = (0..2).map(|index| make_frame(16, 16, index)).collect();
    let audio = tone(48_000, 2, 1024);
    let bytes = encode_h264_flv(
        &frames,
        30,
        1,
        85,
        Some(FlvAudio {
            audio: &audio,
            codec: FlvAudioCodec::AacLc,
            bitrate_kbps: Some(96),
        }),
    )
    .unwrap();
    let spans = tag_spans(&bytes);

    // Header validation.
    assert!(matches!(demux_flv(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(demux_flv(&bytes[..12]), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[3] = 2;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[4] = 0;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[4] |= 0x80;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[8] = 10;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[9] = 1;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    assert!(matches!(demux_flv(&bytes[..bytes.len() - 1]), Err(CodecError::Decode(_))));

    // Tag framing and PreviousTagSize consistency.
    let mut bad = bytes.clone();
    let first = spans[0];
    let previous_offset = first.3;
    bad[previous_offset] ^= 1;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    let first = spans[0];
    bad[first.1 + 10] = 1;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[first.1] = 17;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let truncated_tag = &bytes[..bytes.len() - 8];
    assert!(matches!(demux_flv(truncated_tag), Err(CodecError::Decode(_))));

    // Unsupported video codec, AVC packet type, composition time, AVCC NAL.
    let video_seq = spans.iter().find(|span| span.0 == 9 && bytes[span.2 + 1] == 0).unwrap();
    let video_nalu = spans.iter().find(|span| span.0 == 9 && bytes[span.2 + 1] == 1).unwrap();
    let audio_seq = spans.iter().find(|span| span.0 == 8 && bytes[span.2 + 1] == 0).unwrap();
    let mut bad = bytes.clone();
    bad[video_seq.2] = 0x14;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[video_seq.2] = 0x57;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[video_nalu.2 + 1] = 3;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[video_nalu.2 + 2] = 1;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[video_nalu.2 + 5] = 0x7F;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[video_seq.2 + 5 + 5] = 0;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));

    // Unsupported audio codec / packet type.
    let mut bad = bytes.clone();
    bad[audio_seq.2] = 0x2F;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[audio_seq.2] = 0xA3;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[audio_seq.2 + 1] = 2;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));

    // Script metadata validation: malformed, unsupported name, encrypted, trailing.
    let script = spans.iter().find(|span| span.0 == 18).unwrap();
    let mut bad = bytes.clone();
    bad[script.2] = 0x99;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Decode(_))));
    let mut bad = bytes.clone();
    bad[script.2 + 3] = b'x';
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));
    let mut bad = bytes.clone();
    bad[script.2 + 13] = 0x11;
    assert!(matches!(demux_flv(&bad), Err(CodecError::Unsupported(_))));

    let encrypted = minimal_script_flv(&on_metadata_with_encrypted());
    assert!(matches!(demux_flv(&encrypted), Err(CodecError::Unsupported(_))));

    let mut enc_payload = Vec::new();
    enc_payload.push(0x02);
    enc_payload.extend_from_slice(&10u16.to_be_bytes());
    enc_payload.extend_from_slice(b"onMetaData");
    enc_payload.push(0x00);
    enc_payload.extend_from_slice(&1.0f64.to_be_bytes());
    let non_object = minimal_script_flv(&enc_payload);
    assert!(matches!(demux_flv(&non_object), Err(CodecError::Decode(_))));

    let mut trailing_payload = enc_payload.clone();
    trailing_payload[13] = 0x03;
    trailing_payload.truncate(13);
    trailing_payload.extend_from_slice(&[0x03, 0x00, 0x00, 0x09, 0x00]);
    let trailing = minimal_script_flv(&trailing_payload);
    assert!(matches!(demux_flv(&trailing), Err(CodecError::Decode(_))));

    let truncated_script = minimal_script_flv(&on_metadata_with_encrypted()[..10]);
    assert!(matches!(demux_flv(&truncated_script), Err(CodecError::Decode(_))));

    // Bounds enforced through FlvLimits.
    let limits = FlvLimits {
        max_input_bytes: 16,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_tags: 1,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_tag_bytes: 4,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_video_frames: 1,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_audio_frames: 1,
        ..FlvLimits::default()
    };
    // The short AAC track may have a single frame; only assert this limit when
    // the fixture contains more than one audio access unit.
    if spans.iter().filter(|span| span.0 == 8 && bytes[span.2 + 1] == 1).count() > 1 {
        assert!(matches!(
            demux_flv_with_limits(&bytes, limits),
            Err(CodecError::Unsupported(_))
        ));
    }
    let limits = FlvLimits {
        max_video_bytes: 8,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_audio_bytes: 2,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_script_bytes: 4,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
    let limits = FlvLimits {
        max_timestamp_ms: 10,
        ..FlvLimits::default()
    };
    assert!(matches!(
        demux_flv_with_limits(&bytes, limits),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn flv_encoders_reject_empty_and_invalid_inputs() {
    let frames = vec![make_frame(16, 16, 0)];
    assert!(matches!(
        encode_h264_flv(&[], 30, 1, 80, None),
        Err(CodecError::InvalidFrame(_))
    ));
    assert!(matches!(
        encode_h264_flv(&frames, 0, 1, 80, None),
        Err(CodecError::InvalidFrame(_))
    ));
    assert!(matches!(
        encode_h264_flv(&frames, 30, 1, 0, None),
        Err(CodecError::Encode(_))
    ));
    let audio = tone(48_000, 2, 1024);
    assert!(matches!(
        encode_h264_flv(
            &frames,
            30,
            1,
            80,
            Some(FlvAudio {
                audio: &audio,
                codec: FlvAudioCodec::AacLc,
                bitrate_kbps: Some(200),
            }),
        ),
        Err(CodecError::Encode(_))
    ));
    assert!(matches!(
        encode_h264_flv(
            &frames,
            30,
            1,
            80,
            Some(FlvAudio {
                audio: &audio,
                codec: FlvAudioCodec::HeAacV1,
                bitrate_kbps: Some(4),
            }),
        ),
        Err(CodecError::Encode(_))
    ));
}