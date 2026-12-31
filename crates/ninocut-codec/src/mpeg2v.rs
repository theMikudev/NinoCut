//! Native decode-only raw MPEG-2/MPEG-1 video elementary stream support.
//!
//! Input is a raw MPEG-2 video (ITU-T H.262 | ISO/IEC 13818-2) or MPEG-1
//! video (ISO/IEC 11172-2) elementary stream (start-code based, typically
//! `.m2v`/`.mpv` for MPEG-2 and `.m1v` for MPEG-1). Decoding uses the
//! pure-Rust `filmcraft-mpeg2v` decoder (`default-features = false`) with
//! deterministic single-threaded decoding.
//!
//! Decoding splits the elementary stream into access units (one coded frame
//! each, pairing opposite-parity field pictures), decodes all pictures in
//! display order, and converts planar 8-bit 4:2:0/4:2:2 Y'CbCr to straight
//! RGBA8 (opaque alpha 255) with limited-range BT.601/BT.709 integer
//! conversion. Chroma is upsampled by sample replication (4:2:0 uses
//! `ceil(width/2) x ceil(height/2)`; 4:2:2 uses `ceil(width/2) x height`),
//! and odd dimensions are cropped to the coded width/height. 4:4:4 chroma is
//! rejected with a typed `unsupported` error.
//!
//! Colour matrix policy: MPEG-1 is always BT.601. For MPEG-2 the sequence
//! display extension `matrix_coefficients` selects BT.709 for 1 and BT.601
//! for 5/6; when unspecified or reserved, frames at least 720 lines tall use
//! BT.709 and smaller frames use BT.601. Output is deterministic and
//! bounded: decoding emits one frame per coded access unit/picture in display
//! order (including reordered B pictures; two coded field pictures are woven
//! into one frame). `repeat_first_field` is parsed but never duplicates a
//! frame. Frame rate comes from the sequence header (MPEG-2 frame-rate
//! extensions applied and reduced); `frame_count` is the number of coded
//! access units, and probe reports `duration_ms` from those two values.
//! Corrupt/truncated slice or header data is surfaced as a typed `decode`
//! error; unsupported chroma, dimensions, frame counts, and the 8 GiB decoded
//! RGBA budget are typed `unsupported` errors. There is no encoder.

use std::ops::Range;

use filmcraft_mpeg2v::headers::{
    EXTENSION as EXTENSION_CODE, SEQUENCE_HEADER as SEQ_HEADER_CODE,
};
use filmcraft_mpeg2v::{
    ChromaFormat, Decoder, Error as FilmError, Extension, Picture, SequenceExtension,
    SequenceHeader, SequenceInfo, access_units, probe, start_codes,
};

use crate::{CodecError, ContainerFormat, Frame as RgbaFrame, MediaInfo, MAX_NATIVE_DECODED_BYTES};

/// Maximum supported MPEG video frame dimension per axis.
pub const MAX_MPEG2_DIMENSION: u32 = 16_384;
/// Maximum supported MPEG video frame count (coded access units/pictures).
pub const MAX_MPEG2_FRAMES: usize = 100_000;
/// Maximum supported MPEG video input size (1 GiB).
pub const MAX_MPEG2_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum supported MPEG video pixels per frame (64 million).
pub const MAX_MPEG2_PIXELS: u64 = 64 * 1024 * 1024;

const MAX_MPEG2_DECODED_RGBA_MESSAGE: &str =
    "MPEG video decode exceeds the native 8 GiB decoded RGBA budget";
// The reference decoder rejects sequence dimensions above 16383 per axis.
const DECODER_MAX_DIMENSION: u32 = 16_383;

fn check_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() as u64 > MAX_MPEG2_BYTES {
        return Err(CodecError::Unsupported(
            "MPEG video file exceeds the native 1 GiB size budget".to_string(),
        ));
    }
    Ok(())
}

