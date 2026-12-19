//! M35 codec coverage: CAF lpcm audio and extended WAV (IEEE float,
//! WAVE_FORMAT_EXTENSIBLE, RF64/ds64).

use ninocut_codec::{
    decode_caf_float, decode_caf_pcm16, decode_caf_pcm_extended, decode_wav_float,
    decode_wav_pcm16, decode_wav_pcm_extended, encode_caf_float, encode_caf_float32,
    encode_caf_float64, encode_caf_pcm16, encode_caf_pcm_extended, encode_wav_float,
    encode_wav_float32, encode_wav_float64, encode_wav_pcm16, encode_wav_pcm_extended,
    probe_media, AudioBuffer, CodecError, ContainerFormat, FlacAudio, FloatAudio,
    MAX_CAF_INPUT_BYTES, MAX_CAF_OUTPUT_BYTES, MAX_CAF_SAMPLES, MAX_WAV_INPUT_BYTES,
    MAX_WAV_OUTPUT_BYTES, MAX_WAV_SAMPLES,
};

const PCM_GUID: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];
const FLOAT_GUID: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

fn reference_float_to_pcm32(value: f64) -> i32 {
    let scaled = (value.clamp(-1.0, 1.0) * 2_147_483_648.0f64).round();
    scaled.clamp(-2_147_483_648.0, 2_147_483_647.0) as i32
}

fn push_chunk(out: &mut Vec<u8>, id: &[u8], body: &[u8], size_override: Option<i64>) {
    out.extend_from_slice(id);
    let size = size_override.unwrap_or(body.len() as i64);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(body);
}

