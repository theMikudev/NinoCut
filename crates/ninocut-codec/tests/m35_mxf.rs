//! M35 codec coverage: MXF (SMPTE ST 377-1) with VC-3 (DNxHD/DNxHR)
//! picture and PCM audio.
//!
//! Covers deterministic OP1a and OP-Atom encode/probe/decode, all encoder
//! profiles, RGBA conversion and alpha handling, odd-raster rules, PCM16
//! audio mux/demux, duration/frame-rate/frame-count reporting, malformed /
//! truncated / trailing / unsupported input rejection, limits, typed errors,
//! and DNx MOV / ProRes regression.

use std::path::PathBuf;

use ninocut_codec::{
    AudioBuffer, ContainerFormat, DnxProfile, Frame, MxfPattern, ProResProfile, decode_dnx_mov,
    decode_mxf, decode_mxf_with_audio, decode_prores_mov, encode_dnx_mov, encode_mxf,
    encode_mxf_with_audio, encode_mxf_with_pattern, encode_prores_mov, probe_media,
    probe_media_path, probe_path,
};

fn make_frame(width: u32, height: u32, index: u32, with_alpha: bool) -> Frame {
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
            let alpha = if with_alpha {
                ((x * 7 + y * 5 + index as usize * 11) % 256) as u8
            } else {
                255
            };
            let offset = (y * w + x) * 4;
            rgba[offset] = r;
            rgba[offset + 1] = g;
            rgba[offset + 2] = b;
            rgba[offset + 3] = alpha;
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn rgb_channels() -> [usize; 3] {
    [0, 1, 2]
}

fn channel_mae(actual: &Frame, expected: &Frame, channels: &[usize]) -> f64 {
    assert_eq!(actual.width(), expected.width());
    assert_eq!(actual.height(), expected.height());
    let mut sum = 0u64;
    let mut count = 0u64;
    for (a, b) in actual
        .rgba()
        .chunks_exact(4)
        .zip(expected.rgba().chunks_exact(4))
    {
        for &channel in channels {
            sum += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    sum as f64 / count as f64
}

fn unique_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m35-mxf-{}-{label}.mxf",
        std::process::id()
    ))
}

fn tone_audio(sample_rate: u32, channels: u16, frames: usize) -> AudioBuffer {
    let samples: Vec<i16> = (0..frames * usize::from(channels))
        .map(|index| {
            let value = ((index as f32 * 0.05).sin() * 10_000.0) as i32
                + ((index as i32 * 29) % 173)
                - 86;
            value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
        })
        .collect();
    AudioBuffer::new(sample_rate, channels, samples).unwrap()
}

struct Klv {
    start: usize,
    key: [u8; 16],
    value_start: usize,
    end: usize,
}

fn klv_list(bytes: &[u8]) -> Vec<Klv> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 17 <= bytes.len() {
        let key: [u8; 16] = bytes[pos..pos + 16].try_into().unwrap();
        let first = bytes[pos + 16];
        let (len, header_len) = if first < 0x80 {
            (usize::from(first), 1usize)
        } else {
            let count = usize::from(first & 0x7F);
            assert!(count > 0 && count <= 8 && pos + 17 + count <= bytes.len());
            let mut value = 0usize;
            for &byte in &bytes[pos + 17..pos + 17 + count] {
                value = (value << 8) | usize::from(byte);
            }
            (value, 1 + count)
        };
        let value_start = pos + 16 + header_len;
        let end = value_start + len;
        assert!(end <= bytes.len(), "KLV at {pos} extends past input");
        out.push(Klv {
            start: pos,
            key,
            value_start,
            end,
        });
        pos = end;
    }
    assert_eq!(pos, bytes.len(), "KLV chain must cover the whole file");
    out
}

fn is_picture_element(key: &[u8; 16]) -> bool {
    key[8..12] == [0x0D, 0x01, 0x03, 0x01] && key[12] == 0x15
}

fn picture_elements(bytes: &[u8]) -> Vec<Klv> {
    klv_list(bytes)
        .into_iter()
        .filter(|klv| is_picture_element(&klv.key))
        .collect()
}

