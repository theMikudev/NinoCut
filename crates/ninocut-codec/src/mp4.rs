use jpeg_encoder::{ColorType, Encoder};

use crate::flac::MAX_FLAC_CODED_BYTES;
use crate::ogg_flac::{
    FrameSequenceState, OggFlacStreamInfo, parse_flac_frame, parse_native_flac_metadata,
    parse_streaminfo_payload, read_u24_be,
};
use crate::alac::{AlacAudio, AlacConfig, MAX_ALAC_CODED_BYTES};
use crate::{AudioBuffer, CodecError, FlacAudio, Frame, MAX_NATIVE_DECODED_BYTES};

const MOVIE_TIMESCALE: u32 = 1000;
const MAX_MP4_SAMPLES: usize = 1_000_000;
const MAX_FLAC_MP4_METADATA_BLOCKS: usize = 4096;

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
    validate_mp4_audio_rate(audio)?;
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
    let all_sync: Vec<u32> = (1..=u32::try_from(frames.len())
        .map_err(|_| CodecError::Unsupported("too many MP4 frames".to_string()))?)
        .collect();
    let stsd = video_stsd(width_u16, height_u16);
    let (audio_samples, audio_duration) = pcm_audio_payload(audio);
    let audio_sample_count = audio.map_or(0usize, |audio| {
        audio.samples().len() / usize::from(audio.channels())
    });
    assemble_mp4(
        &jpegs,
        fps_numerator,
        fps_denominator,
        &audio_samples,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &stsd,
                sizes,
                offsets,
                Some(&all_sync),
            )
        },
        |sizes, offsets, duration| {
            let audio = audio.ok_or_else(|| {
                CodecError::Encode("missing PCM audio for MP4 muxing".to_string())
            })?;
            let size = *sizes.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio sample for MP4 muxing".to_string())
            })?;
            let offset = *offsets.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio offset for MP4 muxing".to_string())
            })?;
            build_audio_trak(
                audio,
                size as usize,
                audio_sample_count,
                offset,
                duration,
            )
        },
    )
}

/// Encode RGBA frames as an H.264/PCM16 MP4 using the native pure-Rust H.264 encoder.
///
/// Video is encoded with Constrained Baseline (no B-frames) into an 'avc1'
/// sample entry with out-of-band 'avcC' SPS/PPS; optional audio uses 'sowt'.
pub fn encode_h264_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an H.264 MP4 needs at least one frame".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("MP4 width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("MP4 height exceeds 65535".to_string()))?;
    validate_mp4_audio_rate(audio)?;
    let encoded = crate::h264::encode_h264(frames, fps_numerator, fps_denominator, quality)?;
    let avcc = mp4_box(b"avcC", &crate::h264::build_avcc(&encoded)?);
    let stsd = h264_stsd(width_u16, height_u16, &avcc);
    let (audio_samples, audio_duration) = pcm_audio_payload(audio);
    let audio_sample_count = audio.map_or(0usize, |audio| {
        audio.samples().len() / usize::from(audio.channels())
    });
    assemble_mp4(
        &encoded.samples,
        fps_numerator,
        fps_denominator,
        &audio_samples,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &stsd,
                sizes,
                offsets,
                Some(&encoded.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            let audio = audio.ok_or_else(|| {
                CodecError::Encode("missing PCM audio for MP4 muxing".to_string())
            })?;
            let size = *sizes.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio sample for MP4 muxing".to_string())
            })?;
            let offset = *offsets.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio offset for MP4 muxing".to_string())
            })?;
            build_audio_trak(
                audio,
                size as usize,
                audio_sample_count,
                offset,
                duration,
            )
        },
    )
}

/// Encode PCM16 mono/stereo audio (8000..=96000 Hz) as a deterministic
/// ALAC-in-M4A ISO BMFF file.
///
/// The file uses the `M4A `/`isom`/`mp42` `ftyp` compatible brands, a single
/// audio track (`soun`/`SoundHandler`), and an `alac` sample entry with
/// `channelcount`, `samplesize`, 16.16 `samplerate`, and exactly one version-0
/// `alac` FullBox carrying the 24-byte `ALACSpecificConfig` magic cookie. Each
/// ALAC frame is one MP4 sample in `mdat` (one sample per chunk via
/// `stsc`/`stco`, per-frame `stts` durations equal to the frame sample count,
/// no `stss`). Output is deterministic, lossless, and bounded by the existing
/// MP4 sample (1,000,000) and ALAC coded-byte/PCM-sample limits. No video
/// track is written; empty input returns `InvalidFrame` and unsupported
/// formats/limits return `Unsupported`.
pub fn encode_alac_m4a(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    encode_alac_wrapper_mp4(audio, Mp4AudioBrand::M4a)
}

/// Encode PCM16 mono/stereo audio (8000..=96000 Hz) as a deterministic
/// ALAC-in-MP4 ISO BMFF file.
///
/// Uses the same single audio track, `alac` sample entry, magic cookie, and
/// one-ALAC-frame-per-sample layout as [`encode_alac_m4a`], with
/// `isom`/`isom`/`mp41` `ftyp` brands. No video track is written.
pub fn encode_alac_mp4(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    encode_alac_wrapper_mp4(audio, Mp4AudioBrand::Iso)
}

/// Encode extended 16/24-bit, 1-2 channel, 8000..=192000 Hz ALAC audio as a
/// deterministic ALAC-in-M4A ISO BMFF file.
///
/// Same `alac` sample entry/magic-cookie layout and limits as
/// [`encode_alac_m4a`]. The magic cookie always carries the native sample
/// rate; for rates above 65535 Hz the 16.16 sample-entry rate field is zero
/// and the cookie is authoritative.
pub fn encode_alac_m4a_extended(audio: &AlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_alac_extended_mp4(audio, Mp4AudioBrand::M4a)
}

/// Encode extended 16/24-bit, 1-2 channel, 8000..=192000 Hz ALAC audio as a
/// deterministic ALAC-in-MP4 ISO BMFF file (`isom` `ftyp` brands).
pub fn encode_alac_mp4_extended(audio: &AlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_alac_extended_mp4(audio, Mp4AudioBrand::Iso)
}

fn encode_alac_wrapper_mp4(
    audio: &AudioBuffer,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    if audio.samples().is_empty() {
        return Err(CodecError::InvalidFrame(
            "ALAC encoding requires at least one sample".to_string(),
        ));
    }
    crate::alac::validate_wrapper_format(audio.sample_rate(), audio.channels())?;
    let samples: Vec<i32> = audio.samples().iter().map(|&sample| i32::from(sample)).collect();
    encode_alac_extended_mp4(
        &AlacAudio {
            sample_rate: audio.sample_rate(),
            channels: audio.channels(),
            bits_per_sample: 16,
            samples_interleaved_i32: samples,
        },
        brand,
    )
}

fn encode_alac_extended_mp4(
    audio: &AlacAudio,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    let (config, frames) = crate::alac::encode_alac_frames(audio)?;
    let channels_usize = usize::from(audio.channels).max(1);
    let total_frames = audio.samples_interleaved_i32.len() / channels_usize;
    let frame_length = config.frame_length as usize;
    if frame_length == 0 {
        return Err(CodecError::Encode(
            "ALAC encoder produced a zero frame length".to_string(),
        ));
    }
    let expected_frame_count = total_frames.div_ceil(frame_length);
    if frames.len() != expected_frame_count {
        return Err(CodecError::Encode(format!(
            "ALAC encoder wrote {} frame(s), expected {expected_frame_count}",
            frames.len()
        )));
    }
    if frames.len() > MAX_MP4_SAMPLES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let mut block_sizes: Vec<u32> = Vec::with_capacity(frames.len());
    let mut remaining = total_frames;
    for _ in 0..frames.len() {
        let block_size = remaining.min(frame_length);
        block_sizes.push(u32::try_from(block_size).map_err(|_| {
            CodecError::Unsupported("ALAC frame sample count exceeds 32 bits".to_string())
        })?);
        remaining -= block_size;
    }
    if remaining != 0 {
        return Err(CodecError::Encode(
            "ALAC encoder frame counts do not cover every sample".to_string(),
        ));
    }
    let expected_frames = total_frames as u64;
    let duration_ms = expected_frames
        .checked_mul(u64::from(MOVIE_TIMESCALE))
        .ok_or_else(|| CodecError::Encode("MP4 duration overflows".to_string()))?
        / u64::from(audio.sample_rate);
    let mut total_coded = 0usize;
    let mut frame_refs: Vec<&[u8]> = Vec::with_capacity(frames.len());
    for frame in &frames {
        if frame.is_empty() {
            return Err(CodecError::Encode(
                "ALAC encoder produced an empty frame".to_string(),
            ));
        }
        if config.max_frame_bytes != 0 && frame.len() > config.max_frame_bytes as usize {
            return Err(CodecError::Encode(format!(
                "ALAC frame {} byte(s) exceeds maxFrameBytes {}",
                frame.len(),
                config.max_frame_bytes
            )));
        }
        total_coded = total_coded
            .checked_add(frame.len())
            .ok_or_else(|| CodecError::Unsupported("ALAC stream size overflows".to_string()))?;
        if total_coded > MAX_ALAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "ALAC stream exceeds the {MAX_ALAC_CODED_BYTES}-byte limit"
            )));
        }
        frame_refs.push(frame.as_slice());
    }
    let sample_entry = alac_sample_entry(&config)?;
    let stsd = alac_stsd(&sample_entry);
    assemble_m4a(&frame_refs, duration_ms, brand, |sizes, offsets, duration| {
        build_alac_audio_trak(&config, &block_sizes, &stsd, sizes, offsets, duration)
    })
}

fn alac_sample_entry(config: &AlacConfig) -> Result<Vec<u8>, CodecError> {
    let cookie = config.to_atom()?;
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    entry.extend_from_slice(&[0u8; 8]);
    put_u16(&mut entry, u16::from(config.channels));
    put_u16(&mut entry, u16::from(config.bit_depth));
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    let entry_rate = if config.sample_rate <= 65_535 {
        config.sample_rate as u16
    } else {
        0
    };
    put_u32(&mut entry, u32::from(entry_rate) << 16);
    entry.extend_from_slice(&cookie);
    Ok(mp4_box(b"alac", &entry))
}

fn alac_stsd(entry: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn build_alac_audio_trak(
    config: &AlacConfig,
    block_sizes: &[u32],
    stsd: &[u8],
    sizes: &[u32],
    offsets: &[u32],
    duration_ms: u64,
) -> Result<Vec<u8>, CodecError> {
    if block_sizes.is_empty() || block_sizes.len() != sizes.len() || sizes.len() != offsets.len() {
        return Err(CodecError::Encode(
            "ALAC-in-MP4 track has inconsistent sample tables".to_string(),
        ));
    }
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &block_size in block_sizes {
        if block_size == 0 {
            return Err(CodecError::Encode(
                "ALAC frame has zero sample count".to_string(),
            ));
        }
        if let Some(last) = runs.last_mut() {
            if last.1 == block_size {
                last.0 = last.0.checked_add(1).ok_or_else(|| {
                    CodecError::Encode("ALAC sample timing count overflows".to_string())
                })?;
                continue;
            }
        }
        runs.push((1, block_size));
    }
    let mut stts_payload = Vec::with_capacity(4 + runs.len() * 8);
    put_u32(
        &mut stts_payload,
        u32::try_from(runs.len()).map_err(|_| {
            CodecError::Unsupported("too many MP4 sample timing entries".to_string())
        })?,
    );
    for (count, delta) in runs {
        put_u32(&mut stts_payload, count);
        put_u32(&mut stts_payload, delta);
    }
    let stts = full_box(b"stts", 0, 0, &stts_payload);
    let stbl = build_stbl(stsd, &stts, sizes, offsets, None)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd());
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let media_duration = block_sizes
        .iter()
        .try_fold(0u32, |total, &block_size| total.checked_add(block_size))
        .ok_or_else(|| {
            CodecError::Unsupported("MP4 ALAC media duration exceeds 32 bits".to_string())
        })?;
    let mdia = build_mdia(
        config.sample_rate,
        media_duration,
        0x55C4,
        b"soun",
        b"SoundHandler",
        &minf,
    );
    let tkhd = build_tkhd(
        1,
        3,
        u32::try_from(duration_ms)
            .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?,
        0x0100,
        0,
        0,
    );
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    payload.extend_from_slice(&mdia);
    Ok(mp4_box(b"trak", &payload))
}

/// Encode RGBA frames as H.264 video with AAC-LC audio in a native MP4.
pub fn encode_h264_aac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
) -> Result<Vec<u8>, CodecError> {
    encode_h264_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        None,
    )
}

/// Encode RGBA frames as H.264 video with AAC-LC audio at an explicit bitrate
/// in bits per second (16..=192 kbps). Video quality uses the same 1..=100
/// mapping as [`encode_h264_aac_mp4`].
pub fn encode_h264_aac_mp4_with_bitrate(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: u32,
) -> Result<Vec<u8>, CodecError> {
    encode_h264_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        Some(bitrate_bps),
    )
}

fn encode_h264_aac_mp4_inner(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: Option<u32>,
) -> Result<Vec<u8>, CodecError> {
    if let Some(bitrate_bps) = bitrate_bps {
        if !(16_000..=192_000).contains(&bitrate_bps) {
            return Err(CodecError::Encode(
                "AAC bitrate must be between 16 and 192 kbps".to_string(),
            ));
        }
    }
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an H.264 MP4 needs at least one frame".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("MP4 width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("MP4 height exceeds 65535".to_string()))?;
    if audio.sample_rate() > 65_535 {
        return Err(CodecError::Unsupported(
            "MP4 AAC sample rate must be <= 65535".to_string(),
        ));
    }
    let encoded_video = crate::h264::encode_h264(frames, fps_numerator, fps_denominator, quality)?;
    let encoded_audio = match bitrate_bps {
        Some(bitrate_bps) => crate::aac::encode_aac_with_bitrate(audio, bitrate_bps)?,
        None => crate::aac::encode_aac(audio, quality)?,
    };
    let avcc = mp4_box(b"avcC", &crate::h264::build_avcc(&encoded_video)?);
    let video_stsd = h264_stsd(width_u16, height_u16, &avcc);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(
            &encoded_audio.audio_specific_config,
            encoded_audio.bitrate,
        ),
    );
    let audio_stsd = audio_stsd_aac(
        encoded_audio.sample_rate,
        encoded_audio.channels,
        &esds,
    );
    let input_frames = audio.samples().len() / usize::from(audio.channels());
    let audio_duration = (input_frames as u64)
        .saturating_mul(u64::from(MOVIE_TIMESCALE))
        / u64::from(audio.sample_rate());
    assemble_mp4(
        &encoded_video.samples,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&encoded_video.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Encode PCM16 audio as an audio-only HE-AAC v1 M4A (ISO BMFF).
///
/// Audio is encoded as HE-AAC v1 (AAC-LC core + SBR) at `bitrate_kbps`
/// (8..=192 kbps) for mono or stereo and muxed into an 'mp4a' sample entry
/// whose 'esds' AudioSpecificConfig explicitly signals SBR in the hierarchical
/// audioObjectType 5 form (core sample rate + extension sample rate). The
/// media timescale is the SBR output sample rate with 2048 output samples per
/// access unit and no edit list (no gapless trim). Output is deterministic.
pub fn encode_heaac_m4a(audio: &AudioBuffer, bitrate_kbps: u32) -> Result<Vec<u8>, CodecError> {
    let encoded = crate::aac::encode_heaac_packets(audio, bitrate_kbps)?;
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(&encoded.audio_specific_config, encoded.bitrate),
    );
    let stsd_rate = if encoded.sample_rate <= 65_535 {
        encoded.sample_rate
    } else {
        encoded.core_sample_rate
    };
    let audio_stsd = audio_stsd_aac(stsd_rate, encoded.channels, &esds);
    let audio_duration = heaac_audio_duration_ms(
        encoded.packets.len(),
        encoded.samples_per_packet,
        encoded.sample_rate,
    )?;
    assemble_m4a(
        &encoded.packets,
        audio_duration,
        Mp4AudioBrand::M4a,
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded, sizes, offsets, duration, &audio_stsd, 1)
        },
    )
}

/// Encode PCM16 mono/stereo audio (8000..=96000 Hz) as a deterministic
/// FLAC-in-M4A ISO BMFF file.
///
/// The file uses the `M4A `/`isom`/`mp42` `ftyp` compatible brands, a single
/// audio track (`soun`/`SoundHandler`), and an `fLaC` sample entry with
/// `channelcount`, `samplesize`, 16.16 `samplerate`, and exactly one version-0
/// `dfLa` FullBox carrying a last-flagged STREAMINFO metadata block. Each FLAC
/// frame is one MP4 sample in `mdat` (one sample per chunk via
/// `stsc`/`stco`, per-frame `stts` durations equal to the frame block size,
/// no `stss`). Output is deterministic, lossless, and bounded by the existing
/// MP4 sample (1,000,000) and FLAC coded-byte/PCM-sample limits. No video
/// track is written; empty input returns `InvalidFrame` and unsupported
/// formats/limits return `Unsupported`.
pub fn encode_flac_m4a(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    encode_flac_wrapper_mp4(audio, Mp4AudioBrand::M4a)
}

/// Encode PCM16 mono/stereo audio (8000..=96000 Hz) as a deterministic
/// FLAC-in-MP4 ISO BMFF file.
///
/// Uses the same single audio track, `fLaC` sample entry, `dfLa` STREAMINFO
/// metadata, and one-FLAC-frame-per-sample layout as [`encode_flac_m4a`], with
/// `isom`/`isom`/`mp41` `ftyp` brands. No video track is written.
pub fn encode_flac_mp4(audio: &AudioBuffer) -> Result<Vec<u8>, CodecError> {
    encode_flac_wrapper_mp4(audio, Mp4AudioBrand::Iso)
}

/// Encode extended 8/16/24/32-bit, 1-8 channel, 8000..=192000 Hz FLAC audio
/// as a deterministic FLAC-in-M4A ISO BMFF file.
///
/// Same `fLaC`/`dfLa` layout and limits as [`encode_flac_m4a`]. Sample rates
/// above 65535 Hz use the FLAC-in-ISO-BMFF normalized 16.16 sample-entry rate
/// (repeated halving to <=65535 Hz, with a 65535 Hz fallback for unusual odd
/// rates); STREAMINFO always carries the native rate.
pub fn encode_flac_m4a_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_flac_extended_mp4(audio, Mp4AudioBrand::M4a)
}

/// Encode extended 8/16/24/32-bit, 1-8 channel, 8000..=192000 Hz FLAC audio
/// as a deterministic FLAC-in-MP4 ISO BMFF file (`isom` ftyp brands).
pub fn encode_flac_mp4_extended(audio: &FlacAudio) -> Result<Vec<u8>, CodecError> {
    encode_flac_extended_mp4(audio, Mp4AudioBrand::Iso)
}

#[derive(Clone, Copy)]
enum Mp4AudioBrand {
    M4a,
    Iso,
}

fn encode_flac_wrapper_mp4(
    audio: &AudioBuffer,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    let native = crate::flac::encode_flac(audio)?;
    let channels_usize = usize::from(audio.channels()).max(1);
    let frames = (audio.samples().len() / channels_usize) as u64;
    mux_flac_mp4(
        &native,
        audio.sample_rate(),
        audio.channels(),
        16,
        frames,
        brand,
    )
}

fn encode_flac_extended_mp4(
    audio: &FlacAudio,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    let native = crate::flac::encode_flac_extended(audio)?;
    let channels_usize = usize::from(audio.channels).max(1);
    let frames = (audio.samples_interleaved_i32.len() / channels_usize) as u64;
    mux_flac_mp4(
        &native,
        audio.sample_rate,
        audio.channels,
        audio.bits_per_sample,
        frames,
        brand,
    )
}

