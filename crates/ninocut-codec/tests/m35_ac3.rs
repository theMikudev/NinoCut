//! M35 codec coverage: raw AC-3 / E-AC-3 decode-only v1 (fixture decode
//! determinism, probe/media classification, layouts/rates, malformed/
//! truncated/wrong-family/unsupported typed errors, and limits).

use ninocut_codec::{
    CodecError, ContainerFormat, MAX_AC3_CODED_BYTES, MAX_AC3_FRAMES, MAX_AC3_PCM_SAMPLES,
    decode_ac3, decode_eac3, probe_media, probe_media_path, probe_path,
};

const AC3: &[u8] = include_bytes!("fixtures/tone.ac3");
const EAC3: &[u8] = include_bytes!("fixtures/tone.ec3");

fn channel_rms(samples: &[i16], channels: usize, channel: usize) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for frame in samples.chunks_exact(channels) {
        let value = f64::from(frame[channel]) / 32_768.0;
        sum += value * value;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt()
    }
}

fn unique_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-codec-m35-ac3-{tag}-{}-{}.bin",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "-")
    ))
}

struct BitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
        }
    }

    fn push(&mut self, value: u32, bits: usize) {
        for shift in (0..bits).rev() {
            let bit = (value >> shift) & 1;
            let byte_index = self.bit_len / 8;
            if byte_index == self.bytes.len() {
                self.bytes.push(0);
            }
            if bit != 0 {
                self.bytes[byte_index] |= 1 << (7 - (self.bit_len % 8));
            }
            self.bit_len += 1;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_len % 8 != 0 {
            self.bytes.resize((self.bit_len + 7) / 8, 0);
        }
        self.bytes
    }
}

/// Build an E-AC-3 syncframe header (then zero padding) with the requested
/// syncinfo/bsi fields. For `fscod == 3`, `second` is `fscod2`; otherwise it
/// is `numblkscod`.
fn eac3_raw(
    strmtyp: u8,
    substreamid: u8,
    words: u32,
    fscod: u8,
    second: u8,
    acmod: u8,
    lfeon: bool,
    bsid: u8,
) -> Vec<u8> {
    assert!(words >= 1);
    let mut writer = BitWriter::new();
    writer.push(0x0B77, 16);
    writer.push(u32::from(strmtyp), 2);
    writer.push(u32::from(substreamid), 3);
    writer.push(words - 1, 11);
    writer.push(u32::from(fscod), 2);
    writer.push(u32::from(second), 2);
    writer.push(u32::from(acmod), 3);
    writer.push(u32::from(lfeon), 1);
    writer.push(u32::from(bsid), 5);
    writer.push(0, 5);
    let mut bytes = writer.finish();
    if bytes.len() < 8 {
        bytes.resize(8, 0);
    }
    bytes
}

fn sync_with_bsid(bsid: u8) -> Vec<u8> {
    let mut bytes = vec![0u8; 16];
    bytes[0] = 0x0B;
    bytes[1] = 0x77;
    bytes[4] = 0x14;
    bytes[5] = bsid << 3;
    bytes
}

