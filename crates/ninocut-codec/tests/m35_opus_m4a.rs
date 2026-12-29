//! M35 public-API coverage for pure-Rust Opus-in-ISO-BMFF (MP4/M4A).

use ninocut_codec::{
    AudioBuffer, ContainerFormat, decode_flac_m4a, decode_m4a, decode_native_mp4,
    decode_opus_m4a, decode_opus_mp4, encode_flac_m4a, encode_opus_m4a, encode_opus_mp4,
    probe_media,
};

fn tone_audio(channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            let phase = frame as f32 * 0.041 + channel as f32 * 0.37;
            let value = (phase.sin() * 9_000.0).round() as i32 + ((frame as i32 + channel as i32) % 13) - 6;
            samples.push(value.clamp(-32768, 32767) as i16);
        }
    }
    AudioBuffer::new(48_000, channels, samples).expect("valid audio buffer")
}

fn silence_audio(channels: u16, frames: usize) -> AudioBuffer {
    AudioBuffer::new(48_000, channels, vec![0; frames * usize::from(channels)])
        .expect("valid audio buffer")
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("u32 slice"))
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes(bytes[offset..offset + 2].try_into().expect("u16 slice"))
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn box_span(bytes: &[u8], start: usize, end: usize, key: &[u8; 4]) -> (usize, usize) {
    let mut offset = start;
    while offset + 8 <= end {
        let size = read_u32(bytes, offset) as usize;
        assert!(size >= 8 && offset + size <= end, "bad test box framing");
        if &bytes[offset + 4..offset + 8] == key {
            return (offset, offset + size);
        }
        offset += size;
    }
    panic!("missing test box {}", String::from_utf8_lossy(key));
}

fn make_box(key: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&u32::try_from(payload.len() + 8).expect("box size").to_be_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(payload);
    out
}

fn opus_chain(bytes: &[u8]) -> Vec<(usize, usize)> {
    let (moov_start, moov_end) = box_span(bytes, 0, bytes.len(), b"moov");
    let (trak_start, trak_end) = box_span(bytes, moov_start + 8, moov_end, b"trak");
    let (mdia_start, mdia_end) = box_span(bytes, trak_start + 8, trak_end, b"mdia");
    let (minf_start, minf_end) = box_span(bytes, mdia_start + 8, mdia_end, b"minf");
    let (stbl_start, stbl_end) = box_span(bytes, minf_start + 8, minf_end, b"stbl");
    let (stsd_start, stsd_end) = box_span(bytes, stbl_start + 8, stbl_end, b"stsd");
    let entry_start = stsd_start + 16;
    assert_eq!(&bytes[entry_start + 4..entry_start + 8], b"Opus");
    let entry_size = read_u32(bytes, entry_start) as usize;
    let entry_end = entry_start + entry_size;
    assert!(entry_end <= stsd_end);
    let (dops_start, dops_end) = box_span(bytes, entry_start + 36, entry_end, b"dOps");
    vec![
        (moov_start, moov_end),
        (trak_start, trak_end),
        (mdia_start, mdia_end),
        (minf_start, minf_end),
        (stbl_start, stbl_end),
        (stsd_start, stsd_end),
        (entry_start, entry_end),
        (dops_start, dops_end),
    ]
}

fn rebuild_dops_body(bytes: &[u8], body: &[u8]) -> Vec<u8> {
    let chain = opus_chain(bytes);
    let (dops_start, dops_end) = chain[7];
    let mut current = make_box(b"dOps", body);
    let mut current_start = dops_start;
    let mut current_end = dops_end;
    for &(parent_start, parent_end) in chain[..7].iter().rev() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&bytes[parent_start + 8..current_start]);
        payload.extend_from_slice(&current);
        payload.extend_from_slice(&bytes[current_end..parent_end]);
        let key: [u8; 4] = bytes[parent_start + 4..parent_start + 8]
            .try_into()
            .expect("box key");
        current = make_box(&key, &payload);
        current_start = parent_start;
        current_end = parent_end;
    }
    let (moov_start, moov_end) = chain[0];
    let mut out = Vec::with_capacity(bytes.len() - (moov_end - moov_start) + current.len());
    out.extend_from_slice(&bytes[..moov_start]);
    out.extend_from_slice(&current);
    out.extend_from_slice(&bytes[moov_end..]);
    out
}

