//! Native ICO and CUR decoder and encoders.
//!
//! Decoding supports ICO (type 1) icons and CUR (type 2) cursors with one or
//! more entries. Each entry payload may be an embedded PNG stream (decoded
//! through the native PNG decoder) or an uncompressed BITMAPINFOHEADER DIB
//! (1/4/8-bit palette, 24-bit BGR, or 32-bit BGRA with optional 1-bit AND
//! mask). Every directory entry is structurally validated before decoding; CUR
//! directory entries carry hotspot x/y instead of planes/bit depth, and each
//! hotspot is validated to lie inside the entry image bounds before being
//! ignored for selection and rendering (hotspots are not exposed in probe).
//! The deterministic selection rule is: largest pixel area, then highest actual
//! bit depth (PNG entries count as 32-bit RGBA8, DIB entries use biBitCount),
//! then lowest directory index. Unknown container types and unsupported DIB
//! depths/compression/header sizes return typed unsupported errors.
//!
//! Encoding writes a deterministic single-entry ICO or CUR containing one
//! PNG-compressed 32-bit RGBA8 image for any frame with both sides in 1..=256
//! pixels, preserving alpha exactly. CUR encoding takes a hotspot coordinate
//! validated inside the frame. Input/output are bounded to 256 MiB, 256
//! entries, and 256 pixels per side.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported ICO side length in pixels.
pub const MAX_ICO_DIMENSION: u32 = 256;
/// Maximum supported ICO directory entry count.
pub const MAX_ICO_ENTRIES: usize = 256;
/// Maximum accepted ICO input size in bytes.
pub const MAX_ICO_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced ICO output size in bytes.
pub const MAX_ICO_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const ICONDIR_SIZE: usize = 6;
const ICONDIRENTRY_SIZE: usize = 16;
const DIB_HEADER_SIZE: u32 = 40;
const BI_RGB: u32 = 0;

#[derive(Clone, Debug)]
struct IcoDib {
    width: u32,
    height: u32,
    bits_per_pixel: u16,
    palette_count: usize,
    palette_offset: usize,
    pixel_offset: usize,
    row_stride: usize,
    and_offset: Option<usize>,
    and_stride: usize,
}

#[derive(Clone, Debug)]
enum IcoEntryKind {
    Png,
    Dib(IcoDib),
}

#[derive(Clone, Debug)]
struct IcoEntry<'a> {
    width: u32,
    height: u32,
    depth: u16,
    payload: &'a [u8],
    kind: IcoEntryKind,
}

struct IcoFile<'a> {
    entries: Vec<IcoEntry<'a>>,
    selected: usize,
    cursor: bool,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, CodecError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| CodecError::Decode("ICO header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated ICO header".to_string()))?;
    let array: [u8; 2] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated ICO header".to_string()))?;
    Ok(u16::from_le_bytes(array))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("ICO header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated ICO header".to_string()))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated ICO header".to_string()))?;
    Ok(u32::from_le_bytes(array))
}

fn read_i32_le(bytes: &[u8], offset: usize) -> Result<i32, CodecError> {
    read_u32_le(bytes, offset).map(|value| value as i32)
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("ICO PNG header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated ICO PNG entry".to_string()))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated ICO PNG entry".to_string()))?;
    Ok(u32::from_be_bytes(array))
}

fn validate_png_entry(
    payload: &[u8],
    entry_width: u32,
    entry_height: u32,
) -> Result<(), CodecError> {
    if payload.len() < 33 {
        return Err(CodecError::Decode(
            "truncated ICO PNG entry".to_string(),
        ));
    }
    if !payload.starts_with(&PNG_MAGIC) {
        return Err(CodecError::Decode(
            "ICO PNG entry is missing the PNG signature".to_string(),
        ));
    }
    if read_u32_be(payload, 8)? != 13 || payload.get(12..16) != Some(&b"IHDR"[..]) {
        return Err(CodecError::Decode(
            "ICO PNG entry is missing its IHDR chunk".to_string(),
        ));
    }
    let width = read_u32_be(payload, 16)?;
    let height = read_u32_be(payload, 20)?;
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "ICO PNG entry dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_ICO_DIMENSION || height > MAX_ICO_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "ICO PNG entry dimensions exceed the {MAX_ICO_DIMENSION}-pixel side limit"
        )));
    }
    if width != entry_width || height != entry_height {
        return Err(CodecError::Decode(
            "ICO PNG entry dimensions do not match the directory entry".to_string(),
        ));
    }
    Ok(())
}

