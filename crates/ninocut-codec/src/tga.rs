//! Native TGA image decoder and encoder.
//!
//! Decoding supports uncompressed and RLE true-color (24-bit BGR and 32-bit
//! BGRA), 8-bit grayscale, and 8-bit color-mapped images with 24-bit or 32-bit
//! color map entries. All four origin combinations (left/right and top/bottom)
//! are normalized to top-left RGBA8 output. 24-bit true-color pixels are opaque;
//! 32-bit pixels use the fourth byte as alpha when the image descriptor declares
//! a non-zero alpha bit count and are opaque when the descriptor declares zero
//! alpha bits. 32-bit color map entries preserve their alpha byte and 24-bit
//! entries are opaque.
//!
//! Encoding writes a deterministic uncompressed (or RLE) top-left TGA: frames
//! with any non-opaque pixel are stored as 32-bit BGRA with 8 alpha bits so the
//! RGBA alpha channel round-trips exactly; fully opaque frames are stored as
//! 24-bit BGR.
//!
//! Decoding and encoding are bounded to 256 MiB input/output, 16,384 pixels per
//! side, and 64 Mi pixels. Malformed or truncated input returns
//! `CodecError::Decode`; unsupported image/pixel/map depths and resource limits
//! return `CodecError::Unsupported`.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported TGA side length in pixels.
pub const MAX_TGA_DIMENSION: u32 = 16_384;
/// Maximum supported TGA pixel count.
pub const MAX_TGA_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted TGA input size in bytes.
pub const MAX_TGA_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced TGA output size in bytes.
pub const MAX_TGA_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const TGA_HEADER_SIZE: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TgaImageKind {
    ColorMapped,
    TrueColor,
    Grayscale,
}

#[derive(Clone, Copy, Debug)]
struct TgaHeader {
    width: u32,
    height: u32,
    kind: TgaImageKind,
    rle: bool,
    right_origin: bool,
    top_origin: bool,
    alpha_bits: u8,
    pixel_depth: u8,
    bytes_per_pixel: usize,
    color_map_origin: u16,
    color_map_length: u16,
    color_map_offset: usize,
    color_map_entry_size: usize,
    pixel_data_offset: usize,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, CodecError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| CodecError::Decode("TGA header offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated TGA header".to_string()))?;
    let array: [u8; 2] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated TGA header".to_string()))?;
    Ok(u16::from_le_bytes(array))
}

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "TGA dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_TGA_DIMENSION || height > MAX_TGA_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "TGA dimensions exceed the {MAX_TGA_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("TGA pixel count overflows".to_string()))?;
    if pixels > MAX_TGA_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "TGA dimensions exceed the {MAX_TGA_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("TGA output size overflows".to_string()))?;
    if output_bytes > MAX_TGA_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "TGA RGBA output exceeds the {MAX_TGA_OUTPUT_BYTES}-byte limit"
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

fn parse_tga(bytes: &[u8]) -> Result<TgaHeader, CodecError> {
    parse_tga_with_len(bytes, bytes.len())
}

