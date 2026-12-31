//! Native MXF (SMPTE ST 377-1) container support for VC-3 (DNxHD/DNxHR)
//! video and PCM audio.
//!
//! The container layer uses the pure-Rust `filmcraft-mxf` demuxer/writer and
//! NinoCut's existing `filmcraft-dnx` VC-3 encoder/decoder. Supported input
//! is OP1a (frame-wrapped) and OP-Atom (clip-wrapped) with a single VC-3
//! picture track in presentation order (via index temporal offsets) and/or
//! one Broadcast Wave PCM or ST 331 AES3-element sound track. Unsupported
//! picture or sound essence codings return typed `Unsupported` errors.
//!
//! Encoding writes deterministic OP1a files (one VC-3 video track and an
//! optional PCM16 audio track) or OP-Atom video-only files (one clip-wrapped
//! VC-3 track). Package UMIDs, metadata timestamps and timecode are derived
//! only from the content and parameters.

use std::io::Cursor;

use filmcraft_dnx::{
    ChromaFormat, ColorVolume, DecodeOptions, Encoder as DnxEncoder, Frame as DnxFrame,
    Interlace,
};
use filmcraft_mxf::{
    Codec as MxfCodec, FrameInfo, MxfFile, MxfWriter, PackageIds, Pattern, PictureCoding,
    PictureDesc, Rational as MxfRational, SoundDesc, SoundFormat, StartTimecode, Timestamp,
    TrackKind, WriterConfig, open, sniff,
};

use crate::dnx::{
    DnxProfile, dnx_frame_dims, dnx_frame_to_rgba, dnx_sample_bounds, dnx_video_codec_label,
    rgba_to_dnx_planes,
};
use crate::{AudioBuffer, CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported MXF picture/audio dimension per axis.
pub const MAX_MXF_DIMENSION: u32 = 16_384;
/// Maximum supported MXF picture frame count.
pub const MAX_MXF_FRAMES: usize = 100_000;
/// Maximum supported MXF input/output file size (1 GiB).
pub const MAX_MXF_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum decoded PCM audio size (256 MiB).
pub const MAX_MXF_AUDIO_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum decoded/encoded PCM sample frames (64,000,000).
pub const MAX_MXF_AUDIO_FRAMES: u64 = 64_000_000;
/// Maximum supported MXF PCM channels.
pub const MAX_MXF_AUDIO_CHANNELS: u16 = 8;
const MAX_MXF_TRACKS: usize = 1_024;
const MAX_MXF_AUDIO_CHUNKS: usize = 1_000_000;
const MIN_MXF_AUDIO_SAMPLE_RATE: u32 = 8_000;
const MAX_MXF_AUDIO_SAMPLE_RATE: u32 = 192_000;
/// Prefix bytes read for MXF sniffing (64 KiB run-in plus SMPTE key).
pub(crate) const MXF_SNIFF_PREFIX_BYTES: usize = 65_568;
const AUDIO_SIZE_BUDGET_MESSAGE: &str = "decoded MXF audio exceeds the 256 MiB native audio budget";

/// MXF operational pattern selector for encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MxfPattern {
    /// OP1a: one interleaved essence container (video + optional audio),
    /// frame-wrapped.
    Op1a,
    /// OP-Atom: exactly one essence track, clip-wrapped.
    OpAtom,
}

impl MxfPattern {
    /// Stable lowercase pattern name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Op1a => "op1a",
            Self::OpAtom => "op-atom",
        }
    }

    fn filmcraft(self) -> Pattern {
        match self {
            Self::Op1a => Pattern::Op1a,
            Self::OpAtom => Pattern::OpAtom,
        }
    }
}

fn map_mxf_error(error: filmcraft_mxf::Error) -> CodecError {
    match error {
        filmcraft_mxf::Error::Io(error) => CodecError::Decode(format!("MXF I/O error: {error}")),
        filmcraft_mxf::Error::NotMxf(message) => {
            CodecError::Decode(format!("not an MXF file: {message}"))
        }
        filmcraft_mxf::Error::Invalid(message) => {
            CodecError::Decode(format!("invalid MXF: {message}"))
        }
        filmcraft_mxf::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("unsupported MXF: {message}"))
        }
    }
}

/// Heuristic prefix detection: a header partition pack within the 64 KiB
/// run-in window.
pub(crate) fn is_mxf_prefix(prefix: &[u8]) -> bool {
    sniff(prefix)
}

fn check_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() as u64 > MAX_MXF_BYTES {
        return Err(CodecError::Unsupported(
            "MXF file exceeds the native 1 GiB size budget".to_string(),
        ));
    }
    Ok(())
}

fn rational_positive(rate: MxfRational, what: &str) -> Result<(u32, u32), CodecError> {
    if rate.num <= 0 || rate.den <= 0 {
        return Err(CodecError::Decode(format!(
            "MXF {what} must be a positive rational, got {}/{}",
            rate.num, rate.den
        )));
    }
    Ok((rate.num as u32, rate.den as u32))
}

fn rational_reduced(rate: MxfRational, what: &str) -> Result<(u32, u32), CodecError> {
    let (mut num, mut den) = rational_positive(rate, what)?;
    fn gcd(mut a: u32, mut b: u32) -> u32 {
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        a
    }
    let g = gcd(num, den).max(1);
    num /= g;
    den /= g;
    Ok((num, den))
}