fn parse_dib_entry(
    payload: &[u8],
    entry_width: u32,
    entry_height: u32,
) -> Result<IcoDib, CodecError> {
    if payload.len() < DIB_HEADER_SIZE as usize {
        return Err(CodecError::Decode(
            "truncated ICO DIB header".to_string(),
        ));
    }
    let dib_size = read_u32_le(payload, 0)?;
    if dib_size != DIB_HEADER_SIZE {
        return Err(CodecError::Unsupported(format!(
            "ICO DIB header size {dib_size} is not supported; only BITMAPINFOHEADER (40 bytes) is supported"
        )));
    }
    let width = read_i32_le(payload, 4)?;
    if width <= 0 {
        return Err(CodecError::Decode(
            "ICO DIB width must be positive".to_string(),
        ));
    }
    let width = width as u32;
    if width != entry_width {
        return Err(CodecError::Decode(
            "ICO DIB width does not match the directory entry".to_string(),
        ));
    }
    let height_raw = read_i32_le(payload, 8)?;
    if height_raw < 0 {
        return Err(CodecError::Unsupported(
            "ICO DIB top-down (negative height) is not supported".to_string(),
        ));
    }
    if height_raw == 0 {
        return Err(CodecError::Decode(
            "ICO DIB height must be positive".to_string(),
        ));
    }
    if read_u16_le(payload, 12)? != 1 {
        return Err(CodecError::Decode(
            "ICO DIB planes must be 1".to_string(),
        ));
    }
    let bits_per_pixel = read_u16_le(payload, 14)?;
    if !matches!(bits_per_pixel, 1 | 4 | 8 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "ICO DIB bit depth {bits_per_pixel} is not supported; supported depths are 1, 4, 8, 24, and 32"
        )));
    }
    let compression = read_u32_le(payload, 18)?;
    if compression != BI_RGB {
        return Err(CodecError::Unsupported(format!(
            "ICO DIB compression {compression} is not supported; only uncompressed BI_RGB is supported"
        )));
    }
    let doubled_height = entry_height
        .checked_mul(2)
        .ok_or_else(|| CodecError::Decode("ICO DIB height overflows".to_string()))?;
    let has_and_mask = if height_raw as u32 == doubled_height {
        true
    } else if height_raw as u32 == entry_height && bits_per_pixel == 32 {
        false
    } else {
        return Err(CodecError::Decode(
            "ICO DIB height must equal twice the directory height (or the directory height for 32-bit DIB entries)"
                .to_string(),
        ));
    };
    let clr_used = read_u32_le(payload, 32)?;
    let palette_count = if bits_per_pixel <= 8 {
        let maximum = 1usize
            .checked_shl(u32::from(bits_per_pixel))
            .ok_or_else(|| CodecError::Decode("ICO DIB color table size overflows".to_string()))?;
        let count = if clr_used == 0 {
            maximum
        } else {
            usize::try_from(clr_used)
                .map_err(|_| CodecError::Decode("ICO DIB color table size overflows".to_string()))?
        };
        if count == 0 || count > maximum {
            return Err(CodecError::Decode(format!(
                "ICO DIB color table has invalid entry count {count}"
            )));
        }
        count
    } else {
        0
    };
    let palette_offset = DIB_HEADER_SIZE as usize;
    let palette_bytes = palette_count
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("ICO DIB color table size overflows".to_string()))?;
    let pixel_offset = palette_offset
        .checked_add(palette_bytes)
        .ok_or_else(|| CodecError::Decode("ICO DIB pixel data offset overflows".to_string()))?;
    let row_bits = u64::from(entry_width)
        .checked_mul(u64::from(bits_per_pixel))
        .ok_or_else(|| CodecError::Decode("ICO DIB row size overflows".to_string()))?;
    let row_stride = usize::try_from(
        row_bits
            .checked_add(31)
            .ok_or_else(|| CodecError::Decode("ICO DIB row size overflows".to_string()))?
            / 32
            * 4,
    )
    .map_err(|_| CodecError::Decode("ICO DIB row stride overflows".to_string()))?;
    let xor_bytes = row_stride
        .checked_mul(entry_height as usize)
        .ok_or_else(|| CodecError::Decode("ICO DIB pixel data size overflows".to_string()))?;
    let and_stride_u64 = u64::from(entry_width)
        .checked_add(31)
        .ok_or_else(|| CodecError::Decode("ICO DIB mask stride overflows".to_string()))?
        / 32
        * 4;
    let and_stride = usize::try_from(and_stride_u64)
        .map_err(|_| CodecError::Decode("ICO DIB mask stride overflows".to_string()))?;
    let and_bytes = if has_and_mask {
        and_stride
            .checked_mul(entry_height as usize)
            .ok_or_else(|| CodecError::Decode("ICO DIB mask size overflows".to_string()))?
    } else {
        0
    };
    let and_offset = pixel_offset
        .checked_add(xor_bytes)
        .ok_or_else(|| CodecError::Decode("ICO DIB mask offset overflows".to_string()))?;
    let total_bytes = and_offset
        .checked_add(and_bytes)
        .ok_or_else(|| CodecError::Decode("ICO DIB size overflows".to_string()))?;
    if total_bytes > payload.len() {
        return Err(CodecError::Decode(
            "truncated ICO DIB pixel data".to_string(),
        ));
    }
    Ok(IcoDib {
        width: entry_width,
        height: entry_height,
        bits_per_pixel,
        palette_count,
        palette_offset,
        pixel_offset,
        row_stride,
        and_offset: if has_and_mask {
            Some(and_offset)
        } else {
            None
        },
        and_stride,
    })
}

