use jpeg_encoder::{ColorType, Encoder};

use crate::{CodecError, Frame};

/// Encode RGBA frames as a motion-JPEG AVI.
///
/// The frame rate is rational (for example 30000/1001). Frames are JPEG
/// encoded, and a minimal RIFF/AVI container with one video stream and an index
/// is written. Audio is not included in this native path.
pub fn encode_mjpeg_avi(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an AVI needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "AVI frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "JPEG quality must be between 1 and 100".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("AVI width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("AVI height exceeds 65535".to_string()))?;
    let mut encoded = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "AVI frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
        let mut jpeg = Vec::new();
        Encoder::new(&mut jpeg, quality)
            .encode(frame.rgba(), width_u16, height_u16, ColorType::Rgba)
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        encoded.push(jpeg);
    }
    let max_frame = encoded.iter().map(Vec::len).max().unwrap_or(0);
    let microsec = 1_000_000u64
        .checked_mul(u64::from(fps_denominator))
        .and_then(|value| value.checked_div(u64::from(fps_numerator)))
        .ok_or_else(|| CodecError::Encode("frame duration overflows".to_string()))?;

    let mut avih = Vec::with_capacity(56);
    put_u32(&mut avih, u32::try_from(microsec).unwrap_or(0));
    put_u32(&mut avih, u32::try_from(max_frame).unwrap_or(0));
    put_u32(&mut avih, 0);
    put_u32(&mut avih, 0x10);
    put_u32(&mut avih, u32::try_from(frames.len()).unwrap_or(u32::MAX));
    put_u32(&mut avih, 0);
    put_u32(&mut avih, 1);
    put_u32(&mut avih, u32::try_from(max_frame).unwrap_or(0));
    put_u32(&mut avih, width);
    put_u32(&mut avih, height);
    for _ in 0..4 {
        put_u32(&mut avih, 0);
    }

    let mut strh = Vec::with_capacity(56);
    strh.extend_from_slice(b"vids");
    strh.extend_from_slice(b"MJPG");
    put_u32(&mut strh, 0);
    put_u16(&mut strh, 0);
    put_u16(&mut strh, 0);
    put_u32(&mut strh, 0);
    put_u32(&mut strh, fps_denominator);
    put_u32(&mut strh, fps_numerator);
    put_u32(&mut strh, 0);
    put_u32(&mut strh, u32::try_from(frames.len()).unwrap_or(u32::MAX));
    put_u32(&mut strh, u32::try_from(max_frame).unwrap_or(0));
    put_u32(&mut strh, u32::MAX);
    put_u32(&mut strh, 0);
    put_i16(&mut strh, 0);
    put_i16(&mut strh, 0);
    put_i16(&mut strh, i16::try_from(width).unwrap_or(i16::MAX));
    put_i16(&mut strh, i16::try_from(height).unwrap_or(i16::MAX));

    let mut strf = Vec::with_capacity(40);
    put_u32(&mut strf, 40);
    put_i32(&mut strf, i32::try_from(width).unwrap_or(i32::MAX));
    put_i32(&mut strf, i32::try_from(height).unwrap_or(i32::MAX));
    put_u16(&mut strf, 1);
    put_u16(&mut strf, 24);
    strf.extend_from_slice(b"MJPG");
    put_u32(&mut strf, u32::try_from(max_frame).unwrap_or(0));
    put_i32(&mut strf, 0);
    put_i32(&mut strf, 0);
    put_u32(&mut strf, 0);
    put_u32(&mut strf, 0);

    let mut strl_payload = Vec::new();
    strl_payload.extend_from_slice(b"strl");
    chunk(&mut strl_payload, b"strh", &strh);
    chunk(&mut strl_payload, b"strf", &strf);
    let mut hdrl_payload = Vec::new();
    hdrl_payload.extend_from_slice(b"hdrl");
    chunk(&mut hdrl_payload, b"avih", &avih);
    list_chunk(&mut hdrl_payload, b"strl", &strl_payload[4..]);

    let mut movi = Vec::new();
    movi.extend_from_slice(b"movi");
    let mut index = Vec::new();
    for frame in &encoded {
        let offset = u32::try_from(movi.len()).unwrap_or(u32::MAX);
        put_u32(&mut index, u32::from_le_bytes(*b"00dc"));
        put_u32(&mut index, 0x10);
        put_u32(&mut index, offset);
        put_u32(&mut index, u32::try_from(frame.len()).unwrap_or(u32::MAX));
        chunk(&mut movi, b"00dc", frame);
    }

    let mut body = Vec::new();
    list_chunk(&mut body, b"hdrl", &hdrl_payload[4..]);
    list_chunk(&mut body, b"movi", &movi[4..]);
    chunk(&mut body, b"idx1", &index);

    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(b"RIFF");
    put_u32(&mut out, u32::try_from(body.len() + 4).unwrap_or(u32::MAX));
    out.extend_from_slice(b"AVI ");
    out.extend_from_slice(&body);
    Ok(out)
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(id);
    put_u32(out, u32::try_from(payload.len()).unwrap_or(u32::MAX));
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

fn list_chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(b"LIST");
    put_u32(out, u32::try_from(payload.len() + 4).unwrap_or(u32::MAX));
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::encode_mjpeg_avi;
    use crate::Frame;

    #[test]
    fn avi_has_riff_headers_and_one_chunk_per_frame() {
        let first = Frame::new(8, 8, vec![255; 8 * 8 * 4]).unwrap();
        let second = Frame::black(8, 8).unwrap();
        let bytes = encode_mjpeg_avi(&[first, second], 30, 1, 80).unwrap();
        assert!(bytes.starts_with(b"RIFF"));
        assert_eq!(&bytes[8..12], b"AVI ");
        assert!(bytes.windows(4).any(|window| window == b"MJPG"));
        assert!(bytes.windows(4).any(|window| window == b"idx1"));
        assert!(bytes.windows(4).any(|window| window == b"00dc"));
    }

    #[test]
    fn avi_rejects_empty_or_mismatched_frames() {
        assert!(encode_mjpeg_avi(&[], 30, 1, 80).is_err());
        let small = Frame::black(8, 8).unwrap();
        let large = Frame::black(16, 16).unwrap();
        assert!(encode_mjpeg_avi(&[small, large], 30, 1, 80).is_err());
        assert!(encode_mjpeg_avi(&[Frame::black(8, 8).unwrap()], 0, 1, 80).is_err());
        assert!(encode_mjpeg_avi(&[Frame::black(8, 8).unwrap()], 30, 1, 0).is_err());
    }
}
