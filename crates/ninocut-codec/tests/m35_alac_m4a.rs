//! M35 public-API coverage for pure-Rust ALAC and ALAC-in-ISO-BMFF (MP4/M4A).

use ninocut_codec::{
    AlacAudio, AlacConfig, AudioBuffer, ContainerFormat, DEFAULT_ALAC_FRAME_LENGTH,
    MAX_ALAC_CODED_BYTES, MAX_ALAC_FRAME_LENGTH, MAX_ALAC_SAMPLE_RATE, MIN_ALAC_SAMPLE_RATE,
    decode_alac_frame_channels, decode_alac_frames, decode_alac_m4a, decode_alac_m4a_extended,
    decode_alac_mp4, decode_alac_mp4_extended, decode_flac_m4a, decode_m4a, encode_alac_frames,
    encode_alac_m4a, encode_alac_m4a_extended, encode_alac_mp4, encode_alac_mp4_extended,
    encode_flac_m4a, encode_heaac_m4a, probe_media,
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

fn alac_tone(sample_rate: u32, channels: u16, bits: u8, frames: usize) -> AlacAudio {
    let scale = 1i64 << (bits - 2);
    AlacAudio {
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

fn alac_silence(sample_rate: u32, channels: u16, bits: u8, frames: usize) -> AlacAudio {
    AlacAudio {
        sample_rate,
        channels,
        bits_per_sample: bits,
        samples_interleaved_i32: vec![0; frames * usize::from(channels)],
    }
}

fn alac_impulse(sample_rate: u32, channels: u16, bits: u8, frames: usize) -> AlacAudio {
    let extent = 1i64 << (bits - 1);
    let mut samples = vec![0i32; frames * usize::from(channels)];
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            let index = frame * usize::from(channels) + channel;
            let value = if frame == index % 97 + channel * 13 {
                (extent - 1 - (index as i64 % 251)) as i32
            } else if frame == frames / 2 + channel {
                (-extent + (index as i64 % 199)) as i32
            } else {
                0
            };
            samples[index] = value;
        }
    }
    AlacAudio {
        sample_rate,
        channels,
        bits_per_sample: bits,
        samples_interleaved_i32: samples,
    }
}

fn alac_seeded(sample_rate: u32, channels: u16, bits: u8, frames: usize, seed: u64) -> AlacAudio {
    let mut state = seed | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let extent = 1i64 << (bits - 1);
    let samples = (0..frames * usize::from(channels))
        .map(|_| ((next() % (2 * extent as u64)) as i64 - extent) as i32)
        .collect();
    AlacAudio {
        sample_rate,
        channels,
        bits_per_sample: bits,
        samples_interleaved_i32: samples,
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
    panic!("missing test box {}", String::from_utf8_lossy(key));
}

fn make_box(key: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&u32::try_from(payload.len() + 8).expect("box size").to_be_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(payload);
    out
}

fn alac_chain(bytes: &[u8]) -> Vec<(usize, usize)> {
    let (moov_start, moov_end) = box_span(bytes, 0, bytes.len(), b"moov");
    let (trak_start, trak_end) = box_span(bytes, moov_start + 8, moov_end, b"trak");
    let (mdia_start, mdia_end) = box_span(bytes, trak_start + 8, trak_end, b"mdia");
    let (minf_start, minf_end) = box_span(bytes, mdia_start + 8, mdia_end, b"minf");
    let (stbl_start, stbl_end) = box_span(bytes, minf_start + 8, minf_end, b"stbl");
    let (stsd_start, stsd_end) = box_span(bytes, stbl_start + 8, stbl_end, b"stsd");
    let entry_start = stsd_start + 16;
    assert_eq!(&bytes[entry_start + 4..entry_start + 8], b"alac");
    let entry_size = read_u32(bytes, entry_start) as usize;
    let entry_end = entry_start + entry_size;
    assert!(entry_end <= stsd_end);
    let (cookie_start, cookie_end) = box_span(bytes, entry_start + 36, entry_end, b"alac");
    vec![
        (moov_start, moov_end),
        (trak_start, trak_end),
        (mdia_start, mdia_end),
        (minf_start, minf_end),
        (stbl_start, stbl_end),
        (stsd_start, stsd_end),
        (entry_start, entry_end),
        (cookie_start, cookie_end),
    ]
}

fn rebuild_with_cookie_body(bytes: &[u8], body: &[u8]) -> Vec<u8> {
    let chain = alac_chain(bytes);
    let (cookie_start, cookie_end) = chain[chain.len() - 1];
    let mut current = make_box(b"alac", body);
    let mut current_start = cookie_start;
    let mut current_end = cookie_end;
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
    let mut out = Vec::with_capacity(bytes.len() - (moov_end - moov_start) + current.len());
    out.extend_from_slice(&bytes[..moov_start]);
    out.extend_from_slice(&current);
    out.extend_from_slice(&bytes[moov_end..]);
    out
}

fn rebuild_entry(bytes: &[u8], replacement_entry: &[u8]) -> Vec<u8> {
    let chain = alac_chain(bytes);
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

fn cookie_body(bytes: &[u8]) -> Vec<u8> {
    let chain = alac_chain(bytes);
    let (cookie_start, cookie_end) = chain[chain.len() - 1];
    bytes[cookie_start + 8..cookie_end].to_vec()
}

fn cookie_config_offset(bytes: &[u8]) -> usize {
    let chain = alac_chain(bytes);
    chain[chain.len() - 1].0 + 12
}

struct TestBits {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl TestBits {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
        }
    }

    fn push(&mut self, value: u32, count: u32) {
        for shift in (0..count).rev() {
            let bit = ((value >> shift) & 1) as u8;
            if self.bit_len % 8 == 0 {
                self.bytes.push(0);
            }
            let last = self.bytes.len() - 1;
            self.bytes[last] |= bit << (7 - (self.bit_len % 8));
            self.bit_len += 1;
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn sign_extend_i32(value: i32, bits: u32) -> i32 {
    if bits >= 32 {
        value
    } else {
        let shift = 32 - bits;
        value.wrapping_shl(shift) >> shift
    }
}

fn read_frame_bits(frame: &[u8], start: usize, count: u32) -> u32 {
    let mut value = 0u32;
    for offset in 0..count as usize {
        let index = start + offset;
        let byte = frame
            .get(index / 8)
            .copied()
            .expect("test frame bit range");
        let bit = (byte >> (7 - (index % 8))) & 1;
        value = (value << 1) | u32::from(bit);
    }
    value
}

fn frame_verbatim_flag(frame: &[u8]) -> bool {
    // tag(3) + instance(4) + reserved(12) + has_size(1) + extra_bits(2) + verbatim(1)
    read_frame_bits(frame, 22, 1) == 1
}

fn write_scalar_bits(writer: &mut TestBits, value: u32, k: u32, bps: u32, kb: u32) {
    let k = k.min(kb);
    assert!((1..=24).contains(&k), "test Rice parameter out of range");
    let divisor = (1u32 << k) - 1;
    let quantity = value / divisor;
    let remainder = value % divisor;
    if quantity > 8 {
        writer.push(0x1ff, 9);
        writer.push(value, bps);
    } else {
        if quantity > 0 {
            writer.push((1u32 << quantity) - 1, quantity);
        }
        writer.push(0, 1);
        if k != 1 {
            if remainder > 0 {
                writer.push(remainder + 1, k);
            } else {
                writer.push(0, k - 1);
            }
        }
    }
}

fn write_rice_bits(
    writer: &mut TestBits,
    residuals: &[i32],
    bps: u32,
    mb: u32,
    kb: u32,
    history_mult: u32,
) {
    let samples = residuals.len();
    let mut history = mb;
    let mut sign_modifier = 0u32;
    let mut i = 0usize;
    while i < samples {
        let mut zigzag = residuals[i].wrapping_mul(-2).wrapping_sub(1);
        zigzag ^= zigzag >> 31;
        let x = zigzag as u32;
        let k = (31 - ((history >> 9) + 3).leading_zeros()).min(kb);
        assert!(x >= sign_modifier, "test sign modifier underflow");
        write_scalar_bits(writer, x - sign_modifier, k, bps, kb);
        let added = x.wrapping_mul(history_mult);
        let decayed = history.wrapping_mul(history_mult) >> 9;
        history = history.wrapping_add(added).wrapping_sub(decayed);
        sign_modifier = 0;
        if x > 0xffff {
            history = 0xffff;
        }
        i += 1;
        if history < 128 && i < samples {
            let block_k = (7 - (31 - history.leading_zeros()) + ((history + 16) >> 6)).min(kb);
            let mut block_size = 0u32;
            while i < samples && residuals[i] == 0 {
                i += 1;
                block_size += 1;
            }
            write_scalar_bits(writer, block_size, block_k, 16, kb);
            sign_modifier = u32::from(block_size <= 0xffff);
            history = 0;
        }
    }
}

#[derive(Clone)]
struct ElementSpec {
    tag: u32,
    instance: u32,
    reserved: u32,
    explicit_size: Option<u32>,
    extra_bits_field: u32,
    verbatim: bool,
    decorr_shift: u32,
    decorr_weight: u32,
    prediction_type: u32,
    quant: u32,
    rice_history_mult: u32,
    order: u32,
    channel_work: Vec<Vec<i32>>,
    extra: Option<Vec<Vec<u32>>>,
}

impl ElementSpec {
    fn compressed(tag: u32, channel_work: Vec<Vec<i32>>) -> Self {
        let explicit_size = Some(
            channel_work
                .first()
                .map(|values| values.len() as u32)
                .unwrap_or(0),
        );
        Self {
            tag,
            instance: 0,
            reserved: 0,
            explicit_size,
            extra_bits_field: 0,
            verbatim: false,
            decorr_shift: 0,
            decorr_weight: 0,
            prediction_type: 0,
            quant: 1,
            rice_history_mult: 4,
            order: 31,
            channel_work,
            extra: None,
        }
    }

    fn verbatim(tag: u32, channel_work: Vec<Vec<i32>>) -> Self {
        let mut spec = Self::compressed(tag, channel_work);
        spec.verbatim = true;
        spec
    }
}

fn build_frame(
    config: &AlacConfig,
    elements: &[ElementSpec],
    write_end: bool,
    trailing_bits: u32,
) -> Vec<u8> {
    let mut writer = TestBits::new();
    for element in elements {
        writer.push(element.tag, 3);
        writer.push(element.instance, 4);
        writer.push(element.reserved, 12);
        writer.push(u32::from(element.explicit_size.is_some()), 1);
        writer.push(element.extra_bits_field, 2);
        writer.push(u32::from(element.verbatim), 1);
        if let Some(size) = element.explicit_size {
            writer.push(size, 32);
        }
        let channels = if element.tag == 1 { 2usize } else { 1usize };
        let samples = element.channel_work.first().map(Vec::len).unwrap_or(0);
        if element.verbatim {
            for i in 0..samples {
                for channel in 0..channels {
                    let value = element
                        .channel_work
                        .get(channel)
                        .and_then(|values| values.get(i))
                        .copied()
                        .unwrap_or(0);
                    writer.push(value as u32, u32::from(config.bit_depth));
                }
            }
            continue;
        }
        writer.push(element.decorr_shift, 8);
        writer.push(element.decorr_weight, 8);
        let extra_bits = element.extra_bits_field << 3;
        for _ in 0..channels {
            writer.push(element.prediction_type, 4);
            writer.push(element.quant, 4);
            writer.push(element.rice_history_mult, 3);
            writer.push(element.order, 5);
            for _ in 0..element.order {
                writer.push(0, 16);
            }
        }
        if extra_bits > 0 {
            if let Some(extra) = &element.extra {
                for i in 0..samples {
                    for channel in 0..channels {
                        let value = extra
                            .get(channel)
                            .and_then(|values| values.get(i))
                            .copied()
                            .unwrap_or(0);
                        writer.push(value, extra_bits);
                    }
                }
            }
        }
        let bps = u32::from(config.bit_depth) - extra_bits + channels as u32 - 1;
        let history_mult = element.rice_history_mult * u32::from(config.pb) / 4;
        for channel in 0..channels {
            let work = element
                .channel_work
                .get(channel)
                .cloned()
                .unwrap_or_default();
            let mut residuals = vec![0i32; samples];
            if samples > 0 {
                residuals[0] = sign_extend_i32(work[0], bps);
                for i in 1..samples {
                    residuals[i] = sign_extend_i32(work[i].wrapping_sub(work[i - 1]), bps);
                }
            }
            write_rice_bits(
                &mut writer,
                &residuals,
                bps,
                u32::from(config.mb),
                u32::from(config.kb),
                history_mult,
            );
        }
    }
    if write_end {
        writer.push(7, 3);
    }
    if trailing_bits > 0 {
        writer.push(0, trailing_bits);
    }
    writer.finish()
}

fn stereo_mode_work(
    mode: usize,
    left: &[i32],
    right: &[i32],
) -> (u32, u32, Vec<i32>, Vec<i32>) {
    match mode {
        0 => (0, 0, left.to_vec(), right.to_vec()),
        1 => (
            0,
            1,
            left.to_vec(),
            left.iter()
                .zip(right)
                .map(|(&l, &r)| l.wrapping_sub(r))
                .collect(),
        ),
        2 => {
            let left_work = left
                .iter()
                .zip(right)
                .map(|(&l, &r)| {
                    let side = l.wrapping_sub(r);
                    r.wrapping_add(side >> 31)
                })
                .collect();
            let right_work = left
                .iter()
                .zip(right)
                .map(|(&l, &r)| l.wrapping_sub(r))
                .collect();
            (31, 1, left_work, right_work)
        }
        _ => {
            let left_work = left
                .iter()
                .zip(right)
                .map(|(&l, &r)| l.wrapping_add(r) >> 1)
                .collect();
            let right_work = left
                .iter()
                .zip(right)
                .map(|(&l, &r)| l.wrapping_sub(r))
                .collect();
            (1, 1, left_work, right_work)
        }
    }
}

#[test]
fn alac_config_roundtrips_parses_and_validates() {
    let config = AlacConfig::new(44_100, 2, 16).expect("canonical config");
    assert_eq!(config.frame_length, DEFAULT_ALAC_FRAME_LENGTH);
    assert_eq!(config.compatible_version, 0);
    assert_eq!(config.bit_depth, 16);
    assert_eq!(config.pb, 40);
    assert_eq!(config.mb, 10);
    assert_eq!(config.kb, 14);
    assert_eq!(config.channels, 2);
    assert_eq!(config.max_run, 255);
    assert_eq!(config.avg_bit_rate, 44_100 * 2 * 16);
    assert_eq!(config.sample_rate, 44_100);
    assert!(config.max_frame_bytes > 0);

    let raw = config.config_bytes().expect("raw config bytes");
    assert_eq!(raw.len(), 24);
    assert_eq!(AlacConfig::parse(&raw).expect("parse raw"), config);
    let atom = config.to_atom().expect("config atom");
    assert_eq!(atom.len(), 36);
    assert_eq!(read_u32(&atom, 0), 36);
    assert_eq!(&atom[4..8], b"alac");
    assert_eq!(&atom[8..12], &[0, 0, 0, 0]);
    assert_eq!(&atom[12..36], &raw[..]);
    assert_eq!(AlacConfig::parse(&atom).expect("parse atom"), config);

    for (rate, channels, bits) in [
        (44_100u32, 0u16, 16u8),
        (44_100, 3, 16),
        (44_100, 1, 12),
        (44_100, 2, 20),
        (7_999, 2, 16),
        (192_001, 2, 24),
    ] {
        assert_eq!(
            AlacConfig::new(rate, channels, bits).unwrap_err().code(),
            "unsupported"
        );
    }
    for bits in [16u8, 24u8] {
        for rate in [MIN_ALAC_SAMPLE_RATE, MAX_ALAC_SAMPLE_RATE] {
            for channels in [1u16, 2u16] {
                let valid = AlacConfig::new(rate, channels, bits).expect("profile boundary");
                assert_eq!(AlacConfig::parse(&valid.to_atom().unwrap()).unwrap(), valid);
            }
        }
    }

    let mut bad = config.clone();
    bad.frame_length = 0;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");
    let mut bad = config.clone();
    bad.frame_length = MAX_ALAC_FRAME_LENGTH;
    assert!(bad.validate().is_ok());
    bad.frame_length = MAX_ALAC_FRAME_LENGTH + 1;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");

    let mut bad = config.clone();
    bad.compatible_version = 1;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");
    let mut bad = config.clone();
    bad.bit_depth = 20;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");
    let mut bad = config.clone();
    bad.channels = 0;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");
    let mut bad = config.clone();
    bad.channels = 3;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");
    let mut bad = config.clone();
    bad.sample_rate = 0;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");
    let mut bad = config.clone();
    bad.sample_rate = MIN_ALAC_SAMPLE_RATE - 1;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");
    let mut bad = config.clone();
    bad.sample_rate = MAX_ALAC_SAMPLE_RATE + 1;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");

    let mut bad = config.clone();
    bad.max_frame_bytes = 3;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");
    let mut bad = config.clone();
    bad.max_frame_bytes = MAX_ALAC_CODED_BYTES as u32 + 1;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");
    let mut bad = config.clone();
    bad.max_frame_bytes = 0;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.max_frame_bytes = 4;
    assert!(bad.validate().is_ok());

    let mut bad = config.clone();
    bad.max_run = 0;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.max_run = config.frame_length as u16;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.max_run = config.frame_length as u16 + 1;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");

    let mut bad = config.clone();
    bad.kb = 24;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.kb = 25;
    assert_eq!(bad.validate().unwrap_err().code(), "unsupported");

    let mut bad = config.clone();
    bad.avg_bit_rate = 0;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.avg_bit_rate = config.avg_bit_rate * 2;
    assert!(bad.validate().is_ok());
    let mut bad = config.clone();
    bad.avg_bit_rate = config.avg_bit_rate * 2 + 1;
    assert_eq!(bad.validate().unwrap_err().code(), "decode");

    for length in [0usize, 1, 23, 25, 35, 37, 48] {
        assert_eq!(
            AlacConfig::parse(&vec![0u8; length]).unwrap_err().code(),
            "decode"
        );
    }
    let mut bad_atom = atom.clone();
    write_u32(&mut bad_atom, 0, 35);
    assert_eq!(AlacConfig::parse(&bad_atom).unwrap_err().code(), "decode");
    let mut bad_atom = atom.clone();
    bad_atom[4..8].copy_from_slice(b"alax");
    assert_eq!(AlacConfig::parse(&bad_atom).unwrap_err().code(), "decode");
    let mut bad_atom = atom.clone();
    bad_atom[8] = 1;
    assert_eq!(AlacConfig::parse(&bad_atom).unwrap_err().code(), "unsupported");
    for flag_offset in [9usize, 10, 11] {
        let mut bad_atom = atom.clone();
        bad_atom[flag_offset] = 1;
        assert_eq!(AlacConfig::parse(&bad_atom).unwrap_err().code(), "decode");
    }
    let mut bad_raw = raw;
    bad_raw[0..4].copy_from_slice(&0u32.to_be_bytes());
    assert_eq!(AlacConfig::parse(&bad_raw).unwrap_err().code(), "decode");
    let mut bad_raw = raw;
    bad_raw[5] = 20;
    assert_eq!(AlacConfig::parse(&bad_raw).unwrap_err().code(), "unsupported");
}

#[test]
fn alac_frames_roundtrip_mono_stereo_16_and_24_bit() {
    let cases = [
        (48_000u32, 1u16, 16u8, 1usize),
        (44_100, 2, 16, 3),
        (48_000, 1, 16, 4_096),
        (44_100, 2, 16, 8_193),
        (48_000, 1, 24, 257),
        (44_100, 2, 24, 4_097),
        (48_000, 2, 24, 9_000),
        (192_000, 2, 24, 500),
        (192_000, 1, 16, 300),
    ];
    for (sample_rate, channels, bits, frames) in cases {
        let audio = alac_tone(sample_rate, channels, bits, frames);
        let (config, encoded) = encode_alac_frames(&audio).expect("encode ALAC frames");
        let (config_again, encoded_again) =
            encode_alac_frames(&audio).expect("encode ALAC frames again");
        assert_eq!(config, config_again);
        assert_eq!(encoded, encoded_again, "ALAC encoding must be deterministic");
        let expected_config = AlacConfig::new(sample_rate, channels, bits).unwrap();
        assert_eq!(config.frame_length, expected_config.frame_length);
        assert_eq!(config.bit_depth, expected_config.bit_depth);
        assert_eq!(config.channels, expected_config.channels);
        assert_eq!(config.sample_rate, expected_config.sample_rate);
        assert_eq!(config.max_run, expected_config.max_run);
        assert_eq!(config.compatible_version, 0);
        let frame_length = config.frame_length as usize;
        let expected_frames = frames.div_ceil(frame_length);
        assert_eq!(encoded.len(), expected_frames);
        let mut max_frame = 0usize;
        for (index, frame) in encoded.iter().enumerate() {
            assert!(!frame.is_empty());
            assert!(frame.len() <= config.max_frame_bytes as usize);
            max_frame = max_frame.max(frame.len());
            let expected_samples = if index + 1 == expected_frames {
                frames - index * frame_length
            } else {
                frame_length
            };
            let channels_decoded = decode_alac_frame_channels(&config, frame)
                .expect("decode single ALAC frame");
            assert_eq!(channels_decoded.len(), usize::from(channels));
            assert_eq!(channels_decoded[0].len(), expected_samples);
            for channel in 0..usize::from(channels) {
                for sample in 0..expected_samples {
                    let absolute = (index * frame_length + sample) * usize::from(channels) + channel;
                    assert_eq!(channels_decoded[channel][sample], audio.samples_interleaved_i32[absolute]);
                }
            }
        }
        assert_eq!(config.max_frame_bytes as usize, max_frame);

        let refs: Vec<&[u8]> = encoded.iter().map(Vec::as_slice).collect();
        let decoded = decode_alac_frames(&config, &refs).expect("decode ALAC frames");
        assert_eq!(decoded, audio);

        let parsed = AlacConfig::parse(&config.to_atom().unwrap()).unwrap();
        let decoded_parsed = decode_alac_frames(&parsed, &refs).expect("decode parsed config");
        assert_eq!(decoded_parsed, audio);
    }
}

#[test]
fn alac_silence_impulse_and_seeded_roundtrip() {
    let cases = [
        alac_silence(44_100, 2, 16, 5_000),
        alac_silence(48_000, 1, 24, 4_097),
        alac_impulse(48_000, 1, 16, 4_500),
        alac_impulse(44_100, 2, 24, 4_500),
        alac_seeded(48_000, 2, 16, 6_000, 0x1234_5678_9abc_def0),
        alac_seeded(48_000, 2, 24, 6_000, 0x0fed_cba9_8765_4321),
        alac_seeded(192_000, 1, 24, 1_000, 0xdead_beef_cafe_f00d),
    ];
    for audio in cases {
        let (config, frames) = encode_alac_frames(&audio).expect("encode special ALAC audio");
        let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        let decoded = decode_alac_frames(&config, &refs).expect("decode special ALAC audio");
        assert_eq!(decoded, audio);
    }

    // Full-scale pseudo-random 16-bit stereo noise exercises verbatim/escape paths.
    let noise = alac_seeded(44_100, 2, 16, 4_096, 0xffff_0000_aaaa_5555);
    let (config, frames) = encode_alac_frames(&noise).expect("encode noise");
    assert_eq!(frames.len(), 1);
    assert!(
        frame_verbatim_flag(&frames[0]),
        "full-scale noise should pick verbatim coding"
    );
    let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
    assert_eq!(decode_alac_frames(&config, &refs).unwrap(), noise);
}

#[test]
fn alac_stereo_decorrelation_modes_and_24_bit_extra_bits_decode() {
    let config = AlacConfig::new(44_100, 2, 16).unwrap();
    let left = [4, 9, 2, 7, 1, 12, 5];
    let right = [3, 3, 5, 2, 6, 4, 8];
    for mode in 0..4 {
        let (shift, weight, left_work, right_work) = stereo_mode_work(mode, &left, &right);
        let mut spec = ElementSpec::compressed(1, vec![left_work, right_work]);
        spec.decorr_shift = shift;
        spec.decorr_weight = weight;
        let frame = build_frame(&config, &[spec], true, 0);
        let decoded = decode_alac_frame_channels(&config, &frame).expect("decode stereo mode");
        assert_eq!(decoded, vec![left.to_vec(), right.to_vec()], "mode {mode}");
    }

    // 24-bit stereo with 8 extra bits: decorrelation applies to the high 16 bits
    // and extra bits are appended afterwards.
    let config24 = AlacConfig::new(48_000, 2, 24).unwrap();
    let left24 = [0x012345i32, -0x123456, 0x7fff00, -0x800000, 42, -1, 0x00fffe];
    let right24 = [-0x222222i32, 0x0000ff, 0x7fffff, -0x7fffff, -43, 0, 0x010203];
    let left_high: Vec<i32> = left24.iter().map(|&value| value >> 8).collect();
    let right_high: Vec<i32> = right24.iter().map(|&value| value >> 8).collect();
    let extra = vec![
        left24.iter().map(|&value| (value as u32) & 0xff).collect::<Vec<u32>>(),
        right24.iter().map(|&value| (value as u32) & 0xff).collect::<Vec<u32>>(),
    ];
    for mode in 0..4 {
        let (shift, weight, left_work, right_work) =
            stereo_mode_work(mode, &left_high, &right_high);
        let mut spec = ElementSpec::compressed(1, vec![left_work, right_work]);
        spec.decorr_shift = shift;
        spec.decorr_weight = weight;
        spec.extra_bits_field = 1;
        spec.extra = Some(extra.clone());
        let frame = build_frame(&config24, &[spec], true, 0);
        let decoded = decode_alac_frame_channels(&config24, &frame).expect("decode 24-bit mode");
        assert_eq!(
            decoded,
            vec![left24.to_vec(), right24.to_vec()],
            "24-bit mode {mode}"
        );
    }

    // Mono 24-bit with extra bits and verbatim coding.
    let config24_mono = AlacConfig::new(48_000, 1, 24).unwrap();
    let mono = ElementSpec::verbatim(0, vec![vec![0x012345, -0x123456, 7]]);
    let frame = build_frame(&config24_mono, &[mono], true, 0);
    let decoded =
        decode_alac_frame_channels(&config24_mono, &frame).expect("decode 24-bit mono");
    assert_eq!(decoded, vec![vec![0x012345, -0x123456, 7]]);
}

#[test]
fn alac_rejects_malformed_frames_and_unsupported_profiles() {
    let config = AlacConfig::new(44_100, 2, 16).unwrap();
    let left = [4i32, 7, 9, 12, 3];
    let right = [2i32, 2, 4, 7, 1];
    let spec = ElementSpec::compressed(1, vec![left.to_vec(), right.to_vec()]);
    let good = build_frame(&config, &[spec.clone()], true, 0);
    assert_eq!(
        decode_alac_frame_channels(&config, &good).unwrap(),
        vec![left.to_vec(), right.to_vec()]
    );
    // Up to 7 trailing padding bits inside the final byte are accepted; a full
    // extra byte (8 or more trailing bits) is rejected.
    let mut appended = good.clone();
    appended.push(0);
    assert_eq!(
        decode_alac_frame_channels(&config, &appended).unwrap_err().code(),
        "decode"
    );
    let over_padded = build_frame(&config, &[spec.clone()], true, 8);
    assert_eq!(
        decode_alac_frame_channels(&config, &over_padded).unwrap_err().code(),
        "decode"
    );
    assert_eq!(
        decode_alac_frame_channels(&config, &[]).unwrap_err().code(),
        "decode"
    );
    for end in 0..good.len() {
        assert_eq!(
            decode_alac_frame_channels(&config, &good[..end]).unwrap_err().code(),
            "decode",
            "truncated length {end}"
        );
    }

    let no_end = build_frame(&config, &[spec.clone()], false, 0);
    assert_eq!(decode_alac_frame_channels(&config, &no_end).unwrap_err().code(), "decode");
    let empty = build_frame(&config, &[], true, 0);
    assert_eq!(decode_alac_frame_channels(&config, &empty).unwrap_err().code(), "decode");

    for tag in [2u32, 3, 4, 5, 6] {
        let mut bad = spec.clone();
        bad.tag = tag;
        let frame = build_frame(&config, &[bad], true, 0);
        assert_eq!(
            decode_alac_frame_channels(&config, &frame).unwrap_err().code(),
            "unsupported",
            "tag {tag}"
        );
    }

    let mut bad = spec.clone();
    bad.instance = 1;
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );
    let mut bad = spec.clone();
    bad.reserved = 1;
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );
    let mut bad = spec.clone();
    bad.explicit_size = Some(0);
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );
    let mut bad = spec.clone();
    bad.explicit_size = Some(4_097);
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );

    // More channels than configured (CPE into a mono config).
    let mono_config = AlacConfig::new(44_100, 1, 16).unwrap();
    let bad = ElementSpec::compressed(1, vec![left.to_vec(), right.to_vec()]);
    assert_eq!(
        decode_alac_frame_channels(&mono_config, &build_frame(&mono_config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );

    // Verbatim with declared extra bits.
    let mut bad = ElementSpec::verbatim(1, vec![left.to_vec(), right.to_vec()]);
    bad.extra_bits_field = 1;
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );

    // Compressed frames with kb=0 are unsupported.
    let mut kb0 = config.clone();
    kb0.kb = 0;
    assert_eq!(
        decode_alac_frame_channels(&kb0, &good)
            .unwrap_err()
            .code(),
        "unsupported"
    );

    let mut bad = spec.clone();
    bad.quant = 0;
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );

    let mut bad = spec.clone();
    bad.decorr_shift = 32;
    bad.decorr_weight = 1;
    assert_eq!(
        decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );
    let mut bad = spec.clone();
    bad.decorr_shift = 32;
    bad.decorr_weight = 0;
    assert!(decode_alac_frame_channels(&config, &build_frame(&config, &[bad], true, 0)).is_ok());

    // LPC order >= frame_length is rejected (small valid config frame length).
    let mut small = AlacConfig::new(44_100, 1, 16).unwrap();
    small.frame_length = 8;
    small.max_run = 8;
    let mut bad = ElementSpec::compressed(0, vec![vec![1, 2, 3, 4, 5, 6, 7, 8]]);
    bad.explicit_size = None;
    bad.order = 8;
    assert_eq!(
        decode_alac_frame_channels(&small, &build_frame(&small, &[bad], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );
    let max_order = {
        let mut ok = ElementSpec::compressed(0, vec![vec![1, 2, 3, 4, 5, 6, 7, 8]]);
        ok.explicit_size = None;
        ok.order = 31;
        // order 31 < frame_length is impossible for frame_length 8, so use 4096.
        ok
    };
    assert_eq!(
        decode_alac_frame_channels(&small, &build_frame(&small, &[max_order], true, 0))
            .unwrap_err()
            .code(),
        "decode"
    );

    // Element sample count mismatch across two SCE elements.
    let mut first = ElementSpec::compressed(0, vec![vec![1, 2, 3, 4]]);
    first.explicit_size = Some(4);
    let mut second = ElementSpec::compressed(0, vec![vec![5, 6, 7]]);
    second.explicit_size = Some(3);
    let stereo_config = AlacConfig::new(44_100, 2, 16).unwrap();
    let frame = build_frame(&stereo_config, &[first, second], true, 0);
    assert_eq!(
        decode_alac_frame_channels(&stereo_config, &frame).unwrap_err().code(),
        "decode"
    );

    // Invalid zero-block size encoding (block of 5 with only 4 samples left).
    let mut writer = TestBits::new();
    writer.push(0, 3); // SCE
    writer.push(0, 4);
    writer.push(0, 12);
    writer.push(1, 1); // has_size
    writer.push(0, 2); // extra bits
    writer.push(0, 1); // compressed
    writer.push(5, 32); // sample count
    writer.push(0, 8); // decorr shift
    writer.push(0, 8); // decorr weight
    writer.push(0, 4); // prediction_type
    writer.push(1, 4); // quant
    writer.push(4, 3); // rice_history_mult
    writer.push(31, 5); // order
    for _ in 0..31 {
        writer.push(0, 16);
    }
    // First sample residual 0 with k=1 writes a single zero bit; history becomes
    // 10 (<128), then zero-block k=4 encodes block_size=5.
    writer.push(0, 1);
    writer.push(0, 1);
    writer.push(6, 4);
    writer.push(7, 3);
    let frame = writer.finish();
    let mono_config = AlacConfig::new(44_100, 1, 16).unwrap();
    assert_eq!(
        decode_alac_frame_channels(&mono_config, &frame).unwrap_err().code(),
        "decode"
    );

    // decode_alac_frames rejects empty input lists and validates config first.
    assert_eq!(
        decode_alac_frames(&mono_config, &[]).unwrap_err().code(),
        "decode"
    );
    let mut bad_config = mono_config.clone();
    bad_config.frame_length = 0;
    assert_eq!(
        decode_alac_frames(&bad_config, &[&frame]).unwrap_err().code(),
        "decode"
    );
}

#[test]
fn alac_frame_encoder_rejects_invalid_inputs() {
    let empty = AlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: Vec::new(),
    };
    assert_eq!(encode_alac_frames(&empty).unwrap_err().code(), "invalid_frame");

    let mut ragged = alac_tone(44_100, 2, 16, 100);
    ragged.samples_interleaved_i32.pop();
    assert_eq!(encode_alac_frames(&ragged).unwrap_err().code(), "invalid_frame");

    let mut bad_sample = alac_tone(44_100, 1, 16, 100);
    bad_sample.samples_interleaved_i32[50] = 32_768;
    assert_eq!(encode_alac_frames(&bad_sample).unwrap_err().code(), "invalid_frame");
    let mut bad_sample = alac_tone(44_100, 1, 16, 100);
    bad_sample.samples_interleaved_i32[50] = -32_769;
    assert_eq!(encode_alac_frames(&bad_sample).unwrap_err().code(), "invalid_frame");
    let mut bad_sample = alac_tone(44_100, 2, 24, 100);
    bad_sample.samples_interleaved_i32[3] = 8_388_608;
    assert_eq!(encode_alac_frames(&bad_sample).unwrap_err().code(), "invalid_frame");

    for (rate, channels, bits) in [
        (44_100u32, 3u16, 16u8),
        (44_100, 0, 16),
        (44_100, 1, 12),
        (44_100, 2, 20),
        (7_999, 1, 16),
        (192_001, 2, 24),
    ] {
        let mut audio = alac_tone(44_100, 1, 16, 8);
        audio.sample_rate = rate;
        audio.channels = channels;
        audio.bits_per_sample = bits;
        assert_eq!(
            encode_alac_frames(&audio).unwrap_err().code(),
            "unsupported",
            "rate={rate} channels={channels} bits={bits}"
        );
    }
}

#[test]
fn alac_m4a_mp4_pcm16_roundtrips_deterministically_and_probes() {
    for (sample_rate, channels, frames) in [
        (44_100u32, 1u16, 10usize),
        (44_100, 2, 2_205),
        (48_000, 1, 9_000),
        (48_000, 2, 12_000),
        (8_000, 2, 800),
        (96_000, 2, 6_000),
    ] {
        let audio = tone_audio(sample_rate, channels, frames);
        let m4a = encode_alac_m4a(&audio).expect("encode alac m4a");
        let m4a_again = encode_alac_m4a(&audio).expect("encode alac m4a again");
        assert_eq!(m4a, m4a_again, "ALAC-in-M4A output must be deterministic");
        assert_eq!(&m4a[4..8], b"ftyp");
        assert_eq!(&m4a[8..12], b"M4A ");
        assert!(m4a.windows(4).any(|window| window == b"isom"));
        assert!(m4a.windows(4).any(|window| window == b"mp42"));
        assert!(m4a.windows(4).any(|window| window == b"moov"));
        assert!(m4a.windows(4).any(|window| window == b"mdat"));
        assert!(m4a.windows(4).any(|window| window == b"trak"));
        assert!(m4a.windows(4).any(|window| window == b"soun"));
        assert!(m4a.windows(4).any(|window| window == b"alac"));
        assert!(!m4a.windows(4).any(|window| window == b"stss"));

        let mp4 = encode_alac_mp4(&audio).expect("encode alac mp4");
        let mp4_again = encode_alac_mp4(&audio).expect("encode alac mp4 again");
        assert_eq!(mp4, mp4_again);
        assert_eq!(&mp4[8..12], b"isom");
        assert_eq!(&mp4[16..20], b"isom");
        assert_eq!(&mp4[20..24], b"mp41");
        assert_ne!(m4a, mp4);

        let chain = alac_chain(&m4a);
        let entry_start = chain[6].0;
        let cookie_start = chain[7].0;
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        assert_eq!(read_u16(&m4a, entry_start + 26), 16);
        assert_eq!(
            read_u32(&m4a, entry_start + 32) >> 16,
            if sample_rate <= 65_535 { sample_rate } else { 0 },
            "sample-entry 16.16 rate is zero above 65535 Hz"
        );
        assert_eq!(read_u32(&m4a, cookie_start), 36);
        assert_eq!(&m4a[cookie_start + 4..cookie_start + 8], b"alac");
        assert_eq!(&m4a[cookie_start + 8..cookie_start + 12], &[0, 0, 0, 0]);
        assert_eq!(read_u32(&m4a, cookie_start + 12), DEFAULT_ALAC_FRAME_LENGTH);
        assert_eq!(m4a[cookie_start + 16], 0);
        assert_eq!(m4a[cookie_start + 17], 16);
        assert_eq!(m4a[cookie_start + 18], 40);
        assert_eq!(m4a[cookie_start + 19], 10);
        assert_eq!(m4a[cookie_start + 20], 14);
        assert_eq!(m4a[cookie_start + 21], channels as u8);
        assert_eq!(read_u16(&m4a, cookie_start + 22), 255);
        assert!(read_u32(&m4a, cookie_start + 24) > 0);
        assert_eq!(
            read_u32(&m4a, cookie_start + 28),
            sample_rate * u32::from(channels) * 16
        );
        assert_eq!(read_u32(&m4a, cookie_start + 32), sample_rate);
        let (mdat_start, mdat_end) = box_span(&m4a, 0, m4a.len(), b"mdat");
        assert_eq!(chain[0].0, mdat_end, "moov must follow mdat");
        assert!(mdat_start < mdat_end);

        let decoded = decode_alac_m4a(&m4a).expect("decode alac m4a");
        assert_eq!(decoded, audio);
        let decoded_mp4 = decode_alac_mp4(&mp4).expect("decode alac mp4");
        assert_eq!(decoded_mp4, audio);
        let generic = decode_m4a(&m4a).expect("generic m4a decode");
        assert_eq!(generic, audio);
        let extended = decode_alac_m4a_extended(&m4a).expect("extended m4a decode");
        assert_eq!(extended.sample_rate, sample_rate);
        assert_eq!(extended.channels, channels);
        assert_eq!(extended.bits_per_sample, 16);
        assert_eq!(
            extended.samples_interleaved_i32.len(),
            frames * usize::from(channels)
        );
        let extended_mp4 = decode_alac_mp4_extended(&mp4).expect("extended mp4 decode");
        assert_eq!(extended_mp4, extended);

        let info = probe_media(&m4a).expect("probe alac m4a");
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.audio_codec.as_deref(), Some("alac"));
        assert_eq!(info.audio_sample_rate, Some(sample_rate));
        assert_eq!(info.audio_channels, Some(channels));
        assert_eq!(info.audio_bits_per_sample, Some(16));
        assert_eq!(info.audio_sample_frames, Some(frames as u64));
        let duration_ms = frames as u64 * 1_000 / u64::from(sample_rate);
        assert_eq!(info.audio_duration_ms, Some(duration_ms));
        assert_eq!(info.duration_ms, Some(duration_ms));
        assert_eq!(info.audio_profile, None);
        assert_eq!(info.video_codec, None);
        let info_mp4 = probe_media(&mp4).expect("probe alac mp4");
        assert_eq!(info_mp4, info);
    }
}

#[test]
fn alac_m4a_extended_24_bit_and_high_rates_roundtrip_and_probe() {
    for (sample_rate, channels, bits, frames) in [
        (8_000u32, 1u16, 16u8, 250usize),
        (44_100, 2, 16, 900),
        (48_000, 1, 24, 600),
        (48_000, 2, 24, 5_000),
        (192_000, 2, 24, 500),
        (96_000, 1, 24, 400),
        (192_000, 1, 16, 300),
        (11_025, 2, 24, 4_097),
    ] {
        let audio = alac_tone(sample_rate, channels, bits, frames);
        let m4a = encode_alac_m4a_extended(&audio).expect("extended m4a encode");
        let repeated = encode_alac_m4a_extended(&audio).expect("extended m4a encode again");
        assert_eq!(m4a, repeated);
        let mp4 = encode_alac_mp4_extended(&audio).expect("extended mp4 encode");
        assert_eq!(&m4a[8..12], b"M4A ");
        assert_eq!(&mp4[8..12], b"isom");

        let chain = alac_chain(&m4a);
        let entry_start = chain[6].0;
        let cookie_start = chain[7].0;
        assert_eq!(read_u16(&m4a, entry_start + 24), channels);
        assert_eq!(read_u16(&m4a, entry_start + 26), u16::from(bits));
        let entry_rate = read_u32(&m4a, entry_start + 32) >> 16;
        if sample_rate <= 65_535 {
            assert_eq!(entry_rate, sample_rate);
        } else {
            assert_eq!(entry_rate, 0, "16.16 sample-entry rate saturates above 65535");
        }
        assert_eq!(m4a[cookie_start + 17], bits);
        assert_eq!(m4a[cookie_start + 21], channels as u8);
        assert_eq!(read_u32(&m4a, cookie_start + 32), sample_rate);

        let decoded = decode_alac_m4a_extended(&m4a).expect("extended m4a decode");
        assert_eq!(decoded, audio);
        let decoded_mp4 = decode_alac_mp4_extended(&mp4).expect("extended mp4 decode");
        assert_eq!(decoded_mp4, audio);
        let info = probe_media(&m4a).expect("extended probe");
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert_eq!(info.audio_codec.as_deref(), Some("alac"));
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
            let wrapper = decode_alac_m4a(&m4a).expect("wrapper decode");
            assert_eq!(wrapper.sample_rate(), sample_rate);
            assert_eq!(wrapper.channels(), channels);
            assert_eq!(wrapper.samples().len(), frames * usize::from(channels));
            assert_eq!(decode_alac_mp4(&mp4).unwrap(), wrapper);
            assert_eq!(decode_m4a(&m4a).unwrap(), wrapper);
        } else {
            assert_eq!(decode_alac_m4a(&m4a).unwrap_err().code(), "unsupported");
            assert_eq!(decode_alac_mp4(&mp4).unwrap_err().code(), "unsupported");
            assert_eq!(decode_m4a(&m4a).unwrap_err().code(), "unsupported");
        }
    }
}

