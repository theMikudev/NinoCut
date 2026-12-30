//! M35 codec coverage: raw WavPack (.wv) decode-only lossless v1 (fixture
//! PCM16 golden decode determinism, probe/media classification, metadata-only
//! blocks, custom sample rates, malformed/truncated/unsupported typed errors,
//! and limits).

use ninocut_codec::{
    CodecError, ContainerFormat, MAX_WAVPACK_BLOCKS, MAX_WAVPACK_CODED_BYTES,
    MAX_WAVPACK_PCM_SAMPLES, decode_wavpack, probe_media, probe_media_path, probe_path,
};

const INT16_MONO: &[u8] = include_bytes!("fixtures/int16_mono.wv");
const INT16_MONO_RAW: &[u8] = include_bytes!("fixtures/int16_mono.decoded.raw");
const INT16_STEREO: &[u8] = include_bytes!("fixtures/int16_stereo.wv");
const INT16_STEREO_RAW: &[u8] = include_bytes!("fixtures/int16_stereo.decoded.raw");
const INT24_STEREO: &[u8] = include_bytes!("fixtures/int24_stereo.wv");
const INT24_STEREO_RAW: &[u8] = include_bytes!("fixtures/int24_stereo.decoded.raw");
const INT32_STEREO: &[u8] = include_bytes!("fixtures/int32_stereo.wv");
const INT32_STEREO_RAW: &[u8] = include_bytes!("fixtures/int32_stereo.decoded.raw");
const INT32_SHIFTED_MONO: &[u8] = include_bytes!("fixtures/int32_shifted_mono.wv");
const INT32_SHIFTED_MONO_RAW: &[u8] = include_bytes!("fixtures/int32_shifted_mono.decoded.raw");
const F32_MONO: &[u8] = include_bytes!("fixtures/f32_mono.wv");
const F32_MONO_RAW: &[u8] = include_bytes!("fixtures/f32_mono.decoded.raw");
const F32_STEREO: &[u8] = include_bytes!("fixtures/f32_stereo.wv");
const F32_STEREO_RAW: &[u8] = include_bytes!("fixtures/f32_stereo.decoded.raw");
const F32_SPECIALS_MONO: &[u8] = include_bytes!("fixtures/f32_specials_mono.wv");
const FALSE_STEREO: &[u8] = include_bytes!("fixtures/false_stereo.wv");
const FALSE_STEREO_RAW: &[u8] = include_bytes!("fixtures/false_stereo.decoded.raw");
const SILENCE_STEREO: &[u8] = include_bytes!("fixtures/silence_stereo.wv");
const SILENCE_STEREO_RAW: &[u8] = include_bytes!("fixtures/silence_stereo.decoded.raw");
const MULTIBLOCK_INT16_MONO: &[u8] = include_bytes!("fixtures/multiblock_int16_mono.wv");
const MULTIBLOCK_INT16_MONO_RAW: &[u8] =
    include_bytes!("fixtures/multiblock_int16_mono.decoded.raw");
const HYBRID_LOSSY_INT16_STEREO: &[u8] =
    include_bytes!("fixtures/hybrid_lossy_int16_stereo.wv");

const BYTES_16: u32 = 1;
const MONO_STORED: u32 = 1 << 2;
const INITIAL: u32 = 1 << 11;
const FINAL: u32 = 1 << 12;
const FLOAT_DATA: u32 = 1 << 7;
const RATE_48K: u32 = 10 << 23;
const FLAG_MONO_16_48: u32 = BYTES_16 | MONO_STORED | INITIAL | FINAL | RATE_48K;
const FLAG_STEREO_16_48: u32 = BYTES_16 | INITIAL | FINAL | RATE_48K;

fn unique_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-codec-m35-wavpack-{tag}-{}-{}.bin",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "-")
    ))
}

fn expected_pcm16_int(raw: &[u8], bits: u32) -> Vec<i16> {
    match bits {
        16 => raw
            .chunks_exact(2)
            .map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
            .collect(),
        24 => raw
            .chunks_exact(3)
            .map(|bytes| {
                let sample = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]) << 8 >> 8;
                (sample >> 8) as i16
            })
            .collect(),
        32 => raw
            .chunks_exact(4)
            .map(|bytes| (i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) >> 16) as i16)
            .collect(),
        other => panic!("unsupported integer fixture width {other}"),
    }
}