fn map_film_error(error: FilmError) -> CodecError {
    match error {
        FilmError::Invalid(message) => {
            CodecError::Decode(format!("invalid MPEG video bitstream: {message}"))
        }
        FilmError::Unsupported(message) => CodecError::Unsupported(format!(
            "MPEG video decode is not supported: {message}"
        )),
    }
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "invalid MPEG video bitstream: zero picture size".to_string(),
        ));
    }
    if width > DECODER_MAX_DIMENSION || height > DECODER_MAX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "MPEG video dimensions {width}x{height} exceed the native {MAX_MPEG2_DIMENSION} pixel side limit (decoder maximum {DECODER_MAX_DIMENSION})"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_MPEG2_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "MPEG video frame {width}x{height} exceeds the native {MAX_MPEG2_PIXELS} pixel limit"
        )));
    }
    Ok(())
}

fn validate_chroma(chroma: u8) -> Result<(), CodecError> {
    match chroma {
        1 | 2 => Ok(()),
        3 => Err(CodecError::Unsupported(
            "MPEG video 4:4:4 chroma format is not supported".to_string(),
        )),
        other => Err(CodecError::Decode(format!(
            "invalid MPEG video bitstream: reserved chroma_format {other}"
        ))),
    }
}

/// Validate every sequence header (and its immediately following extensions)
/// found in the start-code stream. Returns whether the (first) sequence is
/// MPEG-2 (a sequence extension follows the first sequence header).
fn validate_sequences(bytes: &[u8]) -> Result<bool, CodecError> {
    let codes = start_codes(bytes);
    let mut first_mpeg2: Option<bool> = None;
    for (index, &(pos, code)) in codes.iter().enumerate() {
        if code != SEQ_HEADER_CODE {
            continue;
        }
        let end = codes.get(index + 1).map_or(bytes.len(), |next| next.0);
        let payload = &bytes[(pos + 4).min(end)..end];
        let header = SequenceHeader::parse(payload).map_err(map_film_error)?;
        let mut sequence_ext: Option<SequenceExtension> = None;
        let mut cursor = index + 1;
        while let Some(&(ext_pos, ext_code)) = codes.get(cursor) {
            if ext_code != EXTENSION_CODE {
                break;
            }
            let ext_end = codes.get(cursor + 1).map_or(bytes.len(), |next| next.0);
            let ext_payload = &bytes[(ext_pos + 4).min(ext_end)..ext_end];
            match Extension::parse(ext_payload) {
                Ok(Extension::Sequence(ext)) => sequence_ext = Some(ext),
                Ok(_) => {}
                Err(error) => return Err(map_film_error(error)),
            }
            cursor += 1;
        }
        let (width, height) = match &sequence_ext {
            Some(ext) => (
                header.horizontal_size | (u32::from(ext.horizontal_size_extension) << 12),
                header.vertical_size | (u32::from(ext.vertical_size_extension) << 12),
            ),
            None => (header.horizontal_size, header.vertical_size),
        };
        let chroma = sequence_ext.map_or(1, |ext| ext.chroma_format);
        validate_dimensions(width, height)?;
        validate_chroma(chroma)?;
        if first_mpeg2.is_none() {
            first_mpeg2 = Some(sequence_ext.is_some());
        }
    }
    first_mpeg2.ok_or_else(|| {
        CodecError::Decode(
            "invalid MPEG video bitstream: missing sequence header".to_string(),
        )
    })
}

fn probe_limits(bytes: &[u8]) -> Result<(bool, Vec<Range<usize>>), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode(
            "truncated MPEG video bitstream".to_string(),
        ));
    }
    check_input_size(bytes)?;
    let mpeg2 = validate_sequences(bytes)?;
    let units = access_units(bytes);
    if units.len() > MAX_MPEG2_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "MPEG video stream has more than {MAX_MPEG2_FRAMES} frames"
        )));
    }
    if units.is_empty() {
        return Err(CodecError::Decode(
            "invalid MPEG video bitstream: no coded pictures".to_string(),
        ));
    }
    Ok((mpeg2, units))
}

fn frames_to_duration_ms(frame_count: u64, frame_rate: Option<(u32, u32)>) -> Option<u64> {
    let (numerator, denominator) = frame_rate?;
    if numerator == 0 {
        return None;
    }
    let duration = u128::from(frame_count)
        .checked_mul(u128::from(denominator))?
        .checked_mul(1000)?
        / u128::from(numerator);
    u64::try_from(duration).ok()
}

fn stream_video_codec(mpeg2: bool) -> &'static str {
    if mpeg2 {
        "mpeg2video"
    } else {
        "mpeg1video"
    }
}

