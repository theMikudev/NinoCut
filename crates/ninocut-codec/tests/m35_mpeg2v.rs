//! Integration tests for raw MPEG-2/MPEG-1 video elementary streams (M35).
//!
//! All streams are synthetic, hand-built bitstreams so the tests are network-free
//! and need no encoder or external runtime.

use ninocut_codec::{
    CodecError, ContainerFormat, MAX_MPEG2_BYTES, MAX_MPEG2_DIMENSION, MAX_MPEG2_FRAMES,
    MAX_MPEG2_PIXELS, decode_mpeg_video, probe_media, probe_media_path, probe_mpeg_video,
};

struct BitWriter {
    bytes: Vec<u8>,
    bit: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit: 0,
        }
    }

    fn put(&mut self, value: u32, bits: u32) {
        for shift in (0..bits).rev() {
            if self.bit == 0 {
                self.bytes.push(0);
            }
            if (value >> shift) & 1 != 0 {
                let last = self.bytes.len() - 1;
                self.bytes[last] |= 1 << (7 - self.bit);
            }
            self.bit = (self.bit + 1) % 8;
        }
    }

    fn code(&mut self, bits: &str) {
        for ch in bits.chars() {
            if ch != ' ' {
                self.put(u32::from(ch == '1'), 1);
            }
        }
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
        }
    }

    fn start(&mut self, code: u8) {
        self.align();
        self.bytes.extend_from_slice(&[0, 0, 1, code]);
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn dc_diff(out: &mut BitWriter, diff: i32) {
    const TABLE: [&str; 12] = [
        "100", "00", "01", "101", "110", "1110", "1111 0", "1111 10", "1111 110",
        "1111 1110", "1111 1111 0", "1111 1111 1",
    ];
    if diff == 0 {
        out.code(TABLE[0]);
        return;
    }
    let size = 32 - diff.unsigned_abs().leading_zeros();
    out.code(TABLE[size as usize]);
    let mapped = if diff > 0 { diff } else { diff + (1 << size) - 1 };
    out.put(mapped as u32, size);
}

fn chroma_dc(out: &mut BitWriter, diff: i32) {
    const TABLE: [&str; 12] = [
        "00",
        "01",
        "10",
        "110",
        "1110",
        "1111 0",
        "1111 10",
        "1111 110",
        "1111 1110",
        "1111 1111 0",
        "1111 1111 10",
        "1111 1111 11",
    ];
    if diff == 0 {
        out.code(TABLE[0]);
        return;
    }
    let size = 32 - diff.unsigned_abs().leading_zeros();
    out.code(TABLE[size as usize]);
    let mapped = if diff > 0 { diff } else { diff + (1 << size) - 1 };
    out.put(mapped as u32, size);
}

#[derive(Clone, Copy)]
struct SeqSpec {
    width: u32,
    height: u32,
    mpeg2: bool,
    progressive: bool,
    chroma: u32,
}

#[derive(Clone, Copy)]
struct PicSpec {
    temporal_reference: u16,
    picture_type: u8,
    picture_structure: u8,
    top_field_first: bool,
    repeat_first_field: bool,
}

fn intra_pic() -> PicSpec {
    PicSpec {
        temporal_reference: 0,
        picture_type: 1,
        picture_structure: 3,
        top_field_first: false,
        repeat_first_field: false,
    }
}

fn write_sequence(w: &mut BitWriter, seq: SeqSpec) {
    w.start(0xB3);
    w.put(seq.width & 0xFFF, 12);
    w.put(seq.height & 0xFFF, 12);
    w.put(1, 4); // square pixels
    w.put(3, 4); // 25 fps
    w.put(1000, 18);
    w.put(1, 1);
    w.put(10, 10);
    w.put(0, 1);
    w.put(0, 1);
    w.put(0, 1);
    if seq.mpeg2 {
        w.start(0xB5);
        w.put(1, 4); // sequence extension
        w.put(0x48, 8); // Main@Main
        w.put(u32::from(seq.progressive), 1);
        w.put(seq.chroma, 2);
        w.put((seq.width >> 12) & 3, 2);
        w.put((seq.height >> 12) & 3, 2);
        w.put(0, 12);
        w.put(1, 1);
        w.put(0, 8);
        w.put(0, 1);
        w.put(0, 2);
        w.put(0, 5);
    }
}

fn write_picture_header(w: &mut BitWriter, seq: SeqSpec, pic: PicSpec) {
    w.start(0x00);
    w.put(u32::from(pic.temporal_reference), 10);
    w.put(u32::from(pic.picture_type), 3);
    w.put(0xFFFF, 16);
    w.put(0, 1);
    if seq.mpeg2 {
        w.start(0xB5);
        w.put(8, 4); // picture coding extension
        for _ in 0..4 {
            w.put(15, 4); // f_code
        }
        w.put(0, 2); // 8-bit intra DC precision
        w.put(u32::from(pic.picture_structure), 2);
        w.put(u32::from(pic.top_field_first), 1);
        w.put(u32::from(pic.picture_structure == 3), 1); // frame_pred_frame_dct
        w.put(0, 1); // concealment_motion_vectors
        w.put(0, 1); // q_scale_type
        w.put(0, 1); // intra_vlc_format
        w.put(0, 1); // alternate_scan
        w.put(u32::from(pic.repeat_first_field), 1);
        w.put(1, 1); // chroma_420_type
        w.put(1, 1); // progressive_frame
        w.put(0, 1); // composite_display_flag
    }
}

fn write_picture(
    w: &mut BitWriter,
    seq: SeqSpec,
    pic: PicSpec,
    mut write_mb: impl FnMut(&mut BitWriter, usize),
) {
    write_picture_header(w, seq, pic);
    let mb_width = seq.width.div_ceil(16) as usize;
    let frame_mb_rows = if seq.mpeg2 && !seq.progressive {
        2 * (seq.height as usize).div_ceil(32)
    } else {
        (seq.height as usize).div_ceil(16)
    };
    let slice_rows = if pic.picture_structure == 3 {
        frame_mb_rows
    } else {
        frame_mb_rows / 2
    };
    let mb_type = if pic.picture_type == 1 || !seq.mpeg2 {
        "1"
    } else {
        "0001 1" // MB_INTRA in P/B pictures
    };
    for row in 0..slice_rows {
        w.start(u8::try_from(row + 1).expect("slice row fits u8"));
        w.put(8, 5); // quantiser_scale_code
        w.put(0, 1); // extra_bit_slice
        for mb in 0..mb_width {
            w.code("1"); // macroblock_address_increment
            w.code(mb_type);
            write_mb(w, mb);
        }
    }
}

fn flat_mb(w: &mut BitWriter, mb: usize, dc_luma: u8, chroma_blocks: usize) {
    let nblocks = 4 + chroma_blocks;
    for block in 0..nblocks {
        if block < 4 {
            let diff = if mb == 0 && block == 0 {
                i32::from(dc_luma) - 128
            } else {
                0
            };
            dc_diff(w, diff);
        } else {
            chroma_dc(w, 0);
        }
        w.code("10"); // EOB
    }
}

fn flat_stream(dc_luma: u8, mpeg2: bool, width: u32, height: u32, chroma: u32) -> Vec<u8> {
    let seq = SeqSpec {
        width,
        height,
        mpeg2,
        progressive: true,
        chroma,
    };
    let chroma_blocks = if chroma == 2 { 4 } else { 2 };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    write_picture(&mut w, seq, intra_pic(), |w, mb| {
        flat_mb(w, mb, dc_luma, chroma_blocks);
    });
    w.start(0xB7);
    w.finish()
}

fn write_intra_picture(
    w: &mut BitWriter,
    seq: SeqSpec,
    temporal_reference: u16,
    picture_type: u8,
    dc_luma: u8,
) {
    let pic = PicSpec {
        temporal_reference,
        picture_type,
        picture_structure: 3,
        top_field_first: false,
        repeat_first_field: false,
    };
    let chroma_blocks = if seq.chroma == 2 { 4 } else { 2 };
    write_picture(w, seq, pic, |w, mb| {
        flat_mb(w, mb, dc_luma, chroma_blocks);
    });
}

fn gray(dc: u8) -> u8 {
    let y = i32::from(dc) - 16;
    (((298 * y) + 128) >> 8).clamp(0, 255) as u8
}

fn rgb_bt601(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let y = i32::from(y) - 16;
    let cb = i32::from(cb) - 128;
    let cr = i32::from(cr) - 128;
    let r = ((298 * y + 409 * cr + 128) >> 8).clamp(0, 255) as u8;
    let g = ((298 * y - 100 * cb - 208 * cr + 128) >> 8).clamp(0, 255) as u8;
    let b = ((298 * y + 516 * cb + 128) >> 8).clamp(0, 255) as u8;
    [r, g, b]
}

fn pixel_at(rgba: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let index = (y * width + x) * 4;
    [rgba[index], rgba[index + 1], rgba[index + 2], rgba[index + 3]]
}

fn assert_solid(rgba: &[u8], expected: [u8; 4]) {
    assert_eq!(rgba.len() % 4, 0);
    for pixel in rgba.chunks_exact(4) {
        assert_eq!(
            [pixel[0], pixel[1], pixel[2], pixel[3]],
            expected
        );
    }
}

#[test]
fn probes_and_decodes_mpeg2_intra() {
    let stream = flat_stream(160, true, 32, 16, 1);
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!(info.container, ContainerFormat::Mpeg2Video);
    assert_eq!(info.video_codec.as_deref(), Some("mpeg2video"));
    assert_eq!(info.width, Some(32));
    assert_eq!(info.height, Some(16));
    assert_eq!(info.frame_rate, Some((25, 1)));
    assert_eq!(info.frame_count, Some(1));
    assert_eq!(info.duration_ms, Some(40));
    assert!(info.has_video);
    assert!(!info.has_audio);

    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 1);
    assert_eq!((frames[0].width(), frames[0].height()), (32, 16));
    assert_eq!(frames[0].rgba().len(), 32 * 16 * 4);
    let expected = gray(160);
    assert_solid(frames[0].rgba(), [expected, expected, expected, 255]);

    let again = decode_mpeg_video(&stream).expect("decode again");
    assert_eq!(frames[0].rgba(), again[0].rgba());

    let detected = probe_media(&stream).expect("probe_media");
    assert_eq!(detected.container, ContainerFormat::Mpeg2Video);
    assert_eq!(detected.video_codec.as_deref(), Some("mpeg2video"));
}

