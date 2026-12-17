//! Animated GIF encoding/decoding on top of the pure-Rust `gif` crate.

use std::io::Cursor;
use std::num::NonZeroU64;

use crate::{CodecError, Frame};

const MAX_GIF_FRAMES: usize = 4096;
const MAX_GIF_PIXELS: u64 = 16_777_216;
const MAX_GIF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_GIF_INPUT_BYTES: usize = 256 * 1024 * 1024;
const GIF_ALPHA_THRESHOLD: u8 = 128;
const GIF_QUANTIZER_SPEED: i32 = 10;

/// Decoded GIF animation including per-frame display delays and loop metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GifAnimation {
    /// Canvas width in pixels.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
    /// Total number of animation play cycles. `0` means loop forever.
    /// GIFs without a NETSCAPE2.0 loop extension decode to `1` (play once);
    /// a finite extension value `n` (additional repetitions after the first
    /// play) decodes to `n + 1`.
    pub loop_count: u32,
    /// Composited RGBA8 frames in display order.
    pub frames: Vec<Frame>,
    /// Display duration of each frame in milliseconds. GIF frame delays are
    /// stored in centiseconds and decoded as `delay_cs * 10`; zero delays are
    /// clamped to 10 ms so every frame has a positive display duration.
    pub delays_ms: Vec<u32>,
}

fn map_encode_error(error: gif::EncodingError) -> CodecError {
    CodecError::Encode(format!("GIF encode failed: {error}"))
}

fn map_decode_error(error: gif::DecodingError) -> CodecError {
    CodecError::Decode(format!("GIF decode failed: {error}"))
}

fn frame_delay_centiseconds(numerator: u32, denominator: u32) -> u16 {
    let numerator = u128::from(numerator);
    let denominator = u128::from(denominator);
    let rounded = (denominator * 100 + numerator / 2) / numerator;
    let clamped = rounded.clamp(1, u128::from(u16::MAX));
    clamped as u16
}

fn validate_screen_pixels(width: u32, height: u32) -> Result<u64, CodecError> {
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::InvalidFrame("GIF frame size overflows".to_string()))?;
    if pixels > MAX_GIF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "GIF frame dimensions exceed the {MAX_GIF_PIXELS}-pixel limit"
        )));
    }
    Ok(pixels)
}

