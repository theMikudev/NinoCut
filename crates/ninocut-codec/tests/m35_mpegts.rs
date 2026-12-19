use std::path::PathBuf;

use ninocut_codec::{
    AudioBuffer, ContainerFormat, Frame, MpegTsAudio, MpegTsAudioCodec, MpegTsLimits,
    MpegTsVideoCodec, decode_mpegts, decode_mpegts_audio, demux_mpegts,
    demux_mpegts_with_limits, encode_h264_mpegts, encode_mpegts, encode_hevc_mpegts,
    probe_media, probe_media_path, probe_path,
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
        "ninocut-m35-mpegts-{tag}-{}-{}.ts",
        std::process::id(),
        std::thread::current().name().unwrap_or("test").replace("::", "-")
    ))
}

fn assert_ts_framing(bytes: &[u8]) {
    assert!(!bytes.is_empty());
    assert_eq!(bytes.len() % 188, 0, "MPEG-TS must be whole 188-byte packets");
    for (index, packet) in bytes.chunks_exact(188).enumerate() {
        assert_eq!(packet[0], 0x47, "packet {index} must start with sync 0x47");
    }
}

fn packet_pid(packet: &[u8]) -> u16 {
    (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2])
}

fn packet_payload_offset(packet: &[u8]) -> Option<usize> {
    let afc = (packet[3] >> 4) & 0x03;
    match afc {
        1 => Some(4),
        2 => None,
        3 => {
            let offset = 5 + usize::from(packet[4]);
            if offset < 188 {
                Some(offset)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[test]
fn mpegts_h264_aac_roundtrip_probe_demux_decode_and_determinism() {
    let frames: Vec<Frame> = (0..3).map(|index| make_frame(32, 24, index)).collect();
    let audio = tone(48_000, 2, 4096);
    let audio_input = MpegTsAudio {
        audio: &audio,
        codec: MpegTsAudioCodec::AacLc,
        bitrate_kbps: Some(96),
    };
    let bytes = encode_h264_mpegts(&frames, 30, 1, 85, Some(audio_input)).unwrap();
    assert_ts_framing(&bytes);
    let again = encode_h264_mpegts(&frames, 30, 1, 85, Some(audio_input)).unwrap();
    assert_eq!(bytes, again, "MPEG-TS H.264/AAC encoding must be deterministic");
    let wrapper = encode_mpegts(
        &frames,
        30,
        1,
        85,
        MpegTsVideoCodec::H264,
        Some(audio_input),
    )
    .unwrap();
    assert_eq!(bytes, wrapper);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::MpegTs);
    assert!(info.has_video);
    assert!(info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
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
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::MpegTs);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::MpegTs);
    assert_eq!(path_info.frame_count, Some(3));
    let _ = std::fs::remove_file(&path);

    let demuxed = demux_mpegts(&bytes).unwrap();
    assert_eq!(demuxed.program_number, 1);
    assert_eq!(demuxed.pmt_pid, 0x1000);
    assert_eq!(demuxed.pcr_pid, 256);
    let video = demuxed.video.as_ref().expect("video track");
    assert_eq!(video.pid, 256);
    assert_eq!(video.stream_type, 0x1B);
    assert_eq!(video.codec, MpegTsVideoCodec::H264);
    assert_eq!(video.pes_count, 3);
    assert_eq!(video.first_pts, Some(0));
    assert!(video.annex_b.starts_with(&[0, 0, 0, 1]));
    assert_eq!(video.annex_b[4] & 0x1F, 7, "Annex-B must start with SPS");
    let audio_track = demuxed.audio.as_ref().expect("audio track");
    assert_eq!(audio_track.pid, 257);
    assert_eq!(audio_track.stream_type, 0x0F);
    assert_eq!(audio_track.first_pts, Some(0));
    assert!(audio_track.pes_count >= 1);
    assert_eq!(&audio_track.adts[..2], &[0xFF, 0xF1]);

    let (decoded, decoded_audio) = decode_mpegts(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 15.0, "H.264 frame {index} RGB MAE {mae} is too high");
    }
    assert_eq!(decode_mpegts(&bytes).unwrap(), (decoded.clone(), decoded_audio.clone()));
    let audio = decoded_audio.expect("decoded audio");
    assert_eq!(audio.sample_rate(), 48_000);
    assert_eq!(audio.channels(), 2);
    assert!(!audio.samples().is_empty());
    let only_audio = decode_mpegts_audio(&bytes).unwrap().expect("audio");
    assert_eq!(only_audio.sample_rate(), audio.sample_rate());
    assert_eq!(only_audio.channels(), audio.channels());
    assert_eq!(only_audio.samples().len(), audio.samples().len());

    let single = vec![make_frame(16, 16, 0)];
    let ntsc = encode_h264_mpegts(&single, 30_000, 1_001, 80, None).unwrap();
    let ntsc_info = probe_media(&ntsc).unwrap();
    assert_eq!(ntsc_info.frame_rate, Some((30_000, 1_001)));
    assert!(!ntsc_info.has_audio);
}

#[test]
fn mpegts_hevc_heaac_roundtrip_probe_demux_and_decode() {
    let frames: Vec<Frame> = (0..2).map(|index| make_frame(32, 24, index)).collect();
    let audio = tone(48_000, 2, 2048);
    let audio_input = MpegTsAudio {
        audio: &audio,
        codec: MpegTsAudioCodec::HeAacV1,
        bitrate_kbps: Some(64),
    };
    let bytes = encode_hevc_mpegts(&frames, 24, 1, 80, Some(audio_input)).unwrap();
    assert_ts_framing(&bytes);
    let again = encode_hevc_mpegts(&frames, 24, 1, 80, Some(audio_input)).unwrap();
    assert_eq!(bytes, again, "MPEG-TS HEVC/HE-AAC encoding must be deterministic");

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::MpegTs);
    assert!(info.has_video && info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("hevc"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(2));
    assert_eq!(info.audio_channels, Some(2));
    assert!(info.audio_sample_rate.is_some());
    assert!(info.audio_sample_frames.is_some_and(|value| value > 0));

    let demuxed = demux_mpegts(&bytes).unwrap();
    let video = demuxed.video.as_ref().expect("HEVC video track");
    assert_eq!(video.stream_type, 0x24);
    assert_eq!(video.codec, MpegTsVideoCodec::Hevc);
    assert_eq!(video.pid, 256);
    assert_eq!(video.pes_count, 2);
    assert!(video.annex_b.starts_with(&[0, 0, 0, 1]));
    assert_eq!(video.annex_b[4] >> 1, 32, "Annex-B must start with VPS 32");
    let audio_track = demuxed.audio.as_ref().expect("audio track");
    assert_eq!(audio_track.stream_type, 0x0F);
    assert_eq!(&audio_track.adts[..2], &[0xFF, 0xF1]);

    let (decoded, decoded_audio) = decode_mpegts(&bytes).unwrap();
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 25.0, "HEVC frame {index} RGB MAE {mae} is too high");
    }
    let audio = decoded_audio.expect("decoded HE-AAC audio");
    assert_eq!(audio.sample_rate(), 48_000);
    assert_eq!(audio.channels(), 2);
    assert!(!audio.samples().is_empty());
}