fn rational_integer_u32(rate: MxfRational, what: &str) -> Result<u32, CodecError> {
    let (num, den) = rational_positive(rate, what)?;
    if num % den != 0 {
        return Err(CodecError::Decode(format!(
            "MXF {what} must be an integer, got {num}/{den}"
        )));
    }
    Ok(num / den)
}

fn duration_ms(edit_units: u64, rate: MxfRational) -> Result<u64, CodecError> {
    let (num, den) = rational_positive(rate, "duration edit rate")?;
    let value = (u128::from(edit_units) * u128::from(den) * 1000 + u128::from(num) / 2)
        / u128::from(num);
    u64::try_from(value).map_err(|_| CodecError::Decode("MXF duration overflows".to_string()))
}

fn validate_sample_table(track: &filmcraft_mxf::EssenceTrack, file_len: usize) -> Result<(), CodecError> {
    if track.samples.len() > MAX_MXF_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "MXF track has more than {MAX_MXF_FRAMES} frames"
        )));
    }
    for (index, sample) in track.samples.iter().enumerate() {
        let end = sample
            .offset
            .checked_add(u64::from(sample.size))
            .ok_or_else(|| CodecError::Decode("MXF sample range overflows".to_string()))?;
        if end > file_len as u64 {
            return Err(CodecError::Decode(format!(
                "MXF sample {index} extends past the end of the file"
            )));
        }
    }
    Ok(())
}

fn validate_picture_track(
    track: &filmcraft_mxf::EssenceTrack,
    file_len: usize,
) -> Result<(), CodecError> {
    if track.codec != MxfCodec::Vc3 {
        return Err(CodecError::Unsupported(format!(
            "MXF picture essence {} is not supported; only VC-3 (DNxHD/DNxHR) is decoded",
            track.codec.name()
        )));
    }
    rational_positive(track.edit_rate, "picture edit rate")?;
    if track.needs_reorder && !track.temporal_offsets {
        return Err(CodecError::Decode(
            "MXF picture track requires presentation reordering without temporal offsets"
                .to_string(),
        ));
    }
    validate_sample_table(track, file_len)?;
    let stored = track.samples.len();
    if stored == 0 {
        return Err(CodecError::Decode(
            "MXF picture track contains no frames".to_string(),
        ));
    }
    if stored > MAX_MXF_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "MXF picture track has more than {MAX_MXF_FRAMES} frames"
        )));
    }
    let first = track.first_edit_unit();
    if let Some(declared) = track.duration {
        if declared < 0 {
            return Err(CodecError::Decode(format!(
                "MXF picture track duration is negative ({declared})"
            )));
        }
        let expected = u64::try_from(declared)
            .ok()
            .and_then(|duration| u64::try_from(first).ok().and_then(|first| first.checked_add(duration)));
        match expected {
            Some(expected) if expected == stored as u64 => {}
            Some(expected) if expected > stored as u64 => {
                return Err(CodecError::Decode(format!(
                    "MXF picture track is missing {} frame(s): metadata declares {} edit unit(s), file stores {stored}",
                    expected - stored as u64,
                    expected
                )));
            }
            Some(expected) => {
                return Err(CodecError::Decode(format!(
                    "MXF picture track has {} extra or repeated frame(s): metadata declares {} edit unit(s), file stores {stored}",
                    stored as u64 - expected,
                    expected
                )));
            }
            None => {
                return Err(CodecError::Decode(
                    "MXF picture track duration overflows".to_string(),
                ));
            }
        }
    }
    let display = &track.display_order;
    if display.len() < stored {
        return Err(CodecError::Decode(format!(
            "MXF picture track is missing {} presentation frame(s): {} stored frames, {} display entries",
            stored - display.len(),
            stored,
            display.len()
        )));
    }
    if display.len() > stored {
        return Err(CodecError::Decode(format!(
            "MXF picture track has repeated presentation frames: {} stored frames, {} display entries",
            stored,
            display.len()
        )));
    }
    let mut seen = vec![false; stored];
    for (position, &stored_index) in display.iter().enumerate() {
        if stored_index >= stored {
            return Err(CodecError::Decode(format!(
                "MXF presentation position {position} references missing frame {stored_index} (file stores {stored})"
            )));
        }
        if seen[stored_index] {
            return Err(CodecError::Decode(format!(
                "MXF presentation order repeats frame {stored_index}"
            )));
        }
        seen[stored_index] = true;
    }
    if let Some(seen) = seen.iter().position(|value| !value) {
        return Err(CodecError::Decode(format!(
            "MXF presentation order drops stored frame {seen}"
        )));
    }
    Ok(())
}

fn picture_dimensions(track: &filmcraft_mxf::EssenceTrack) -> Result<Option<(u32, u32)>, CodecError> {
    let Some(picture) = track.picture.as_ref() else {
        return Ok(None);
    };
    let width = if picture.stored_width > 0 {
        picture.stored_width
    } else {
        picture.display_width
    };
    let base_height = if picture.stored_height > 0 {
        picture.stored_height
    } else {
        picture.display_height
    };
    let height = if matches!(picture.frame_layout, 1 | 3) {
        base_height.saturating_mul(2)
    } else {
        base_height
    };
    if width == 0 && height == 0 {
        return Ok(None);
    }
    if width == 0 || height == 0 || width > MAX_MXF_DIMENSION || height > MAX_MXF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "MXF picture dimensions must be between 1 and {MAX_MXF_DIMENSION}, got {width}x{height}"
        )));
    }
    Ok(Some((width, height)))
}