fn rebuild_entry(bytes: &[u8], replacement_entry: &[u8]) -> Vec<u8> {
    let chain = opus_chain(bytes);
    let (entry_start, entry_end) = chain[6];
    let mut current = replacement_entry.to_vec();
    let mut current_start = entry_start;
    let mut current_end = entry_end;
    for &(parent_start, parent_end) in chain[..6].iter().rev() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&bytes[parent_start + 8..current_start]);
        payload.extend_from_slice(&current);
        payload.extend_from_slice(&bytes[current_end..parent_end]);
        let key: [u8; 4] = bytes[parent_start + 4..parent_start + 8]
            .try_into()
            .expect("box key");
        current = make_box(&key, &payload);
        current_start = parent_start;
        current_end = parent_end;
    }
    let (moov_start, moov_end) = chain[0];
    let mut out = Vec::with_capacity(bytes.len() - (moov_end - moov_start) + current.len());
    out.extend_from_slice(&bytes[..moov_start]);
    out.extend_from_slice(&current);
    out.extend_from_slice(&bytes[moov_end..]);
    out
}

fn dops_body(bytes: &[u8]) -> Vec<u8> {
    let chain = opus_chain(bytes);
    let (dops_start, dops_end) = chain[7];
    bytes[dops_start + 8..dops_end].to_vec()
}

fn vorbis_layout(channels: u16) -> (u8, u8, Vec<u8>) {
    match channels {
        3 => (2, 1, vec![0, 2, 1]),
        4 => (2, 2, vec![0, 1, 2, 3]),
        5 => (3, 2, vec![0, 4, 1, 2, 3]),
        6 => (4, 2, vec![0, 4, 1, 2, 3, 5]),
        7 => (4, 3, vec![0, 4, 1, 2, 3, 5, 6]),
        8 => (5, 3, vec![0, 6, 1, 2, 3, 4, 5, 7]),
        _ => panic!("unexpected multichannel layout"),
    }
}

fn mean_abs_error(a: &AudioBuffer, b: &AudioBuffer) -> f64 {
    assert_eq!(a.samples().len(), b.samples().len());
    let total: i64 = a
        .samples()
        .iter()
        .zip(b.samples())
        .map(|(left, right)| i64::from(*left) - i64::from(*right))
        .map(i64::abs)
        .sum();
    total as f64 / a.samples().len() as f64
}