/// Replace the VC-3 picture coding label with ProRes and make the first
/// essence bytes unrecognizable to the codec sniffer so the descriptor label
/// decides the track codec.
fn make_picture_unsupported(valid: &[u8]) -> Vec<u8> {
    let mut bytes = valid.to_vec();
    let coding = [
        0x06, 0x0E, 0x2B, 0x34, 0x04, 0x01, 0x01, 0x0A, 0x04, 0x01, 0x02, 0x02, 0x71,
    ];
    let mut replaced = 0usize;
    let mut index = 0usize;
    while index + 16 <= bytes.len() {
        if bytes[index..index + coding.len()] == coding {
            bytes[index + 12] = 0x03;
            bytes[index + 13] = 0x06;
            replaced += 1;
            index += 16;
        } else {
            index += 1;
        }
    }
    assert!(replaced > 0, "picture coding label not found");
    let pictures = picture_elements(valid);
    let first = &pictures[0];
    for byte in &mut bytes[first.value_start..first.value_start + 4] {
        *byte = 0;
    }
    bytes
}

/// Patch every WAVE_DESCRIPTOR channel count (header and footer metadata) to
/// 9 so the sound descriptor is unsupported.
fn make_sound_unsupported(valid: &[u8]) -> Vec<u8> {
    let mut bytes = valid.to_vec();
    let descriptor_key: [u8; 16] = [
        0x06, 0x0E, 0x2B, 0x34, 0x02, 0x53, 0x01, 0x01, 0x0D, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x48, 0x00,
    ];
    let klvs = klv_list(valid);
    let mut patched = 0usize;
    for descriptor in klvs.iter().filter(|klv| klv.key == descriptor_key) {
        let mut found = false;
        let mut pos = descriptor.value_start;
        while pos + 4 <= descriptor.end {
            let tag = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
            let len = usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
            let value_start = pos + 4;
            let value_end = value_start + len;
            assert!(value_end <= descriptor.end, "descriptor property overruns set");
            if tag == 0x3D07 && len > 0 {
                for byte in &mut bytes[value_start..value_end] {
                    *byte = 0;
                }
                bytes[value_end - 1] = 9;
                found = true;
            }
            pos = value_end;
        }
        assert!(found, "CHANNEL_COUNT property not found");
        patched += 1;
    }
    assert!(patched > 0, "WAVE_DESCRIPTOR set not found");
    bytes
}

#[test]
fn mxf_op1a_multi_frame_roundtrip_probe_and_determinism() {
    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(32, 24, index, false))
        .collect();
    let bytes = encode_mxf(&frames, 24, 1, DnxProfile::Hq).unwrap();
    assert_eq!(&bytes[..4], &[0x06, 0x0E, 0x2B, 0x34]);
    assert!(klv_list(&bytes).len() > 4);

    let again = encode_mxf(&frames, 24, 1, DnxProfile::Hq).unwrap();
    assert_eq!(bytes, again, "MXF encoding must be deterministic");

    let decoded = decode_mxf(&bytes).unwrap();
    let (decoded_with_audio, audio) = decode_mxf_with_audio(&bytes).unwrap();
    assert!(audio.is_none());
    assert_eq!(decoded_with_audio, decoded);
    assert_eq!(decoded.len(), frames.len());
    for (index, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width(), frame.height()), (32, 24));
        assert_eq!(
            frame.rgba().chunks_exact(4).map(|pixel| pixel[3]).min(),
            Some(255)
        );
        let mae = channel_mae(frame, &frames[index], &rgb_channels());
        assert!(mae < 20.0, "MXF frame {index} RGB MAE {mae} is too high");
    }
    // Frames must stay in presentation (stored) order, not be identical.
    assert_ne!(decoded[0], decoded[1]);
    assert_ne!(decoded[1], decoded[2]);
    assert_eq!(decode_mxf(&bytes).unwrap(), decoded);

    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Mxf);
    assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
    assert_eq!((info.width, info.height), (Some(32), Some(24)));
    assert_eq!(info.frame_rate, Some((24, 1)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(info.duration_ms, Some(125));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let path = unique_path("roundtrip");
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Mxf);
    assert_eq!(
        probe_media_path(&path).unwrap().container,
        ContainerFormat::Mxf
    );
    let _ = std::fs::remove_file(&path);

    // Fractional frame rates are reduced and reported rationally.
    let ntsc = encode_mxf(&frames, 30_000, 1_001, DnxProfile::Hq).unwrap();
    let info = probe_media(&ntsc).unwrap();
    assert_eq!(info.frame_rate, Some((30_000, 1_001)));
    assert_eq!(info.frame_count, Some(3));
    assert_eq!(decode_mxf(&ntsc).unwrap().len(), 3);
}

