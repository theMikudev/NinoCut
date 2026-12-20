//! M35 public-API coverage for FLAC-in-ISO-BMFF (MP4/M4A) fLaC/dfLa mapping.

use ninocut_codec::{
    AudioBuffer, ContainerFormat, FlacAudio, decode_flac_m4a, decode_flac_m4a_extended,
    decode_flac_mp4, decode_flac_mp4_extended, decode_m4a, encode_flac_m4a,
    encode_flac_m4a_extended, encode_flac_mp4, encode_flac_mp4_extended, encode_heaac_m4a,
    probe_media,
};

fn tone_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            let index = frame * usize::from(channels) + channel;
            let value = ((index as f32 * 0.043).sin() * 12_345.0).round() as i32
                + ((frame as i32 * 31 + channel as i32 * 17) % 97)
                - 48;
            samples.push(value.clamp(-32768, 32767) as i16);
        }
    }
    AudioBuffer::new(sample_rate, channels, samples).expect("valid audio buffer")
}

fn extended_tone(sample_rate: u32, channels: u16, bits: u8, frames: usize) -> FlacAudio {
    let scale = 1i64 << (bits - 2);
    FlacAudio {
        sample_rate,
        channels,
        bits_per_sample: bits,
        samples_interleaved_i32: (0..frames * usize::from(channels))
            .map(|index| {
                let value = ((index as f64 * 0.073).sin() * scale as f64) as i64
                    + ((index as i64 * 29) % 101)
                    - 50;
                value.clamp(-scale, scale) as i32
            })
            .collect(),
    }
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
    panic!(
        "missing test box {}",
        String::from_utf8_lossy(key)
    );
}

fn make_box(key: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&u32::try_from(payload.len() + 8).expect("box size").to_be_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(payload);
    out
}

fn flac_chain(bytes: &[u8]) -> Vec<(usize, usize)> {
    let (moov_start, moov_end) = box_span(bytes, 0, bytes.len(), b"moov");
    let (trak_start, trak_end) = box_span(bytes, moov_start + 8, moov_end, b"trak");
    let (mdia_start, mdia_end) = box_span(bytes, trak_start + 8, trak_end, b"mdia");
    let (minf_start, minf_end) = box_span(bytes, mdia_start + 8, mdia_end, b"minf");
    let (stbl_start, stbl_end) = box_span(bytes, minf_start + 8, minf_end, b"stbl");
    let (stsd_start, stsd_end) = box_span(bytes, stbl_start + 8, stbl_end, b"stsd");
    let entry_start = stsd_start + 16;
    assert_eq!(&bytes[entry_start + 4..entry_start + 8], b"fLaC");
    let entry_size = read_u32(bytes, entry_start) as usize;
    let entry_end = entry_start + entry_size;
    assert!(entry_end <= stsd_end);
    let (dfla_start, dfla_end) = box_span(bytes, entry_start + 36, entry_end, b"dfLa");
    vec![
        (moov_start, moov_end),
        (trak_start, trak_end),
        (mdia_start, mdia_end),
        (minf_start, minf_end),
        (stbl_start, stbl_end),
        (stsd_start, stsd_end),
        (entry_start, entry_end),
        (dfla_start, dfla_end),
    ]
}

