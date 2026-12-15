use jpeg_encoder::{ColorType, Encoder};

use crate::{AudioBuffer, CodecError, Frame};

const MOVIE_TIMESCALE: u32 = 1000;

/// Encode RGBA frames as a Motion-JPEG MP4, optionally with PCM16 audio.
///
/// This is a NinoCut-owned ISO BMFF writer for the native codec subset. Video
/// samples use the 'mjpg' sample entry and audio uses 'sowt' (little-endian
/// PCM16). It does not encode H.264/AAC.
pub fn encode_mjpeg_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an MP4 needs at least one frame".to_string(),
        ));
    }
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "MP4 frame rate must be greater than zero".to_string(),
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
        .map_err(|_| CodecError::Unsupported("MP4 width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("MP4 height exceeds 65535".to_string()))?;
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame("MP4 frame is empty".to_string()));
    }
    if let Some(audio) = audio {
        if audio.sample_rate() > 65_535 {
            return Err(CodecError::Unsupported(
                "MP4 sowt audio sample rate must be <= 65535".to_string(),
            ));
        }
    }
    let mut jpegs = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "MP4 frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
        let mut jpeg = Vec::new();
        Encoder::new(&mut jpeg, quality)
            .encode(frame.rgba(), width_u16, height_u16, ColorType::Rgba)
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        jpegs.push(jpeg);
    }
    let audio_bytes = audio.map(|audio| {
        let mut bytes = Vec::with_capacity(audio.samples().len() * 2);
        for sample in audio.samples() {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    });

    let video_duration = u64::from(u32::try_from(frames.len()).map_err(|_| {
        CodecError::Unsupported("too many MP4 frames".to_string())
    })?)
        .checked_mul(u64::from(fps_denominator))
        .and_then(|value| value.checked_mul(u64::from(MOVIE_TIMESCALE)))
        .and_then(|value| value.checked_div(u64::from(fps_numerator)))
        .ok_or_else(|| CodecError::Encode("MP4 video duration overflows".to_string()))?;
    let audio_duration = audio.map_or(0u64, |audio| {
        let sample_frames = (audio.samples().len() / usize::from(audio.channels())) as u64;
        sample_frames
            .saturating_mul(u64::from(MOVIE_TIMESCALE))
            / u64::from(audio.sample_rate())
    });
    let movie_duration = u32::try_from(video_duration.max(audio_duration))
        .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?;

    let ftyp = mp4_box(
        b"ftyp",
        &{
            let mut payload = Vec::new();
            payload.extend_from_slice(b"isom");
            put_u32(&mut payload, 512);
            payload.extend_from_slice(b"isom");
            payload.extend_from_slice(b"mp41");
            payload
        },
    );
    let mdat_payload_len: usize = jpegs.iter().map(Vec::len).sum::<usize>()
        + audio_bytes.as_ref().map_or(0, Vec::len);
    let mdat_header = 8usize;
    let data_start = ftyp
        .len()
        .checked_add(mdat_header)
        .ok_or_else(|| CodecError::Encode("MP4 size overflows".to_string()))?;
    let data_start_u32 = u32::try_from(data_start)
        .map_err(|_| CodecError::Unsupported("MP4 mdat offset exceeds 32 bits".to_string()))?;

    let mut video_offsets = Vec::with_capacity(jpegs.len());
    let mut offset = data_start_u32;
    let mut video_sizes = Vec::with_capacity(jpegs.len());
    for jpeg in &jpegs {
        video_offsets.push(offset);
        let size = u32::try_from(jpeg.len())
            .map_err(|_| CodecError::Unsupported("MP4 sample exceeds 4 GiB".to_string()))?;
        video_sizes.push(size);
        offset = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Encode("MP4 sample offset overflows".to_string()))?;
    }
    let audio_offset = offset;
    let audio_sample_count = audio.map_or(0usize, |audio| {
        audio.samples().len() / usize::from(audio.channels())
    });
    let video_track = build_video_trak(
        frames.len(),
        fps_numerator,
        fps_denominator,
        video_duration,
        width,
        height,
        &video_sizes,
        &video_offsets,
    )?;
    let audio_track = if let (Some(audio), Some(bytes)) = (audio, audio_bytes.as_ref()) {
        Some(build_audio_trak(
            audio,
            bytes.len(),
            audio_sample_count,
            audio_offset,
            audio_duration,
        )?)
    } else {
        None
    };
    let mut mvhd_payload = Vec::new();
    put_u32(&mut mvhd_payload, 0);
    put_u32(&mut mvhd_payload, 0);
    put_u32(&mut mvhd_payload, MOVIE_TIMESCALE);
    put_u32(&mut mvhd_payload, movie_duration);
    put_u32(&mut mvhd_payload, 0x0001_0000);
    put_u16(&mut mvhd_payload, 0x0100);
    put_u16(&mut mvhd_payload, 0);
    put_u32(&mut mvhd_payload, 0);
    put_u32(&mut mvhd_payload, 0);
    put_matrix(&mut mvhd_payload);
    for _ in 0..6 {
        put_u32(&mut mvhd_payload, 0);
    }
    put_u32(&mut mvhd_payload, if audio_track.is_some() { 3 } else { 2 });
    let mvhd = full_box(b"mvhd", 0, 0, &mvhd_payload);
    let mut moov_payload = Vec::new();
    moov_payload.extend_from_slice(&mvhd);
    moov_payload.extend_from_slice(&video_track);
    if let Some(track) = &audio_track {
        moov_payload.extend_from_slice(track);
    }
    let moov = mp4_box(b"moov", &moov_payload);

    let mut out = Vec::with_capacity(ftyp.len() + mdat_header + mdat_payload_len + moov.len());
    out.extend_from_slice(&ftyp);
    put_u32(
        &mut out,
        u32::try_from(mdat_payload_len + 8)
            .map_err(|_| CodecError::Unsupported("MP4 mdat exceeds 4 GiB".to_string()))?,
    );
    out.extend_from_slice(b"mdat");
    for jpeg in &jpegs {
        out.extend_from_slice(jpeg);
    }
    if let Some(bytes) = &audio_bytes {
        out.extend_from_slice(bytes);
    }
    out.extend_from_slice(&moov);
    Ok(out)
}