fn mux_flac_mp4(
    native: &[u8],
    expected_sample_rate: u32,
    expected_channels: u16,
    expected_bits_per_sample: u8,
    expected_frames: u64,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    if expected_channels == 0 || expected_frames == 0 {
        return Err(CodecError::Encode(
            "FLAC-in-MP4 encoding requires audio samples".to_string(),
        ));
    }
    if expected_frames > 0x0000_000f_ffff_ffff {
        return Err(CodecError::Unsupported(
            "FLAC-in-MP4 input exceeds the 36-bit FLAC sample-count field".to_string(),
        ));
    }
    let parts = parse_native_flac_metadata(native)
        .map_err(|message| CodecError::Encode(format!("FLAC encoder output is invalid: {message}")))?;
    let mut streaminfo = parse_streaminfo_payload(&parts.streaminfo_payload)
        .map_err(|error| CodecError::Encode(format!("FLAC encoder STREAMINFO is invalid: {error}")))?;
    if streaminfo.sample_rate != expected_sample_rate
        || streaminfo.channels != expected_channels
        || streaminfo.bits_per_sample != expected_bits_per_sample
    {
        return Err(CodecError::Encode(format!(
            "FLAC encoder output format {} Hz/{} ch/{}-bit disagrees with input {} Hz/{} ch/{}-bit",
            streaminfo.sample_rate,
            streaminfo.channels,
            streaminfo.bits_per_sample,
            expected_sample_rate,
            expected_channels,
            expected_bits_per_sample
        )));
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != expected_frames {
        return Err(CodecError::Encode(format!(
            "FLAC encoder STREAMINFO total samples {} disagrees with input frame count {expected_frames}",
            streaminfo.total_samples
        )));
    }
    let mut streaminfo_payload = parts.streaminfo_payload;
    let packed = u64::from_be_bytes([
        streaminfo_payload[10],
        streaminfo_payload[11],
        streaminfo_payload[12],
        streaminfo_payload[13],
        streaminfo_payload[14],
        streaminfo_payload[15],
        streaminfo_payload[16],
        streaminfo_payload[17],
    ]);
    let packed = (packed & !0x0000_000f_ffff_ffff) | expected_frames;
    streaminfo_payload[10..18].copy_from_slice(&packed.to_be_bytes());
    streaminfo.total_samples = expected_frames;
    let audio = native
        .get(parts.audio_start..)
        .ok_or_else(|| CodecError::Encode("FLAC encoder output has no audio frames".to_string()))?;
    let (frames, total_frames) = split_flac_frames_mp4(audio, &streaminfo)?;
    if total_frames != expected_frames {
        return Err(CodecError::Encode(format!(
            "FLAC encoder wrote {total_frames} samples, expected {expected_frames}"
        )));
    }
    let duration_ms = expected_frames
        .checked_mul(u64::from(MOVIE_TIMESCALE))
        .ok_or_else(|| CodecError::Encode("MP4 duration overflows".to_string()))?
        / u64::from(expected_sample_rate);
    let sample_entry = flac_sample_entry(&streaminfo, &streaminfo_payload);
    let stsd = flac_stsd(&sample_entry);
    let block_sizes: Vec<u32> = frames.iter().map(|(_, block)| *block).collect();
    let frame_bytes: Vec<&[u8]> = frames.iter().map(|(frame, _)| *frame).collect();
    assemble_m4a(&frame_bytes, duration_ms, brand, |sizes, offsets, duration| {
        build_flac_audio_trak(&streaminfo, &block_sizes, &stsd, sizes, offsets, duration)
    })
}

fn split_flac_frames_mp4<'a>(
    audio: &'a [u8],
    streaminfo: &OggFlacStreamInfo,
) -> Result<(Vec<(&'a [u8], u32)>, u64), CodecError> {
    let mut state = FrameSequenceState::default();
    let mut frames: Vec<(&'a [u8], u32)> = Vec::new();
    let mut offset = 0usize;
    while offset < audio.len() {
        if frames.len() >= MAX_MP4_SAMPLES {
            return Err(CodecError::Unsupported(
                "MP4 has more than 1000000 samples".to_string(),
            ));
        }
        let parsed = parse_flac_frame(audio, offset, streaminfo, &mut state)
            .map_err(|message| CodecError::Encode(format!("FLAC encoder output is invalid: {message}")))?;
        if parsed.frame_len == 0 {
            return Err(CodecError::Encode("FLAC frame has zero length".to_string()));
        }
        let end = offset
            .checked_add(parsed.frame_len)
            .ok_or_else(|| CodecError::Encode("FLAC frame offset overflows".to_string()))?;
        let frame = audio
            .get(offset..end)
            .ok_or_else(|| CodecError::Encode("FLAC frame extends past the end of the stream".to_string()))?;
        frames.push((frame, parsed.block_size));
        offset = end;
    }
    if frames.is_empty() {
        return Err(CodecError::Encode("FLAC stream contains no audio frames".to_string()));
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != state.samples_encoded {
        return Err(CodecError::Encode(format!(
            "FLAC STREAMINFO total samples {} disagrees with FLAC frame total {}",
            streaminfo.total_samples, state.samples_encoded
        )));
    }
    Ok((frames, state.samples_encoded))
}

fn normalize_flac_sample_entry_rate(sample_rate: u32) -> u16 {
    if sample_rate <= 65_535 {
        return sample_rate as u16;
    }
    let mut rate = sample_rate;
    while rate > 65_535 && rate % 2 == 0 {
        rate /= 2;
    }
    if rate <= 65_535 {
        rate as u16
    } else {
        65_535
    }
}

fn flac_sample_entry(streaminfo: &OggFlacStreamInfo, streaminfo_payload: &[u8; 34]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, 0);
    put_u16(&mut entry, streaminfo.channels);
    put_u16(&mut entry, u16::from(streaminfo.bits_per_sample));
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(
        &mut entry,
        u32::from(normalize_flac_sample_entry_rate(streaminfo.sample_rate)) << 16,
    );
    let mut metadata = Vec::with_capacity(38);
    metadata.push(0x80);
    metadata.extend_from_slice(&[0x00, 0x00, 0x22]);
    metadata.extend_from_slice(streaminfo_payload);
    let dfla = full_box(b"dfLa", 0, 0, &metadata);
    entry.extend_from_slice(&dfla);
    mp4_box(b"fLaC", &entry)
}

fn flac_stsd(entry: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn build_flac_audio_trak(
    streaminfo: &OggFlacStreamInfo,
    block_sizes: &[u32],
    stsd: &[u8],
    sizes: &[u32],
    offsets: &[u32],
    duration_ms: u64,
) -> Result<Vec<u8>, CodecError> {
    if block_sizes.is_empty() || block_sizes.len() != sizes.len() || sizes.len() != offsets.len() {
        return Err(CodecError::Encode(
            "FLAC-in-MP4 track has inconsistent sample tables".to_string(),
        ));
    }
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &block_size in block_sizes {
        if block_size == 0 {
            return Err(CodecError::Encode("FLAC frame has zero block size".to_string()));
        }
        if let Some(last) = runs.last_mut() {
            if last.1 == block_size {
                last.0 = last
                    .0
                    .checked_add(1)
                    .ok_or_else(|| CodecError::Encode("FLAC sample timing count overflows".to_string()))?;
                continue;
            }
        }
        runs.push((1, block_size));
    }
    let mut stts_payload = Vec::with_capacity(4 + runs.len() * 8);
    put_u32(
        &mut stts_payload,
        u32::try_from(runs.len())
            .map_err(|_| CodecError::Unsupported("too many MP4 sample timing entries".to_string()))?,
    );
    for (count, delta) in runs {
        put_u32(&mut stts_payload, count);
        put_u32(&mut stts_payload, delta);
    }
    let stts = full_box(b"stts", 0, 0, &stts_payload);
    let stbl = build_stbl(stsd, &stts, sizes, offsets, None)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd());
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let media_duration = block_sizes
        .iter()
        .try_fold(0u32, |total, &block_size| total.checked_add(block_size))
        .ok_or_else(|| CodecError::Unsupported("MP4 FLAC media duration exceeds 32 bits".to_string()))?;
    let mdia = build_mdia(
        streaminfo.sample_rate,
        media_duration,
        0x55C4,
        b"soun",
        b"SoundHandler",
        &minf,
    );
    let tkhd = build_tkhd(
        1,
        3,
        u32::try_from(duration_ms)
            .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?,
        0x0100,
        0,
        0,
    );
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    payload.extend_from_slice(&mdia);
    Ok(mp4_box(b"trak", &payload))
}

const MAX_OPUS_MP4_PCM_SAMPLES: u64 = 64_000_000;
const OPUS_MP4_SAMPLE_RATE: u32 = 48_000;

/// Encode PCM16 48 kHz Opus audio (1-8 channels, quality 0..=100) as a
/// deterministic Opus-in-M4A ISO BMFF file.
///
/// The file uses the `M4A `/`isom`/`mp42` `ftyp` compatible brands, a
/// single audio track (`soun`/`SoundHandler`), and an `Opus` sample entry
/// carrying a version-0 `dOps` OpusSpecificBox. Mono/stereo use mapping
/// family 0; 3-8 channels use mapping family 1 with the stream layout produced
/// by the native Opus encoder. One Opus packet is one MP4 sample in `mdat`
/// (one sample per chunk via `stsc`/`stco`); `stts` uses a 48000 Hz media
/// timescale with 960-sample packet durations and a trimmed final sample so
/// the total sample duration equals pre-skip plus the exact input frame count.
pub fn encode_opus_m4a(audio: &AudioBuffer, quality: u8) -> Result<Vec<u8>, CodecError> {
    encode_opus_wrapper_mp4(audio, quality, Mp4AudioBrand::M4a)
}

/// Encode PCM16 48 kHz Opus audio (1-8 channels, quality 0..=100) as a
/// deterministic Opus-in-MP4 ISO BMFF file (`isom`/`isom`/`mp41` `ftyp`).
///
/// Uses the same audio-only single-track `Opus`/`dOps` layout, pre-skip and
/// sample-duration trimming as [`encode_opus_m4a`]. No video track is written.
pub fn encode_opus_mp4(audio: &AudioBuffer, quality: u8) -> Result<Vec<u8>, CodecError> {
    encode_opus_wrapper_mp4(audio, quality, Mp4AudioBrand::Iso)
}

fn encode_opus_wrapper_mp4(
    audio: &AudioBuffer,
    quality: u8,
    brand: Mp4AudioBrand,
) -> Result<Vec<u8>, CodecError> {
    let encoded = crate::opus::encode_opus_ogg(audio, quality)?;
    let packet_count = encoded.packets.len();
    if packet_count == 0 || encoded.input_samples == 0 || encoded.channels == 0 {
        return Err(CodecError::Encode(
            "Opus-in-MP4 encoding requires audio samples".to_string(),
        ));
    }
    if packet_count > MAX_MP4_SAMPLES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let head = crate::opus::parse_opus_head_ogg(&encoded.opus_head)?;
    if head.channels != encoded.channels {
        return Err(CodecError::Encode(
            "Opus encoder header channel count disagrees with input".to_string(),
        ));
    }
    let frame_samples = crate::opus::OPUS_FRAME_SAMPLES as u64;
    let packet_count_u64 = packet_count as u64;
    let decoded_samples = packet_count_u64
        .checked_mul(frame_samples)
        .ok_or_else(|| CodecError::Unsupported("Opus packet count overflows".to_string()))?;
    let total_duration = u64::from(head.pre_skip)
        .checked_add(encoded.input_samples)
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    if total_duration == 0 || total_duration > decoded_samples {
        return Err(CodecError::Encode(
            "Opus encoder produced an inconsistent packet timeline".to_string(),
        ));
    }
    let leading_duration = (packet_count_u64 - 1)
        .checked_mul(frame_samples)
        .ok_or_else(|| CodecError::Unsupported("Opus sample count overflows".to_string()))?;
    let last_duration = total_duration
        .checked_sub(leading_duration)
        .ok_or_else(|| CodecError::Encode("Opus final sample duration underflows".to_string()))?;
    if last_duration == 0 || last_duration > frame_samples {
        return Err(CodecError::Encode(
            "Opus final sample duration is out of range".to_string(),
        ));
    }
    let last_duration_u32 = u32::try_from(last_duration)
        .map_err(|_| CodecError::Unsupported("Opus sample duration overflows".to_string()))?;
    let mut durations = vec![crate::opus::OPUS_FRAME_SAMPLES as u32; packet_count];
    durations[packet_count - 1] = last_duration_u32;
    let media_duration = u32::try_from(total_duration)
        .map_err(|_| CodecError::Unsupported("MP4 Opus duration exceeds 32 bits".to_string()))?;
    let duration_ms = encoded
        .input_samples
        .checked_mul(u64::from(MOVIE_TIMESCALE))
        .ok_or_else(|| CodecError::Encode("MP4 duration overflows".to_string()))?
        / u64::from(OPUS_MP4_SAMPLE_RATE);
    let sample_entry = opus_sample_entry(&head)?;
    let stsd = opus_stsd(&sample_entry);
    let packet_refs: Vec<&[u8]> = encoded.packets.iter().map(Vec::as_slice).collect();
    assemble_m4a(&packet_refs, duration_ms, brand, |sizes, offsets, duration| {
        build_opus_audio_trak(
            &durations,
            media_duration,
            &stsd,
            sizes,
            offsets,
            duration,
        )
    })
}

fn opus_dops(head: &crate::opus::OpusHead) -> Result<Vec<u8>, CodecError> {
    let pre_skip = u16::try_from(head.pre_skip)
        .map_err(|_| CodecError::Unsupported("Opus pre-skip exceeds 16 bits".to_string()))?;
    let mut payload = Vec::with_capacity(21 + head.channel_mapping.as_ref().map_or(0, Vec::len));
    payload.push(0);
    payload.push(
        u8::try_from(head.channels)
            .map_err(|_| CodecError::Unsupported("Opus channel count exceeds 8 bits".to_string()))?,
    );
    put_u16(&mut payload, pre_skip);
    payload.extend_from_slice(&head.input_sample_rate.to_be_bytes());
    payload.extend_from_slice(&0i16.to_be_bytes());
    match &head.channel_mapping {
        None => payload.push(0),
        Some(mapping) => {
            payload.push(1);
            payload.push(head.stream_count);
            payload.push(head.coupled_count);
            payload.extend_from_slice(mapping);
        }
    }
    Ok(mp4_box(b"dOps", &payload))
}

fn opus_sample_entry(head: &crate::opus::OpusHead) -> Result<Vec<u8>, CodecError> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, 0);
    put_u16(&mut entry, head.channels);
    put_u16(&mut entry, 16);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, OPUS_MP4_SAMPLE_RATE << 16);
    entry.extend_from_slice(&opus_dops(head)?);
    Ok(mp4_box(b"Opus", &entry))
}

fn opus_stsd(entry: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn build_opus_audio_trak(
    durations: &[u32],
    media_duration: u32,
    stsd: &[u8],
    sizes: &[u32],
    offsets: &[u32],
    duration_ms: u64,
) -> Result<Vec<u8>, CodecError> {
    if durations.is_empty() || durations.len() != sizes.len() || sizes.len() != offsets.len() {
        return Err(CodecError::Encode(
            "Opus-in-MP4 track has inconsistent sample tables".to_string(),
        ));
    }
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &duration in durations {
        if duration == 0 {
            return Err(CodecError::Encode(
                "Opus sample has zero duration".to_string(),
            ));
        }
        if let Some(last) = runs.last_mut() {
            if last.1 == duration {
                last.0 = last
                    .0
                    .checked_add(1)
                    .ok_or_else(|| CodecError::Encode("Opus sample timing count overflows".to_string()))?;
                continue;
            }
        }
        runs.push((1, duration));
    }
    let mut stts_payload = Vec::with_capacity(4 + runs.len() * 8);
    put_u32(
        &mut stts_payload,
        u32::try_from(runs.len())
            .map_err(|_| CodecError::Unsupported("too many MP4 sample timing entries".to_string()))?,
    );
    for (count, delta) in runs {
        put_u32(&mut stts_payload, count);
        put_u32(&mut stts_payload, delta);
    }
    let stts = full_box(b"stts", 0, 0, &stts_payload);
    let stbl = build_stbl(stsd, &stts, sizes, offsets, None)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd());
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let mdia = build_mdia(
        OPUS_MP4_SAMPLE_RATE,
        media_duration,
        0x55C4,
        b"soun",
        b"SoundHandler",
        &minf,
    );
    let tkhd = build_tkhd(
        1,
        3,
        u32::try_from(duration_ms)
            .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?,
        0x0100,
        0,
        0,
    );
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    payload.extend_from_slice(&mdia);
    Ok(mp4_box(b"trak", &payload))
}

/// Encode RGBA frames as H.264 video with HE-AAC v1 audio in a native MP4.
///
/// Video uses the same Constrained Baseline H.264 encoder as
/// [`encode_h264_aac_mp4`] (quality 1..=100). Audio is encoded as HE-AAC v1
/// (AAC-LC core + SBR) with `bitrate_kbps` in 8..=192 kbps and an explicit
/// hierarchical SBR AudioSpecificConfig in `mp4a`/`esds`; mono and stereo are
/// supported at the HE-AAC output rates (16000..=96000 Hz). The audio track
/// has no edit list, so decoded PCM includes the encoder priming/flush frames.
pub fn encode_h264_heaac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_kbps: u32,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an H.264 MP4 needs at least one frame".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("MP4 width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("MP4 height exceeds 65535".to_string()))?;
    let encoded_video = crate::h264::encode_h264(frames, fps_numerator, fps_denominator, quality)?;
    let encoded_audio = crate::aac::encode_heaac_packets(audio, bitrate_kbps)?;
    let avcc = mp4_box(b"avcC", &crate::h264::build_avcc(&encoded_video)?);
    let video_stsd = h264_stsd(width_u16, height_u16, &avcc);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(&encoded_audio.audio_specific_config, encoded_audio.bitrate),
    );
    let stsd_rate = if encoded_audio.sample_rate <= 65_535 {
        encoded_audio.sample_rate
    } else {
        encoded_audio.core_sample_rate
    };
    let audio_stsd = audio_stsd_aac(stsd_rate, encoded_audio.channels, &esds);
    let audio_duration = heaac_audio_duration_ms(
        encoded_audio.packets.len(),
        encoded_audio.samples_per_packet,
        encoded_audio.sample_rate,
    )?;
    assemble_mp4(
        &encoded_video.samples,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&encoded_video.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Encode RGBA frames as an HEVC/PCM16 MP4 using the native pure-Rust HEVC encoder.
///
/// Video is encoded as HEVC Main profile into an 'hvc1' sample entry with
/// out-of-band 'hvcC' VPS/SPS/PPS configuration; samples in 'mdat' use 4-byte
/// length-prefixed NAL units and optional audio uses 'sowt' PCM16.
pub fn encode_hevc_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an HEVC MP4 needs at least one frame".to_string(),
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
    validate_mp4_audio_rate(audio)?;
    let encoded = crate::hevc::encode_hevc_for_mp4(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    )?;
    let hvcc = mp4_box(b"hvcC", &crate::hevc::build_hvcc(&encoded)?);
    let stsd = hevc_stsd(width_u16, height_u16, &hvcc);
    let (audio_samples, audio_duration) = pcm_audio_payload(audio);
    let audio_sample_count = audio.map_or(0usize, |audio| {
        audio.samples().len() / usize::from(audio.channels())
    });
    assemble_mp4(
        &encoded.samples,
        fps_numerator,
        fps_denominator,
        &audio_samples,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &stsd,
                sizes,
                offsets,
                Some(&encoded.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            let audio = audio.ok_or_else(|| {
                CodecError::Encode("missing PCM audio for MP4 muxing".to_string())
            })?;
            let size = *sizes.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio sample for MP4 muxing".to_string())
            })?;
            let offset = *offsets.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio offset for MP4 muxing".to_string())
            })?;
            build_audio_trak(
                audio,
                size as usize,
                audio_sample_count,
                offset,
                duration,
            )
        },
    )
}

/// Encode RGBA frames as HEVC video with AAC-LC audio in a native MP4.
pub fn encode_hevc_aac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
) -> Result<Vec<u8>, CodecError> {
    encode_hevc_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        None,
    )
}

/// Encode RGBA frames as HEVC video with AAC-LC audio at an explicit bitrate
/// in bits per second (16..=192 kbps). Video quality uses the same 1..=100
/// mapping as [`encode_hevc_aac_mp4`].
pub fn encode_hevc_aac_mp4_with_bitrate(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: u32,
) -> Result<Vec<u8>, CodecError> {
    encode_hevc_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        Some(bitrate_bps),
    )
}

fn encode_hevc_aac_mp4_inner(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: Option<u32>,
) -> Result<Vec<u8>, CodecError> {
    if let Some(bitrate_bps) = bitrate_bps {
        if !(16_000..=192_000).contains(&bitrate_bps) {
            return Err(CodecError::Encode(
                "AAC bitrate must be between 16 and 192 kbps".to_string(),
            ));
        }
    }
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an HEVC MP4 needs at least one frame".to_string(),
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
    if audio.sample_rate() > 65_535 {
        return Err(CodecError::Unsupported(
            "MP4 AAC sample rate must be <= 65535".to_string(),
        ));
    }
    let encoded_video = crate::hevc::encode_hevc_for_mp4(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    )?;
    let encoded_audio = match bitrate_bps {
        Some(bitrate_bps) => crate::aac::encode_aac_with_bitrate(audio, bitrate_bps)?,
        None => crate::aac::encode_aac(audio, quality)?,
    };
    let hvcc = mp4_box(b"hvcC", &crate::hevc::build_hvcc(&encoded_video)?);
    let video_stsd = hevc_stsd(width_u16, height_u16, &hvcc);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(
            &encoded_audio.audio_specific_config,
            encoded_audio.bitrate,
        ),
    );
    let audio_stsd = audio_stsd_aac(
        encoded_audio.sample_rate,
        encoded_audio.channels,
        &esds,
    );
    let input_frames = audio.samples().len() / usize::from(audio.channels());
    let audio_duration = (input_frames as u64)
        .saturating_mul(u64::from(MOVIE_TIMESCALE))
        / u64::from(audio.sample_rate());
    assemble_mp4(
        &encoded_video.samples,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&encoded_video.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Encode RGBA frames as HEVC video with HE-AAC v1 audio in a native MP4.
///
/// Video uses the same HEVC encoder as [`encode_hevc_mp4`] (quality
/// 1..=100). Audio uses the same HE-AAC v1 path and constraints as
/// [`encode_h264_heaac_mp4`].
pub fn encode_hevc_heaac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_kbps: u32,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an HEVC MP4 needs at least one frame".to_string(),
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
    let encoded_video = crate::hevc::encode_hevc_for_mp4(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    )?;
    let encoded_audio = crate::aac::encode_heaac_packets(audio, bitrate_kbps)?;
    let hvcc = mp4_box(b"hvcC", &crate::hevc::build_hvcc(&encoded_video)?);
    let video_stsd = hevc_stsd(width_u16, height_u16, &hvcc);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(&encoded_audio.audio_specific_config, encoded_audio.bitrate),
    );
    let stsd_rate = if encoded_audio.sample_rate <= 65_535 {
        encoded_audio.sample_rate
    } else {
        encoded_audio.core_sample_rate
    };
    let audio_stsd = audio_stsd_aac(stsd_rate, encoded_audio.channels, &esds);
    let audio_duration = heaac_audio_duration_ms(
        encoded_audio.packets.len(),
        encoded_audio.samples_per_packet,
        encoded_audio.sample_rate,
    )?;
    assemble_mp4(
        &encoded_video.samples,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp41,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&encoded_video.sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Encode RGBA frames as an AV1/PCM16 MP4 using the native pure-Rust AV1
/// encoder.
///
/// Video is encoded as 8-bit 4:2:0 Main-profile AV1 into an 'av01' sample
/// entry with out-of-band 'av1C' derived from the encoded sequence header and
/// a BT.709 limited-range 'colr' (nclx) box; each sample is one raw OBU access
/// unit. Optional audio uses 'sowt' PCM16. Output is deterministic.
pub fn encode_av1_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an AV1 MP4 needs at least one frame".to_string(),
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
    validate_mp4_audio_rate(audio)?;
    let encoded = crate::av1::encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
    let av1c = av1c_box(&encoded.sequence);
    let stsd = av1_stsd(width_u16, height_u16, &av1c);
    let sync_samples = av1_sync_samples(&encoded);
    let (audio_samples, audio_duration) = pcm_audio_payload(audio);
    let audio_sample_count = audio.map_or(0usize, |audio| {
        audio.samples().len() / usize::from(audio.channels())
    });
    assemble_mp4(
        &encoded.packets,
        fps_numerator,
        fps_denominator,
        &audio_samples,
        audio_duration,
        Mp4VideoBrand::IsoMp42,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &stsd,
                sizes,
                offsets,
                Some(&sync_samples),
            )
        },
        |sizes, offsets, duration| {
            let audio = audio.ok_or_else(|| {
                CodecError::Encode("missing PCM audio for MP4 muxing".to_string())
            })?;
            let size = *sizes.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio sample for MP4 muxing".to_string())
            })?;
            let offset = *offsets.first().ok_or_else(|| {
                CodecError::Encode("missing PCM audio offset for MP4 muxing".to_string())
            })?;
            build_audio_trak(audio, size as usize, audio_sample_count, offset, duration)
        },
    )
}

/// Encode RGBA frames as AV1 video with AAC-LC audio in a native MP4.
pub fn encode_av1_aac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
) -> Result<Vec<u8>, CodecError> {
    encode_av1_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        None,
    )
}

/// Encode RGBA frames as AV1 video with AAC-LC audio at an explicit bitrate
/// in bits per second (16..=192 kbps). Video quality uses the same 1..=100
/// mapping as [`encode_av1_aac_mp4`].
pub fn encode_av1_aac_mp4_with_bitrate(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: u32,
) -> Result<Vec<u8>, CodecError> {
    encode_av1_aac_mp4_inner(
        frames,
        fps_numerator,
        fps_denominator,
        quality,
        audio,
        Some(bitrate_bps),
    )
}