#[test]
fn mpegts_silent_h264_odd_dimensions_roundtrip() {
    let frames: Vec<Frame> = vec![make_frame(17, 13, 0), make_frame(17, 13, 1)];
    let bytes = encode_h264_mpegts(&frames, 24, 1, 90, None).unwrap();
    assert_ts_framing(&bytes);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::MpegTs);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!((info.width, info.height), (Some(17), Some(13)));
    assert_eq!(info.frame_count, Some(2));
    assert!(!info.has_audio);
    assert_eq!(info.audio_sample_rate, None);
    let demuxed = demux_mpegts(&bytes).unwrap();
    assert!(demuxed.audio.is_none());
    assert!(bytes.windows(16).any(|window| window == b"NINOCUT-H264DIM1"));
    let (decoded, audio) = decode_mpegts(&bytes).unwrap();
    assert!(audio.is_none());
    assert_eq!(decoded.len(), 2);
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (17, 13));
        let mae = rgb_mae(frame, &frames[index]);
        assert!(mae < 15.0, "odd H.264 TS frame {index} RGB MAE {mae} is too high");
    }
    assert!(decode_mpegts_audio(&bytes).unwrap().is_none());
}


fn mpeg_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            if crc & 0x8000_0000 != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn psi_packet(pid: u16, cc: u8, section: &[u8]) -> Vec<u8> {
    let mut payload = vec![0u8];
    payload.extend_from_slice(section);
    payload.resize(184, 0xFF);
    let mut packet = vec![
        0x47,
        0x40 | ((pid >> 8) & 0x1F) as u8,
        (pid & 0xFF) as u8,
        0x10 | (cc & 0x0F),
    ];
    packet.extend_from_slice(&payload);
    packet
}