fn parse_tga_with_len(bytes: &[u8], total_len: usize) -> Result<TgaHeader, CodecError> {
    if total_len > MAX_TGA_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "TGA input exceeds the {MAX_TGA_INPUT_BYTES}-byte limit"
        )));
    }
    if total_len < TGA_HEADER_SIZE {
        return Err(CodecError::Decode("truncated TGA header".to_string()));
    }
    let id_length = usize::from(bytes[0]);
    let color_map_type = bytes[1];
    let image_type = bytes[2];
    let color_map_origin = read_u16_le(bytes, 3)?;
    let color_map_length = read_u16_le(bytes, 5)?;
    let color_map_depth = bytes[7];
    let width = u32::from(read_u16_le(bytes, 12)?);
    let height = u32::from(read_u16_le(bytes, 14)?);
    let pixel_depth = bytes[16];
    let descriptor = bytes[17];

    let (kind, rle) = match image_type {
        1 => (TgaImageKind::ColorMapped, false),
        9 => (TgaImageKind::ColorMapped, true),
        2 => (TgaImageKind::TrueColor, false),
        10 => (TgaImageKind::TrueColor, true),
        3 => (TgaImageKind::Grayscale, false),
        11 => (TgaImageKind::Grayscale, true),
        other => {
            return Err(CodecError::Unsupported(format!(
                "TGA image type {other} is not supported; supported types are color-mapped (1/9), true-color (2/10), and grayscale (3/11)"
            )));
        }
    };
    if color_map_type > 1 {
        return Err(CodecError::Decode(format!(
            "TGA color map type {color_map_type} must be 0 or 1"
        )));
    }
    if descriptor & 0xC0 != 0 {
        return Err(CodecError::Decode(
            "TGA image descriptor reserved bits must be zero".to_string(),
        ));
    }
    let alpha_bits = descriptor & 0x0F;
    if alpha_bits > 8 {
        return Err(CodecError::Decode(format!(
            "TGA alpha bit count {alpha_bits} exceeds 8"
        )));
    }
    validate_dimensions(width, height).map_err(map_dimension_error)?;

    let image_id_end = TGA_HEADER_SIZE
        .checked_add(id_length)
        .ok_or_else(|| CodecError::Decode("TGA image ID length overflows".to_string()))?;
    if image_id_end > total_len {
        return Err(CodecError::Decode("truncated TGA image ID".to_string()));
    }

    let (bytes_per_pixel, color_map_entry_size, color_map_offset, pixel_data_offset) =
        match kind {
            TgaImageKind::ColorMapped => {
                if color_map_type != 1 {
                    return Err(CodecError::Decode(
                        "TGA color-mapped image requires a color map".to_string(),
                    ));
                }
                if color_map_length == 0 {
                    return Err(CodecError::Decode(
                        "TGA color map is empty".to_string(),
                    ));
                }
                let entry_size = match color_map_depth {
                    24 => 3usize,
                    32 => 4usize,
                    other => {
                        return Err(CodecError::Unsupported(format!(
                            "TGA color map depth {other} is not supported; supported palette depths are 24 and 32"
                        )));
                    }
                };
                if pixel_depth != 8 {
                    return Err(CodecError::Unsupported(format!(
                        "TGA color-mapped pixel depth {pixel_depth} is not supported; only 8-bit indices are supported"
                    )));
                }
                let map_bytes = usize::from(color_map_length)
                    .checked_mul(entry_size)
                    .ok_or_else(|| CodecError::Decode("TGA color map size overflows".to_string()))?;
                let map_end = image_id_end
                    .checked_add(map_bytes)
                    .ok_or_else(|| CodecError::Decode("TGA color map offset overflows".to_string()))?;
                if map_end > total_len {
                    return Err(CodecError::Decode("truncated TGA color map".to_string()));
                }
                (1usize, entry_size, image_id_end, map_end)
            }
            TgaImageKind::TrueColor => {
                if color_map_type != 0 {
                    return Err(CodecError::Decode(
                        "TGA true-color image must not declare a color map".to_string(),
                    ));
                }
                if color_map_length != 0 {
                    return Err(CodecError::Decode(
                        "TGA true-color image declares color map entries without a color map"
                            .to_string(),
                    ));
                }
                let bpp = match pixel_depth {
                    24 => 3usize,
                    32 => 4usize,
                    other => {
                        return Err(CodecError::Unsupported(format!(
                            "TGA true-color pixel depth {other} is not supported; supported depths are 24 and 32"
                        )));
                    }
                };
                (bpp, 0usize, image_id_end, image_id_end)
            }
            TgaImageKind::Grayscale => {
                if color_map_type != 0 {
                    return Err(CodecError::Decode(
                        "TGA grayscale image must not declare a color map".to_string(),
                    ));
                }
                if color_map_length != 0 {
                    return Err(CodecError::Decode(
                        "TGA grayscale image declares color map entries without a color map"
                            .to_string(),
                    ));
                }
                if pixel_depth != 8 {
                    return Err(CodecError::Unsupported(format!(
                        "TGA grayscale pixel depth {pixel_depth} is not supported; only 8-bit grayscale is supported"
                    )));
                }
                (1usize, 0usize, image_id_end, image_id_end)
            }
        };

    let pixels = validate_dimensions(width, height).map_err(map_dimension_error)?;
    if !rle {
        let needed = usize::try_from(
            pixels
                .checked_mul(bytes_per_pixel as u64)
                .ok_or_else(|| CodecError::Decode("TGA pixel data size overflows".to_string()))?,
        )
        .map_err(|_| CodecError::Decode("TGA pixel data size overflows".to_string()))?;
        let available = total_len
            .checked_sub(pixel_data_offset)
            .ok_or_else(|| CodecError::Decode("TGA pixel data offset exceeds input".to_string()))?;
        if needed > available {
            return Err(CodecError::Decode("truncated TGA pixel data".to_string()));
        }
    } else if pixel_data_offset > total_len {
        return Err(CodecError::Decode(
            "truncated TGA pixel data".to_string(),
        ));
    }

    Ok(TgaHeader {
        width,
        height,
        kind,
        rle,
        right_origin: descriptor & 0x10 != 0,
        top_origin: descriptor & 0x20 != 0,
        alpha_bits,
        pixel_depth,
        bytes_per_pixel,
        color_map_origin,
        color_map_length,
        color_map_offset,
        color_map_entry_size,
        pixel_data_offset,
    })
}