fn encode_av1_aac_mp4_inner(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_bps: Option<u32>,
) -> Result<Vec<u8>, CodecError> {
    if let Some(bitrate_bps) = bitrate_bps {
        if !(16_000..=192_000).contains(&bitrate_bps) {
            return Err(CodecError::Encode(
                "AAC bitrate must be between 16 and 192 kbps".to_string(),
            ));
        }
    }
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an AV1 MP4 needs at least one frame".to_string(),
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
    if audio.sample_rate() > 65_535 {
        return Err(CodecError::Unsupported(
            "MP4 AAC sample rate must be <= 65535".to_string(),
        ));
    }
    let encoded_video =
        crate::av1::encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
    let encoded_audio = match bitrate_bps {
        Some(bitrate_bps) => crate::aac::encode_aac_with_bitrate(audio, bitrate_bps)?,
        None => crate::aac::encode_aac(audio, quality)?,
    };
    let av1c = av1c_box(&encoded_video.sequence);
    let video_stsd = av1_stsd(width_u16, height_u16, &av1c);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(
            &encoded_audio.audio_specific_config,
            encoded_audio.bitrate,
        ),
    );
    let audio_stsd = audio_stsd_aac(
        encoded_audio.sample_rate,
        encoded_audio.channels,
        &esds,
    );
    let input_frames = audio.samples().len() / usize::from(audio.channels());
    let audio_duration = (input_frames as u64)
        .saturating_mul(u64::from(MOVIE_TIMESCALE))
        / u64::from(audio.sample_rate());
    let sync_samples = av1_sync_samples(&encoded_video);
    assemble_mp4(
        &encoded_video.packets,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp42,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Encode RGBA frames as AV1 video with HE-AAC v1 audio in a native MP4.
///
/// Video uses the same AV1 encoder as [`encode_av1_mp4`] (quality 1..=100).
/// Audio uses the same HE-AAC v1 path and constraints as
/// [`encode_h264_heaac_mp4`].
pub fn encode_av1_heaac_mp4(
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
    audio: &AudioBuffer,
    bitrate_kbps: u32,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an AV1 MP4 needs at least one frame".to_string(),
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
    let encoded_video =
        crate::av1::encode_av1_video(frames, fps_numerator, fps_denominator, quality)?;
    let encoded_audio = crate::aac::encode_heaac_packets(audio, bitrate_kbps)?;
    let av1c = av1c_box(&encoded_video.sequence);
    let video_stsd = av1_stsd(width_u16, height_u16, &av1c);
    let esds = full_box(
        b"esds",
        0,
        0,
        &crate::aac::build_esds(&encoded_audio.audio_specific_config, encoded_audio.bitrate),
    );
    let stsd_rate = if encoded_audio.sample_rate <= 65_535 {
        encoded_audio.sample_rate
    } else {
        encoded_audio.core_sample_rate
    };
    let audio_stsd = audio_stsd_aac(stsd_rate, encoded_audio.channels, &esds);
    let audio_duration = heaac_audio_duration_ms(
        encoded_audio.packets.len(),
        encoded_audio.samples_per_packet,
        encoded_audio.sample_rate,
    )?;
    let sync_samples = av1_sync_samples(&encoded_video);
    assemble_mp4(
        &encoded_video.packets,
        fps_numerator,
        fps_denominator,
        &encoded_audio.packets,
        audio_duration,
        Mp4VideoBrand::IsoMp42,
        |duration, sizes, offsets| {
            build_video_trak(
                frames.len(),
                fps_numerator,
                fps_denominator,
                duration,
                width,
                height,
                &video_stsd,
                sizes,
                offsets,
                Some(&sync_samples),
            )
        },
        |sizes, offsets, duration| {
            build_aac_audio_trak(&encoded_audio, sizes, offsets, duration, &audio_stsd, 2)
        },
    )
}

/// Parsed `colr` nclx metadata from an AV1 MP4 sample entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Av1Mp4Colr {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

/// Parsed AV1 configuration extracted from an MP4 `av01` sample entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Av1Mp4Config {
    pub profile: u8,
    pub level_idx_0: u8,
    pub tier_0: u8,
    pub high_bitdepth: bool,
    pub twelve_bit: bool,
    pub monochrome: bool,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
    pub chroma_sample_position: u8,
    pub config_obus: Vec<u8>,
    pub colr: Option<Av1Mp4Colr>,
    /// Raw `av1C` box payload bytes.
    pub raw: Vec<u8>,
}

const MAX_MP4_AV1_CONFIG_BYTES: usize = 16 * 1024 * 1024;

struct ParsedAv1Config {
    config: Av1Mp4Config,
    has_sequence_header: bool,
}

fn av1_sync_samples(video: &crate::av1::Av1EncodedVideo) -> Vec<u32> {
    video
        .keyframes
        .iter()
        .enumerate()
        .filter(|(_, keyframe)| **keyframe)
        .map(|(index, _)| u32::try_from(index + 1).unwrap_or(u32::MAX))
        .collect()
}

fn av1c_box(sequence: &crate::av1::Av1SequenceInfo) -> Vec<u8> {
    mp4_box(b"av1C", &sequence.av1c_record())
}

fn av1_colr_box() -> Vec<u8> {
    let mut payload = Vec::with_capacity(11);
    payload.extend_from_slice(b"nclx");
    put_u16(&mut payload, 1);
    put_u16(&mut payload, 1);
    put_u16(&mut payload, 1);
    payload.push(0);
    mp4_box(b"colr", &payload)
}

fn av1_stsd(width: u16, height: u16, av1c: &[u8]) -> Vec<u8> {
    let mut extra = Vec::new();
    extra.extend_from_slice(av1c);
    extra.extend_from_slice(&av1_colr_box());
    let entry = video_sample_entry(width, height, b"av01", b"AV01", &extra);
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(&entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn parse_av1_colr_payload(payload: &[u8]) -> Result<Option<Av1Mp4Colr>, CodecError> {
    if payload.len() < 4 {
        return Err(CodecError::Decode("truncated MP4 colr box".to_string()));
    }
    let kind = &payload[..4];
    if kind == b"nclx" {
        if payload.len() != 11 {
            return Err(CodecError::Decode(
                "invalid MP4 colr nclx box length".to_string(),
            ));
        }
        let primaries = u16::from_be_bytes([payload[4], payload[5]]);
        let transfer = u16::from_be_bytes([payload[6], payload[7]]);
        let matrix = u16::from_be_bytes([payload[8], payload[9]]);
        if payload[10] & 0x7F != 0 {
            return Err(CodecError::Decode(
                "MP4 colr nclx reserved bits are not zero".to_string(),
            ));
        }
        let full_range = payload[10] & 0x80 != 0;
        if !matches!(primaries, 1 | 2 | 5 | 6) {
            return Err(CodecError::Unsupported(format!(
                "MP4 AV1 colour primaries {primaries} are not supported (only SDR BT.709/BT.601)"
            )));
        }
        if !matches!(transfer, 1 | 2 | 5 | 6 | 13) {
            return Err(CodecError::Unsupported(format!(
                "MP4 AV1 transfer characteristics {transfer} are not supported (only SDR BT.709/BT.601/sRGB)"
            )));
        }
        if !matches!(matrix, 1 | 2) {
            return Err(CodecError::Unsupported(format!(
                "MP4 AV1 matrix coefficients {matrix} are not supported (only BT.709)"
            )));
        }
        if full_range {
            return Err(CodecError::Unsupported(
                "full-range AV1 MP4 video is not supported (only limited range)".to_string(),
            ));
        }
        Ok(Some(Av1Mp4Colr {
            primaries,
            transfer,
            matrix,
            full_range,
        }))
    } else if kind == b"prof" || kind == b"rICC" {
        Ok(None)
    } else {
        Err(CodecError::Unsupported(format!(
            "MP4 colr colour type '{}' is not supported",
            String::from_utf8_lossy(kind)
        )))
    }
}

fn validate_av1_sequence_header(
    sequence: &crate::av1::Av1SequenceInfo,
    config: &Av1Mp4Config,
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    if sequence.profile != config.profile
        || sequence.level_idx_0 != config.level_idx_0
        || sequence.tier_0 != config.tier_0
        || sequence.high_bitdepth != config.high_bitdepth
        || sequence.twelve_bit != config.twelve_bit
        || sequence.monochrome != config.monochrome
        || sequence.subsampling_x != config.subsampling_x
        || sequence.subsampling_y != config.subsampling_y
        || sequence.chroma_sample_position != config.chroma_sample_position
    {
        return Err(CodecError::Decode(
            "MP4 av1C configOBUs sequence header disagrees with av1C fields".to_string(),
        ));
    }
    if sequence.width > crate::ivf::MAX_DIMENSION || sequence.height > crate::ivf::MAX_DIMENSION {
        return Err(CodecError::Unsupported(
            "MP4 AV1 sequence dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    let pixels = u64::from(sequence.width)
        .checked_mul(u64::from(sequence.height))
        .ok_or_else(|| CodecError::Unsupported("MP4 AV1 sequence dimensions overflow".to_string()))?;
    if pixels > crate::ivf::MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "MP4 AV1 sequence frame exceeds the {} pixel budget",
            crate::ivf::MAX_PIXELS
        )));
    }
    if sequence.width < width || sequence.height < height {
        return Err(CodecError::Decode(
            "MP4 AV1 sequence dimensions are smaller than the track dimensions".to_string(),
        ));
    }
    Ok(())
}

fn validate_av1_mp4_config(
    config: &Av1Mp4Config,
    width: u32,
    height: u32,
) -> Result<bool, CodecError> {
    if config.high_bitdepth || config.twelve_bit {
        let bit_depth = if config.twelve_bit { 12 } else { 10 };
        return Err(CodecError::Unsupported(format!(
            "MP4 AV1 {bit_depth}-bit video is not supported (only 8-bit)"
        )));
    }
    if config.profile != 0 {
        return Err(CodecError::Unsupported(format!(
            "MP4 AV1 profile {} is not supported (only Main profile 0 8-bit 4:2:0)",
            config.profile
        )));
    }
    if config.monochrome {
        return Err(CodecError::Unsupported(
            "monochrome AV1 video in MP4 is not supported".to_string(),
        ));
    }
    if !config.subsampling_x || !config.subsampling_y {
        return Err(CodecError::Unsupported(
            "MP4 AV1 chroma subsampling other than 4:2:0 is not supported".to_string(),
        ));
    }
    if config.chroma_sample_position > 2 {
        return Err(CodecError::Decode(
            "MP4 av1C chroma_sample_position is reserved".to_string(),
        ));
    }
    if (24..=30).contains(&config.level_idx_0) {
        return Err(CodecError::Decode(format!(
            "MP4 av1C seq_level_idx_0 {} is reserved",
            config.level_idx_0
        )));
    }
    if config.tier_0 != 0 && config.level_idx_0 <= 7 {
        return Err(CodecError::Decode(
            "MP4 av1C seq_tier_0 must be zero for levels below 4.0".to_string(),
        ));
    }
    let mut has_sequence_header = false;
    if !config.config_obus.is_empty() {
        if let Some(sequence_payload) = crate::av1::validate_config_obus(&config.config_obus)? {
            has_sequence_header = true;
            let sequence = crate::av1::parse_sequence_header(sequence_payload).ok_or_else(|| {
                CodecError::Decode(
                    "MP4 av1C configOBUs contain an invalid AV1 sequence header".to_string(),
                )
            })?;
            validate_av1_sequence_header(&sequence, config, width, height)?;
        }
    }
    Ok(has_sequence_header)
}

fn av1_mp4_config(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
    width: u32,
    height: u32,
) -> Result<ParsedAv1Config, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "MP4 AV1 dimensions must be positive".to_string(),
        ));
    }
    if width > crate::ivf::MAX_DIMENSION || height > crate::ivf::MAX_DIMENSION {
        return Err(CodecError::Unsupported(
            "MP4 AV1 dimensions exceed the 16384 pixel limit".to_string(),
        ));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("MP4 AV1 dimensions overflow".to_string()))?;
    if pixels > crate::ivf::MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "MP4 AV1 frame exceeds the {} pixel budget",
            crate::ivf::MAX_PIXELS
        )));
    }
    let header_end = entry_start
        .checked_add(36)
        .ok_or_else(|| CodecError::Decode("MP4 av01 sample entry overflows".to_string()))?;
    if header_end > entry_end {
        return Err(CodecError::Decode(
            "short MP4 av01 sample entry".to_string(),
        ));
    }
    let children_start = entry_start
        .checked_add(86)
        .ok_or_else(|| CodecError::Decode("MP4 av01 sample entry overflows".to_string()))?;
    if children_start > entry_end {
        return Err(CodecError::Decode(
            "short MP4 av01 sample entry".to_string(),
        ));
    }
    let mut av1c_payload: Option<&[u8]> = None;
    let mut colr: Option<Av1Mp4Colr> = None;
    let mut seen_colr = false;
    for child in child_boxes(bytes, children_start, entry_end)? {
        match &child.key {
            b"sinf" => {
                return Err(CodecError::Unsupported(
                    "encrypted MP4 AV1 video is not supported".to_string(),
                ));
            }
            b"av1C" => {
                if av1c_payload.is_some() {
                    return Err(CodecError::Decode(
                        "MP4 av01 has duplicate av1C boxes".to_string(),
                    ));
                }
                let payload = bytes
                    .get(child.body_start..child.body_end)
                    .ok_or_else(|| CodecError::Decode("truncated MP4 av1C".to_string()))?;
                if payload.len() > MAX_MP4_AV1_CONFIG_BYTES {
                    return Err(CodecError::Unsupported(
                        "MP4 av1C exceeds the native configuration budget".to_string(),
                    ));
                }
                av1c_payload = Some(payload);
            }
            b"colr" => {
                if seen_colr {
                    return Err(CodecError::Decode(
                        "MP4 av01 has duplicate colr boxes".to_string(),
                    ));
                }
                seen_colr = true;
                let payload = bytes
                    .get(child.body_start..child.body_end)
                    .ok_or_else(|| CodecError::Decode("truncated MP4 colr box".to_string()))?;
                colr = parse_av1_colr_payload(payload)?;
            }
            _ => {}
        }
    }
    let payload = av1c_payload
        .ok_or_else(|| CodecError::Decode("MP4 av01 is missing av1C".to_string()))?;
    let record = crate::avif::Av1CConfig::parse(payload)?;
    let config = Av1Mp4Config {
        profile: record.profile,
        level_idx_0: record.level_idx_0,
        tier_0: record.tier_0,
        high_bitdepth: record.high_bitdepth,
        twelve_bit: record.twelve_bit,
        monochrome: record.monochrome,
        subsampling_x: record.subsampling_x,
        subsampling_y: record.subsampling_y,
        chroma_sample_position: record.chroma_sample_position,
        config_obus: record.config_obus,
        colr,
        raw: payload.to_vec(),
    };
    let has_sequence_header = validate_av1_mp4_config(&config, width, height)?;
    Ok(ParsedAv1Config {
        config,
        has_sequence_header,
    })
}

/// Extract the AV1 `av1C` configuration from the first `av01` video track
/// in an ISO BMFF MP4.
pub fn extract_av1_mp4_config(bytes: &[u8]) -> Result<Av1Mp4Config, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"vide" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        if &entry_type != b"av01" {
            continue;
        }
        let dimensions_end = probe_offset(entry_start, 36, "video sample entry")?;
        if dimensions_end > entry_end {
            return Err(CodecError::Decode(
                "short MP4 video sample entry".to_string(),
            ));
        }
        let width = probe_be_u16(bytes, entry_start + 32)?;
        let height = probe_be_u16(bytes, entry_start + 34)?;
        let parsed = av1_mp4_config(
            bytes,
            entry_start,
            entry_end,
            u32::from(width),
            u32::from(height),
        )?;
        return Ok(parsed.config);
    }
    Err(CodecError::Decode(
        "MP4 contains no AV1 video track".to_string(),
    ))
}

/// Parsed HEVC configuration extracted from an MP4 `hvcC` box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HevcMp4Config {
    /// NAL unit length field size in bytes (1, 2, or 4).
    pub length_size: usize,
    pub vps: Vec<Vec<u8>>,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    /// Raw `hvcC` box payload bytes.
    pub raw: Vec<u8>,
}

pub(crate) struct ParsedHvcc {
    pub(crate) config: HevcMp4Config,
    /// Parameter-set NAL units in hvcC array order for Annex-B reconstruction.
    pub(crate) nals: Vec<(u8, Vec<u8>)>,
}

const MAX_MP4_HEVC_PARAMETER_SETS: usize = 4096;
const MAX_MP4_HEVC_CONFIG_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn parse_hvcc_payload(
    payload: &[u8],
    require_complete: bool,
) -> Result<ParsedHvcc, CodecError> {
    parse_hvcc_payload_labeled(payload, require_complete, "MP4")
}

pub(crate) fn parse_hvcc_payload_labeled(
    payload: &[u8],
    require_complete: bool,
    label: &str,
) -> Result<ParsedHvcc, CodecError> {
    if payload.len() < 23 {
        return Err(CodecError::Decode(format!("short {label} hvcC box")));
    }
    if payload.len() > MAX_MP4_HEVC_CONFIG_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{label} hvcC exceeds the native configuration budget"
        )));
    }
    let version = payload[0];
    if version != 1 {
        return Err(CodecError::Decode(format!(
            "unsupported HEVC hvcC configuration version {version}"
        )));
    }
    let length_size = usize::from(payload[21] & 0x03) + 1;
    if length_size == 3 {
        return Err(CodecError::Decode(format!(
            "{label} hvcC uses unsupported 3-byte NAL lengths"
        )));
    }
    let num_arrays = usize::from(payload[22]);
    let mut offset = 23usize;
    let mut config = HevcMp4Config {
        length_size,
        vps: Vec::new(),
        sps: Vec::new(),
        pps: Vec::new(),
        raw: payload.to_vec(),
    };
    let mut nals = Vec::new();
    let mut total_sets = 0usize;
    for _ in 0..num_arrays {
        let header_end = offset
            .checked_add(3)
            .ok_or_else(|| CodecError::Decode(format!("{label} hvcC offset overflows")))?;
        let header = payload
            .get(offset..header_end)
            .ok_or_else(|| CodecError::Decode(format!("truncated {label} hvcC array header")))?;
        if header[0] & 0x40 != 0 {
            return Err(CodecError::Decode(format!(
                "{label} hvcC array has reserved bits set"
            )));
        }
        let nal_type = header[0] & 0x3f;
        let count = usize::from(u16::from_be_bytes([header[1], header[2]]));
        offset = header_end;
        total_sets = total_sets
            .checked_add(count)
            .ok_or_else(|| CodecError::Decode(format!("{label} hvcC NAL count overflows")))?;
        if total_sets > MAX_MP4_HEVC_PARAMETER_SETS {
            return Err(CodecError::Unsupported(format!(
                "{label} hvcC has too many NAL units"
            )));
        }
        for _ in 0..count {
            let length_end = offset
                .checked_add(2)
                .ok_or_else(|| CodecError::Decode(format!("{label} hvcC offset overflows")))?;
            let length_bytes = payload
                .get(offset..length_end)
                .ok_or_else(|| CodecError::Decode(format!("truncated {label} hvcC NAL length")))?;
            let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
            if length == 0 {
                return Err(CodecError::Decode(format!("empty {label} hvcC NAL unit")));
            }
            let body_end = length_end
                .checked_add(length)
                .ok_or_else(|| CodecError::Decode(format!("{label} hvcC NAL overflows")))?;
            let body = payload
                .get(length_end..body_end)
                .ok_or_else(|| CodecError::Decode(format!("truncated {label} hvcC NAL unit")))?;
            if crate::hevc::nal_unit_type(body) != Some(nal_type) {
                return Err(CodecError::Decode(format!(
                    "{label} hvcC NAL unit type mismatch"
                )));
            }
            let owned = body.to_vec();
            match nal_type {
                32 => config.vps.push(owned.clone()),
                33 => config.sps.push(owned.clone()),
                34 => config.pps.push(owned.clone()),
                _ => {}
            }
            nals.push((nal_type, owned));
            offset = body_end;
        }
    }
    if offset != payload.len() {
        return Err(CodecError::Decode(format!(
            "trailing bytes in {label} hvcC"
        )));
    }
    if require_complete && (config.vps.is_empty() || config.sps.is_empty() || config.pps.is_empty())
    {
        return Err(CodecError::Decode(format!(
            "{label} hvcC is missing VPS/SPS/PPS parameter sets"
        )));
    }
    for sps in &config.sps {
        crate::hevc::validate_hevc_sps_nal(sps)?;
    }
    Ok(ParsedHvcc { config, nals })
}

fn hevc_hvcc_config(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
    entry_type: &[u8],
    width: u32,
    height: u32,
) -> Result<ParsedHvcc, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "MP4 video dimensions must be positive".to_string(),
        ));
    }
    if width > crate::hevc::MAX_HEVC_DIMENSION || height > crate::hevc::MAX_HEVC_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "HEVC dimensions exceed the {} pixel limit",
            crate::hevc::MAX_HEVC_DIMENSION
        )));
    }
    let header_end = entry_start
        .checked_add(36)
        .ok_or_else(|| CodecError::Decode("MP4 HEVC sample entry overflows".to_string()))?;
    if header_end > entry_end {
        return Err(CodecError::Decode(
            "short MP4 HEVC sample entry".to_string(),
        ));
    }
    let children_start = entry_start
        .checked_add(86)
        .ok_or_else(|| CodecError::Decode("MP4 HEVC sample entry overflows".to_string()))?;
    if children_start > entry_end {
        return Err(CodecError::Decode(
            "short MP4 HEVC sample entry".to_string(),
        ));
    }
    let hvcc = child_boxes(bytes, children_start, entry_end)?
        .into_iter()
        .find(|item| &item.key == b"hvcC")
        .ok_or_else(|| {
            CodecError::Decode(format!(
                "MP4 {} is missing hvcC",
                String::from_utf8_lossy(entry_type)
            ))
        })?;
    let payload = bytes
        .get(hvcc.body_start..hvcc.body_end)
        .ok_or_else(|| CodecError::Decode("truncated MP4 hvcC".to_string()))?;
    parse_hvcc_payload(payload, entry_type == b"hvc1")
}

/// Extract the HEVC `hvcC` parameter sets from the first `hvc1`/`hev1`
/// video track in an ISO BMFF MP4.
pub fn extract_hevc_mp4_config(bytes: &[u8]) -> Result<HevcMp4Config, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"vide" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        if &entry_type != b"hvc1" && &entry_type != b"hev1" {
            continue;
        }
        let dimensions_end = probe_offset(entry_start, 36, "video sample entry")?;
        if dimensions_end > entry_end {
            return Err(CodecError::Decode(
                "short MP4 video sample entry".to_string(),
            ));
        }
        let width = probe_be_u16(bytes, entry_start + 32)?;
        let height = probe_be_u16(bytes, entry_start + 34)?;
        let parsed = hevc_hvcc_config(
            bytes,
            entry_start,
            entry_end,
            &entry_type,
            u32::from(width),
            u32::from(height),
        )?;
        return Ok(parsed.config);
    }
    Err(CodecError::Decode(
        "MP4 contains no HEVC video track".to_string(),
    ))
}

fn heaac_audio_duration_ms(
    packet_count: usize,
    samples_per_packet: u32,
    sample_rate: u32,
) -> Result<u64, CodecError> {
    if sample_rate == 0 {
        return Err(CodecError::Encode(
            "HE-AAC sample rate must be greater than zero".to_string(),
        ));
    }
    let total_samples = u64::try_from(packet_count)
        .ok()
        .and_then(|count| count.checked_mul(u64::from(samples_per_packet)))
        .ok_or_else(|| CodecError::Encode("HE-AAC duration overflows".to_string()))?;
    Ok(total_samples.saturating_mul(u64::from(MOVIE_TIMESCALE)) / u64::from(sample_rate))
}

fn validate_mp4_audio_rate(audio: Option<&AudioBuffer>) -> Result<(), CodecError> {
    if let Some(audio) = audio {
        if audio.sample_rate() > 65_535 {
            return Err(CodecError::Unsupported(
                "MP4 sowt audio sample rate must be <= 65535".to_string(),
            ));
        }
    }
    Ok(())
}