fn build_test_pat(pmt_pid: u16) -> Vec<u8> {
    let section_length = 13usize;
    let mut section = vec![0x00, 0xB0 | ((section_length >> 8) as u8), (section_length & 0xFF) as u8];
    section.extend_from_slice(&1u16.to_be_bytes());
    section.push(0xC1);
    section.push(0);
    section.push(0);
    section.extend_from_slice(&1u16.to_be_bytes());
    section.extend_from_slice(&(0xE000 | (pmt_pid & 0x1FFF)).to_be_bytes());
    let crc = mpeg_crc32(&section);
    section.extend_from_slice(&crc.to_be_bytes());
    section
}

fn build_test_pmt(stream_type: u8, es_pid: u16) -> Vec<u8> {
    let section_length = 18usize;
    let mut section = vec![0x02, 0xB0 | ((section_length >> 8) as u8), (section_length & 0xFF) as u8];
    section.extend_from_slice(&1u16.to_be_bytes());
    section.push(0xC1);
    section.push(0);
    section.push(0);
    section.extend_from_slice(&(0xE000 | (es_pid & 0x1FFF)).to_be_bytes());
    section.extend_from_slice(&0xF000u16.to_be_bytes());
    section.push(stream_type);
    section.extend_from_slice(&(0xE000 | (es_pid & 0x1FFF)).to_be_bytes());
    section.extend_from_slice(&0xF000u16.to_be_bytes());
    let crc = mpeg_crc32(&section);
    section.extend_from_slice(&crc.to_be_bytes());
    section
}

