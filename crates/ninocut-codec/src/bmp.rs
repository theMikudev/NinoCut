//! Native uncompressed BMP decoder and encoder.
//!
//! Decoding supports 8-bit palette BMPs (BITMAPCOREHEADER RGB palettes and
//! BITMAPINFOHEADER/BITMAPV4/V5 BGRA palette entries, always decoded opaque),
//! 16-bit 555/565 pixels, 24-bit BGR pixels, and 32-bit BGRA/BGRX pixels with
//! bottom-up or top-down row order and 4-byte row padding. 32-bit BI_RGB pixels
//! ignore the fourth byte (opaque); BI_BITFIELDS/V4/V5 masks are honored,
//! including an optional alpha mask (zero or absent alpha mask means opaque).
//! Encoding writes a deterministic uncompressed 32-bit BGRA BITMAPV4HEADER
//! BMP (BI_BITFIELDS with RGBA masks) preserving alpha exactly.
//!
//! Decoding is bounded to 256 MiB input, 16,384 pixels per side, 64 Mi pixels,
//! and 256 MiB RGBA output. Malformed or truncated input returns
//! `CodecError::Decode`; unsupported compression, bit depths, or resource
//! limits return `CodecError::Unsupported`.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported BMP side length in pixels.
pub const MAX_BMP_DIMENSION: u32 = 16_384;
/// Maximum supported BMP pixel count.
pub const MAX_BMP_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted BMP input size in bytes.
pub const MAX_BMP_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced BMP output size in bytes.
pub const MAX_BMP_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const FILE_HEADER_SIZE: usize = 14;
const CORE_HEADER_SIZE: u32 = 12;
const INFO_HEADER_SIZE: u32 = 40;

#[derive(Clone, Copy)]
struct ChannelMasks {
    red: u32,
    green: u32,
    blue: u32,
    alpha: u32,
}

struct BmpHeader {
    width: u32,
    height: u32,
    top_down: bool,
    bits_per_pixel: u16,
    pixel_offset: usize,
    palette_offset: usize,
    palette_count: usize,
    palette_entry_size: usize,
    row_stride: usize,
    masks: Option<ChannelMasks>,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, CodecError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| CodecError::Decode("BMP header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated BMP header".to_string()))?;
    let array: [u8; 2] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated BMP header".to_string()))?;
    Ok(u16::from_le_bytes(array))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("BMP header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated BMP header".to_string()))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated BMP header".to_string()))?;
    Ok(u32::from_le_bytes(array))
}

fn read_i32_le(bytes: &[u8], offset: usize) -> Result<i32, CodecError> {
    read_u32_le(bytes, offset).map(|value| value as i32)
}

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "BMP dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_BMP_DIMENSION || height > MAX_BMP_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "BMP dimensions exceed the {MAX_BMP_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("BMP pixel count overflows".to_string()))?;
    if pixels > MAX_BMP_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "BMP dimensions exceed the {MAX_BMP_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("BMP output size overflows".to_string()))?;
    if output_bytes > MAX_BMP_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "BMP RGBA output exceeds the {MAX_BMP_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(pixels)
}

fn map_dimension_error(error: CodecError) -> CodecError {
    match error {
        CodecError::InvalidFrame(message) => CodecError::Decode(message),
        other => other,
    }
}