#[test]
fn ac3_fixture_decodes_deterministically_and_probes() {
    assert_eq!(AC3.len(), 3072);
    assert_eq!(&AC3[0..2], &[0x0B, 0x77]);
    let decoded = decode_ac3(AC3).expect("decode AC-3 fixture");
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 2);
    // Four 768-byte syncframes x six 256-sample blocks = 6144 frames/channel.
    assert_eq!(decoded.samples().len(), 6144 * 2);
    let again = decode_ac3(AC3).expect("decode AC-3 fixture again");
    assert_eq!(decoded, again, "AC-3 decoding must be deterministic");
    assert!(
        decoded.samples().iter().any(|sample| sample.abs() > 3_000),
        "fixture must decode to non-silent audio"
    );
    for channel in 0..2 {
        let rms = channel_rms(decoded.samples(), 2, channel);
        assert!(
            (0.03..0.6).contains(&rms),
            "AC-3 channel {channel} RMS {rms} outside expected tone range"
        );
    }
    assert!(
        decoded
            .samples()
            .chunks_exact(2)
            .any(|pair| pair[0] != pair[1]),
        "stereo channels must not decode identically"
    );

    let info = probe_media(AC3).expect("probe AC-3 bytes");
    assert_eq!(info.container, ContainerFormat::Ac3);
    assert!(info.has_audio);
    assert!(!info.has_video);
    assert_eq!(info.audio_codec.as_deref(), Some("ac3"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(6144));
    assert_eq!(info.audio_duration_ms, Some(128));
    assert_eq!(info.duration_ms, Some(128));

    let path = unique_path("ac3");
    std::fs::write(&path, AC3).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Ac3);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Ac3);
    assert_eq!(path_info.audio_codec.as_deref(), Some("ac3"));
    assert_eq!(path_info.audio_sample_frames, Some(6144));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn eac3_fixture_decodes_deterministically_and_probes() {
    assert_eq!(EAC3.len(), 3072);
    assert_eq!(&EAC3[0..2], &[0x0B, 0x77]);
    let decoded = decode_eac3(EAC3).expect("decode E-AC-3 fixture");
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.samples().len(), 6144 * 2);
    let again = decode_eac3(EAC3).expect("decode E-AC-3 fixture again");
    assert_eq!(decoded, again, "E-AC-3 decoding must be deterministic");
    assert!(decoded.samples().iter().any(|sample| sample.abs() > 3_000));
    for channel in 0..2 {
        let rms = channel_rms(decoded.samples(), 2, channel);
        assert!(
            (0.03..0.6).contains(&rms),
            "E-AC-3 channel {channel} RMS {rms} outside expected tone range"
        );
    }
    assert!(
        decoded
            .samples()
            .chunks_exact(2)
            .any(|pair| pair[0] != pair[1]),
        "stereo channels must not decode identically"
    );

    let info = probe_media(EAC3).expect("probe E-AC-3 bytes");
    assert_eq!(info.container, ContainerFormat::Eac3);
    assert!(info.has_audio);
    assert!(!info.has_video);
    assert_eq!(info.audio_codec.as_deref(), Some("eac3"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(6144));
    assert_eq!(info.audio_duration_ms, Some(128));
    assert_eq!(info.duration_ms, Some(128));

    let path = unique_path("eac3");
    std::fs::write(&path, EAC3).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Eac3);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Eac3);
    assert_eq!(path_info.audio_codec.as_deref(), Some("eac3"));
    assert_eq!(path_info.audio_sample_frames, Some(6144));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn ac3_and_eac3_probe_layouts_rates_and_block_counts() {
    // 5.1 AC-3 header (acmod 3/2 = 7, LFE on): six channels.
    let mut ac3_51 = AC3[..768].to_vec();
    ac3_51[6] = 0xE1;
    let info = probe_media(&ac3_51).unwrap();
    assert_eq!(info.container, ContainerFormat::Ac3);
    assert_eq!(info.audio_channels, Some(6));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_sample_frames, Some(1536));
    assert_eq!(info.duration_ms, Some(32));

    // bsid 9 / 10 reduced sample rates (24 kHz / 12 kHz) via header rewrite.
    for (bsid, rate, duration_ms) in [(9u8, 24_000u32, 256u64), (10, 12_000, 512)] {
        let mut reduced = AC3.to_vec();
        for frame in 0..4 {
            reduced[frame * 768 + 5] = bsid << 3;
        }
        let info = probe_media(&reduced).expect("probe reduced-rate AC-3");
        assert_eq!(info.container, ContainerFormat::Ac3);
        assert_eq!(info.audio_sample_rate, Some(rate));
        assert_eq!(info.audio_channels, Some(2));
        assert_eq!(info.audio_sample_frames, Some(6144));
        assert_eq!(info.duration_ms, Some(duration_ms));
    }

    // 5.1 E-AC-3 header (acmod 7 + LFE = 0x3F in byte 4): six channels.
    let mut eac3_51 = EAC3[..768].to_vec();
    eac3_51[4] = 0x3F;
    let info = probe_media(&eac3_51).unwrap();
    assert_eq!(info.container, ContainerFormat::Eac3);
    assert_eq!(info.audio_channels, Some(6));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_sample_frames, Some(1536));
    assert_eq!(info.duration_ms, Some(32));

    // E-AC-3 block codes 1/2/3/6 blocks per syncframe.
    for (blocks_code, samples_per_frame) in [(0u8, 256u64), (1, 512), (2, 768), (3, 1536)] {
        let frame = eac3_raw(0, 0, 4, 0, blocks_code, 2, false, 16);
        let mut stream = Vec::with_capacity(frame.len() * 4);
        for _ in 0..4 {
            stream.extend_from_slice(&frame);
        }
        let info = probe_media(&stream).expect("probe block-count E-AC-3");
        assert_eq!(info.container, ContainerFormat::Eac3);
        assert_eq!(info.audio_sample_frames, Some(samples_per_frame * 4));
        assert_eq!(info.audio_channels, Some(2));
    }

    // E-AC-3 reduced sample rate fscod 3 / fscod2 0 = 24 kHz.
    let frame = eac3_raw(0, 0, 4, 3, 0, 2, false, 16);
    let mut stream = Vec::with_capacity(frame.len() * 4);
    for _ in 0..4 {
        stream.extend_from_slice(&frame);
    }
    let info = probe_media(&stream).expect("probe reduced-rate E-AC-3");
    assert_eq!(info.audio_sample_rate, Some(24_000));
    assert_eq!(info.audio_sample_frames, Some(6144));
    assert_eq!(info.duration_ms, Some(256));
}

