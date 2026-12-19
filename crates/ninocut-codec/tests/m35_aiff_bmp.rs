//! M35 codec coverage: AIFF/AIFC PCM audio and uncompressed BMP images.

use ninocut_codec::{
    AiffCompression, AudioBuffer, CodecError, ContainerFormat, FlacAudio, Frame,
    decode_aiff_pcm16, decode_aiff_pcm_extended, decode_bmp, encode_aifc_pcm_extended,
    encode_aiff_pcm16, encode_aiff_pcm_extended, encode_bmp, probe_media,
};

fn build_form(kind: &[u8; 4], chunks: &[(&[u8; 4], Vec<u8>)], add_padding: bool) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(kind);
    for (id, payload) in chunks {
        body.extend_from_slice(*id);
        body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        body.extend_from_slice(payload);
        if add_padding && payload.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

fn encode_extended_rate(sample_rate: u32) -> [u8; 10] {
    let highest = 31 - sample_rate.leading_zeros();
    let exponent = (16_383 + highest) as u16;
    let mantissa = u64::from(sample_rate) << (63 - highest);
    let mut out = [0u8; 10];
    out[0..2].copy_from_slice(&exponent.to_be_bytes());
    out[2..10].copy_from_slice(&mantissa.to_be_bytes());
    out
}

fn comm_payload(channels: i16, frames: u32, bits: i16, rate: &[u8; 10]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&channels.to_be_bytes());
    body.extend_from_slice(&frames.to_be_bytes());
    body.extend_from_slice(&bits.to_be_bytes());
    body.extend_from_slice(rate);
    body
}

fn ssnd_payload(data: &[u8]) -> Vec<u8> {
    let mut body = vec![0u8; 8];
    body.extend_from_slice(data);
    body
}

fn minimal_aiff(comm: Vec<u8>, ssnd: Vec<u8>) -> Vec<u8> {
    build_form(
        b"AIFF",
        &[(&*b"COMM", comm), (&*b"SSND", ssnd)],
        true,
    )
}

// ---------------------------------------------------------------------------
// AIFF/AIFC
// ---------------------------------------------------------------------------

#[test]
fn aiff_extended_round_trips_bit_depths_channels_and_rates() {
    let cases = [
        (8u8, 1u16, 8_000u32),
        (16, 1, 11_025),
        (16, 2, 44_100),
        (24, 2, 48_000),
        (24, 6, 96_000),
        (32, 2, 48_000),
        (32, 8, 192_000),
    ];
    for (bits, channels, rate) in cases {
        let frames = 17usize;
        let sample_count = frames * usize::from(channels);
        let (minimum, maximum) = match bits {
            8 => (-128i32, 127i32),
            16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
            24 => (-8_388_608, 8_388_607),
            _ => (i32::MIN, i32::MAX),
        };
        let mut samples = Vec::with_capacity(sample_count);
        for index in 0..sample_count {
            let value = match index {
                0 => minimum,
                1 => maximum,
                2 => 0,
                3 => -1,
                4 => 1,
                _ => {
                    let span = i64::from(maximum) - i64::from(minimum);
                    let scaled = (index as i64 * 104_729) % (span + 1);
                    (i64::from(minimum) + scaled) as i32
                }
            };
            samples.push(value);
        }
        let audio = FlacAudio {
            sample_rate: rate,
            channels,
            bits_per_sample: bits,
            samples_interleaved_i32: samples,
        };
        let bytes = encode_aiff_pcm_extended(&audio).expect("encode AIFF");
        assert_eq!(
            bytes,
            encode_aiff_pcm_extended(&audio).expect("encode AIFF again"),
            "AIFF encoding must be deterministic"
        );
        assert!(bytes.starts_with(b"FORM"));
        assert_eq!(&bytes[8..12], b"AIFF");
        let decoded = decode_aiff_pcm_extended(&bytes).expect("decode AIFF");
        assert_eq!(decoded, audio);
        let info = probe_media(&bytes).expect("probe AIFF");
        assert_eq!(info.container, ContainerFormat::Aiff);
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        assert_eq!(
            info.audio_duration_ms,
            Some((frames as u64 * 1_000) / u64::from(rate))
        );
        assert_eq!(info.duration_ms, info.audio_duration_ms);
    }
}