fn pcm_audio_payload(audio: Option<&AudioBuffer>) -> (Vec<Vec<u8>>, u64) {
    let Some(audio) = audio else {
        return (Vec::new(), 0);
    };
    let mut bytes = Vec::with_capacity(audio.samples().len() * 2);
    for sample in audio.samples() {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let sample_frames = (audio.samples().len() / usize::from(audio.channels())) as u64;
    let duration = sample_frames
        .saturating_mul(u64::from(MOVIE_TIMESCALE))
        / u64::from(audio.sample_rate());
    (vec![bytes], duration)
}

#[derive(Clone, Copy)]
enum Mp4VideoBrand {
    IsoMp41,
    IsoMp42,
}

fn assemble_mp4(
    video_samples: &[Vec<u8>],
    fps_numerator: u32,
    fps_denominator: u32,
    audio_samples: &[Vec<u8>],
    audio_duration: u64,
    brand: Mp4VideoBrand,
    make_video_track: impl FnOnce(u64, &[u32], &[u32]) -> Result<Vec<u8>, CodecError>,
    make_audio_track: impl FnOnce(&[u32], &[u32], u64) -> Result<Vec<u8>, CodecError>,
) -> Result<Vec<u8>, CodecError> {
    let video_duration = u64::from(
        u32::try_from(video_samples.len())
            .map_err(|_| CodecError::Unsupported("too many video frames".to_string()))?,
    )
    .checked_mul(u64::from(fps_denominator))
    .and_then(|value| value.checked_mul(u64::from(MOVIE_TIMESCALE)))
    .and_then(|value| value.checked_div(u64::from(fps_numerator)))
    .ok_or_else(|| CodecError::Encode("MP4 video duration overflows".to_string()))?;
    let has_audio = !audio_samples.is_empty();
    let audio_duration = if has_audio { audio_duration } else { 0 };
    let movie_duration = u32::try_from(video_duration.max(audio_duration))
        .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?;

    let ftyp = mp4_box(
        b"ftyp",
        &{
            let mut payload = Vec::new();
            payload.extend_from_slice(b"isom");
            put_u32(&mut payload, 512);
            payload.extend_from_slice(b"isom");
            payload.extend_from_slice(match brand {
                Mp4VideoBrand::IsoMp41 => b"mp41",
                Mp4VideoBrand::IsoMp42 => b"mp42",
            });
            payload
        },
    );
    let mdat_payload_len: usize = video_samples.iter().map(Vec::len).sum::<usize>()
        + audio_samples.iter().map(Vec::len).sum::<usize>();
    let mdat_header = 8usize;
    let data_start = ftyp
        .len()
        .checked_add(mdat_header)
        .ok_or_else(|| CodecError::Encode("MP4 size overflows".to_string()))?;
    let data_start_u32 = u32::try_from(data_start)
        .map_err(|_| CodecError::Unsupported("MP4 mdat offset exceeds 32 bits".to_string()))?;

    let mut offset = data_start_u32;
    let mut video_sizes = Vec::with_capacity(video_samples.len());
    let mut video_offsets = Vec::with_capacity(video_samples.len());
    for sample in video_samples {
        video_offsets.push(offset);
        let size = u32::try_from(sample.len())
            .map_err(|_| CodecError::Unsupported("MP4 sample exceeds 4 GiB".to_string()))?;
        video_sizes.push(size);
        offset = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Encode("MP4 sample offset overflows".to_string()))?;
    }
    let mut audio_sizes = Vec::with_capacity(audio_samples.len());
    let mut audio_offsets = Vec::with_capacity(audio_samples.len());
    for sample in audio_samples {
        audio_offsets.push(offset);
        let size = u32::try_from(sample.len())
            .map_err(|_| CodecError::Unsupported("MP4 audio sample exceeds 4 GiB".to_string()))?;
        audio_sizes.push(size);
        offset = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Encode("MP4 audio offset overflows".to_string()))?;
    }
    let video_track = make_video_track(video_duration, &video_sizes, &video_offsets)?;
    let audio_track = if has_audio {
        Some(make_audio_track(&audio_sizes, &audio_offsets, audio_duration)?)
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
    put_u32(
        &mut mvhd_payload,
        if audio_track.is_some() { 3 } else { 2 },
    );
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
    for sample in video_samples {
        out.extend_from_slice(sample);
    }
    for sample in audio_samples {
        out.extend_from_slice(sample);
    }
    out.extend_from_slice(&moov);
    Ok(out)
}

fn assemble_m4a<T: AsRef<[u8]>>(
    audio_samples: &[T],
    audio_duration: u64,
    brand: Mp4AudioBrand,
    make_audio_track: impl FnOnce(&[u32], &[u32], u64) -> Result<Vec<u8>, CodecError>,
) -> Result<Vec<u8>, CodecError> {
    if audio_samples.is_empty() {
        return Err(CodecError::Encode(
            "an M4A needs at least one audio sample".to_string(),
        ));
    }
    let movie_duration = u32::try_from(audio_duration)
        .map_err(|_| CodecError::Unsupported("MP4 duration exceeds 32 bits".to_string()))?;
    let ftyp = mp4_box(
        b"ftyp",
        &{
            let mut payload = Vec::new();
            match brand {
                Mp4AudioBrand::M4a => {
                    payload.extend_from_slice(b"M4A ");
                    put_u32(&mut payload, 512);
                    payload.extend_from_slice(b"M4A ");
                    payload.extend_from_slice(b"isom");
                    payload.extend_from_slice(b"mp42");
                }
                Mp4AudioBrand::Iso => {
                    payload.extend_from_slice(b"isom");
                    put_u32(&mut payload, 512);
                    payload.extend_from_slice(b"isom");
                    payload.extend_from_slice(b"mp41");
                }
            }
            payload
        },
    );
    let mut mdat_payload_len = 0usize;
    for sample in audio_samples {
        mdat_payload_len = mdat_payload_len
            .checked_add(sample.as_ref().len())
            .ok_or_else(|| CodecError::Encode("M4A size overflows".to_string()))?;
    }
    let data_start = ftyp
        .len()
        .checked_add(8)
        .ok_or_else(|| CodecError::Encode("M4A size overflows".to_string()))?;
    let mut offset = u32::try_from(data_start)
        .map_err(|_| CodecError::Unsupported("MP4 mdat offset exceeds 32 bits".to_string()))?;
    let mut audio_sizes = Vec::with_capacity(audio_samples.len());
    let mut audio_offsets = Vec::with_capacity(audio_samples.len());
    for sample in audio_samples {
        audio_offsets.push(offset);
        let size = u32::try_from(sample.as_ref().len())
            .map_err(|_| CodecError::Unsupported("MP4 audio sample exceeds 4 GiB".to_string()))?;
        audio_sizes.push(size);
        offset = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Encode("MP4 audio offset overflows".to_string()))?;
    }
    let audio_track = make_audio_track(&audio_sizes, &audio_offsets, audio_duration)?;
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
    put_u32(&mut mvhd_payload, 2);
    let mvhd = full_box(b"mvhd", 0, 0, &mvhd_payload);
    let mut moov_payload = Vec::new();
    moov_payload.extend_from_slice(&mvhd);
    moov_payload.extend_from_slice(&audio_track);
    let moov = mp4_box(b"moov", &moov_payload);

    let mut out = Vec::with_capacity(ftyp.len() + 8 + mdat_payload_len + moov.len());
    out.extend_from_slice(&ftyp);
    put_u32(
        &mut out,
        u32::try_from(mdat_payload_len + 8)
            .map_err(|_| CodecError::Unsupported("MP4 mdat exceeds 4 GiB".to_string()))?,
    );
    out.extend_from_slice(b"mdat");
    for sample in audio_samples {
        out.extend_from_slice(sample.as_ref());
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
    stsd: &[u8],
    sizes: &[u32],
    offsets: &[u32],
    sync_samples: Option<&[u32]>,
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
        stsd,
        fps_numerator,
        u32::try_from(
            (frame_count as u64).saturating_mul(u64::from(fps_denominator)),
        )
        .unwrap_or(u32::MAX),
        frame_count as u32,
        fps_denominator,
        sizes,
        offsets,
        sync_samples,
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

fn build_aac_audio_trak(
    encoded: &crate::aac::AacEncoded,
    sizes: &[u32],
    offsets: &[u32],
    duration_ms: u64,
    stsd: &[u8],
    track_id: u32,
) -> Result<Vec<u8>, CodecError> {
    let sample_count = u32::try_from(sizes.len())
        .map_err(|_| CodecError::Unsupported("too many AAC packets".to_string()))?;
    if sample_count == 0 {
        return Err(CodecError::Encode(
            "AAC track has no packets".to_string(),
        ));
    }
    let mut stts_payload = Vec::new();
    put_u32(&mut stts_payload, 1);
    put_u32(&mut stts_payload, sample_count);
    put_u32(&mut stts_payload, encoded.samples_per_packet);
    let stts = full_box(b"stts", 0, 0, &stts_payload);
    let stbl = build_stbl(stsd, &stts, sizes, offsets, None)?;
    let mut minf_payload = Vec::new();
    minf_payload.extend_from_slice(&smhd());
    minf_payload.extend_from_slice(&dinf());
    minf_payload.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_payload);
    let media_duration = sample_count
        .checked_mul(encoded.samples_per_packet)
        .unwrap_or(u32::MAX);
    let mdia = build_mdia(
        encoded.sample_rate,
        media_duration,
        0x55C4,
        b"soun",
        b"SoundHandler",
        &minf,
    );
    let tkhd = build_tkhd(
        track_id,
        3,
        u32::try_from(duration_ms).unwrap_or(u32::MAX),
        0x0100,
        0,
        0,
    );
    let mut payload = Vec::new();
    payload.extend_from_slice(&tkhd);
    if encoded.write_edit_list {
        let mut elst_payload = Vec::new();
        put_u32(&mut elst_payload, 1);
        put_u32(
            &mut elst_payload,
            u32::try_from(duration_ms).unwrap_or(u32::MAX),
        );
        put_u32(&mut elst_payload, encoded.priming_samples);
        put_u16(&mut elst_payload, 1);
        put_u16(&mut elst_payload, 0);
        let elst = full_box(b"elst", 0, 0, &elst_payload);
        let edts = mp4_box(b"edts", &elst);
        payload.extend_from_slice(&edts);
    }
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
    sync_samples: Option<&[u32]>,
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

fn video_sample_entry(
    width: u16,
    height: u16,
    kind: &[u8; 4],
    compressor_name: &[u8; 4],
    extra: &[u8],
) -> Vec<u8> {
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
    compressor[1..5].copy_from_slice(compressor_name);
    entry.extend_from_slice(&compressor);
    put_u16(&mut entry, 0x0018);
    put_u16(&mut entry, 0xFFFF);
    entry.extend_from_slice(extra);
    mp4_box(kind, &entry)
}

fn video_stsd(width: u16, height: u16) -> Vec<u8> {
    let entry = video_sample_entry(width, height, b"mjpg", b"MJPG", &[]);
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(&entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn h264_stsd(width: u16, height: u16, avcc: &[u8]) -> Vec<u8> {
    let entry = video_sample_entry(width, height, b"avc1", b"H264", avcc);
    let mut payload = Vec::new();
    put_u32(&mut payload, 1);
    payload.extend_from_slice(&entry);
    full_box(b"stsd", 0, 0, &payload)
}

fn hevc_stsd(width: u16, height: u16, hvcc: &[u8]) -> Vec<u8> {
    let entry = video_sample_entry(width, height, b"hvc1", b"HEVC", hvcc);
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

fn audio_stsd_aac(sample_rate: u32, channels: u16, esds: &[u8]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&[0u8; 6]);
    put_u16(&mut entry, 1);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, 0);
    put_u16(&mut entry, channels);
    put_u16(&mut entry, 16);
    put_u16(&mut entry, 0);
    put_u16(&mut entry, 0);
    put_u32(&mut entry, sample_rate << 16);
    entry.extend_from_slice(esds);
    let entry = mp4_box(b"mp4a", &entry);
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
    sync_samples: Option<&[u32]>,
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
    if let Some(indices) = sync_samples {
        let mut sync = Vec::new();
        put_u32(
            &mut sync,
            u32::try_from(indices.len())
                .map_err(|_| CodecError::Unsupported("too many sync samples".to_string()))?,
        );
        for index in indices {
            put_u32(&mut sync, *index);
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


#[derive(Clone, Copy)]
struct BoxRef {
    key: [u8; 4],
    body_start: usize,
    body_end: usize,
}

fn child_boxes(bytes: &[u8], start: usize, end: usize) -> Result<Vec<BoxRef>, CodecError> {
    if start > end || end > bytes.len() {
        return Err(CodecError::Decode("MP4 box range outside file".to_string()));
    }
    let mut boxes = Vec::new();
    let mut offset = start;
    while end - offset >= 8 {
        let remaining = end - offset;
        let size32 = u32::from_be_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 box size".to_string()))?,
        );
        let key: [u8; 4] = bytes[offset + 4..offset + 8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated MP4 box type".to_string()))?;
        let (size, header) = if size32 == 1 {
            if remaining < 16 {
                return Err(CodecError::Decode("truncated MP4 large box".to_string()));
            }
            let size64 = u64::from_be_bytes(
                bytes[offset + 8..offset + 16]
                    .try_into()
                    .map_err(|_| CodecError::Decode("truncated MP4 large size".to_string()))?,
            );
            (
                usize::try_from(size64)
                    .map_err(|_| CodecError::Decode("MP4 box too large".to_string()))?,
                16,
            )
        } else if size32 == 0 {
            (remaining, 8)
        } else {
            (size32 as usize, 8)
        };
        if size < header || size > remaining {
            return Err(CodecError::Decode("invalid MP4 box size".to_string()));
        }
        boxes.push(BoxRef {
            key,
            body_start: offset + header,
            body_end: offset + size,
        });
        offset += size;
    }
    Ok(boxes)
}

fn child_box(
    bytes: &[u8],
    parent: BoxRef,
    key: &[u8; 4],
) -> Result<Option<BoxRef>, CodecError> {
    Ok(child_boxes(bytes, parent.body_start, parent.body_end)?
        .into_iter()
        .find(|item| &item.key == key))
}

fn required_child(
    bytes: &[u8],
    parent: BoxRef,
    key: &[u8; 4],
    context: &str,
) -> Result<BoxRef, CodecError> {
    child_box(bytes, parent, key)?
        .ok_or_else(|| CodecError::Decode(format!("MP4 {context} is missing {}", String::from_utf8_lossy(key))))
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("MP4 field offset overflows".to_string()))?;
    bytes
        .get(offset..end)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| CodecError::Decode("truncated MP4 field".to_string()))
}

fn be_u64(bytes: &[u8], offset: usize) -> Result<u64, CodecError> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("MP4 field offset overflows".to_string()))?;
    bytes
        .get(offset..end)
        .and_then(|slice| slice.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(|| CodecError::Decode("truncated MP4 64-bit field".to_string()))
}

fn sample_slice<'a>(
    bytes: &'a [u8],
    offset: usize,
    size: usize,
    context: &str,
) -> Result<&'a [u8], CodecError> {
    let end = offset
        .checked_add(size)
        .ok_or_else(|| CodecError::Decode(format!("MP4 {context} range overflows")))?;
    bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode(format!("MP4 {context} outside file")))
}

fn probe_offset(base: usize, delta: usize, context: &str) -> Result<usize, CodecError> {
    base.checked_add(delta)
        .ok_or_else(|| CodecError::Decode(format!("MP4 {context} offset overflows")))
}

fn probe_be_u16(bytes: &[u8], offset: usize) -> Result<u16, CodecError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| CodecError::Decode("MP4 field offset overflows".to_string()))?;
    bytes
        .get(offset..end)
        .and_then(|slice| slice.try_into().ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| CodecError::Decode("truncated MP4 field".to_string()))
}

fn probe_timescale_duration(
    bytes: &[u8],
    header: BoxRef,
    context: &str,
) -> Result<(u32, u64), CodecError> {
    let version = *bytes
        .get(header.body_start)
        .ok_or_else(|| CodecError::Decode(format!("short MP4 {context} timescale box")))?;
    let (timescale_offset, duration_offset, duration_is_64) = match version {
        0 => (12usize, 16usize, false),
        1 => (20usize, 24usize, true),
        _ => {
            return Err(CodecError::Decode(format!(
                "unsupported MP4 {context} timescale box version {version}"
            )));
        }
    };
    let timescale_offset = probe_offset(header.body_start, timescale_offset, context)?;
    let timescale = be_u32(bytes, timescale_offset)?;
    if timescale == 0 {
        return Err(CodecError::Decode(
            "MP4 timescale must be greater than zero".to_string(),
        ));
    }
    let duration_offset = probe_offset(header.body_start, duration_offset, context)?;
    let duration = if duration_is_64 {
        be_u64(bytes, duration_offset)?
    } else {
        u64::from(be_u32(bytes, duration_offset)?)
    };
    Ok((timescale, duration))
}

fn probe_handler(bytes: &[u8], mdia: BoxRef) -> Result<[u8; 4], CodecError> {
    let hdlr = required_child(bytes, mdia, b"hdlr", "mdia")?;
    let handler_start = probe_offset(hdlr.body_start, 8, "hdlr")?;
    let handler_end = probe_offset(handler_start, 4, "hdlr")?;
    if handler_end > hdlr.body_end {
        return Err(CodecError::Decode("short MP4 hdlr".to_string()));
    }
    bytes
        .get(handler_start..handler_end)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| CodecError::Decode("short MP4 hdlr".to_string()))
}

fn probe_sample_entry(
    bytes: &[u8],
    stbl: BoxRef,
) -> Result<(usize, usize, [u8; 4]), CodecError> {
    let stsd = required_child(bytes, stbl, b"stsd", "stbl")?;
    let entry_count_offset = probe_offset(stsd.body_start, 4, "stsd")?;
    let entry_count = be_u32(bytes, entry_count_offset)?;
    if entry_count == 0 {
        return Err(CodecError::Decode("MP4 stsd has no entries".to_string()));
    }
    let entry_start = probe_offset(stsd.body_start, 8, "stsd")?;
    let entry_size = be_u32(bytes, entry_start)? as usize;
    if entry_size < 8 {
        return Err(CodecError::Decode("invalid MP4 sample entry size".to_string()));
    }
    let entry_end = entry_start
        .checked_add(entry_size)
        .ok_or_else(|| CodecError::Decode("MP4 sample entry size overflows".to_string()))?;
    if entry_end > stsd.body_end {
        return Err(CodecError::Decode(
            "MP4 sample entry outside stsd".to_string(),
        ));
    }
    let entry_type = bytes
        .get(entry_start + 4..entry_start + 8)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| CodecError::Decode("truncated MP4 sample entry".to_string()))?;
    Ok((entry_start, entry_end, entry_type))
}

fn probe_sample_count(bytes: &[u8], stbl: BoxRef) -> Result<u64, CodecError> {
    let stsz = required_child(bytes, stbl, b"stsz", "stbl")?;
    let sample_size = be_u32(bytes, probe_offset(stsz.body_start, 4, "stsz")?)? as usize;
    let sample_count =
        be_u32(bytes, probe_offset(stsz.body_start, 8, "stsz")?)? as usize;
    if sample_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    if sample_size == 0 {
        let table = probe_offset(stsz.body_start, 12, "stsz")?;
        let table_end = checked_table_end(table, sample_count, 4)
            .ok_or_else(|| CodecError::Decode("truncated MP4 stsz table".to_string()))?;
        if table_end > stsz.body_end {
            return Err(CodecError::Decode("truncated MP4 stsz table".to_string()));
        }
    }
    Ok(sample_count as u64)
}

fn probe_stts_rate(
    bytes: &[u8],
    stbl: BoxRef,
    media_timescale: u32,
    frame_count: u64,
) -> Result<Option<(u32, u32)>, CodecError> {
    let Some(stts) = child_box(bytes, stbl, b"stts")? else {
        return Ok(None);
    };
    let entry_count =
        be_u32(bytes, probe_offset(stts.body_start, 4, "stts")?)? as usize;
    if entry_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 sample timing entries".to_string(),
        ));
    }
    let table = probe_offset(stts.body_start, 8, "stts")?;
    let table_end = checked_table_end(table, entry_count, 8)
        .ok_or_else(|| CodecError::Decode("truncated MP4 stts table".to_string()))?;
    if table_end > stts.body_end {
        return Err(CodecError::Decode("truncated MP4 stts table".to_string()));
    }
    let mut total_samples = 0u128;
    let mut total_ticks = 0u128;
    for index in 0..entry_count {
        let base = table + index * 8;
        let count = u128::from(be_u32(bytes, base)?);
        let delta = u128::from(be_u32(bytes, base + 4)?);
        total_samples = total_samples.saturating_add(count);
        total_ticks = total_ticks.saturating_add(count.saturating_mul(delta));
    }
    if total_samples == 0
        || total_ticks == 0
        || total_samples != u128::from(frame_count)
    {
        return Ok(None);
    }
    Ok(crate::media::reduce_rate(
        u128::from(media_timescale).saturating_mul(total_samples),
        total_ticks,
    ))
}

struct ParsedFlacMp4Entry {
    streaminfo: OggFlacStreamInfo,
    metadata_start: usize,
    metadata_end: usize,
}

fn parse_flac_dfla(bytes: &[u8], dfla: BoxRef) -> Result<ParsedFlacMp4Entry, CodecError> {
    let fullbox_end = dfla
        .body_start
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("MP4 dfLa offset overflows".to_string()))?;
    if fullbox_end > dfla.body_end {
        return Err(CodecError::Decode("short MP4 dfLa box".to_string()));
    }
    let version = bytes[dfla.body_start];
    let flags = (u32::from(bytes[dfla.body_start + 1]) << 16)
        | (u32::from(bytes[dfla.body_start + 2]) << 8)
        | u32::from(bytes[dfla.body_start + 3]);
    if version != 0 {
        return Err(CodecError::Unsupported(format!(
            "MP4 dfLa version {version} is not supported"
        )));
    }
    if flags != 0 {
        return Err(CodecError::Decode(
            "MP4 dfLa flags must be zero".to_string(),
        ));
    }
    let mut metadata_start = fullbox_end;
    if bytes
        .get(metadata_start..)
        .is_some_and(|rest| rest.starts_with(b"fLaC"))
    {
        metadata_start = metadata_start
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("MP4 dfLa offset overflows".to_string()))?;
    }
    if metadata_start >= dfla.body_end {
        return Err(CodecError::Decode(
            "MP4 dfLa contains no FLAC metadata blocks".to_string(),
        ));
    }
    if dfla.body_end - metadata_start > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "MP4 dfLa metadata exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    let mut offset = metadata_start;
    let mut block_count = 0usize;
    let mut streaminfo_payload: Option<[u8; 34]> = None;
    loop {
        if offset >= dfla.body_end {
            return Err(CodecError::Decode(
                "MP4 dfLa is missing its last FLAC metadata block flag".to_string(),
            ));
        }
        if block_count >= MAX_FLAC_MP4_METADATA_BLOCKS {
            return Err(CodecError::Unsupported(format!(
                "MP4 dfLa has more than {MAX_FLAC_MP4_METADATA_BLOCKS} metadata blocks"
            )));
        }
        let header_end = offset
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("MP4 dfLa metadata offset overflows".to_string()))?;
        if header_end > dfla.body_end {
            return Err(CodecError::Decode(
                "truncated MP4 dfLa metadata block header".to_string(),
            ));
        }
        let last = bytes[offset] & 0x80 != 0;
        let block_type = bytes[offset] & 0x7f;
        let block_length = read_u24_be(&bytes[offset + 1..header_end])
            .ok_or_else(|| CodecError::Decode("truncated MP4 dfLa metadata block length".to_string()))?
            as usize;
        let payload_end = header_end
            .checked_add(block_length)
            .ok_or_else(|| CodecError::Decode("MP4 dfLa metadata block length overflows".to_string()))?;
        if payload_end > dfla.body_end {
            return Err(CodecError::Decode(
                "truncated MP4 dfLa metadata block payload".to_string(),
            ));
        }
        if block_type == 0 {
            if block_count != 0 {
                return Err(CodecError::Decode(
                    "MP4 dfLa contains multiple STREAMINFO metadata blocks".to_string(),
                ));
            }
            if block_length != 34 {
                return Err(CodecError::Decode(format!(
                    "MP4 dfLa STREAMINFO block must be 34 bytes, got {block_length}"
                )));
            }
            let mut payload = [0u8; 34];
            payload.copy_from_slice(&bytes[header_end..payload_end]);
            streaminfo_payload = Some(payload);
        } else if block_count == 0 {
            return Err(CodecError::Decode(
                "first MP4 dfLa metadata block must be STREAMINFO".to_string(),
            ));
        } else if block_type == 127 {
            return Err(CodecError::Decode(
                "MP4 dfLa metadata block type 127 is invalid".to_string(),
            ));
        }
        block_count += 1;
        offset = payload_end;
        if last {
            if offset != dfla.body_end {
                return Err(CodecError::Decode(
                    "MP4 dfLa has trailing bytes after the last metadata block".to_string(),
                ));
            }
            break;
        }
    }
    let streaminfo_payload = streaminfo_payload
        .ok_or_else(|| CodecError::Decode("MP4 dfLa is missing STREAMINFO metadata".to_string()))?;
    let streaminfo = parse_streaminfo_payload(&streaminfo_payload)?;
    Ok(ParsedFlacMp4Entry {
        streaminfo,
        metadata_start,
        metadata_end: dfla.body_end,
    })
}