#[test]
fn ac3_and_eac3_reject_malformed_truncated_wrong_family_and_unsupported() {
    assert_eq!(MAX_AC3_CODED_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_AC3_PCM_SAMPLES, 64_000_000);
    assert_eq!(MAX_AC3_FRAMES, 1_000_000);

    // Empty, no sync, and truncated inputs are decode errors.
    for bytes in [&[][..], &b"not an ac3 stream"[..], &AC3[..1], &AC3[..6], &AC3[..7], &AC3[..100], &AC3[..AC3.len() - 1]] {
        assert!(matches!(decode_ac3(bytes), Err(CodecError::Decode(_))), "len {}", bytes.len());
    }
    for bytes in [&[][..], &b"not an eac3 stream"[..], &EAC3[..1], &EAC3[..6], &EAC3[..7], &EAC3[..100], &EAC3[..EAC3.len() - 1]] {
        assert!(matches!(decode_eac3(bytes), Err(CodecError::Decode(_))), "len {}", bytes.len());
    }

    // Trailing partial bytes are rejected.
    let mut trailing = AC3.to_vec();
    trailing.push(0);
    assert!(matches!(decode_ac3(&trailing), Err(CodecError::Decode(_))));
    let mut trailing = EAC3.to_vec();
    trailing.extend_from_slice(&[0u8; 8]);
    assert!(matches!(decode_eac3(&trailing), Err(CodecError::Decode(_))));

    // Wrong bitstream family is a decode error, including mixed streams.
    assert!(matches!(decode_eac3(AC3), Err(CodecError::Decode(_))));
    assert!(matches!(decode_ac3(EAC3), Err(CodecError::Decode(_))));
    let mut mixed = AC3.to_vec();
    mixed.extend_from_slice(EAC3);
    assert!(matches!(decode_ac3(&mixed), Err(CodecError::Decode(_))));
    assert!(matches!(decode_eac3(&mixed), Err(CodecError::Decode(_))));

    // Mid-stream format changes are rejected.
    let mut changed = AC3.to_vec();
    changed[768 + 6] = (changed[768 + 6] & 0x1F) | (1 << 5);
    let error = decode_ac3(&changed).expect_err("format change must fail");
    assert!(matches!(&error, CodecError::Decode(message) if message.contains("changes format")), "{error}");
    let mut changed = EAC3.to_vec();
    changed[768 + 4] = (changed[768 + 4] & !0x0E) | (1 << 1);
    let error = decode_eac3(&changed).expect_err("format change must fail");
    assert!(matches!(&error, CodecError::Decode(message) if message.contains("changes format")), "{error}");

    // Reserved AC-3 header codes are decode errors.
    for header_byte4 in [0xC0u8, 38] {
        let mut bad = AC3.to_vec();
        bad[4] = header_byte4;
        assert!(matches!(decode_ac3(&bad), Err(CodecError::Decode(_))), "byte4 {header_byte4}");
    }

    // Reserved E-AC-3 fscod2 and too-short declared frames are decode errors.
    assert!(matches!(
        decode_eac3(&eac3_raw(0, 0, 4, 3, 3, 2, false, 16)),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_eac3(&eac3_raw(0, 0, 1, 0, 3, 2, false, 16)),
        Err(CodecError::Decode(_))
    ));

    // E-AC-3 with no primary substream is a decode error for decode and probe.
    let secondary_only = eac3_raw(1, 0, 4, 0, 3, 2, false, 16);
    let error = decode_eac3(&secondary_only).expect_err("no primary substream");
    assert!(matches!(&error, CodecError::Decode(message) if message.contains("no primary")), "{error}");
    assert!(matches!(probe_media(&secondary_only), Err(CodecError::Decode(_))));

    // Reserved stream type 3 is a typed unsupported error.
    let reserved = eac3_raw(3, 0, 4, 0, 3, 2, false, 16);
    let error = decode_eac3(&reserved).expect_err("reserved stream type");
    assert!(matches!(&error, CodecError::Unsupported(message) if message.contains("stream type 3")), "{error}");
    assert!(matches!(probe_media(&reserved), Err(CodecError::Unsupported(_))));

    // bsid 0..=7 and >16 are typed unsupported errors for decode and probe.
    for bsid in 0u8..=7 {
        let bytes = sync_with_bsid(bsid);
        assert!(matches!(decode_ac3(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
        assert!(matches!(decode_eac3(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
    }
    for bsid in [17u8, 24, 31] {
        let bytes = sync_with_bsid(bsid);
        assert!(matches!(decode_ac3(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
        assert!(matches!(decode_eac3(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))), "bsid {bsid}");
    }
}

#[test]
fn ac3_and_eac3_probe_enforce_sample_and_frame_limits() {
    // Stereo 6-block E-AC-3 synthetic headers: 1536 samples/channel per
    // 8-byte syncframe = 3072 interleaved samples.
    let frame = eac3_raw(0, 0, 4, 0, 3, 2, false, 16);
    assert_eq!(frame.len(), 8);
    let sample_limit_frames = (MAX_AC3_PCM_SAMPLES as u64 / 3072 + 1) as usize;
    let sample_limit_frames_usize = sample_limit_frames;
    let mut sample_limited = Vec::with_capacity(sample_limit_frames_usize * frame.len());
    for _ in 0..sample_limit_frames_usize {
        sample_limited.extend_from_slice(&frame);
    }
    let error = probe_media(&sample_limited).expect_err("sample limit must fail");
    assert!(
        matches!(&error, CodecError::Unsupported(message) if message.contains("sample limit")),
        "{error}"
    );

    // Dependent E-AC-3 substreams have no decoded PCM, so they let the frame
    // counter reach its limit without tripping the interleaved-sample cap.
    let dependent = eac3_raw(1, 0, 4, 0, 3, 2, false, 16);
    assert_eq!(dependent.len(), frame.len());
    let frame_limited_len = (MAX_AC3_FRAMES + 1) * dependent.len();
    assert!(frame_limited_len <= MAX_AC3_CODED_BYTES);
    let mut frame_limited = Vec::with_capacity(frame_limited_len);
    for _ in 0..=MAX_AC3_FRAMES {
        frame_limited.extend_from_slice(&dependent);
    }
    let error = probe_media(&frame_limited).expect_err("frame limit must fail");
    assert!(
        matches!(&error, CodecError::Unsupported(message) if message.contains("frame count")),
        "{error}"
    );
}
