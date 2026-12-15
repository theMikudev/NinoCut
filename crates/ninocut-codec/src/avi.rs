use std::io::Cursor;

use jpeg_decoder::PixelFormat;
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
    if width > i16::MAX as u32 || height > i16::MAX as u32 {
        return Err(CodecError::Unsupported(
            "AVI frame rectangles must fit in i16".to_string(),
        ));
    }
    let frame_count = u32::try_from(frames.len())
        .map_err(|_| CodecError::Unsupported("too many AVI frames".to_string()))?;
    let max_frame_u32 = u32::try_from(max_frame)
        .map_err(|_| CodecError::Unsupported("AVI frame exceeds 4 GiB".to_string()))?;
    let microsec_u32 = u32::try_from(microsec)
        .map_err(|_| CodecError::InvalidFrame("AVI frame duration exceeds 32 bits".to_string()))?;
    let width_i16 = i16::try_from(width)
        .map_err(|_| CodecError::Unsupported("AVI width exceeds i16".to_string()))?;
    let height_i16 = i16::try_from(height)
        .map_err(|_| CodecError::Unsupported("AVI height exceeds i16".to_string()))?;

    let mut avih = Vec::with_capacity(56);
    put_u32(&mut avih, microsec_u32);
    put_u32(&mut avih, max_frame_u32);
    put_u32(&mut avih, 0);
    put_u32(&mut avih, 0x10);
    put_u32(&mut avih, frame_count);
    put_u32(&mut avih, 0);
    put_u32(&mut avih, if audio.is_some() { 2 } else { 1 });
    put_u32(&mut avih, max_frame_u32);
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
    put_u32(&mut video_strh, frame_count);
    put_u32(&mut video_strh, max_frame_u32);
    put_u32(&mut video_strh, u32::MAX);
    put_u32(&mut video_strh, 0);
    put_i16(&mut video_strh, 0);
    put_i16(&mut video_strh, 0);
    put_i16(&mut video_strh, width_i16);
    put_i16(&mut video_strh, height_i16);

    let mut video_strf = Vec::with_capacity(40);
    put_u32(&mut video_strf, 40);
    put_i32(&mut video_strf, i32::try_from(width).unwrap_or(i32::MAX));
    put_i32(&mut video_strf, i32::try_from(height).unwrap_or(i32::MAX));
    put_u16(&mut video_strf, 1);
    put_u16(&mut video_strf, 24);
    video_strf.extend_from_slice(b"MJPG");
    put_u32(&mut video_strf, max_frame_u32);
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

/// Decode the first MJPEG video stream of an AVI into RGBA frames.
///
/// Audio and additional streams are ignored. Only MJPEG video and 8-bit
/// grayscale/RGB JPEG frames are supported.
pub const MAX_DECODED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_DECODED_FRAMES: usize = 100_000;

pub fn decode_mjpeg_avi(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"AVI " {
        return Err(CodecError::Decode("not a RIFF/AVI stream".to_string()));
    }
    let mut frames = Vec::new();
    let mut total_bytes = 0u64;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated AVI chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("AVI chunk size overflows".to_string()))?;
        if body_end > bytes.len() {
            return Err(CodecError::Decode("truncated AVI chunk".to_string()));
        }
        if id == b"LIST" && size >= 4 && &bytes[body_start..body_start + 4] == b"movi" {
            decode_movi(bytes, body_start + 4, body_end, &mut frames, &mut total_bytes)?;
        }
        offset = body_end + (size & 1);
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "AVI contains no MJPEG video frames".to_string(),
        ));
    }
    Ok(frames)
}

fn decode_movi(
    bytes: &[u8],
    start: usize,
    end: usize,
    frames: &mut Vec<Frame>,
    total_bytes: &mut u64,
) -> Result<(), CodecError> {
    let mut offset = start;
    while offset + 8 <= end {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated movi chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("movi chunk size overflows".to_string()))?;
        if body_end > end {
            return Err(CodecError::Decode("truncated movi chunk".to_string()));
        }
        if id == b"00dc" {
            if frames.len() >= MAX_DECODED_FRAMES {
                return Err(CodecError::Unsupported(format!(
                    "AVI has more than {MAX_DECODED_FRAMES} frames"
                )));
            }
            let frame = decode_jpeg(&bytes[body_start..body_end])?;
            *total_bytes = total_bytes.saturating_add(frame.rgba().len() as u64);
            if *total_bytes > MAX_DECODED_BYTES {
                return Err(CodecError::Unsupported(format!(
                    "decoded AVI exceeds {MAX_DECODED_BYTES} bytes"
                )));
            }
            frames.push(frame);
        }
        offset = body_end + (size & 1);
    }
    Ok(())
}