#[test]
fn alac_m4a_accepts_extra_entry_children_and_local_config_variants() {
    let audio = tone_audio(48_000, 2, 4_800);
    let good = encode_alac_m4a(&audio).expect("encode");
    let chain = alac_chain(&good);
    let (entry_start, entry_end) = chain[6];
    let free = make_box(b"free", &[0u8; 4]);
    let mut entry_payload = good[entry_start + 8..entry_end].to_vec();
    entry_payload.extend_from_slice(&free);
    let replaced = rebuild_entry(&good, &make_box(b"alac", &entry_payload));
    assert_eq!(probe_media(&replaced).expect("probe with free child").audio_codec.as_deref(), Some("alac"));
    assert_eq!(decode_alac_m4a(&replaced).expect("decode with free child"), audio);

    // maxFrameBytes = 0 (unknown) and maxRun = 0 are valid local encodings.
    let mut body = cookie_body(&good);
    body[4 + 12..4 + 16].copy_from_slice(&0u32.to_be_bytes());
    body[4 + 16..4 + 20].copy_from_slice(&0u32.to_be_bytes());
    body[4 + 10..4 + 12].copy_from_slice(&0u16.to_be_bytes());
    let local = rebuild_with_cookie_body(&good, &body);
    assert_eq!(probe_media(&local).expect("probe maxRun/maxFrameBytes/bitrate 0").audio_sample_frames, Some(4_800));
    assert_eq!(decode_alac_m4a(&local).expect("decode with unknown maxFrameBytes"), audio);

    // Nonzero maxRun equal to frame_length is accepted.
    let mut body = cookie_body(&good);
    body[4 + 10..4 + 12].copy_from_slice(&(DEFAULT_ALAC_FRAME_LENGTH as u16).to_be_bytes());
    let max_run = rebuild_with_cookie_body(&good, &body);
    assert_eq!(decode_alac_m4a(&max_run).expect("decode maxRun == frame_length"), audio);
}