#[test]
fn probes_and_decodes_mpeg1_intra_by_content() {
    let stream = flat_stream(140, false, 32, 16, 1);
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!(info.container, ContainerFormat::Mpeg1Video);
    assert_eq!(info.video_codec.as_deref(), Some("mpeg1video"));
    assert_eq!(info.width, Some(32));
    assert_eq!(info.height, Some(16));
    assert_eq!(info.frame_rate, Some((25, 1)));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 1);
    let expected = gray(140);
    assert_solid(frames[0].rgba(), [expected, expected, expected, 255]);

    let path = std::env::temp_dir().join(format!(
        "ninocut-m35-mpeg1-content-{}.bin",
        std::process::id()
    ));
    std::fs::write(&path, &stream).expect("write temp mpeg1 stream");
    let path_info = probe_media_path(&path);
    let _ = std::fs::remove_file(&path);
    let path_info = path_info.expect("probe path");
    assert_eq!(path_info.container, ContainerFormat::Mpeg1Video);
    assert_eq!(path_info.video_codec.as_deref(), Some("mpeg1video"));
    assert_eq!(path_info.width, Some(32));
    assert_eq!(path_info.height, Some(16));
}

#[test]
fn detection_validates_start_codes_and_does_not_collide() {
    let mpeg2 = flat_stream(160, true, 32, 16, 1);
    let mut padded = vec![0u8; 4];
    padded.extend_from_slice(&mpeg2);
    assert_eq!(
        probe_media(&padded).expect("padded stream").container,
        ContainerFormat::Mpeg2Video
    );

    let samples: &[&[u8]] = &[
        // H.264 Annex-B SPS
        &[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0x95, 0xa8, 0x14, 0x01],
        // HEVC VPS
        &[0, 0, 0, 1, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60],
        // MPEG-TS sync packets
        &[0x47, 0x40, 0x11, 0x10, 0x00, 0x42, 0xf0, 0x25, 0x00, 0x01, 0xc1, 0x00],
        b"garbage not an MPEG video stream",
    ];
    for sample in samples {
        if let Ok(info) = probe_media(sample) {
            assert_ne!(info.container, ContainerFormat::Mpeg1Video);
            assert_ne!(info.container, ContainerFormat::Mpeg2Video);
        }
    }

    // Non-zero bytes before the sequence header are not an MPEG video stream.
    let mut junk_before = b"junk".to_vec();
    junk_before.extend_from_slice(&mpeg2);
    if let Ok(info) = probe_media(&junk_before) {
        assert_ne!(info.container, ContainerFormat::Mpeg1Video);
        assert_ne!(info.container, ContainerFormat::Mpeg2Video);
    }

    // A truncated sequence header fails start-code validation.
    let mut bad = BitWriter::new();
    bad.start(0xB3);
    bad.put(1, 4);
    if let Ok(info) = probe_media(&bad.finish()) {
        assert_ne!(info.container, ContainerFormat::Mpeg1Video);
        assert_ne!(info.container, ContainerFormat::Mpeg2Video);
    }
}