fn validate_decoded_dims(width: u32, height: u32) -> Result<(), CodecError> {
    if width == 0 || height == 0 || width > MAX_MXF_DIMENSION || height > MAX_MXF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "MXF picture dimensions must be between 1 and {MAX_MXF_DIMENSION}, got {width}x{height}"
        )));
    }
    Ok(())
}

fn validate_decoded_budget(
    frame_count: usize,
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    let total = u64::try_from(frame_count)
        .ok()
        .and_then(|frames| frames.checked_mul(u64::from(width)))
        .and_then(|pixels| pixels.checked_mul(u64::from(height)))
        .and_then(|pixels| pixels.checked_mul(4));
    match total {
        Some(bytes) if bytes <= crate::MAX_NATIVE_DECODED_BYTES => Ok(()),
        _ => Err(CodecError::Unsupported(
            "decoded MXF exceeds the native size budget".to_string(),
        )),
    }
}

/// Validate that the file is a contiguous chain of well-formed SMPTE KLVs
/// from the header partition pack to the last byte, with no truncated,
/// overlapping, or trailing bytes.
fn validate_klv_structure(bytes: &[u8], start: u64) -> Result<(), CodecError> {
    let len = bytes.len() as u64;
    let mut pos = usize::try_from(start)
        .map_err(|_| CodecError::Decode("MXF run-in offset overflows".to_string()))?;
    if start > len {
        return Err(CodecError::Decode(
            "MXF header partition starts past the end of the file".to_string(),
        ));
    }
    while pos < bytes.len() {
        if bytes.len() - pos < 17 {
            return Err(CodecError::Decode(format!(
                "MXF has {} trailing byte(s) after the last KLV",
                bytes.len() - pos
            )));
        }
        let key = &bytes[pos..pos + 16];
        if key[..4] != [0x06, 0x0E, 0x2B, 0x34] {
            return Err(CodecError::Decode(format!(
                "MXF has an invalid KLV key at byte {pos} (corrupt or trailing data)"
            )));
        }
        let first = bytes[pos + 16];
        let (value_len, header_len) = if first < 0x80 {
            (u64::from(first), 1usize)
        } else {
            let count = usize::from(first & 0x7F);
            if count == 0 || count > 8 || bytes.len() - pos - 17 < count {
                return Err(CodecError::Decode(format!(
                    "MXF has an invalid KLV length at byte {pos}"
                )));
            }
            let mut value = 0u64;
            for &byte in &bytes[pos + 17..pos + 17 + count] {
                value = (value << 8) | u64::from(byte);
            }
            (value, 1 + count)
        };
        let value_start = (pos as u64)
            .checked_add(16)
            .and_then(|offset| offset.checked_add(header_len as u64))
            .ok_or_else(|| CodecError::Decode("MXF KLV offset overflows".to_string()))?;
        let end = value_start
            .checked_add(value_len)
            .ok_or_else(|| CodecError::Decode("MXF KLV length overflows".to_string()))?;
        if end > len {
            return Err(CodecError::Decode(format!(
                "truncated MXF KLV at byte {pos}: needs {value_len} value byte(s), {} left",
                len.saturating_sub(value_start)
            )));
        }
        pos = usize::try_from(end)
            .map_err(|_| CodecError::Decode("MXF KLV offset overflows".to_string()))?;
    }
    Ok(())
}

fn open_mxf(bytes: &[u8]) -> Result<MxfFile, CodecError> {
    check_input_size(bytes)?;
    let file = open(bytes).map_err(map_mxf_error)?;
    if file.tracks.len() > MAX_MXF_TRACKS {
        return Err(CodecError::Unsupported(format!(
            "MXF file has more than {MAX_MXF_TRACKS} tracks"
        )));
    }
    validate_klv_structure(bytes, file.run_in)?;
    Ok(file)
}

fn single_track_of_kind(file: &MxfFile, kind: TrackKind, label: &str) -> Result<Option<usize>, CodecError> {
    let mut found = None;
    for (index, track) in file.tracks.iter().enumerate() {
        if track.kind == kind && (!track.samples.is_empty() || !track.chunks.is_empty()) {
            if found.is_some() {
                return Err(CodecError::Unsupported(format!(
                    "MXF files with multiple {label} essence tracks are not supported"
                )));
            }
            found = Some(index);
        }
    }
    Ok(found)
}