#[test]
fn aiff_pcm16_audio_buffer_round_trips_and_rejects_other_depths() {
    let samples = vec![-32768, 32767, -1, 0, 1, 12_345, -12_345, 255];
    let audio = AudioBuffer::new(44_100, 2, samples.clone()).expect("audio buffer");
    let bytes = encode_aiff_pcm16(&audio).expect("encode AIFF PCM16");
    let decoded = decode_aiff_pcm16(&bytes).expect("decode AIFF PCM16");
    assert_eq!(decoded.sample_rate(), 44_100);
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.samples(), samples.as_slice());
    let extended = decode_aiff_pcm_extended(&bytes).expect("decode extended AIFF");
    assert_eq!(extended.bits_per_sample, 16);
    assert_eq!(
        extended
            .samples_interleaved_i32
            .iter()
            .map(|sample| *sample as i16)
            .collect::<Vec<_>>(),
        samples
    );

    let audio24 = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 24,
        samples_interleaved_i32: vec![-8_388_608, 8_388_607, 0],
    };
    let bytes24 = encode_aiff_pcm_extended(&audio24).unwrap();
    assert!(matches!(
        decode_aiff_pcm16(&bytes24).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn aiff_80_bit_sample_rate_encoding_is_exact() {
    let cases = [
        (8_000u32, [0x40u8, 0x0B, 0xFA, 0x00]),
        (11_025, [0x40, 0x0C, 0xAC, 0x44]),
        (44_100, [0x40, 0x0E, 0xAC, 0x44]),
        (48_000, [0x40, 0x0E, 0xBB, 0x80]),
        (96_000, [0x40, 0x0F, 0xBB, 0x80]),
        (192_000, [0x40, 0x10, 0xBB, 0x80]),
    ];
    for (rate, expected_prefix) in cases {
        let audio = FlacAudio {
            sample_rate: rate,
            channels: 1,
            bits_per_sample: 16,
            samples_interleaved_i32: vec![0x1234],
        };
        let bytes = encode_aiff_pcm_extended(&audio).unwrap();
        let extended = &bytes[28..38];
        assert_eq!(&extended[0..4], &expected_prefix, "rate {rate}");
        assert_eq!(&extended[4..10], &[0u8; 6], "rate {rate} low mantissa");
        assert_eq!(decode_aiff_pcm_extended(&bytes).unwrap().sample_rate, rate);
    }
}

#[test]
fn aifc_none_and_sowt_round_trip_and_write_expected_byte_order() {
    let audio = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0x0102],
    };
    let big = encode_aifc_pcm_extended(&audio, AiffCompression::None).unwrap();
    let little = encode_aifc_pcm_extended(&audio, AiffCompression::Sowt).unwrap();
    assert_eq!(
        big,
        encode_aifc_pcm_extended(&audio, AiffCompression::None).unwrap()
    );
    assert!(big.starts_with(b"FORM"));
    assert_eq!(&big[8..12], b"AIFC");
    assert_eq!(&little[8..12], b"AIFC");
    assert_eq!(&big[big.len() - 2..], &[0x01, 0x02]);
    assert_eq!(&little[little.len() - 2..], &[0x02, 0x01]);
    assert_eq!(
        &big[52..56],
        b"NONE",
        "AIFC COMM compression type must be NONE"
    );
    assert_eq!(&little[52..56], b"sowt");
    assert_eq!(decode_aiff_pcm_extended(&big).unwrap(), audio);
    assert_eq!(decode_aiff_pcm_extended(&little).unwrap(), audio);
    let info = probe_media(&little).unwrap();
    assert_eq!(info.container, ContainerFormat::Aifc);
    assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_sample_frames, Some(1));

    for (compression, bits, channels, rate) in [
        (AiffCompression::None, 8u8, 1u16, 8_000u32),
        (AiffCompression::None, 24, 2, 96_000),
        (AiffCompression::None, 32, 6, 192_000),
        (AiffCompression::Sowt, 8, 1, 8_000),
        (AiffCompression::Sowt, 16, 2, 44_100),
        (AiffCompression::Sowt, 24, 4, 48_000),
        (AiffCompression::Sowt, 32, 8, 96_000),
    ] {
        let (minimum, maximum) = match bits {
            8 => (-128i32, 127i32),
            16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
            24 => (-8_388_608, 8_388_607),
            _ => (i32::MIN, i32::MAX),
        };
        let mut samples = Vec::new();
        for index in 0..(9usize * usize::from(channels)) {
            let value = match index {
                0 => minimum,
                1 => maximum,
                _ => (i64::from(minimum) + (index as i64 * 977) % (i64::from(maximum) - i64::from(minimum) + 1)) as i32,
            };
            samples.push(value);
        }
        let audio = FlacAudio {
            sample_rate: rate,
            channels,
            bits_per_sample: bits,
            samples_interleaved_i32: samples,
        };
        let bytes = encode_aifc_pcm_extended(&audio, compression).unwrap();
        let decoded = decode_aiff_pcm_extended(&bytes).unwrap();
        assert_eq!(decoded, audio, "{compression:?} {bits}-bit {channels}ch {rate}Hz");
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Aifc);
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_sample_frames, Some(9));
    }
}