fn rebuild_with_dfla_body(bytes: &[u8], body: &[u8]) -> Vec<u8> {
    let chain = flac_chain(bytes);
    let (dfla_start, dfla_end) = chain[chain.len() - 1];
    let mut current = make_box(b"dfLa", body);
    let mut current_start = dfla_start;
    let mut current_end = dfla_end;
    for &(parent_start, parent_end) in chain[..chain.len() - 1].iter().rev() {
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
    let mut out =
        Vec::with_capacity(bytes.len() - (moov_end - moov_start) + current.len());
    out.extend_from_slice(&bytes[..moov_start]);
    out.extend_from_slice(&current);
    out.extend_from_slice(&bytes[moov_end..]);
    out
}

fn dfla_body_with_codec_header(bytes: &[u8]) -> Vec<u8> {
    let chain = flac_chain(bytes);
    let (dfla_start, dfla_end) = chain[chain.len() - 1];
    bytes[dfla_start + 8..dfla_end].to_vec()
}

#[test]
fn flac_mp4_pcm16_roundtrips_deterministically_and_probes() {
    for (sample_rate, channels, frames) in [
        (44_100u32, 1u16, 10usize),
        (44_100, 2, 2_205),
        (48_000, 1, 9_000),
        (48_000, 2, 12_000),
        (8_000, 2, 800),
        (96_000, 2, 6_000),
    ] {
        let audio = tone_audio(sample_rate, channels, frames);
        let m4a = encode_flac_m4a(&audio).expect("encode flac m4a");
        let m4a_again = encode_flac_m4a(&audio).expect("encode flac m4a again");
        assert_eq!(m4a, m4a_again, "FLAC-in-M4A output must be deterministic");
        assert_eq!(&m4a[4..8], b"ftyp");
        assert_eq!(&m4a[8..12], b"M4A ");
        assert!(m4a.windows(4).any(|window| window == b"isom"));
        assert!(m4a.windows(4).any(|window| window == b"mp42"));
        assert!(m4a.windows(4).any(|window| window == b"moov"));
        assert!(m4a.windows(4).any(|window| window == b"mdat"));
        assert!(m4a.windows(4).any(|window| window == b"trak"));
        assert!(m4a.windows(4).any(|window| window == b"soun"));
        assert!(m4a.windows(4).any(|window| window == b"fLaC"));
        assert!(m4a.windows(4).any(|window| window == b"dfLa"));
        assert!(!m4a.windows(4).any(|window| window == b"stss"));

        let mp4 = encode_flac_mp4(&audio).expect("encode flac mp4");
        let mp4_again = encode_flac_mp4(&audio).expect("encode flac mp4 again");
        assert_eq!(mp4, mp4_again);
        assert_eq!(&mp4[8..12], b"isom");
        assert_eq!(&mp4[16..20], b"isom");
        assert_eq!(&mp4[20..24], b"mp41");
        assert_ne!(m4a, mp4);

        let chain = flac_chain(&m4a);
        let entry_start = chain[6].0;
        let dfla_start = chain[7].0;
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        assert_eq!(read_u16(&m4a, entry_start + 26), 16);
        let expected_entry_rate = match sample_rate {
            192_000 | 96_000 => 48_000,
            176_400 | 88_200 => 44_100,
            rate => rate,
        };
        assert_eq!(read_u32(&m4a, entry_start + 32) >> 16, expected_entry_rate);
        assert_eq!(read_u32(&m4a, dfla_start), 50);
        assert_eq!(&m4a[dfla_start + 4..dfla_start + 8], b"dfLa");
        assert_eq!(&m4a[dfla_start + 8..dfla_start + 12], &[0, 0, 0, 0]);
        assert_eq!(&m4a[dfla_start + 12..dfla_start + 16], &[0x80, 0, 0, 0x22]);

        let decoded = decode_flac_m4a(&m4a).expect("decode flac m4a");
        assert_eq!(decoded, audio);
        let decoded_mp4 = decode_flac_mp4(&mp4).expect("decode flac mp4");
        assert_eq!(decoded_mp4, audio);
        let generic = decode_m4a(&m4a).expect("generic m4a decode");
        assert_eq!(generic, audio);
        let extended = decode_flac_m4a_extended(&m4a).expect("extended m4a decode");
        assert_eq!(extended.sample_rate, sample_rate);
        assert_eq!(extended.channels, channels);
        assert_eq!(extended.bits_per_sample, 16);
        assert_eq!(extended.samples_interleaved_i32.len(), frames * usize::from(channels));
        let extended_mp4 = decode_flac_mp4_extended(&mp4).expect("extended mp4 decode");
        assert_eq!(extended_mp4, extended);

        let info = probe_media(&m4a).expect("probe flac m4a");
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, Some(16));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        let duration_ms = frames as u64 * 1_000 / u64::from(sample_rate);
        assert_eq!(info.audio_duration_ms, Some(duration_ms));
        assert_eq!(info.duration_ms, Some(duration_ms));
        assert_eq!(info.audio_profile, None);
        assert_eq!(info.video_codec, None);
        let info_mp4 = probe_media(&mp4).expect("probe flac mp4");
        assert_eq!(info_mp4, info);
    }
}