fn convert_pixel(
    header: &TgaHeader,
    palette: &[[u8; 4]],
    pixel: &[u8],
) -> Result<[u8; 4], CodecError> {
    let truncated = || CodecError::Decode("truncated TGA pixel data".to_string());
    match header.kind {
        TgaImageKind::TrueColor => {
            let blue = *pixel.first().ok_or_else(truncated)?;
            let green = *pixel.get(1).ok_or_else(truncated)?;
            let red = *pixel.get(2).ok_or_else(truncated)?;
            let alpha = if header.pixel_depth == 32 && header.alpha_bits > 0 {
                *pixel.get(3).ok_or_else(truncated)?
            } else {
                255
            };
            Ok([red, green, blue, alpha])
        }
        TgaImageKind::Grayscale => {
            let gray = *pixel.first().ok_or_else(truncated)?;
            Ok([gray, gray, gray, 255])
        }
        TgaImageKind::ColorMapped => {
            let index = *pixel.first().ok_or_else(truncated)?;
            let relative = usize::from(index)
                .checked_sub(usize::from(header.color_map_origin))
                .ok_or_else(|| {
                    CodecError::Decode(format!(
                        "TGA palette index {index} is below the color map origin"
                    ))
                })?;
            let entry = palette.get(relative).ok_or_else(|| {
                CodecError::Decode(format!("TGA palette index {index} is out of range"))
            })?;
            Ok(*entry)
        }
    }
}

struct TgaTarget<'a> {
    rgba: &'a mut [u8],
    width: usize,
    height: usize,
    right_origin: bool,
    top_origin: bool,
    file_x: usize,
    file_y: usize,
}

impl TgaTarget<'_> {
    fn write_pixel(&mut self, pixel: [u8; 4]) -> Result<(), CodecError> {
        if self.file_y >= self.height || self.file_x >= self.width {
            return Err(CodecError::Decode(
                "TGA pixel stream exceeds image dimensions".to_string(),
            ));
        }
        let out_x = if self.right_origin {
            self.width - 1 - self.file_x
        } else {
            self.file_x
        };
        let out_y = if self.top_origin {
            self.file_y
        } else {
            self.height - 1 - self.file_y
        };
        let destination = (out_y * self.width + out_x) * 4;
        let slot = self
            .rgba
            .get_mut(destination..destination + 4)
            .ok_or_else(|| CodecError::Decode("TGA output buffer is too small".to_string()))?;
        slot.copy_from_slice(&pixel);
        self.file_x += 1;
        if self.file_x == self.width {
            self.file_x = 0;
            self.file_y += 1;
        }
        Ok(())
    }

    fn is_complete(&self) -> bool {
        self.file_y == self.height
    }
}