#[test]
fn opus_m4a_mp4_roundtrip_deterministically_and_probe() {
    for (channels, frames) in [
        (1u16, 1usize),
        (1, 900),
        (1, 960),
        (2, 961),
        (2, 12_000),
        (2, 47_999),
    ] {
        let audio = tone_audio(channels, frames);
        let m4a = encode_opus_m4a(&audio, 80).expect("encode opus m4a");
        let m4a_again = encode_opus_m4a(&audio, 80).expect("encode opus m4a again");
        assert_eq!(m4a, m4a_again, "Opus-in-M4A output must be deterministic");
        assert_eq!(&m4a[4..8], b"ftyp");
        assert_eq!(&m4a[8..12], b"M4A ");
        assert_eq!(&m4a[16..20], b"M4A ");
        assert_eq!(&m4a[20..24], b"isom");
        assert_eq!(&m4a[24..28], b"mp42");
        assert!(m4a.windows(4).any(|window| window == b"moov"));
        assert!(m4a.windows(4).any(|window| window == b"mdat"));
        assert!(m4a.windows(4).any(|window| window == b"trak"));
        assert!(m4a.windows(4).any(|window| window == b"soun"));
        assert!(m4a.windows(4).any(|window| window == b"Opus"));
        assert!(m4a.windows(4).any(|window| window == b"dOps"));
        assert!(!m4a.windows(4).any(|window| window == b"stss"));
        assert!(!m4a.windows(4).any(|window| window == b"edts"));

        let mp4 = encode_opus_mp4(&audio, 80).expect("encode opus mp4");
        let mp4_again = encode_opus_mp4(&audio, 80).expect("encode opus mp4 again");
        assert_eq!(mp4, mp4_again);
        assert_eq!(&mp4[8..12], b"isom");
        assert_eq!(&mp4[16..20], b"isom");
        assert_eq!(&mp4[20..24], b"mp41");
        assert_ne!(m4a, mp4);

        let chain = opus_chain(&m4a);
        let entry_start = chain[6].0;
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        assert_eq!(read_u16(&m4a, entry_start + 26), 16);
        assert_eq!(read_u32(&m4a, entry_start + 32) >> 16, 48_000);
        let (dops_start, dops_end) = chain[7];
        let body = dops_body(&m4a);
        assert_eq!(dops_start, entry_start + 36);
        assert_eq!(dops_end - dops_start, 8 + 11, "mono/stereo dOps is 11 bytes");
        assert_eq!(body.len(), 11);
        assert_eq!(body[0], 0, "dOps version");
        assert_eq!(u16::from(body[1]), channels, "dOps channels");
        assert_eq!(u16::from_be_bytes([body[2], body[3]]), 120, "dOps big-endian pre-skip");
        assert_eq!(
            u32::from_be_bytes([body[4], body[5], body[6], body[7]]),
            48_000,
            "dOps big-endian input sample rate"
        );
        assert_eq!(
            i16::from_be_bytes([body[8], body[9]]),
            0,
            "dOps big-endian output gain"
        );
        assert_eq!(body[10], 0, "mapping family 0 for mono/stereo");

        let packet_durations = {
            let (stbl_start, stbl_end) = chain[4];
            let (stts_start, _) = box_span(&m4a, stbl_start + 8, stbl_end, b"stts");
            let entry_count = read_u32(&m4a, stts_start + 12) as usize;
            let mut durations = Vec::new();
            for index in 0..entry_count {
                let base = stts_start + 16 + index * 8;
                let count = read_u32(&m4a, base) as usize;
                let delta = read_u32(&m4a, base + 4);
                assert!(count > 0 && delta > 0);
                for _ in 0..count {
                    durations.push(delta);
                }
            }
            durations
        };
        for &duration in &packet_durations[..packet_durations.len() - 1] {
            assert_eq!(duration, 960, "only the last sample duration is trimmed");
        }
        let last_duration = *packet_durations.last().expect("at least one sample");
        assert!((1..=960).contains(&last_duration));
        let expected_packets = (frames + 120 + 959) / 960;
        assert_eq!(packet_durations.len(), expected_packets);
        let stts_total: u32 = packet_durations.iter().sum();
        assert_eq!(stts_total as usize, frames + 120);

        let (mdat_start, mdat_end) = box_span(&m4a, 0, m4a.len(), b"mdat");
        assert_eq!(chain[0].0, mdat_end, "moov must follow mdat");
        assert!(mdat_start < mdat_end);

        let decoded = decode_opus_m4a(&m4a).expect("decode opus m4a");
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.channels(), channels);
        assert_eq!(
            decoded.samples().len(),
            frames * usize::from(channels),
            "pre-skip and trailing trim must preserve exact frame count"
        );
        assert!(mean_abs_error(&decoded, &audio) < 4_000.0);
        let decoded_mp4 = decode_opus_mp4(&mp4).expect("decode opus mp4");
        assert_eq!(decoded_mp4, decoded);
        assert_eq!(decode_opus_mp4(&m4a).expect("mp4 wrapper decodes m4a"), decoded);
        assert_eq!(decode_opus_m4a(&mp4).expect("m4a wrapper decodes mp4"), decoded);
        let generic = decode_m4a(&m4a).expect("generic m4a decode");
        assert_eq!(generic, decoded);
        assert_eq!(decode_native_mp4(&m4a).unwrap_err().code(), "decode");

        let info = probe_media(&m4a).expect("probe opus m4a");
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!(info.audio_sample_rate, Some(48_000));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, None);
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        let duration_ms = frames as u64 * 1_000 / 48_000;
        assert_eq!(info.audio_duration_ms, Some(duration_ms));
        assert_eq!(info.duration_ms, Some(duration_ms));
        assert_eq!(info.audio_profile, None);
        assert_eq!(info.video_codec, None);
        let info_mp4 = probe_media(&mp4).expect("probe opus mp4");
        assert_eq!(info_mp4, info);
    }
}