fn build_video_trak(
    frame_count: usize,
    fps_numerator: u32,
    fps_denominator: u32,
    duration: u64,
    width: u32,
    height: u32,
    sizes: &[u32],
    offsets: &[u32],
) -> Result<Vec<u8>, CodecError> {
    let duration = u32::try_from(duration).unwrap_or(u32::MAX);
    let track = build_trak(
        1,
        3,
        duration,
        0,
        width,
        height,
        b"vide",
        b"VideoHandler",
        &vmhd(),
        &video_stsd(width_u16(width)?, height_u16(height)?),
        fps_numerator,
        u32::try_from(
            (frame_count as u64).saturating_mul(u64::from(fps_denominator)),
        )
        .unwrap_or(u32::MAX),
        frame_count as u32,
        fps_denominator,
        sizes,
        offsets,
        Some(frame_count),
    )?;
    Ok(track)
}

fn build_audio_trak(
    audio: &AudioBuffer,
    byte_len: usize,
    sample_frames: usize,
    offset: u32,
    duration_ms: u64,
) -> Result<Vec<u8>, CodecError> {
    let sizes = [u32::try_from(byte_len)
        .map_err(|_| CodecError::Unsupported("MP4 audio sample exceeds 4 GiB".to_string()))?];
    let offsets = [offset];
    let sample_count = u32::try_from(sample_frames)
        .map_err(|_| CodecError::Unsupported("too many MP4 audio samples".to_string()))?;
    let stsd = audio_stsd(audio);
    let mut stts_payload = Vec::new();
    put_u32(&mut stts_payload, 1);
    put_u32(&mut stts_payload, 1);
    put_u32(&mut stts_payload, sample_count);
    let stts = full_box(b"stts", 0, 0, &stts_payload);
    let stbl = build_stbl(&stsd, &stts, &sizes, &offsets, None)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd());
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let mdia = build_mdia(
        audio.sample_rate(),
        u32::try_from(sample_frames).unwrap_or(u32::MAX),
        0x55C4,
        b"soun",
        b"SoundHandler",
        &minf,
    );
    let tkhd = build_tkhd(2, 3, u32::try_from(duration_ms).unwrap_or(u32::MAX), 0x0100, 0, 0);
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    payload.extend_from_slice(&mdia);
    Ok(mp4_box(b"trak", &payload))
}