fn float_to_pcm16(sample: f32) -> i16 {
    let scaled = f64::from(sample) * 32_768.0;
    let rounded = scaled.round();
    assert!(rounded.is_finite(), "fixture float must be finite");
    rounded.clamp(-32_768.0, 32_767.0) as i16
}

fn expected_pcm16_float(raw: &[u8]) -> Vec<i16> {
    raw.chunks_exact(4)
        .map(|bytes| float_to_pcm16(f32::from_bits(u32::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ]))))
        .collect()
}

fn synthetic_block(block_samples: u32, flags: u32, metadata: &[u8]) -> Vec<u8> {
    let mut block = vec![0u8; 32];
    block[0..4].copy_from_slice(b"wvpk");
    let ck_size = 24u32 + metadata.len() as u32;
    block[4..8].copy_from_slice(&ck_size.to_le_bytes());
    block[8..10].copy_from_slice(&0x410u16.to_le_bytes());
    let total = if block_samples == 0 { 0u32 } else { 1u32 };
    block[12..16].copy_from_slice(&total.to_le_bytes());
    block[20..24].copy_from_slice(&block_samples.to_le_bytes());
    block[24..28].copy_from_slice(&flags.to_le_bytes());
    block.extend_from_slice(metadata);
    block
}

fn block_offsets(bytes: &[u8]) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut offset = 0usize;
    while offset + 32 <= bytes.len() {
        offsets.push(offset);
        let ck_size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
        offset += ck_size as usize + 8;
    }
    offsets
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn assert_decode_error(bytes: &[u8], context: &str) -> String {
    match decode_wavpack(bytes) {
        Err(CodecError::Decode(message)) => message,
        Err(other) => panic!("{context}: expected Decode error, got {other}"),
        Ok(_) => panic!("{context}: expected Decode error, got success"),
    }
}

fn assert_probe_decode_error(bytes: &[u8], context: &str) -> String {
    match probe_media(bytes) {
        Err(CodecError::Decode(message)) => message,
        Err(other) => panic!("{context}: expected probe Decode error, got {other}"),
        Ok(info) => panic!("{context}: expected probe Decode error, got {info:?}"),
    }
}

fn assert_decode_and_probe_decode(bytes: &[u8], context: &str) -> String {
    let message = assert_decode_error(bytes, context);
    assert_probe_decode_error(bytes, context);
    message
}

fn assert_decode_and_probe_unsupported(bytes: &[u8], context: &str) -> String {
    let message = match decode_wavpack(bytes) {
        Err(CodecError::Unsupported(message)) => message,
        Err(other) => panic!("{context}: expected Unsupported error, got {other}"),
        Ok(_) => panic!("{context}: expected Unsupported error, got success"),
    };
    match probe_media(bytes) {
        Err(CodecError::Unsupported(_)) => {}
        Err(other) => panic!("{context}: expected probe Unsupported error, got {other}"),
        Ok(info) => panic!("{context}: expected probe Unsupported error, got {info:?}"),
    }
    message
}