pub(crate) fn decode_jpeg(bytes: &[u8]) -> Result<Frame, CodecError> {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    decoder
        .read_info()
        .map_err(|error| CodecError::Decode(error.to_string()))?;
    let info = decoder
        .info()
        .ok_or_else(|| CodecError::Decode("JPEG has no image info".to_string()))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    let decoded_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("JPEG dimensions overflow".to_string()))?;
    if decoded_bytes > MAX_DECODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG frame exceeds {MAX_DECODED_BYTES} bytes"
        )));
    }
    let pixels = decoder
        .decode()
        .map_err(|error| CodecError::Decode(error.to_string()))?;
    let mut rgba = Vec::with_capacity(pixels.len() / 3 * 4);
    match info.pixel_format {
        PixelFormat::RGB24 => {
            for pixel in pixels.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        PixelFormat::L8 => {
            for value in pixels {
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        PixelFormat::L16 | PixelFormat::CMYK32 => {
            return Err(CodecError::Unsupported(format!(
                "JPEG pixel format {:?} is not supported",
                info.pixel_format
            )));
        }
    }
    Frame::new(width, height, rgba)
}

/// Extract the PCM16 audio stream from a MJPEG AVI. Video frames are ignored.
pub fn decode_mjpeg_avi_audio(bytes: &[u8]) -> Result<Option<AudioBuffer>, CodecError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"AVI " {
        return Err(CodecError::Decode("not a RIFF/AVI stream".to_string()));
    }
    let mut format = None;
    let mut audio_bytes = Vec::new();
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated AVI chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("AVI chunk size overflows".to_string()))?;
        if body_end > bytes.len() {
            return Err(CodecError::Decode("truncated AVI chunk".to_string()));
        }
        if id == b"LIST" && size >= 4 {
            let kind = &bytes[body_start..body_start + 4];
            if kind == b"hdrl" {
                if let Some(found) = find_audio_format(bytes, body_start + 4, body_end)? {
                    format = Some(found);
                }
            } else if kind == b"movi" {
                collect_audio_chunks(bytes, body_start + 4, body_end, &mut audio_bytes)?;
            }
        }
        offset = body_end + (size & 1);
    }
    let Some((channels, sample_rate)) = format else {
        return Ok(None);
    };
    if audio_bytes.is_empty() {
        return Ok(None);
    }
    if audio_bytes.len() % 2 != 0 {
        return Err(CodecError::Decode("odd AVI audio chunk size".to_string()));
    }
    let samples = audio_bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    AudioBuffer::new(sample_rate, channels, samples).map(Some)
}

fn find_audio_format(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Result<Option<(u16, u32)>, CodecError> {
    let mut offset = start;
    let mut audio_stream = false;
    let mut format = None;
    while offset + 8 <= end {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated strl chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("strl chunk size overflows".to_string()))?;
        if body_end > end {
            return Err(CodecError::Decode("truncated strl chunk".to_string()));
        }
        if id == b"LIST" && size >= 4 {
            let kind = &bytes[body_start..body_start + 4];
            if kind == b"strl" {
                let (found, is_audio) =
                    find_stream_format(bytes, body_start + 4, body_end)?;
                if let Some(found) = found {
                    format = Some(found);
                }
                audio_stream = is_audio;
            }
        }
        offset = body_end + (size & 1);
    }
    let _ = audio_stream;
    Ok(format)
}

fn find_stream_format(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Result<(Option<(u16, u32)>, bool), CodecError> {
    let mut offset = start;
    let mut is_audio = false;
    let mut format = None;
    while offset + 8 <= end {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated stream chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("stream chunk size overflows".to_string()))?;
        if body_end > end {
            return Err(CodecError::Decode("truncated stream chunk".to_string()));
        }
        if id == b"strh" && size >= 4 && &bytes[body_start..body_start + 4] == b"auds" {
            is_audio = true;
        }
        if id == b"strf" && is_audio && size >= 18 {
            let tag = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
            let channels =
                u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
            let sample_rate = u32::from_le_bytes(
                bytes[body_start + 4..body_start + 8]
                    .try_into()
                    .map_err(|_| CodecError::Decode("truncated audio rate".to_string()))?,
            );
            let bits = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
            if tag == 1 && bits == 16 && channels > 0 {
                format = Some((channels, sample_rate));
            }
        }
        offset = body_end + (size & 1);
    }
    Ok((format, is_audio))
}

fn collect_audio_chunks(
    bytes: &[u8],
    start: usize,
    end: usize,
    audio: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut offset = start;
    while offset + 8 <= end {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated movi chunk size".to_string()))?,
        ) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("movi chunk size overflows".to_string()))?;
        if body_end > end {
            return Err(CodecError::Decode("truncated movi chunk".to_string()));
        }
        if id == b"01wb" {
            audio.extend_from_slice(&bytes[body_start..body_end]);
        }
        offset = body_end + (size & 1);
    }
    Ok(())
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
    fn avi_video_round_trips_through_the_decoder() {
        let first = Frame::new(8, 8, vec![255; 8 * 8 * 4]).unwrap();
        let second = Frame::black(8, 8).unwrap();
        let bytes = encode_mjpeg_avi(&[first, second], 30, 1, 80).unwrap();
        let decoded = super::decode_mjpeg_avi(&bytes).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!((decoded[0].width(), decoded[0].height()), (8, 8));
        assert!(decoded[0].rgba()[0] > 200);
        assert!(decoded[1].rgba()[0] < 30);
    }

    #[test]
    fn avi_audio_round_trips() {
        let frame = Frame::black(8, 8).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes = encode_mjpeg_avi_with_audio(&[frame], 30, 1, 80, &audio).unwrap();
        let decoded = super::decode_mjpeg_avi_audio(&bytes).unwrap().unwrap();
        assert_eq!(decoded, audio);
    }

    #[test]
    fn avi_rejects_empty_or_mismatched_frames() {
        assert!(encode_mjpeg_avi(&[], 30, 1, 80).is_err());
        let small = Frame::black(8, 8).unwrap();
        let large = Frame::black(16, 16).unwrap();
        assert!(encode_mjpeg_avi(&[small, large], 30, 1, 80).is_err());
        assert!(encode_mjpeg_avi(&[Frame::black(8, 8).unwrap()], 0, 1, 80).is_err());
        assert!(encode_mjpeg_avi(&[Frame::black(8, 8).unwrap()], 30, 1, 0).is_err());
        assert!(encode_mjpeg_avi(&[Frame::black(8, 8).unwrap()], 1, 5_000_000, 80).is_err());
        let wide = Frame::new(40_000, 1, vec![0; 40_000 * 4]).unwrap();
        assert!(encode_mjpeg_avi(&[wide], 30, 1, 80).is_err());
    }
}