/// Encode RGBA8 frames as an animated GIF.
///
/// All frames must have identical nonzero dimensions that fit GIF's 16-bit
/// limits and the crate-wide pixel/output bounds. Frame rate is a rational
/// `numerator / denominator` in frames per second; each frame delay is rounded
/// to the nearest centisecond, clamped to at least 1 and at most 65535
/// centiseconds. Alpha is reduced to GIF's 1-bit transparency using a fixed
/// threshold: alpha below 128 becomes fully transparent, otherwise opaque.
/// Colours are quantised deterministically with a fixed NeuQuant speed of 10
/// and a local palette per frame. Every frame is written full-canvas with
/// disposal method `Background`. When `loop_forever` is true a NETSCAPE2.0
/// infinite loop extension is emitted; otherwise no loop extension is emitted,
/// so the animation plays once.
pub fn encode_gif(
    frames: &[Frame],
    numerator: u32,
    denominator: u32,
    loop_forever: bool,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "GIF encoding requires at least one frame".to_string(),
        ));
    }
    if numerator == 0 || denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "GIF frame rate must be positive".to_string(),
        ));
    }
    if frames.len() > MAX_GIF_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "GIF frame count exceeds the {MAX_GIF_FRAMES}-frame limit"
        )));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(CodecError::Unsupported(
            "GIF dimensions exceed 65535 pixels".to_string(),
        ));
    }
    let pixels = validate_screen_pixels(width, height)?;
    for frame in frames {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(
                "all GIF frames must have matching dimensions".to_string(),
            ));
        }
    }
    let total_rgba = u128::from(pixels)
        .checked_mul(frames.len() as u128)
        .and_then(|value| value.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("GIF output size overflows".to_string()))?;
    if total_rgba > MAX_GIF_OUTPUT_BYTES as u128 {
        return Err(CodecError::Unsupported(format!(
            "GIF RGBA output exceeds the {MAX_GIF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("GIF width exceeds 65535 pixels".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("GIF height exceeds 65535 pixels".to_string()))?;
    let delay = frame_delay_centiseconds(numerator, denominator);
    let mut encoder = gif::Encoder::new(Vec::new(), width_u16, height_u16, &[])
        .map_err(map_encode_error)?;
    let repeat = if loop_forever {
        gif::Repeat::Infinite
    } else {
        gif::Repeat::Finite(0)
    };
    encoder.set_repeat(repeat).map_err(map_encode_error)?;
    for frame in frames {
        let mut rgba = frame.rgba().to_vec();
        for pixel in rgba.chunks_exact_mut(4) {
            if pixel[3] < GIF_ALPHA_THRESHOLD {
                pixel[0] = 0;
                pixel[1] = 0;
                pixel[2] = 0;
                pixel[3] = 0;
            } else {
                pixel[3] = 255;
            }
        }
        let mut gif_frame =
            gif::Frame::from_rgba_speed(width_u16, height_u16, &mut rgba, GIF_QUANTIZER_SPEED);
        gif_frame.delay = delay;
        gif_frame.dispose = gif::DisposalMethod::Background;
        gif_frame.left = 0;
        gif_frame.top = 0;
        gif_frame.width = width_u16;
        gif_frame.height = height_u16;
        gif_frame.interlaced = false;
        encoder.write_frame(&gif_frame).map_err(map_encode_error)?;
    }
    let bytes = encoder.into_inner().map_err(map_encode_error)?;
    if bytes.len() > MAX_GIF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "GIF output exceeds the {MAX_GIF_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Decode an animated or still GIF into composited RGBA8 frames.
///
/// This is the timing-free view over [`decode_gif_animation`]. Frames are
/// composited with transparency and `Keep`/`Any`, `Background` (clear the
/// frame rectangle to transparent), and `Previous` disposal methods. Input
/// bytes, dimensions, frame count, total RGBA output and per-frame decoder
/// memory are bounded; malformed streams return `CodecError::Decode` and
/// resource bombs return `CodecError::Unsupported`.
pub fn decode_gif(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    decode_gif_animation(bytes).map(|animation| animation.frames)
}

/// Decode an animated or still GIF into composited RGBA8 frames with timing
/// and loop metadata.
///
/// The logical screen starts fully transparent, matching transparent GIF
/// background handling in modern viewers. Frames are composited with
/// transparency and `Keep`/`Any`, `Background` (clear the frame rectangle to
/// transparent), and `Previous` disposal methods. Per-frame delays are read
/// from GIF control extensions, converted from centiseconds to milliseconds
/// (`delay_cs * 10`), and clamped to a 10 ms minimum when the file stores zero.
/// Loop metadata comes from the NETSCAPE2.0 extension: missing metadata plays
/// once (`loop_count == 1`), infinite looping is `0`, and finite loop count
/// `n` becomes `n + 1` total play cycles. Input bytes, dimensions, frame
/// count, total RGBA output and per-frame decoder memory are bounded; malformed
/// streams return `CodecError::Decode` and resource bombs return
/// `CodecError::Unsupported`.
pub fn decode_gif_animation(bytes: &[u8]) -> Result<GifAnimation, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("GIF input is empty".to_string()));
    }
    if bytes.len() > MAX_GIF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "GIF input exceeds the {MAX_GIF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err(CodecError::Decode("not a GIF stream".to_string()));
    }
    let header_width = u64::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let header_height = u64::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if header_width == 0 || header_height == 0 {
        return Err(CodecError::Decode(
            "GIF logical screen has zero dimensions".to_string(),
        ));
    }
    let header_pixels = header_width
        .checked_mul(header_height)
        .ok_or_else(|| CodecError::Unsupported("GIF screen size overflows".to_string()))?;
    if header_pixels > MAX_GIF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "GIF frame dimensions exceed the {MAX_GIF_PIXELS}-pixel limit"
        )));
    }
    let memory_limit = MAX_GIF_PIXELS
        .saturating_mul(4)
        .saturating_add(1024 * 1024);
    let memory_limit = NonZeroU64::new(memory_limit).ok_or_else(|| {
        CodecError::Unsupported("GIF decoder memory limit is unavailable".to_string())
    })?;
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::Indexed);
    options.set_memory_limit(gif::MemoryLimit::Bytes(memory_limit));
    options.check_frame_consistency(false);
    let mut decoder = options
        .read_info(Cursor::new(bytes))
        .map_err(map_decode_error)?;
    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "GIF logical screen has zero dimensions".to_string(),
        ));
    }
    let pixels = validate_screen_pixels(width, height).map_err(|error| match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    })?;
    let screen_bytes = usize::try_from(
        pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Unsupported("GIF screen size overflows".to_string()))?,
    )
    .map_err(|_| CodecError::Unsupported("GIF screen size exceeds addressable memory".to_string()))?;
    if screen_bytes > MAX_GIF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "GIF frame output exceeds the {MAX_GIF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let screen_w = width as usize;
    let screen_h = height as usize;
    let mut canvas = vec![0u8; screen_bytes];
    let mut frames: Vec<Frame> = Vec::new();
    let mut delays_ms: Vec<u32> = Vec::new();
    loop {
        let (left, top, frame_w, frame_h, dispose, transparent, delay_cs) = match decoder
            .next_frame_info()
            .map_err(map_decode_error)?
        {
            Some(frame) => (
                usize::from(frame.left),
                usize::from(frame.top),
                usize::from(frame.width),
                usize::from(frame.height),
                frame.dispose,
                frame.transparent,
                frame.delay,
            ),
            None => break,
        };
        if frame_w == 0 || frame_h == 0 {
            return Err(CodecError::Decode(
                "GIF frame has zero dimensions".to_string(),
            ));
        }
        let frame_pixels = u64::try_from(frame_w)
            .ok()
            .and_then(|width| {
                u64::try_from(frame_h)
                    .ok()
                    .map(|height| width * height)
            })
            .ok_or_else(|| CodecError::Decode("GIF frame size overflows".to_string()))?;
        if frame_pixels > MAX_GIF_PIXELS {
            return Err(CodecError::Unsupported(format!(
                "GIF frame exceeds the {MAX_GIF_PIXELS}-pixel limit"
            )));
        }
        if frames.len() >= MAX_GIF_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "GIF frame count exceeds the {MAX_GIF_FRAMES}-frame limit"
            )));
        }
        let next_output = (frames.len() + 1)
            .checked_mul(screen_bytes)
            .ok_or_else(|| CodecError::Unsupported("GIF output size overflows".to_string()))?;
        if next_output > MAX_GIF_OUTPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "GIF RGBA output exceeds the {MAX_GIF_OUTPUT_BYTES}-byte limit"
            )));
        }
        let palette = decoder.palette().map_err(map_decode_error)?.to_vec();
        let frame_len = usize::try_from(frame_pixels)
            .map_err(|_| CodecError::Unsupported("GIF frame exceeds addressable memory".to_string()))?;
        let mut indices = vec![0u8; frame_len];
        decoder
            .read_into_buffer(&mut indices)
            .map_err(map_decode_error)?;
        let previous = if dispose == gif::DisposalMethod::Previous {
            Some(canvas.clone())
        } else {
            None
        };
        for y in 0..frame_h {
            let canvas_y = top + y;
            if canvas_y >= screen_h {
                continue;
            }
            for x in 0..frame_w {
                let canvas_x = left + x;
                if canvas_x >= screen_w {
                    continue;
                }
                let index = indices[y * frame_w + x];
                if Some(index) == transparent {
                    continue;
                }
                let offset = usize::from(index)
                    .checked_mul(3)
                    .ok_or_else(|| CodecError::Decode("GIF palette index overflows".to_string()))?;
                let rgb = palette.get(offset..offset + 3).ok_or_else(|| {
                    CodecError::Decode("GIF palette index is out of range".to_string())
                })?;
                let destination = (canvas_y * screen_w + canvas_x) * 4;
                canvas[destination] = rgb[0];
                canvas[destination + 1] = rgb[1];
                canvas[destination + 2] = rgb[2];
                canvas[destination + 3] = 255;
            }
        }
        let frame = Frame::new(width, height, canvas.clone())
            .map_err(|error| CodecError::Decode(error.to_string()))?;
        frames.push(frame);
        delays_ms.push(u32::from(delay_cs.max(1)) * 10);
        match dispose {
            gif::DisposalMethod::Keep | gif::DisposalMethod::Any => {}
            gif::DisposalMethod::Background => {
                for y in 0..frame_h {
                    let canvas_y = top + y;
                    if canvas_y >= screen_h {
                        continue;
                    }
                    for x in 0..frame_w {
                        let canvas_x = left + x;
                        if canvas_x >= screen_w {
                            continue;
                        }
                        let destination = (canvas_y * screen_w + canvas_x) * 4;
                        canvas[destination..destination + 4].fill(0);
                    }
                }
            }
            gif::DisposalMethod::Previous => {
                if let Some(previous) = previous {
                    canvas = previous;
                }
            }
        }
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "GIF contains no image frames".to_string(),
        ));
    }
    let loop_count = match decoder.repeat() {
        gif::Repeat::Infinite => 0,
        gif::Repeat::Finite(repetitions) => u32::from(repetitions).saturating_add(1),
    };
    Ok(GifAnimation {
        width,
        height,
        loop_count,
        frames,
        delays_ms,
    })
}