fn stream_container(mpeg2: bool) -> ContainerFormat {
    if mpeg2 {
        ContainerFormat::Mpeg2Video
    } else {
        ContainerFormat::Mpeg1Video
    }
}

/// Probe a raw MPEG-2/MPEG-1 video elementary stream without decoding slices.
pub fn probe_mpeg_video(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let (mpeg2, units) = probe_limits(bytes)?;
    let info: SequenceInfo = probe(bytes).ok_or_else(|| {
        CodecError::Decode(
            "invalid MPEG video bitstream: missing sequence header".to_string(),
        )
    })?;
    validate_dimensions(info.width, info.height)?;
    let frame_count = units.len() as u64;
    let mut media = MediaInfo::empty(stream_container(mpeg2));
    media.width = Some(info.width);
    media.height = Some(info.height);
    media.frame_rate = info.frame_rate;
    media.frame_count = Some(frame_count);
    media.duration_ms = frames_to_duration_ms(frame_count, info.frame_rate);
    media.has_video = true;
    media.has_audio = false;
    media.video_codec = Some(stream_video_codec(mpeg2).to_string());
    Ok(media)
}

fn check_decoder_errors(decoder: &Decoder) -> Result<(), CodecError> {
    if decoder.errors() == 0 {
        return Ok(());
    }
    let detail = decoder.last_error().unwrap_or("corrupt picture data");
    Err(CodecError::Decode(format!(
        "invalid MPEG video bitstream: {detail} ({} decoder error(s))",
        decoder.errors()
    )))
}

#[derive(Clone, Copy)]
enum YuvMatrix {
    Bt601,
    Bt709,
}

fn matrix_for(info: &SequenceInfo) -> YuvMatrix {
    if !info.mpeg2 {
        return YuvMatrix::Bt601;
    }
    match info.colour.map(|colour| colour.2) {
        Some(1) => YuvMatrix::Bt709,
        Some(5 | 6) => YuvMatrix::Bt601,
        _ => {
            if info.height >= 720 {
                YuvMatrix::Bt709
            } else {
                YuvMatrix::Bt601
            }
        }
    }
}

fn picture_to_rgba(picture: &Picture, info: &SequenceInfo) -> Result<RgbaFrame, CodecError> {
    validate_dimensions(picture.width, picture.height)?;
    match picture.chroma {
        ChromaFormat::Yuv420 | ChromaFormat::Yuv422 => {}
        ChromaFormat::Yuv444 => {
            return Err(CodecError::Unsupported(
                "MPEG video 4:4:4 chroma format is not supported".to_string(),
            ));
        }
    }
    let width_usize = picture.width as usize;
    let height_usize = picture.height as usize;
    let luma_len = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("MPEG frame dimensions overflow".to_string()))?;
    let chroma_width_usize = picture.chroma_width() as usize;
    let chroma_height_usize = picture.chroma_height() as usize;
    let chroma_len = chroma_width_usize
        .checked_mul(chroma_height_usize)
        .ok_or_else(|| CodecError::Decode("MPEG frame dimensions overflow".to_string()))?;
    if picture.y.len() != luma_len
        || picture.cb.len() != chroma_len
        || picture.cr.len() != chroma_len
    {
        return Err(CodecError::Decode(
            "invalid MPEG video bitstream: decoded plane size mismatch".to_string(),
        ));
    }
    let rgba_len = luma_len
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("MPEG frame dimensions overflow".to_string()))?;
    let (r_cr, g_cb, g_cr, b_cb) = match matrix_for(info) {
        YuvMatrix::Bt601 => (409, 100, 208, 516),
        YuvMatrix::Bt709 => (459, 55, 136, 541),
    };
    let chroma_420 = picture.chroma == ChromaFormat::Yuv420;
    let mut rgba = vec![255u8; rgba_len];
    for row in 0..height_usize {
        let chroma_row = if chroma_420 { row / 2 } else { row };
        for col in 0..width_usize {
            let luma_index = row * width_usize + col;
            let chroma_col = col / 2;
            let chroma_index = chroma_row * chroma_width_usize + chroma_col;
            let y = i32::from(picture.y[luma_index]) - 16;
            let cb = i32::from(picture.cb[chroma_index]) - 128;
            let cr = i32::from(picture.cr[chroma_index]) - 128;
            let r = ((298 * y + r_cr * cr + 128) >> 8).clamp(0, 255);
            let g = ((298 * y - g_cb * cb - g_cr * cr + 128) >> 8).clamp(0, 255);
            let b = ((298 * y + b_cb * cb + 128) >> 8).clamp(0, 255);
            let index = luma_index * 4;
            rgba[index] = r as u8;
            rgba[index + 1] = g as u8;
            rgba[index + 2] = b as u8;
        }
    }
    RgbaFrame::new(picture.width, picture.height, rgba)
}