fn parse_flac_sample_entry(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
) -> Result<ParsedFlacMp4Entry, CodecError> {
    let children_start = entry_start
        .checked_add(36)
        .ok_or_else(|| CodecError::Decode("MP4 fLaC sample entry offset overflows".to_string()))?;
    if children_start > entry_end {
        return Err(CodecError::Decode(
            "short MP4 fLaC sample entry".to_string(),
        ));
    }
    let channels = probe_be_u16(bytes, entry_start + 24)?;
    let samplesize = probe_be_u16(bytes, entry_start + 26)?;
    let entry_rate = be_u32(bytes, entry_start + 32)? >> 16;
    let mut dfla = None;
    for child in child_boxes(bytes, children_start, entry_end)? {
        if child.key == *b"sinf" || child.key == *b"schm" || child.key == *b"tenc" {
            return Err(CodecError::Unsupported(
                "MP4 encrypted FLAC sample entry is not supported".to_string(),
            ));
        }
        if child.key == *b"dfLa" {
            if dfla.is_some() {
                return Err(CodecError::Decode(
                    "MP4 fLaC sample entry has multiple dfLa boxes".to_string(),
                ));
            }
            dfla = Some(child);
        }
    }
    let dfla = dfla.ok_or_else(|| {
        CodecError::Decode("MP4 fLaC sample entry is missing dfLa".to_string())
    })?;
    let parsed = parse_flac_dfla(bytes, dfla)?;
    let streaminfo = &parsed.streaminfo;
    if channels != streaminfo.channels {
        return Err(CodecError::Decode(format!(
            "MP4 fLaC channelcount {channels} disagrees with STREAMINFO channels {}",
            streaminfo.channels
        )));
    }
    if samplesize != u16::from(streaminfo.bits_per_sample) {
        return Err(CodecError::Decode(format!(
            "MP4 fLaC samplesize {samplesize} disagrees with STREAMINFO bit depth {}",
            streaminfo.bits_per_sample
        )));
    }
    if streaminfo.sample_rate <= 65_535 && entry_rate != streaminfo.sample_rate {
        return Err(CodecError::Decode(format!(
            "MP4 fLaC samplerate {entry_rate} disagrees with STREAMINFO sample rate {}",
            streaminfo.sample_rate
        )));
    }
    Ok(parsed)
}

fn decode_flac_audio_track(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
    ranges: &[(usize, usize)],
) -> Result<FlacAudio, CodecError> {
    let parsed = parse_flac_sample_entry(bytes, entry_start, entry_end)?;
    if ranges.is_empty() {
        return Err(CodecError::Decode(
            "MP4 FLAC track has no samples".to_string(),
        ));
    }
    if ranges.len() > MAX_MP4_SAMPLES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let metadata_len = parsed
        .metadata_end
        .checked_sub(parsed.metadata_start)
        .ok_or_else(|| CodecError::Decode("MP4 dfLa metadata range is invalid".to_string()))?;
    let mut total_len = 4usize
        .checked_add(metadata_len)
        .ok_or_else(|| CodecError::Unsupported("MP4 FLAC stream size overflows".to_string()))?;
    if total_len > MAX_FLAC_CODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "MP4 FLAC stream exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
        )));
    }
    for &(_, size) in ranges {
        total_len = total_len
            .checked_add(size)
            .ok_or_else(|| CodecError::Unsupported("MP4 FLAC stream size overflows".to_string()))?;
        if total_len > MAX_FLAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "MP4 FLAC stream exceeds the {MAX_FLAC_CODED_BYTES}-byte limit"
            )));
        }
    }
    let streaminfo = &parsed.streaminfo;
    let mut state = FrameSequenceState::default();
    for (index, &(offset, size)) in ranges.iter().enumerate() {
        let sample = sample_slice(bytes, offset, size, "FLAC sample")?;
        let frame = parse_flac_frame(sample, 0, streaminfo, &mut state)
            .map_err(|message| CodecError::Decode(format!("MP4 FLAC sample {index}: {message}")))?;
        if frame.frame_len != sample.len() {
            return Err(CodecError::Decode(format!(
                "MP4 FLAC sample {index} must contain exactly one FLAC frame"
            )));
        }
    }
    if streaminfo.total_samples != 0 && streaminfo.total_samples != state.samples_encoded {
        return Err(CodecError::Decode(format!(
            "FLAC STREAMINFO total samples {} disagrees with MP4 frame total {}",
            streaminfo.total_samples, state.samples_encoded
        )));
    }
    let mut native = Vec::with_capacity(total_len);
    native.extend_from_slice(b"fLaC");
    let metadata = bytes
        .get(parsed.metadata_start..parsed.metadata_end)
        .ok_or_else(|| CodecError::Decode("MP4 dfLa metadata is outside the file".to_string()))?;
    native.extend_from_slice(metadata);
    for &(offset, size) in ranges {
        let sample = sample_slice(bytes, offset, size, "FLAC sample")?;
        native.extend_from_slice(sample);
    }
    let decoded = crate::flac::decode_flac_extended(&native)?;
    if decoded.sample_rate != streaminfo.sample_rate
        || decoded.channels != streaminfo.channels
        || decoded.bits_per_sample != streaminfo.bits_per_sample
    {
        return Err(CodecError::Decode(
            "decoded FLAC format disagrees with STREAMINFO".to_string(),
        ));
    }
    let expected_frames = usize::try_from(state.samples_encoded)
        .map_err(|_| CodecError::Unsupported("MP4 FLAC frame count overflows".to_string()))?;
    let expected_samples = expected_frames
        .checked_mul(usize::from(decoded.channels))
        .ok_or_else(|| CodecError::Unsupported("MP4 FLAC sample count overflows".to_string()))?;
    if decoded.samples_interleaved_i32.len() != expected_samples {
        return Err(CodecError::Decode(format!(
            "MP4 FLAC decoded {} sample(s), expected {expected_samples}",
            decoded.samples_interleaved_i32.len()
        )));
    }
    Ok(decoded)
}

struct ParsedAlacMp4Entry {
    config: AlacConfig,
}

fn parse_alac_cookie(bytes: &[u8], cookie: BoxRef) -> Result<AlacConfig, CodecError> {
    let body_len = cookie
        .body_end
        .checked_sub(cookie.body_start)
        .ok_or_else(|| CodecError::Decode("MP4 alac magic cookie range is invalid".to_string()))?;
    if body_len < 4 {
        return Err(CodecError::Decode(
            "short MP4 alac magic cookie".to_string(),
        ));
    }
    let version = bytes[cookie.body_start];
    let flags = (u32::from(bytes[cookie.body_start + 1]) << 16)
        | (u32::from(bytes[cookie.body_start + 2]) << 8)
        | u32::from(bytes[cookie.body_start + 3]);
    if version != 0 {
        return Err(CodecError::Unsupported(format!(
            "MP4 alac magic cookie version {version} is not supported"
        )));
    }
    if flags != 0 {
        return Err(CodecError::Decode(
            "MP4 alac magic cookie flags must be zero".to_string(),
        ));
    }
    if body_len != 28 {
        return Err(CodecError::Decode(format!(
            "MP4 alac magic cookie must carry 24 config bytes, got {}",
            body_len - 4
        )));
    }
    let config = AlacConfig::parse(&bytes[cookie.body_start + 4..cookie.body_end])?;
    Ok(config)
}

fn parse_alac_sample_entry(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
) -> Result<ParsedAlacMp4Entry, CodecError> {
    let children_start = entry_start
        .checked_add(36)
        .ok_or_else(|| CodecError::Decode("MP4 alac sample entry offset overflows".to_string()))?;
    if children_start > entry_end {
        return Err(CodecError::Decode(
            "short MP4 alac sample entry".to_string(),
        ));
    }
    let channels = probe_be_u16(bytes, entry_start + 24)?;
    let samplesize = probe_be_u16(bytes, entry_start + 26)?;
    let entry_rate = be_u32(bytes, entry_start + 32)? >> 16;
    let mut cookie = None;
    for child in child_boxes(bytes, children_start, entry_end)? {
        if child.key == *b"sinf" || child.key == *b"schm" || child.key == *b"tenc" {
            return Err(CodecError::Unsupported(
                "MP4 encrypted ALAC sample entry is not supported".to_string(),
            ));
        }
        if child.key == *b"alac" {
            if cookie.is_some() {
                return Err(CodecError::Decode(
                    "MP4 alac sample entry has multiple alac magic cookies".to_string(),
                ));
            }
            cookie = Some(child);
        }
    }
    let cookie = cookie.ok_or_else(|| {
        CodecError::Decode("MP4 alac sample entry is missing alac magic cookie".to_string())
    })?;
    let config = parse_alac_cookie(bytes, cookie)?;
    if channels != u16::from(config.channels) {
        return Err(CodecError::Decode(format!(
            "MP4 alac channelcount {channels} disagrees with magic cookie channels {}",
            config.channels
        )));
    }
    if samplesize != u16::from(config.bit_depth) {
        return Err(CodecError::Decode(format!(
            "MP4 alac samplesize {samplesize} disagrees with magic cookie bit depth {}",
            config.bit_depth
        )));
    }
    if config.sample_rate <= 65_535 && entry_rate != config.sample_rate {
        return Err(CodecError::Decode(format!(
            "MP4 alac samplerate {entry_rate} disagrees with magic cookie sample rate {}",
            config.sample_rate
        )));
    }
    Ok(ParsedAlacMp4Entry { config })
}

fn decode_alac_audio_track(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
    ranges: &[(usize, usize)],
) -> Result<AlacAudio, CodecError> {
    let parsed = parse_alac_sample_entry(bytes, entry_start, entry_end)?;
    if ranges.is_empty() {
        return Err(CodecError::Decode(
            "MP4 ALAC track has no samples".to_string(),
        ));
    }
    if ranges.len() > MAX_MP4_SAMPLES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let config = &parsed.config;
    let mut total_coded = 0usize;
    let mut frame_refs: Vec<&[u8]> = Vec::with_capacity(ranges.len());
    for &(offset, size) in ranges {
        let sample = sample_slice(bytes, offset, size, "ALAC sample")?;
        if sample.is_empty() {
            return Err(CodecError::Decode(
                "MP4 ALAC sample is empty".to_string(),
            ));
        }
        if config.max_frame_bytes != 0 && sample.len() > config.max_frame_bytes as usize {
            return Err(CodecError::Decode(format!(
                "MP4 ALAC sample of {} byte(s) exceeds maxFrameBytes {}",
                sample.len(),
                config.max_frame_bytes
            )));
        }
        total_coded = total_coded
            .checked_add(sample.len())
            .ok_or_else(|| CodecError::Unsupported("MP4 ALAC stream size overflows".to_string()))?;
        if total_coded > MAX_ALAC_CODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "MP4 ALAC stream exceeds the {MAX_ALAC_CODED_BYTES}-byte limit"
            )));
        }
        frame_refs.push(sample);
    }
    crate::alac::decode_alac_frames(config, &frame_refs)
}

fn parse_opus_sample_entry(
    bytes: &[u8],
    entry_start: usize,
    entry_end: usize,
) -> Result<crate::opus::OpusHead, CodecError> {
    let children_start = probe_offset(entry_start, 36, "Opus sample entry")?;
    if children_start > entry_end {
        return Err(CodecError::Decode(
            "short MP4 Opus sample entry".to_string(),
        ));
    }
    let channels = probe_be_u16(bytes, entry_start + 24)?;
    let samplesize = probe_be_u16(bytes, entry_start + 26)?;
    let entry_rate = be_u32(bytes, entry_start + 32)? >> 16;
    if samplesize != 16 {
        return Err(CodecError::Decode(format!(
            "MP4 Opus samplesize {samplesize} must be 16"
        )));
    }
    if entry_rate != OPUS_MP4_SAMPLE_RATE {
        return Err(CodecError::Decode(format!(
            "MP4 Opus samplerate {entry_rate} must be 48000"
        )));
    }
    if channels == 0 || channels > 8 {
        return Err(CodecError::Unsupported(format!(
            "Opus dOps channel count {channels} is not supported (only 1 to 8)"
        )));
    }
    let mut dops_box = None;
    for child in child_boxes(bytes, children_start, entry_end)? {
        if child.key == *b"sinf" || child.key == *b"schm" || child.key == *b"tenc" {
            return Err(CodecError::Unsupported(
                "MP4 encrypted Opus sample entry is not supported".to_string(),
            ));
        }
        if child.key == *b"dOps" {
            if dops_box.is_some() {
                return Err(CodecError::Decode(
                    "MP4 Opus sample entry has multiple dOps boxes".to_string(),
                ));
            }
            dops_box = Some(child);
        }
    }
    let dops = dops_box.ok_or_else(|| {
        CodecError::Decode("MP4 Opus sample entry is missing dOps".to_string())
    })?;
    let payload = bytes
        .get(dops.body_start..dops.body_end)
        .ok_or_else(|| CodecError::Decode("truncated MP4 dOps".to_string()))?;
    if payload.len() < 11 {
        return Err(CodecError::Decode(
            "short MP4 dOps OpusSpecificBox".to_string(),
        ));
    }
    let version = payload[0];
    if version != 0 {
        return Err(CodecError::Unsupported(format!(
            "MP4 dOps version {version} is not supported"
        )));
    }
    let dops_channels = u16::from(payload[1]);
    if dops_channels != channels {
        return Err(CodecError::Decode(format!(
            "MP4 Opus channelcount {channels} disagrees with dOps channel count {dops_channels}"
        )));
    }
    let pre_skip = u16::from_be_bytes([payload[2], payload[3]]);
    let input_sample_rate =
        u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let output_gain = i16::from_be_bytes([payload[8], payload[9]]);
    if output_gain != 0 {
        return Err(CodecError::Unsupported(format!(
            "MP4 Opus output gain {output_gain} is not supported"
        )));
    }
    let mapping_family = payload[10];
    let mut head = Vec::with_capacity(21 + usize::from(channels));
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(u8::try_from(channels).map_err(|_| {
        CodecError::Unsupported("Opus channel count exceeds 8 bits".to_string())
    })?);
    head.extend_from_slice(&pre_skip.to_le_bytes());
    head.extend_from_slice(&input_sample_rate.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(mapping_family);
    match mapping_family {
        0 => {
            if payload.len() != 11 {
                return Err(CodecError::Decode(format!(
                    "MP4 dOps mapping family 0 has {} unexpected trailing byte(s)",
                    payload.len() - 11
                )));
            }
        }
        1 => {
            let expected = 13usize
                .checked_add(usize::from(channels))
                .ok_or_else(|| CodecError::Decode("MP4 dOps length overflows".to_string()))?;
            if payload.len() != expected {
                return Err(CodecError::Decode(format!(
                    "MP4 dOps mapping family 1 has {} byte(s), expected {expected}",
                    payload.len()
                )));
            }
            head.push(payload[11]);
            head.push(payload[12]);
            head.extend_from_slice(&payload[13..]);
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "MP4 Opus mapping family {other} is not supported"
            )));
        }
    }
    crate::opus::parse_opus_head_ogg(&head)
}

fn parse_opus_stts_duration(
    bytes: &[u8],
    stbl: BoxRef,
    sample_count: usize,
) -> Result<u64, CodecError> {
    let stts = required_child(bytes, stbl, b"stts", "stbl")?;
    let entry_count = be_u32(bytes, probe_offset(stts.body_start, 4, "stts")?)? as usize;
    if entry_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 sample timing entries".to_string(),
        ));
    }
    let table = probe_offset(stts.body_start, 8, "stts")?;
    let table_end = checked_table_end(table, entry_count, 8)
        .ok_or_else(|| CodecError::Decode("truncated MP4 stts table".to_string()))?;
    if table_end > stts.body_end {
        return Err(CodecError::Decode(
            "truncated MP4 stts table".to_string(),
        ));
    }
    let mut total_samples = 0u64;
    let mut total_duration = 0u64;
    for index in 0..entry_count {
        let base = table + index * 8;
        let count = u64::from(be_u32(bytes, base)?);
        let delta = u64::from(be_u32(bytes, base + 4)?);
        if count == 0 || delta == 0 {
            return Err(CodecError::Decode(
                "MP4 Opus stts entries must have nonzero count and duration".to_string(),
            ));
        }
        total_samples = total_samples
            .checked_add(count)
            .ok_or_else(|| CodecError::Decode("MP4 Opus stts count overflows".to_string()))?;
        let run_duration = count
            .checked_mul(delta)
            .ok_or_else(|| CodecError::Decode("MP4 Opus stts duration overflows".to_string()))?;
        total_duration = total_duration
            .checked_add(run_duration)
            .ok_or_else(|| CodecError::Decode("MP4 Opus stts duration overflows".to_string()))?;
    }
    if total_samples != sample_count as u64 {
        return Err(CodecError::Decode(format!(
            "MP4 Opus stts covers {total_samples} sample(s), expected {sample_count}"
        )));
    }
    Ok(total_duration)
}

fn decode_opus_audio_track(
    bytes: &[u8],
    mdia: BoxRef,
    entry_start: usize,
    entry_end: usize,
    ranges: &[(usize, usize)],
) -> Result<AudioBuffer, CodecError> {
    let head = parse_opus_sample_entry(bytes, entry_start, entry_end)?;
    if ranges.is_empty() {
        return Err(CodecError::Decode(
            "MP4 Opus track has no samples".to_string(),
        ));
    }
    if ranges.len() > MAX_MP4_SAMPLES {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let mdhd = required_child(bytes, mdia, b"mdhd", "mdia")?;
    let (media_timescale, media_duration) =
        probe_timescale_duration(bytes, mdhd, "mdia")?;
    if media_timescale != OPUS_MP4_SAMPLE_RATE {
        return Err(CodecError::Unsupported(format!(
            "MP4 Opus media timescale {media_timescale} is not supported (requires 48000)"
        )));
    }
    let minf = required_child(bytes, mdia, b"minf", "mdia")?;
    let stbl = required_child(bytes, minf, b"stbl", "minf")?;
    let total_duration = parse_opus_stts_duration(bytes, stbl, ranges.len())?;
    if media_duration != total_duration {
        return Err(CodecError::Decode(format!(
            "MP4 Opus media duration {media_duration} disagrees with sample durations {total_duration}"
        )));
    }
    let mut total_coded = 0u64;
    let mut packet_refs: Vec<&[u8]> = Vec::with_capacity(ranges.len());
    for &(offset, size) in ranges {
        let packet = sample_slice(bytes, offset, size, "Opus sample")?;
        if packet.is_empty() {
            return Err(CodecError::Decode(
                "MP4 Opus sample is empty".to_string(),
            ));
        }
        total_coded = total_coded
            .checked_add(packet.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("encoded Opus size overflows".to_string()))?;
        if total_coded > crate::opus::MAX_OPUS_ENCODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "MP4 Opus stream exceeds the {}-byte limit",
                crate::opus::MAX_OPUS_ENCODED_BYTES
            )));
        }
        packet_refs.push(packet);
    }
    let mut head_bytes = Vec::with_capacity(21 + head.channel_mapping.as_ref().map_or(0, Vec::len));
    head_bytes.extend_from_slice(b"OpusHead");
    head_bytes.push(1);
    head_bytes.push(u8::try_from(head.channels).map_err(|_| {
        CodecError::Unsupported("Opus channel count exceeds 8 bits".to_string())
    })?);
    let pre_skip_u16 = u16::try_from(head.pre_skip)
        .map_err(|_| CodecError::Unsupported("Opus pre-skip exceeds 16 bits".to_string()))?;
    head_bytes.extend_from_slice(&pre_skip_u16.to_le_bytes());
    head_bytes.extend_from_slice(&head.input_sample_rate.to_le_bytes());
    head_bytes.extend_from_slice(&0i16.to_le_bytes());
    match &head.channel_mapping {
        None => head_bytes.push(0),
        Some(mapping) => {
            head_bytes.push(1);
            head_bytes.push(head.stream_count);
            head_bytes.push(head.coupled_count);
            head_bytes.extend_from_slice(mapping);
        }
    }
    crate::opus::decode_opus_ogg(
        &packet_refs,
        &head_bytes,
        Some(total_duration),
        MAX_OPUS_MP4_PCM_SAMPLES,
    )
}

/// Decode the first Opus audio track from an ISO BMFF M4A file into 48 kHz
/// PCM16 (1-8 channels).
pub fn decode_opus_m4a(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    decode_opus_mp4_inner(bytes)
}

/// Decode the first Opus audio track from an ISO BMFF MP4 (or M4A) file into
/// 48 kHz PCM16 (1-8 channels); identical mapping to [`decode_opus_m4a`].
pub fn decode_opus_mp4(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    decode_opus_mp4_inner(bytes)
}

fn decode_opus_mp4_inner(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    if child_box(bytes, moov, b"mvex")?.is_some() {
        return Err(CodecError::Unsupported(
            "fragmented MP4 (mvex) is not supported".to_string(),
        ));
    }
    box_timescale(bytes, moov, b"mvhd", "moov")?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"soun" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        if &entry_type != b"Opus" {
            continue;
        }
        let ranges = sample_ranges(bytes, stbl)?;
        return decode_opus_audio_track(bytes, mdia, entry_start, entry_end, &ranges);
    }
    Err(CodecError::Unsupported(
        "MP4 contains no Opus audio track".to_string(),
    ))
}