#[test]
fn flac_mp4_extended_profiles_roundtrip_and_probe() {
    for (sample_rate, channels, bits, frames) in [
        (8_000u32, 1u16, 8u8, 250usize),
        (44_100, 2, 16, 900),
        (48_000, 3, 24, 600),
        (48_000, 1, 32, 400),
        (192_000, 2, 24, 500),
        (44_100, 8, 16, 160),
    ] {
        let audio = extended_tone(sample_rate, channels, bits, frames);
        let m4a = encode_flac_m4a_extended(&audio).expect("extended m4a encode");
        let repeated = encode_flac_m4a_extended(&audio).expect("extended m4a encode again");
        assert_eq!(m4a, repeated);
        let mp4 = encode_flac_mp4_extended(&audio).expect("extended mp4 encode");
        assert_eq!(&m4a[8..12], b"M4A ");
        assert_eq!(&mp4[8..12], b"isom");

        let chain = flac_chain(&m4a);
        let entry_start = chain[6].0;
        let entry_rate = read_u32(&m4a, entry_start + 32) >> 16;
        let expected_entry_rate = match sample_rate {
            192_000 => 48_000,
            96_000 => 48_000,
            176_400 => 44_100,
            88_200 => 44_100,
            rate => rate,
        };
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        assert_eq!(read_u16(&m4a, entry_start + 26), u16::from(bits));
        assert_eq!(entry_rate, expected_entry_rate);

        let decoded = decode_flac_m4a_extended(&m4a).expect("extended m4a decode");
        assert_eq!(decoded, audio);
        let decoded_mp4 = decode_flac_mp4_extended(&mp4).expect("extended mp4 decode");
        assert_eq!(decoded_mp4, audio);
        let info = probe_media(&m4a).expect("extended probe");
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(info.audio_bits_per_sample, Some(bits));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        assert_eq!(
            info.audio_duration_ms,
            Some(frames as u64 * 1_000 / u64::from(sample_rate))
        );

        let wrapper_profile = bits == 16 && channels <= 2 && sample_rate <= 96_000;
        if wrapper_profile {
            let wrapper = decode_flac_m4a(&m4a).expect("wrapper decode");
            assert_eq!(wrapper.sample_rate(), sample_rate);
            assert_eq!(wrapper.channels(), channels);
            assert_eq!(
                wrapper.samples().len(),
                frames * usize::from(channels)
            );
        } else {
            assert_eq!(decode_flac_m4a(&m4a).unwrap_err().code(), "unsupported");
            assert_eq!(decode_m4a(&m4a).unwrap_err().code(), "unsupported");
        }
    }
}

#[test]
fn flac_mp4_accepts_standard_external_variations() {
    let audio = tone_audio(48_000, 2, 4_800);
    let bytes = encode_flac_m4a(&audio).expect("encode");
    let body = dfla_body_with_codec_header(&bytes);
    assert_eq!(body.len(), 42);
    let streaminfo_block = &body[4..42];
    assert_eq!(streaminfo_block[0], 0x80);
    assert_eq!(&streaminfo_block[1..4], &[0, 0, 0x22]);

    // Additional PADDING metadata block after STREAMINFO (last flag moves).
    let mut metadata = Vec::new();
    metadata.push(0x00);
    metadata.extend_from_slice(&[0x00, 0x00, 0x22]);
    metadata.extend_from_slice(&body[8..42]);
    metadata.push(0x81);
    metadata.extend_from_slice(&[0x00, 0x00, 0x08]);
    metadata.extend_from_slice(&[0u8; 8]);
    let mut new_body = vec![0u8; 4];
    new_body.extend_from_slice(&metadata);
    let variant = rebuild_with_dfla_body(&bytes, &new_body);
    assert_eq!(probe_media(&variant).expect("probe padding variant").audio_codec.as_deref(), Some("flac"));
    assert_eq!(decode_flac_m4a(&variant).expect("decode padding variant"), audio);
    assert_eq!(
        decode_flac_m4a_extended(&variant).expect("extended padding variant").bits_per_sample,
        16
    );

    // Optional leading fLaC marker tolerated inside dfLa.
    let mut marked_body = vec![0u8; 4];
    marked_body.extend_from_slice(b"fLaC");
    marked_body.extend_from_slice(&body[4..]);
    let marked = rebuild_with_dfla_body(&bytes, &marked_body);
    assert_eq!(decode_flac_m4a(&marked).expect("decode fLaC-marked dfLa"), audio);
    assert_eq!(probe_media(&marked).expect("probe fLaC-marked dfLa").audio_sample_frames, Some(4_800));

    // Multiple metadata blocks (VORBIS_COMMENT with vendor/comment count 0) succeed.
    let mut multi = Vec::new();
    multi.push(0x00);
    multi.extend_from_slice(&[0x00, 0x00, 0x22]);
    multi.extend_from_slice(&body[8..42]);
    let comment = [0u8; 8];
    multi.push(0x84);
    multi.extend_from_slice(&[0x00, 0x00, 0x08]);
    multi.extend_from_slice(&comment);
    let mut multi_body = vec![0u8; 4];
    multi_body.extend_from_slice(&multi);
    let commented = rebuild_with_dfla_body(&bytes, &multi_body);
    assert_eq!(decode_flac_m4a(&commented).expect("decode vorbis comment variant"), audio);
}