fn decode_video_track(
    file: &MxfFile,
    track_index: usize,
    bytes: &[u8],
) -> Result<Vec<Frame>, CodecError> {
    let track = file
        .tracks
        .get(track_index)
        .ok_or_else(|| CodecError::Decode(format!("MXF has no track {track_index}")))?;
    validate_picture_track(track, bytes.len())?;
    let declared = picture_dimensions(track)?;
    if let Some((width, height)) = declared {
        validate_decoded_dims(width, height)?;
        validate_decoded_budget(track.display_order.len(), width, height)?;
    }
    let options = DecodeOptions {
        threads: false,
        spec_dequant: false,
    };
    let frame_count = track.display_order.len();
    let mut frames = Vec::with_capacity(frame_count);
    let mut total_bytes = 0u64;
    let mut decoded_dims: Option<(u32, u32)> = declared;
    for position in 0..frame_count {
        let stored_index = track.display_order[position];
        let sample = file
            .read_sample(bytes, track_index, stored_index)
            .map_err(map_mxf_error)?;
        let header = filmcraft_dnx::probe(&sample)
            .map_err(|error| CodecError::Decode(format!("invalid DNx sample: {error}")))?;
        dnx_sample_bounds(&sample, &header)?;
        let (sample_width, sample_height) = dnx_frame_dims(&header)?;
        if let Some((expected_width, expected_height)) = decoded_dims {
            if (sample_width, sample_height) != (expected_width, expected_height) {
                return Err(CodecError::Decode(format!(
                    "MXF VC-3 sample is {}x{}, expected {}x{}",
                    sample_width, sample_height, expected_width, expected_height
                )));
            }
        } else {
            validate_decoded_dims(sample_width, sample_height)?;
            validate_decoded_budget(frame_count, sample_width, sample_height)?;
            decoded_dims = Some((sample_width, sample_height));
        }
        let decoded = filmcraft_dnx::decode_frame_with(&sample, &options)
            .map_err(|error| CodecError::Decode(format!("DNx decode failed: {error}")))?;
        if (decoded.width, decoded.height) != (sample_width, sample_height) {
            return Err(CodecError::Decode(
                "DNx decoded dimensions disagree with the sample header".to_string(),
            ));
        }
        if let Some((expected_width, expected_height)) = decoded_dims {
            if (decoded.width, decoded.height) != (expected_width, expected_height) {
                return Err(CodecError::Decode(
                    "MXF VC-3 stream changed dimensions mid-stream".to_string(),
                ));
            }
        }
        let frame = dnx_frame_to_rgba(&decoded)?;
        total_bytes = total_bytes
            .checked_add(frame.rgba().len() as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded MXF size overflows".to_string()))?;
        if total_bytes > crate::MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded MXF exceeds the native size budget".to_string(),
            ));
        }
        frames.push(frame);
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "MXF picture track contains no frames".to_string(),
        ));
    }
    Ok(frames)
}

fn validate_sound_track(
    track: &filmcraft_mxf::EssenceTrack,
    file_len: usize,
) -> Result<u32, CodecError> {
    match track.codec {
        MxfCodec::Pcm => {}
        MxfCodec::Aes3Element => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "MXF sound essence {} is not supported; only PCM (Broadcast Wave/AES3) is decoded",
                other.name()
            )));
        }
    }
    if !matches!(track.sound_format, SoundFormat::Pcm | SoundFormat::Aes3Element) {
        return Err(CodecError::Unsupported(
            "MXF sound essence coding is not supported; only PCM (Broadcast Wave/AES3) is decoded"
                .to_string(),
        ));
    }
    rational_positive(track.edit_rate, "sound edit rate")?;
    let si = track.sound.as_ref().ok_or_else(|| {
        CodecError::Decode("MXF sound track has no sound descriptor".to_string())
    })?;
    let sample_rate = rational_integer_u32(si.sample_rate, "PCM sample rate")?;
    if !(MIN_MXF_AUDIO_SAMPLE_RATE..=MAX_MXF_AUDIO_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "MXF PCM audio sample rate must be between {MIN_MXF_AUDIO_SAMPLE_RATE} and {MAX_MXF_AUDIO_SAMPLE_RATE} Hz, got {sample_rate}"
        )));
    }
    if si.channels == 0 || si.channels > u32::from(MAX_MXF_AUDIO_CHANNELS) {
        return Err(CodecError::Unsupported(format!(
            "MXF PCM audio supports 1 to {MAX_MXF_AUDIO_CHANNELS} channels, got {}",
            si.channels
        )));
    }
    if track.sound_format == SoundFormat::Pcm {
        if si.bits == 0 || si.bits > 32 {
            return Err(CodecError::Unsupported(format!(
                "MXF PCM audio bit depth must be between 1 and 32, got {}",
                si.bits
            )));
        }
        let minimum_frame_bytes = usize::try_from(si.channels)
            .ok()
            .and_then(|channels| channels.checked_mul((si.bits as usize).div_ceil(8)));
        let frame_bytes = si.frame_bytes();
        if frame_bytes == 0
            || frame_bytes > 4096
            || minimum_frame_bytes.is_none_or(|minimum| frame_bytes < minimum)
        {
            return Err(CodecError::Unsupported(format!(
                "MXF PCM audio has an invalid block alignment of {frame_bytes} byte(s)"
            )));
        }
    } else if track.sound_format == SoundFormat::Aes3Element {
        if si.bits > 32 {
            return Err(CodecError::Unsupported(format!(
                "MXF AES3 audio bit depth must be at most 32, got {}",
                si.bits
            )));
        }
        if si.channels > 8 {
            return Err(CodecError::Unsupported(
                "an AES3 element has at most eight channels".to_string(),
            ));
        }
    }
    if track.chunks.len() > MAX_MXF_AUDIO_CHUNKS {
        return Err(CodecError::Unsupported(format!(
            "MXF audio track has more than {MAX_MXF_AUDIO_CHUNKS} chunks"
        )));
    }
    for (index, chunk) in track.chunks.iter().enumerate() {
        let end = chunk
            .offset
            .checked_add(chunk.size)
            .ok_or_else(|| CodecError::Decode("MXF audio chunk range overflows".to_string()))?;
        if end > file_len as u64 {
            return Err(CodecError::Decode(format!(
                "MXF audio chunk {index} extends past the end of the file"
            )));
        }
        let chunk_end = chunk
            .first_sample
            .checked_add(chunk.samples)
            .ok_or_else(|| CodecError::Decode("MXF audio chunk sample range overflows".to_string()))?;
        if chunk_end > MAX_MXF_AUDIO_FRAMES {
            return Err(CodecError::Unsupported(
                "MXF PCM audio has more than 64000000 sample frames".to_string(),
            ));
        }
    }
    if track.stored_sample_frames() > MAX_MXF_AUDIO_FRAMES {
        return Err(CodecError::Unsupported(
            "MXF PCM audio has more than 64000000 sample frames".to_string(),
        ));
    }
    Ok(sample_rate)
}

