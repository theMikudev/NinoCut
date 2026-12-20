//! Native QOI ("Quite OK Image") decoder and encoder.
//!
//! Decoding accepts the 14-byte `qoif` header (big-endian width/height,
//! 3 or 4 channels, colorspace 0 sRGB or 1 linear), all six QOI chunk types
//! (INDEX/DIFF/LUMA/RUN/RGB/RGBA), and requires the exact 8-byte end marker
//! with no trailing bytes. Pixels decode to straight-alpha RGBA8; the
//! colorspace flag is reported by probing but pixel values are never
//! converted. Channels=3 streams produce opaque alpha 255 through their RGB
//! opcodes; channels=4 streams preserve all alpha opcodes exactly.
//!
//! Encoding writes a deterministic standard QOI stream with colorspace 0
//! (sRGB), channels 3 when every alpha byte is 255 and channels 4 otherwise,
//! using the standard 64-entry running index, RUN/INDEX/DIFF/LUMA/RGB/RGBA
//! choices, and the `00 00 00 00 00 00 00 01` end marker. The codec is
//! lossless for every RGBA8 input: encode/decode roundtrips compare equal.
//!
//! Malformed or truncated input (bad magic, invalid header values, truncated
//! opcodes, runs past the pixel count, missing/invalid end marker, or trailing
//! bytes) returns `CodecError::Decode`. Resource limits return
//! `CodecError::Unsupported`: 256 MiB input/output, 16,384 pixels per side,
//! and 64 Mi pixels.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported QOI side length in pixels.
pub const MAX_QOI_DIMENSION: u32 = 16_384;
/// Maximum supported QOI pixel count.
pub const MAX_QOI_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted QOI input size in bytes.
pub const MAX_QOI_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced QOI output size in bytes.
pub const MAX_QOI_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

/// Four-byte QOI file magic.
pub(crate) const QOI_MAGIC: &[u8; 4] = b"qoif";

const QOI_HEADER_BYTES: usize = 14;
const QOI_END_MARKER: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];

const QOI_OP_INDEX: u8 = 0x00;
const QOI_OP_DIFF: u8 = 0x40;
const QOI_OP_LUMA: u8 = 0x80;
const QOI_OP_RUN: u8 = 0xC0;
const QOI_OP_RGB: u8 = 0xFE;
const QOI_OP_RGBA: u8 = 0xFF;
const QOI_MASK_2: u8 = 0xC0;

const QOI_COLORS_TAG_SRGB: u8 = 0;
const QOI_COLORS_TAG_LINEAR: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QoiHeader {
    width: u32,
    height: u32,
    channels: u8,
    colorspace: u8,
    pixels: u64,
}

impl QoiHeader {
    fn colorspace_label(self) -> &'static str {
        if self.colorspace == QOI_COLORS_TAG_LINEAR {
            "linear"
        } else {
            "srgb"
        }
    }

    fn color_type_label(self) -> &'static str {
        if self.channels == 4 {
            "rgba"
        } else {
            "rgb"
        }
    }
}

fn qoi_hash(pixel: [u8; 4]) -> usize {
    (usize::from(pixel[0]) * 3
        + usize::from(pixel[1]) * 5
        + usize::from(pixel[2]) * 7
        + usize::from(pixel[3]) * 11)
        % 64
}

fn parse_qoi_header(bytes: &[u8]) -> Result<QoiHeader, CodecError> {
    if bytes.len() > MAX_QOI_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "QOI input exceeds the {MAX_QOI_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < QOI_HEADER_BYTES {
        return Err(CodecError::Decode(
            "truncated QOI header (need 14 bytes)".to_string(),
        ));
    }
    if &bytes[0..4] != QOI_MAGIC {
        return Err(CodecError::Decode(
            "not a QOI stream (missing 'qoif' magic)".to_string(),
        ));
    }
    let width = u32::from_be_bytes(
        bytes[4..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated QOI width".to_string()))?,
    );
    let height = u32::from_be_bytes(
        bytes[8..12]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated QOI height".to_string()))?,
    );
    let channels = bytes[12];
    let colorspace = bytes[13];
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "QOI dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_QOI_DIMENSION || height > MAX_QOI_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "QOI dimensions exceed the {MAX_QOI_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("QOI pixel count overflows".to_string()))?;
    if pixels > MAX_QOI_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "QOI dimensions exceed the {MAX_QOI_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("QOI RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_QOI_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "QOI RGBA output exceeds the {MAX_QOI_OUTPUT_BYTES}-byte limit"
        )));
    }
    if channels != 3 && channels != 4 {
        return Err(CodecError::Decode(format!(
            "QOI channels must be 3 or 4, got {channels}"
        )));
    }
    if colorspace != QOI_COLORS_TAG_SRGB && colorspace != QOI_COLORS_TAG_LINEAR {
        return Err(CodecError::Decode(format!(
            "QOI colorspace must be 0 (sRGB) or 1 (linear), got {colorspace}"
        )));
    }
    Ok(QoiHeader {
        width,
        height,
        channels,
        colorspace,
        pixels,
    })
}