fn validate_masks(masks: &ChannelMasks, bits_per_pixel: u16) -> Result<(), CodecError> {
    let allowed = if bits_per_pixel >= 32 {
        u32::MAX
    } else {
        (1u32 << bits_per_pixel) - 1
    };
    let check = |name: &str, mask: u32, required: bool| -> Result<(), CodecError> {
        if mask == 0 {
            if required {
                return Err(CodecError::Decode(format!(
                    "BMP {name} mask must not be zero"
                )));
            }
            return Ok(());
        }
        if mask & !allowed != 0 {
            return Err(CodecError::Decode(format!(
                "BMP {name} mask exceeds the {bits_per_pixel}-bit pixel width"
            )));
        }
        let shifted = mask >> mask.trailing_zeros();
        if shifted & shifted.wrapping_add(1) != 0 {
            return Err(CodecError::Decode(format!(
                "BMP {name} mask is not contiguous"
            )));
        }
        Ok(())
    };
    check("red", masks.red, true)?;
    check("green", masks.green, true)?;
    check("blue", masks.blue, true)?;
    check("alpha", masks.alpha, false)?;
    if masks.red & masks.green != 0 || masks.red & masks.blue != 0 || masks.green & masks.blue != 0 {
        return Err(CodecError::Decode(
            "BMP channel masks overlap".to_string(),
        ));
    }
    if masks.alpha != 0
        && (masks.alpha & masks.red != 0
            || masks.alpha & masks.green != 0
            || masks.alpha & masks.blue != 0)
    {
        return Err(CodecError::Decode(
            "BMP alpha mask overlaps color masks".to_string(),
        ));
    }
    Ok(())
}

fn parse_bmp(bytes: &[u8]) -> Result<BmpHeader, CodecError> {
    parse_bmp_with_len(bytes, bytes.len())
}