#[test]
fn flac_mp4_rejects_malformed_dfLa_streaminfo_entries_and_frames() {
    let audio = tone_audio(48_000, 2, 4_800);
    let good = encode_flac_m4a(&audio).expect("encode");
    let chain = flac_chain(&good);
    let (_, _) = chain[0];
    let entry_start = chain[6].0;
    let dfla_start = chain[7].0;
    let (moov_start, _) = chain[0];
    let (stbl_start, stbl_end) = chain[4];
    let (stsz_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stsz");
    let (stco_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stco");
    let (mdat_start, mdat_end) = box_span(&good, 0, good.len(), b"mdat");
    let body = dfla_body_with_codec_header(&good);
    assert_eq!(moov_start, mdat_end);

    // dfLa version/flags errors.
    let mut bad = good.clone();
    bad[dfla_start + 8] = 1;
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[dfla_start + 9] = 1;
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");

    // Missing last-metadata-block flag, invalid block order/length/type.
    let mut bad = good.clone();
    bad[dfla_start + 12] &= 0x7f;
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[dfla_start + 12] = 0x84;
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[dfla_start + 15] = 33;
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[dfla_start + 16 + 10..dfla_start + 16 + 18].fill(0);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");

    // Invalid STREAMINFO blocks via rebuild: type 127, trailing bytes, duplicate STREAMINFO.
    let mut type127 = vec![0u8; 4];
    type127.extend_from_slice(&body[4..42]);
    type127[4] = 0x00;
    type127.push(0x80 | 127);
    type127.extend_from_slice(&[0, 0, 0]);
    assert_eq!(probe_media(&rebuild_with_dfla_body(&good, &type127)).unwrap_err().code(), "decode");
    let mut trailing = vec![0u8; 4];
    trailing.extend_from_slice(&body[4..]);
    trailing.push(0);
    assert_eq!(decode_flac_m4a(&rebuild_with_dfla_body(&good, &trailing)).unwrap_err().code(), "decode");
    let mut duplicate = vec![0u8; 4];
    duplicate.extend_from_slice(&body[4..42]);
    duplicate[4] = 0x00;
    duplicate.extend_from_slice(&body[4..42]);
    assert_eq!(decode_flac_m4a(&rebuild_with_dfla_body(&good, &duplicate)).unwrap_err().code(), "decode");
    let empty_body = vec![0u8; 4];
    assert_eq!(decode_flac_m4a(&rebuild_with_dfla_body(&good, &empty_body)).unwrap_err().code(), "decode");
    let mut missing = good.clone();
    missing[dfla_start + 4..dfla_start + 8].copy_from_slice(b"dfLX");
    assert_eq!(probe_media(&missing).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&missing).unwrap_err().code(), "decode");

    // Sample entry type/field validation and unsupported encrypted entry.
    let mut bad = good.clone();
    bad[entry_start + 4..entry_start + 8].copy_from_slice(b"enca");
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_flac_m4a_extended(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[entry_start + 24..entry_start + 26].copy_from_slice(&3u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 26..entry_start + 28].copy_from_slice(&24u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 32..entry_start + 36].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");

    // Frame sync/CRC corruption and truncation.
    let mut bad = good.clone();
    bad[mdat_start + 8] = 0;
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[mdat_end - 1] ^= 0xff;
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(probe_media(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&good[..40]).unwrap_err().code(), "decode");

    // Sample count and chunk offset bounds.
    let mut bad = good.clone();
    write_u32(&mut bad, stsz_start + 16, 1_000_001);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_flac_m4a_extended(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    write_u32(&mut bad, stco_start + 16, u32::try_from(good.len() + 16).unwrap());
    assert_eq!(decode_flac_m4a(&bad).unwrap_err().code(), "decode");

    // Metadata block count limit (>4096 blocks).
    let mut many = vec![0u8; 4];
    many.extend_from_slice(&body[4..42]);
    many[4] = 0x00; // STREAMINFO, last flag clear
    for _ in 0..4096 {
        many.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]); // PADDING, last flag clear
    }
    let last = many.len() - 4;
    many[last] = 0x81;
    let too_many = rebuild_with_dfla_body(&good, &many);
    assert_eq!(probe_media(&too_many).unwrap_err().code(), "unsupported");
    assert_eq!(decode_flac_m4a(&too_many).unwrap_err().code(), "unsupported");

    // Extra dfLa box in the sample entry is rejected.
    let chain = flac_chain(&good);
    let (entry_start, entry_end) = chain[6];
    let (dfla_start, _) = chain[7];
    let entry_payload = &good[entry_start + 8..entry_end];
    let dfla_box = &good[dfla_start..dfla_start + 50];
    let mut new_entry_payload = Vec::new();
    new_entry_payload.extend_from_slice(&entry_payload[..28]);
    new_entry_payload.extend_from_slice(dfla_box);
    new_entry_payload.extend_from_slice(dfla_box);
    let new_entry = make_box(b"fLaC", &new_entry_payload);
    let mut replacement = Vec::new();
    // Rebuild ancestors from entry upward (entry is chain[6]; stsd is chain[5]).
    let mut current = new_entry;
    let mut cur_start = entry_start;
    let mut cur_end = entry_end;
    for &(parent_start, parent_end) in chain[..6].iter().rev() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&good[parent_start + 8..cur_start]);
        payload.extend_from_slice(&current);
        payload.extend_from_slice(&good[cur_end..parent_end]);
        let key: [u8; 4] = good[parent_start + 4..parent_start + 8].try_into().unwrap();
        current = make_box(&key, &payload);
        cur_start = parent_start;
        cur_end = parent_end;
    }
    let (moov_start, moov_end) = chain[0];
    replacement.extend_from_slice(&good[..moov_start]);
    replacement.extend_from_slice(&current);
    replacement.extend_from_slice(&good[moov_end..]);
    assert_eq!(probe_media(&replacement).unwrap_err().code(), "decode");
    assert_eq!(decode_flac_m4a(&replacement).unwrap_err().code(), "decode");
}