#[test]
fn opus_m4a_multichannel_and_quality_roundtrip() {
    for (channels, frames) in [
        (3u16, 1_950usize),
        (4, 1_000),
        (5, 2_100),
        (6, 2_880),
        (7, 1_000),
        (8, 1_920),
    ] {
        let audio = tone_audio(channels, frames);
        let m4a = encode_opus_m4a(&audio, 70).expect("encode multichannel opus m4a");
        let mp4 = encode_opus_mp4(&audio, 70).expect("encode multichannel opus mp4");
        assert_eq!(encode_opus_m4a(&audio, 70).expect("deterministic"), m4a);
        let chain = opus_chain(&m4a);
        let entry_start = chain[6].0;
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        let body = dops_body(&m4a);
        assert_eq!(body.len(), 13 + usize::from(channels));
        assert_eq!(body[0], 0);
        assert_eq!(u16::from(body[1]), channels);
        assert_eq!(u16::from_be_bytes([body[2], body[3]]), 120);
        assert_eq!(
            u32::from_be_bytes([body[4], body[5], body[6], body[7]]),
            48_000
        );
        assert_eq!(i16::from_be_bytes([body[8], body[9]]), 0);
        assert_eq!(body[10], 1, "mapping family 1 for 3-8 channels");
        let (streams, coupled, mapping) = vorbis_layout(channels);
        assert_eq!(body[11], streams, "stream count");
        assert_eq!(body[12], coupled, "coupled stream count");
        assert_eq!(&body[13..], &mapping[..]);

        let decoded = decode_opus_m4a(&m4a).expect("decode multichannel m4a");
        assert_eq!(decoded.channels(), channels);
        assert_eq!(decoded.sample_rate(), 48_000);
        assert_eq!(decoded.samples().len(), frames * usize::from(channels));
        assert!(mean_abs_error(&decoded, &audio) < 5_000.0);
        assert_eq!(decode_opus_mp4(&mp4).expect("decode multichannel mp4"), decoded);

        let info = probe_media(&m4a).expect("probe multichannel opus m4a");
        assert_eq!(info.audio_codec.as_deref(), Some("opus"));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_rate, Some(48_000));
        assert_eq!(info.audio_bits_per_sample, None);
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
    }

    let audio = tone_audio(2, 4_800);
    for quality in [0u8, 1, 80, 100] {
        let encoded = encode_opus_m4a(&audio, quality).expect("quality accepted");
        let decoded = decode_opus_m4a(&encoded).expect("decodes");
        assert_eq!(decoded.samples().len(), audio.samples().len());
    }
    let s0 = encode_opus_m4a(&audio, 0).expect("q0");
    let s100 = encode_opus_m4a(&audio, 100).expect("q100");
    assert_ne!(s0, s100, "quality must affect the encoded bitstream");

    let silent = silence_audio(2, 4_800);
    let encoded_silence = encode_opus_m4a(&silent, 80).expect("encode silence");
    let decoded_silence = decode_opus_m4a(&encoded_silence).expect("decode silence");
    assert_eq!(decoded_silence.samples().len(), silent.samples().len());
}

#[test]
fn opus_m4a_rejects_invalid_encode_inputs_and_preserves_other_mp4_audio() {
    let empty = AudioBuffer::new(48_000, 1, Vec::new()).expect("empty buffer");
    assert_eq!(encode_opus_m4a(&empty, 80).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_opus_mp4(&empty, 80).unwrap_err().code(), "invalid_frame");
    let wrong_rate = AudioBuffer::new(44_100, 2, vec![0; 2_000]).expect("44.1k buffer");
    assert_eq!(encode_opus_m4a(&wrong_rate, 80).unwrap_err().code(), "unsupported");
    assert_eq!(encode_opus_mp4(&wrong_rate, 80).unwrap_err().code(), "unsupported");
    let audio = tone_audio(2, 4_800);
    assert_eq!(encode_opus_m4a(&audio, 101).unwrap_err().code(), "encode");
    assert_eq!(encode_opus_mp4(&audio, 101).unwrap_err().code(), "encode");

    // Existing FLAC-in-MP4 still works and Opus decode rejects non-Opus tracks.
    let flac_audio = tone_audio(2, 4_800);
    let flac_m4a = encode_flac_m4a(&flac_audio).expect("encode flac m4a");
    assert_eq!(
        decode_flac_m4a(&flac_m4a).expect("decode flac m4a"),
        flac_audio
    );
    assert_eq!(
        decode_opus_m4a(&flac_m4a).unwrap_err().code(),
        "unsupported"
    );
    assert_eq!(
        decode_opus_mp4(&flac_m4a).unwrap_err().code(),
        "unsupported"
    );
}