/// Probe a native MP4 without decoding frames.
pub(crate) fn probe_mp4(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    if child_box(bytes, moov, b"mvex")?.is_some() {
        return Err(CodecError::Unsupported(
            "fragmented MP4 (mvex) is not supported".to_string(),
        ));
    }
    let mvhd = required_child(bytes, moov, b"mvhd", "moov")?;
    let (movie_timescale, movie_duration) = probe_timescale_duration(bytes, mvhd, "moov")?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Mp4);
    info.duration_ms =
        crate::media::ticks_to_ms(u128::from(movie_duration), u64::from(movie_timescale));
    let mut found_track = false;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        let mdhd = required_child(bytes, mdia, b"mdhd", "mdia")?;
        let (media_timescale, media_duration) =
            probe_timescale_duration(bytes, mdhd, "mdia")?;
        if &handler == b"vide" {
            let (width, height) = match &entry_type[..] {
                b"mjpg" | b"avc1" | b"hvc1" | b"hev1" | b"av01" => {
                    let dimensions_end = probe_offset(entry_start, 36, "video sample entry")?;
                    if dimensions_end > entry_end {
                        return Err(CodecError::Decode(
                            "short MP4 video sample entry".to_string(),
                        ));
                    }
                    let width = probe_be_u16(bytes, entry_start + 32)?;
                    let height = probe_be_u16(bytes, entry_start + 34)?;
                    if width == 0 || height == 0 {
                        return Err(CodecError::Decode(
                            "MP4 video dimensions must be positive".to_string(),
                        ));
                    }
                    if &entry_type[..] == b"hvc1" || &entry_type[..] == b"hev1" {
                        let _ = hevc_hvcc_config(
                            bytes,
                            entry_start,
                            entry_end,
                            &entry_type,
                            u32::from(width),
                            u32::from(height),
                        )?;
                    }
                    if &entry_type[..] == b"av01" {
                        let _ = av1_mp4_config(
                            bytes,
                            entry_start,
                            entry_end,
                            u32::from(width),
                            u32::from(height),
                        )?;
                    }
                    (u32::from(width), u32::from(height))
                }
                _ => {
                    return Err(CodecError::Unsupported(format!(
                        "MP4 video sample entry '{}' is not supported; native decoding supports MJPEG, H.264, HEVC, and AV1",
                        String::from_utf8_lossy(&entry_type)
                    )));
                }
            };
            let frame_count = probe_sample_count(bytes, stbl)?;
            if frame_count == 0 {
                return Err(CodecError::Decode(
                    "MP4 video track has no samples".to_string(),
                ));
            }
            let mut rate =
                probe_stts_rate(bytes, stbl, media_timescale, frame_count)?;
            if rate.is_none() && media_duration > 0 {
                rate = crate::media::reduce_rate(
                    u128::from(frame_count) * u128::from(media_timescale),
                    u128::from(media_duration),
                );
            }
            if info.width.is_none() {
                info.width = Some(width);
                info.height = Some(height);
                info.frame_count = Some(frame_count);
                info.frame_rate = rate;
            }
            info.has_video = true;
            if info.video_codec.is_none() {
                let video_label = match &entry_type[..] {
                    b"mjpg" => "mjpeg",
                    b"avc1" => "h264",
                    b"av01" => "av1",
                    _ => "hevc",
                };
                info.video_codec = Some(video_label.to_string());
            }
            found_track = true;
        } else if &handler == b"soun" {
            let sample_rate: u32;
            let channels: u16;
            let mut audio_bits_per_sample: Option<u8> = None;
            let mut audio_profile: Option<String> = None;
            let mut opus_pre_skip: u64 = 0;
            match &entry_type[..] {
                b"sowt" => {
                    let audio_end = probe_offset(entry_start, 36, "sowt sample entry")?;
                    if audio_end > entry_end {
                        return Err(CodecError::Decode(
                            "short MP4 sowt sample entry".to_string(),
                        ));
                    }
                    channels = probe_be_u16(bytes, entry_start + 24)?;
                    sample_rate = be_u32(bytes, entry_start + 32)? >> 16;
                }
                b"mp4a" => {
                    let audio_end = probe_offset(entry_start, 36, "mp4a sample entry")?;
                    if audio_end > entry_end {
                        return Err(CodecError::Decode(
                            "short MP4 mp4a sample entry".to_string(),
                        ));
                    }
                    channels = probe_be_u16(bytes, entry_start + 24)?;
                    let mut rate = be_u32(bytes, entry_start + 32)? >> 16;
                    let children_start =
                        probe_offset(entry_start, 36, "mp4a sample entry")?;
                    let esds = child_boxes(bytes, children_start, entry_end)?
                        .into_iter()
                        .find(|item| &item.key == b"esds");
                    if let Some(esds) = esds {
                        let descriptor_start = probe_offset(esds.body_start, 4, "esds")?;
                        if descriptor_start > esds.body_end {
                            return Err(CodecError::Decode("short MP4 esds".to_string()));
                        }
                        let esds_payload = bytes
                            .get(descriptor_start..esds.body_end)
                            .ok_or_else(|| CodecError::Decode("truncated MP4 esds".to_string()))?;
                        let audio_specific_config =
                            crate::aac::parse_esds_audio_specific_config(esds_payload)?;
                        let config = crate::aac::parse_aac_config(&audio_specific_config)?;
                        audio_profile = Some(config.profile_label().to_string());
                        if config.is_he_aac() {
                            rate = config.output_sample_rate;
                        } else if rate == 0 {
                            rate = config.core_sample_rate;
                        }
                    } else if rate == 0 {
                        return Err(CodecError::Decode(
                            "MP4 mp4a is missing esds".to_string(),
                        ));
                    }
                    sample_rate = rate;
                }
                b"fLaC" => {
                    let parsed = parse_flac_sample_entry(bytes, entry_start, entry_end)?;
                    let sample_count = probe_sample_count(bytes, stbl)?;
                    if sample_count == 0 {
                        return Err(CodecError::Decode(
                            "MP4 FLAC track has no samples".to_string(),
                        ));
                    }
                    channels = parsed.streaminfo.channels;
                    sample_rate = parsed.streaminfo.sample_rate;
                    audio_bits_per_sample = Some(parsed.streaminfo.bits_per_sample);
                }
                b"alac" => {
                    let parsed = parse_alac_sample_entry(bytes, entry_start, entry_end)?;
                    let sample_count = probe_sample_count(bytes, stbl)?;
                    if sample_count == 0 {
                        return Err(CodecError::Decode(
                            "MP4 ALAC track has no samples".to_string(),
                        ));
                    }
                    channels = u16::from(parsed.config.channels);
                    sample_rate = parsed.config.sample_rate;
                    audio_bits_per_sample = Some(parsed.config.bit_depth);
                }
                b"Opus" => {
                    let parsed = parse_opus_sample_entry(bytes, entry_start, entry_end)?;
                    let sample_count = probe_sample_count(bytes, stbl)?;
                    if sample_count == 0 {
                        return Err(CodecError::Decode(
                            "MP4 Opus track has no samples".to_string(),
                        ));
                    }
                    channels = parsed.channels;
                    sample_rate = OPUS_MP4_SAMPLE_RATE;
                    opus_pre_skip = u64::from(parsed.pre_skip);
                }
                _ => {
                    return Err(CodecError::Unsupported(format!(
                        "MP4 audio sample entry '{}' is not supported; native decoding supports PCM16, FLAC, ALAC, Opus, and AAC",
                        String::from_utf8_lossy(&entry_type)
                    )));
                }
            }
            if channels == 0 || channels > 8 || sample_rate == 0 {
                return Err(CodecError::Decode(
                    "MP4 audio sample entry has invalid channel or sample rate metadata"
                        .to_string(),
                ));
            }
            let edit = edit_list_times(bytes, trak)?;
            let (audio_duration_ms, audio_sample_frames) =
                if let Some((_media_time, segment_duration)) = edit {
                    (
                        crate::media::ticks_to_ms(
                            u128::from(segment_duration),
                            u64::from(movie_timescale),
                        ),
                        crate::media::ticks_to_audio_frames(
                            u128::from(segment_duration),
                            u64::from(movie_timescale),
                            sample_rate,
                        ),
                    )
                } else {
                    let presentation_duration = media_duration.checked_sub(opus_pre_skip).ok_or_else(|| {
                        CodecError::Decode(
                            "MP4 Opus media duration is smaller than dOps pre-skip".to_string(),
                        )
                    })?;
                    (
                        crate::media::ticks_to_ms(
                            u128::from(presentation_duration),
                            u64::from(media_timescale),
                        ),
                        crate::media::ticks_to_audio_frames(
                            u128::from(presentation_duration),
                            u64::from(media_timescale),
                            sample_rate,
                        ),
                    )
                };
            info.has_audio = true;
            if info.audio_codec.is_none() {
                let audio_label = match &entry_type[..] {
                    b"sowt" => "pcm",
                    b"fLaC" => "flac",
                    b"alac" => "alac",
                    b"Opus" => "opus",
                    _ => "aac",
                };
                info.audio_codec = Some(audio_label.to_string());
            }
            if info.audio_profile.is_none() {
                info.audio_profile = audio_profile;
            }
            info.audio_sample_rate = Some(sample_rate);
            info.audio_channels = Some(channels);
            info.audio_bits_per_sample = audio_bits_per_sample;
            info.audio_duration_ms = audio_duration_ms;
            info.audio_sample_frames = audio_sample_frames;
            found_track = true;
        }
    }
    if !found_track {
        return Err(CodecError::Decode(
            "MP4 contains no supported audio or video tracks".to_string(),
        ));
    }
    Ok(info)
}

/// Decode a NinoCut-style MJPEG/PCM16 MP4 (native codec subset).
pub fn decode_mjpeg_mp4(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    decode_mp4_inner(bytes, false)
}

/// Decode a NinoCut-style native MP4 (MJPEG, H.264, HEVC, or AV1 video, optional
/// PCM16, AAC/HE-AAC, FLAC, ALAC, or Opus audio).
///
/// AV1 video uses `av01` sample entries with a validated `av1C` record
/// (8-bit 4:2:0 Main profile, non-monochrome) and optional `colr` nclx SDR
/// limited-range metadata; raw OBU samples are decoded through the existing
/// pure-Rust rav1d adapter with av1C configOBUs prepended to the first sample
/// when it has no in-band sequence header.
pub fn decode_native_mp4(bytes: &[u8]) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    decode_mp4_inner(bytes, true)
}

/// Decode the first supported audio track (`sowt` PCM16, `mp4a` AAC-LC/HE-AAC
/// including explicit hierarchical SBR signaling, `fLaC` FLAC wrapper
/// profile PCM16 mono/stereo 8-96 kHz, `alac` ALAC wrapper profile PCM16
/// mono/stereo 8-96 kHz, or `Opus` Opus-in-ISOBMFF 48 kHz 1-8 channels) from an
/// ISO BMFF M4A or MP4 file into PCM16 without requiring a video track.
/// Extended FLAC-in-MP4 profiles use [`decode_flac_m4a_extended`]; extended
/// ALAC-in-MP4 profiles use [`decode_alac_m4a_extended`]; Opus uses
/// [`decode_opus_m4a`].
pub fn decode_m4a(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    let movie_timescale = box_timescale(bytes, moov, b"mvhd", "moov")?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"soun" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        let ranges = sample_ranges(bytes, stbl)?;
        if let Some(audio) = decode_audio_track(
            bytes,
            trak,
            mdia,
            movie_timescale,
            entry_start,
            entry_end,
            &entry_type[..],
            &ranges,
            true,
        )? {
            return Ok(audio);
        }
    }
    Err(CodecError::Decode(
        "MP4 contains no supported audio track".to_string(),
    ))
}

/// Decode the first `fLaC` audio track from an ISO BMFF MP4/M4A file into
/// extended 8/16/24/32-bit, 1-8 channel, 8000..=192000 Hz FLAC audio.
///
/// The `fLaC` sample entry must contain exactly one version-0 `dfLa` FullBox
/// whose first FLAC metadata block is STREAMINFO (34 bytes), with a
/// last-metadata-block terminator; additional metadata blocks are bounds
/// validated and preserved when reconstructing the native FLAC stream. Each
/// MP4 sample must be exactly one complete FLAC frame validated with sync,
/// header CRC-8, frame CRC-16, sequential numbering, and STREAMINFO
/// consistency; samples are then decoded by the existing bounded FLAC decoder.
/// `channelcount`/`samplesize` must match STREAMINFO; for sample rates above
/// 65535 Hz STREAMINFO is authoritative. Malformed input returns `Decode`,
/// unsupported profiles/versions/encrypted entries/limits return `Unsupported`,
/// and an MP4/M4A without a `fLaC` track returns `Unsupported`.
pub fn decode_flac_m4a_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    decode_flac_mp4_inner(bytes)
}

/// Decode the first `fLaC` audio track from an ISO BMFF MP4 (or M4A) file into
/// extended FLAC audio; identical mapping to [`decode_flac_m4a_extended`].
pub fn decode_flac_mp4_extended(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    decode_flac_mp4_inner(bytes)
}

/// Decode the first `fLaC` audio track from a FLAC-in-M4A/MP4 file into the
/// legacy PCM16 mono/stereo 8-96 kHz wrapper buffer.
pub fn decode_flac_m4a(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    crate::flac::wrapper_audio_from_extended(decode_flac_mp4_inner(bytes)?)
}

/// Decode the first `fLaC` audio track from a FLAC-in-MP4/M4A file into the
/// legacy PCM16 mono/stereo 8-96 kHz wrapper buffer.
pub fn decode_flac_mp4(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    crate::flac::wrapper_audio_from_extended(decode_flac_mp4_inner(bytes)?)
}

fn decode_flac_mp4_inner(bytes: &[u8]) -> Result<FlacAudio, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    box_timescale(bytes, moov, b"mvhd", "moov")?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"soun" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        if &entry_type != b"fLaC" {
            continue;
        }
        let ranges = sample_ranges(bytes, stbl)?;
        return decode_flac_audio_track(bytes, entry_start, entry_end, &ranges);
    }
    Err(CodecError::Unsupported(
        "MP4 contains no FLAC audio track".to_string(),
    ))
}

/// Decode the first `alac` audio track from an ISO BMFF MP4/M4A file into
/// extended 16/24-bit, mono/stereo, 8000..=192000 Hz ALAC audio.
///
/// The `alac` sample entry must contain exactly one version-0 `alac` FullBox
/// carrying the 24-byte `ALACSpecificConfig` magic cookie; `channelcount` and
/// `samplesize` must match the cookie, and for cookie sample rates at or
/// below 65535 Hz the 16.16 sample-entry rate must match too (above 65535 Hz
/// the cookie is authoritative). Each MP4 sample must be exactly one ALAC
/// frame; samples are decoded by the bounded ALAC decoder, and `stsz`/`stsc`/
/// `stco` ranges must stay inside the file. Malformed input returns `Decode`,
/// unsupported profiles/versions/encrypted entries/limits return
/// `Unsupported`, and an MP4/M4A without an `alac` track returns
/// `Unsupported`.
pub fn decode_alac_m4a_extended(bytes: &[u8]) -> Result<AlacAudio, CodecError> {
    decode_alac_mp4_inner(bytes)
}

/// Decode the first `alac` audio track from an ISO BMFF MP4 (or M4A) file into
/// extended ALAC audio; identical mapping to [`decode_alac_m4a_extended`].
pub fn decode_alac_mp4_extended(bytes: &[u8]) -> Result<AlacAudio, CodecError> {
    decode_alac_mp4_inner(bytes)
}

/// Decode the first `alac` audio track from an ALAC-in-M4A/MP4 file into the
/// legacy PCM16 mono/stereo 8-96 kHz wrapper buffer.
pub fn decode_alac_m4a(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    crate::alac::wrapper_audio_from_extended(decode_alac_mp4_inner(bytes)?)
}

/// Decode the first `alac` audio track from an ALAC-in-MP4/M4A file into the
/// legacy PCM16 mono/stereo 8-96 kHz wrapper buffer.
pub fn decode_alac_mp4(bytes: &[u8]) -> Result<AudioBuffer, CodecError> {
    crate::alac::wrapper_audio_from_extended(decode_alac_mp4_inner(bytes)?)
}

fn decode_alac_mp4_inner(bytes: &[u8]) -> Result<AlacAudio, CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    if child_box(bytes, moov, b"mvex")?.is_some() {
        return Err(CodecError::Unsupported(
            "fragmented MP4 (mvex) is not supported".to_string(),
        ));
    }
    box_timescale(bytes, moov, b"mvhd", "moov")?;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        let mdia = required_child(bytes, trak, b"mdia", "trak")?;
        let handler = probe_handler(bytes, mdia)?;
        if &handler != b"soun" {
            continue;
        }
        let minf = required_child(bytes, mdia, b"minf", "mdia")?;
        let stbl = required_child(bytes, minf, b"stbl", "minf")?;
        let (entry_start, entry_end, entry_type) = probe_sample_entry(bytes, stbl)?;
        if &entry_type != b"alac" {
            continue;
        }
        let ranges = sample_ranges(bytes, stbl)?;
        return decode_alac_audio_track(bytes, entry_start, entry_end, &ranges);
    }
    Err(CodecError::Unsupported(
        "MP4 contains no ALAC audio track".to_string(),
    ))
}

fn decode_mp4_inner(
    bytes: &[u8],
    allow_h264: bool,
) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    if bytes.len() < 8 || &bytes[4..8] != b"ftyp" {
        return Err(CodecError::Decode("not an MP4 stream".to_string()));
    }
    let top = child_boxes(bytes, 0, bytes.len())?;
    let moov = top
        .iter()
        .copied()
        .find(|item| &item.key == b"moov")
        .ok_or_else(|| CodecError::Decode("MP4 has no moov box".to_string()))?;
    if child_box(bytes, moov, b"mvex")?.is_some() {
        return Err(CodecError::Unsupported(
            "fragmented MP4 (mvex) is not supported".to_string(),
        ));
    }
    let movie_timescale = box_timescale(bytes, moov, b"mvhd", "moov")?;
    let mut frames = Vec::new();
    let mut audio = None;
    for trak in child_boxes(bytes, moov.body_start, moov.body_end)? {
        if &trak.key != b"trak" {
            continue;
        }
        parse_track(
            bytes,
            trak,
            allow_h264,
            movie_timescale,
            &mut frames,
            &mut audio,
        )?;
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "MP4 contains no supported video frames".to_string(),
        ));
    }
    Ok((frames, audio))
}

fn box_timescale(
    bytes: &[u8],
    parent: BoxRef,
    kind: &[u8; 4],
    context: &str,
) -> Result<u32, CodecError> {
    let header = required_child(bytes, parent, kind, context)?;
    let version = *bytes
        .get(header.body_start)
        .ok_or_else(|| CodecError::Decode(format!("short MP4 {context} timescale box")))?;
    let payload_offset = match version {
        0 => 12usize,
        1 => 20usize,
        _ => {
            return Err(CodecError::Decode(format!(
                "unsupported MP4 {context} timescale box version {version}"
            )));
        }
    };
    let offset = header
        .body_start
        .checked_add(payload_offset)
        .ok_or_else(|| CodecError::Decode("MP4 timescale offset overflows".to_string()))?;
    let timescale = be_u32(bytes, offset)?;
    if timescale == 0 {
        return Err(CodecError::Decode(
            "MP4 timescale must be greater than zero".to_string(),
        ));
    }
    Ok(timescale)
}

fn edit_list_times(
    bytes: &[u8],
    trak: BoxRef,
) -> Result<Option<(u64, u64)>, CodecError> {
    let Some(edts) = child_box(bytes, trak, b"edts")? else {
        return Ok(None);
    };
    let Some(elst) = child_box(bytes, edts, b"elst")? else {
        return Ok(None);
    };
    let version = *bytes
        .get(elst.body_start)
        .ok_or_else(|| CodecError::Decode("short MP4 elst".to_string()))?;
    let count_offset = elst
        .body_start
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("MP4 elst offset overflows".to_string()))?;
    let count = be_u32(bytes, count_offset)? as usize;
    if count == 0 {
        return Ok(None);
    }
    let entry_size = match version {
        0 => 12usize,
        1 => 20usize,
        _ => {
            return Err(CodecError::Decode(format!(
                "unsupported MP4 elst version {version}"
            )));
        }
    };
    let mut offset = elst
        .body_start
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("MP4 elst offset overflows".to_string()))?;
    for _ in 0..count.min(1024) {
        let end = offset
            .checked_add(entry_size)
            .ok_or_else(|| CodecError::Decode("MP4 elst entry overflows".to_string()))?;
        if end > elst.body_end {
            return Err(CodecError::Decode("truncated MP4 elst entry".to_string()));
        }
        let (segment_duration, media_time) = if version == 1 {
            (
                be_u64(bytes, offset)?,
                be_u64(
                    bytes,
                    offset
                        .checked_add(8)
                        .ok_or_else(|| CodecError::Decode("MP4 elst offset overflows".to_string()))?,
                )? as i64,
            )
        } else {
            (
                u64::from(be_u32(bytes, offset)?),
                i64::from(be_u32(bytes, offset + 4)? as i32),
            )
        };
        offset = end;
        if media_time >= 0 {
            return Ok(Some((media_time as u64, segment_duration)));
        }
    }
    Ok(None)
}