fn width_u16(value: u32) -> Result<u16, CodecError> {
    u16::try_from(value).map_err(|_| CodecError::Unsupported("width exceeds u16".to_string()))
}

fn height_u16(value: u32) -> Result<u16, CodecError> {
    u16::try_from(value).map_err(|_| CodecError::Unsupported("height exceeds u16".to_string()))
}

#[allow(clippy::too_many_arguments)]
fn build_trak(
    track_id: u32,
    flags: u32,
    duration: u32,
    volume: u16,
    width: u32,
    height: u32,
    handler: &[u8; 4],
    name: &[u8],
    media_header: &[u8],
    stsd: &[u8],
    media_timescale: u32,
    media_duration: u32,
    sample_count: u32,
    sample_delta: u32,
    sizes: &[u32],
    offsets: &[u32],
    sync_samples: Option<usize>,
) -> Result<Vec<u8>, CodecError> {
    let stts = {
        let mut payload = Vec::new();
        put_u32(&mut payload, 1);
        put_u32(&mut payload, sample_count);
        put_u32(&mut payload, sample_delta);
        full_box(b"stts", 0, 0, &payload)
    };
    let stbl = build_stbl(stsd, &stts, sizes, offsets, sync_samples)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(media_header);
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let mdia = build_mdia(media_timescale, media_duration, 0x55C4, handler, name, &minf);
    let tkhd = build_tkhd(track_id, flags, duration, volume, width, height);
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    payload.extend_from_slice(&mdia);
    Ok(mp4_box(b"trak", &payload))
}

fn build_mdia(
    timescale: u32,
    duration: u32,
    language: u16,
    handler: &[u8; 4],
    name: &[u8],
    minf: &[u8],
) -> Vec<u8> {
    let mdhd = {
        let mut payload = Vec::new();
        put_u32(&mut payload, 0);
        put_u32(&mut payload, 0);
        put_u32(&mut payload, timescale);
        put_u32(&mut payload, duration);
        put_u16(&mut payload, language);
        put_u16(&mut payload, 0);
        full_box(b"mdhd", 0, 0, &payload)
    };
    let hdlr = {
        let mut payload = Vec::new();
        put_u32(&mut payload, 0);
        payload.extend_from_slice(handler);
        for _ in 0..3 {
            put_u32(&mut payload, 0);
        }
        payload.extend_from_slice(name);
        payload.push(0);
        full_box(b"hdlr", 0, 0, &payload)
    };
    let mut payload = Vec::new();
    payload.extend_from_slice(&mdhd);
    payload.extend_from_slice(&hdlr);
    payload.extend_from_slice(minf);
    mp4_box(b"mdia", &payload)
}

fn build_tkhd(
    track_id: u32,
    flags: u32,
    duration: u32,
    volume: u16,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let mut payload = Vec::new();
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, track_id);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, duration);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 0);
    put_u16(&mut payload, volume);
    put_u16(&mut payload, 0);
    put_matrix(&mut payload);
    put_u32(&mut payload, width << 16);
    put_u32(&mut payload, height << 16);
    full_box(b"tkhd", 0, flags, &payload)
}

fn put_matrix(out: &mut Vec<u8>) {
    for value in [
        0x0001_0000u32,
        0,
        0,
        0,
        0x0001_0000,
        0,
        0,
        0,
        0x4000_0000,
    ] {
        put_u32(out, value);
    }
}

fn vmhd() -> Vec<u8> {
    let mut payload = Vec::new();
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    put_u32(&mut payload, 0);
    full_box(b"vmhd", 0, 1, &payload)
}

fn smhd() -> Vec<u8> {
    let mut payload = Vec::new();
    put_u16(&mut payload, 0);
    put_u16(&mut payload, 0);
    full_box(b"smhd", 0, 0, &payload)
}

fn dinf() -> Vec<u8> {
    let mut url_payload = Vec::new();
    let url = full_box(b"url ", 0, 1, &url_payload);
    url_payload.clear();
    let mut dref_payload = Vec::new();
    put_u32(&mut dref_payload, 1);
    dref_payload.extend_from_slice(&url);
    let dref = full_box(b"dref", 0, 0, &dref_payload);
    mp4_box(b"dinf", &dref)
}

