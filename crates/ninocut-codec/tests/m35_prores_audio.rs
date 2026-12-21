//! M35 public-API coverage for optional PCM16 audio in ProRes QuickTime MOV.

use ninocut_codec::{
    AudioBuffer, CodecError, ContainerFormat, Frame, ProResProfile, decode_prores_mov,
    decode_prores_mov_with_audio, encode_prores_mov, encode_prores_mov_with_audio, probe_media,
};

fn make_frame(width: u32, height: u32, seed: u8) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let seed = u32::from(seed);
    for y in 0..height {
        for x in 0..width {
            rgba.push((x * 13 + seed * 7) as u8);
            rgba.push((y * 17 + seed * 5) as u8);
            rgba.push(((x + y) * 11 + seed) as u8);
            rgba.push(255);
        }
    }
    Frame::new(width, height, rgba).expect("frame")
}

fn tone_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for index in 0..frames * usize::from(channels) {
        let value = ((index as f32 * 0.071).sin() * 20_000.0) as i32
            + ((index as i32 * 37) % 251)
            - 125;
        samples.push(value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
    }
    AudioBuffer::new(sample_rate, channels, samples).expect("audio buffer")
}

fn find_all(bytes: &[u8], needle: &[u8; 4]) -> Vec<usize> {
    bytes
        .windows(4)
        .enumerate()
        .filter_map(|(index, window)| (window == needle).then_some(index))
        .collect()
}

fn patch_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("u32"))
}

fn duplicate_audio_track(bytes: &[u8]) -> Vec<u8> {
    assert_eq!(&bytes[4..8], b"ftyp");
    let ftyp_size = read_u32(bytes, 0) as usize;
    assert_eq!(&bytes[ftyp_size as usize + 4..ftyp_size as usize + 8], b"moov");
    let moov_start = ftyp_size;
    let moov_size = read_u32(bytes, moov_start) as usize;
    let moov_end = moov_start + moov_size;
    let payload_start = moov_start + 8;
    let mut offset = payload_start;
    let mut audio_trak: Option<Vec<u8>> = None;
    while offset < moov_end {
        let size = read_u32(bytes, offset) as usize;
        assert!(size >= 8 && offset + size <= moov_end);
        if &bytes[offset + 4..offset + 8] == b"trak" {
            let slice = &bytes[offset..offset + size];
            if slice.windows(4).any(|window| window == b"soun") {
                audio_trak = Some(slice.to_vec());
                break;
            }
        }
        offset += size;
    }
    let audio_trak = audio_trak.expect("audio trak");
    let delta = audio_trak.len();
    let mut new_moov_payload = bytes[payload_start..moov_end].to_vec();
    new_moov_payload.extend_from_slice(&audio_trak);
    let new_moov_size = new_moov_payload.len() + 8;
    let mut new_moov = Vec::with_capacity(new_moov_size);
    new_moov.extend_from_slice(&(new_moov_size as u32).to_be_bytes());
    new_moov.extend_from_slice(b"moov");
    new_moov.extend_from_slice(&new_moov_payload);
    for position in find_all(&new_moov, b"stco") {
        let count = read_u32(&new_moov, position + 8) as usize;
        for index in 0..count {
            let entry = position + 12 + index * 4;
            let old = read_u32(&new_moov, entry);
            patch_u32(&mut new_moov, entry, old + u32::try_from(delta).expect("delta"));
        }
    }
    let mut out = Vec::with_capacity(bytes.len() + delta);
    out.extend_from_slice(&bytes[..moov_start]);
    out.extend_from_slice(&new_moov);
    out.extend_from_slice(&bytes[moov_end..]);
    out
}