#[test]
fn alac_m4a_rejects_malformed_cookies_entries_tables_and_frames() {
    let audio = tone_audio(48_000, 2, 4_800);
    let good = encode_alac_m4a(&audio).expect("encode");
    let chain = alac_chain(&good);
    let (moov_start, _) = chain[0];
    let (entry_start, entry_end) = chain[6];
    let (cookie_start, cookie_end) = chain[7];
    assert_eq!(cookie_end - cookie_start, 8 + 28);
    let (stbl_start, stbl_end) = chain[4];
    let (stsz_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stsz");
    let (stco_start, _) = box_span(&good, stbl_start + 8, stbl_end, b"stco");
    let (mdat_start, mdat_end) = box_span(&good, 0, good.len(), b"mdat");
    assert_eq!(moov_start, mdat_end);
    let body = cookie_body(&good);
    assert_eq!(body.len(), 28);
    let config_offset = cookie_start + 12;
    assert_eq!(config_offset, cookie_config_offset(&good));

    // Top-level and container framing errors.
    assert_eq!(probe_media(b"not an mp4 stream").unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a(b"not an mp4 stream").unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a_extended(&[]).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(probe_media(&good[..good.len() - 1]).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&good[..40]).unwrap_err().code(), "decode");
    assert_eq!(
        decode_alac_m4a_extended(&good[..good.len() - 1])
            .unwrap_err()
            .code(),
        "decode"
    );

    // Fragmented MP4 (mvex in moov) is unsupported.
    let mut moov_payload = good[moov_start + 8..chain[0].1].to_vec();
    moov_payload.extend_from_slice(&make_box(b"mvex", &[0u8; 8]));
    let mut fragmented = Vec::new();
    fragmented.extend_from_slice(&good[..moov_start]);
    fragmented.extend_from_slice(&make_box(b"moov", &moov_payload));
    fragmented.extend_from_slice(&good[chain[0].1..]);
    assert_eq!(probe_media(&fragmented).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&fragmented).unwrap_err().code(), "unsupported");

    // Cookie FullBox version/flags.
    let mut version_body = body.clone();
    version_body[0] = 1;
    let bad = rebuild_with_cookie_body(&good, &version_body);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "unsupported");
    for flag_offset in [1usize, 2, 3] {
        let mut flag_body = body.clone();
        flag_body[flag_offset] = 1;
        let bad = rebuild_with_cookie_body(&good, &flag_body);
        assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
        assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    }

    // Cookie body length and raw 24-byte config without FullBox wrapper.
    let mut short_body = body.clone();
    short_body.pop();
    assert_eq!(
        probe_media(&rebuild_with_cookie_body(&good, &short_body))
            .unwrap_err()
            .code(),
        "decode"
    );
    let mut long_body = body.clone();
    long_body.push(0);
    assert_eq!(
        decode_alac_m4a(&rebuild_with_cookie_body(&good, &long_body))
            .unwrap_err()
            .code(),
        "decode"
    );
    let raw_child = rebuild_with_cookie_body(&good, &body[4..]);
    assert_eq!(probe_media(&raw_child).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&raw_child).unwrap_err().code(), "decode");

    // Missing, renamed, and duplicate cookie children.
    let entry_payload = &good[entry_start + 8..entry_end];
    let missing_entry = make_box(b"alac", &entry_payload[..28]);
    let missing = rebuild_entry(&good, &missing_entry);
    assert_eq!(probe_media(&missing).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&missing).unwrap_err().code(), "decode");
    let mut renamed_payload = entry_payload.to_vec();
    renamed_payload[32..36].copy_from_slice(b"alax");
    let renamed = rebuild_entry(&good, &make_box(b"alac", &renamed_payload));
    assert_eq!(probe_media(&renamed).unwrap_err().code(), "decode");
    let mut duplicate_payload = entry_payload.to_vec();
    let cookie_box = make_box(b"alac", &body);
    duplicate_payload.extend_from_slice(&cookie_box);
    let duplicate = rebuild_entry(&good, &make_box(b"alac", &duplicate_payload));
    assert_eq!(probe_media(&duplicate).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&duplicate).unwrap_err().code(), "decode");

    // Cookie config fields.
    let set_raw = |bytes: &mut Vec<u8>, offset: usize, value: &[u8]| {
        let mut body = cookie_body(bytes);
        body[4 + offset..4 + offset + value.len()].copy_from_slice(value);
        *bytes = rebuild_with_cookie_body(bytes, &body);
    };

    // frame_length 0 -> decode; > max -> unsupported.
    let mut bad = good.clone();
    set_raw(&mut bad, 0, &0u32.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 0, &(MAX_ALAC_FRAME_LENGTH + 1).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "unsupported");

    // compatible_version != 0.
    let mut bad = good.clone();
    set_raw(&mut bad, 4, &[1]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "unsupported");

    // bit_depth unsupported; bit_depth disagreement with sample entry.
    let mut bad = good.clone();
    set_raw(&mut bad, 5, &[20]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    set_raw(&mut bad, 5, &[24]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a_extended(&bad).unwrap_err().code(), "decode");

    // channels unsupported/zero/disagreeing with sample entry.
    let mut bad = good.clone();
    set_raw(&mut bad, 9, &[0]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 9, &[3]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    set_raw(&mut bad, 9, &[1]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");

    // max_run/ kb / avg_bit_rate bounds.
    let mut bad = good.clone();
    set_raw(&mut bad, 10, &(DEFAULT_ALAC_FRAME_LENGTH as u16 + 1).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 8, &[25]);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    // With kb=0, probe succeeds (cookie is structurally valid) but compressed
    // frame decoding returns unsupported.
    let mut kb0_body = cookie_body(&good);
    kb0_body[4 + 8] = 0;
    let kb0 = rebuild_with_cookie_body(&good, &kb0_body);
    assert_eq!(probe_media(&kb0).expect("probe kb=0").audio_sample_frames, Some(4_800));
    assert_eq!(decode_alac_m4a(&kb0).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&kb0).unwrap_err().code(), "unsupported");

    let mut bad = good.clone();
    let too_high_bitrate = 48_000u32 * 2 * 16 * 2 + 1;
    set_raw(&mut bad, 16, &too_high_bitrate.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");

    // sample_rate mismatch with 16.16 entry field, zero, and outside profile.
    let mut bad = good.clone();
    set_raw(&mut bad, 20, &44_100u32.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 20, &0u32.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 20, &(MAX_ALAC_SAMPLE_RATE + 1).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");

    // maxFrameBytes smaller than an encoded sample -> decode error.
    let mut bad = good.clone();
    set_raw(&mut bad, 12, &4u32.to_be_bytes());
    assert_eq!(probe_media(&bad).expect("probe small maxFrameBytes").audio_codec.as_deref(), Some("alac"));
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    set_raw(&mut bad, 12, &(MAX_ALAC_CODED_BYTES as u32 + 1).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");

    // Sample entry field validation and encrypted entries.
    let mut bad = good.clone();
    bad[entry_start + 4..entry_start + 8].copy_from_slice(b"enca");
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&bad).unwrap_err().code(), "unsupported");
    let mut bad = good.clone();
    bad[entry_start + 24..entry_start + 26].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 26..entry_start + 28].copy_from_slice(&24u16.to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a_extended(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    bad[entry_start + 32..entry_start + 36].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");

    let mut encrypted_payload = entry_payload.to_vec();
    encrypted_payload.extend_from_slice(&make_box(b"sinf", &[0u8; 8]));
    let encrypted = rebuild_entry(&good, &make_box(b"alac", &encrypted_payload));
    assert_eq!(probe_media(&encrypted).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a(&encrypted).unwrap_err().code(), "unsupported");

    // Frame/sample data corruption and truncation.
    let mut bad = good.clone();
    bad[mdat_start + 8] ^= 0x04; // flips the element instance field to nonzero
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    let mut bad = good.clone();
    let first_size = read_u32(&bad, stsz_start + 20);
    write_u32(&mut bad, stsz_start + 20, first_size - 1);
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a_extended(&bad).unwrap_err().code(), "decode");

    // stsz sample count beyond the 1,000,000 MP4 limit.
    let mut bad = good.clone();
    write_u32(&mut bad, stsz_start + 16, 1_000_001);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&bad).unwrap_err().code(), "unsupported");

    // Chunk offset out of file bounds.
    let mut bad = good.clone();
    write_u32(&mut bad, stco_start + 16, u32::try_from(good.len() + 16).unwrap());
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");

    // Cookie box type mismatch.
    let mut bad = good.clone();
    bad[cookie_start + 4..cookie_start + 8].copy_from_slice(b"alax");
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");

    // Corrupted stsd entry size / framing.
    let mut bad = good.clone();
    write_u32(&mut bad, entry_start, 4);
    assert_eq!(probe_media(&bad).unwrap_err().code(), "decode");
    assert_eq!(decode_alac_m4a(&bad).unwrap_err().code(), "decode");

    // The sample entry with deleted cookie box exactly at the fixed boundary.
    let no_cookie = rebuild_entry(&good, &make_box(b"alac", &entry_payload[..28]));
    assert_eq!(decode_alac_m4a(&no_cookie).unwrap_err().code(), "decode");
    assert_eq!(probe_media(&no_cookie).unwrap_err().code(), "decode");
}