fn read_opcode_byte(bytes: &[u8], position: &mut usize, what: &str) -> Result<u8, CodecError> {
    let value = *bytes
        .get(*position)
        .ok_or_else(|| CodecError::Decode(format!("truncated QOI {what}")))?;
    *position += 1;
    Ok(value)
}

/// Decode a QOI stream into an RGBA8 frame with straight alpha.
///
/// The header is validated and its dimensions are bounded before the output
/// buffer is allocated. The exact 8-byte end marker must follow the decoded
/// pixels with no trailing bytes. Malformed/truncated streams return
/// `CodecError::Decode`; resource limits return `CodecError::Unsupported`.
pub fn decode_qoi(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_qoi_header(bytes)?;
    let total_pixels = usize::try_from(header.pixels)
        .map_err(|_| CodecError::Unsupported("QOI pixel count overflows usize".to_string()))?;
    let output_len = total_pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("QOI RGBA output size overflows".to_string()))?;
    let mut rgba = Vec::with_capacity(output_len);
    let mut index = [[0u8; 4]; 64];
    let mut pixel = [0u8, 0, 0, 255];
    let mut position = QOI_HEADER_BYTES;
    let mut decoded = 0usize;
    while decoded < total_pixels {
        let byte = read_opcode_byte(bytes, &mut position, "chunk")?;
        let mut run = 1usize;
        if byte == QOI_OP_RGB {
            pixel[0] = read_opcode_byte(bytes, &mut position, "RGB red")?;
            pixel[1] = read_opcode_byte(bytes, &mut position, "RGB green")?;
            pixel[2] = read_opcode_byte(bytes, &mut position, "RGB blue")?;
        } else if byte == QOI_OP_RGBA {
            pixel[0] = read_opcode_byte(bytes, &mut position, "RGBA red")?;
            pixel[1] = read_opcode_byte(bytes, &mut position, "RGBA green")?;
            pixel[2] = read_opcode_byte(bytes, &mut position, "RGBA blue")?;
            pixel[3] = read_opcode_byte(bytes, &mut position, "RGBA alpha")?;
        } else {
            match byte & QOI_MASK_2 {
                QOI_OP_INDEX => {
                    pixel = index[usize::from(byte & 0x3F)];
                }
                QOI_OP_DIFF => {
                    let dr = ((byte >> 4) & 0x03) as i16 - 2;
                    let dg = ((byte >> 2) & 0x03) as i16 - 2;
                    let db = (byte & 0x03) as i16 - 2;
                    pixel[0] = pixel[0].wrapping_add(dr as i8 as u8);
                    pixel[1] = pixel[1].wrapping_add(dg as i8 as u8);
                    pixel[2] = pixel[2].wrapping_add(db as i8 as u8);
                }
                QOI_OP_LUMA => {
                    let second = read_opcode_byte(bytes, &mut position, "LUMA byte")?;
                    let dg = i16::from(byte & 0x3F) - 32;
                    let dr_dg = i16::from((second >> 4) & 0x0F) - 8;
                    let db_dg = i16::from(second & 0x0F) - 8;
                    pixel[0] = pixel[0].wrapping_add((dg + dr_dg) as i8 as u8);
                    pixel[1] = pixel[1].wrapping_add(dg as i8 as u8);
                    pixel[2] = pixel[2].wrapping_add((dg + db_dg) as i8 as u8);
                }
                QOI_OP_RUN => {
                    run = usize::from(byte & 0x3F) + 1;
                }
                _ => {
                    return Err(CodecError::Decode(
                        "invalid QOI opcode".to_string(),
                    ));
                }
            }
        }
        if run > total_pixels - decoded {
            return Err(CodecError::Decode(
                "QOI RUN exceeds the remaining pixel count".to_string(),
            ));
        }
        for _ in 0..run {
            rgba.extend_from_slice(&pixel);
        }
        index[qoi_hash(pixel)] = pixel;
        decoded += run;
    }
    if header.channels == 3
        && rgba
            .chunks_exact(4)
            .any(|decoded_pixel| decoded_pixel[3] != 255)
    {
        return Err(CodecError::Decode(
            "QOI 3-channel stream contains non-opaque alpha".to_string(),
        ));
    }
    let remaining = bytes
        .get(position..)
        .ok_or_else(|| CodecError::Decode("truncated QOI end marker".to_string()))?;
    if remaining.len() < QOI_END_MARKER.len() {
        return Err(CodecError::Decode(
            "truncated QOI end marker".to_string(),
        ));
    }
    if remaining.len() > QOI_END_MARKER.len() {
        return Err(CodecError::Decode(format!(
            "QOI stream has {} trailing byte(s) after the end marker",
            remaining.len() - QOI_END_MARKER.len()
        )));
    }
    if remaining != &QOI_END_MARKER {
        return Err(CodecError::Decode(
            "invalid QOI end marker".to_string(),
        ));
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn push_qoi_bytes(bytes: &mut Vec<u8>, extra: &[u8]) -> Result<(), CodecError> {
    let new_len = bytes
        .len()
        .checked_add(extra.len())
        .ok_or_else(|| CodecError::Unsupported("QOI output size overflows".to_string()))?;
    if new_len > MAX_QOI_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "QOI output exceeds the {MAX_QOI_OUTPUT_BYTES}-byte limit"
        )));
    }
    bytes.extend_from_slice(extra);
    Ok(())
}