fn parse_track(
    bytes: &[u8],
    trak: BoxRef,
    allow_h264: bool,
    movie_timescale: u32,
    frames: &mut Vec<Frame>,
    audio: &mut Option<AudioBuffer>,
) -> Result<(), CodecError> {
    let mdia = required_child(bytes, trak, b"mdia", "trak")?;
    let hdlr = required_child(bytes, mdia, b"hdlr", "mdia")?;
    let handler_start = hdlr
        .body_start
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("short MP4 hdlr".to_string()))?;
    let handler_end = handler_start
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("short MP4 hdlr".to_string()))?;
    if handler_end > hdlr.body_end {
        return Err(CodecError::Decode("short MP4 hdlr".to_string()));
    }
    let handler = bytes
        .get(handler_start..handler_end)
        .ok_or_else(|| CodecError::Decode("short MP4 hdlr".to_string()))?;
    let minf = required_child(bytes, mdia, b"minf", "mdia")?;
    let stbl = required_child(bytes, minf, b"stbl", "minf")?;
    let stsd = required_child(bytes, stbl, b"stsd", "stbl")?;
    let entry_count = be_u32(bytes, stsd.body_start + 4)?;
    if entry_count == 0 {
        return Err(CodecError::Decode("MP4 stsd has no entries".to_string()));
    }
    let entry_start = stsd
        .body_start
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("truncated MP4 sample entry".to_string()))?;
    let entry_size = be_u32(bytes, entry_start)? as usize;
    if entry_size < 8 {
        return Err(CodecError::Decode("invalid MP4 sample entry size".to_string()));
    }
    let entry_end = entry_start
        .checked_add(entry_size)
        .ok_or_else(|| CodecError::Decode("MP4 sample entry size overflows".to_string()))?;
    if entry_end > stsd.body_end {
        return Err(CodecError::Decode(
            "MP4 sample entry outside stsd".to_string(),
        ));
    }
    let entry_type = bytes
        .get(entry_start + 4..entry_start + 8)
        .ok_or_else(|| CodecError::Decode("truncated MP4 sample entry".to_string()))?;
    let ranges = sample_ranges(bytes, stbl)?;
    if handler == b"vide" && entry_type == b"mjpg" {
        if ranges.len() > 100_000 {
            return Err(CodecError::Unsupported(
                "MP4 has more than 100000 frames".to_string(),
            ));
        }
        let mut total = 0u64;
        for (offset, size) in ranges {
            let sample = sample_slice(bytes, offset, size, "sample")?;
            let frame = crate::avi::decode_jpeg(sample)?;
            total = total.saturating_add(frame.rgba().len() as u64);
            if total > MAX_NATIVE_DECODED_BYTES {
                return Err(CodecError::Unsupported(
                    "decoded MP4 exceeds the native size budget".to_string(),
                ));
            }
            frames.push(frame);
        }
    } else if handler == b"vide" && entry_type == b"avc1" {
        if !allow_h264 {
            return Err(CodecError::Unsupported(
                "MP4 H.264 video requires the native MP4 decoder".to_string(),
            ));
        }
        let header_end = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("MP4 avc1 sample entry overflows".to_string()))?;
        if header_end > entry_end {
            return Err(CodecError::Decode("short MP4 avc1 sample entry".to_string()));
        }
        let width = u16::from_be_bytes(
            bytes[entry_start + 32..entry_start + 34]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 avc1 width".to_string()))?,
        );
        let height = u16::from_be_bytes(
            bytes[entry_start + 34..entry_start + 36]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 avc1 height".to_string()))?,
        );
        if width == 0 || height == 0 {
            return Err(CodecError::Decode(
                "MP4 avc1 dimensions must be positive".to_string(),
            ));
        }
        let children_start = entry_start
            .checked_add(86)
            .ok_or_else(|| CodecError::Decode("MP4 avc1 sample entry overflows".to_string()))?;
        if children_start > entry_end {
            return Err(CodecError::Decode("short MP4 avc1 sample entry".to_string()));
        }
        let avcc = child_boxes(bytes, children_start, entry_end)?
            .into_iter()
            .find(|item| &item.key == b"avcC")
            .ok_or_else(|| CodecError::Decode("MP4 avc1 is missing avcC".to_string()))?;
        let avcc_payload = bytes
            .get(avcc.body_start..avcc.body_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 avcC".to_string()))?;
        let config = crate::h264::parse_avc_config(avcc_payload)?;
        if ranges.len() > 100_000 {
            return Err(CodecError::Unsupported(
                "MP4 has more than 100000 frames".to_string(),
            ));
        }
        let mut annex_b = Vec::new();
        for sps in &config.sps {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(sps);
        }
        for pps in &config.pps {
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(pps);
        }
        for (offset, size) in ranges {
            let sample = sample_slice(bytes, offset, size, "H.264 sample")?;
            if annex_b.len() as u64 + sample.len() as u64 > MAX_MP4_BITSTREAM_BYTES {
                return Err(CodecError::Unsupported(
                    "MP4 H.264 bitstream exceeds the native size budget".to_string(),
                ));
            }
            crate::h264::avcc_sample_to_annex_b(sample, config.length_size, &mut annex_b)?;
        }
        let decoded = crate::h264::decode_stream_to_frames(
            &annex_b,
            u32::from(width),
            u32::from(height),
        )?;
        frames.extend(decoded);
    } else if handler == b"vide" && (entry_type == b"hvc1" || entry_type == b"hev1") {
        if !allow_h264 {
            return Err(CodecError::Unsupported(
                "MP4 HEVC video requires the native MP4 decoder".to_string(),
            ));
        }
        let header_end = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("MP4 HEVC sample entry overflows".to_string()))?;
        if header_end > entry_end {
            return Err(CodecError::Decode(
                "short MP4 HEVC sample entry".to_string(),
            ));
        }
        let width = u16::from_be_bytes(
            bytes[entry_start + 32..entry_start + 34]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 HEVC width".to_string()))?,
        );
        let height = u16::from_be_bytes(
            bytes[entry_start + 34..entry_start + 36]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 HEVC height".to_string()))?,
        );
        if width == 0 || height == 0 {
            return Err(CodecError::Decode(
                "MP4 HEVC dimensions must be positive".to_string(),
            ));
        }
        let parsed = hevc_hvcc_config(
            bytes,
            entry_start,
            entry_end,
            entry_type,
            u32::from(width),
            u32::from(height),
        )?;
        if ranges.len() > crate::hevc::MAX_HEVC_FRAMES {
            return Err(CodecError::Unsupported(
                "MP4 has more than 100000 frames".to_string(),
            ));
        }
        let sample_count = ranges.len();
        if sample_count == 0 {
            return Err(CodecError::Decode(
                "MP4 HEVC track has no samples".to_string(),
            ));
        }
        let mut annex_b = Vec::new();
        for (_, nal) in &parsed.nals {
            if (annex_b.len() as u64)
                .saturating_add(4)
                .saturating_add(nal.len() as u64)
                > MAX_MP4_BITSTREAM_BYTES
            {
                return Err(CodecError::Unsupported(
                    "MP4 HEVC bitstream exceeds the native size budget".to_string(),
                ));
            }
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(nal);
        }
        for (offset, size) in ranges {
            let sample = sample_slice(bytes, offset, size, "HEVC sample")?;
            if annex_b.len() as u64 + sample.len() as u64 > MAX_MP4_BITSTREAM_BYTES {
                return Err(CodecError::Unsupported(
                    "MP4 HEVC bitstream exceeds the native size budget".to_string(),
                ));
            }
            crate::hevc::hvcc_sample_to_annex_b(
                sample,
                parsed.config.length_size,
                &mut annex_b,
            )?;
        }
        let decoded = crate::hevc::decode_hevc_annexb(&annex_b)?;
        if decoded.len() != sample_count {
            return Err(CodecError::Decode(format!(
                "MP4 HEVC decoded {} picture(s) from {sample_count} sample(s)",
                decoded.len()
            )));
        }
        frames.extend(decoded);
    } else if handler == b"vide" && entry_type == b"av01" {
        if !allow_h264 {
            return Err(CodecError::Unsupported(
                "MP4 AV1 video requires the native MP4 decoder".to_string(),
            ));
        }
        let header_end = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("MP4 AV1 sample entry overflows".to_string()))?;
        if header_end > entry_end {
            return Err(CodecError::Decode(
                "short MP4 AV1 sample entry".to_string(),
            ));
        }
        let width = u16::from_be_bytes(
            bytes[entry_start + 32..entry_start + 34]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 AV1 width".to_string()))?,
        );
        let height = u16::from_be_bytes(
            bytes[entry_start + 34..entry_start + 36]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated MP4 AV1 height".to_string()))?,
        );
        if width == 0 || height == 0 {
            return Err(CodecError::Decode(
                "MP4 AV1 dimensions must be positive".to_string(),
            ));
        }
        let parsed = av1_mp4_config(
            bytes,
            entry_start,
            entry_end,
            u32::from(width),
            u32::from(height),
        )?;
        if ranges.len() > crate::ivf::MAX_FRAMES {
            return Err(CodecError::Unsupported(
                "MP4 has more than 100000 frames".to_string(),
            ));
        }
        if ranges.is_empty() {
            return Err(CodecError::Decode(
                "MP4 AV1 track has no samples".to_string(),
            ));
        }
        let sample_count = ranges.len();
        let mut total_bitstream_bytes = 0u64;
        let mut first_has_sequence_header = false;
        let mut sample_slices: Vec<&[u8]> = Vec::with_capacity(sample_count);
        for (index, (offset, size)) in ranges.iter().enumerate() {
            let sample = sample_slice(bytes, *offset, *size, "AV1 sample")?;
            if sample.is_empty() {
                return Err(CodecError::Decode(
                    "MP4 AV1 track has an empty sample".to_string(),
                ));
            }
            total_bitstream_bytes = total_bitstream_bytes
                .checked_add(sample.len() as u64)
                .ok_or_else(|| {
                    CodecError::Unsupported("MP4 AV1 bitstream size overflows".to_string())
                })?;
            if total_bitstream_bytes > MAX_MP4_BITSTREAM_BYTES {
                return Err(CodecError::Unsupported(
                    "MP4 AV1 bitstream exceeds the native size budget".to_string(),
                ));
            }
            let obu = crate::av1::inspect_obu_stream(sample)?;
            if obu.sequence_header_count > 1 {
                return Err(CodecError::Decode(
                    "MP4 AV1 sample contains multiple sequence headers".to_string(),
                ));
            }
            if let Some(sequence_payload) = obu.sequence_header {
                let sequence =
                    crate::av1::parse_sequence_header(sequence_payload).ok_or_else(|| {
                        CodecError::Decode(
                            "MP4 AV1 sample contains an invalid AV1 sequence header".to_string(),
                        )
                    })?;
                validate_av1_sequence_header(
                    &sequence,
                    &parsed.config,
                    u32::from(width),
                    u32::from(height),
                )?;
                if index == 0 {
                    first_has_sequence_header = true;
                }
            }
            sample_slices.push(sample);
        }
        let config_obus_present = !parsed.config.config_obus.is_empty();
        if config_obus_present {
            total_bitstream_bytes = total_bitstream_bytes
                .checked_add(parsed.config.config_obus.len() as u64)
                .ok_or_else(|| {
                    CodecError::Unsupported("MP4 AV1 bitstream size overflows".to_string())
                })?;
            if total_bitstream_bytes > MAX_MP4_BITSTREAM_BYTES {
                return Err(CodecError::Unsupported(
                    "MP4 AV1 bitstream exceeds the native size budget".to_string(),
                ));
            }
        }
        if !parsed.has_sequence_header && !first_has_sequence_header {
            return Err(CodecError::Decode(
                "MP4 AV1 track has no sequence header in av1C configOBUs or the first sample"
                    .to_string(),
            ));
        }
        let mut first_with_config = Vec::new();
        if config_obus_present && !first_has_sequence_header {
            first_with_config.reserve(
                parsed.config.config_obus.len() + sample_slices[0].len(),
            );
            first_with_config.extend_from_slice(&parsed.config.config_obus);
            first_with_config.extend_from_slice(sample_slices[0]);
            sample_slices[0] = first_with_config.as_slice();
        }
        let decoded = crate::av1::decode_av1_packets(
            &sample_slices,
            u32::from(width),
            u32::from(height),
        )?;
        if decoded.len() != sample_count {
            return Err(CodecError::Decode(format!(
                "MP4 AV1 decoded {} picture(s) from {sample_count} sample(s)",
                decoded.len()
            )));
        }
        frames.extend(decoded);
    } else if handler == b"vide" {
        return Err(CodecError::Unsupported(format!(
            "MP4 video sample entry '{}' is not supported; native decoding supports MJPEG, H.264, HEVC, and AV1",
            String::from_utf8_lossy(entry_type)
        )));
    } else if handler == b"soun" {
        if let Some(decoded) = decode_audio_track(
            bytes,
            trak,
            mdia,
            movie_timescale,
            entry_start,
            entry_end,
            entry_type,
            &ranges,
            allow_h264,
        )? {
            *audio = Some(decoded);
        }
    }
    Ok(())
}

fn decode_audio_track(
    bytes: &[u8],
    trak: BoxRef,
    mdia: BoxRef,
    movie_timescale: u32,
    entry_start: usize,
    entry_end: usize,
    entry_type: &[u8],
    ranges: &[(usize, usize)],
    allow_aac: bool,
) -> Result<Option<AudioBuffer>, CodecError> {
    if entry_type == b"fLaC" {
        if !allow_aac {
            return Err(CodecError::Unsupported(
                "MP4 FLAC audio requires the native MP4 decoder".to_string(),
            ));
        }
        let extended = decode_flac_audio_track(bytes, entry_start, entry_end, ranges)?;
        return Ok(Some(crate::flac::wrapper_audio_from_extended(extended)?));
    }
    if entry_type == b"alac" {
        if !allow_aac {
            return Err(CodecError::Unsupported(
                "MP4 ALAC audio requires the native MP4 decoder".to_string(),
            ));
        }
        let extended = decode_alac_audio_track(bytes, entry_start, entry_end, ranges)?;
        return Ok(Some(crate::alac::wrapper_audio_from_extended(extended)?));
    }
    if entry_type == b"Opus" {
        if !allow_aac {
            return Err(CodecError::Unsupported(
                "MP4 Opus audio requires the native MP4 decoder".to_string(),
            ));
        }
        return Ok(Some(decode_opus_audio_track(
            bytes, mdia, entry_start, entry_end, ranges,
        )?));
    }
    if entry_type == b"sowt" {
        let audio_end = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("short sowt sample entry".to_string()))?;
        if audio_end > entry_end {
            return Err(CodecError::Decode("short sowt sample entry".to_string()));
        }
        let channels = u16::from_be_bytes(
            bytes[entry_start + 24..entry_start + 26]
                .try_into()
                .map_err(|_| CodecError::Decode("truncated audio channels".to_string()))?,
        );
        let sample_rate = be_u32(bytes, entry_start + 32)? >> 16;
        let mut pcm = Vec::new();
        for &(offset, size) in ranges {
            let sample = sample_slice(bytes, offset, size, "audio sample")?;
            if pcm.len() as u64 + sample.len() as u64 > MAX_MP4_DECODED_AUDIO_BYTES {
                return Err(CodecError::Unsupported(
                    "decoded MP4 audio exceeds the native size budget".to_string(),
                ));
            }
            pcm.extend_from_slice(sample);
        }
        if pcm.len() % 2 != 0 {
            return Err(CodecError::Decode("odd MP4 PCM sample size".to_string()));
        }
        let samples: Vec<i16> = pcm
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return Ok(Some(AudioBuffer::new(sample_rate, channels, samples)?));
    }
    if entry_type == b"mp4a" {
        if !allow_aac {
            return Err(CodecError::Unsupported(
                "MP4 AAC audio requires the native MP4 decoder".to_string(),
            ));
        }
        let header_end = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("MP4 mp4a sample entry overflows".to_string()))?;
        if header_end > entry_end {
            return Err(CodecError::Decode("short MP4 mp4a sample entry".to_string()));
        }
        let entry_sample_rate = be_u32(bytes, entry_start + 32)? >> 16;
        let children_start = entry_start
            .checked_add(36)
            .ok_or_else(|| CodecError::Decode("MP4 mp4a sample entry overflows".to_string()))?;
        let esds = child_boxes(bytes, children_start, entry_end)?
            .into_iter()
            .find(|item| &item.key == b"esds")
            .ok_or_else(|| CodecError::Decode("MP4 mp4a is missing esds".to_string()))?;
        let descriptor_start = esds
            .body_start
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("short MP4 esds".to_string()))?;
        if descriptor_start > esds.body_end {
            return Err(CodecError::Decode("short MP4 esds".to_string()));
        }
        let esds_payload = bytes
            .get(descriptor_start..esds.body_end)
            .ok_or_else(|| CodecError::Decode("truncated MP4 esds".to_string()))?;
        let audio_specific_config =
            crate::aac::parse_esds_audio_specific_config(esds_payload)?;
        let config = crate::aac::parse_aac_config(&audio_specific_config)?;
        let media_timescale = box_timescale(bytes, mdia, b"mdhd", "mdia")?;
        let output_rate = if config.is_he_aac() {
            config.output_sample_rate
        } else if entry_sample_rate == 0 {
            config.core_sample_rate
        } else {
            entry_sample_rate
        };
        if output_rate == 0 {
            return Err(CodecError::Decode(
                "MP4 AAC sample rate must be greater than zero".to_string(),
            ));
        }
        let edit = edit_list_times(bytes, trak)?;
        let skip_samples = edit.map_or(0usize, |(media_time, _)| {
            let scaled = (u128::from(media_time) * u128::from(output_rate)
                + u128::from(media_timescale) / 2)
                / u128::from(media_timescale);
            usize::try_from(scaled).unwrap_or(usize::MAX)
        });
        let trim_samples = edit.and_then(|(_, segment_duration)| {
            if segment_duration == 0 {
                return None;
            }
            let scaled = (u128::from(segment_duration) * u128::from(output_rate)
                + u128::from(movie_timescale) / 2)
                / u128::from(movie_timescale);
            Some(usize::try_from(scaled).unwrap_or(usize::MAX))
        });
        let mut sample_refs = Vec::with_capacity(ranges.len());
        for &(offset, size) in ranges {
            sample_refs.push(sample_slice(bytes, offset, size, "AAC sample")?);
        }
        let decoded = crate::aac::decode_aac_samples(
            &sample_refs[..],
            &audio_specific_config,
            skip_samples,
            trim_samples,
        )?;
        return Ok(Some(decoded));
    }
    Ok(None)
}

const MAX_MP4_BITSTREAM_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_MP4_DECODED_AUDIO_BYTES: u64 = 1024 * 1024 * 1024;

fn checked_table_end(start: usize, count: usize, width: usize) -> Option<usize> {
    count
        .checked_mul(width)
        .and_then(|bytes| start.checked_add(bytes))
}