#[test]
fn wavpack_fixtures_decode_to_pcm16_and_probe() {
    struct Case {
        name: &'static str,
        wv: &'static [u8],
        raw: &'static [u8],
        channels: u16,
        sample_rate: u32,
        bits: u32,
        frames: u64,
        is_float: bool,
    }
    let cases = [
        Case { name: "int16_mono", wv: INT16_MONO, raw: INT16_MONO_RAW, channels: 1, sample_rate: 44_100, bits: 16, frames: 4_800, is_float: false },
        Case { name: "int16_stereo", wv: INT16_STEREO, raw: INT16_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 16, frames: 4_800, is_float: false },
        Case { name: "int24_stereo", wv: INT24_STEREO, raw: INT24_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 24, frames: 4_800, is_float: false },
        Case { name: "int32_stereo", wv: INT32_STEREO, raw: INT32_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 32, frames: 4_800, is_float: false },
        Case { name: "int32_shifted_mono", wv: INT32_SHIFTED_MONO, raw: INT32_SHIFTED_MONO_RAW, channels: 1, sample_rate: 48_000, bits: 32, frames: 4_800, is_float: false },
        Case { name: "f32_mono", wv: F32_MONO, raw: F32_MONO_RAW, channels: 1, sample_rate: 48_000, bits: 32, frames: 4_800, is_float: true },
        Case { name: "f32_stereo", wv: F32_STEREO, raw: F32_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 32, frames: 4_800, is_float: true },
        Case { name: "false_stereo", wv: FALSE_STEREO, raw: FALSE_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 16, frames: 4_800, is_float: false },
        Case { name: "silence_stereo", wv: SILENCE_STEREO, raw: SILENCE_STEREO_RAW, channels: 2, sample_rate: 48_000, bits: 16, frames: 4_800, is_float: false },
        Case { name: "multiblock_int16_mono", wv: MULTIBLOCK_INT16_MONO, raw: MULTIBLOCK_INT16_MONO_RAW, channels: 1, sample_rate: 44_100, bits: 16, frames: 20_000, is_float: false },
    ];

    for case in cases {
        assert_eq!(&case.wv[0..4], b"wvpk", "{}: magic", case.name);
        let decoded = decode_wavpack(case.wv)
            .unwrap_or_else(|error| panic!("{}: decode failed: {error}", case.name));
        assert_eq!(decoded.sample_rate(), case.sample_rate, "{}: rate", case.name);
        assert_eq!(decoded.channels(), case.channels, "{}: channels", case.name);
        assert_eq!(
            decoded.samples().len(),
            case.frames as usize * usize::from(case.channels),
            "{}: sample count",
            case.name
        );
        let again = decode_wavpack(case.wv)
            .unwrap_or_else(|error| panic!("{}: repeat decode failed: {error}", case.name));
        assert_eq!(decoded, again, "{}: decode must be deterministic", case.name);

        let expected = if case.is_float {
            expected_pcm16_float(case.raw)
        } else {
            expected_pcm16_int(case.raw, case.bits)
        };
        assert_eq!(decoded.samples(), expected.as_slice(), "{}: PCM16 golden", case.name);

        let info = probe_media(case.wv)
            .unwrap_or_else(|error| panic!("{}: probe failed: {error}", case.name));
        let duration_ms = case.frames * 1_000 / u64::from(case.sample_rate);
        assert_eq!(info.container, ContainerFormat::WavPack, "{}", case.name);
        assert!(info.has_audio, "{}: has_audio", case.name);
        assert!(!info.has_video, "{}: has_video", case.name);
        assert_eq!(info.audio_codec.as_deref(), Some("wavpack"), "{}", case.name);
        assert_eq!(info.audio_sample_rate, Some(case.sample_rate), "{}", case.name);
        assert_eq!(info.audio_channels, Some(case.channels), "{}", case.name);
        assert_eq!(info.audio_bits_per_sample, Some(case.bits as u8), "{}", case.name);
        assert_eq!(info.audio_sample_frames, Some(case.frames), "{}", case.name);
        assert_eq!(info.audio_duration_ms, Some(duration_ms), "{}", case.name);
        assert_eq!(info.duration_ms, Some(duration_ms), "{}", case.name);
    }

    // Known fixture characteristics verified against the reference decode.
    assert!(decode_wavpack(INT16_STEREO).unwrap().samples().iter().any(|sample| *sample != 0));
    assert!(decode_wavpack(SILENCE_STEREO).unwrap().samples().iter().all(|sample| *sample == 0));
    let false_stereo = decode_wavpack(FALSE_STEREO).unwrap();
    assert!(
        false_stereo
            .samples()
            .chunks_exact(2)
            .all(|pair| pair[0] == pair[1]),
        "false stereo must duplicate the mono channel"
    );
    let multiblock = decode_wavpack(MULTIBLOCK_INT16_MONO).unwrap();
    assert_eq!(multiblock.samples().len(), 20_000);
    assert_eq!(probe_media(MULTIBLOCK_INT16_MONO).unwrap().audio_sample_frames, Some(20_000));

    // Path probing classifies raw WavPack and reports the same metadata.
    let path = unique_path("int16_stereo");
    std::fs::write(&path, INT16_STEREO).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::WavPack);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::WavPack);
    assert_eq!(path_info.audio_codec.as_deref(), Some("wavpack"));
    assert_eq!(path_info.audio_sample_rate, Some(48_000));
    assert_eq!(path_info.audio_channels, Some(2));
    assert_eq!(path_info.audio_bits_per_sample, Some(16));
    assert_eq!(path_info.audio_sample_frames, Some(4_800));
    assert_eq!(path_info.audio_duration_ms, Some(100));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn wavpack_metadata_only_blocks_and_custom_sample_rate() {
    let baseline = decode_wavpack(INT16_STEREO).unwrap();
    let baseline_info = probe_media(INT16_STEREO).unwrap();

    // Metadata-only blocks before, between, and after audio blocks are
    // skipped and do not contribute samples or duration.
    let mut prefixed = synthetic_block(0, 0, &[]);
    prefixed.extend_from_slice(INT16_STEREO);
    assert_eq!(decode_wavpack(&prefixed).unwrap(), baseline);
    let info = probe_media(&prefixed).unwrap();
    assert_eq!(info.audio_sample_frames, baseline_info.audio_sample_frames);
    assert_eq!(info.audio_duration_ms, baseline_info.audio_duration_ms);
    assert_eq!(info.container, ContainerFormat::WavPack);

    // Version boundaries 0x402 and 0x410 are accepted on every block.
    for version in [0x402u16, 0x410] {
        let mut stream = INT16_STEREO.to_vec();
        for offset in block_offsets(&stream) {
            stream[offset + 8..offset + 10].copy_from_slice(&version.to_le_bytes());
        }
        assert_eq!(decode_wavpack(&stream).unwrap(), baseline, "version {version:#x}");
        assert_eq!(probe_media(&stream).unwrap().audio_sample_frames, Some(4_800));
    }

    // Non-standard sample rate carried in the optional ID_SAMPLE_RATE
    // sub-block (rate index 0xF) overrides the standard header table.
    let offsets = block_offsets(INT16_MONO);
    assert_eq!(offsets.len(), 2, "int16_mono has one audio block plus trailing metadata");
    let first_len = offsets[1];
    let mut custom = INT16_MONO[..first_len].to_vec();
    let flags = read_u32(&custom, 24);
    assert_eq!((flags >> 23) & 0xF, 9, "int16_mono stores 44100 Hz index");
    write_u32(&mut custom, 24, (flags & !(0xF << 23)) | (0xF << 23));
    // ID_SAMPLE_RATE (0x27) with ODD_SIZE (0x40) flag: 2 words = 4 stored
    // bytes for the 3-byte little-endian rate 48000 (0x00BB80) plus padding.
    custom.extend_from_slice(&[0x67, 0x02, 0x80, 0xBB, 0x00, 0x00]);
    let new_ck_size = (custom.len() - 8) as u32;
    write_u32(&mut custom, 4, new_ck_size);
    custom.extend_from_slice(&INT16_MONO[first_len..]);

    let info = probe_media(&custom).expect("probe custom-rate WavPack");
    assert_eq!(info.container, ContainerFormat::WavPack);
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(1));
    assert_eq!(info.audio_bits_per_sample, Some(16));
    assert_eq!(info.audio_sample_frames, Some(4_800));
    assert_eq!(info.audio_duration_ms, Some(100));
    assert_eq!(info.duration_ms, Some(100));
    let decoded = decode_wavpack(&custom).expect("decode custom-rate WavPack");
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 1);
    assert_eq!(decoded.samples(), decode_wavpack(INT16_MONO).unwrap().samples());
}