fn push_qoi_byte(bytes: &mut Vec<u8>, byte: u8) -> Result<(), CodecError> {
    push_qoi_bytes(bytes, &[byte])
}

/// Encode an RGBA8 frame as a deterministic, lossless QOI stream.
///
/// The header uses colorspace 0 (sRGB) and channels 3 when all alpha bytes are
/// 255 or channels 4 otherwise. The encoder uses the standard 64-entry index
/// table and INDEX/DIFF/LUMA/RUN/RGB/RGBA opcodes, emits the 8-byte end
/// marker, and preserves straight alpha exactly for channels=4 frames.
/// Encoding is bounded to 256 MiB output, 16,384 pixels per side, and 64 Mi
/// pixels; oversized frames or encoded output return `CodecError::Unsupported`.
pub fn encode_qoi(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "QOI dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_QOI_DIMENSION || height > MAX_QOI_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "QOI dimensions exceed the {MAX_QOI_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("QOI pixel count overflows".to_string()))?;
    if pixels > MAX_QOI_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "QOI dimensions exceed the {MAX_QOI_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("QOI RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_QOI_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "QOI RGBA output exceeds the {MAX_QOI_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "QOI frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let has_alpha = rgba.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let channels = if has_alpha { 4u8 } else { 3u8 };
    let mut bytes = Vec::new();
    let mut header = [0u8; QOI_HEADER_BYTES];
    header[0..4].copy_from_slice(QOI_MAGIC);
    header[4..8].copy_from_slice(&width.to_be_bytes());
    header[8..12].copy_from_slice(&height.to_be_bytes());
    header[12] = channels;
    header[13] = QOI_COLORS_TAG_SRGB;
    push_qoi_bytes(&mut bytes, &header)?;

    let total_pixels = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("QOI pixel count overflows usize".to_string()))?;
    let mut index = [[0u8; 4]; 64];
    let mut previous = [0u8, 0, 0, 255];
    let mut run = 0u8;
    for pixel_index in 0..total_pixels {
        let offset = pixel_index * 4;
        let pixel = [
            rgba[offset],
            rgba[offset + 1],
            rgba[offset + 2],
            rgba[offset + 3],
        ];
        if pixel == previous {
            run += 1;
            if run == 62 || pixel_index + 1 == total_pixels {
                push_qoi_byte(&mut bytes, QOI_OP_RUN | (run - 1))?;
                run = 0;
            }
        } else {
            if run > 0 {
                push_qoi_byte(&mut bytes, QOI_OP_RUN | (run - 1))?;
                run = 0;
            }
            let slot = qoi_hash(pixel);
            if index[slot] == pixel {
                push_qoi_byte(&mut bytes, QOI_OP_INDEX | slot as u8)?;
            } else {
                index[slot] = pixel;
                if pixel[3] == previous[3] {
                    let dr = i16::from(pixel[0]) - i16::from(previous[0]);
                    let dg = i16::from(pixel[1]) - i16::from(previous[1]);
                    let db = i16::from(pixel[2]) - i16::from(previous[2]);
                    if (-2..=1).contains(&dr) && (-2..=1).contains(&dg) && (-2..=1).contains(&db) {
                        let opcode = QOI_OP_DIFF
                            | (((dr + 2) as u8) << 4)
                            | (((dg + 2) as u8) << 2)
                            | (db + 2) as u8;
                        push_qoi_byte(&mut bytes, opcode)?;
                    } else if (-32..=31).contains(&dg)
                        && (-8..=7).contains(&(dr - dg))
                        && (-8..=7).contains(&(db - dg))
                    {
                        push_qoi_byte(&mut bytes, QOI_OP_LUMA | (dg + 32) as u8)?;
                        let second = ((((dr - dg) + 8) as u8) << 4) | ((db - dg) + 8) as u8;
                        push_qoi_byte(&mut bytes, second)?;
                    } else {
                        push_qoi_bytes(&mut bytes, &[QOI_OP_RGB, pixel[0], pixel[1], pixel[2]])?;
                    }
                } else {
                    push_qoi_bytes(
                        &mut bytes,
                        &[QOI_OP_RGBA, pixel[0], pixel[1], pixel[2], pixel[3]],
                    )?;
                }
            }
        }
        previous = pixel;
    }
    push_qoi_bytes(&mut bytes, &QOI_END_MARKER)?;
    Ok(bytes)
}

/// Probe a QOI stream without allocating its pixels.
pub(crate) fn probe_qoi(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_qoi_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Qoi);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("qoi".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_color_type = Some(header.color_type_label().to_string());
    info.image_channels = Some(header.channels);
    info.image_colorspace = Some(header.colorspace_label().to_string());
    Ok(info)
}