#[test]
fn mxf_profiles_alias_op_atom_alpha_and_raster_rules() {
    for (alias, expected) in [
        ("lb", DnxProfile::Lb),
        ("DNxHR LB", DnxProfile::Lb),
        ("1274", DnxProfile::Lb),
        ("sq", DnxProfile::Sq),
        ("dnxhr-sq", DnxProfile::Sq),
        ("hq", DnxProfile::Hq),
        ("DNxHR HQ", DnxProfile::Hq),
        ("hqx", DnxProfile::Hqx),
        ("DNxHR HQX", DnxProfile::Hqx),
        ("444", DnxProfile::R444),
        ("dnxhr444", DnxProfile::R444),
        ("r444", DnxProfile::R444),
    ] {
        assert_eq!(DnxProfile::from_name(alias).unwrap(), expected, "{alias}");
    }
    assert_eq!(MxfPattern::Op1a.name(), "op1a");
    assert_eq!(MxfPattern::OpAtom.name(), "op-atom");

    for profile in DnxProfile::ALL {
        let frame = make_frame(16, 16, 7, true);
        let bytes = encode_mxf(std::slice::from_ref(&frame), 30, 1, profile).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Mxf);
        assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(1));
        assert_eq!(info.duration_ms, Some(33));
        let decoded = decode_mxf(&bytes).unwrap();
        assert_eq!(decoded.len(), 1);
        assert!(
            decoded[0].rgba().chunks_exact(4).all(|pixel| pixel[3] == 255),
            "alpha must be ignored and output opaque for {profile:?}"
        );
        let mae = channel_mae(&decoded[0], &frame, &rgb_channels());
        let limit = match profile {
            DnxProfile::Lb => 30.0,
            DnxProfile::Sq => 25.0,
            _ => 20.0,
        };
        assert!(mae < limit, "MXF {profile:?} RGB MAE {mae} is too high");

        // OP-Atom writes a deterministic single clip-wrapped picture track.
        let atom = encode_mxf_with_pattern(
            std::slice::from_ref(&frame),
            30,
            1,
            profile,
            None,
            MxfPattern::OpAtom,
        )
        .unwrap();
        let atom_again = encode_mxf_with_pattern(
            std::slice::from_ref(&frame),
            30,
            1,
            profile,
            None,
            MxfPattern::OpAtom,
        )
        .unwrap();
        assert_eq!(atom, atom_again, "OP-Atom MXF must be deterministic");
        assert_ne!(atom, bytes);
        let atom_info = probe_media(&atom).unwrap();
        assert_eq!(atom_info.container, ContainerFormat::Mxf);
        assert_eq!(atom_info.video_codec.as_deref(), Some("dnxhr"));
        assert_eq!(atom_info.frame_rate, Some((30, 1)));
        assert_eq!(atom_info.frame_count, Some(1));
        let atom_decoded = decode_mxf(&atom).unwrap();
        assert_eq!(atom_decoded.len(), 1);
        let atom_mae = channel_mae(&atom_decoded[0], &frame, &rgb_channels());
        assert!(atom_mae < limit, "OP-Atom {profile:?} MAE {atom_mae} too high");
    }

    // Multi-frame OP-Atom clip-wrapped roundtrip.
    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(16, 16, index, false))
        .collect();
    let atom = encode_mxf_with_pattern(&frames, 24, 1, DnxProfile::Hq, None, MxfPattern::OpAtom)
        .unwrap();
    let atom_info = probe_media(&atom).unwrap();
    assert_eq!(atom_info.frame_count, Some(3));
    assert_eq!(atom_info.frame_rate, Some((24, 1)));
    assert_eq!(atom_info.duration_ms, Some(125));
    let atom_decoded = decode_mxf(&atom).unwrap();
    assert_eq!(atom_decoded.len(), 3);
    for (index, decoded) in atom_decoded.iter().enumerate() {
        let mae = channel_mae(decoded, &frames[index], &rgb_channels());
        assert!(mae < 20.0, "OP-Atom frame {index} MAE {mae} too high");
    }

    let odd = vec![make_frame(17, 13, 0, false)];
    for profile in [
        DnxProfile::Lb,
        DnxProfile::Sq,
        DnxProfile::Hq,
        DnxProfile::Hqx,
    ] {
        let error = encode_mxf(&odd, 30, 1, profile).unwrap_err();
        assert_eq!(error.code(), "unsupported");
        assert!(
            error.to_string().contains("requires an even width"),
            "unexpected odd-width error: {error}"
        );
    }
    let bytes = encode_mxf(&odd, 30, 1, DnxProfile::R444).unwrap();
    let decoded = decode_mxf(&bytes).unwrap();
    assert_eq!((decoded[0].width(), decoded[0].height()), (17, 13));
    let info = probe_media(&bytes).unwrap();
    assert_eq!((info.width, info.height), (Some(17), Some(13)));

    let wide = Frame::new(16_386, 2, vec![0u8; 16_386 * 2 * 4]).unwrap();
    let error = encode_mxf(std::slice::from_ref(&wide), 30, 1, DnxProfile::Hq).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("16384"));

    let tiny = make_frame(2, 2, 0, false);
    let many = vec![tiny; 100_001];
    let error = encode_mxf(&many, 30, 1, DnxProfile::Hq).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("100000"));

    let frame = vec![make_frame(16, 16, 0, false)];
    assert_eq!(
        encode_mxf(&[], 30, 1, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_mxf(&frame, 0, 1, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    assert_eq!(
        encode_mxf(&frame, 30, 0, DnxProfile::Hq).unwrap_err().code(),
        "invalid_frame"
    );
    let mismatched = vec![
        make_frame(16, 16, 0, false),
        make_frame(16, 8, 1, false),
    ];
    assert_eq!(
        encode_mxf(&mismatched, 30, 1, DnxProfile::Hq)
            .unwrap_err()
            .code(),
        "invalid_frame"
    );
}

#[test]
fn mxf_audio_track_roundtrip_metadata_and_limits() {
    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(16, 16, index, false))
        .collect();
    let cases: [(u32, u16); 5] = [
        (8_000, 1),
        (44_100, 1),
        (48_000, 2),
        (96_000, 2),
        (192_000, 1),
    ];
    for (sample_rate, channels) in cases {
        // 3 frames at 24 fps = 125 ms; the OP1a writer allocates
        // floor(frames * sample_rate / fps) sample frames.
        let expected_frames = (3usize * sample_rate as usize) / 24;
        let audio = tone_audio(sample_rate, channels, expected_frames);
        let bytes = encode_mxf_with_audio(
            &frames,
            24,
            1,
            DnxProfile::Hqx,
            Some(&audio),
        )
        .unwrap();
        let again = encode_mxf_with_audio(
            &frames,
            24,
            1,
            DnxProfile::Hqx,
            Some(&audio),
        )
        .unwrap();
        assert_eq!(bytes, again, "MXF audio mux must be deterministic");

        let (decoded_frames, decoded_audio) = decode_mxf_with_audio(&bytes).unwrap();
        assert_eq!(decoded_frames.len(), frames.len());
        assert_eq!(decoded_audio.as_ref(), Some(&audio));
        assert_eq!(decode_mxf(&bytes).unwrap().len(), frames.len());

        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Mxf);
        assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, Some(16));
        assert_eq!(info.audio_sample_frames, Some(expected_frames as u64));
        let audio_ms = (expected_frames as u64 * 1_000 + u64::from(sample_rate) / 2)
            / u64::from(sample_rate);
        assert_eq!(info.audio_duration_ms, Some(audio_ms));
        assert_eq!(info.duration_ms, Some(125));
    }

    // OP-Atom is video-only.
    let audio = tone_audio(48_000, 2, 6_000);
    let error = encode_mxf_with_pattern(
        &frames,
        24,
        1,
        DnxProfile::Hq,
        Some(&audio),
        MxfPattern::OpAtom,
    )
    .unwrap_err();
    assert_eq!(error.code(), "encode");

    let too_slow = AudioBuffer::new(4_000, 1, vec![0; 16]).unwrap();
    let error = encode_mxf_with_audio(&frames, 30, 1, DnxProfile::Hq, Some(&too_slow))
        .unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("sample rate"), "{error}");

    let too_fast = AudioBuffer::new(384_000, 1, vec![0; 16]).unwrap();
    let error = encode_mxf_with_audio(&frames, 30, 1, DnxProfile::Hq, Some(&too_fast))
        .unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("sample rate"), "{error}");

    let empty = AudioBuffer::new(44_100, 1, Vec::new()).unwrap();
    let error = encode_mxf_with_audio(&frames, 30, 1, DnxProfile::Hq, Some(&empty))
        .unwrap_err();
    assert_eq!(error.code(), "encode");
}