#[test]
fn flac_mp4_rejects_invalid_inputs_and_preserves_existing_mp4_codecs() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).expect("empty buffer");
    assert_eq!(encode_flac_m4a(&empty).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_flac_mp4(&empty).unwrap_err().code(), "invalid_frame");
    let three_channels = AudioBuffer::new(44_100, 3, vec![0; 3 * 40]).expect("3ch buffer");
    assert_eq!(
        encode_flac_m4a(&three_channels).unwrap_err().code(),
        "unsupported"
    );
    let high_rate = AudioBuffer::new(192_000, 1, vec![0; 400]).expect("high-rate buffer");
    assert_eq!(encode_flac_m4a(&high_rate).unwrap_err().code(), "unsupported");
    let mut bad_format = extended_tone(44_100, 1, 16, 100);
    bad_format.bits_per_sample = 12;
    assert_eq!(
        encode_flac_m4a_extended(&bad_format).unwrap_err().code(),
        "unsupported"
    );
    let empty_extended = FlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: Vec::new(),
    };
    assert_eq!(
        encode_flac_m4a_extended(&empty_extended).unwrap_err().code(),
        "invalid_frame"
    );
    let mut ragged = extended_tone(44_100, 2, 16, 100);
    ragged.samples_interleaved_i32.pop();
    assert_eq!(
        encode_flac_m4a_extended(&ragged).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        decode_flac_m4a(b"not an mp4 stream").unwrap_err().code(),
        "decode"
    );
    assert_eq!(
        decode_flac_m4a_extended(&[]).unwrap_err().code(),
        "decode"
    );
    assert_eq!(probe_media(b"not a media container").unwrap_err().code(), "unsupported");

    // Existing HE-AAC M4A stays unaffected and is not a FLAC track.
    let tone = tone_audio(48_000, 1, 4_800);
    let heaac = encode_heaac_m4a(&tone, 32).expect("heaac m4a");
    let info = probe_media(&heaac).expect("probe heaac m4a");
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(decode_flac_m4a(&heaac).unwrap_err().code(), "unsupported");
    assert_eq!(
        decode_flac_m4a_extended(&heaac).unwrap_err().code(),
        "unsupported"
    );
    assert!(decode_m4a(&heaac).is_ok());
}