#[test]
fn prores_mov_audio_roundtrips_deterministically_across_profiles_and_rates() {
    let silent_frames = vec![make_frame(17, 13, 0), make_frame(17, 13, 1)];
    let silent = encode_prores_mov(&silent_frames, 24, 1, ProResProfile::Hq).unwrap();
    let silent_extended =
        encode_prores_mov_with_audio(&silent_frames, 24, 1, ProResProfile::Hq, None).unwrap();
    assert_eq!(silent, silent_extended, "silent extended API must stay byte-identical");
    assert!(!silent.windows(4).any(|window| window == b"soun"));
    let (silent_decoded, silent_audio) =
        decode_prores_mov_with_audio(&silent).expect("decode silent");
    assert_eq!(silent_decoded.len(), 2);
    assert!(silent_audio.is_none());
    let info = probe_media(&silent).unwrap();
    assert_eq!(info.container, ContainerFormat::ProRes);
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.audio_codec, None);

    let frames = vec![
        make_frame(17, 13, 2),
        make_frame(17, 13, 3),
        make_frame(17, 13, 4),
    ];
    for (sample_rate, channels, frames_count, expected_entry) in [
        (8_000u32, 1u16, 317usize, b"sowt"),
        (44_100, 2, 441, b"sowt"),
        (48_000, 2, 480, b"sowt"),
        (65_535, 1, 131, b"sowt"),
        (96_000, 2, 240, b"lpcm"),
        (192_000, 8, 96, b"lpcm"),
    ] {
        let audio = tone_audio(sample_rate, channels, frames_count);
        let bytes = encode_prores_mov_with_audio(
            &frames,
            30,
            1,
            ProResProfile::Standard,
            Some(&audio),
        )
        .expect("encode with audio");
        let again = encode_prores_mov_with_audio(
            &frames,
            30,
            1,
            ProResProfile::Standard,
            Some(&audio),
        )
        .expect("encode again");
        assert_eq!(bytes, again, "audio ProRes MOV must be deterministic");
        assert_eq!(&bytes[4..8], b"ftyp");
        assert_eq!(&bytes[8..12], b"qt  ");
        assert_eq!(
            bytes.windows(4).filter(|window| *window == b"trak").count(),
            2,
            "one video and one audio trak"
        );
        assert!(bytes.windows(4).any(|window| window == b"soun"));
        assert!(bytes.windows(4).any(|window| window == expected_entry));
        if sample_rate > 65_535 {
            assert!(bytes.windows(4).any(|window| window == b"lpcm"));
        } else {
            assert!(bytes.windows(4).any(|window| window == b"sowt"));
        }
        assert!(!bytes.windows(4).any(|window| window == b"elst"));
        assert!(!bytes.windows(4).any(|window| window == b"edts"));
        let stsz_positions = find_all(&bytes, b"stsz");
        assert_eq!(stsz_positions.len(), 2);
        let audio_stsz = stsz_positions[1];
        assert_eq!(
            read_u32(&bytes, audio_stsz + 8),
            u32::from(channels) * 2,
            "fixed stsz sample size is 2 bytes per channel per PCM frame"
        );
        assert_eq!(
            read_u32(&bytes, audio_stsz + 12),
            u32::try_from(frames_count).unwrap()
        );

        let (decoded, decoded_audio) =
            decode_prores_mov_with_audio(&bytes).expect("decode with audio");
        assert_eq!(decoded.len(), frames.len());
        for frame in &decoded {
            assert_eq!((frame.width(), frame.height()), (17, 13));
        }
        assert_eq!(decoded_audio.expect("audio"), audio);
        assert_eq!(
            decode_prores_mov(&bytes).expect("silent decode still returns frames").len(),
            frames.len()
        );

        let info = probe_media(&bytes).expect("probe with audio");
        assert_eq!(info.container, ContainerFormat::ProRes);
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("prores"));
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, Some(16));
        assert_eq!(
            info.audio_sample_frames,
            Some(u64::try_from(frames_count).unwrap())
        );
        let audio_ms = frames_count as u64 * 1_000 / u64::from(sample_rate);
        assert_eq!(info.audio_duration_ms, Some(audio_ms));
        let video_ms = 3 * 1_000 / 30;
        assert_eq!(info.duration_ms, Some(video_ms.max(audio_ms)));
    }
}