#[test]
fn mxf_rejects_malformed_truncated_trailing_unsupported_and_frame_count_errors() {
    for bad in [&b""[..], &b"not an mxf"[..], &[0u8; 64][..]] {
        let error = decode_mxf(bad).unwrap_err();
        assert_eq!(error.code(), "decode");
        // Unrecognized bytes stay on the existing probe classification
        // contract (Unsupported), while the MXF decoder reports Decode.
        assert_eq!(probe_media(bad).unwrap_err().code(), "unsupported");
    }

    let frames_for_truncation: Vec<Frame> = (0..3)
        .map(|index| make_frame(16, 16, index, false))
        .collect();
    let valid_for_truncation =
        encode_mxf(&frames_for_truncation, 30, 1, DnxProfile::Hq).unwrap();
    assert_eq!(
        probe_media(&valid_for_truncation[..valid_for_truncation.len() / 2])
            .unwrap_err()
            .code(),
        "decode"
    );

    let frames: Vec<Frame> = (0..3)
        .map(|index| make_frame(16, 16, index, false))
        .collect();
    let valid = encode_mxf(&frames, 30, 1, DnxProfile::Hq).unwrap();

    let error = decode_mxf(&valid[..valid.len() / 2]).unwrap_err();
    assert_eq!(error.code(), "decode");

    let mut junk = valid.clone();
    junk.extend_from_slice(&[1, 2, 3]);
    let error = decode_mxf(&junk).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("trailing"),
        "unexpected trailing error: {error}"
    );

    // Corrupting a KLV key breaks the KLV chain.
    let mut corrupt_key = valid.clone();
    let klvs = klv_list(&valid);
    let metadata_klv = klvs
        .iter()
        .find(|klv| klv.key[4..8] == [0x02, 0x53, 0x01, 0x01])
        .expect("header metadata KLV");
    corrupt_key[metadata_klv.start] = 0x00;
    assert_eq!(decode_mxf(&corrupt_key).unwrap_err().code(), "decode");

    // Corrupting the first VC-3 sample data fails decode.
    let mut corrupt_sample = valid.clone();
    let mut pictures = picture_elements(&valid);
    assert!(pictures.len() >= 3);
    let first_picture = pictures.remove(0);
    for byte in &mut corrupt_sample[first_picture.value_start..first_picture.value_start + 4] {
        *byte = 0;
    }
    let error = decode_mxf(&corrupt_sample).unwrap_err();
    assert_eq!(error.code(), "decode");

    // A duplicate picture KLV is a repeated/extra frame against the declared
    // duration.
    let pictures = picture_elements(&valid);
    let last_picture = pictures.last().unwrap();
    let mut extra = valid[..last_picture.end].to_vec();
    extra.extend_from_slice(&valid[last_picture.start..last_picture.end]);
    extra.extend_from_slice(&valid[last_picture.end..]);
    let error = decode_mxf(&extra).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("extra or repeated"),
        "unexpected extra-frame error: {error}"
    );
    assert_eq!(probe_media(&extra).unwrap_err().code(), "decode");

    // Removing a picture KLV makes the stream missing a declared frame.
    let mut missing = valid[..last_picture.start].to_vec();
    missing.extend_from_slice(&valid[last_picture.end..]);
    let error = decode_mxf(&missing).unwrap_err();
    assert_eq!(error.code(), "decode");
    assert!(
        error.to_string().contains("missing"),
        "unexpected missing-frame error: {error}"
    );
    assert_eq!(probe_media(&missing).unwrap_err().code(), "decode");

    // Unsupported picture essence (ProRes descriptor label, non-VC-3 bytes).
    let unsupported_picture = make_picture_unsupported(&valid);
    let error = decode_mxf(&unsupported_picture).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("VC-3"), "{error}");
    assert_eq!(
        probe_media(&unsupported_picture).unwrap_err().code(),
        "unsupported"
    );

    // Unsupported sound descriptor (9 channels).
    let audio = tone_audio(48_000, 2, 4_000);
    let with_audio =
        encode_mxf_with_audio(&frames, 30, 1, DnxProfile::Hq, Some(&audio)).unwrap();
    let unsupported_sound = make_sound_unsupported(&with_audio);
    let error = decode_mxf_with_audio(&unsupported_sound).unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(error.to_string().contains("channels"), "{error}");
    assert_eq!(
        probe_media(&unsupported_sound).unwrap_err().code(),
        "unsupported"
    );
}

#[test]
fn dnx_mov_and_prores_mov_regression_still_decode() {
    let frames = vec![make_frame(16, 16, 0, false)];
    let dnx = encode_dnx_mov(&frames, 30, 1, DnxProfile::Hq).unwrap();
    let info = probe_media(&dnx).unwrap();
    assert_eq!(info.container, ContainerFormat::Dnx);
    assert_eq!(info.video_codec.as_deref(), Some("dnxhr"));
    assert_eq!(decode_dnx_mov(&dnx).unwrap().len(), 1);

    let prores = encode_prores_mov(&frames, 30, 1, ProResProfile::Hq).unwrap();
    let info = probe_media(&prores).unwrap();
    assert_eq!(info.container, ContainerFormat::ProRes);
    assert_eq!(info.video_codec.as_deref(), Some("prores"));
    assert_eq!(decode_prores_mov(&prores).unwrap().len(), 1);
}