#[test]
fn opus_m4a_rejects_malformed_entries_boxes_and_tables() {
    let audio = tone_audio(2, 4_800);
    let good = encode_opus_m4a(&audio, 80).expect("encode");
    let chain = opus_chain(&good);
    let (moov_start, moov_end) = chain[0];
    let (mdia_start, mdia_end) = chain[2];
    let (entry_start, entry_end) = chain[6];
    let (dops_start, dops_end) = chain[7];
    let (stbl_start, stbl_end) = chain[4];
    let (stts_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stts");
    let (stsz_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stsz");
    let (stco_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stco");
    let (mdhd_start, _) = box_span(&good, mdia_start + 8, mdia_end, b"mdhd");
    let (mdat_start, _) = box_span(&good, 0, good.len(), b"mdat");
    let body = dops_body(&good);
    assert_eq!(body.len(), 11);
    assert_eq!(dops_start + 8, entry_start + 36);

    // Top-level framing/truncation.
    assert_eq!(probe_media(b"not an mp4 stream").unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(b"not an mp4 stream").unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&[]).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(probe_media(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&good[..40]).unwrap_err().code(), "decode");

    // Fragmented MP4 is unsupported.
    let mut moov_payload = good[moov_start + 8..moov_end].to_vec();
    moov_payload.extend_from_slice(&make_box(b"mvex", &[0u8; 8]));
    let mut fragmented = Vec::new();
    fragmented.extend_from_slice(&good[..moov_start]);
    fragmented.extend_from_slice(&make_box(b"moov", &moov_payload));
    fragmented.extend_from_slice(&good[moov_end..]);
    assert_eq!(probe_media(&fragmented).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&fragmented).unwrap_err().code(), "unsupported");

    // dOps field validation.
    let mut version = body.clone();
    version[0] = 1;
    let bad = rebuild_dops_body(&good, &version);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");

    let mut gain = body.clone();
    gain[8..10].copy_from_slice(&1i16.to_be_bytes());
    let bad = rebuild_dops_body(&good, &gain);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");

    let mut family = body.clone();
    family[10] = 2;
    let bad = rebuild_dops_body(&good, &family);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");

    let mut trailing = body.clone();
    trailing.push(0);
    let bad = rebuild_dops_body(&good, &trailing);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut short = body.clone();
    short.pop();
    let bad = rebuild_dops_body(&good, &short);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut wrong_channels = body.clone();
    wrong_channels[1] = 1;
    let bad = rebuild_dops_body(&good, &wrong_channels);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut pre_skip_low = body.clone();
    pre_skip_low[2..4].copy_from_slice(&0u16.to_be_bytes());
    let pre_skip_zero = rebuild_dops_body(&good, &pre_skip_low);
    // Zero pre-skip makes the media durations start with 4800 samples instead
    // of 4920, so the decoded frame count follows the stored timeline.
    assert_eq!(
        decode_opus_m4a(&pre_skip_zero)
            .expect("pre-skip zero decode")
            .samples()
            .len(),
        4_920 * 2
    );

    // Entry header validation.
    let mut bad = good.clone();
    bad[entry_start + 24..entry_start + 26].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[entry_start + 24..entry_start + 26].copy_from_slice(&3u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 26..entry_start + 28].copy_from_slice(&24u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 32..entry_start + 36].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    // Missing, renamed, duplicate, encrypted and wrong-type sample entries.
    let entry_payload = &good[entry_start + 8..entry_end];
    let no_dops = rebuild_entry(&good, &make_box(b"Opus", &entry_payload[..28]));
    assert_eq!(probe_media(&no_dops).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&no_dops).unwrap_err().code(), "decode");
    let mut renamed_body = entry_payload.to_vec();
    renamed_body[32..36].copy_from_slice(b"dopx");
    let renamed = rebuild_entry(&good, &make_box(b"Opus", &renamed_body));
    assert_eq!(probe_media(&renamed).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&renamed).unwrap_err().code(), "decode");
    let mut duplicate_body = entry_payload.to_vec();
    duplicate_body.extend_from_slice(&make_box(b"dOps", &body));
    let duplicate = rebuild_entry(&good, &make_box(b"Opus", &duplicate_body));
    assert_eq!(probe_media(&duplicate).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&duplicate).unwrap_err().code(), "decode");
    let mut encrypted_body = entry_payload.to_vec();
    encrypted_body.extend_from_slice(&make_box(b"sinf", &[0u8; 8]));
    let encrypted = rebuild_entry(&good, &make_box(b"Opus", &encrypted_body));
    assert_eq!(probe_media(&encrypted).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&encrypted).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[entry_start + 4..entry_start + 8].copy_from_slice(b"enca");
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[dops_start + 4..dops_start + 8].copy_from_slice(b"dopx");
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    write_u32(&mut bad, entry_start, 4);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    // Media timescale/duration timeline checks.
    let mut bad = good.clone();
    write_u32(&mut bad, mdhd_start + 20, 44_100);
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    write_u32(&mut bad, mdhd_start + 24, 4_919);
    let probed_short = probe_media(&bad).expect("probe reports stored duration minus pre-skip");
    assert_eq!(probed_short.audio_sample_frames, Some(4_799));
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    write_u32(&mut bad, mdhd_start + 24, 119);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    // stts validation against sample count and media duration.
    let entry_count = read_u32(&good, stts_start + 12) as usize;
    assert_eq!(entry_count, 2);
    assert_eq!(read_u32(&good, stts_start + 16), 5);
    assert_eq!(read_u32(&good, stts_start + 20), 960);
    assert_eq!(read_u32(&good, stts_start + 24), 1);
    assert_eq!(read_u32(&good, stts_start + 28), 120);
    let mut bad = good.clone();
    write_u32(&mut bad, stts_start + 12, entry_count as u32 + 1);
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    write_u32(&mut bad, stts_start + 16, 0);
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    let last_entry = stts_start + 16 + (entry_count - 1) * 8;
    let original_last = read_u32(&good, last_entry + 4);
    write_u32(&mut bad, last_entry + 4, original_last + 1);
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    // Sample tables: empty track, empty sample, out-of-bounds chunk, sample limit.
    let mut bad = good.clone();
    write_u32(&mut bad, stsz_start + 16, 0);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    write_u32(&mut bad, stsz_start + 16, 1_000_001);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    write_u32(&mut bad, stsz_start + 20, 0);
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    write_u32(&mut bad, stco_start + 16, u32::try_from(good.len() + 16).unwrap());
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
    assert!(mdat_start > 0);

    // A dOps pre-skip larger than the stored media duration has no
    // presentation audio and must be rejected by probe and decode.
    let mut high_pre_skip = body.clone();
    high_pre_skip[2..4].copy_from_slice(&60_000u16.to_be_bytes());
    let bad = rebuild_dops_body(&good, &high_pre_skip);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");
}