fn expected_audio_frames(
    track: &filmcraft_mxf::EssenceTrack,
    sample_rate: u32,
) -> Result<u64, CodecError> {
    let units = match track.duration {
        Some(duration) if duration >= 0 => u64::try_from(duration)
            .map_err(|_| CodecError::Decode("MXF sound duration is invalid".to_string()))?,
        Some(duration) => {
            return Err(CodecError::Decode(format!(
                "MXF sound track duration is negative ({duration})"
            )));
        }
        None => return Ok(track.stored_sample_frames()),
    };
    if units == 0 {
        return Err(CodecError::Decode(
            "MXF PCM audio track has zero edit duration".to_string(),
        ));
    }
    let rate = track.edit_rate;
    if rate.num <= 0 || rate.den <= 0 {
        return Err(CodecError::Decode(
            "MXF sound track edit rate must be positive".to_string(),
        ));
    }
    // Match the MXF writer's per-edit-unit sound allocation:
    // sum_{i=0..units-1} (floor((i+1)*sr*den/num) - floor(i*sr*den/num))
    // = floor(units * sr * den / num).
    let value = u128::from(units) * u128::from(sample_rate) * rate.den as u128
        / rate.num as u128;
    u64::try_from(value).map_err(|_| CodecError::Decode("MXF PCM audio size overflows".to_string()))
}