/// Decode a TGA stream into an RGBA8 frame.
pub fn decode_tga(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_tga(bytes)?;
    let width = header.width;
    let height = header.height;
    let pixels = validate_dimensions(width, height).map_err(map_dimension_error)?;
    let output_bytes = usize::try_from(
        pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Decode("TGA output size overflows".to_string()))?,
    )
    .map_err(|_| CodecError::Decode("TGA output size overflows".to_string()))?;
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Decode("TGA width overflows".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Decode("TGA height overflows".to_string()))?;
    let pixels_usize = usize::try_from(pixels)
        .map_err(|_| CodecError::Decode("TGA pixel count overflows".to_string()))?;
    let mut rgba = vec![0u8; output_bytes];
    let palette: Vec<[u8; 4]> = if header.kind == TgaImageKind::ColorMapped {
        let mut entries = Vec::with_capacity(usize::from(header.color_map_length));
        for index in 0..usize::from(header.color_map_length) {
            let entry_offset = header
                .color_map_offset
                .checked_add(index * header.color_map_entry_size)
                .ok_or_else(|| CodecError::Decode("TGA color map offset overflows".to_string()))?;
            let blue = *bytes
                .get(entry_offset)
                .ok_or_else(|| CodecError::Decode("truncated TGA color map".to_string()))?;
            let green = *bytes
                .get(entry_offset + 1)
                .ok_or_else(|| CodecError::Decode("truncated TGA color map".to_string()))?;
            let red = *bytes
                .get(entry_offset + 2)
                .ok_or_else(|| CodecError::Decode("truncated TGA color map".to_string()))?;
            let alpha = if header.color_map_entry_size == 4 {
                *bytes
                    .get(entry_offset + 3)
                    .ok_or_else(|| CodecError::Decode("truncated TGA color map".to_string()))?
            } else {
                255
            };
            entries.push([red, green, blue, alpha]);
        }
        entries
    } else {
        Vec::new()
    };
    let mut target = TgaTarget {
        rgba: &mut rgba,
        width: width_usize,
        height: height_usize,
        right_origin: header.right_origin,
        top_origin: header.top_origin,
        file_x: 0,
        file_y: 0,
    };
    let bpp = header.bytes_per_pixel;
    if !header.rle {
        for index in 0..pixels_usize {
            let offset = header
                .pixel_data_offset
                .checked_add(index.checked_mul(bpp).ok_or_else(|| {
                    CodecError::Decode("TGA pixel data offset overflows".to_string())
                })?)
                .ok_or_else(|| CodecError::Decode("TGA pixel data offset overflows".to_string()))?;
            let slice = bytes
                .get(offset..offset + bpp)
                .ok_or_else(|| CodecError::Decode("truncated TGA pixel data".to_string()))?;
            let pixel = convert_pixel(&header, &palette, slice)?;
            target.write_pixel(pixel)?;
        }
    } else {
        let mut offset = header.pixel_data_offset;
        let mut written = 0usize;
        while written < pixels_usize {
            let packet = *bytes
                .get(offset)
                .ok_or_else(|| CodecError::Decode("truncated TGA RLE packet header".to_string()))?;
            offset += 1;
            let count = usize::from(packet & 0x7F) + 1;
            let next_written = written.checked_add(count).ok_or_else(|| {
                CodecError::Decode("TGA RLE pixel count overflows".to_string())
            })?;
            if next_written > pixels_usize {
                return Err(CodecError::Decode(
                    "TGA RLE packet overruns image dimensions".to_string(),
                ));
            }
            if packet & 0x80 != 0 {
                let slice = bytes
                    .get(offset..offset + bpp)
                    .ok_or_else(|| CodecError::Decode("truncated TGA RLE pixel data".to_string()))?;
                offset += bpp;
                let pixel = convert_pixel(&header, &palette, slice)?;
                for _ in 0..count {
                    target.write_pixel(pixel)?;
                }
            } else {
                let byte_count = count.checked_mul(bpp).ok_or_else(|| {
                    CodecError::Decode("TGA RLE packet size overflows".to_string())
                })?;
                let data = bytes.get(offset..offset + byte_count).ok_or_else(|| {
                    CodecError::Decode("truncated TGA RLE raw packet".to_string())
                })?;
                offset += byte_count;
                for chunk in data.chunks_exact(bpp) {
                    let pixel = convert_pixel(&header, &palette, chunk)?;
                    target.write_pixel(pixel)?;
                }
            }
            written = next_written;
        }
    }
    if !target.is_complete() {
        return Err(CodecError::Decode(
            "TGA pixel stream is incomplete".to_string(),
        ));
    }
    Frame::new(width, height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

fn push_tga_pixel(bytes: &mut Vec<u8>, pixel: &[u8], has_alpha: bool) {
    bytes.push(pixel[2]);
    bytes.push(pixel[1]);
    bytes.push(pixel[0]);
    if has_alpha {
        bytes.push(pixel[3]);
    }
}

fn encode_tga_impl(frame: &Frame, rle: bool) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions(width, height)?;
    let rgba = frame.rgba();
    let has_alpha = rgba.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let bytes_per_pixel = if has_alpha { 4u64 } else { 3u64 };
    let total_bytes = 18u64
        .checked_add(
            pixels
                .checked_mul(bytes_per_pixel)
                .ok_or_else(|| CodecError::Unsupported("TGA output size overflows".to_string()))?,
        )
        .ok_or_else(|| CodecError::Unsupported("TGA output size overflows".to_string()))?;
    if total_bytes > MAX_TGA_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "TGA output exceeds the {MAX_TGA_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("TGA width exceeds u16".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("TGA height exceeds u16".to_string()))?;
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("TGA output size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.push(0);
    bytes.push(0);
    bytes.push(if rle { 10 } else { 2 });
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&width_u16.to_le_bytes());
    bytes.extend_from_slice(&height_u16.to_le_bytes());
    bytes.push(if has_alpha { 32 } else { 24 });
    bytes.push(if has_alpha { 0x28 } else { 0x20 });
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("TGA pixel count overflows".to_string()))?;
    if !rle {
        for pixel in rgba.chunks_exact(4) {
            push_tga_pixel(&mut bytes, pixel, has_alpha);
        }
    } else {
        let pixel_at = |index: usize| -> &[u8] {
            let start = index * 4;
            &rgba[start..start + 4]
        };
        let mut index = 0usize;
        while index < pixel_count {
            let current = pixel_at(index);
            let mut run = 1usize;
            while run < 128 && index + run < pixel_count && pixel_at(index + run) == current {
                run += 1;
            }
            if run >= 2 {
                bytes.push(0x80 | (run as u8 - 1));
                push_tga_pixel(&mut bytes, current, has_alpha);
                index += run;
            } else {
                let raw_start = index;
                let mut raw_count = 0usize;
                while raw_count < 128 && index < pixel_count {
                    if raw_count > 0
                        && index + 1 < pixel_count
                        && pixel_at(index) == pixel_at(index + 1)
                    {
                        break;
                    }
                    raw_count += 1;
                    index += 1;
                }
                bytes.push(raw_count as u8 - 1);
                for raw_index in raw_start..raw_start + raw_count {
                    push_tga_pixel(&mut bytes, pixel_at(raw_index), has_alpha);
                }
            }
        }
    }
    Ok(bytes)
}