fn video_stsd(width: u16, height: u16) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    for _ in 0..3 {
        put_u32(&mut entry, 0);
    }
    put_u16(&mut entry, width);
    put_u16(&mut entry, height);
    put_u32(&mut entry, 0x0048_0000);
    put_u32(&mut entry, 0x0048_0000);
    put_u32(&mut entry, 0);
    put_u16(&mut entry, 1);
    let mut compressor = [0u8; 32];
    compressor[0] = 4;
    compressor[1..5].copy_from_slice(b"MJPG");
    entry.extend_from_slice(&compressor);
    put_u16(&mut entry, 0x0018);
    put_u16(&mut entry, 0xFFFF);
    let entry = mp4_box(b"mjpg", &entry);
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(&entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn audio_stsd(audio: &AudioBuffer) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, 0);
    put_u16(&mut entry, audio.channels());
    put_u16(&mut entry, 16);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, audio.sample_rate() << 16);
    let entry = mp4_box(b"sowt", &entry);
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(&entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn build_stbl(
    stsd: &[u8],
    stts: &[u8],
    sizes: &[u32],
    offsets: &[u32],
    sync_samples: Option<usize>,
) -> Result<Vec<u8>, CodecError> {
    let stsc = {
        let mut payload = Vec::new();
        put_u32(&mut payload, 1);
        put_u32(&mut payload, 1);
        put_u32(&mut payload, 1);
        put_u32(&mut payload, 1);
        full_box(b"stsc", 0, 0, &payload)
    };
    let stsz = {
        let mut payload = Vec::new();
        put_u32(&mut payload, 0);
        put_u32(
            &mut payload,
            u32::try_from(sizes.len())
                .map_err(|_| CodecError::Unsupported("too many MP4 samples".to_string()))?,
        );
        for size in sizes {
            put_u32(&mut payload, *size);
        }
        full_box(b"stsz", 0, 0, &payload)
    };
    let stco = {
        let mut payload = Vec::new();
        put_u32(
            &mut payload,
            u32::try_from(offsets.len())
                .map_err(|_| CodecError::Unsupported("too many MP4 chunks".to_string()))?,
        );
        for offset in offsets {
            put_u32(&mut payload, *offset);
        }
        full_box(b"stco", 0, 0, &payload)
    };
    let mut payload = Vec::new();
    payload.extend_from_slice(stsd);
    payload.extend_from_slice(stts);
    if let Some(count) = sync_samples {
        let mut sync = Vec::new();
        put_u32(
            &mut sync,
            u32::try_from(count)
                .map_err(|_| CodecError::Unsupported("too many sync samples".to_string()))?,
        );
        for index in 1..=count {
            put_u32(
                &mut sync,
                u32::try_from(index)
                    .map_err(|_| CodecError::Unsupported("sync index overflows".to_string()))?,
            );
        }
        payload.extend_from_slice(&full_box(b"stss", 0, 0, &sync));
    }
    payload.extend_from_slice(&stsc);
    payload.extend_from_slice(&stsz);
    payload.extend_from_slice(&stco);
    Ok(mp4_box(b"stbl", &payload))
}

fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    put_u32(&mut out, u32::try_from(payload.len() + 8).unwrap_or(u32::MAX));
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn full_box(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.push(((flags >> 16) & 0xFF) as u8);
    body.push(((flags >> 8) & 0xFF) as u8);
    body.push((flags & 0xFF) as u8);
    body.extend_from_slice(payload);
    mp4_box(kind, &body)
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::encode_mjpeg_mp4;
    use crate::{AudioBuffer, Frame};

    #[test]
    fn mp4_has_ftyp_moov_mdat_and_mjpg() {
        let first = Frame::new(16, 16, vec![255; 16 * 16 * 4]).unwrap();
        let second = Frame::black(16, 16).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes = encode_mjpeg_mp4(&[first, second], 30, 1, 80, Some(&audio)).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"moov"));
        assert!(bytes.windows(4).any(|window| window == b"mdat"));
        assert!(bytes.windows(4).any(|window| window == b"mjpg"));
        assert!(bytes.windows(4).any(|window| window == b"sowt"));
    }

    #[test]
    fn mp4_rejects_empty_frames() {
        assert!(encode_mjpeg_mp4(&[], 30, 1, 80, None).is_err());
    }
}