fn parse_ico(bytes: &[u8]) -> Result<IcoFile<'_>, CodecError> {
    if bytes.len() > MAX_ICO_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "ICO input exceeds the {MAX_ICO_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < ICONDIR_SIZE {
        return Err(CodecError::Decode("truncated ICO header".to_string()));
    }
    if read_u16_le(bytes, 0)? != 0 {
        return Err(CodecError::Decode(
            "ICO reserved field must be zero".to_string(),
        ));
    }
    let icon_type = read_u16_le(bytes, 2)?;
    let cursor = match icon_type {
        1 => false,
        2 => true,
        other => {
            return Err(CodecError::Unsupported(format!(
                "ICO container type {other} is not supported; only ICO (type 1) and CUR (type 2) are supported"
            )));
        }
    };
    let count = usize::from(read_u16_le(bytes, 4)?);
    if count == 0 {
        return Err(CodecError::Decode(
            "ICO contains no entries".to_string(),
        ));
    }
    if count > MAX_ICO_ENTRIES {
        return Err(CodecError::Unsupported(format!(
            "ICO entry count {count} exceeds the {MAX_ICO_ENTRIES}-entry limit"
        )));
    }
    let directory_end = ICONDIR_SIZE
        .checked_add(
            count
                .checked_mul(ICONDIRENTRY_SIZE)
                .ok_or_else(|| CodecError::Decode("ICO directory size overflows".to_string()))?,
        )
        .ok_or_else(|| CodecError::Decode("ICO directory size overflows".to_string()))?;
    if directory_end > bytes.len() {
        return Err(CodecError::Decode("truncated ICO directory".to_string()));
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let base = ICONDIR_SIZE + index * ICONDIRENTRY_SIZE;
        let width_byte = *bytes
            .get(base)
            .ok_or_else(|| CodecError::Decode("truncated ICO directory".to_string()))?;
        let height_byte = *bytes
            .get(base + 1)
            .ok_or_else(|| CodecError::Decode("truncated ICO directory".to_string()))?;
        let reserved = *bytes
            .get(base + 3)
            .ok_or_else(|| CodecError::Decode("truncated ICO directory".to_string()))?;
        if reserved != 0 {
            return Err(CodecError::Decode(format!(
                "ICO entry {index} reserved field must be zero"
            )));
        }
        let width = if width_byte == 0 {
            MAX_ICO_DIMENSION
        } else {
            u32::from(width_byte)
        };
        let height = if height_byte == 0 {
            MAX_ICO_DIMENSION
        } else {
            u32::from(height_byte)
        };
        if cursor {
            let hotspot_x = u32::from(read_u16_le(bytes, base + 4)?);
            let hotspot_y = u32::from(read_u16_le(bytes, base + 6)?);
            if hotspot_x >= width || hotspot_y >= height {
                return Err(CodecError::Decode(format!(
                    "CUR entry {index} hotspot ({hotspot_x},{hotspot_y}) is outside the {width}x{height} image"
                )));
            }
        }
        let size = usize::try_from(read_u32_le(bytes, base + 8)?)
            .map_err(|_| CodecError::Decode("ICO entry size overflows".to_string()))?;
        let offset = usize::try_from(read_u32_le(bytes, base + 12)?)
            .map_err(|_| CodecError::Decode("ICO entry offset overflows".to_string()))?;
        if size == 0 {
            return Err(CodecError::Decode(format!(
                "ICO entry {index} has zero-length data"
            )));
        }
        if offset < directory_end {
            return Err(CodecError::Decode(format!(
                "ICO entry {index} data overlaps the directory"
            )));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("ICO entry offset overflows".to_string()))?;
        let payload = bytes.get(offset..end).ok_or_else(|| {
            CodecError::Decode(format!("ICO entry {index} data is truncated"))
        })?;
        let (kind, depth) = if payload.len() >= PNG_MAGIC.len() && payload.starts_with(&PNG_MAGIC)
        {
            validate_png_entry(payload, width, height)?;
            (IcoEntryKind::Png, 32u16)
        } else {
            let dib = parse_dib_entry(payload, width, height)?;
            let depth = dib.bits_per_pixel;
            (IcoEntryKind::Dib(dib), depth)
        };
        entries.push(IcoEntry {
            width,
            height,
            depth,
            payload,
            kind,
        });
    }
    let mut selected = 0usize;
    let mut best_area = 0u64;
    let mut best_depth = 0u16;
    for (index, entry) in entries.iter().enumerate() {
        let area = u64::from(entry.width) * u64::from(entry.height);
        if index == 0 || area > best_area || (area == best_area && entry.depth > best_depth) {
            selected = index;
            best_area = area;
            best_depth = entry.depth;
        }
    }
    Ok(IcoFile {
        entries,
        selected,
        cursor,
    })
}