/// Encode an RGBA8 frame as a deterministic uncompressed top-left TGA.
///
/// Frames with any pixel whose alpha is not 255 are stored as 32-bit BGRA with
/// 8 alpha bits, preserving alpha exactly. Fully opaque frames are stored as
/// 24-bit BGR (opaque alpha). Dimensions and output size are bounded like
/// decoding; oversize frames return `CodecError::Unsupported`.
pub fn encode_tga(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    encode_tga_impl(frame, false)
}

/// Encode an RGBA8 frame as a deterministic RLE true-color top-left TGA.
///
/// Alpha and bit-depth selection follow `encode_tga`: non-opaque frames use
/// 32-bit BGRA and opaque frames use 24-bit BGR. Run-length packets are
/// deterministic and bounded to 128 pixels.
pub fn encode_tga_rle(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    encode_tga_impl(frame, true)
}

/// Probe a TGA stream without allocating its pixels.
pub(crate) fn probe_tga(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_tga_with_len(bytes, bytes.len())
}

/// Probe TGA metadata from a bounded header prefix plus total file length.
pub(crate) fn probe_tga_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<MediaInfo, CodecError> {
    let header = parse_tga_with_len(bytes, total_len)?;
    let mut info = MediaInfo::empty(ContainerFormat::Tga);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("tga".to_string());
    Ok(info)
}

/// Heuristic used by magic-prefix probing because TGA has no fixed magic.
pub(crate) fn looks_like_tga(prefix: &[u8]) -> bool {
    if prefix.len() < TGA_HEADER_SIZE {
        return false;
    }
    let color_map_type = prefix[1];
    let image_type = prefix[2];
    let map_length = u16::from_le_bytes([prefix[5], prefix[6]]);
    let width = u16::from_le_bytes([prefix[12], prefix[13]]);
    let height = u16::from_le_bytes([prefix[14], prefix[15]]);
    let pixel_depth = prefix[16];
    let descriptor = prefix[17];
    if width == 0 || height == 0 || descriptor & 0xC0 != 0 {
        return false;
    }
    match image_type {
        1 | 9 => color_map_type == 1 && map_length > 0 && pixel_depth == 8,
        2 | 10 => color_map_type == 0 && map_length == 0 && matches!(pixel_depth, 24 | 32),
        3 | 11 => color_map_type == 0 && map_length == 0 && pixel_depth == 8,
        _ => false,
    }
}