fn caf_with(chunks: &[(&[u8], Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"caff");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    for (id, body) in chunks {
        push_chunk(&mut out, id, body, None);
    }
    out
}

fn caf_desc(
    sample_rate: f64,
    channels: u32,
    bits: u32,
    is_float: bool,
    little_endian: bool,
    bytes_per_packet: u32,
    frames_per_packet: u32,
) -> Vec<u8> {
    let mut desc = Vec::with_capacity(32);
    desc.extend_from_slice(&sample_rate.to_be_bytes());
    desc.extend_from_slice(b"lpcm");
    let mut flags = 0u32;
    if is_float {
        flags |= 1;
    }
    if little_endian {
        flags |= 2;
    }
    desc.extend_from_slice(&flags.to_be_bytes());
    desc.extend_from_slice(&bytes_per_packet.to_be_bytes());
    desc.extend_from_slice(&frames_per_packet.to_be_bytes());
    desc.extend_from_slice(&channels.to_be_bytes());
    desc.extend_from_slice(&bits.to_be_bytes());
    desc
}

fn caf_data(audio: &[u8], edit_count: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(4 + audio.len());
    data.extend_from_slice(&edit_count.to_be_bytes());
    data.extend_from_slice(audio);
    data
}

fn simple_caf(desc: Vec<u8>, audio: &[u8]) -> Vec<u8> {
    caf_with(&[
        (&b"desc"[..], desc),
        (&b"data"[..], caf_data(audio, 0)),
    ])
}

fn int_bytes(samples: &[i32], bits: u32, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for &sample in samples {
        match bits {
            8 => out.push(sample as i8 as u8),
            16 => {
                let value = sample as i16;
                if little_endian {
                    out.extend_from_slice(&value.to_le_bytes());
                } else {
                    out.extend_from_slice(&value.to_be_bytes());
                }
            }
            24 => {
                if little_endian {
                    let raw = sample.to_le_bytes();
                    out.extend_from_slice(&raw[0..3]);
                } else {
                    let raw = sample.to_be_bytes();
                    out.extend_from_slice(&raw[1..4]);
                }
            }
            32 => {
                if little_endian {
                    out.extend_from_slice(&sample.to_le_bytes());
                } else {
                    out.extend_from_slice(&sample.to_be_bytes());
                }
            }
            other => panic!("unsupported test bit depth {other}"),
        }
    }
    out
}

fn float32_bytes(samples: &[f32], little_endian: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for &sample in samples {
        if little_endian {
            out.extend_from_slice(&sample.to_le_bytes());
        } else {
            out.extend_from_slice(&sample.to_be_bytes());
        }
    }
    out
}

fn float64_bytes(samples: &[f64], little_endian: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for &sample in samples {
        if little_endian {
            out.extend_from_slice(&sample.to_le_bytes());
        } else {
            out.extend_from_slice(&sample.to_be_bytes());
        }
    }
    out
}

fn wav_fmt_plain(
    tag: u16,
    channels: u16,
    sample_rate: u32,
    bits: u16,
    block_align_override: Option<u16>,
) -> Vec<u8> {
    let block_align = block_align_override.unwrap_or(channels * (bits / 8));
    let byte_rate = sample_rate * u32::from(block_align);
    let mut fmt = Vec::with_capacity(16);
    fmt.extend_from_slice(&tag.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    fmt
}

fn wav_fmt_extensible(
    channels: u16,
    sample_rate: u32,
    bits: u16,
    valid_bits: u16,
    channel_mask: u32,
    is_float: bool,
    block_align_override: Option<u16>,
) -> Vec<u8> {
    let block_align = block_align_override.unwrap_or(channels * (bits / 8));
    let byte_rate = sample_rate * u32::from(block_align);
    let mut fmt = Vec::with_capacity(40);
    fmt.extend_from_slice(&0xFFFEu16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    fmt.extend_from_slice(&22u16.to_le_bytes());
    fmt.extend_from_slice(&valid_bits.to_le_bytes());
    fmt.extend_from_slice(&channel_mask.to_le_bytes());
    fmt.extend_from_slice(if is_float { &FLOAT_GUID } else { &PCM_GUID });
    fmt
}

fn riff_from_chunks(chunks: &[(&[u8], Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    for (id, payload) in chunks {
        body.extend_from_slice(id);
        body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        body.extend_from_slice(payload);
        if payload.len() & 1 == 1 {
            body.push(0);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn plain_wav(fmt: &[u8], data: &[u8]) -> Vec<u8> {
    riff_from_chunks(&[(&b"fmt "[..], fmt.to_vec()), (&b"data"[..], data.to_vec())])
}

fn build_rf64(fmt: &[u8], data: &[u8], table_for_fmt: bool) -> Vec<u8> {
    let table_len = if table_for_fmt { 1u32 } else { 0u32 };
    let ds64_body_len = 28 + table_len as usize * 12;
    let total = 12
        + 8
        + ds64_body_len
        + 8
        + fmt.len()
        + 8
        + data.len()
        + (data.len() & 1);
    let riff_size = (total - 8) as u64;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"RF64");
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"ds64");
    out.extend_from_slice(&(ds64_body_len as u32).to_le_bytes());
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&table_len.to_le_bytes());
    if table_for_fmt {
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&(fmt.len() as u64).to_le_bytes());
    }
    out.extend_from_slice(b"fmt ");
    if table_for_fmt {
        out.extend_from_slice(&u32::MAX.to_le_bytes());
    } else {
        out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(fmt);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(data);
    if data.len() & 1 == 1 {
        out.push(0);
    }
    out
}

fn sample_audio(bits: u8, channels: u16, rate: u32, frames: usize) -> FlacAudio {
    let (minimum, maximum) = match bits {
        8 => (-128i32, 127i32),
        16 => (i32::from(i16::MIN), i32::from(i16::MAX)),
        24 => (-8_388_608, 8_388_607),
        _ => (i32::MIN, i32::MAX),
    };
    let count = frames * usize::from(channels);
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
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
    FlacAudio {
        sample_rate: rate,
        channels,
        bits_per_sample: bits,
        samples_interleaved_i32: samples,
    }
}

// ---------------------------------------------------------------------------
// CAF
// ---------------------------------------------------------------------------

#[test]
fn caf_extended_round_trips_bit_depths_channels_rates_and_is_deterministic() {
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
        let audio = sample_audio(bits, channels, rate, frames);
        let bytes = encode_caf_pcm_extended(&audio).expect("encode CAF");
        assert_eq!(
            bytes,
            encode_caf_pcm_extended(&audio).expect("encode CAF again"),
            "CAF encoding must be deterministic"
        );
        assert_eq!(&bytes[0..4], b"caff");
        assert_eq!(&bytes[4..8], &[0, 1, 0, 0]);
        assert_eq!(&bytes[8..12], b"desc");
        assert_eq!(&bytes[12..20], &32i64.to_be_bytes());
        assert_eq!(&bytes[20..28], &f64::from(rate).to_be_bytes());
        assert_eq!(&bytes[28..32], b"lpcm");
        assert_eq!(&bytes[32..36], &2u32.to_be_bytes());
        assert_eq!(
            &bytes[36..40],
            &(u32::from(channels) * u32::from(bits / 8)).to_be_bytes()
        );
        assert_eq!(&bytes[40..44], &1u32.to_be_bytes());
        assert_eq!(&bytes[44..48], &u32::from(channels).to_be_bytes());
        assert_eq!(&bytes[48..52], &u32::from(bits).to_be_bytes());
        assert_eq!(&bytes[52..56], b"data");
        assert_eq!(&bytes[64..68], &0u32.to_be_bytes(), "edit count must be zero");
        let decoded = decode_caf_pcm_extended(&bytes).expect("decode CAF");
        assert_eq!(decoded, audio);
        let info = probe_media(&bytes).expect("probe CAF");
        assert_eq!(info.container, ContainerFormat::Caf);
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
fn caf_pcm16_audio_buffer_round_trips_and_rejects_other_depths() {
    let samples = vec![-32768, 32767, -1, 0, 1, 12_345, -12_345, 255];
    let audio = AudioBuffer::new(44_100, 2, samples.clone()).expect("audio buffer");
    let bytes = encode_caf_pcm16(&audio).expect("encode CAF PCM16");
    assert_eq!(
        bytes,
        encode_caf_pcm16(&audio).expect("encode CAF PCM16 again")
    );
    let decoded = decode_caf_pcm16(&bytes).expect("decode CAF PCM16");
    assert_eq!(decoded.sample_rate(), 44_100);
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.samples(), samples.as_slice());
    let extended = decode_caf_pcm_extended(&bytes).expect("decode extended CAF");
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
    let bytes24 = encode_caf_pcm_extended(&audio24).unwrap();
    assert!(matches!(
        decode_caf_pcm16(&bytes24).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn caf_decodes_big_and_little_endian_integer_and_float_with_unknown_chunks() {
    // Signed 8-bit integer.
    let desc8 = caf_desc(48_000.0, 1, 8, false, false, 1, 1);
    let bytes8 = simple_caf(desc8, &[0x80, 0xff, 0x00, 0x7f]);
    assert_eq!(
        decode_caf_pcm_extended(&bytes8)
            .unwrap()
            .samples_interleaved_i32,
        vec![-128, -1, 0, 127]
    );

    // Big-endian 24-bit stereo and little-endian 32-bit mono.
    let samples24 = [-8_388_608i32, 8_388_607, -1, 1, 0x12_3456, -0x12_3456];
    let desc24 = caf_desc(44_100.0, 2, 24, false, false, 6, 1);
    let bytes24 = simple_caf(desc24, &int_bytes(&samples24, 24, false));
    let decoded24 = decode_caf_pcm_extended(&bytes24).unwrap();
    assert_eq!(decoded24.bits_per_sample, 24);
    assert_eq!(decoded24.channels, 2);
    assert_eq!(decoded24.samples_interleaved_i32, samples24);

    let samples32 = [i32::MIN, -1, 0, 1, i32::MAX];
    let desc32 = caf_desc(48_000.0, 1, 32, false, true, 4, 1);
    let bytes32 = simple_caf(desc32, &int_bytes(&samples32, 32, true));
    let decoded32 = decode_caf_pcm_extended(&bytes32).unwrap();
    assert_eq!(decoded32.bits_per_sample, 32);
    assert_eq!(decoded32.samples_interleaved_i32, samples32);

    // Float32 big-endian and little-endian.
    let floats32: [f32; 7] = [0.0, 1.0, -1.0, 0.5, 1.25, -1.5, -0.25];
    for little in [false, true] {
        let desc = caf_desc(48_000.0, 1, 32, true, little, 4, 1);
        let bytes = simple_caf(desc, &float32_bytes(&floats32, little));
        let float = decode_caf_float(&bytes).unwrap();
        assert_eq!(float.bits_per_sample, 32);
        let expected_floats: Vec<f64> = floats32.iter().map(|v| f64::from(*v)).collect();
        assert_eq!(float.samples_interleaved_f64, expected_floats);
        let expected_pcm: Vec<i32> = expected_floats
            .iter()
            .map(|value| reference_float_to_pcm32(*value))
            .collect();
        let decoded = decode_caf_pcm_extended(&bytes).unwrap();
        assert_eq!(decoded.bits_per_sample, 32);
        assert_eq!(decoded.samples_interleaved_i32, expected_pcm);
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Caf);
        assert_eq!(info.audio_codec.as_deref(), Some("float"));
    }

    // Float64 rounding and clamping, both endian orders.
    let tie = 1.5 / 2_147_483_648.0f64;
    let floats64 = [-1.0, -0.5, 0.0, 0.5, 1.0, tie, -tie, 2.0, -3.0];
    for little in [false, true] {
        let desc = caf_desc(96_000.0, 1, 64, true, little, 8, 1);
        let bytes = simple_caf(desc, &float64_bytes(&floats64, little));
        let float = decode_caf_float(&bytes).unwrap();
        assert_eq!(float.bits_per_sample, 64);
        assert_eq!(float.samples_interleaved_f64, floats64);
        let expected_pcm: Vec<i32> = floats64
            .iter()
            .map(|value| reference_float_to_pcm32(*value))
            .collect();
        assert_eq!(
            decode_caf_pcm_extended(&bytes)
                .unwrap()
                .samples_interleaved_i32,
            expected_pcm
        );
        assert_eq!(expected_pcm[5], 2);
        assert_eq!(expected_pcm[6], -2);
        assert_eq!(expected_pcm[7], i32::MAX);
        assert_eq!(expected_pcm[8], i32::MIN);
    }

    // Unknown chunks before, between, and after desc/data (odd sizes, no padding).
    let desc = caf_desc(48_000.0, 1, 16, false, false, 2, 1);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"caff");
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    push_chunk(&mut bytes, b"free", &[9, 8, 7], None);
    push_chunk(&mut bytes, b"desc", &desc, None);
    push_chunk(&mut bytes, b"pakt", &[1, 2, 3, 4, 5], None);
    push_chunk(
        &mut bytes,
        b"data",
        &caf_data(&int_bytes(&[0x0102, -2], 16, false), 3),
        None,
    );
    push_chunk(&mut bytes, b"info", &[0xaa], None);
    let decoded = decode_caf_pcm_extended(&bytes).unwrap();
    assert_eq!(decoded.samples_interleaved_i32, vec![0x0102, -2]);
    assert_eq!(probe_media(&bytes).unwrap().audio_sample_frames, Some(2));

    // A data chunk with size -1 extends to end of file.
    let desc = caf_desc(48_000.0, 1, 16, false, true, 2, 1);
    let mut sentinel = Vec::new();
    sentinel.extend_from_slice(b"caff");
    sentinel.extend_from_slice(&1u16.to_be_bytes());
    sentinel.extend_from_slice(&0u16.to_be_bytes());
    push_chunk(&mut sentinel, b"desc", &desc, None);
    push_chunk(
        &mut sentinel,
        b"data",
        &caf_data(&int_bytes(&[321, -123], 16, true), 0),
        Some(-1),
    );
    assert_eq!(
        decode_caf_pcm_extended(&sentinel)
            .unwrap()
            .samples_interleaved_i32,
        vec![321, -123]
    );
}

#[test]
fn caf_malformed_headers_chunks_and_limits_are_typed() {
    let desc = caf_desc(48_000.0, 1, 16, false, true, 2, 1);
    let audio = int_bytes(&[1, -1], 16, true);
    let valid = simple_caf(desc.clone(), &audio);
    assert_eq!(
        decode_caf_pcm_extended(&valid).unwrap().samples_interleaved_i32,
        vec![1, -1]
    );

    assert!(matches!(
        decode_caf_pcm_extended(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_pcm_extended(b"RIFF\0\0\0\0WAVE").unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_pcm_extended(b"caff\0\x01\0").unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut bad_version = valid.clone();
    bad_version[4..6].copy_from_slice(&2u16.to_be_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&bad_version).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut bad_flags = valid.clone();
    bad_flags[6..8].copy_from_slice(&1u16.to_be_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&bad_flags).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut short_chunk_header = valid[..8].to_vec();
    short_chunk_header.extend_from_slice(b"desc");
    assert!(matches!(
        decode_caf_pcm_extended(&short_chunk_header).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Missing or duplicate desc/data chunks and bad desc size.
    assert!(matches!(
        decode_caf_pcm_extended(&caf_with(&[(&b"data"[..], caf_data(&audio, 0))])).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_pcm_extended(&caf_with(&[(&b"desc"[..], desc.clone())])).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_pcm_extended(&caf_with(&[
            (&b"desc"[..], desc.clone()),
            (&b"desc"[..], desc.clone()),
            (&b"data"[..], caf_data(&audio, 0)),
        ]))
        .unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_pcm_extended(&caf_with(&[
            (&b"desc"[..], desc.clone()),
            (&b"data"[..], caf_data(&audio, 0)),
            (&b"data"[..], caf_data(&audio, 0)),
        ]))
        .unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut short_desc = desc.clone();
    short_desc.pop();
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(short_desc, &audio)).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut long_desc = desc.clone();
    long_desc.push(0);
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(long_desc, &audio)).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Chunk size validation: negative other than -1, declared past EOF, short data.
    let mut bad_size = {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"caff");
        bytes.extend_from_slice(&1u16.to_be_bytes());
        bytes.extend_from_slice(&0u16.to_be_bytes());
        bytes.extend_from_slice(b"desc");
        bytes.extend_from_slice(&(-2i64).to_be_bytes());
        bytes
    };
    assert!(matches!(
        decode_caf_pcm_extended(&bad_size).unwrap_err(),
        CodecError::Decode(_)
    ));
    bad_size[12..20].copy_from_slice(&(1000i64).to_be_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&bad_size).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Short data chunk payload (fewer than 4 edit-count bytes).
    let mut short_data = Vec::new();
    short_data.extend_from_slice(b"caff");
    short_data.extend_from_slice(&1u16.to_be_bytes());
    short_data.extend_from_slice(&0u16.to_be_bytes());
    push_chunk(&mut short_data, b"desc", &desc, None);
    push_chunk(&mut short_data, b"data", &[0, 0, 0], None);
    assert!(matches!(
        decode_caf_pcm_extended(&short_data).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Data not a whole number of sample frames.
    let desc_stereo = caf_desc(48_000.0, 2, 16, false, true, 4, 1);
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(desc_stereo, &[0, 1, 2])).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Unsupported format, flags, and depth/geometry.
    let mut desc_alac = desc.clone();
    desc_alac[8..12].copy_from_slice(b"alac");
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(desc_alac, &audio)).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut desc_bad_flags = desc.clone();
    desc_bad_flags[12..16].copy_from_slice(&4u32.to_be_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(desc_bad_flags, &audio)).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    for bits in [12u32, 20, 64] {
        let bad = caf_desc(48_000.0, 1, bits, false, true, bits / 8, 1);
        assert!(matches!(
            decode_caf_pcm_extended(&simple_caf(bad, &audio)).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
    for bits in [8u32, 16, 48, 128] {
        let bad = caf_desc(48_000.0, 1, bits, true, true, bits / 8, 1);
        assert!(matches!(
            decode_caf_pcm_extended(&simple_caf(bad, &audio)).unwrap_err(),
            CodecError::Unsupported(_)
        ));
    }
    for channels in [0u32, 9, 100] {
        let bad = caf_desc(48_000.0, channels, 16, false, true, 2, 1);
        assert!(matches!(
            decode_caf_pcm_extended(&simple_caf(bad, &audio)).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
    }
    let bad_fpp = caf_desc(48_000.0, 1, 16, false, true, 2, 2);
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(bad_fpp, &audio)).unwrap_err(),
        CodecError::Decode(_)
    ));
    let bad_bpp = caf_desc(48_000.0, 1, 16, false, true, 4, 1);
    assert!(matches!(
        decode_caf_pcm_extended(&simple_caf(bad_bpp, &audio)).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Sample rate validation.
    for bad_rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 44_100.5] {
        let bad = caf_desc(bad_rate, 1, 16, false, true, 2, 1);
        assert!(matches!(
            decode_caf_pcm_extended(&simple_caf(bad, &audio)).unwrap_err(),
            CodecError::Decode(_)
        ));
    }
    for bad_rate in [0.0, -48_000.0, 1.0e12] {
        let bad = caf_desc(bad_rate, 1, 16, false, true, 2, 1);
        assert!(matches!(
            decode_caf_pcm_extended(&simple_caf(bad, &audio)).unwrap_err(),
            CodecError::InvalidFrame(_)
        ));
    }

    // Non-finite float samples are rejected.
    let desc_float = caf_desc(48_000.0, 1, 32, true, false, 4, 1);
    let nan_bytes = simple_caf(desc_float.clone(), &f32::NAN.to_be_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&nan_bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_float(&nan_bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    let desc_float64 = caf_desc(48_000.0, 1, 64, true, true, 8, 1);
    let inf_bytes = simple_caf(desc_float64, &f64::INFINITY.to_le_bytes());
    assert!(matches!(
        decode_caf_pcm_extended(&inf_bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_caf_float(&inf_bytes).unwrap_err(),
        CodecError::Decode(_)
    ));

    // 64,000,000-sample decode bound (8-bit mono requires 64,000,001 data bytes).
    assert_eq!(MAX_CAF_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_CAF_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_CAF_SAMPLES, 64_000_000);
    let desc_limit = caf_desc(8_000.0, 1, 8, false, false, 1, 1);
    let oversized = vec![0u8; MAX_CAF_SAMPLES + 1];
    let bytes_limit = simple_caf(desc_limit, &oversized);
    assert!(matches!(
        decode_caf_pcm_extended(&bytes_limit).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Encode validation.
    let bad_bits = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 12,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_caf_pcm_extended(&bad_bits).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_channels = FlacAudio {
        sample_rate: 48_000,
        channels: 9,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 9],
    };
    assert!(matches!(
        encode_caf_pcm_extended(&bad_channels).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let bad_rate = FlacAudio {
        sample_rate: 0,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_caf_pcm_extended(&bad_rate).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let partial_frame = FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 3],
    };
    assert!(matches!(
        encode_caf_pcm_extended(&partial_frame).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let out_of_range = FlacAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![40_000],
    };
    assert!(matches!(
        encode_caf_pcm_extended(&out_of_range).unwrap_err(),
        CodecError::Encode(_)
    ));
    let bad_float = FloatAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_f64: vec![0.0],
    };
    assert!(matches!(
        encode_caf_float(&bad_float).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let nonfinite_float = FloatAudio {
        sample_rate: 48_000,
        channels: 1,
        bits_per_sample: 32,
        samples_interleaved_f64: vec![f64::NAN],
    };
    assert!(matches!(
        encode_caf_float(&nonfinite_float).unwrap_err(),
        CodecError::Encode(_)
    ));
    let short_float = FloatAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 32,
        samples_interleaved_f64: vec![0.0; 3],
    };
    assert!(matches!(
        encode_caf_float(&short_float).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_caf_float32(&bad_bits).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn caf_float_encode_round_trips_and_uses_documented_rounding() {
    let audio16 = FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![-32768, 32767, -1, 0, 1, 16384],
    };
    let bytes32 = encode_caf_float32(&audio16).expect("encode CAF float32");
    assert_eq!(
        bytes32,
        encode_caf_float32(&audio16).expect("encode CAF float32 again")
    );
    assert_eq!(&bytes32[0..4], b"caff");
    assert_eq!(&bytes32[28..32], b"lpcm");
    assert_eq!(&bytes32[32..36], &3u32.to_be_bytes());
    assert_eq!(&bytes32[36..40], &8u32.to_be_bytes());
    assert_eq!(&bytes32[48..52], &32u32.to_be_bytes());
    let decoded_float = decode_caf_float(&bytes32).unwrap();
    assert_eq!(decoded_float.bits_per_sample, 32);
    assert_eq!(decoded_float.channels, 2);
    let expected32: Vec<f64> = audio16
        .samples_interleaved_i32
        .iter()
        .map(|sample| f64::from((f64::from(*sample) / 32_768.0) as f32))
        .collect();
    assert_eq!(decoded_float.samples_interleaved_f64, expected32);
    let decoded_pcm = decode_caf_pcm_extended(&bytes32).unwrap();
    assert_eq!(decoded_pcm.bits_per_sample, 32);
    assert_eq!(
        decoded_pcm.samples_interleaved_i32,
        audio16
            .samples_interleaved_i32
            .iter()
            .map(|sample| sample << 16)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        probe_media(&bytes32).unwrap().audio_codec.as_deref(),
        Some("float")
    );

    let audio32 = FlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 32,
        samples_interleaved_i32: vec![i32::MIN, i32::MAX, -1, 0, 1, 0x1234_5678],
    };
    let bytes64 = encode_caf_float64(&audio32).expect("encode CAF float64");
    assert_eq!(
        bytes64,
        encode_caf_float64(&audio32).expect("encode CAF float64 again")
    );
    assert_eq!(&bytes64[48..52], &64u32.to_be_bytes());
    let decoded_float64 = decode_caf_float(&bytes64).unwrap();
    assert_eq!(decoded_float64.bits_per_sample, 64);
    let expected64: Vec<f64> = audio32
        .samples_interleaved_i32
        .iter()
        .map(|sample| f64::from(*sample) / 2_147_483_648.0)
        .collect();
    assert_eq!(decoded_float64.samples_interleaved_f64, expected64);
    assert_eq!(decode_caf_pcm_extended(&bytes64).unwrap(), audio32);

    let floats = FloatAudio::new(
        44_100,
        1,
        64,
        vec![-1.25, -0.5, 0.0, 0.25, 1.75, 0.125],
    )
    .unwrap();
    let bytes = encode_caf_float(&floats).unwrap();
    assert_eq!(bytes, encode_caf_float(&floats).unwrap());
    let decoded = decode_caf_float(&bytes).unwrap();
    assert_eq!(decoded, floats);
    let pcm = decode_caf_pcm_extended(&bytes).unwrap();
    assert_eq!(pcm.bits_per_sample, 32);
    let expected_pcm: Vec<i32> = floats
        .samples_interleaved_f64
        .iter()
        .map(|value| reference_float_to_pcm32(*value))
        .collect();
    assert_eq!(pcm.samples_interleaved_i32, expected_pcm);
}

// ---------------------------------------------------------------------------
// WAV extensions
// ---------------------------------------------------------------------------

#[test]
fn wav_float32_and_float64_round_trip_deterministically() {
    let audio16 = FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![-32768, 32767, -1, 0, 1, 16384],
    };
    let bytes32 = encode_wav_float32(&audio16).expect("encode float32 WAV");
    assert_eq!(
        bytes32,
        encode_wav_float32(&audio16).expect("encode float32 WAV again")
    );
    assert_eq!(&bytes32[0..4], b"RIFF");
    assert_eq!(&bytes32[8..12], b"WAVE");
    assert_eq!(&bytes32[20..22], &3u16.to_le_bytes());
    assert_eq!(&bytes32[22..24], &2u16.to_le_bytes());
    assert_eq!(&bytes32[32..34], &8u16.to_le_bytes());
    assert_eq!(&bytes32[34..36], &32u16.to_le_bytes());
    assert_eq!(&bytes32[36..40], b"data");
    let decoded_float = decode_wav_float(&bytes32).unwrap();
    assert_eq!(decoded_float.sample_rate, 48_000);
    assert_eq!(decoded_float.channels, 2);
    assert_eq!(decoded_float.bits_per_sample, 32);
    let expected32: Vec<f64> = audio16
        .samples_interleaved_i32
        .iter()
        .map(|sample| f64::from((f64::from(*sample) / 32_768.0) as f32))
        .collect();
    assert_eq!(decoded_float.samples_interleaved_f64, expected32);
    let decoded_pcm = decode_wav_pcm_extended(&bytes32).unwrap();
    assert_eq!(decoded_pcm.bits_per_sample, 32);
    assert_eq!(
        decoded_pcm.samples_interleaved_i32,
        audio16
            .samples_interleaved_i32
            .iter()
            .map(|sample| sample << 16)
            .collect::<Vec<_>>()
    );
    let info = probe_media(&bytes32).unwrap();
    assert_eq!(info.container, ContainerFormat::Wav);
    assert!(info.has_audio);
    assert!(!info.has_video);
    assert_eq!(info.audio_codec.as_deref(), Some("float"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(3));
    assert!(matches!(
        decode_wav_pcm16(&bytes32).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    let audio32 = FlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 32,
        samples_interleaved_i32: vec![i32::MIN, i32::MAX, -1, 0, 1, 0x1234_5678],
    };
    let bytes64 = encode_wav_float64(&audio32).expect("encode float64 WAV");
    assert_eq!(
        bytes64,
        encode_wav_float64(&audio32).expect("encode float64 WAV again")
    );
    assert_eq!(&bytes64[20..22], &3u16.to_le_bytes());
    assert_eq!(&bytes64[32..34], &8u16.to_le_bytes());
    assert_eq!(&bytes64[34..36], &64u16.to_le_bytes());
    let decoded64 = decode_wav_float(&bytes64).unwrap();
    assert_eq!(decoded64.bits_per_sample, 64);
    let expected64: Vec<f64> = audio32
        .samples_interleaved_i32
        .iter()
        .map(|sample| f64::from(*sample) / 2_147_483_648.0)
        .collect();
    assert_eq!(decoded64.samples_interleaved_f64, expected64);
    assert_eq!(decode_wav_pcm_extended(&bytes64).unwrap(), audio32);

    let floats = FloatAudio::new(
        8_000,
        2,
        64,
        vec![-1.25, 0.5, 0.0, 2.0, -0.25, 0.125],
    )
    .unwrap();
    let bytes = encode_wav_float(&floats).unwrap();
    assert_eq!(bytes, encode_wav_float(&floats).unwrap());
    assert_eq!(decode_wav_float(&bytes).unwrap(), floats);
    let pcm = decode_wav_pcm_extended(&bytes).unwrap();
    assert_eq!(pcm.bits_per_sample, 32);
    let expected_pcm: Vec<i32> = floats
        .samples_interleaved_f64
        .iter()
        .map(|value| reference_float_to_pcm32(*value))
        .collect();
    assert_eq!(pcm.samples_interleaved_i32, expected_pcm);

    let floats32 = FloatAudio::new(8_000, 1, 32, vec![0.1, -0.25, 1.5]).unwrap();
    let bytes32 = encode_wav_float(&floats32).unwrap();
    let decoded32 = decode_wav_float(&bytes32).unwrap();
    assert_eq!(decoded32.bits_per_sample, 32);
    let expected_f32: Vec<f64> = floats32
        .samples_interleaved_f64
        .iter()
        .map(|value| f64::from(*value as f32))
        .collect();
    assert_eq!(decoded32.samples_interleaved_f64, expected_f32);

    let pcm_audio = AudioBuffer::new(8_000, 1, vec![-32768, 0, 32767]).unwrap();
    let pcm_bytes = encode_wav_pcm16(&pcm_audio).unwrap();
    assert_eq!(decode_wav_pcm16(&pcm_bytes).unwrap(), pcm_audio);
    assert!(matches!(
        decode_wav_float(&pcm_bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn wav_extensible_pcm_and_float_decode_with_channel_mask_validation() {
    // PCM16 stereo with front-left/front-right mask.
    let data = int_bytes(&[1, -1, 32767, -32768], 16, true);
    let fmt = wav_fmt_extensible(2, 48_000, 16, 16, 0x3, false, None);
    let bytes = plain_wav(&fmt, &data);
    let decoded = decode_wav_pcm_extended(&bytes).unwrap();
    assert_eq!(decoded.bits_per_sample, 16);
    assert_eq!(decoded.channels, 2);
    assert_eq!(decoded.samples_interleaved_i32, vec![1, -1, 32767, -32768]);
    let pcm16 = decode_wav_pcm16(&bytes).unwrap();
    assert_eq!(pcm16.samples(), &[1i16, -1, 32767, -32768][..]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Wav);
    assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
    assert_eq!(info.audio_sample_frames, Some(2));

    // Zero mask is accepted as unspecified, and valid_bits 0 means container width.
    let fmt = wav_fmt_extensible(2, 44_100, 24, 0, 0, false, None);
    let samples24 = [-8_388_608i32, 8_388_607, 0, 1];
    let bytes = plain_wav(&fmt, &int_bytes(&samples24, 24, true));
    let decoded = decode_wav_pcm_extended(&bytes).unwrap();
    assert_eq!(decoded.bits_per_sample, 24);
    assert_eq!(decoded.samples_interleaved_i32, samples24);

    // Six-channel 24-bit PCM with 5.1 mask 0x3F.
    let fmt = wav_fmt_extensible(6, 48_000, 24, 24, 0x3F, false, None);
    let samples6 = [0i32, 1, -1, 2, -2, 3];
    let bytes = plain_wav(&fmt, &int_bytes(&samples6, 24, true));
    let decoded = decode_wav_pcm_extended(&bytes).unwrap();
    assert_eq!(decoded.channels, 6);
    assert_eq!(decoded.samples_interleaved_i32, samples6);

    // Extensible IEEE float32 stereo and float64 mono (mask = front center).
    let floats32 = [0.5f32, -0.5, 1.0, -1.0];
    let fmt = wav_fmt_extensible(2, 48_000, 32, 32, 0x3, true, None);
    let bytes = plain_wav(&fmt, &float32_bytes(&floats32, true));
    let decoded = decode_wav_pcm_extended(&bytes).unwrap();
    assert_eq!(decoded.bits_per_sample, 32);
    let expected: Vec<i32> = floats32
        .iter()
        .map(|value| reference_float_to_pcm32(f64::from(*value)))
        .collect();
    assert_eq!(decoded.samples_interleaved_i32, expected);
    assert_eq!(
        probe_media(&bytes).unwrap().audio_codec.as_deref(),
        Some("float")
    );
    let fmt = wav_fmt_extensible(1, 96_000, 64, 64, 0x4, true, None);
    let floats64 = [-0.25f64, 0.75];
    let bytes = plain_wav(&fmt, &float64_bytes(&floats64, true));
    assert_eq!(
        decode_wav_pcm_extended(&bytes)
            .unwrap()
            .samples_interleaved_i32,
        floats64
            .iter()
            .map(|value| reference_float_to_pcm32(*value))
            .collect::<Vec<_>>()
    );

    // Unknown subformat GUID.
    let mut bad_guid = wav_fmt_extensible(2, 48_000, 16, 16, 0x3, false, None);
    bad_guid[39] ^= 0x01;
    let bytes = plain_wav(&bad_guid, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    // Undefined mask bits.
    let bad_mask = wav_fmt_extensible(2, 48_000, 16, 16, 0x0004_0000, false, None);
    let bytes = plain_wav(&bad_mask, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Mask popcount differs from channel count.
    let bad_count = wav_fmt_extensible(2, 48_000, 16, 16, 0x1, false, None);
    let bytes = plain_wav(&bad_count, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Valid bits other than zero or container width are unsupported.
    let valid_bits = wav_fmt_extensible(1, 48_000, 24, 20, 0, false, None);
    let bytes = plain_wav(&valid_bits, &[0u8; 3]);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    // Short extension and undersized cbSize.
    let mut short_fmt = wav_fmt_extensible(2, 48_000, 16, 16, 0x3, false, None);
    short_fmt.truncate(38);
    let bytes = plain_wav(&short_fmt, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut bad_cb = wav_fmt_extensible(2, 48_000, 16, 16, 0x3, false, None);
    bad_cb[16..18].copy_from_slice(&20u16.to_le_bytes());
    let bytes = plain_wav(&bad_cb, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Unsupported bit depths and block alignment mismatch.
    let bad_bits = wav_fmt_extensible(1, 48_000, 12, 12, 0, false, None);
    let bytes = plain_wav(&bad_bits, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_float_bits = wav_fmt_extensible(1, 48_000, 16, 16, 0, true, None);
    let bytes = plain_wav(&bad_float_bits, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_align = wav_fmt_extensible(2, 48_000, 16, 16, 0x3, false, Some(3));
    let bytes = plain_wav(&bad_align, &data);
    assert!(matches!(
        decode_wav_pcm_extended(&bytes).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn rf64_ds64_decodes_pcm_float_extensible_and_rejects_malformed() {
    let fmt16 = wav_fmt_plain(1, 2, 48_000, 16, None);
    let pcm = int_bytes(&[1, -1, 32767, -32768], 16, true);
    let rf64 = build_rf64(&fmt16, &pcm, false);
    assert_eq!(&rf64[0..4], b"RF64");
    assert_eq!(&rf64[8..12], b"WAVE");
    assert_eq!(&rf64[12..16], b"ds64");
    let decoded = decode_wav_pcm_extended(&rf64).unwrap();
    assert_eq!(decoded.bits_per_sample, 16);
    assert_eq!(decoded.channels, 2);
    assert_eq!(decoded.samples_interleaved_i32, vec![1, -1, 32767, -32768]);
    assert_eq!(
        decode_wav_pcm16(&rf64).unwrap().samples(),
        &[1i16, -1, 32767, -32768][..]
    );
    let info = probe_media(&rf64).unwrap();
    assert_eq!(info.container, ContainerFormat::Wav);
    assert!(info.has_audio);
    assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
    assert_eq!(info.audio_sample_rate, Some(48_000));
    assert_eq!(info.audio_channels, Some(2));
    assert_eq!(info.audio_sample_frames, Some(2));
    assert_eq!(info.audio_duration_ms, Some(0));

    // ds64 table entry resolves the fmt chunk placeholder size.
    let rf64_table = build_rf64(&fmt16, &pcm, true);
    assert_eq!(
        decode_wav_pcm_extended(&rf64_table)
            .unwrap()
            .samples_interleaved_i32,
        vec![1, -1, 32767, -32768]
    );

    // RF64 IEEE float32.
    let fmt_float = wav_fmt_plain(3, 2, 48_000, 32, None);
    let floats = float32_bytes(&[0.5, -0.5, 1.0, -1.0], true);
    let rf64_float = build_rf64(&fmt_float, &floats, false);
    let float_decoded = decode_wav_float(&rf64_float).unwrap();
    assert_eq!(float_decoded.bits_per_sample, 32);
    assert_eq!(
        float_decoded.samples_interleaved_f64,
        vec![0.5, -0.5, 1.0, -1.0]
    );
    let pcm_decoded = decode_wav_pcm_extended(&rf64_float).unwrap();
    assert_eq!(pcm_decoded.bits_per_sample, 32);
    assert_eq!(
        pcm_decoded.samples_interleaved_i32,
        vec![
            reference_float_to_pcm32(0.5),
            reference_float_to_pcm32(-0.5),
            i32::MAX,
            i32::MIN
        ]
    );
    assert_eq!(
        probe_media(&rf64_float).unwrap().audio_codec.as_deref(),
        Some("float")
    );

    // RF64 extensible PCM24 stereo.
    let fmt_ext = wav_fmt_extensible(2, 44_100, 24, 24, 0x3, false, None);
    let samples24 = [-8_388_608i32, 8_388_607, 0, 1];
    let rf64_ext = build_rf64(&fmt_ext, &int_bytes(&samples24, 24, true), false);
    let decoded_ext = decode_wav_pcm_extended(&rf64_ext).unwrap();
    assert_eq!(decoded_ext.bits_per_sample, 24);
    assert_eq!(decoded_ext.samples_interleaved_i32, samples24);

    // Malformed RF64 headers.
    let base = build_rf64(&fmt16, &pcm, false);
    let mut missing_ds64 = Vec::new();
    missing_ds64.extend_from_slice(b"RF64");
    missing_ds64.extend_from_slice(&u32::MAX.to_le_bytes());
    missing_ds64.extend_from_slice(b"WAVE");
    missing_ds64.extend_from_slice(&plain_wav(&fmt16, &pcm)[12..]);
    assert!(matches!(
        decode_wav_pcm_extended(&missing_ds64).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut short_ds64 = base.clone();
    // ds64 chunk body starts at offset 20 and is 28 bytes; shrink declared chunk to 27.
    short_ds64[16..20].copy_from_slice(&27u32.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&short_ds64).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut truncated_table = base.clone();
    // table length is at ds64 body offset 24 => file offset 20+24 = 44.
    truncated_table[44..48].copy_from_slice(&1u32.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&truncated_table).unwrap_err(),
        CodecError::Decode(_)
    ));

    let mut huge_riff = base.clone();
    huge_riff[20..28].copy_from_slice(&5_000u64.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&huge_riff).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut huge_data = base.clone();
    huge_data[28..36].copy_from_slice(&5_000u64.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&huge_data).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut over_limit_data = base.clone();
    over_limit_data[28..36].copy_from_slice(&(MAX_WAV_INPUT_BYTES as u64 + 1).to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&over_limit_data).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut over_limit_riff = base.clone();
    over_limit_riff[20..28].copy_from_slice(&(MAX_WAV_INPUT_BYTES as u64 + 1).to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&over_limit_riff).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let mut truncated = base.clone();
    truncated.pop();
    assert!(matches!(
        decode_wav_pcm_extended(&truncated).unwrap_err(),
        CodecError::Decode(_)
    ));

    // Non-data placeholder size without a ds64 table entry.
    let mut placeholder = Vec::new();
    placeholder.extend_from_slice(b"RF64");
    placeholder.extend_from_slice(&u32::MAX.to_le_bytes());
    placeholder.extend_from_slice(b"WAVE");
    placeholder.extend_from_slice(b"ds64");
    placeholder.extend_from_slice(&28u32.to_le_bytes());
    let total_guess = 12 + 8 + 28 + 8 + fmt16.len() + 8 + pcm.len();
    placeholder.extend_from_slice(&((total_guess - 8) as u64).to_le_bytes());
    placeholder.extend_from_slice(&(pcm.len() as u64).to_le_bytes());
    placeholder.extend_from_slice(&0u64.to_le_bytes());
    placeholder.extend_from_slice(&0u32.to_le_bytes());
    placeholder.extend_from_slice(b"fmt ");
    placeholder.extend_from_slice(&u32::MAX.to_le_bytes());
    placeholder.extend_from_slice(&fmt16);
    placeholder.extend_from_slice(b"data");
    placeholder.extend_from_slice(&u32::MAX.to_le_bytes());
    placeholder.extend_from_slice(&pcm);
    assert!(matches!(
        decode_wav_pcm_extended(&placeholder).unwrap_err(),
        CodecError::Decode(_)
    ));
}

#[test]
fn wav_float_malformed_truncation_and_encode_validation_are_typed() {
    let audio16 = FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0],
    };
    let mut nan32 = encode_wav_float32(&audio16).unwrap();
    nan32[44..48].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&nan32).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_wav_float(&nan32).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut inf64 = encode_wav_float64(&audio16).unwrap();
    inf64[44..52].copy_from_slice(&f64::INFINITY.to_le_bytes());
    assert!(matches!(
        decode_wav_pcm_extended(&inf64).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_wav_float(&inf64).unwrap_err(),
        CodecError::Decode(_)
    ));

    let pcm = encode_wav_pcm16(&AudioBuffer::new(8_000, 1, vec![-32768, 0, 32767]).unwrap()).unwrap();
    assert!(matches!(
        decode_wav_pcm_extended(&pcm[..pcm.len() - 1]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_wav_pcm_extended(&[]).unwrap_err(),
        CodecError::Decode(_)
    ));
    assert!(matches!(
        decode_wav_pcm_extended(b"not a wav stream").unwrap_err(),
        CodecError::Decode(_)
    ));
    let fmt16 = wav_fmt_plain(1, 1, 8_000, 16, None);
    let pcm_data = int_bytes(&[1, 2], 16, true);
    let missing_fmt = riff_from_chunks(&[(&b"data"[..], pcm_data.clone())]);
    assert!(matches!(
        decode_wav_pcm_extended(&missing_fmt).unwrap_err(),
        CodecError::Decode(_)
    ));
    let missing_data = riff_from_chunks(&[(&b"fmt "[..], fmt16.clone())]);
    assert!(matches!(
        decode_wav_pcm_extended(&missing_data).unwrap_err(),
        CodecError::Decode(_)
    ));
    let short_fmt = plain_wav(&fmt16[..15], &pcm_data);
    assert!(matches!(
        decode_wav_pcm_extended(&short_fmt).unwrap_err(),
        CodecError::Decode(_)
    ));
    let bad_tag = plain_wav(&wav_fmt_plain(2, 1, 8_000, 16, None), &pcm_data);
    assert!(matches!(
        decode_wav_pcm_extended(&bad_tag).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let float16 = plain_wav(&wav_fmt_plain(3, 1, 8_000, 16, None), &pcm_data);
    assert!(matches!(
        decode_wav_pcm_extended(&float16).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_align = plain_wav(
        &wav_fmt_plain(3, 1, 8_000, 32, Some(2)),
        &float32_bytes(&[0.5, -0.5], true),
    );
    assert!(matches!(
        decode_wav_pcm_extended(&bad_align).unwrap_err(),
        CodecError::Decode(_)
    ));
    let partial_frame = plain_wav(
        &wav_fmt_plain(3, 2, 8_000, 32, None),
        &[0u8; 4],
    );
    assert!(matches!(
        decode_wav_pcm_extended(&partial_frame).unwrap_err(),
        CodecError::Decode(_)
    ));
    let duplicate_fmt = riff_from_chunks(&[
        (&b"fmt "[..], fmt16.clone()),
        (&b"fmt "[..], fmt16.clone()),
        (&b"data"[..], pcm_data.clone()),
    ]);
    assert!(matches!(
        decode_wav_pcm_extended(&duplicate_fmt).unwrap_err(),
        CodecError::Decode(_)
    ));
    let duplicate_data = riff_from_chunks(&[
        (&b"fmt "[..], fmt16.clone()),
        (&b"data"[..], pcm_data.clone()),
        (&b"data"[..], pcm_data.clone()),
    ]);
    assert!(matches!(
        decode_wav_pcm_extended(&duplicate_data).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut trailing = pcm.clone();
    trailing.extend_from_slice(&[0, 0, 0]);
    assert!(matches!(
        decode_wav_pcm_extended(&trailing).unwrap_err(),
        CodecError::Decode(_)
    ));

    // FloatAudio constructor validation.
    assert!(matches!(
        FloatAudio::new(0, 1, 32, vec![0.0]).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        FloatAudio::new(8_000, 0, 32, vec![]).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        FloatAudio::new(8_000, 1, 16, vec![0.0]).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert!(matches!(
        FloatAudio::new(8_000, 2, 32, vec![0.0; 3]).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        FloatAudio::new(8_000, 1, 32, vec![f64::NAN]).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));

    // Float encode validation.
    let bad_bits = FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 12,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_wav_float32(&bad_bits).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let bad_channels = FlacAudio {
        sample_rate: 8_000,
        channels: 9,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 9],
    };
    assert!(matches!(
        encode_wav_float32(&bad_channels).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let bad_rate = FlacAudio {
        sample_rate: 0,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0],
    };
    assert!(matches!(
        encode_wav_float64(&bad_rate).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let partial = FlacAudio {
        sample_rate: 8_000,
        channels: 2,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![0; 3],
    };
    assert!(matches!(
        encode_wav_float32(&partial).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    let out_of_range = FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: vec![40_000],
    };
    assert!(matches!(
        encode_wav_float64(&out_of_range).unwrap_err(),
        CodecError::Encode(_)
    ));
    let nonfinite = FloatAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 64,
        samples_interleaved_f64: vec![f64::NAN],
    };
    assert!(matches!(
        encode_wav_float(&nonfinite).unwrap_err(),
        CodecError::Encode(_)
    ));
    let huge_f32 = FloatAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 32,
        samples_interleaved_f64: vec![1.0e300],
    };
    assert!(matches!(
        encode_wav_float(&huge_f32).unwrap_err(),
        CodecError::Encode(_)
    ));
    let bad_bits_float = FloatAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_f64: vec![0.0],
    };
    assert!(matches!(
        encode_wav_float(&bad_bits_float).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    assert_eq!(MAX_WAV_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WAV_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WAV_SAMPLES, 64_000_000);

    // Existing PCM16 and extended PCM output byte layout is unchanged.
    let pcm16 = encode_wav_pcm16(&AudioBuffer::new(8_000, 1, vec![1, -1]).unwrap()).unwrap();
    assert_eq!(pcm16.len(), 44 + 4);
    assert_eq!(&pcm16[0..4], b"RIFF");
    assert_eq!(&pcm16[36..40], b"data");
    let pcm8 = FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 8,
        samples_interleaved_i32: vec![-128, 0, 127],
    };
    let bytes8 = encode_wav_pcm_extended(&pcm8).unwrap();
    assert_eq!(decode_wav_pcm_extended(&bytes8).unwrap(), pcm8);
    let pcm24 = sample_audio(24, 2, 48_000, 9);
    let bytes24 = encode_wav_pcm_extended(&pcm24).unwrap();
    assert_eq!(decode_wav_pcm_extended(&bytes24).unwrap(), pcm24);
    let pcm32 = sample_audio(32, 2, 48_000, 9);
    let bytes32 = encode_wav_pcm_extended(&pcm32).unwrap();
    assert_eq!(decode_wav_pcm_extended(&bytes32).unwrap(), pcm32);
}