fn decode_dib(payload: &[u8], dib: &IcoDib) -> Result<Frame, CodecError> {
    let palette: Vec<[u8; 4]> = if dib.bits_per_pixel <= 8 {
        let mut entries = Vec::with_capacity(dib.palette_count);
        for index in 0..dib.palette_count {
            let offset = dib
                .palette_offset
                .checked_add(index * 4)
                .ok_or_else(|| CodecError::Decode("ICO DIB palette offset overflows".to_string()))?;
            let blue = *payload
                .get(offset)
                .ok_or_else(|| CodecError::Decode("truncated ICO DIB palette".to_string()))?;
            let green = *payload
                .get(offset + 1)
                .ok_or_else(|| CodecError::Decode("truncated ICO DIB palette".to_string()))?;
            let red = *payload
                .get(offset + 2)
                .ok_or_else(|| CodecError::Decode("truncated ICO DIB palette".to_string()))?;
            entries.push([red, green, blue, 255]);
        }
        entries
    } else {
        Vec::new()
    };
    let width = dib.width as usize;
    let height = dib.height as usize;
    let mut any_alpha_nonzero = false;
    if dib.bits_per_pixel == 32 {
        'scan: for file_y in 0..height {
            let row_start = dib
                .pixel_offset
                .checked_add(file_y * dib.row_stride)
                .ok_or_else(|| CodecError::Decode("ICO DIB row offset overflows".to_string()))?;
            let row = payload
                .get(row_start..row_start + dib.row_stride)
                .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
            for x in 0..width {
                let alpha = *row
                    .get(x * 4 + 3)
                    .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                if alpha != 0 {
                    any_alpha_nonzero = true;
                    break 'scan;
                }
            }
        }
    }
    let mut rgba = vec![0u8; width * height * 4];
    let mask_bits: u8 = if dib.bits_per_pixel <= 8 {
        ((1u16 << dib.bits_per_pixel) - 1) as u8
    } else {
        0
    };
    for file_y in 0..height {
        let out_y = height - 1 - file_y;
        let row_start = dib
            .pixel_offset
            .checked_add(file_y * dib.row_stride)
            .ok_or_else(|| CodecError::Decode("ICO DIB row offset overflows".to_string()))?;
        let row = payload
            .get(row_start..row_start + dib.row_stride)
            .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
        let and_row = if let Some(and_offset) = dib.and_offset {
            let start = and_offset
                .checked_add(file_y * dib.and_stride)
                .ok_or_else(|| CodecError::Decode("ICO DIB mask offset overflows".to_string()))?;
            Some(
                payload
                    .get(start..start + dib.and_stride)
                    .ok_or_else(|| CodecError::Decode("truncated ICO DIB mask".to_string()))?,
            )
        } else {
            None
        };
        for x in 0..width {
            let mask_transparent = if let Some(and_row) = and_row {
                let byte = *and_row
                    .get(x / 8)
                    .ok_or_else(|| CodecError::Decode("truncated ICO DIB mask".to_string()))?;
                byte & (0x80 >> (x % 8)) != 0
            } else {
                false
            };
            let pixel = match dib.bits_per_pixel {
                32 => {
                    let offset = x * 4;
                    let blue = *row
                        .get(offset)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let green = *row
                        .get(offset + 1)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let red = *row
                        .get(offset + 2)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let alpha_byte = *row
                        .get(offset + 3)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let alpha = if any_alpha_nonzero {
                        alpha_byte
                    } else if dib.and_offset.is_some() && mask_transparent {
                        0
                    } else {
                        255
                    };
                    [red, green, blue, alpha]
                }
                24 => {
                    let offset = x * 3;
                    let blue = *row
                        .get(offset)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let green = *row
                        .get(offset + 1)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let red = *row
                        .get(offset + 2)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let alpha = if mask_transparent { 0 } else { 255 };
                    [red, green, blue, alpha]
                }
                1 | 4 | 8 => {
                    let bit_offset = x * usize::from(dib.bits_per_pixel);
                    let byte_index = bit_offset / 8;
                    let bit_in_byte = bit_offset % 8;
                    let shift = 8usize
                        .saturating_sub(usize::from(dib.bits_per_pixel))
                        .saturating_sub(bit_in_byte);
                    let byte = *row
                        .get(byte_index)
                        .ok_or_else(|| CodecError::Decode("truncated ICO DIB pixel data".to_string()))?;
                    let palette_index = usize::from((byte >> shift) & mask_bits);
                    let entry = palette.get(palette_index).ok_or_else(|| {
                        CodecError::Decode(format!(
                            "ICO palette index {palette_index} is out of range"
                        ))
                    })?;
                    let alpha = if mask_transparent { 0 } else { 255 };
                    [entry[0], entry[1], entry[2], alpha]
                }
                other => {
                    return Err(CodecError::Unsupported(format!(
                        "ICO DIB bit depth {other} is not supported"
                    )));
                }
            };
            let destination = (out_y * width + x) * 4;
            let slot = rgba
                .get_mut(destination..destination + 4)
                .ok_or_else(|| CodecError::Decode("ICO output buffer is too small".to_string()))?;
            slot.copy_from_slice(&pixel);
        }
    }
    Frame::new(dib.width, dib.height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

fn decode_parsed(parsed: &IcoFile<'_>) -> Result<Frame, CodecError> {
    let entry = parsed.entries.get(parsed.selected).ok_or_else(|| {
        CodecError::Decode("ICO has no selectable entry".to_string())
    })?;
    match &entry.kind {
        IcoEntryKind::Png => {
            let frame = crate::decode_png(entry.payload)?;
            if frame.width() != entry.width || frame.height() != entry.height() {
                return Err(CodecError::Decode(
                    "ICO PNG entry dimensions do not match the directory entry".to_string(),
                ));
            }
            Ok(frame)
        }
        IcoEntryKind::Dib(dib) => decode_dib(entry.payload, dib),
    }
}

/// Decode an ICO (type 1) or CUR (type 2) stream into one RGBA8 frame using
/// the deterministic selection rule.
///
/// CUR hotspots are parsed and validated against their entry bounds, then
/// ignored for entry selection and pixel decoding.
pub fn decode_ico(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_ico(bytes)?;
    decode_parsed(&parsed)
}

/// Decode a CUR (type 2) stream into one RGBA8 frame using the same
/// deterministic selection rule as ICO.
///
/// Type 1 ICO input is rejected as a typed decode error.
pub fn decode_cur(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_ico(bytes)?;
    if !parsed.cursor {
        return Err(CodecError::Decode(
            "CUR decoder requires a type 2 cursor stream, got ICO (type 1)".to_string(),
        ));
    }
    decode_parsed(&parsed)
}

fn encode_single_png_icon(
    frame: &Frame,
    hotspot: Option<(u16, u16)>,
    label: &str,
) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{label} dimensions must be positive"
        )));
    }
    if width > MAX_ICO_DIMENSION || height > MAX_ICO_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "{label} dimensions exceed the {MAX_ICO_DIMENSION}-pixel side limit"
        )));
    }
    if let Some((hotspot_x, hotspot_y)) = hotspot {
        if u32::from(hotspot_x) >= width || u32::from(hotspot_y) >= height {
            return Err(CodecError::InvalidFrame(format!(
                "CUR hotspot ({hotspot_x},{hotspot_y}) is outside the {width}x{height} image"
            )));
        }
    }
    let png = crate::encode_png(frame)?;
    let total_bytes = 22u64
        .checked_add(png.len() as u64)
        .ok_or_else(|| CodecError::Unsupported(format!("{label} output size overflows")))?;
    if total_bytes > MAX_ICO_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "{label} output exceeds the {MAX_ICO_OUTPUT_BYTES}-byte limit"
        )));
    }
    let entry_size = u32::try_from(png.len())
        .map_err(|_| CodecError::Unsupported(format!("{label} PNG entry exceeds 4 GiB")))?;
    let width_byte = if width == MAX_ICO_DIMENSION {
        0
    } else {
        u8::try_from(width)
            .map_err(|_| CodecError::Unsupported(format!("{label} width exceeds 256")))?
    };
    let height_byte = if height == MAX_ICO_DIMENSION {
        0
    } else {
        u8::try_from(height)
            .map_err(|_| CodecError::Unsupported(format!("{label} height exceeds 256")))?
    };
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported(format!("{label} output size overflows")))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&(if hotspot.is_some() { 2u16 } else { 1u16 }).to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.push(width_byte);
    bytes.push(height_byte);
    bytes.push(0);
    bytes.push(0);
    if let Some((hotspot_x, hotspot_y)) = hotspot {
        bytes.extend_from_slice(&hotspot_x.to_le_bytes());
        bytes.extend_from_slice(&hotspot_y.to_le_bytes());
    } else {
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
    }
    bytes.extend_from_slice(&entry_size.to_le_bytes());
    bytes.extend_from_slice(&22u32.to_le_bytes());
    bytes.extend_from_slice(&png);
    Ok(bytes)
}