#[test]
fn alac_codec_rejects_invalid_m4a_inputs_and_preserves_existing_mp4_codecs() {
    let empty = AudioBuffer::new(44_100, 1, Vec::new()).expect("empty buffer");
    assert_eq!(encode_alac_m4a(&empty).unwrap_err().code(), "invalid_frame");
    assert_eq!(encode_alac_mp4(&empty).unwrap_err().code(), "invalid_frame");
    let three_channels = AudioBuffer::new(44_100, 3, vec![0; 3 * 40]).expect("3ch buffer");
    assert_eq!(encode_alac_m4a(&three_channels).unwrap_err().code(), "unsupported");
    let high_rate = AudioBuffer::new(192_000, 1, vec![0; 400]).expect("high-rate buffer");
    assert_eq!(encode_alac_m4a(&high_rate).unwrap_err().code(), "unsupported");
    let mut bad_format = alac_tone(44_100, 1, 16, 100);
    bad_format.bits_per_sample = 12;
    assert_eq!(encode_alac_m4a_extended(&bad_format).unwrap_err().code(), "unsupported");
    let empty_extended = AlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 16,
        samples_interleaved_i32: Vec::new(),
    };
    assert_eq!(
        encode_alac_m4a_extended(&empty_extended).unwrap_err().code(),
        "invalid_frame"
    );
    let mut ragged = alac_tone(44_100, 2, 16, 100);
    ragged.samples_interleaved_i32.pop();
    assert_eq!(
        encode_alac_m4a_extended(&ragged).unwrap_err().code(),
        "invalid_frame"
    );

    // Existing HE-AAC M4A stays unaffected and is not an ALAC track.
    let tone = tone_audio(48_000, 1, 6_000);
    let heaac = encode_heaac_m4a(&tone, 32).expect("heaac m4a");
    let info = probe_media(&heaac).expect("probe heaac m4a");
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(decode_alac_m4a(&heaac).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&heaac).unwrap_err().code(), "unsupported");
    assert!(decode_m4a(&heaac).is_ok());

    // Existing FLAC-in-M4A stays unaffected and is not an ALAC track.
    let flac = encode_flac_m4a(&tone).expect("flac m4a");
    let flac_info = probe_media(&flac).expect("probe flac m4a");
    assert_eq!(flac_info.audio_codec.as_deref(), Some("flac"));
    assert_eq!(decode_alac_m4a(&flac).unwrap_err().code(), "unsupported");
    assert_eq!(decode_alac_m4a_extended(&flac).unwrap_err().code(), "unsupported");
    assert_eq!(decode_flac_m4a(&flac).expect("decode flac m4a"), tone);
}