#[test]
fn mpegts_demux_rejects_malformed_non_sync_truncated_and_limits() {
    let frames: Vec<Frame> = vec![make_frame(64, 64, 0), make_frame(64, 64, 1)];
    let audio = tone(48_000, 2, 2048);
    let valid = encode_h264_mpegts(
        &frames,
        30,
        1,
        85,
        Some(MpegTsAudio {
            audio: &audio,
            codec: MpegTsAudioCodec::AacLc,
            bitrate_kbps: Some(64),
        }),
    )
    .unwrap();
    assert_ts_framing(&valid);
    assert!(valid.len() >= 188 * 4);
    let video_packets: Vec<usize> = valid
        .chunks_exact(188)
        .enumerate()
        .filter(|(_, packet)| packet_pid(packet) == 256)
        .map(|(index, _)| index)
        .collect();
    assert!(video_packets.len() >= 2, "test frame must span multiple TS packets");
    let first_video = video_packets[0];
    let second_video = video_packets[1];

    assert_eq!(demux_mpegts(&[]).unwrap_err().code(), "decode");
    let mut bad = valid.clone();
    bad[0] = 0x00;
    assert_eq!(demux_mpegts(&bad).unwrap_err().code(), "decode");
    let truncated = &valid[..valid.len() - 1];
    assert_eq!(demux_mpegts(truncated).unwrap_err().code(), "decode");
    assert_eq!(probe_media(truncated).unwrap_err().code(), "decode");
    let short = &valid[..100];
    assert_eq!(demux_mpegts(short).unwrap_err().code(), "decode");

    let mut scrambled = valid.clone();
    scrambled[3] |= 0x80;
    assert_eq!(demux_mpegts(&scrambled).unwrap_err().code(), "unsupported");

    let mut tei = valid.clone();
    tei[1] |= 0x80;
    assert_eq!(demux_mpegts(&tei).unwrap_err().code(), "decode");

    let mut reserved_afc = valid.clone();
    reserved_afc[3] &= 0xCF;
    assert_eq!(demux_mpegts(&reserved_afc).unwrap_err().code(), "decode");

    let mut adaptation_overflow = valid.clone();
    adaptation_overflow[3] = (adaptation_overflow[3] & 0xCF) | 0x30;
    adaptation_overflow[4] = 184;
    assert_eq!(demux_mpegts(&adaptation_overflow).unwrap_err().code(), "decode");

    let mut continuity = valid.clone();
    let first_cc = continuity[first_video * 188 + 3] & 0x0F;
    let bad_cc = (first_cc + 2) & 0x0F;
    continuity[second_video * 188 + 3] =
        (continuity[second_video * 188 + 3] & 0xF0) | bad_cc;
    assert_eq!(demux_mpegts(&continuity).unwrap_err().code(), "decode");

    let mut no_pat = valid.clone();
    no_pat[5] = 0x01; // PAT table_id on PID 0 changed away from 0x00
    assert_eq!(demux_mpegts(&no_pat).unwrap_err().code(), "decode");

    let mut bad_pat_crc = valid.clone();
    bad_pat_crc[4 + 1 + 15] ^= 0x01;
    assert_eq!(demux_mpegts(&bad_pat_crc).unwrap_err().code(), "decode");

    let mut no_pmt = valid.clone();
    no_pmt[188 + 2] = 0x01; // PMT packet moved off PID 0x1000
    assert_eq!(demux_mpegts(&no_pmt).unwrap_err().code(), "decode");

    let mut bad_pmt_crc = valid.clone();
    let pmt_section_len =
        ((usize::from(bad_pmt_crc[188 + 6]) & 0x0F) << 8) | usize::from(bad_pmt_crc[188 + 7]);
    let pmt_crc_index = 188 + 5 + 3 + pmt_section_len - 1;
    bad_pmt_crc[pmt_crc_index] ^= 0x01;
    assert_eq!(demux_mpegts(&bad_pmt_crc).unwrap_err().code(), "decode");

    let first_packet = &valid[first_video * 188..(first_video + 1) * 188];
    let payload_offset = packet_payload_offset(first_packet).expect("video payload");
    let absolute_payload = first_video * 188 + payload_offset;
    assert_eq!(&valid[absolute_payload..absolute_payload + 3], &[0, 0, 1]);

    let mut bad_pes_length = valid.clone();
    let declared = u16::from_be_bytes([
        bad_pes_length[absolute_payload + 4],
        bad_pes_length[absolute_payload + 5],
    ]);
    let wrong = if declared == 65535 { 1 } else { declared + 1 };
    bad_pes_length[absolute_payload + 4..absolute_payload + 6]
        .copy_from_slice(&wrong.to_be_bytes());
    assert_eq!(demux_mpegts(&bad_pes_length).unwrap_err().code(), "decode");

    let mut bad_pts = valid.clone();
    assert_eq!(bad_pts[absolute_payload + 6] & 0xC0, 0x80);
    assert_eq!(bad_pts[absolute_payload + 9] >> 4, 0x2);
    bad_pts[absolute_payload + 9] =
        (bad_pts[absolute_payload + 9] & 0x0F) | 0x30;
    assert_eq!(demux_mpegts(&bad_pts).unwrap_err().code(), "decode");

    let defaults = MpegTsLimits::default();
    assert_eq!(
        demux_mpegts_with_limits(
            &valid,
            MpegTsLimits {
                max_input_bytes: valid.len() - 1,
                ..defaults
            }
        )
        .unwrap_err()
        .code(),
        "unsupported"
    );
    assert_eq!(
        demux_mpegts_with_limits(&valid, MpegTsLimits { max_packets: 1, ..defaults })
            .unwrap_err()
            .code(),
        "unsupported"
    );
    assert_eq!(
        demux_mpegts_with_limits(&valid, MpegTsLimits { max_pes_bytes: 4, ..defaults })
            .unwrap_err()
            .code(),
        "unsupported"
    );
    assert_eq!(
        demux_mpegts_with_limits(&valid, MpegTsLimits { max_payload_bytes: 8, ..defaults })
            .unwrap_err()
            .code(),
        "unsupported"
    );
    assert_eq!(
        demux_mpegts_with_limits(&valid, MpegTsLimits { max_audio_frames: 0, ..defaults })
            .unwrap_err()
            .code(),
        "unsupported"
    );
}

#[test]
fn mpegts_demux_rejects_unsupported_stream_types() {
    let pat = build_test_pat(0x1000);
    let pmt = build_test_pmt(0x06, 0x0100);
    let mut stream = psi_packet(0x0000, 0, &pat);
    stream.extend_from_slice(&psi_packet(0x1000, 0, &pmt));
    let error = demux_mpegts(&stream).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("no supported"));

    // A TS with only an unsupported stream still classifies as MPEG-TS.
    assert_eq!(probe_media(&stream).unwrap_err().code(), "unsupported");
}