/// Encode an RGBA8 frame as a deterministic single-entry PNG-compressed ICO.
///
/// Both dimensions must be in 1..=256 pixels; icons may be non-square. The
/// output stores a 32-bit RGBA8 PNG entry, preserving alpha exactly. Oversize
/// frames return `CodecError::Unsupported`.
pub fn encode_ico(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    encode_single_png_icon(frame, None, "ICO")
}

/// Encode an RGBA8 frame as a deterministic single-entry PNG-compressed CUR
/// (type 2) cursor with the given hotspot in pixel coordinates.
///
/// Both dimensions must be in 1..=256 pixels; cursors may be non-square. The
/// hotspot must satisfy `hotspot_x < width` and `hotspot_y < height`
/// (otherwise `CodecError::InvalidFrame`), and is stored in the directory
/// entry. The output stores a 32-bit RGBA8 PNG entry, preserving alpha
/// exactly. Oversize frames return `CodecError::Unsupported`.
pub fn encode_cur(
    frame: &Frame,
    hotspot_x: u16,
    hotspot_y: u16,
) -> Result<Vec<u8>, CodecError> {
    encode_single_png_icon(frame, Some((hotspot_x, hotspot_y)), "CUR")
}

/// Probe an ICO (type 1) or CUR (type 2) stream without decoding its selected
/// image pixels.
pub(crate) fn probe_ico(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_ico(bytes)?;
    let entry = parsed.entries.get(parsed.selected).ok_or_else(|| {
        CodecError::Decode("ICO has no selectable entry".to_string())
    })?;
    let mut info = MediaInfo::empty(if parsed.cursor {
        ContainerFormat::Cur
    } else {
        ContainerFormat::Ico
    });
    info.width = Some(entry.width);
    info.height = Some(entry.height);
    info.has_video = true;
    info.video_codec = Some(if parsed.cursor { "cur" } else { "ico" }.to_string());
    Ok(info)
}