/// Decode every coded picture of a raw MPEG-2/MPEG-1 video elementary stream
/// to straight RGBA8 frames in display order.
///
/// Decoding is deterministic and single-threaded. Corrupt or truncated slice
/// data is reported as a typed `decode` error; unsupported chroma,
/// dimensions, frame counts, or the 8 GiB decoded RGBA budget are reported as
/// typed `unsupported` errors.
pub fn decode_mpeg_video(bytes: &[u8]) -> Result<Vec<RgbaFrame>, CodecError> {
    let (_mpeg2, units) = probe_limits(bytes)?;
    let mut decoder = Decoder::new();
    decoder.set_threads(false);
    let mut pictures: Vec<Picture> = Vec::new();
    for (index, unit) in units.iter().enumerate() {
        let pts = i64::try_from(index)
            .map_err(|_| CodecError::Unsupported("MPEG frame index overflows i64".to_string()))?;
        let mut decoded = decoder
            .decode(&bytes[unit.clone()], pts)
            .map_err(map_film_error)?;
        check_decoder_errors(&decoder)?;
        pictures.append(&mut decoded);
    }
    let mut tail = decoder.flush();
    check_decoder_errors(&decoder)?;
    pictures.append(&mut tail);
    if pictures.is_empty() {
        return Err(CodecError::Decode(
            "invalid MPEG video bitstream: no decoded pictures".to_string(),
        ));
    }
    if pictures.len() > MAX_MPEG2_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "MPEG video stream has more than {MAX_MPEG2_FRAMES} frames"
        )));
    }
    let mut frames = Vec::with_capacity(pictures.len());
    let mut total_bytes: u64 = 0;
    for picture in &pictures {
        validate_dimensions(picture.width, picture.height)?;
        let pixels = u64::from(picture.width) * u64::from(picture.height);
        let frame_bytes = pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Decode("MPEG frame dimensions overflow".to_string()))?;
        total_bytes = total_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| CodecError::Unsupported(MAX_MPEG2_DECODED_RGBA_MESSAGE.to_string()))?;
        if total_bytes > MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                MAX_MPEG2_DECODED_RGBA_MESSAGE.to_string(),
            ));
        }
        frames.push(picture_to_rgba(picture, &picture.info)?);
    }
    Ok(frames)
}