#[test]
fn wavpack_float_specials_and_hybrid_lossy_errors() {
    // The specials fixture contains NaN/infinity float samples; the stream
    // and metadata probe cleanly, but PCM16 conversion is a typed decode error.
    let info = probe_media(F32_SPECIALS_MONO).expect("probe f32 specials metadata");
    assert_eq!(info.container, ContainerFormat::WavPack);
    assert_eq!(info.audio_codec.as_deref(), Some("wavpack"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(1));
    assert_eq!(info.audio_bits_per_sample, Some(32));
    assert_eq!(info.audio_sample_frames, Some(496));
    assert_eq!(info.audio_duration_ms, Some(10));
    let message = assert_decode_error(F32_SPECIALS_MONO, "f32 specials");
    assert!(message.to_lowercase().contains("finite"), "{message}");

    // Hybrid/lossy mode is out of scope for decode and probe.
    let message = assert_decode_and_probe_unsupported(HYBRID_LOSSY_INT16_STEREO, "hybrid lossy");
    assert!(message.to_lowercase().contains("hybrid"), "{message}");
}

#[test]
fn wavpack_rejects_malformed_truncated_and_inconsistent_streams() {
    // Empty and wrong-magic inputs are decode errors.
    let message = assert_decode_error(&[], "empty");
    assert!(message.to_lowercase().contains("empty"), "{message}");
    assert!(matches!(
        decode_wavpack(b"not a wavpack stream"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(decode_wavpack(&[b'w', b'v']), Err(CodecError::Decode(_))));

    // Truncated headers, blocks, and streams are decode errors for both
    // decode and probe (once the four-byte magic classifies as WavPack).
    for len in [4usize, 8, 31, 32, 100, INT16_STEREO.len() - 1] {
        let truncated = &INT16_STEREO[..len];
        assert_decode_and_probe_decode(truncated, &format!("truncated to {len}"));
    }
    assert_decode_error(&INT16_STEREO[..1], "1-byte truncated");
    assert_decode_error(&INT16_STEREO[..3], "3-byte truncated");

    // Trailing bytes after the last complete block are rejected.
    for trailing in [&[0u8][..], &[0u8; 8][..], b"wvpk"] {
        let mut stream = INT16_STEREO.to_vec();
        stream.extend_from_slice(trailing);
        assert_decode_and_probe_decode(&stream, "trailing bytes");
    }

    // Bad/overrunning/too-small declared block sizes.
    for ck_size in [0u32, 23, 1 << 20, 9_000] {
        let mut bad = INT16_STEREO.to_vec();
        write_u32(&mut bad, 4, ck_size);
        assert_decode_and_probe_decode(&bad, &format!("ck_size {ck_size}"));
    }

    // Block length smaller than the real first block leaves garbage.
    let mut short_block = INT16_STEREO.to_vec();
    write_u32(&mut short_block, 4, 100);
    assert_decode_and_probe_decode(&short_block, "short declared block");

    // block_samples above wavicle's 131072-frame block cap.
    let mut too_many_frames = INT16_STEREO.to_vec();
    write_u32(&mut too_many_frames, 20, 131_073);
    assert_decode_and_probe_decode(&too_many_frames, "block_samples too large");

    // Out-of-range stream versions (pre-4.0 and post-0x410) are unsupported.
    for version in [0x401u16, 0x400, 0x411, 0xFFFF] {
        let mut bad = INT16_MONO.to_vec();
        let offsets = block_offsets(&bad);
        for offset in &offsets {
            bad[offset + 8..offset + 10].copy_from_slice(&version.to_le_bytes());
        }
        let message = assert_decode_and_probe_unsupported(&bad, &format!("version {version:#x}"));
        assert!(message.to_lowercase().contains("version"), "{message}");
    }

    // Corrupting the stored CRC and the bitstream payload are decode errors.
    let mut bad_crc = INT16_STEREO.to_vec();
    bad_crc[28] ^= 0x01;
    let message = assert_decode_error(&bad_crc, "crc mismatch");
    assert!(message.to_lowercase().contains("crc"), "{message}");

    let mut bad_payload = INT16_STEREO.to_vec();
    bad_payload[300] ^= 0xFF;
    assert_decode_error(&bad_payload, "corrupt bitstream payload");

    // Unknown required metadata ids and malformed sub-block framing.
    let mut unknown_id = INT16_STEREO.to_vec();
    unknown_id[32] = 0x1e;
    assert_decode_and_probe_decode(&unknown_id, "unknown required metadata id");

    let malformed_sub = synthetic_block(1, FLAG_MONO_16_48, &[0x02, 0x05]);
    assert_decode_and_probe_decode(&malformed_sub, "metadata sub-block overrun");

    // Missing required audio sub-blocks.
    let no_metadata = synthetic_block(1, FLAG_MONO_16_48, &[]);
    let message = assert_decode_error(&no_metadata, "missing audio metadata");
    assert!(message.to_lowercase().contains("decorr"), "{message}");

    // No audio blocks (metadata-only stream) is a decode error.
    let only_metadata = synthetic_block(0, 0, &[]);
    assert_decode_and_probe_decode(&only_metadata, "metadata-only stream");
    let mut two_metadata_blocks = synthetic_block(0, 0, &[]);
    two_metadata_blocks.extend_from_slice(&synthetic_block(0, 0, &[]));
    assert_decode_and_probe_decode(&two_metadata_blocks, "two metadata-only blocks");

    // Block bookkeeping: format changes, channel changes, and non-contiguous
    // indices across audio blocks are decode errors.
    let offsets = block_offsets(MULTIBLOCK_INT16_MONO);
    assert_eq!(offsets.len(), 6, "5 audio blocks plus 1 metadata-only block");
    let second = offsets[1];
    let original_flags = read_u32(MULTIBLOCK_INT16_MONO, second + 24);

    let mut changed_rate = MULTIBLOCK_INT16_MONO.to_vec();
    write_u32(
        &mut changed_rate,
        second + 24,
        (original_flags & !(0xF << 23)) | (RATE_48K),
    );
    let message = assert_decode_and_probe_decode(&changed_rate, "format change");
    assert!(message.to_lowercase().contains("changed"), "{message}");

    let mut changed_channels = MULTIBLOCK_INT16_MONO.to_vec();
    write_u32(&mut changed_channels, second + 24, original_flags & !MONO_STORED);
    let message = assert_decode_and_probe_decode(&changed_channels, "channel change");
    assert!(message.to_lowercase().contains("channels"), "{message}");

    let mut non_contiguous = MULTIBLOCK_INT16_MONO.to_vec();
    write_u32(&mut non_contiguous, second + 16, 1_234);
    let message = assert_decode_and_probe_decode(&non_contiguous, "non-contiguous block");
    assert!(message.to_lowercase().contains("non-contiguous") || message.to_lowercase().contains("contiguous"), "{message}");

    // Declared total sample count disagrees with the audio blocks.
    let mut wrong_total = INT16_STEREO.to_vec();
    write_u32(&mut wrong_total, 12, 1_234);
    let message = assert_decode_and_probe_decode(&wrong_total, "declared total mismatch");
    assert!(message.to_lowercase().contains("declares"), "{message}");

    // Unknown total_samples (all-ones low word) is accepted.
    let mut unknown_total = INT16_STEREO.to_vec();
    write_u32(&mut unknown_total, 12, u32::MAX);
    assert_eq!(decode_wavpack(&unknown_total).unwrap(), decode_wavpack(INT16_STEREO).unwrap());
    let info = probe_media(&unknown_total).expect("probe unknown total samples");
    assert_eq!(info.audio_sample_frames, Some(4_800));
}

#[test]
fn wavpack_rejects_unsupported_features() {
    // DSD flag on the block header.
    let mut dsd = INT16_MONO.to_vec();
    let flags = read_u32(&dsd, 24);
    write_u32(&mut dsd, 24, flags | (1 << 31));
    let message = assert_decode_and_probe_unsupported(&dsd, "DSD flag");
    assert!(message.to_lowercase().contains("dsd"), "{message}");

    // DSD sub-block metadata.
    let dsd_meta = synthetic_block(1, FLAG_MONO_16_48, &[0x0e, 0x01, 0x00, 0x00]);
    let message = assert_decode_and_probe_unsupported(&dsd_meta, "DSD sub-block");
    assert!(message.to_lowercase().contains("dsd"), "{message}");

    // Hybrid flag and .wvc correction bitstream metadata.
    let mut hybrid = INT16_MONO.to_vec();
    let flags = read_u32(&hybrid, 24);
    write_u32(&mut hybrid, 24, flags | (1 << 3));
    let message = assert_decode_and_probe_unsupported(&hybrid, "hybrid flag");
    assert!(message.to_lowercase().contains("hybrid"), "{message}");

    let wvc_meta = synthetic_block(1, FLAG_MONO_16_48, &[0x0b, 0x01, 0x00, 0x00]);
    let message = assert_decode_and_probe_unsupported(&wvc_meta, "WVC metadata");
    assert!(
        message.to_lowercase().contains("hybrid") || message.to_lowercase().contains("correction"),
        "{message}"
    );

    // More than two channels via CHANNEL_INFO metadata (first byte = count).
    let multichannel = synthetic_block(1, FLAG_STEREO_16_48, &[0x0d, 0x01, 0x03, 0x00]);
    let message = assert_decode_and_probe_unsupported(&multichannel, "3-channel CHANNEL_INFO");
    assert!(message.to_lowercase().contains("more than two channels"), "{message}");

    // Multichannel block spanning (mono/stereo block not marked initial).
    let spanning = synthetic_block(1, FLAG_MONO_16_48 & !INITIAL, &[]);
    let message = assert_decode_and_probe_unsupported(&spanning, "spanning block");
    assert!(
        message.to_lowercase().contains("spanning") || message.to_lowercase().contains("multichannel"),
        "{message}"
    );

    // 8-bit integer PCM is unsupported (probe and decode).
    let flags_8bit = (FLAG_MONO_16_48 & !3) | 0;
    let eight_bit = synthetic_block(1, flags_8bit, &[]);
    let message = assert_decode_and_probe_unsupported(&eight_bit, "8-bit integer");
    assert!(message.to_lowercase().contains("8-bit"), "{message}");

    // 32-bit float is supported, but narrower/wider float widths are not.
    for bytes_code in [1u32, 2, 3] {
        let flags = (FLAG_MONO_16_48 & !3) | (FLOAT_DATA) | bytes_code;
        let width = (bytes_code + 1) * 8;
        if width == 32 {
            // A 32-bit float synthetic block is accepted by the validator up
            // to decode (missing audio sub-blocks -> Decode).
            let float32 = synthetic_block(1, flags, &[]);
            assert!(matches!(decode_wavpack(&float32), Err(CodecError::Decode(_))));
            assert!(probe_media(&float32).is_ok());
            continue;
        }
        let float_other = synthetic_block(1, flags, &[]);
        let message = assert_decode_and_probe_unsupported(&float_other, &format!("{width}-bit float"));
        assert!(message.to_lowercase().contains("float"), "{message}");
    }
}

#[test]
fn wavpack_enforces_limits() {
    assert_eq!(MAX_WAVPACK_CODED_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WAVPACK_PCM_SAMPLES, 64_000_000);
    assert_eq!(MAX_WAVPACK_BLOCKS, 1_000_000);

    // Coded input > 256 MiB is rejected by decode and in-memory probe before
    // any block parsing.
    let mut oversized = vec![0u8; MAX_WAVPACK_CODED_BYTES + 1];
    oversized[0..4].copy_from_slice(b"wvpk");
    let message = assert_decode_and_probe_unsupported(&oversized, "coded 256 MiB limit");
    assert!(message.contains("268435456"), "{message}");
    drop(oversized);

    // probe_media_path rejects files above the same 256 MiB coded limit from
    // the prefix and file length without reading the whole payload.
    let path = unique_path("oversized");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"wvpk").unwrap();
        file.set_len(MAX_WAVPACK_CODED_BYTES as u64 + 1).unwrap();
    }
    let error = probe_media_path(&path).expect_err("oversized WavPack path must fail");
    assert!(
        matches!(&error, CodecError::Unsupported(message) if message.contains("268435456")),
        "{error}"
    );
    let _ = std::fs::remove_file(&path);

    // More than 1,000,000 blocks (metadata-only blocks count) is unsupported.
    let block_count = MAX_WAVPACK_BLOCKS + 1;
    let mut many_blocks = Vec::with_capacity(block_count * 32);
    for _ in 0..block_count {
        let mut header = [0u8; 32];
        header[0..4].copy_from_slice(b"wvpk");
        header[4..8].copy_from_slice(&24u32.to_le_bytes());
        header[8..10].copy_from_slice(&0x410u16.to_le_bytes());
        header[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        // block_samples stays 0: metadata-only block.
        many_blocks.extend_from_slice(&header);
    }
    let message = assert_decode_and_probe_unsupported(&many_blocks, "block count limit");
    assert!(message.to_lowercase().contains("block count"), "{message}");
    drop(many_blocks);

    // More than 64,000,000 interleaved decoded PCM samples is unsupported.
    // 489 mono blocks x 131072 frames = 64,094,208 samples.
    let pcm_blocks = 489usize;
    let mut too_much_pcm = Vec::with_capacity(pcm_blocks * 32);
    for _ in 0..pcm_blocks {
        let mut header = [0u8; 32];
        header[0..4].copy_from_slice(b"wvpk");
        header[4..8].copy_from_slice(&24u32.to_le_bytes());
        header[8..10].copy_from_slice(&0x410u16.to_le_bytes());
        header[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        header[20..24].copy_from_slice(&131_072u32.to_le_bytes());
        header[24..28].copy_from_slice(&FLAG_MONO_16_48.to_le_bytes());
        too_much_pcm.extend_from_slice(&header);
    }
    let message = assert_decode_and_probe_unsupported(&too_much_pcm, "PCM sample limit");
    assert!(message.to_lowercase().contains("pcm limit"), "{message}");
}
