use jpeg_encoder::{ColorType, Encoder};

use crate::{AudioBuffer, CodecError, Frame};

/// Encode RGBA frames as a motion-JPEG AVI without audio.
pub fn encode_mjpeg_avi(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    encode_avi(frames, fps_numerator, fps_denominator, quality, None)
}

/// Encode RGBA frames and one PCM16 audio stream as a motion-JPEG AVI.
pub fn encode_mjpeg_avi_with_audio(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
) -> Result<Vec<u8>, CodecError> {
    encode_avi(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        Some(audio),
    )
}

fn encode_avi(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<&AudioBuffer>,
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
    let audio_bytes = audio.map(|audio| {
        let mut bytes = Vec::with_capacity(audio.samples().len() * 2);
        for sample in audio.samples() {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    });
    let max_frame = encoded
        .iter()
        .map(Vec::len)
        .chain(audio_bytes.iter().map(Vec::len))
        .max()
        .unwrap_or(0);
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
    put_u32(&mut avih, if audio.is_some() { 2 } else { 1 });
    put_u32(&mut avih, u32::try_from(max_frame).unwrap_or(0));
    put_u32(&mut avih, width);
    put_u32(&mut avih, height);
    for _ in 0..4 {
        put_u32(&mut avih, 0);
    }

    let mut video_strh = Vec::with_capacity(56);
    video_strh.extend_from_slice(b"vids");
    video_strh.extend_from_slice(b"MJPG");
    put_u32(&mut video_strh, 0);
    put_u16(&mut video_strh, 0);
    put_u16(&mut video_strh, 0);
    put_u32(&mut video_strh, 0);
    put_u32(&mut video_strh, fps_denominator);
    put_u32(&mut video_strh, fps_numerator);
    put_u32(&mut video_strh, 0);
    put_u32(&mut video_strh, u32::try_from(frames.len()).unwrap_or(u32::MAX));
    put_u32(&mut video_strh, u32::try_from(max_frame).unwrap_or(0));
    put_u32(&mut video_strh, u32::MAX);
    put_u32(&mut video_strh, 0);
    put_i16(&mut video_strh, 0);
    put_i16(&mut video_strh, 0);
    put_i16(&mut video_strh, i16::try_from(width).unwrap_or(i16::MAX));
    put_i16(&mut video_strh, i16::try_from(height).unwrap_or(i16::MAX));

    let mut video_strf = Vec::with_capacity(40);
    put_u32(&mut video_strf, 40);
    put_i32(&mut video_strf, i32::try_from(width).unwrap_or(i32::MAX));
    put_i32(&mut video_strf, i32::try_from(height).unwrap_or(i32::MAX));
    put_u16(&mut video_strf, 1);
    put_u16(&mut video_strf, 24);
    video_strf.extend_from_slice(b"MJPG");
    put_u32(&mut video_strf, u32::try_from(max_frame).unwrap_or(0));
    put_i32(&mut video_strf, 0);
    put_i32(&mut video_strf, 0);
    put_u32(&mut video_strf, 0);
    put_u32(&mut video_strf, 0);

    let mut video_strl = Vec::new();
    video_strl.extend_from_slice(b"strl");
    chunk(&mut video_strl, b"strh", &video_strh);
    chunk(&mut video_strl, b"strf", &video_strf);

    let mut hdrl_payload = Vec::new();
    hdrl_payload.extend_from_slice(b"hdrl");
    chunk(&mut hdrl_payload, b"avih", &avih);
    list_chunk(&mut hdrl_payload, b"strl", &video_strl[4..]);

    if let Some(audio) = audio {
        let block_align = audio.channels().saturating_mul(2);
        let byte_rate = audio
            .sample_rate()
            .saturating_mul(u32::from(block_align));
        let mut audio_strh = Vec::with_capacity(56);
        audio_strh.extend_from_slice(b"auds");
        put_u32(&mut audio_strh, 0);
        put_u32(&mut audio_strh, 0);
        put_u16(&mut audio_strh, 0);
        put_u16(&mut audio_strh, 0);
        put_u32(&mut audio_strh, 0);
        put_u32(&mut audio_strh, 1);
        put_u32(&mut audio_strh, audio.sample_rate());
        put_u32(&mut audio_strh, 0);
        put_u32(
            &mut audio_strh,
            u32::try_from(audio.samples().len() / usize::from(audio.channels())).unwrap_or(u32::MAX),
        );
        put_u32(
            &mut audio_strh,
            u32::try_from(audio_bytes.as_ref().map_or(0, Vec::len)).unwrap_or(0),
        );
        put_u32(&mut audio_strh, u32::MAX);
        put_u32(&mut audio_strh, u32::from(block_align));
        put_i16(&mut audio_strh, 0);
        put_i16(&mut audio_strh, 0);
        put_i16(&mut audio_strh, 0);
        put_i16(&mut audio_strh, 0);

        let mut audio_strf = Vec::with_capacity(18);
        put_u16(&mut audio_strf, 1);
        put_u16(&mut audio_strf, audio.channels());
        put_u32(&mut audio_strf, audio.sample_rate());
        put_u32(&mut audio_strf, byte_rate);
        put_u16(&mut audio_strf, block_align);
        put_u16(&mut audio_strf, 16);
        put_u16(&mut audio_strf, 0);

        let mut audio_strl = Vec::new();
        audio_strl.extend_from_slice(b"strl");
        chunk(&mut audio_strl, b"strh", &audio_strh);
        chunk(&mut audio_strl, b"strf", &audio_strf);
        list_chunk(&mut hdrl_payload, b"strl", &audio_strl[4..]);
    }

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
    if let Some(bytes) = &audio_bytes {
        let offset = u32::try_from(movi.len()).unwrap_or(u32::MAX);
        put_u32(&mut index, u32::from_le_bytes(*b"01wb"));
        put_u32(&mut index, 0);
        put_u32(&mut index, offset);
        put_u32(&mut index, u32::try_from(bytes.len()).unwrap_or(u32::MAX));
        chunk(&mut movi, b"01wb", bytes);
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
    use super::{encode_mjpeg_avi, encode_mjpeg_avi_with_audio};
    use crate::{AudioBuffer, Frame};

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
    fn avi_can_include_pcm_audio() {
        let frame = Frame::black(8, 8).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes = encode_mjpeg_avi_with_audio(&[frame], 30, 1, 80, &audio).unwrap();
        assert!(bytes.windows(4).any(|window| window == b"auds"));
        assert!(bytes.windows(4).any(|window| window == b"01wb"));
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