fn decode_audio_track(
    file: &MxfFile,
    track_index: usize,
    bytes: &[u8],
) -> Result<AudioBuffer, CodecError> {
    let track = file
        .tracks
        .get(track_index)
        .ok_or_else(|| CodecError::Decode(format!("MXF has no track {track_index}")))?;
    let sample_rate = validate_sound_track(track, bytes.len())?;
    let channels = track
        .sound
        .as_ref()
        .map(|sound| sound.channels)
        .unwrap_or(0);
    let frames = expected_audio_frames(track, sample_rate)?;
    if frames > MAX_MXF_AUDIO_FRAMES {
        return Err(CodecError::Unsupported(
            "MXF PCM audio has more than 64000000 sample frames".to_string(),
        ));
    }
    let total_samples = frames
        .checked_mul(u64::from(channels))
        .ok_or_else(|| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
    let decoded_bytes = total_samples
        .checked_mul(2)
        .ok_or_else(|| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
    if decoded_bytes > MAX_MXF_AUDIO_BYTES {
        return Err(CodecError::Unsupported(AUDIO_SIZE_BUDGET_MESSAGE.to_string()));
    }
    let frames_usize = usize::try_from(frames)
        .map_err(|_| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
    let planar = file
        .read_pcm(bytes, track_index, 0, frames_usize)
        .map_err(map_mxf_error)?;
    let channel_count = channels as usize;
    if planar.len() != channel_count || planar.iter().any(|plane| plane.len() != frames_usize) {
        return Err(CodecError::Decode(
            "MXF PCM decoder returned an inconsistent channel layout".to_string(),
        ));
    }
    let capacity = usize::try_from(total_samples)
        .map_err(|_| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
    let mut samples = Vec::new();
    samples.try_reserve_exact(capacity).map_err(|_| {
        CodecError::Unsupported("decoded MXF audio exceeds memory budget".to_string())
    })?;
    for frame in 0..frames_usize {
        for plane in &planar {
            let quantized = (plane[frame] * 32768.0)
                .round()
                .clamp(-32768.0, 32_767.0) as i16;
            samples.push(quantized);
        }
    }
    AudioBuffer::new(sample_rate, channels as u16, samples).map_err(|error| {
        CodecError::Decode(format!("invalid MXF PCM audio buffer: {error}"))
    })
}

/// Decode an MXF file with a VC-3 (DNxHD/DNxHR) picture track to RGBA frames
/// in presentation order. Optional PCM audio is validated but not returned;
/// use [`decode_mxf_with_audio`] to extract it.
pub fn decode_mxf(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    decode_mxf_with_audio(bytes).and_then(|(frames, _)| {
        if frames.is_empty() {
            Err(CodecError::Decode(
                "MXF file has no video track".to_string(),
            ))
        } else {
            Ok(frames)
        }
    })
}

/// Decode an MXF file with a VC-3 (DNxHD/DNxHR) picture track and/or a PCM
/// sound track to RGBA frames (in presentation order) and an optional PCM16
/// audio buffer. Audio-only MXF files return no frames and a PCM buffer.
pub fn decode_mxf_with_audio(
    bytes: &[u8],
) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let file = open_mxf(bytes)?;
    let picture_index = single_track_of_kind(&file, TrackKind::Picture, "picture")?;
    let sound_index = single_track_of_kind(&file, TrackKind::Sound, "sound")?;
    if picture_index.is_none() && sound_index.is_none() {
        return Err(CodecError::Decode(
            "MXF file contains no video or audio essence".to_string(),
        ));
    }
    let frames = match picture_index {
        Some(index) => decode_video_track(&file, index, bytes)?,
        None => Vec::new(),
    };
    let audio = match sound_index {
        Some(index) => Some(decode_audio_track(&file, index, bytes)?),
        None => None,
    };
    Ok((frames, audio))
}

fn hash_bytes(a: &mut u64, b: &mut u64, bytes: &[u8]) {
    for &value in bytes {
        *a = (*a ^ u64::from(value)).wrapping_mul(0x0000_0100_0000_01B3);
        *b = (*b ^ u64::from(value))
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .rotate_left(23);
    }
}

fn seed_from_content(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
    audio: Option<&AudioBuffer>,
    pattern: MxfPattern,
) -> String {
    let mut a = 0xcbf2_9ce4_8422_2325u64;
    let mut b = 0x8422_2325_cbf2_9ce4u64;
    for value in [
        u64::from(fps_num),
        u64::from(fps_den),
        u64::from(profile.cid()),
        match pattern {
            MxfPattern::Op1a => 1,
            MxfPattern::OpAtom => 2,
        },
    ] {
        hash_bytes(&mut a, &mut b, &value.to_le_bytes());
    }
    for frame in frames {
        hash_bytes(&mut a, &mut b, &frame.width().to_le_bytes());
        hash_bytes(&mut a, &mut b, &frame.height().to_le_bytes());
        hash_bytes(&mut a, &mut b, frame.rgba());
    }
    match audio {
        Some(audio) => {
            hash_bytes(&mut a, &mut b, &[1]);
            hash_bytes(&mut a, &mut b, &audio.sample_rate().to_le_bytes());
            hash_bytes(&mut a, &mut b, &audio.channels().to_le_bytes());
            for sample in audio.samples() {
                hash_bytes(&mut a, &mut b, &sample.to_le_bytes());
            }
        }
        None => hash_bytes(&mut a, &mut b, &[0]),
    }
    format!("{a:016x}{b:016x}")
}

struct PlannedMxfAudio<'a> {
    channels: u16,
    sample_rate: u32,
    sample_frames: u64,
    samples: &'a [i16],
}

fn plan_mxf_audio(audio: &AudioBuffer) -> Result<PlannedMxfAudio<'_>, CodecError> {
    let channels = audio.channels();
    if channels == 0 || channels > MAX_MXF_AUDIO_CHANNELS {
        return Err(CodecError::Unsupported(format!(
            "MXF PCM audio supports 1 to {MAX_MXF_AUDIO_CHANNELS} channels, got {channels}"
        )));
    }
    let sample_rate = audio.sample_rate();
    if !(MIN_MXF_AUDIO_SAMPLE_RATE..=MAX_MXF_AUDIO_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "MXF PCM audio sample rate must be between {MIN_MXF_AUDIO_SAMPLE_RATE} and {MAX_MXF_AUDIO_SAMPLE_RATE} Hz, got {sample_rate}"
        )));
    }
    if audio.samples().len() % usize::from(channels) != 0 {
        return Err(CodecError::InvalidFrame(
            "MXF PCM audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let sample_frames = u64::try_from(audio.samples().len() / usize::from(channels))
        .map_err(|_| CodecError::Unsupported("MXF PCM audio frame count overflows".to_string()))?;
    if sample_frames == 0 {
        return Err(CodecError::Encode(
            "MXF PCM audio track needs at least one sample frame".to_string(),
        ));
    }
    if sample_frames > MAX_MXF_AUDIO_FRAMES {
        return Err(CodecError::Unsupported(
            "MXF PCM audio has more than 64000000 sample frames".to_string(),
        ));
    }
    let bytes = (audio.samples().len() as u64)
        .checked_mul(2)
        .ok_or_else(|| CodecError::Unsupported("MXF PCM audio size overflows".to_string()))?;
    if bytes > MAX_MXF_AUDIO_BYTES {
        return Err(CodecError::Unsupported(
            "MXF PCM audio exceeds the 256 MiB native audio budget".to_string(),
        ));
    }
    Ok(PlannedMxfAudio {
        channels,
        sample_rate,
        sample_frames,
        samples: audio.samples(),
    })
}

/// Encode RGBA frames as a deterministic OP1a MXF file with one VC-3
/// (DNxHD/DNxHR) video track and no audio.
pub fn encode_mxf(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
) -> Result<Vec<u8>, CodecError> {
    encode_mxf_with_pattern(frames, fps_num, fps_den, profile, None, MxfPattern::Op1a)
}

/// Encode RGBA frames and optional PCM16 audio as a deterministic OP1a MXF
/// file with one VC-3 video track and, when audio is present, one Broadcast
/// Wave PCM16 sound track.
pub fn encode_mxf_with_audio(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    encode_mxf_with_pattern(frames, fps_num, fps_den, profile, audio, MxfPattern::Op1a)
}

/// Encode RGBA frames and optional PCM16 audio as a deterministic MXF file
/// using the requested operational pattern. OP1a accepts video plus optional
/// audio; OP-Atom is video-only (a single clip-wrapped VC-3 picture track).
pub fn encode_mxf_with_pattern(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
    audio: Option<&AudioBuffer>,
    pattern: MxfPattern,
) -> Result<Vec<u8>, CodecError> {
    if pattern == MxfPattern::OpAtom && audio.is_some() {
        return Err(CodecError::Encode(
            "OP-Atom MXF holds exactly one essence track; use OP1a for video with audio"
                .to_string(),
        ));
    }
    let planned_audio = audio.map(plan_mxf_audio).transpose()?;
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an MXF file needs at least one frame".to_string(),
        ));
    }
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(
            "MXF frame rate must be greater than zero".to_string(),
        ));
    }
    let fps_num_i32 = i32::try_from(fps_num)
        .map_err(|_| CodecError::Unsupported("MXF frame rate numerator overflows".to_string()))?;
    let fps_den_i32 = i32::try_from(fps_den)
        .map_err(|_| CodecError::Unsupported("MXF frame rate denominator overflows".to_string()))?;
    if frames.len() > MAX_MXF_FRAMES {
        return Err(CodecError::Unsupported(
            "MXF file has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 || width > MAX_MXF_DIMENSION || height > MAX_MXF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "MXF dimensions must be between 1 and {MAX_MXF_DIMENSION}"
        )));
    }
    if profile.chroma() == ChromaFormat::Yuv422 && width % 2 != 0 {
        return Err(CodecError::Unsupported(format!(
            "DNx profile '{}' uses 4:2:2 and requires an even width, got {width}",
            profile.name()
        )));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "MXF frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let mut encoder = DnxEncoder::with_config(filmcraft_dnx::EncoderConfig::new(
        profile.filmcraft(),
        width,
        height,
    ))
    .map_err(|error| {
        CodecError::Unsupported(format!(
            "DNx profile '{}' cannot encode {width}x{height}: {error}",
            profile.name()
        ))
    })?;
    let chroma = profile.chroma();
    let bit_depth = profile.bit_depth();
    let mut samples = Vec::with_capacity(frames.len());
    let mut video_bytes = 0u64;
    for frame in frames {
        let (y, cb, cr) = rgba_to_dnx_planes(frame, profile);
        let dnx_frame = DnxFrame {
            width,
            height,
            chroma,
            rgb: profile == DnxProfile::R444,
            bit_depth,
            y,
            cb,
            cr,
            alpha: None,
            interlace: Interlace::Progressive,
            color_volume: ColorVolume::Bt709,
            cid: profile.cid(),
            par: (0, 0),
        };
        let sample = encoder.encode(&dnx_frame).map_err(|error| {
            CodecError::Encode(format!("DNx encode failed: {error}"))
        })?;
        if sample.is_empty() {
            return Err(CodecError::Encode(
                "DNx encoder returned an empty sample".to_string(),
            ));
        }
        video_bytes = video_bytes
            .checked_add(sample.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("MXF file size overflows".to_string()))?;
        if video_bytes > MAX_MXF_BYTES {
            return Err(CodecError::Unsupported(
                "MXF file exceeds the native 1 GiB size budget".to_string(),
            ));
        }
        samples.push(sample);
    }
    let seed = seed_from_content(frames, fps_num, fps_den, profile, audio, pattern);
    let ids = PackageIds::from_seed(&seed, "NinoCut MXF");
    let edit_rate = MxfRational::new(fps_num_i32, fps_den_i32);
    let mut cfg = WriterConfig::new(pattern.filmcraft(), edit_rate, ids);
    cfg.picture = Some(PictureDesc::new(
        PictureCoding::Vc3 { cid: profile.cid() },
        width,
        height,
    ));
    cfg.sound = match planned_audio.as_ref() {
        Some(audio) => vec![SoundDesc {
            sample_rate: audio.sample_rate,
            channels: u32::from(audio.channels),
            bits: 16,
        }],
        None => Vec::new(),
    };
    cfg.timecode = Some(StartTimecode {
        frames: 0,
        rate: edit_rate,
        drop_frame: false,
    });
    cfg.company = "NinoCut".to_string();
    cfg.product = "NinoCut".to_string();
    cfg.version = env!("CARGO_PKG_VERSION").to_string();
    cfg.modified = Timestamp::default();
    let mut writer = MxfWriter::new(Cursor::new(Vec::new()), cfg).map_err(|error| {
        CodecError::Encode(format!("MXF writer failed: {error}"))
    })?;
    if let Some(audio) = planned_audio.as_ref() {
        let mut pcm = Vec::new();
        pcm.try_reserve_exact(audio.samples.len() * 2).map_err(|_| {
            CodecError::Unsupported("MXF PCM audio exceeds memory budget".to_string())
        })?;
        for &sample in audio.samples {
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        writer
            .push_sound(0, &pcm)
            .map_err(|error| CodecError::Encode(format!("MXF audio mux failed: {error}")))?;
    }
    for sample in &samples {
        writer
            .push_picture(sample, FrameInfo::intra())
            .map_err(|error| CodecError::Encode(format!("MXF video mux failed: {error}")))?;
    }
    let output = writer
        .finish()
        .map_err(|error| CodecError::Encode(format!("MXF finish failed: {error}")))?
        .into_inner();
    if output.len() as u64 > MAX_MXF_BYTES {
        return Err(CodecError::Unsupported(
            "MXF file exceeds the native 1 GiB size budget".to_string(),
        ));
    }
    Ok(output)
}