#[test]
fn opus_m4a_rejects_malformed_multichannel_mapping() {
    let audio = tone_audio(6, 1_920);
    let good = encode_opus_m4a(&audio, 80).expect("encode 6ch");
    let body = dops_body(&good);
    assert_eq!(body.len(), 13 + 6);
    assert_eq!(body[10], 1);

    // Stream/coupled layout and mapping length failures.
    let mut bad_layout = body.clone();
    bad_layout[11] = 0;
    let bad = rebuild_dops_body(&good, &bad_layout);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut bad_mapping = body.clone();
    bad_mapping[13] = 6;
    let bad = rebuild_dops_body(&good, &bad_mapping);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut short = body.clone();
    short.pop();
    let bad = rebuild_dops_body(&good, &short);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    let mut long = body.clone();
    long.push(0);
    let bad = rebuild_dops_body(&good, &long);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "decode");

    // Mapping family 0 cannot declare 6 channels.
    let mut family0 = body[..11].to_vec();
    family0[10] = 0;
    let bad = rebuild_dops_body(&good, &family0);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_opus_m4a(&bad).unwrap_err().code(), "unsupported");

    // Decoding valid multichannel M4A/MP4 through both wrappers.
    let mp4 = encode_opus_mp4(&audio, 80).expect("encode 6ch mp4");
    let decoded = decode_opus_m4a(&good).expect("decode 6ch");
    assert_eq!(decoded.samples().len(), 1_920 * 6);
    assert_eq!(decode_opus_mp4(&mp4).expect("decode 6ch mp4"), decoded);
    assert_eq!(decode_m4a(&good).expect("generic 6ch decode"), decoded);
}