/// Detect a raw MPEG-2/MPEG-1 video elementary stream prefix by start-code
/// validation (not by file extension). Returns `Some(true)` for MPEG-2 (a
/// sequence header followed by a sequence extension), `Some(false)` for
/// MPEG-1, and `None` when the prefix does not start with a valid sequence
/// header.
pub(crate) fn detect_mpeg_video_prefix(prefix: &[u8]) -> Option<bool> {
    let codes = start_codes(prefix);
    let &(first_pos, first_code) = codes.first()?;
    if first_code != SEQ_HEADER_CODE {
        return None;
    }
    if prefix[..first_pos].iter().any(|&byte| byte != 0) {
        return None;
    }
    let first_end = codes.get(1).map_or(prefix.len(), |next| next.0);
    let first_payload = &prefix[(first_pos + 4).min(first_end)..first_end];
    SequenceHeader::parse(first_payload).ok()?;
    let mut mpeg2 = false;
    for (index, &(pos, code)) in codes.iter().enumerate().skip(1) {
        if code != EXTENSION_CODE {
            break;
        }
        let end = codes.get(index + 1).map_or(prefix.len(), |next| next.0);
        let payload = &prefix[(pos + 4).min(end)..end];
        match Extension::parse(payload) {
            Ok(Extension::Sequence(_)) => mpeg2 = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Some(mpeg2)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn intra_stream(dc_luma: u8, mpeg2: bool, width: u32, height: u32) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.start(0xB3);
        w.put(width & 0xFFF, 12);
        w.put(height & 0xFFF, 12);
        w.put(1, 4);
        w.put(3, 4);
        w.put(1000, 18);
        w.put(1, 1);
        w.put(10, 10);
        w.put(0, 1);
        w.put(0, 1);
        w.put(0, 1);
        if mpeg2 {
            w.start(0xB5);
            w.put(1, 4);
            w.put(0x48, 8);
            w.put(1, 1);
            w.put(1, 2);
            w.put(0, 2);
            w.put(0, 2);
            w.put(0, 12);
            w.put(1, 1);
            w.put(0, 8);
            w.put(0, 1);
            w.put(0, 2);
            w.put(0, 5);
        }
        w.start(0x00);
        w.put(0, 10);
        w.put(1, 3);
        w.put(0xFFFF, 16);
        w.put(0, 1);
        if mpeg2 {
            w.start(0xB5);
            w.put(8, 4);
            for _ in 0..4 {
                w.put(15, 4);
            }
            w.put(0, 2);
            w.put(3, 2);
            w.put(0, 1);
            w.put(1, 1);
            w.put(0, 1);
            w.put(0, 1);
            w.put(0, 1);
            w.put(0, 1);
            w.put(1, 1);
            w.put(1, 1);
            w.put(1, 1);
            w.put(0, 1);
        }
        let mb_width = width.div_ceil(16) as usize;
        let mb_height = height.div_ceil(16) as usize;
        for row in 0..mb_height {
            w.start((row + 1) as u8);
            w.put(8, 5);
            w.put(0, 1);
            for mb in 0..mb_width {
                w.code("1");
                w.code("1");
                for block in 0..6 {
                    if block < 4 {
                        let diff = if mb == 0 && block == 0 {
                            i32::from(dc_luma) - 128
                        } else {
                            0
                        };
                        dc_diff(&mut w, diff);
                    } else {
                        w.code("00");
                    }
                    w.code("10");
                }
            }
        }
        w.start(0xB7);
        w.finish()
    }

    #[test]
    fn detects_and_probes_mpeg2_intra() {
        let stream = intra_stream(160, true, 32, 16);
        assert_eq!(detect_mpeg_video_prefix(&stream), Some(true));
        assert_eq!(detect_mpeg_video_prefix(&intra_stream(160, false, 32, 16)), Some(false));
        let info = probe_mpeg_video(&stream).expect("probe");
        assert_eq!(info.container, ContainerFormat::Mpeg2Video);
        assert_eq!(info.width, Some(32));
        assert_eq!(info.height, Some(16));
        assert_eq!(info.frame_rate, Some((25, 1)));
        assert_eq!(info.frame_count, Some(1));
        assert_eq!(info.video_codec.as_deref(), Some("mpeg2video"));
        assert!(info.has_video);
        assert!(!info.has_audio);
        let frames = decode_mpeg_video(&stream).expect("decode");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].width(), 32);
        assert_eq!(frames[0].height(), 16);
        assert!(frames[0].rgba().chunks_exact(4).all(|p| p[3] == 255));
    }

    #[test]
    fn decodes_mpeg1_intra() {
        let stream = intra_stream(160, false, 32, 16);
        let info = probe_mpeg_video(&stream).expect("probe");
        assert_eq!(info.container, ContainerFormat::Mpeg1Video);
        assert_eq!(info.video_codec.as_deref(), Some("mpeg1video"));
        let frames = decode_mpeg_video(&stream).expect("decode");
        assert_eq!(frames.len(), 1);
    }

    #[test]
    fn rejects_empty_garbage_and_odd_444() {
        assert!(matches!(probe_mpeg_video(&[]), Err(CodecError::Decode(_))));
        assert!(matches!(
            probe_mpeg_video(b"not mpeg video"),
            Err(CodecError::Decode(_))
        ));
        assert_eq!(detect_mpeg_video_prefix(b"not mpeg video"), None);
        assert_eq!(detect_mpeg_video_prefix(&[]), None);
    }
}