/// Probe an MXF byte stream for container metadata without decoding frames.
pub(crate) fn probe_mxf(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let file = open_mxf(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Mxf);
    let picture_index = single_track_of_kind(&file, TrackKind::Picture, "picture")?;
    let sound_index = single_track_of_kind(&file, TrackKind::Sound, "sound")?;
    if picture_index.is_none() && sound_index.is_none() {
        return Err(CodecError::Unsupported(
            "MXF file contains no supported video or audio essence".to_string(),
        ));
    }
    if let Some(index) = picture_index {
        let track = &file.tracks[index];
        validate_picture_track(track, bytes.len())?;
        let declared = picture_dimensions(track)?;
        let first_stored = track
            .display_order
            .first()
            .copied()
            .unwrap_or(0);
        let sample = file
            .read_sample(bytes, index, first_stored)
            .map_err(map_mxf_error)?;
        let header = filmcraft_dnx::probe(&sample)
            .map_err(|error| CodecError::Decode(format!("invalid DNx sample: {error}")))?;
        dnx_sample_bounds(&sample, &header)?;
        let (sample_width, sample_height) = dnx_frame_dims(&header)?;
        validate_decoded_dims(sample_width, sample_height)?;
        if let Some((expected_width, expected_height)) = declared {
            if (sample_width, sample_height) != (expected_width, expected_height) {
                return Err(CodecError::Decode(format!(
                    "MXF picture descriptor is {}x{}, but VC-3 frame is {}x{}",
                    expected_width, expected_height, sample_width, sample_height
                )));
            }
        }
        let frame_rate = rational_reduced(track.edit_rate, "picture edit rate")?;
        let frames = track.samples.len() as u64;
        let video_ms = duration_ms(frames, track.edit_rate)?;
        info.width = Some(sample_width);
        info.height = Some(sample_height);
        info.frame_rate = Some(frame_rate);
        info.frame_count = Some(frames);
        info.duration_ms = Some(video_ms);
        info.has_video = true;
        info.video_codec = Some(dnx_video_codec_label(header.cid).to_string());
    }
    if let Some(index) = sound_index {
        let track = &file.tracks[index];
        let sample_rate = validate_sound_track(track, bytes.len())?;
        let sound = track
            .sound
            .as_ref()
            .ok_or_else(|| CodecError::Decode("MXF sound track has no sound descriptor".to_string()))?;
        let frames = expected_audio_frames(track, sample_rate)?;
        if frames > MAX_MXF_AUDIO_FRAMES {
            return Err(CodecError::Unsupported(
                "MXF PCM audio has more than 64000000 sample frames".to_string(),
            ));
        }
        let total_samples = frames
            .checked_mul(u64::from(sound.channels))
            .ok_or_else(|| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
        let decoded_bytes = total_samples
            .checked_mul(2)
            .ok_or_else(|| CodecError::Unsupported("decoded MXF audio size overflows".to_string()))?;
        if decoded_bytes > MAX_MXF_AUDIO_BYTES {
            return Err(CodecError::Unsupported(AUDIO_SIZE_BUDGET_MESSAGE.to_string()));
        }
        let audio_ms = (u128::from(frames) * 1000 + u128::from(sample_rate) / 2)
            / u128::from(sample_rate);
        let audio_ms = u64::try_from(audio_ms)
            .map_err(|_| CodecError::Decode("MXF audio duration overflows".to_string()))?;
        info.has_audio = true;
        info.audio_codec = Some("pcm".to_string());
        info.audio_sample_rate = Some(sample_rate);
        info.audio_channels = Some(u16::try_from(sound.channels).map_err(|_| {
            CodecError::Unsupported("MXF PCM audio channel count overflows".to_string())
        })?);
        let audio_bits = if track.sound_format == SoundFormat::Aes3Element && sound.bits == 0 {
            24
        } else {
            sound.bits
        };
        let audio_bits = u8::try_from(audio_bits).map_err(|_| {
            CodecError::Unsupported("MXF audio bit depth overflows".to_string())
        })?;
        info.audio_bits_per_sample = Some(audio_bits);
        info.audio_sample_frames = Some(frames);
        info.audio_duration_ms = Some(audio_ms);
        info.duration_ms = Some(info.duration_ms.map_or(audio_ms, |video_ms| {
            video_ms.max(audio_ms)
        }));
    }
    // Operational pattern and timecode are parsed by filmcraft-mxf, but the
    // existing MediaInfo schema has no dedicated fields for them; leave all
    // other metadata fields unset rather than overloading unrelated labels.
    Ok(info)
}