fn parse_bmp_with_len(bytes: &[u8], total_len: usize) -> Result<BmpHeader, CodecError> {
    if total_len > MAX_BMP_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "BMP input exceeds the {MAX_BMP_INPUT_BYTES}-byte limit"
        )));
    }
    if total_len < FILE_HEADER_SIZE + CORE_HEADER_SIZE as usize || !bytes.starts_with(b"BM") {
        return Err(CodecError::Decode("not a BMP stream".to_string()));
    }
    let file_size = usize::try_from(read_u32_le(bytes, 2)?)
        .map_err(|_| CodecError::Decode("BMP file size overflows".to_string()))?;
    if file_size < FILE_HEADER_SIZE + CORE_HEADER_SIZE as usize {
        return Err(CodecError::Decode(
            "BMP file size is smaller than the headers".to_string(),
        ));
    }
    if file_size > total_len {
        return Err(CodecError::Decode(
            "truncated BMP: file size exceeds input".to_string(),
        ));
    }
    let pixel_offset = usize::try_from(read_u32_le(bytes, 10)?)
        .map_err(|_| CodecError::Decode("BMP pixel data offset overflows".to_string()))?;
    if pixel_offset < FILE_HEADER_SIZE {
        return Err(CodecError::Decode(
            "BMP pixel data offset overlaps the file header".to_string(),
        ));
    }
    if pixel_offset > file_size {
        return Err(CodecError::Decode(
            "BMP pixel data offset exceeds file size".to_string(),
        ));
    }
    let dib_size = read_u32_le(bytes, 14)?;
    let dib_size_usize = usize::try_from(dib_size)
        .map_err(|_| CodecError::Decode("BMP DIB header size overflows".to_string()))?;
    let header_end = FILE_HEADER_SIZE
        .checked_add(dib_size_usize)
        .ok_or_else(|| CodecError::Decode("BMP DIB header size overflows".to_string()))?;
    if header_end > file_size {
        return Err(CodecError::Decode(
            "truncated BMP DIB header".to_string(),
        ));
    }
    let (width, height, top_down, bits_per_pixel, size_image, palette_offset, palette_count, palette_entry_size, masks) =
        if dib_size == CORE_HEADER_SIZE {
            let width = u32::from(read_u16_le(bytes, 18)?);
            let height = u32::from(read_u16_le(bytes, 20)?);
            if width == 0 || height == 0 {
                return Err(CodecError::Decode(
                    "BMP dimensions must be positive".to_string(),
                ));
            }
            if read_u16_le(bytes, 22)? != 1 {
                return Err(CodecError::Decode("BMP planes must be 1".to_string()));
            }
            let bits_per_pixel = read_u16_le(bytes, 24)?;
            if !matches!(bits_per_pixel, 8 | 24) {
                return Err(CodecError::Unsupported(format!(
                    "BITMAPCOREHEADER BMP bit depth {bits_per_pixel} is not supported; supported core depths are 8 and 24"
                )));
            }
            let (palette_count, palette_entry_size) = if bits_per_pixel == 8 {
                (256usize, 3usize)
            } else {
                (0usize, 0usize)
            };
            (
                width,
                height,
                false,
                bits_per_pixel,
                0u32,
                header_end,
                palette_count,
                palette_entry_size,
                None,
            )
        } else if dib_size == INFO_HEADER_SIZE || dib_size >= 52 {
            let width = u32::try_from(read_i32_le(bytes, 18)?)
                .map_err(|_| CodecError::Decode("BMP width must be positive".to_string()))?;
            if width == 0 {
                return Err(CodecError::Decode(
                    "BMP width must be positive".to_string(),
                ));
            }
            let height_raw = read_i32_le(bytes, 22)?;
            if height_raw == 0 {
                return Err(CodecError::Decode(
                    "BMP height must be non-zero".to_string(),
                ));
            }
            let top_down = height_raw < 0;
            let height = height_raw.unsigned_abs();
            if read_u16_le(bytes, 26)? != 1 {
                return Err(CodecError::Decode("BMP planes must be 1".to_string()));
            }
            let bits_per_pixel = read_u16_le(bytes, 28)?;
            if !matches!(bits_per_pixel, 8 | 16 | 24 | 32) {
                return Err(CodecError::Unsupported(format!(
                    "BMP bit depth {bits_per_pixel} is not supported; supported depths are 8, 16, 24, and 32"
                )));
            }
            let compression = read_u32_le(bytes, 30)?;
            let size_image = read_u32_le(bytes, 34)?;
            let clr_used = read_u32_le(bytes, 46)?;
            let mut masks: Option<ChannelMasks> = None;
            let mut extra_after_header = 0usize;
            match compression {
                BI_RGB => {
                    if bits_per_pixel == 16 {
                        masks = Some(ChannelMasks {
                            red: 0x7C00,
                            green: 0x03E0,
                            blue: 0x001F,
                            alpha: 0,
                        });
                    } else if bits_per_pixel == 32 {
                        masks = Some(ChannelMasks {
                            red: 0x00FF_0000,
                            green: 0x0000_FF00,
                            blue: 0x0000_00FF,
                            alpha: 0,
                        });
                    }
                }
                BI_BITFIELDS => {
                    if !matches!(bits_per_pixel, 16 | 32) {
                        return Err(CodecError::Unsupported(format!(
                            "BI_BITFIELDS BMP is supported only at 16 or 32 bits per pixel, got {bits_per_pixel}"
                        )));
                    }
                    let channel_masks = if dib_size >= 52 {
                        let red = read_u32_le(bytes, FILE_HEADER_SIZE + 40)?;
                        let green = read_u32_le(bytes, FILE_HEADER_SIZE + 44)?;
                        let blue = read_u32_le(bytes, FILE_HEADER_SIZE + 48)?;
                        let alpha = if dib_size >= 56 {
                            read_u32_le(bytes, FILE_HEADER_SIZE + 52)?
                        } else {
                            0
                        };
                        ChannelMasks {
                            red,
                            green,
                            blue,
                            alpha,
                        }
                    } else {
                        let masks_offset = header_end;
                        let masks_end = masks_offset
                            .checked_add(12)
                            .ok_or_else(|| CodecError::Decode("BMP mask offset overflows".to_string()))?;
                        if masks_end > pixel_offset || masks_end > file_size {
                            return Err(CodecError::Decode(
                                "truncated BMP bitfield masks".to_string(),
                            ));
                        }
                        extra_after_header = 12;
                        ChannelMasks {
                            red: read_u32_le(bytes, masks_offset)?,
                            green: read_u32_le(bytes, masks_offset + 4)?,
                            blue: read_u32_le(bytes, masks_offset + 8)?,
                            alpha: 0,
                        }
                    };
                    validate_masks(&channel_masks, bits_per_pixel)?;
                    masks = Some(channel_masks);
                }
                other => {
                    return Err(CodecError::Unsupported(format!(
                        "BMP compression {other} is not supported; only uncompressed BI_RGB and BI_BITFIELDS BMP are supported"
                    )));
                }
            }
            let palette_offset = header_end
                .checked_add(extra_after_header)
                .ok_or_else(|| CodecError::Decode("BMP palette offset overflows".to_string()))?;
            let (palette_count, palette_entry_size) = if bits_per_pixel == 8 {
                let count = if clr_used == 0 {
                    256usize
                } else {
                    usize::try_from(clr_used)
                        .map_err(|_| CodecError::Decode("BMP palette size overflows".to_string()))?
                };
                if count == 0 || count > 256 {
                    return Err(CodecError::Decode(format!(
                        "BMP color table has invalid entry count {count}"
                    )));
                }
                (count, 4usize)
            } else {
                (0usize, 0usize)
            };
            (
                width,
                height,
                top_down,
                bits_per_pixel,
                size_image,
                palette_offset,
                palette_count,
                palette_entry_size,
                masks,
            )
        } else {
            return Err(CodecError::Unsupported(format!(
                "BMP DIB header size {dib_size} is not supported"
            )));
        };

    validate_dimensions(width, height).map_err(map_dimension_error)?;
    if pixel_offset < palette_offset {
        return Err(CodecError::Decode(
            "BMP pixel data offset overlaps header or masks".to_string(),
        ));
    }
    let palette_bytes = palette_count
        .checked_mul(palette_entry_size)
        .ok_or_else(|| CodecError::Decode("BMP palette size overflows".to_string()))?;
    let palette_end = palette_offset
        .checked_add(palette_bytes)
        .ok_or_else(|| CodecError::Decode("BMP palette offset overflows".to_string()))?;
    if palette_end > pixel_offset || palette_end > file_size {
        return Err(CodecError::Decode(
            "BMP palette exceeds pixel data offset".to_string(),
        ));
    }
    let row_bits = u64::from(width) * u64::from(bits_per_pixel);
    let row_stride_u64 = row_bits
        .checked_add(31)
        .ok_or_else(|| CodecError::Decode("BMP row stride overflows".to_string()))?
        / 32
        * 4;
    let row_stride = usize::try_from(row_stride_u64)
        .map_err(|_| CodecError::Decode("BMP row stride overflows".to_string()))?;
    let pixel_bytes = row_stride_u64
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Decode("BMP pixel data size overflows".to_string()))?;
    let available = (file_size - pixel_offset) as u64;
    if pixel_bytes > available {
        return Err(CodecError::Decode(
            "truncated BMP pixel data".to_string(),
        ));
    }
    if size_image != 0 && u64::from(size_image) < pixel_bytes {
        return Err(CodecError::Decode(
            "BMP sizeImage is smaller than pixel data".to_string(),
        ));
    }
    Ok(BmpHeader {
        width,
        height,
        top_down,
        bits_per_pixel,
        pixel_offset,
        palette_offset,
        palette_count,
        palette_entry_size,
        row_stride,
        masks,
    })
}