#[test]
fn aifc_unsupported_compression_float_and_bad_versions_are_typed_errors() {
    let audio = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 4],
    };
    let base = encode_aifc_pcm_extended(&audio, AiffCompression::None).unwrap();
    for fourcc in [b"fl32", b"fl64", b"ima4", b"raw "] {
        let mut bytes = base.clone();
        bytes[52..56].copy_from_slice(fourcc);
        assert!(
            matches!(
                decode_aiff_pcm_extended(&bytes).unwrap_err(),
                CodecError::Unsupported(_)
            ),
            "AIFC compression {:?} must be unsupported",
            String::from_utf8_lossy(fourcc)
        );
        assert!(matches!(
            probe_media(&bytes).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
    let mut bad_version = base.clone();
    bad_version[50..52].copy_from_slice(&2u16.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&bad_version).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut bad_fver = base;
    let fver_offset = 12 + 8;
    bad_fver[fver_offset..fver_offset + 4].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&bad_fver).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn aiff_malformed_chunks_padding_and_truncation_are_rejected() {
    let rate = encode_extended_rate(48_000);
    let comm = comm_payload(1, 2, 16, &rate);
    let ssnd = ssnd_payload(&[0, 1, 0, 2]);
    let valid = minimal_aiff(comm.clone(), ssnd.clone());
    assert_eq!(
        decode_aiff_pcm_extended(&valid)
            .unwrap()
            .samples_interleaved_i32,
        vec![1, 2]
    );

    assert!(matches!(
        decode_aiff_pcm_extended(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_aiff_pcm_extended(b"RIFF\0\0\0\0WAVE").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_aiff_pcm_extended(&build_form(
            b"AIFX",
            &[(&*b"COMM", comm.clone()), (&*b"SSND", ssnd.clone())],
            true
        ))
        .unwrap_err(),
        CodecError::Decode(_)
    ));
    // FORM size larger than input (truncated).
    let mut truncated = valid.clone();
    truncated[4..8].copy_from_slice(&0x00FF_FFFFu32.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&truncated).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Truncated chunk header inside FORM.
    let mut trailing = valid.clone();
    trailing.extend_from_slice(&[0, 0, 0]);
    let trailing_size = (trailing.len() - 8) as u32;
    trailing[4..8].copy_from_slice(&trailing_size.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&trailing).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Truncated chunk body.
    let mut short_body = valid.clone();
    let last = short_body.len() - 1;
    short_body.truncate(last);
    let short_body_size = (short_body.len() - 8) as u32;
    short_body[4..8].copy_from_slice(&short_body_size.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&short_body).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Missing terms.
    assert!(matches!(
        decode_aiff_pcm_extended(&build_form(b"AIFF", &[(&*b"COMM", comm.clone())], true))
            .unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_aiff_pcm_extended(&build_form(b"AIFF", &[(&*b"SSND", ssnd.clone())], true))
            .unwrap_err(),
        CodecError::Decode(_)
    ));
    // Duplicate chunks.
    assert!(matches!(
        decode_aiff_pcm_extended(&build_form(
            b"AIFF",
            &[
                (&*b"COMM", comm.clone()),
                (&*b"COMM", comm.clone()),
                (&*b"SSND", ssnd.clone())
            ],
            true
        ))
        .unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_aiff_pcm_extended(&build_form(
            b"AIFF",
            &[
                (&*b"COMM", comm.clone()),
                (&*b"SSND", ssnd.clone()),
                (&*b"SSND", ssnd.clone())
            ],
            true
        ))
        .unwrap_err(),
        CodecError::Decode(_)
    ));
    // Odd COMM length is malformed.
    let mut odd_comm = comm.clone();
    odd_comm.push(0);
    let odd_comm_bytes = minimal_aiff(odd_comm, ssnd.clone());
    assert!(matches!(
        decode_aiff_pcm_extended(&odd_comm_bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Odd SSND chunk without its pad byte at end of FORM.
    let odd_audio = FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 8,
        samples_interleaved_i32: vec![-1],
    };
    let odd_bytes = encode_aiff_pcm_extended(&odd_audio).unwrap();
    let mut missing_pad = odd_bytes.clone();
    missing_pad.pop();
    let missing_pad_size = (missing_pad.len() - 8) as u32;
    missing_pad[4..8].copy_from_slice(&missing_pad_size.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&missing_pad).unwrap_err(),
        CodecError::Decode(_)
    ));
    // An odd unknown chunk with a pad byte is accepted and ignored.
    let with_unknown = build_form(
        b"AIFF",
        &[
            (&*b"COMM", comm.clone()),
            (&*b"SSND", ssnd.clone()),
            (&*b"TEST", vec![7u8]),
        ],
        true,
    );
    assert_eq!(
        decode_aiff_pcm_extended(&with_unknown)
            .unwrap()
            .samples_interleaved_i32,
        vec![1, 2]
    );
    let without_pad = build_form(
        b"AIFF",
        &[
            (&*b"COMM", comm),
            (&*b"SSND", ssnd),
            (&*b"TEST", vec![7u8]),
        ],
        false,
    );
    assert!(matches!(
        decode_aiff_pcm_extended(&without_pad).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn aiff_comm_ssnd_and_limit_errors_are_typed() {
    let rate = encode_extended_rate(48_000);
    let good_comm = comm_payload(1, 2, 16, &rate);
    let good_ssnd = ssnd_payload(&[0, 1, 0, 2]);

    // Invalid channel counts.
    for channels in [0i16, -1, 9] {
        let bytes = minimal_aiff(
            comm_payload(channels, 2, 16, &rate),
            ssnd_payload(&[0; 8]),
        );
        assert!(matches!(
            decode_aiff_pcm_extended(&bytes).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
    }
    // Unsupported bit depth.
    for bits in [0i16, 12, 20, 64] {
        let bytes = minimal_aiff(comm_payload(1, 1, bits, &rate), ssnd_payload(&[0; 4]));
        assert!(matches!(
            decode_aiff_pcm_extended(&bytes).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
    // Frame count mismatch.
    let mismatch = minimal_aiff(comm_payload(1, 3, 16, &rate), good_ssnd.clone());
    assert!(matches!(
        decode_aiff_pcm_extended(&mismatch).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Sample rate outside 8-192 kHz.
    for bad_rate in [7_999u32, 192_001, 1_000_000] {
        let bytes = minimal_aiff(
            comm_payload(1, 1, 16, &encode_extended_rate(bad_rate)),
            ssnd_payload(&[0; 2]),
        );
        assert!(matches!(
            decode_aiff_pcm_extended(&bytes).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
    }
    // Malformed 80-bit extended sample rates.
    let bad_extended: [[u8; 10]; 5] = [
        [0; 10],
        [0x80, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0],
        [0x7F, 0xFF, 0x80, 0, 0, 0, 0, 0, 0, 0],
        [0x40, 0x0E, 0x00, 0, 0, 0, 0, 0, 0, 0],
        [0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 1],
    ];
    for extended in bad_extended {
        let bytes = minimal_aiff(
            comm_payload(1, 1, 16, &extended),
            ssnd_payload(&[0; 2]),
        );
        assert!(matches!(
            decode_aiff_pcm_extended(&bytes).unwrap_err(),
            CodecError::Decode(_)
        ));
    }
    // SSND offset beyond chunk and short SSND header.
    let mut huge_offset = good_ssnd.clone();
    huge_offset[0..4].copy_from_slice(&1000u32.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&minimal_aiff(good_comm.clone(), huge_offset)).unwrap_err(),
        CodecError::Decode(_)
    ));
    let short_ssnd = vec![0u8; 4];
    let raw = minimal_aiff(good_comm.clone(), short_ssnd);
    assert!(matches!(
        decode_aiff_pcm_extended(&raw).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Huge chunk size field creates a truncated-chunk error, never a panic.
    let mut huge_chunk = minimal_aiff(good_comm.clone(), good_ssnd);
    let ssnd_chunk_offset = 12 + 8 + 18;
    huge_chunk[ssnd_chunk_offset + 4..ssnd_chunk_offset + 8]
        .copy_from_slice(&0xFFFF_FFFEu32.to_be_bytes());
    assert!(matches!(
        decode_aiff_pcm_extended(&huge_chunk).unwrap_err(),
        CodecError::Decode(_)
    ));
    // AIFC COMM too short and compression name overflow.
    let short_aifc_comm = build_form(
        b"AIFC",
        &[(&*b"COMM", vec![0u8; 24]), (&*b"SSND", ssnd_payload(&[0; 2]))],
        true,
    );
    assert!(matches!(
        decode_aiff_pcm_extended(&short_aifc_comm).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut bad_name_comm = comm_payload(1, 1, 16, &rate);
    bad_name_comm.extend_from_slice(&1i16.to_be_bytes());
    bad_name_comm.extend_from_slice(b"NONE");
    bad_name_comm.push(200);
    let bad_name = build_form(
        b"AIFC",
        &[
            (&*b"COMM", bad_name_comm),
            (&*b"SSND", ssnd_payload(&[0; 2])),
        ],
        true,
    );
    assert!(matches!(
        decode_aiff_pcm_extended(&bad_name).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Encode validation errors.
    let bad_bits = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 12,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_aiff_pcm_extended(&bad_bits).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_channels = FlacAudio {
        sample_rate: 48_000,
        channels: 9,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 9],
    };
    assert!(matches!(
        encode_aiff_pcm_extended(&bad_channels).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let bad_rate = FlacAudio {
        sample_rate: 4_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_aiff_pcm_extended(&bad_rate).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let partial_frame = FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 3],
    };
    assert!(matches!(
        encode_aiff_pcm_extended(&partial_frame).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let out_of_range = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![40_000],
    };
    assert!(matches!(
        encode_aiff_pcm_extended(&out_of_range).unwrap_err(),
        CodecError::Encode(_)
    ));
}

// ---------------------------------------------------------------------------
// BMP
// ---------------------------------------------------------------------------

fn assemble_bmp(dib: &[u8], extra: &[u8], pixels: &[u8]) -> Vec<u8> {
    let pixel_offset = 14 + dib.len() + extra.len();
    let file_size = pixel_offset + pixels.len();
    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
    out.extend_from_slice(dib);
    out.extend_from_slice(extra);
    out.extend_from_slice(pixels);
    out
}

fn info_dib(
    width: i32,
    height: i32,
    bpp: u16,
    compression: u32,
    size_image: u32,
    clr_used: u32,
) -> Vec<u8> {
    let mut dib = Vec::with_capacity(40);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&width.to_le_bytes());
    dib.extend_from_slice(&height.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&bpp.to_le_bytes());
    dib.extend_from_slice(&compression.to_le_bytes());
    dib.extend_from_slice(&size_image.to_le_bytes());
    dib.extend_from_slice(&2_835i32.to_le_bytes());
    dib.extend_from_slice(&2_835i32.to_le_bytes());
    dib.extend_from_slice(&clr_used.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib
}

fn core_dib(width: u16, height: u16, bpp: u16) -> Vec<u8> {
    let mut dib = Vec::new();
    dib.extend_from_slice(&12u32.to_le_bytes());
    dib.extend_from_slice(&width.to_le_bytes());
    dib.extend_from_slice(&height.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&bpp.to_le_bytes());
    dib
}

fn masks_bytes(red: u32, green: u32, blue: u32, alpha: u32) -> Vec<u8> {
    let mut masks = Vec::new();
    masks.extend_from_slice(&red.to_le_bytes());
    masks.extend_from_slice(&green.to_le_bytes());
    masks.extend_from_slice(&blue.to_le_bytes());
    masks.extend_from_slice(&alpha.to_le_bytes());
    masks
}

#[test]
fn bmp_encode_decode_round_trips_rgba_alpha_and_is_deterministic() {
    let width = 5u32;
    let height = 3u32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 50 + 7) as u8,
                (y * 80 + 3) as u8,
                ((x + y) * 30) as u8,
                match (x + y) % 4 {
                    0 => 0,
                    1 => 128,
                    2 => 255,
                    _ => 42,
                },
            ]);
        }
    }
    let frame = Frame::new(width, height, rgba).unwrap();
    let first = encode_bmp(&frame).expect("encode BMP");
    let second = encode_bmp(&frame).expect("encode BMP again");
    assert_eq!(first, second, "BMP encoding must be deterministic");
    assert_eq!(&first[0..2], b"BM");
    assert_eq!(first.len(), 122 + (width * height * 4) as usize);
    let decoded = decode_bmp(&first).expect("decode BMP");
    assert_eq!(decoded, frame, "32-bit BGRA BMP must preserve RGBA alpha");
    let info = probe_media(&first).expect("probe BMP");
    assert_eq!(info.container, ContainerFormat::Bmp);
    assert_eq!(info.width, Some(width));
    assert_eq!(info.height, Some(height));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("bmp"));

    let single = Frame::new(1, 1, vec![1, 2, 3, 0]).unwrap();
    let encoded = encode_bmp(&single).unwrap();
    assert_eq!(decode_bmp(&encoded).unwrap(), single);
}

#[test]
fn bmp_24_bit_bottom_up_top_down_padding_and_core_header_decode() {
    let top_row = [[10u8, 20, 30], [40, 50, 60], [70, 80, 90]];
    let bottom_row = [[11u8, 21, 31], [41, 51, 61], [71, 81, 91]];
    // Each 3-pixel BGR row is 9 bytes + 3 bytes padding = 12 bytes.
    let mut bottom_up_pixels = Vec::new();
    for row in [bottom_row, top_row] {
        for [r, g, b] in row {
            bottom_up_pixels.extend_from_slice(&[b, g, r]);
        }
        bottom_up_pixels.extend_from_slice(&[0, 0, 0]);
    }
    let bottom_up = assemble_bmp(
        &info_dib(3, 2, 24, 0, 0, 0),
        &[],
        &bottom_up_pixels,
    );
    let decoded = decode_bmp(&bottom_up).expect("decode bottom-up 24-bit BMP");
    assert_eq!(decoded.width(), 3);
    assert_eq!(decoded.height(), 2);
    assert_eq!(&decoded.rgba()[0..4], &[10, 20, 30, 255]);
    assert_eq!(&decoded.rgba()[8..12], &[70, 80, 90, 255]);
    assert_eq!(&decoded.rgba()[12..16], &[11, 21, 31, 255]);
    assert_eq!(&decoded.rgba()[20..24], &[71, 81, 91, 255]);
    assert!(decoded.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

    let mut top_down_pixels = Vec::new();
    for row in [top_row, bottom_row] {
        for [r, g, b] in row {
            top_down_pixels.extend_from_slice(&[b, g, r]);
        }
        top_down_pixels.extend_from_slice(&[9, 9, 9]);
    }
    let top_down = assemble_bmp(
        &info_dib(3, -2, 24, 0, 0, 0),
        &[],
        &top_down_pixels,
    );
    assert_eq!(decode_bmp(&top_down).unwrap(), decoded);

    // BITMAPCOREHEADER 24-bit with 2 pixels: 6 bytes + 2 padding.
    let core24 = assemble_bmp(
        &core_dib(2, 1, 24),
        &[],
        &[1, 2, 3, 4, 5, 6, 0xAA, 0xBB],
    );
    let decoded = decode_bmp(&core24).expect("decode core 24-bit BMP");
    assert_eq!(decoded.rgba(), &[3, 2, 1, 255, 6, 5, 4, 255]);
}

#[test]
fn bmp_8_bit_palette_core_and_info_decode() {
    let mut palette = Vec::new();
    palette.extend_from_slice(&[10, 20, 30, 99]); // BGRA with non-zero reserved byte
    palette.extend_from_slice(&[40, 50, 60, 0]);
    let info8 = assemble_bmp(
        &info_dib(2, -2, 8, 0, 0, 2),
        &palette,
        &[0, 1, 7, 7, 1, 0, 7, 7],
    );
    let decoded = decode_bmp(&info8).expect("decode top-down 8-bit BMP");
    assert_eq!(
        decoded.rgba(),
        &[30, 20, 10, 255, 60, 50, 40, 255, 60, 50, 40, 255, 30, 20, 10, 255]
    );

    let mut core_palette = vec![0u8; 768];
    core_palette[0..3].copy_from_slice(&[1, 2, 3]);
    core_palette[3..6].copy_from_slice(&[4, 5, 6]);
    let core8 = assemble_bmp(
        &core_dib(2, 1, 8),
        &core_palette,
        &[0, 1, 0xAA, 0xBB],
    );
    let decoded = decode_bmp(&core8).expect("decode core 8-bit BMP");
    assert_eq!(decoded.rgba(), &[3, 2, 1, 255, 6, 5, 4, 255]);

    // Palette index beyond clrUsed is rejected.
    let mut small_palette = Vec::new();
    small_palette.extend_from_slice(&[10, 20, 30, 0]);
    let out_of_range = assemble_bmp(
        &info_dib(1, 1, 8, 0, 0, 1),
        &small_palette,
        &[1, 0, 0, 0],
    );
    assert!(matches!(
        decode_bmp(&out_of_range).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn bmp_16_bit_555_565_and_32_bit_alpha_mask_rules() {
    // BI_RGB 16-bit defaults to 555. Width 3 -> stride 8 (6 bytes + 2 pad).
    let bmp555 = assemble_bmp(
        &info_dib(3, 1, 16, 0, 0, 0),
        &[],
        &[0x00, 0x7C, 0xE0, 0x03, 0x1F, 0x00, 0xAA, 0xBB],
    );
    let decoded = decode_bmp(&bmp555).expect("decode 555 BMP");
    assert_eq!(
        decoded.rgba(),
        &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]
    );

    // BI_BITFIELDS 16-bit 565 masks follow a 40-byte header.
    let masks = masks_bytes(0xF800, 0x07E0, 0x001F, 0);
    let bmp565 = assemble_bmp(
        &info_dib(3, 1, 16, 3, 0, 0),
        &masks,
        &[0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0xAA, 0xBB],
    );
    let decoded = decode_bmp(&bmp565).expect("decode 565 BMP");
    assert_eq!(
        decoded.rgba(),
        &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255]
    );

    // BI_RGB 32-bit ignores the fourth byte and decodes opaque.
    for alpha_byte in [0u8, 128] {
        let bmp32 = assemble_bmp(
            &info_dib(1, 1, 32, 0, 0, 0),
            &[],
            &[10, 20, 30, alpha_byte],
        );
        let decoded = decode_bmp(&bmp32).expect("decode BI_RGB 32-bit BMP");
        assert_eq!(decoded.rgba(), &[30, 20, 10, 255]);
    }

    // BITMAPINFOHEADER BI_BITFIELDS 32-bit with RGB masks only (no alpha mask)
    // decodes opaque even when the fourth byte is non-zero.
    let rgb_masks = masks_bytes(0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0);
    let bmp32_fields = assemble_bmp(
        &info_dib(1, 1, 32, 3, 0, 0),
        &rgb_masks,
        &[1, 2, 3, 0xAA],
    );
    let decoded = decode_bmp(&bmp32_fields).expect("decode BITFIELDS 32-bit BMP");
    assert_eq!(decoded.rgba(), &[3, 2, 1, 255]);
}

#[test]
fn bmp_malformed_truncated_and_limit_errors_are_typed() {
    let good = encode_bmp(&Frame::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap()).unwrap();
    assert!(matches!(
        decode_bmp(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_bmp(b"BM").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_bmp(b"not a bmp file").unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut truncated = good.clone();
    truncated.pop();
    assert!(matches!(
        decode_bmp(&truncated).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut huge_file_size = good.clone();
    huge_file_size[2..6].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    assert!(matches!(
        decode_bmp(&huge_file_size).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut bad_offset = good.clone();
    bad_offset[10..14].copy_from_slice(&20u32.to_le_bytes());
    assert!(matches!(
        decode_bmp(&bad_offset).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut tiny_dib = good.clone();
    tiny_dib[14..18].copy_from_slice(&20u32.to_le_bytes());
    assert!(matches!(
        decode_bmp(&tiny_dib).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Unsupported compression and bit depths.
    let rle8 = assemble_bmp(&info_dib(2, 1, 8, 1, 0, 2), &[0u8; 8], &[0u8; 4]);
    assert!(matches!(
        decode_bmp(&rle8).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let embedded = assemble_bmp(&info_dib(1, 1, 24, 4, 0, 0), &[], &[0u8; 4]);
    assert!(matches!(
        decode_bmp(&embedded).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bits1 = assemble_bmp(&info_dib(8, 1, 1, 0, 0, 0), &[0u8; 8], &[0u8; 4]);
    assert!(matches!(
        decode_bmp(&bits1).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let core16 = assemble_bmp(&core_dib(1, 1, 16), &[], &[0u8; 4]);
    assert!(matches!(
        decode_bmp(&core16).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Dimension limits.
    let too_wide = assemble_bmp(&info_dib(16_385, 1, 24, 0, 0, 0), &[], &[]);
    assert!(matches!(
        decode_bmp(&too_wide).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let too_many_pixels = assemble_bmp(&info_dib(10_000, 10_000, 24, 0, 0, 0), &[], &[]);
    assert!(matches!(
        decode_bmp(&too_many_pixels).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let zero_width = assemble_bmp(&info_dib(0, 1, 24, 0, 0, 0), &[], &[]);
    assert!(matches!(
        decode_bmp(&zero_width).unwrap_err(),
        CodecError::Decode(_)
    ));
    let zero_height = assemble_bmp(&info_dib(1, 0, 24, 0, 0, 0), &[], &[]);
    assert!(matches!(
        decode_bmp(&zero_height).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Truncated pixel data and sizeImage mismatch.
    let truncated_pixels = assemble_bmp(&info_dib(2, 2, 24, 0, 0, 0), &[], &[0u8; 8]);
    assert!(matches!(
        decode_bmp(&truncated_pixels).unwrap_err(),
        CodecError::Decode(_)
    ));
    let small_size_image = assemble_bmp(&info_dib(1, 1, 24, 0, 2, 0), &[], &[0u8; 4]);
    assert!(matches!(
        decode_bmp(&small_size_image).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Truncated palette.
    let truncated_palette = assemble_bmp(
        &info_dib(1, 1, 8, 0, 0, 256),
        &[0u8; 8],
        &[0u8; 4],
    );
    assert!(matches!(
        decode_bmp(&truncated_palette).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Invalid masks: overlapping, non-contiguous, and zero color mask.
    let overlapping = assemble_bmp(
        &info_dib(1, 1, 32, 3, 0, 0),
        &masks_bytes(0x00FF_0000, 0x00FF_0000, 0x0000_00FF, 0),
        &[0u8; 4],
    );
    assert!(matches!(
        decode_bmp(&overlapping).unwrap_err(),
        CodecError::Decode(_)
    ));
    let non_contiguous = assemble_bmp(
        &info_dib(1, 1, 32, 3, 0, 0),
        &masks_bytes(0x0F0F_0000, 0x0000_FF00, 0x0000_00FF, 0),
        &[0u8; 4],
    );
    assert!(matches!(
        decode_bmp(&non_contiguous).unwrap_err(),
        CodecError::Decode(_)
    ));
    let zero_mask = assemble_bmp(
        &info_dib(1, 1, 32, 3, 0, 0),
        &masks_bytes(0, 0x0000_FF00, 0x0000_00FF, 0),
        &[0u8; 4],
    );
    assert!(matches!(
        decode_bmp(&zero_mask).unwrap_err(),
        CodecError::Decode(_)
    ));
    let bad_bit_depth_masks = assemble_bmp(
        &info_dib(1, 1, 24, 3, 0, 0),
        &masks_bytes(0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0),
        &[0u8; 4],
    );
    assert!(matches!(
        decode_bmp(&bad_bit_depth_masks).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Encoder limit.
    let oversized = Frame::black(16_385, 1).unwrap();
    assert!(matches!(
        encode_bmp(&oversized).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}