#[test]
fn prores_mov_audio_rejects_invalid_buffers_and_bounds() {
    let frames = vec![make_frame(16, 16, 0)];
    let empty = AudioBuffer::new(48_000, 1, Vec::new()).unwrap();
    let error = encode_prores_mov_with_audio(
        &frames,
        30,
        1,
        ProResProfile::Hq,
        Some(&empty),
    )
    .unwrap_err();
    assert_eq!(error.code(), "encode");

    for (rate, channels) in [(4_000u32, 1u16), (384_000, 2)] {
        let audio = AudioBuffer::new(rate, channels, vec![0; usize::from(channels) * 4]).unwrap();
        let error =
            encode_prores_mov_with_audio(&frames, 30, 1, ProResProfile::Hq, Some(&audio))
                .unwrap_err();
        assert_eq!(error.code(), "unsupported", "rate {rate}");
    }
}

#[test]
fn prores_mov_audio_rejects_unsupported_and_malformed_tracks() {
    let frames = vec![make_frame(16, 16, 0), make_frame(16, 16, 1)];
    let audio = tone_audio(48_000, 2, 100);
    let valid =
        encode_prores_mov_with_audio(&frames, 30, 1, ProResProfile::Hq, Some(&audio)).unwrap();
    let probe_error = |bytes: &[u8]| probe_media(bytes).unwrap_err();

    // Unsupported compressed/encrypted audio sample entries are typed unsupported.
    for replacement in [b"mp4a", b"enca", b"twos", b"alac"] {
        let mut corrupted = valid.clone();
        let sowt = find_all(&corrupted, b"sowt")[0];
        corrupted[sowt..sowt + 4].copy_from_slice(replacement);
        assert_eq!(probe_error(&corrupted).code(), "unsupported");
        assert_eq!(
            decode_prores_mov_with_audio(&corrupted).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(
            decode_prores_mov(&corrupted).unwrap_err().code(),
            "unsupported"
        );
    }

    // Truncated audio/video tails fail decode.
    for cut in [valid.len() - 1, valid.len() / 2] {
        assert_eq!(
            decode_prores_mov_with_audio(&valid[..cut]).unwrap_err().code(),
            "decode"
        );
        assert_eq!(probe_media(&valid[..cut]).unwrap_err().code(), "decode");
    }

    // Corrupt audio stsz sample count above the limit -> unsupported.
    let audio_stsz = find_all(&valid, b"stsz")[1];
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_stsz + 12, 1_000_000_000);
    assert_eq!(probe_error(&corrupted).code(), "unsupported");

    // Corrupt fixed sample size to disagree with channels -> decode.
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_stsz + 8, 2);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Corrupt audio stts delta from 1 to 2 -> decode.
    let audio_stts = find_all(&valid, b"stts")[1];
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_stts + 16, 2);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Corrupt audio stsc samples_per_chunk beyond the sample table -> decode.
    let audio_stsc = find_all(&valid, b"stsc")[1];
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_stsc + 16, 1_000_000);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Corrupt audio stco chunk offset beyond the file -> decode.
    let audio_stco = find_all(&valid, b"stco")[1];
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_stco + 12, valid.len() as u32);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Corrupt audio mdhd timescale so it disagrees with the sample entry -> decode.
    let audio_mdhd = find_all(&valid, b"mdhd")[1];
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_mdhd + 16, 44_100);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Corrupt audio mdhd duration so it disagrees with stts/stsz -> decode.
    let mut corrupted = valid.clone();
    patch_u32(&mut corrupted, audio_mdhd + 20, 99);
    assert_eq!(probe_error(&corrupted).code(), "decode");

    // Duplicate audio trak -> typed unsupported.
    let duplicated = duplicate_audio_track(&valid);
    assert_eq!(probe_error(&duplicated).code(), "unsupported");
    assert_eq!(
        decode_prores_mov_with_audio(&duplicated).unwrap_err().code(),
        "unsupported"
    );

    // Truncated stsd/sample entry inside audio track -> decode.
    let mut corrupted = valid.clone();
    let audio_stsd = find_all(&valid, b"stsd")[1];
    patch_u32(&mut corrupted, audio_stsd + 12, 1_000_000);
    // entry size field at audio_stsd payload +8 = tag+4+8 = tag+12; corrupt to huge.
    assert!(matches!(
        probe_media(&corrupted).unwrap_err(),
        CodecError::Decode(_)
    ));
}