fn extract_channel(value: u32, mask: u32) -> u8 {
    let shift = mask.trailing_zeros();
    let max = u64::from(mask >> shift);
    if max == 0 {
        return 0;
    }
    let raw = u64::from((value & mask) >> shift);
    ((raw * 255 + max / 2) / max) as u8
}

/// Decode an uncompressed BMP stream into an RGBA8 frame.
pub fn decode_bmp(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_bmp(bytes)?;
    let width = header.width;
    let height = header.height;
    let pixels = validate_dimensions(width, height).map_err(map_dimension_error)?;
    let output_bytes = usize::try_from(
        pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Decode("BMP output size overflows".to_string()))?,
    )
    .map_err(|_| CodecError::Decode("BMP output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_bytes];
    let palette: Vec<[u8; 4]> = if header.bits_per_pixel == 8 {
        let mut entries = Vec::with_capacity(header.palette_count);
        for index in 0..header.palette_count {
            let entry_offset = header
                .palette_offset
                .checked_add(index * header.palette_entry_size)
                .ok_or_else(|| CodecError::Decode("BMP palette offset overflows".to_string()))?;
            let blue = *bytes
                .get(entry_offset)
                .ok_or_else(|| CodecError::Decode("truncated BMP palette".to_string()))?;
            let green = *bytes
                .get(entry_offset + 1)
                .ok_or_else(|| CodecError::Decode("truncated BMP palette".to_string()))?;
            let red = *bytes
                .get(entry_offset + 2)
                .ok_or_else(|| CodecError::Decode("truncated BMP palette".to_string()))?;
            entries.push([red, green, blue, 255]);
        }
        entries
    } else {
        Vec::new()
    };
    let width_usize = usize::try_from(width).map_err(|_| CodecError::Decode("BMP width overflows".to_string()))?;
    let height_usize = usize::try_from(height).map_err(|_| CodecError::Decode("BMP height overflows".to_string()))?;
    let output_stride = width_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("BMP output row size overflows".to_string()))?;
    for output_y in 0..height_usize {
        let source_y = if header.top_down {
            output_y
        } else {
            height_usize - 1 - output_y
        };
        let row_start = source_y
            .checked_mul(header.row_stride)
            .and_then(|offset| header.pixel_offset.checked_add(offset))
            .ok_or_else(|| CodecError::Decode("BMP row offset overflows".to_string()))?;
        let row_end = row_start
            .checked_add(header.row_stride)
            .ok_or_else(|| CodecError::Decode("BMP row offset overflows".to_string()))?;
        let row = bytes
            .get(row_start..row_end)
            .ok_or_else(|| CodecError::Decode("truncated BMP pixel data".to_string()))?;
        let out_row_start = output_y
            .checked_mul(output_stride)
            .ok_or_else(|| CodecError::Decode("BMP output offset overflows".to_string()))?;
        let out_row_end = out_row_start
            .checked_add(output_stride)
            .ok_or_else(|| CodecError::Decode("BMP output offset overflows".to_string()))?;
        let out_row = rgba
            .get_mut(out_row_start..out_row_end)
            .ok_or_else(|| CodecError::Decode("BMP output buffer is too small".to_string()))?;
        match header.bits_per_pixel {
            8 => {
                for (x, &index) in row[..width_usize].iter().enumerate() {
                    let entry = palette.get(usize::from(index)).ok_or_else(|| {
                        CodecError::Decode(format!("BMP palette index {index} is out of range"))
                    })?;
                    let destination = x * 4;
                    out_row[destination..destination + 4].copy_from_slice(entry);
                }
            }
            24 => {
                for x in 0..width_usize {
                    let source = x * 3;
                    let destination = x * 4;
                    out_row[destination] = row[source + 2];
                    out_row[destination + 1] = row[source + 1];
                    out_row[destination + 2] = row[source];
                    out_row[destination + 3] = 255;
                }
            }
            16 | 32 => {
                let masks = header.masks.ok_or_else(|| {
                    CodecError::Decode("BMP is missing channel masks".to_string())
                })?;
                let step = usize::from(header.bits_per_pixel / 8);
                for x in 0..width_usize {
                    let source = x * step;
                    let value = if step == 2 {
                        u32::from(u16::from_le_bytes([row[source], row[source + 1]]))
                    } else {
                        u32::from_le_bytes([
                            row[source],
                            row[source + 1],
                            row[source + 2],
                            row[source + 3],
                        ])
                    };
                    let destination = x * 4;
                    out_row[destination] = extract_channel(value, masks.red);
                    out_row[destination + 1] = extract_channel(value, masks.green);
                    out_row[destination + 2] = extract_channel(value, masks.blue);
                    out_row[destination + 3] = if masks.alpha == 0 {
                        255
                    } else {
                        extract_channel(value, masks.alpha)
                    };
                }
            }
            other => {
                return Err(CodecError::Unsupported(format!(
                    "BMP bit depth {other} is not supported"
                )));
            }
        }
    }
    Frame::new(width, height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic uncompressed 32-bit BGRA BMP.
///
/// The output uses a BITMAPV4HEADER with BI_BITFIELDS masks for red, green,
/// blue, and alpha, so the full RGBA alpha channel round-trips exactly. Rows
/// are stored bottom-up with no compression. Dimensions and output size are
/// bounded like decoding; oversize frames return `CodecError::Unsupported`.
pub fn encode_bmp(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions(width, height)?;
    let pixel_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("BMP pixel data size overflows".to_string()))?;
    let total_bytes = 122u64
        .checked_add(pixel_bytes)
        .ok_or_else(|| CodecError::Unsupported("BMP output size overflows".to_string()))?;
    if total_bytes > MAX_BMP_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "BMP output exceeds the {MAX_BMP_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_u32 = u32::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("BMP output exceeds 4 GiB".to_string()))?;
    let pixel_u32 = u32::try_from(pixel_bytes)
        .map_err(|_| CodecError::Unsupported("BMP pixel data exceeds 4 GiB".to_string()))?;
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("BMP output size overflows".to_string()))?;
    let width_i32 = i32::try_from(width)
        .map_err(|_| CodecError::Unsupported("BMP width exceeds i32".to_string()))?;
    let height_i32 = i32::try_from(height)
        .map_err(|_| CodecError::Unsupported("BMP height exceeds i32".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(b"BM");
    bytes.extend_from_slice(&total_u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&122u32.to_le_bytes());
    bytes.extend_from_slice(&108u32.to_le_bytes());
    bytes.extend_from_slice(&width_i32.to_le_bytes());
    bytes.extend_from_slice(&height_i32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
    bytes.extend_from_slice(&pixel_u32.to_le_bytes());
    bytes.extend_from_slice(&2_835i32.to_le_bytes());
    bytes.extend_from_slice(&2_835i32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0x00FF_0000u32.to_le_bytes());
    bytes.extend_from_slice(&0x0000_FF00u32.to_le_bytes());
    bytes.extend_from_slice(&0x0000_00FFu32.to_le_bytes());
    bytes.extend_from_slice(&0xFF00_0000u32.to_le_bytes());
    bytes.extend_from_slice(b"BGRs");
    bytes.extend_from_slice(&[0u8; 36]);
    bytes.extend_from_slice(&[0u8; 12]);
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("BMP width overflows".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("BMP height overflows".to_string()))?;
    let rgba = frame.rgba();
    for y in (0..height_usize).rev() {
        let row_start = y * width_usize * 4;
        let row = &rgba[row_start..row_start + width_usize * 4];
        for pixel in row.chunks_exact(4) {
            bytes.push(pixel[2]);
            bytes.push(pixel[1]);
            bytes.push(pixel[0]);
            bytes.push(pixel[3]);
        }
    }
    Ok(bytes)
}

/// Probe an uncompressed BMP stream without allocating its pixels.
pub(crate) fn probe_bmp(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_bmp_with_len(bytes, bytes.len())
}

/// Probe BMP metadata from a bounded header prefix plus total file length.
pub(crate) fn probe_bmp_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<MediaInfo, CodecError> {
    let header = parse_bmp_with_len(bytes, total_len)?;
    let mut info = MediaInfo::empty(ContainerFormat::Bmp);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("bmp".to_string());
    Ok(info)
}