fn skip_sub_blocks(bytes: &[u8], mut position: usize) -> Result<usize, CodecError> {
    loop {
        let length = usize::from(
            *bytes
                .get(position)
                .ok_or_else(|| CodecError::Decode("truncated GIF sub-block".to_string()))?,
        );
        position += 1;
        if length == 0 {
            return Ok(position);
        }
        let end = position
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("GIF sub-block size overflows".to_string()))?;
        if end > bytes.len() {
            return Err(CodecError::Decode("truncated GIF sub-block".to_string()));
        }
        position = end;
    }
}

/// Probe an animated or still GIF without decoding LZW pixel data.
pub(crate) fn probe_gif(bytes: &[u8]) -> Result<crate::MediaInfo, CodecError> {
    if bytes.len() > MAX_GIF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "GIF input exceeds the {MAX_GIF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err(CodecError::Decode("not a GIF stream".to_string()));
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]);
    let height = u16::from_le_bytes([bytes[8], bytes[9]]);
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "GIF logical screen has zero dimensions".to_string(),
        ));
    }
    let pixels = validate_screen_pixels(u32::from(width), u32::from(height))
        .map_err(|error| match error {
            CodecError::InvalidFrame(message) => CodecError::Decode(message),
            other => other,
        })?;
    let packed = bytes[10];
    let mut position = 13usize;
    if packed & 0x80 != 0 {
        let entries = 1usize << (u32::from(packed & 0x07) + 1);
        let table_bytes = entries
            .checked_mul(3)
            .ok_or_else(|| CodecError::Decode("GIF color table size overflows".to_string()))?;
        position = position
            .checked_add(table_bytes)
            .ok_or_else(|| CodecError::Decode("GIF color table offset overflows".to_string()))?;
        if position > bytes.len() {
            return Err(CodecError::Decode(
                "truncated GIF global color table".to_string(),
            ));
        }
    }
    let mut frame_count: u64 = 0;
    let mut total_delay_cs: u64 = 0;
    let mut pending_delay_cs: u64 = 0;
    loop {
        let block = *bytes
            .get(position)
            .ok_or_else(|| CodecError::Decode("truncated GIF block stream".to_string()))?;
        position += 1;
        match block {
            0x3b => break,
            0x21 => {
                let label = *bytes
                    .get(position)
                    .ok_or_else(|| CodecError::Decode("truncated GIF extension".to_string()))?;
                position += 1;
                if label == 0xf9 {
                    let length = usize::from(*bytes.get(position).ok_or_else(|| {
                        CodecError::Decode("truncated GIF control extension".to_string())
                    })?);
                    if length >= 4 {
                        let start = position + 1;
                        let end = start.checked_add(length).ok_or_else(|| {
                            CodecError::Decode("GIF control extension overflows".to_string())
                        })?;
                        if end > bytes.len() {
                            return Err(CodecError::Decode(
                                "truncated GIF control extension".to_string(),
                            ));
                        }
                        pending_delay_cs =
                            u64::from(u16::from_le_bytes([bytes[start + 1], bytes[start + 2]]));
                    }
                }
                position = skip_sub_blocks(bytes, position)?;
            }
            0x2c => {
                let descriptor_end = position.checked_add(9).ok_or_else(|| {
                    CodecError::Decode("GIF image descriptor overflows".to_string())
                })?;
                if descriptor_end > bytes.len() {
                    return Err(CodecError::Decode(
                        "truncated GIF image descriptor".to_string(),
                    ));
                }
                let flags = bytes[position + 8];
                position = descriptor_end;
                if flags & 0x80 != 0 {
                    let entries = 1usize << (u32::from(flags & 0x07) + 1);
                    let table_bytes = entries.checked_mul(3).ok_or_else(|| {
                        CodecError::Decode("GIF color table size overflows".to_string())
                    })?;
                    position = position.checked_add(table_bytes).ok_or_else(|| {
                        CodecError::Decode("GIF color table offset overflows".to_string())
                    })?;
                    if position > bytes.len() {
                        return Err(CodecError::Decode(
                            "truncated GIF local color table".to_string(),
                        ));
                    }
                }
                if position >= bytes.len() {
                    return Err(CodecError::Decode("truncated GIF image data".to_string()));
                }
                position += 1;
                position = skip_sub_blocks(bytes, position)?;
                frame_count = frame_count
                    .checked_add(1)
                    .ok_or_else(|| CodecError::Unsupported("GIF frame count overflows".to_string()))?;
                if frame_count > MAX_GIF_FRAMES as u64 {
                    return Err(CodecError::Unsupported(format!(
                        "GIF frame count exceeds the {MAX_GIF_FRAMES}-frame limit"
                    )));
                }
                total_delay_cs = total_delay_cs
                    .checked_add(pending_delay_cs)
                    .ok_or_else(|| CodecError::Unsupported("GIF duration overflows".to_string()))?;
                pending_delay_cs = 0;
                let output_bytes = u128::from(frame_count)
                    .checked_mul(u128::from(pixels))
                    .and_then(|value| value.checked_mul(4))
                    .ok_or_else(|| CodecError::Unsupported("GIF output size overflows".to_string()))?;
                if output_bytes > MAX_GIF_OUTPUT_BYTES as u128 {
                    return Err(CodecError::Unsupported(format!(
                        "GIF RGBA output exceeds the {MAX_GIF_OUTPUT_BYTES}-byte limit"
                    )));
                }
            }
            _ => {
                return Err(CodecError::Decode(format!(
                    "unexpected GIF block 0x{block:02x}"
                )));
            }
        }
    }
    if frame_count == 0 {
        return Err(CodecError::Decode(
            "GIF contains no image frames".to_string(),
        ));
    }
    let duration_ms = total_delay_cs
        .checked_mul(10)
        .ok_or_else(|| CodecError::Unsupported("GIF duration overflows".to_string()))?;
    let mut info = crate::MediaInfo::empty(crate::ContainerFormat::Gif);
    info.width = Some(u32::from(width));
    info.height = Some(u32::from(height));
    info.has_video = true;
    info.video_codec = Some("gif".to_string());
    info.frame_count = Some(frame_count);
    info.duration_ms = Some(duration_ms);
    if total_delay_cs > 0 {
        info.frame_rate = crate::media::reduce_rate(
            u128::from(frame_count) * 100,
            u128::from(total_delay_cs),
        );
    }
    Ok(info)
}