fn sample_ranges(bytes: &[u8], stbl: BoxRef) -> Result<Vec<(usize, usize)>, CodecError> {
    let stsz = required_child(bytes, stbl, b"stsz", "stbl")?;
    let sample_size = be_u32(bytes, stsz.body_start + 4)? as usize;
    let sample_count = be_u32(bytes, stsz.body_start + 8)? as usize;
    if sample_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 samples".to_string(),
        ));
    }
    let sizes: Vec<usize> = if sample_size != 0 {
        vec![sample_size; sample_count]
    } else {
        let table = stsz
            .body_start
            .checked_add(12)
            .ok_or_else(|| CodecError::Decode("truncated MP4 stsz table".to_string()))?;
        let table_end = checked_table_end(table, sample_count, 4)
            .ok_or_else(|| CodecError::Decode("truncated MP4 stsz table".to_string()))?;
        if table_end > stsz.body_end {
            return Err(CodecError::Decode("truncated MP4 stsz table".to_string()));
        }
        (0..sample_count)
            .map(|index| be_u32(bytes, table + index * 4).map(|value| value as usize))
            .collect::<Result<Vec<_>, _>>()?
    };
    let stco = child_box(bytes, stbl, b"stco")?;
    let stco64 = child_box(bytes, stbl, b"co64")?;
    let offsets: Vec<u64> = if let Some(stco) = stco {
        let count = be_u32(bytes, stco.body_start + 4)? as usize;
        if count > 1_000_000 {
            return Err(CodecError::Unsupported(
                "MP4 has more than 1000000 chunks".to_string(),
            ));
        }
        let table = stco
            .body_start
            .checked_add(8)
            .ok_or_else(|| CodecError::Decode("truncated MP4 stco table".to_string()))?;
        let table_end = checked_table_end(table, count, 4)
            .ok_or_else(|| CodecError::Decode("truncated MP4 stco table".to_string()))?;
        if table_end > stco.body_end {
            return Err(CodecError::Decode("truncated MP4 stco table".to_string()));
        }
        (0..count)
            .map(|index| be_u32(bytes, table + index * 4).map(u64::from))
            .collect::<Result<Vec<_>, _>>()?
    } else if let Some(stco64) = stco64 {
        let count = be_u32(bytes, stco64.body_start + 4)? as usize;
        if count > 1_000_000 {
            return Err(CodecError::Unsupported(
                "MP4 has more than 1000000 chunks".to_string(),
            ));
        }
        let table = stco64
            .body_start
            .checked_add(8)
            .ok_or_else(|| CodecError::Decode("truncated MP4 co64 table".to_string()))?;
        let table_end = checked_table_end(table, count, 8)
            .ok_or_else(|| CodecError::Decode("truncated MP4 co64 table".to_string()))?;
        if table_end > stco64.body_end {
            return Err(CodecError::Decode("truncated MP4 co64 table".to_string()));
        }
        (0..count)
            .map(|index| {
                let start = table + index * 8;
                let end = start
                    .checked_add(8)
                    .ok_or_else(|| CodecError::Decode("truncated co64 entry".to_string()))?;
                bytes
                    .get(start..end)
                    .and_then(|slice| slice.try_into().ok())
                    .map(u64::from_be_bytes)
                    .ok_or_else(|| CodecError::Decode("truncated co64 entry".to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        return Err(CodecError::Decode("MP4 has no chunk offset table".to_string()));
    };
    let stsc = required_child(bytes, stbl, b"stsc", "stbl")?;
    let entry_count = be_u32(bytes, stsc.body_start + 4)? as usize;
    if entry_count > 1_000_000 {
        return Err(CodecError::Unsupported(
            "MP4 has more than 1000000 sample-to-chunk entries".to_string(),
        ));
    }
    let table = stsc
        .body_start
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode("truncated MP4 stsc table".to_string()))?;
    let table_end = checked_table_end(table, entry_count, 12)
        .ok_or_else(|| CodecError::Decode("truncated MP4 stsc table".to_string()))?;
    if table_end > stsc.body_end {
        return Err(CodecError::Decode("truncated MP4 stsc table".to_string()));
    }
    let mut stsc_entries = Vec::with_capacity(entry_count);
    for index in 0..entry_count {
        let base = table + index * 12;
        stsc_entries.push((
            be_u32(bytes, base)? as usize,
            be_u32(bytes, base + 4)? as usize,
        ));
    }
    let mut ranges = Vec::with_capacity(sample_count);
    let mut sample_index = 0usize;
    for (chunk_index, chunk_offset) in offsets.iter().enumerate() {
        if sample_index >= sizes.len() {
            break;
        }
        let first_chunk = chunk_index + 1;
        let samples_per_chunk = stsc_entries
            .iter()
            .rev()
            .find(|(start, _)| *start <= first_chunk)
            .map_or(1, |(_, count)| *count);
        let mut offset = *chunk_offset;
        for _ in 0..samples_per_chunk {
            if sample_index >= sizes.len() {
                break;
            }
            let size = sizes[sample_index];
            let offset_usize = usize::try_from(offset)
                .map_err(|_| CodecError::Decode("MP4 offset overflows".to_string()))?;
            ranges.push((offset_usize, size));
            offset = offset
                .checked_add(size as u64)
                .ok_or_else(|| CodecError::Decode("MP4 sample offset overflows".to_string()))?;
            sample_index += 1;
        }
    }
    if sample_index != sizes.len() {
        return Err(CodecError::Decode(
            "MP4 chunk tables do not cover every sample".to_string(),
        ));
    }
    Ok(ranges)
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
    fn mp4_round_trips_frames_and_audio() {
        let first = Frame::new(16, 16, vec![255; 16 * 16 * 4]).unwrap();
        let second = Frame::black(16, 16).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes = encode_mjpeg_mp4(&[first, second], 30, 1, 80, Some(&audio)).unwrap();
        let (frames, decoded_audio) = super::decode_mjpeg_mp4(&bytes).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].width(), frames[0].height()), (16, 16));
        assert_eq!(decoded_audio.unwrap(), audio);
    }

    #[test]
    fn mp4_rejects_truncated_and_corrupted_streams() {
        let frame = Frame::black(8, 8).unwrap();
        let bytes = encode_mjpeg_mp4(&[frame], 30, 1, 80, None).unwrap();
        assert!(super::decode_mjpeg_mp4(&bytes[..bytes.len() - 1]).is_err());
        let mut corrupted = bytes.clone();
        corrupted[0..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(super::decode_mjpeg_mp4(&corrupted).is_err());
    }

    #[test]
    fn mp4_rejects_empty_frames() {
        assert!(encode_mjpeg_mp4(&[], 30, 1, 80, None).is_err());
    }

    #[test]
    fn h264_mp4_round_trips_audio_and_is_deterministic() {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..16usize {
            for x in 0..16usize {
                let index = (y * 16 + x) * 4;
                pixels[index] = (x * 16) as u8;
                pixels[index + 1] = (y * 16) as u8;
                pixels[index + 2] = 128;
                pixels[index + 3] = 255;
            }
        }
        let first = Frame::new(16, 16, pixels).unwrap();
        let second = Frame::black(16, 16).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes =
            super::encode_h264_mp4(&[first.clone(), second.clone()], 30, 1, 80, Some(&audio))
                .unwrap();
        let repeated =
            super::encode_h264_mp4(&[first, second], 30, 1, 80, Some(&audio)).unwrap();
        assert_eq!(bytes, repeated, "H.264 MP4 output must be deterministic");
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"avc1"));
        assert!(bytes.windows(4).any(|window| window == b"avcC"));
        assert!(bytes.windows(4).any(|window| window == b"sowt"));
        let (frames, decoded_audio) = super::decode_native_mp4(&bytes).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].width(), frames[0].height()), (16, 16));
        assert_eq!(decoded_audio.unwrap(), audio);
        assert!(super::decode_mjpeg_mp4(&bytes).is_err());
    }


    #[test]
    fn h264_aac_mp4_round_trips_audio_and_is_deterministic() {
        let first = Frame::black(16, 16).unwrap();
        let second = Frame::black(16, 16).unwrap();
        let mut samples = Vec::new();
        for index in 0..4096usize {
            let phase = (index as f32 * 440.0 / 8000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 16000.0).round() as i16);
        }
        let audio = AudioBuffer::new(8_000, 1, samples).unwrap();
        let bytes = super::encode_h264_aac_mp4(
            &[first.clone(), second.clone()],
            30,
            1,
            80,
            &audio,
        )
        .unwrap();
        let repeated =
            super::encode_h264_aac_mp4(&[first, second], 30, 1, 80, &audio).unwrap();
        assert_eq!(bytes, repeated, "H.264/AAC MP4 output must be deterministic");
        assert!(bytes.windows(4).any(|window| window == b"avc1"));
        assert!(bytes.windows(4).any(|window| window == b"mp4a"));
        assert!(bytes.windows(4).any(|window| window == b"esds"));
        assert!(bytes.windows(4).any(|window| window == b"elst"));
        let (frames, decoded_audio) = super::decode_native_mp4(&bytes).unwrap();
        assert_eq!(frames.len(), 2);
        let decoded_audio = decoded_audio.unwrap();
        assert_eq!(decoded_audio.sample_rate(), 8_000);
        assert_eq!(decoded_audio.channels(), 1);
        assert_eq!(decoded_audio.samples().len(), 4096);
        assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));
        assert!(super::decode_mjpeg_mp4(&bytes).is_err());
    }

    #[test]
    fn h264_mp4_round_trips_odd_frame_dimensions() {
        let frame = Frame::black(7, 5).unwrap();
        let bytes = super::encode_h264_mp4(&[frame], 30, 1, 60, None).unwrap();
        let (frames, audio) = super::decode_native_mp4(&bytes).unwrap();
        assert!(audio.is_none());
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].width(), frames[0].height()), (7, 5));
    }

    #[test]
    fn hevc_mp4_round_trips_frames_and_is_deterministic() {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..16usize {
            for x in 0..16usize {
                let index = (y * 16 + x) * 4;
                pixels[index] = (x * 16) as u8;
                pixels[index + 1] = (y * 16) as u8;
                pixels[index + 2] = 128;
                pixels[index + 3] = 255;
            }
        }
        let first = Frame::new(16, 16, pixels.clone()).unwrap();
        let second = Frame::black(16, 16).unwrap();
        let bytes =
            super::encode_hevc_mp4(&[first.clone(), second.clone()], 30, 1, 80, None).unwrap();
        let repeated =
            super::encode_hevc_mp4(&[first, second], 30, 1, 80, None).unwrap();
        assert_eq!(bytes, repeated, "HEVC MP4 output must be deterministic");
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|window| window == b"hvc1"));
        assert!(bytes.windows(4).any(|window| window == b"hvcC"));
        assert!(bytes.windows(4).any(|window| window == b"mdat"));
        assert!(!bytes.windows(4).any(|window| window == b"avc1"));
        let info = crate::probe_media(&bytes).unwrap();
        assert_eq!(info.container, crate::ContainerFormat::Mp4);
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!((info.width, info.height), (Some(16), Some(16)));
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(2));
        assert_eq!(info.duration_ms, Some(66));
        assert!(info.has_video);
        assert!(!info.has_audio);
        let config = super::extract_hevc_mp4_config(&bytes).unwrap();
        assert_eq!(config.length_size, 4);
        assert_eq!(config.vps.len(), 1);
        assert_eq!(config.sps.len(), 1);
        assert_eq!(config.pps.len(), 1);
        assert!(!config.raw.is_empty());
        let (frames, decoded_audio) = crate::decode_native_mp4(&bytes).unwrap();
        assert!(decoded_audio.is_none());
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].width(), frames[0].height()), (16, 16));
        let diff_sum: u64 = frames[0]
            .rgba()
            .iter()
            .zip(&pixels)
            .map(|(left, right)| u64::from(left.abs_diff(*right)))
            .sum();
        let mean = diff_sum as f64 / pixels.len() as f64;
        assert!(mean < 30.0, "HEVC decode mean channel error {mean}");
        assert!(super::decode_mjpeg_mp4(&bytes).is_err());
    }

    #[test]
    fn hevc_mp4_round_trips_odd_dimensions_and_pcm_audio() {
        let frame = Frame::new(7, 5, vec![120u8; 7 * 5 * 4]).unwrap();
        let audio = AudioBuffer::new(8_000, 1, vec![0, 1, -1, 2]).unwrap();
        let bytes = super::encode_hevc_mp4(
            &[frame],
            30_000,
            1_001,
            60,
            Some(&audio),
        )
        .unwrap();
        assert!(bytes.windows(4).any(|window| window == b"sowt"));
        let info = crate::probe_media(&bytes).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!((info.width, info.height), (Some(7), Some(5)));
        assert_eq!(info.frame_rate, Some((30_000, 1_001)));
        assert_eq!(info.frame_count, Some(1));
        assert_eq!(info.audio_codec.as_deref(), Some("pcm"));
        assert_eq!(info.audio_sample_rate, Some(8_000));
        assert_eq!(info.audio_channels, Some(1));
        assert_eq!(info.audio_sample_frames, Some(4));
        let config = super::extract_hevc_mp4_config(&bytes).unwrap();
        let (sps_width, sps_height) =
            crate::hevc::validate_hevc_sps_nal(&config.sps[0]).unwrap();
        assert!(sps_width >= 7 && sps_height >= 5);
        let (frames, decoded_audio) = crate::decode_native_mp4(&bytes).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].width(), frames[0].height()), (7, 5));
        assert_eq!(decoded_audio.unwrap(), audio);
    }

    #[test]
    fn hevc_mp4_with_aac_and_heaac_audio_round_trips() {
        let frames = vec![Frame::black(16, 16).unwrap(), Frame::black(16, 16).unwrap()];
        let mut samples = Vec::new();
        for index in 0..4096usize {
            let phase = (index as f32 * 440.0 / 8000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 16000.0).round() as i16);
        }
        let audio = AudioBuffer::new(8_000, 1, samples).unwrap();
        let bytes =
            super::encode_hevc_aac_mp4(&frames, 30, 1, 80, &audio).unwrap();
        let repeated =
            super::encode_hevc_aac_mp4(&frames, 30, 1, 80, &audio).unwrap();
        assert_eq!(bytes, repeated, "HEVC/AAC MP4 output must be deterministic");
        assert!(bytes.windows(4).any(|window| window == b"hvc1"));
        assert!(bytes.windows(4).any(|window| window == b"hvcC"));
        assert!(bytes.windows(4).any(|window| window == b"mp4a"));
        assert!(bytes.windows(4).any(|window| window == b"esds"));
        let info = crate::probe_media(&bytes).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_profile.as_deref(), Some("aac_lc"));
        let (decoded_frames, decoded_audio) = crate::decode_native_mp4(&bytes).unwrap();
        assert_eq!(decoded_frames.len(), 2);
        assert_eq!(decoded_audio.unwrap().samples().len(), 4096);

        let mut tone = Vec::new();
        for index in 0..4800usize {
            let phase = (index as f32 * 440.0 / 48000.0 * std::f32::consts::TAU).sin();
            tone.push((phase * 12000.0).round() as i16);
        }
        let he_audio = AudioBuffer::new(48_000, 1, tone).unwrap();
        let he_bytes =
            super::encode_hevc_heaac_mp4(&frames, 30, 1, 80, &he_audio, 32).unwrap();
        assert!(he_bytes.windows(4).any(|window| window == b"hvc1"));
        assert!(he_bytes.windows(4).any(|window| window == b"mp4a"));
        let info = crate::probe_media(&he_bytes).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_profile.as_deref(), Some("heaac_v1"));
        let (decoded_frames, decoded_audio) =
            crate::decode_native_mp4(&he_bytes).unwrap();
        assert_eq!(decoded_frames.len(), 2);
        assert!(!decoded_audio.unwrap().samples().is_empty());
    }

    fn patch_heaac_asc_aot(bytes: &mut [u8], aot: u8) {
        fn descriptor(bytes: &[u8], pos: &mut usize) -> (u8, usize, usize) {
            let tag = bytes[*pos];
            *pos += 1;
            let mut length = 0usize;
            loop {
                let byte = bytes[*pos];
                *pos += 1;
                length = (length << 7) | usize::from(byte & 0x7f);
                if byte & 0x80 == 0 {
                    break;
                }
            }
            let start = *pos;
            let end = start + length;
            *pos = end;
            (tag, start, end)
        }

        let esds = bytes
            .windows(4)
            .position(|window| window == b"esds")
            .expect("esds box");
        // Skip the 4-byte box type and the full-box version/flags field.
        let mut pos = esds + 4 + 4;
        let (tag, es_start, es_end) = descriptor(bytes, &mut pos);
        assert_eq!(tag, 0x03, "esds must start with an ES descriptor");
        let flags = bytes[es_start + 2];
        let mut inner = es_start + 3;
        if flags & 0x80 != 0 {
            inner += 2;
        }
        if flags & 0x40 != 0 {
            let url_length = usize::from(bytes[inner]);
            inner += 1 + url_length;
        }
        if flags & 0x20 != 0 {
            inner += 2;
        }
        let mut asc = None;
        while inner < es_end {
            let (tag, start, end) = descriptor(bytes, &mut inner);
            if tag == 0x04 {
                let mut nested = start + 13;
                while nested < end {
                    let (nested_tag, nested_start, nested_end) = descriptor(bytes, &mut nested);
                    if nested_tag == 0x05 {
                        asc = Some((nested_start, nested_end - nested_start));
                    }
                }
            }
        }
        let (start, length) = asc.expect("AudioSpecificConfig descriptor");
        assert!(length >= 1);
        assert_eq!(bytes[start] >> 3, 5, "expected HE-AAC v1 AOT 5 ASC");
        bytes[start] = (aot << 3) | (bytes[start] & 0x07);
    }

    #[test]
    fn hevc_hvc1_heaac_v2_probe_reports_media_info() {
        let frames = vec![Frame::black(16, 16).unwrap(), Frame::black(16, 16).unwrap()];
        let mut samples = Vec::with_capacity(4800 * 2);
        for index in 0..4800usize {
            let time = index as f32 / 44_100.0;
            samples.push(
                ((std::f32::consts::TAU * 440.0 * time).sin() * 12_000.0).round() as i16,
            );
            samples.push(
                ((std::f32::consts::TAU * 660.0 * time).sin() * 12_000.0).round() as i16,
            );
        }
        let audio = AudioBuffer::new(44_100, 2, samples).unwrap();
        let mut bytes = super::encode_hevc_heaac_mp4(&frames, 30, 1, 80, &audio, 32).unwrap();
        assert!(bytes.windows(4).any(|window| window == b"hvc1"));
        assert!(bytes.windows(4).any(|window| window == b"mp4a"));
        assert!(bytes.windows(4).any(|window| window == b"esds"));
        patch_heaac_asc_aot(&mut bytes, 29);
        let info = crate::probe_media(&bytes)
            .expect("HEVC hvc1 + HE-AAC v2 MP4 probe must return MediaInfo");
        assert_eq!(info.container, crate::ContainerFormat::Mp4);
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_profile.as_deref(), Some("heaac_v2"));
        assert_eq!((info.width, info.height), (Some(16), Some(16)));
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(2));
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.audio_sample_rate, Some(44_100));
        assert_eq!(info.audio_channels, Some(2));
        assert!(info.duration_ms.is_some_and(|value| value > 0));
        assert!(info.audio_duration_ms.is_some_and(|value| value > 0));
    }

    #[test]
    fn hevc_mp4_rejects_malformed_boxes_samples_and_bounds() {
        let frame = Frame::black(16, 16).unwrap();
        let bytes = super::encode_hevc_mp4(&[frame], 30, 1, 60, None).unwrap();
        assert!(crate::probe_media(&bytes[..bytes.len() - 1]).is_err());
        assert!(crate::decode_native_mp4(&bytes[..bytes.len() - 1]).is_err());
        let hvcc_index = bytes.windows(4).position(|window| window == b"hvcC").unwrap();
        let payload = hvcc_index + 4;
        let mut corrupted = bytes.clone();
        corrupted[payload] = 2;
        assert_eq!(crate::probe_media(&corrupted).unwrap_err().code(), "decode");
        assert_eq!(
            crate::decode_native_mp4(&corrupted).unwrap_err().code(),
            "decode"
        );
        assert_eq!(
            super::extract_hevc_mp4_config(&corrupted).unwrap_err().code(),
            "decode"
        );
        let mut corrupted = bytes.clone();
        corrupted[payload + 21] = (corrupted[payload + 21] & !0x03) | 2;
        assert_eq!(crate::probe_media(&corrupted).unwrap_err().code(), "decode");
        let mut corrupted = bytes.clone();
        corrupted[payload + 22] = 255;
        assert!(crate::probe_media(&corrupted).is_err());
        let config = super::extract_hevc_mp4_config(&bytes).unwrap();
        let sps_array = 23 + 3 + 2 + config.vps[0].len();
        let mut corrupted = bytes.clone();
        corrupted[payload + sps_array] = 0x80 | 34;
        assert!(crate::probe_media(&corrupted).is_err());
        assert!(crate::decode_native_mp4(&corrupted).is_err());
        let mut corrupted = bytes.clone();
        let index = corrupted.windows(4).position(|window| window == b"hvcC").unwrap();
        corrupted[index..index + 4].copy_from_slice(b"hvcX");
        assert!(crate::probe_media(&corrupted).is_err());
        assert!(crate::decode_native_mp4(&corrupted).is_err());
        assert!(super::extract_hevc_mp4_config(&corrupted).is_err());
        let mdat_index = bytes.windows(4).position(|window| window == b"mdat").unwrap();
        let sample_start = mdat_index + 4;
        let mut corrupted = bytes.clone();
        corrupted[sample_start..sample_start + 4].copy_from_slice(&0u32.to_be_bytes());
        assert!(crate::decode_native_mp4(&corrupted).is_err());
        let mut corrupted = bytes.clone();
        corrupted[sample_start..sample_start + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(crate::decode_native_mp4(&corrupted).is_err());
        assert!(super::encode_hevc_mp4(&[], 30, 1, 60, None).is_err());
        let sample = Frame::black(8, 8).unwrap();
        assert_eq!(
            super::encode_hevc_mp4(&[sample.clone()], 0, 1, 60, None)
                .unwrap_err()
                .code(),
            "invalid_frame"
        );
        assert_eq!(
            super::encode_hevc_mp4(&[sample.clone()], 30, 0, 60, None)
                .unwrap_err()
                .code(),
            "invalid_frame"
        );
        assert_eq!(
            super::encode_hevc_mp4(&[sample], 30, 1, 0, None)
                .unwrap_err()
                .code(),
            "encode"
        );
        let mixed = vec![Frame::black(8, 8).unwrap(), Frame::black(8, 6).unwrap()];
        assert_eq!(
            super::encode_hevc_mp4(&mixed, 30, 1, 60, None)
                .unwrap_err()
                .code(),
            "invalid_frame"
        );
        let wide = Frame::black(16_385, 8).unwrap();
        assert_eq!(
            super::encode_hevc_mp4(&[wide], 30, 1, 60, None)
                .unwrap_err()
                .code(),
            "unsupported"
        );
    }

    fn split_sequence_header_obus(data: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut position = 0usize;
        let mut sequence = Vec::new();
        let mut rest = Vec::new();
        while position < data.len() {
            let start = position;
            let header = data[position];
            position += 1;
            let obu_type = (header >> 3) & 0x0F;
            let extension = (header >> 2) & 1;
            if extension != 0 {
                position += 1;
            }
            let has_size_field = (header >> 1) & 1;
            if has_size_field != 0 {
                let mut payload_len = 0usize;
                let mut shift = 0u32;
                loop {
                    let byte = data[position];
                    position += 1;
                    payload_len |= usize::from(byte & 0x7F) << shift;
                    if byte & 0x80 == 0 {
                        break;
                    }
                    shift += 7;
                }
                position += payload_len;
            } else {
                position = data.len();
            }
            if obu_type == 1 {
                sequence.extend_from_slice(&data[start..position]);
            } else {
                rest.extend_from_slice(&data[start..position]);
            }
        }
        (sequence, rest)
    }

    fn build_custom_av1_mp4(
        packets: &[Vec<u8>],
        fps_numerator: u32,
        fps_denominator: u32,
        width: u16,
        height: u16,
        children: &[(&[u8; 4], Vec<u8>)],
    ) -> Vec<u8> {
        let mut extra = Vec::new();
        for (kind, payload) in children {
            extra.extend_from_slice(&super::mp4_box(kind, payload));
        }
        let entry = super::video_sample_entry(width, height, b"av01", b"AV01", &extra);
        let mut stsd_payload = Vec::new();
        super::put_u32(&mut stsd_payload, 1);
        stsd_payload.extend_from_slice(&entry);
        let stsd = super::full_box(b"stsd", 0, 0, &stsd_payload);
        super::assemble_mp4(
            packets,
            fps_numerator,
            fps_denominator,
            &[],
            0,
            super::Mp4VideoBrand::IsoMp42,
            |duration, sizes, offsets| {
                super::build_video_trak(
                    packets.len(),
                    fps_numerator,
                    fps_denominator,
                    duration,
                    u32::from(width),
                    u32::from(height),
                    &stsd,
                    sizes,
                    offsets,
                    None,
                )
            },
            |_, _, _| Err(crate::CodecError::Encode("unexpected audio track".to_string())),
        )
        .unwrap()
    }

    fn av1_test_frames() -> Vec<Frame> {
        let mut frames = Vec::new();
        for phase in 0..3u8 {
            let mut rgba = Vec::new();
            for y in 0..9u32 {
                for x in 0..17u32 {
                    rgba.extend_from_slice(&[
                        (x * 14).wrapping_add(u32::from(phase) * 40) as u8,
                        (y * 26).wrapping_add(u32::from(phase) * 12) as u8,
                        if (x + y + u32::from(phase)) % 2 == 0 { 190 } else { 60 },
                        255,
                    ]);
                }
            }
            frames.push(Frame::new(17, 9, rgba).unwrap());
        }
        frames
    }

    fn nclx_payload(primaries: u16, transfer: u16, matrix: u16, full_range: bool) -> Vec<u8> {
        let mut payload = b"nclx".to_vec();
        payload.extend_from_slice(&primaries.to_be_bytes());
        payload.extend_from_slice(&transfer.to_be_bytes());
        payload.extend_from_slice(&matrix.to_be_bytes());
        payload.push(if full_range { 0x80 } else { 0 });
        payload
    }

    #[test]
    fn av1_mp4_config_obus_prepending_and_colr_validation() {
        let frames = av1_test_frames();
        let video = crate::av1::encode_av1_video(&frames, 24, 1, 80).unwrap();
        let record = video.sequence.av1c_record();
        let (sequence_obu, first_without_sequence) =
            split_sequence_header_obus(&video.packets[0]);
        assert!(!sequence_obu.is_empty());
        assert_ne!(first_without_sequence, video.packets[0]);
        let mut packets = video.packets.clone();
        packets[0] = first_without_sequence;
        let mut av1c_with_config = record.to_vec();
        av1c_with_config.extend_from_slice(&sequence_obu);
        let colr = nclx_payload(1, 1, 1, false);
        let bytes = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"colr", colr.clone()),
            ],
        );
        let (decoded, audio) = crate::decode_native_mp4(&bytes).expect("decode configOBU AV1 MP4");
        assert!(audio.is_none());
        assert_eq!(decoded.len(), 3);
        assert_eq!((decoded[0].width(), decoded[0].height()), (17, 9));
        let info = crate::probe_media(&bytes).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("av1"));
        let config = super::extract_av1_mp4_config(&bytes).unwrap();
        assert_eq!(config.config_obus, sequence_obu);
        assert_eq!(config.raw, av1c_with_config);
        assert_eq!(
            config.colr,
            Some(super::Av1Mp4Colr {
                primaries: 1,
                transfer: 1,
                matrix: 1,
                full_range: false,
            })
        );

        // ICC/colour-profile passthrough is accepted and ignored.
        let icc = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"colr", b"profICC-data".to_vec()),
            ],
        );
        let config_icc = super::extract_av1_mp4_config(&icc).unwrap();
        assert!(config_icc.colr.is_none());
        assert!(crate::decode_native_mp4(&icc).is_ok());

        // HDR and full-range nclx metadata are rejected.
        for payload in [
            nclx_payload(9, 16, 1, false),
            nclx_payload(1, 18, 1, false),
            nclx_payload(1, 1, 9, false),
            nclx_payload(1, 1, 1, true),
        ] {
            let rejected = build_custom_av1_mp4(
                &packets,
                24,
                1,
                17,
                9,
                &[
                    (b"av1C", av1c_with_config.clone()),
                    (b"colr", payload),
                ],
            );
            assert!(matches!(
                super::extract_av1_mp4_config(&rejected),
                Err(crate::CodecError::Unsupported(_))
            ));
            assert!(matches!(
                crate::probe_media(&rejected),
                Err(crate::CodecError::Unsupported(_))
            ));
        }
        for payload in [
            b"nclx\0\0".to_vec(),
            nclx_payload(1, 1, 1, false)
                .into_iter()
                .chain([0u8])
                .collect::<Vec<u8>>(),
        ] {
            let rejected = build_custom_av1_mp4(
                &packets,
                24,
                1,
                17,
                9,
                &[(b"colr", payload)],
            );
            assert!(matches!(
                super::extract_av1_mp4_config(&rejected),
                Err(crate::CodecError::Decode(_))
            ));
        }
        let mut reserved_colr = nclx_payload(1, 1, 1, false);
        reserved_colr[10] |= 0x01;
        let rejected = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"colr", reserved_colr),
            ],
        );
        assert!(matches!(
            super::extract_av1_mp4_config(&rejected),
            Err(crate::CodecError::Decode(_))
        ));
        let unknown_colr = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[(b"av1C", av1c_with_config.clone()), (b"colr", b"abcd".to_vec())],
        );
        assert!(matches!(
            super::extract_av1_mp4_config(&unknown_colr),
            Err(crate::CodecError::Unsupported(_))
        ));
        let duplicate_colr = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"colr", colr.clone()),
                (b"colr", colr),
            ],
        );
        assert!(matches!(
            super::extract_av1_mp4_config(&duplicate_colr),
            Err(crate::CodecError::Decode(_))
        ));
        let duplicate_av1c = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"av1C", av1c_with_config.clone()),
            ],
        );
        assert!(matches!(
            super::extract_av1_mp4_config(&duplicate_av1c),
            Err(crate::CodecError::Decode(_))
        ));
        let missing_av1c = build_custom_av1_mp4(&packets, 24, 1, 17, 9, &[]);
        assert!(matches!(
            super::extract_av1_mp4_config(&missing_av1c),
            Err(crate::CodecError::Decode(_))
        ));
        let encrypted = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[
                (b"av1C", av1c_with_config.clone()),
                (b"sinf", vec![0u8; 12]),
            ],
        );
        assert!(matches!(
            crate::decode_native_mp4(&encrypted),
            Err(crate::CodecError::Unsupported(_))
        ));

        // The sequence header in configOBUs must agree with av1C fields.
        let mut mismatched = av1c_with_config.clone();
        let different_level = if video.sequence.level_idx_0 == 0 { 1 } else { 0 };
        mismatched[1] = (record[1] & 0xE0) | different_level;
        mismatched[2] &= 0x7F;
        let mismatched_bytes = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[(b"av1C", mismatched)],
        );
        assert!(matches!(
            crate::decode_native_mp4(&mismatched_bytes),
            Err(crate::CodecError::Decode(_))
        ));
        assert!(matches!(
            crate::probe_media(&mismatched_bytes),
            Err(crate::CodecError::Decode(_))
        ));

        // Frame OBUs are not allowed in av1C configOBUs.
        let mut bad_config_obus = record.to_vec();
        bad_config_obus.extend_from_slice(&video.packets[0]);
        let bad_config = build_custom_av1_mp4(
            &video.packets,
            24,
            1,
            17,
            9,
            &[(b"av1C", bad_config_obus)],
        );
        assert!(matches!(
            super::extract_av1_mp4_config(&bad_config),
            Err(crate::CodecError::Unsupported(_))
        ));

        // Track dimensions larger than the encoded sequence are rejected.
        let too_wide = build_custom_av1_mp4(
            &packets,
            24,
            1,
            33,
            9,
            &[(b"av1C", av1c_with_config.clone())],
        );
        assert!(matches!(
            crate::decode_native_mp4(&too_wide),
            Err(crate::CodecError::Decode(_))
        ));

        // No sequence header in av1C configOBUs or the first sample.
        let no_sequence = build_custom_av1_mp4(
            &packets,
            24,
            1,
            17,
            9,
            &[(b"av1C", record.to_vec())],
        );
        assert!(matches!(
            crate::decode_native_mp4(&no_sequence),
            Err(crate::CodecError::Decode(_))
        ));

        // Malformed frame OBU boundaries are rejected before decoding.
        let mut bad_packets = packets.clone();
        bad_packets[0] = vec![0x80];
        let bad_sample = build_custom_av1_mp4(
            &bad_packets,
            24,
            1,
            17,
            9,
            &[(b"av1C", record.to_vec())],
        );
        assert!(matches!(
            crate::decode_native_mp4(&bad_sample),
            Err(crate::CodecError::Decode(_))
        ));
    }

    #[test]
    fn av1_mp4_rejects_fragmented_and_truncated_containers() {
        let frame = Frame::black(16, 16).unwrap();
        let bytes = super::encode_av1_mp4(&[frame], 30, 1, 80, None).unwrap();
        let mut fragmented = bytes.clone();
        let moov = fragmented
            .windows(4)
            .position(|window| window == b"moov")
            .unwrap()
            - 4;
        let old_size = u32::from_be_bytes(fragmented[moov..moov + 4].try_into().unwrap()) as usize;
        let mvex = super::mp4_box(b"mvex", &[]);
        let mut rebuilt = Vec::new();
        rebuilt.extend_from_slice(&fragmented[..moov]);
        let new_size = u32::try_from(old_size + mvex.len()).unwrap();
        rebuilt.extend_from_slice(&new_size.to_be_bytes());
        rebuilt.extend_from_slice(&fragmented[moov + 4..moov + old_size]);
        rebuilt.extend_from_slice(&mvex);
        rebuilt.extend_from_slice(&fragmented[moov + old_size..]);
        fragmented = rebuilt;
        assert!(matches!(
            crate::decode_native_mp4(&fragmented),
            Err(crate::CodecError::Unsupported(_))
        ));
        assert!(matches!(
            crate::probe_media(&fragmented),
            Err(crate::CodecError::Unsupported(_))
        ));
        assert!(crate::decode_native_mp4(&bytes[..bytes.len() - 1]).is_err());
        assert!(crate::decode_native_mp4(&bytes[..bytes.len() / 2]).is_err());
        assert!(crate::decode_mjpeg_mp4(&bytes).is_err());
    }
}