#[test]
fn rejects_4_4_4_chroma_as_unsupported() {
    let seq = SeqSpec {
        width: 16,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 3,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    write_picture(&mut w, seq, intra_pic(), |w, mb| flat_mb(w, mb, 160, 2));
    w.start(0xB7);
    let stream = w.finish();
    match probe_mpeg_video(&stream) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("4:4:4"), "{message}");
        }
        Ok(_) => panic!("expected Unsupported for 4:4:4 probe"),
        Err(other) => panic!("expected Unsupported for 4:4:4 probe, got {other:?}"),
    }
    match decode_mpeg_video(&stream) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("4:4:4"), "{message}");
        }
        Ok(frames) => panic!("expected Unsupported for 4:4:4 decode, got {} frames", frames.len()),
        Err(other) => panic!("expected Unsupported for 4:4:4 decode, got {other:?}"),
    }
}

#[test]
fn converts_420_chroma_with_bt601_limited_range() {
    let seq = SeqSpec {
        width: 32,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 1,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    write_picture(&mut w, seq, intra_pic(), |w, mb| {
        for block in 0..6 {
            if block < 4 {
                dc_diff(w, if mb == 0 && block == 0 { 160 - 128 } else { 0 });
            } else if block == 4 {
                chroma_dc(w, if mb == 0 { 2 } else { 4 });
            } else {
                chroma_dc(w, if mb == 0 { -2 } else { 0 });
            }
            w.code("10");
        }
    });
    w.start(0xB7);
    let stream = w.finish();
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!((info.width, info.height), (Some(32), Some(16)));
    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert_eq!((frame.width(), frame.height()), (32, 16));
    let left = rgb_bt601(160, 130, 126);
    let right = rgb_bt601(160, 134, 126);
    assert_ne!(left, right);
    for y in 0..16usize {
        for x in 0..32usize {
            let expected = if x < 16 { left } else { right };
            assert_eq!(
                pixel_at(frame.rgba(), 32, x, y),
                [expected[0], expected[1], expected[2], 255],
                "pixel ({x},{y})"
            );
        }
    }
}

#[test]
fn decodes_422_chroma_with_full_height_rows() {
    let seq = SeqSpec {
        width: 16,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 2,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    write_picture(&mut w, seq, intra_pic(), |w, mb| {
        for block in 0..8 {
            if block < 4 {
                dc_diff(w, if mb == 0 && block == 0 { 160 - 128 } else { 0 });
            } else if block == 4 {
                chroma_dc(w, 2); // top Cb = 130
            } else if block == 5 {
                chroma_dc(w, 0); // Cr = 128
            } else if block == 6 {
                chroma_dc(w, 4); // bottom Cb = 134
            } else {
                chroma_dc(w, 0); // Cr = 128
            }
            w.code("10");
        }
    });
    w.start(0xB7);
    let stream = w.finish();
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!(info.container, ContainerFormat::Mpeg2Video);
    assert_eq!((info.width, info.height), (Some(16), Some(16)));
    let frames = decode_mpeg_video(&stream).expect("decode 4:2:2");
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert_eq!((frame.width(), frame.height()), (16, 16));
    let top = rgb_bt601(160, 130, 128);
    let bottom = rgb_bt601(160, 134, 128);
    assert_ne!(top, bottom);
    for y in 0..16usize {
        let expected = if y < 8 { top } else { bottom };
        for x in 0..16usize {
            assert_eq!(
                pixel_at(frame.rgba(), 16, x, y),
                [expected[0], expected[1], expected[2], 255],
                "pixel ({x},{y})"
            );
        }
    }
}

#[test]
fn decodes_odd_dimensions_cropped_to_coded_size() {
    let stream = flat_stream(160, true, 17, 9, 1);
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!((info.width, info.height), (Some(17), Some(9)));
    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 1);
    assert_eq!((frames[0].width(), frames[0].height()), (17, 9));
    assert_eq!(frames[0].rgba().len(), 17 * 9 * 4);
    let expected = gray(160);
    assert_solid(frames[0].rgba(), [expected, expected, expected, 255]);
}

#[test]
fn outputs_reordered_b_frames_in_display_order() {
    let seq = SeqSpec {
        width: 16,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 1,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    write_intra_picture(&mut w, seq, 0, 1, 100); // I
    write_intra_picture(&mut w, seq, 3, 2, 110); // P
    write_intra_picture(&mut w, seq, 1, 3, 120); // B
    write_intra_picture(&mut w, seq, 2, 3, 130); // B
    w.start(0xB7);
    let stream = w.finish();
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!(info.frame_count, Some(4));
    assert_eq!(info.duration_ms, Some(160));
    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 4);
    for (frame, dc) in frames.iter().zip([100u8, 120, 130, 110]) {
        assert_eq!(frame.width(), 16);
        assert_eq!(frame.height(), 16);
        let expected = gray(dc);
        assert_solid(frame.rgba(), [expected, expected, expected, 255]);
    }
}

#[test]
fn weaves_field_pictures_into_one_frame() {
    let seq = SeqSpec {
        width: 16,
        height: 32,
        mpeg2: true,
        progressive: false,
        chroma: 1,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    let field = |structure: u8| PicSpec {
        temporal_reference: 0,
        picture_type: 1,
        picture_structure: structure,
        top_field_first: false,
        repeat_first_field: false,
    };
    write_picture(&mut w, seq, field(1), |w, mb| flat_mb(w, mb, 140, 2));
    write_picture(&mut w, seq, field(2), |w, mb| flat_mb(w, mb, 180, 2));
    w.start(0xB7);
    let stream = w.finish();
    let info = probe_mpeg_video(&stream).expect("probe");
    assert_eq!(info.frame_count, Some(1));
    assert_eq!((info.width, info.height), (Some(16), Some(32)));
    let frames = decode_mpeg_video(&stream).expect("decode");
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert_eq!((frame.width(), frame.height()), (16, 32));
    for y in 0..32usize {
        let dc = if y % 2 == 0 { 140 } else { 180 };
        let g = gray(dc);
        for x in 0..16usize {
            assert_eq!(
                pixel_at(frame.rgba(), 16, x, y),
                [g, g, g, 255],
                "pixel ({x},{y})"
            );
        }
    }
}

#[test]
fn repeat_first_field_does_not_duplicate_frames() {
    let seq = SeqSpec {
        width: 16,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 1,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    let pic = PicSpec {
        temporal_reference: 0,
        picture_type: 1,
        picture_structure: 3,
        top_field_first: false,
        repeat_first_field: true,
    };
    write_picture(&mut w, seq, pic, |w, mb| flat_mb(w, mb, 160, 2));
    w.start(0xB7);
    let frames = decode_mpeg_video(&w.finish()).expect("decode");
    assert_eq!(frames.len(), 1);
    let expected = gray(160);
    assert_solid(frames[0].rgba(), [expected, expected, expected, 255]);
}

#[test]
fn rejects_malformed_and_truncated_inputs_with_typed_errors() {
    assert!(matches!(probe_mpeg_video(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_mpeg_video(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        probe_mpeg_video(b"not mpeg video"),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_mpeg_video(b"not mpeg video"),
        Err(CodecError::Decode(_))
    ));

    let mut header = BitWriter::new();
    header.start(0xB3);
    header.put(1, 4);
    assert!(matches!(
        probe_mpeg_video(&header.finish()),
        Err(CodecError::Decode(_))
    ));

    let stream = flat_stream(120, true, 32, 16, 1);
    assert!(matches!(
        decode_mpeg_video(&stream[..stream.len() / 2]),
        Err(CodecError::Decode(_))
    ));

    for cut in 0..=stream.len() {
        let _ = probe_mpeg_video(&stream[..cut]);
        let _ = decode_mpeg_video(&stream[..cut]);
    }

    // Deterministic mutation fuzzing must never panic on untrusted input.
    let mut state = 0x1234_5678u32;
    for _ in 0..200 {
        let mut mutated = stream.clone();
        for _ in 0..3 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let index = (stream.len() / 2) + (state as usize % (stream.len() / 2));
            mutated[index] ^= (state >> 8) as u8;
        }
        let _ = probe_mpeg_video(&mutated);
        let _ = decode_mpeg_video(&mutated);
    }
}

#[test]
fn exposes_documented_limits_and_rejects_oversized_headers() {
    assert_eq!(MAX_MPEG2_DIMENSION, 16_384);
    assert_eq!(MAX_MPEG2_FRAMES, 100_000);
    assert_eq!(MAX_MPEG2_BYTES, 1024 * 1024 * 1024);
    assert_eq!(MAX_MPEG2_PIXELS, 64 * 1024 * 1024);

    // 16383 x 8000 exceeds the 64 megapixel per-frame budget.
    let mut w = BitWriter::new();
    write_sequence(
        &mut w,
        SeqSpec {
            width: 16_383,
            height: 8_000,
            mpeg2: true,
            progressive: true,
            chroma: 1,
        },
    );
    match probe_mpeg_video(&w.finish()) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("pixel limit"), "{message}");
        }
        Ok(_) => panic!("expected Unsupported pixel limit"),
        Err(other) => panic!("expected Unsupported pixel limit, got {other:?}"),
    }

    // Zero dimensions are invalid, not unsupported.
    let mut w = BitWriter::new();
    write_sequence(
        &mut w,
        SeqSpec {
            width: 0,
            height: 16,
            mpeg2: true,
            progressive: true,
            chroma: 1,
        },
    );
    match probe_mpeg_video(&w.finish()) {
        Err(CodecError::Decode(_)) => {}
        Ok(_) => panic!("expected Decode for zero width"),
        Err(other) => panic!("expected Decode for zero width, got {other:?}"),
    }

    // More than MAX_MPEG2_FRAMES picture headers is rejected by probe before decoding.
    let seq = SeqSpec {
        width: 16,
        height: 16,
        mpeg2: true,
        progressive: true,
        chroma: 1,
    };
    let mut w = BitWriter::new();
    write_sequence(&mut w, seq);
    for index in 0..=MAX_MPEG2_FRAMES {
        write_picture_header(
            &mut w,
            seq,
            PicSpec {
                temporal_reference: (index & 0x3FF) as u16,
                picture_type: 1,
                picture_structure: 3,
                top_field_first: false,
                repeat_first_field: false,
            },
        );
    }
    match probe_mpeg_video(&w.finish()) {
        Err(CodecError::Unsupported(message)) => {
            assert!(message.contains("100000"), "{message}");
        }
        Ok(_) => panic!("expected Unsupported frame limit"),
        Err(other) => panic!("expected Unsupported frame limit, got {other:?}"),
    }
}
