//! Native X Window Dump (.xwd) still-image decoder and encoder.
//!
//! Decoding accepts a version 7 XWD file (XWDFileHeader, 100 bytes) bounded to
//! 16,384 pixels per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB
//! decoded image data. The 100-byte header and every XWDColor entry are always
//! big-endian (network byte order). The `byte_order` field at byte offset 28
//! describes only pixel data word byte order (LSBFirst 0 or MSBFirst 1); any
//! other value is `CodecError::Decode`. `header_size` must be at least 100
//! and within the input; the bytes between the 100-byte header and
//! `header_size` (the window name, including its optional trailing NUL) are
//! ignored.
//!
//! Supported layouts:
//! - ZPixmap (2): 1/8/16/24/32-bit pixels. TrueColor (4) extracts red, green,
//!   and blue from contiguous, non-overlapping, nonzero masks within the
//!   pixmap depth (scaled to 8 bits with rounding); an optional big-endian
//!   XWDColor table (up to 65,536 entries; entries must have flags 0x07 and
//!   pad 0) is accepted and ignored for pixel extraction, matching Xorg xwd
//!   output. PseudoColor (3) and StaticColor (2) index the XWDColor table for
//!   1- and 8-bit pixels; StaticGray (0) and GrayScale (1) decode an optional
//!   XWDColor table (indexed, up to 8-bit indices) or a grayscale ramp
//!   (1/8/16-bit pixels).
//! - XYBitmap (0): depth 1, bits_per_pixel 1; a single 1-bit plane decoded
//!   with Xlib XY semantics: pixels start at `x + xoffset`, bits are packed in
//!   `bitmap_unit` (8/16/32, at most `bitmap_pad`) units normalized using
//!   `byte_order` and `bitmap_bit_order` (LSBFirst 0 or MSBFirst 1), palette
//!   or black/white.
//! - XYPixmap (1): 1-bit planes in most-significant to least-significant bit
//!   order for depth 1..=32 (`bits_per_pixel` 1 or equal to the depth),
//!   using the same Xlib XY packing as XYBitmap, interpreted as TrueColor
//!   masks, an indexed XWDColor table (depth <= 8), or a grayscale ramp
//!   (depth <= 32).
//!
//! XWDColor entries are 12 bytes big-endian: u32 pixel, u16 red, green, blue,
//! u8 flags, u8 pad. Indexed/grayscale color table entries must have unique
//! in-range pixel values, flags exactly 0x07, pad 0, and 16-bit RGB channels
//! are reduced to 8 bits by taking the high byte. Every pixel referenced by
//! an indexed image must exist in the table. DirectColor (5), unknown visual
//! classes, unsupported pixmap formats, unsupported bits_per_pixel values,
//! indexed color tables over 256 entries, TrueColor tables over 65,536
//! entries, and grayscale color tables for >8-bit pixels are typed
//! `CodecError::Unsupported`.
//!
//! `bytes_per_line` must be at least the XCreateImage rounded stride: for
//! ZPixmap ceil(width * bits_per_pixel / bitmap_pad) * (bitmap_pad / 8)
//! bytes, and for XY formats ceil((width + xoffset) / bitmap_pad) *
//! (bitmap_pad / 8) bytes. Extra row padding bytes and padding bits are
//! ignored (not required to be zero). XY formats require `bitmap_unit` and
//! `bitmap_pad` in 8/16/32 with `bitmap_unit <= bitmap_pad`, and
//! `bitmap_bit_order` 0/1. The image data must fill exactly the remaining
//! input (planes are `depth * bytes_per_line * height` for XYPixmap);
//! truncated, overrunning, malformed, or trailing input is
//! `CodecError::Decode`. XWD has no alpha channel: every decoded pixel is
//! straight-alpha RGBA8 with alpha 255 (opaque).
//!
//! Encoding writes a deterministic XWD v7 ZPixmap TrueColor image with a
//! big-endian header and `byte_order` 0 (LSBFirst 32-bit pixel words), 32
//! bits per pixel (depth 24), standard masks red `0x00FF0000`, green
//! `0x0000FF00`, blue `0x000000FF`, `bits_per_rgb` 8, `bitmap_unit`/
//! `bitmap_pad` 32, `bytes_per_line` = width * 4, window name `NinoCut\0`
//! (`header_size` 108), and LSBFirst B, G, R, 0 pixel bytes. Alpha is dropped
//! to opaque 255.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported XWD side length in pixels.
pub const MAX_XWD_DIMENSION: u32 = 16_384;
/// Maximum supported XWD pixel count.
pub const MAX_XWD_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted XWD input size in bytes.
pub const MAX_XWD_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced XWD output size in bytes.
pub const MAX_XWD_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded XWD image data in bytes.
pub const MAX_XWD_WORKING_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum XWDColor entries retained for indexed images.
pub const MAX_XWD_COLORS: usize = 256;
/// Maximum accepted TrueColor XWDColor table entries (ignored for pixels).
pub const MAX_XWD_TRUECOLOR_COLORS: usize = 65_536;

const XWD_HEADER_BYTES: usize = 100;
const XWD_FILE_VERSION: u32 = 7;
const XWD_COLOR_BYTES: usize = 12;
const XWD_MAX_COLORMAP_ENTRIES: u32 = 65_536;
const XWD_WINDOW_NAME: &[u8] = b"NinoCut\0";

const FORMAT_XYBITMAP: u32 = 0;
const FORMAT_XYPIXMAP: u32 = 1;
const FORMAT_ZPIXMAP: u32 = 2;

const VISUAL_STATIC_GRAY: u32 = 0;
const VISUAL_GRAY_SCALE: u32 = 1;
const VISUAL_STATIC_COLOR: u32 = 2;
const VISUAL_PSEUDO_COLOR: u32 = 3;
const VISUAL_TRUE_COLOR: u32 = 4;
const VISUAL_DIRECT_COLOR: u32 = 5;

const ENCODE_BITS_PER_PIXEL: u32 = 32;
const ENCODE_BITS_PER_RGB: u32 = 8;
const ENCODE_BITMAP_UNIT: u32 = 32;
const ENCODE_BITMAP_PAD: u32 = 32;
const ENCODE_RED_MASK: u32 = 0x00FF_0000;
const ENCODE_GREEN_MASK: u32 = 0x0000_FF00;
const ENCODE_BLUE_MASK: u32 = 0x0000_00FF;

#[derive(Clone, Copy, Debug)]
struct XwdFields {
    header_size: u32,
    file_version: u32,
    pixmap_format: u32,
    pixmap_depth: u32,
    pixmap_width: u32,
    pixmap_height: u32,
    xoffset: u32,
    byte_order: u32,
    bitmap_unit: u32,
    bitmap_bit_order: u32,
    bitmap_pad: u32,
    bits_per_pixel: u32,
    bytes_per_line: u32,
    visual_class: u32,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
    bits_per_rgb: u32,
    colormap_entries: u32,
    ncolors: u32,
    window_width: u32,
    window_height: u32,
    window_x: u32,
    window_y: u32,
    window_bdrwidth: u32,
}

#[derive(Clone, Copy, Debug)]
struct ChannelMask {
    mask: u32,
    shift: u32,
    max: u32,
    width: u32,
}

impl ChannelMask {
    fn extract(self, pixel: u32) -> u8 {
        let raw = (pixel & self.mask) >> self.shift;
        ((u64::from(raw) * 255 + u64::from(self.max) / 2) / u64::from(self.max)) as u8
    }
}

#[derive(Clone, Debug)]
enum XwdLayout {
    TrueColor {
        red: ChannelMask,
        green: ChannelMask,
        blue: ChannelMask,
    },
    Indexed {
        palette: Vec<Option<[u8; 3]>>,
        pixel_bits: u8,
    },
    Grayscale {
        pixel_bits: u8,
    },
}

#[derive(Clone, Debug)]
struct XwdHeader {
    width: u32,
    height: u32,
    bits_per_pixel: u32,
    xoffset: usize,
    bitmap_unit_bits: usize,
    byte_order_lsb: bool,
    bit_order_msb: bool,
    bytes_per_line: usize,
    pixels: usize,
    data_offset: usize,
    data_bytes: usize,
    plane_count: usize,
    xy_planes: bool,
    layout: XwdLayout,
    color_type: &'static str,
    channels: u8,
    bits_per_channel: u8,
    probe_bits_per_pixel: u16,
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn low_bits_mask(bits: u32) -> u32 {
    if bits >= 32 {
        u32::MAX
    } else {
        (1u32 << bits) - 1
    }
}

fn scale_to_u8(value: u32, bits: u32) -> u8 {
    let max = if bits >= 32 {
        u64::from(u32::MAX)
    } else {
        (1u64 << bits) - 1
    };
    if max == 0 {
        return 0;
    }
    let value = u64::from(value) & max;
    ((value * 255 + max / 2) / max) as u8
}

fn read_u16_endian(bytes: &[u8], little: bool) -> u16 {
    if little {
        u16::from_le_bytes([bytes[0], bytes[1]])
    } else {
        u16::from_be_bytes([bytes[0], bytes[1]])
    }
}

fn read_u32_endian(bytes: &[u8], little: bool) -> u32 {
    if little {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
}

fn read_xwd_fields(bytes: &[u8]) -> Result<XwdFields, CodecError> {
    if bytes.len() < XWD_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated XWD header (need {XWD_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    // The XWD v7 header is always big-endian (network byte order); byte_order
    // only describes the pixel data word/bit byte order.
    let field = |index: usize| -> u32 {
        let offset = index * 4;
        let raw = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        u32::from_be_bytes(raw)
    };
    let fields = XwdFields {
        header_size: field(0),
        file_version: field(1),
        pixmap_format: field(2),
        pixmap_depth: field(3),
        pixmap_width: field(4),
        pixmap_height: field(5),
        xoffset: field(6),
        byte_order: field(7),
        bitmap_unit: field(8),
        bitmap_bit_order: field(9),
        bitmap_pad: field(10),
        bits_per_pixel: field(11),
        bytes_per_line: field(12),
        visual_class: field(13),
        red_mask: field(14),
        green_mask: field(15),
        blue_mask: field(16),
        bits_per_rgb: field(17),
        colormap_entries: field(18),
        ncolors: field(19),
        window_width: field(20),
        window_height: field(21),
        window_x: field(22),
        window_y: field(23),
        window_bdrwidth: field(24),
    };
    if fields.byte_order > 1 {
        return Err(decode_error(format!(
            "invalid XWD byte_order {}; expected 0 LSBFirst or 1 MSBFirst",
            fields.byte_order
        )));
    }
    Ok(fields)
}

/// True when the prefix starts with a plausible version 7 XWD header.
///
/// XWD has no signature; classification validates the big-endian version 7
/// header's byte_order field (0/1) and pixmap format 0..=2 without requiring
/// the complete image data. Full header, dimensions, palette, mask, layout, and data validation
/// happens in the parser/probe so malformed fields keep their typed
/// decode/unsupported errors.
pub(crate) fn looks_like_xwd(prefix: &[u8]) -> bool {
    if prefix.len() < XWD_HEADER_BYTES {
        return false;
    }
    let Ok(fields) = read_xwd_fields(prefix) else {
        return false;
    };
    fields.file_version == XWD_FILE_VERSION && fields.pixmap_format <= FORMAT_ZPIXMAP
}

fn parse_channel_mask(
    mask: u32,
    limit_bits: u32,
    bits_per_rgb: u32,
    name: &str,
) -> Result<ChannelMask, CodecError> {
    if mask == 0 {
        return Err(decode_error(format!(
            "XWD TrueColor {name} mask must be nonzero"
        )));
    }
    let allowed = low_bits_mask(limit_bits);
    if mask & !allowed != 0 {
        return Err(decode_error(format!(
            "XWD TrueColor {name} mask 0x{mask:08X} does not fit in {limit_bits} pixel bit(s)"
        )));
    }
    let shift = mask.trailing_zeros();
    let shifted = mask >> shift;
    if shifted & shifted.wrapping_add(1) != 0 {
        return Err(decode_error(format!(
            "XWD TrueColor {name} mask 0x{mask:08X} is not contiguous"
        )));
    }
    let width = shifted.count_ones();
    if width > bits_per_rgb {
        return Err(decode_error(format!(
            "XWD TrueColor {name} mask width {width} exceeds bits_per_rgb {bits_per_rgb}"
        )));
    }
    Ok(ChannelMask {
        mask,
        shift,
        max: shifted,
        width,
    })
}

fn color_table_range(
    bytes: &[u8],
    start: usize,
    ncolors: usize,
) -> Result<(usize, usize), CodecError> {
    let table_bytes = ncolors
        .checked_mul(XWD_COLOR_BYTES)
        .ok_or_else(|| CodecError::Unsupported("XWD color table size overflows".to_string()))?;
    if table_bytes > MAX_XWD_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD color table exceeds the {MAX_XWD_INPUT_BYTES}-byte input limit"
        )));
    }
    let end = start
        .checked_add(table_bytes)
        .ok_or_else(|| decode_error("XWD color table offset overflows"))?;
    if end > bytes.len() {
        return Err(decode_error(format!(
            "truncated XWD color table: need {table_bytes} byte(s), got {}",
            bytes.len().saturating_sub(start)
        )));
    }
    Ok((start, end))
}

fn parse_xwd_palette(
    bytes: &[u8],
    start: usize,
    ncolors: usize,
    max_index: usize,
) -> Result<Vec<Option<[u8; 3]>>, CodecError> {
    let (start, end) = color_table_range(bytes, start, ncolors)?;
    let table = &bytes[start..end];
    let mut palette = vec![None; max_index];
    for entry_index in 0..ncolors {
        let offset = entry_index * XWD_COLOR_BYTES;
        let entry = &table[offset..offset + XWD_COLOR_BYTES];
        // XWDColor entries are always big-endian regardless of byte_order.
        let pixel = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let red = u16::from_be_bytes([entry[4], entry[5]]);
        let green = u16::from_be_bytes([entry[6], entry[7]]);
        let blue = u16::from_be_bytes([entry[8], entry[9]]);
        let flags = entry[10];
        let pad = entry[11];
        let pixel_index = usize::try_from(pixel).map_err(|_| {
            decode_error(format!(
                "XWD color table entry {entry_index} pixel {pixel} overflows usize"
            ))
        })?;
        if pixel_index >= max_index {
            return Err(decode_error(format!(
                "XWD color table entry {entry_index} pixel {pixel} is out of range for {max_index} possible pixel values"
            )));
        }
        if flags != 0x07 {
            return Err(decode_error(format!(
                "XWD color table entry {entry_index} has invalid flags 0x{flags:02X} (expected 0x07)"
            )));
        }
        if pad != 0 {
            return Err(decode_error(format!(
                "XWD color table entry {entry_index} has nonzero pad byte 0x{pad:02X}"
            )));
        }
        if palette[pixel_index].is_some() {
            return Err(decode_error(format!(
                "XWD color table entry {entry_index} duplicates pixel value {pixel}"
            )));
        }
        palette[pixel_index] = Some([(red >> 8) as u8, (green >> 8) as u8, (blue >> 8) as u8]);
    }
    Ok(palette)
}

fn validate_truecolor_color_table(
    bytes: &[u8],
    start: usize,
    ncolors: usize,
) -> Result<(), CodecError> {
    let (start, end) = color_table_range(bytes, start, ncolors)?;
    let table = &bytes[start..end];
    for entry_index in 0..ncolors {
        let offset = entry_index * XWD_COLOR_BYTES;
        let entry = &table[offset..offset + XWD_COLOR_BYTES];
        // Parse all big-endian XWDColor fields; TrueColor pixel extraction uses
        // the header masks, so the table values themselves are ignored.
        let _pixel = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let _red = u16::from_be_bytes([entry[4], entry[5]]);
        let _green = u16::from_be_bytes([entry[6], entry[7]]);
        let _blue = u16::from_be_bytes([entry[8], entry[9]]);
        let flags = entry[10];
        let pad = entry[11];
        if flags != 0x07 {
            return Err(decode_error(format!(
                "XWD TrueColor color table entry {entry_index} has invalid flags 0x{flags:02X} (expected 0x07)"
            )));
        }
        if pad != 0 {
            return Err(decode_error(format!(
                "XWD TrueColor color table entry {entry_index} has nonzero pad byte 0x{pad:02X}"
            )));
        }
    }
    Ok(())
}

fn xcreate_image_row_bytes(bits: u64, pad: u32) -> Option<u64> {
    // Xlib ROUNDUP(nbits, pad) = ceil(nbits / pad) * (pad / 8) bytes.
    let pad = u64::from(pad);
    if pad == 0 || pad % 8 != 0 {
        return None;
    }
    let units = bits.checked_add(pad - 1)? / pad;
    units.checked_mul(pad / 8)
}

fn parse_xwd_header(bytes: &[u8]) -> Result<XwdHeader, CodecError> {
    if bytes.len() > MAX_XWD_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD input exceeds the {MAX_XWD_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < XWD_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated XWD header (need {XWD_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    let fields = read_xwd_fields(bytes)?;
    if fields.file_version != XWD_FILE_VERSION {
        return Err(CodecError::Unsupported(format!(
            "XWD file version {} is not supported (expected {XWD_FILE_VERSION})",
            fields.file_version
        )));
    }
    if fields.header_size < XWD_HEADER_BYTES as u32 {
        return Err(decode_error(format!(
            "XWD header_size {} is smaller than the {XWD_HEADER_BYTES}-byte XWDFileHeader",
            fields.header_size
        )));
    }
    let header_size = usize::try_from(fields.header_size)
        .map_err(|_| CodecError::Unsupported("XWD header_size overflows usize".to_string()))?;
    if header_size > bytes.len() {
        return Err(decode_error(format!(
            "truncated XWD header/window name: header_size {header_size} exceeds the {}-byte input",
            bytes.len()
        )));
    }
    let width = fields.pixmap_width;
    let height = fields.pixmap_height;
    if width == 0 || height == 0 {
        return Err(decode_error(format!(
            "XWD dimensions must be positive, got {width}x{height}"
        )));
    }
    if width > MAX_XWD_DIMENSION || height > MAX_XWD_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "XWD dimensions {width}x{height} exceed the {MAX_XWD_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("XWD pixel count overflows".to_string()))?;
    if pixels > MAX_XWD_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "XWD dimensions {width}x{height} exceed the {MAX_XWD_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("XWD RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_XWD_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XWD RGBA output exceeds the {MAX_XWD_OUTPUT_BYTES}-byte limit"
        )));
    }
    if fields.xoffset != 0
        && (fields.window_width == 0 || fields.xoffset > fields.window_width)
    {
        return Err(decode_error(format!(
            "XWD xoffset {} is outside window_width {}",
            fields.xoffset, fields.window_width
        )));
    }

    let format = fields.pixmap_format;
    if format > FORMAT_ZPIXMAP {
        return Err(CodecError::Unsupported(format!(
            "XWD pixmap format {format} is not supported (supported: XYBitmap 0, XYPixmap 1, ZPixmap 2)"
        )));
    }
    let depth = fields.pixmap_depth;
    if depth == 0 {
        return Err(decode_error("XWD pixmap_depth must be positive"));
    }
    if depth > 32 {
        return Err(CodecError::Unsupported(format!(
            "XWD pixmap_depth {depth} is not supported (supported: 1..=32)"
        )));
    }
    let bpp = fields.bits_per_pixel;
    if bpp == 0 {
        return Err(decode_error("XWD bits_per_pixel must be positive"));
    }
    if !matches!(bpp, 1 | 8 | 16 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "XWD bits_per_pixel {bpp} is not supported (supported: 1, 8, 16, 24, 32)"
        )));
    }
    if !matches!(fields.bitmap_unit, 8 | 16 | 32) {
        return Err(decode_error(format!(
            "invalid XWD bitmap_unit {} (expected 8, 16, or 32)",
            fields.bitmap_unit
        )));
    }
    if fields.bitmap_bit_order > 1 {
        return Err(decode_error(format!(
            "invalid XWD bitmap_bit_order {} (expected 0 LSBFirst or 1 MSBFirst)",
            fields.bitmap_bit_order
        )));
    }
    if !matches!(fields.bitmap_pad, 8 | 16 | 32) {
        return Err(decode_error(format!(
            "invalid XWD bitmap_pad {} (expected 8, 16, or 32)",
            fields.bitmap_pad
        )));
    }
    if fields.bits_per_rgb == 0 || fields.bits_per_rgb > 16 {
        return Err(decode_error(format!(
            "invalid XWD bits_per_rgb {} (expected 1..=16)",
            fields.bits_per_rgb
        )));
    }
    if fields.colormap_entries > XWD_MAX_COLORMAP_ENTRIES {
        return Err(CodecError::Unsupported(format!(
            "XWD colormap_entries {} exceeds the {XWD_MAX_COLORMAP_ENTRIES}-entry limit",
            fields.colormap_entries
        )));
    }
    let visual = fields.visual_class;
    if visual > VISUAL_DIRECT_COLOR {
        return Err(decode_error(format!(
            "invalid XWD visual_class {visual} (expected 0..=5)"
        )));
    }
    if visual == VISUAL_DIRECT_COLOR {
        return Err(CodecError::Unsupported(
            "XWD DirectColor visuals are not supported".to_string(),
        ));
    }
    if visual == VISUAL_TRUE_COLOR {
        if fields.ncolors as usize > MAX_XWD_TRUECOLOR_COLORS {
            return Err(CodecError::Unsupported(format!(
                "XWD TrueColor color table has {} entries, exceeding the {MAX_XWD_TRUECOLOR_COLORS}-entry limit",
                fields.ncolors
            )));
        }
    } else if fields.ncolors > MAX_XWD_COLORS as u32 {
        return Err(CodecError::Unsupported(format!(
            "XWD color table has {} entries, exceeding the {MAX_XWD_COLORS}-entry limit",
            fields.ncolors
        )));
    }

    let (plane_count, row_needed, xy_planes, probe_bits_per_pixel) = match format {
        FORMAT_ZPIXMAP => {
            if depth > bpp {
                return Err(decode_error(format!(
                    "XWD pixmap_depth {depth} exceeds bits_per_pixel {bpp}"
                )));
            }
            let row_bits = u64::from(width)
                .checked_mul(u64::from(bpp))
                .ok_or_else(|| CodecError::Unsupported("XWD scanline size overflows".to_string()))?;
            let row_needed_u64 = xcreate_image_row_bytes(row_bits, fields.bitmap_pad)
                .ok_or_else(|| CodecError::Unsupported("XWD scanline size overflows".to_string()))?;
            let row_needed = usize::try_from(row_needed_u64).map_err(|_| {
                CodecError::Unsupported("XWD scanline size overflows usize".to_string())
            })?;
            (1usize, row_needed, false, bpp as u16)
        }
        FORMAT_XYBITMAP => {
            if depth != 1 {
                return Err(decode_error(format!(
                    "XWD XYBitmap requires pixmap_depth 1, got {depth}"
                )));
            }
            if bpp != 1 {
                return Err(decode_error(format!(
                    "XWD XYBitmap requires bits_per_pixel 1, got {bpp}"
                )));
            }
            if fields.bitmap_unit > fields.bitmap_pad {
                return Err(decode_error(format!(
                    "XWD XY formats require bitmap_unit {} <= bitmap_pad {}",
                    fields.bitmap_unit, fields.bitmap_pad
                )));
            }
            let row_bits = u64::from(width)
                .checked_add(u64::from(fields.xoffset))
                .ok_or_else(|| CodecError::Unsupported("XWD bitmap row size overflows".to_string()))?;
            let row_needed_u64 = xcreate_image_row_bytes(row_bits, fields.bitmap_pad)
                .ok_or_else(|| CodecError::Unsupported("XWD bitmap row size overflows".to_string()))?;
            let row_needed = usize::try_from(row_needed_u64).map_err(|_| {
                CodecError::Unsupported("XWD bitmap row size overflows usize".to_string())
            })?;
            (1usize, row_needed, true, 1u16)
        }
        FORMAT_XYPIXMAP => {
            if bpp != 1 && bpp != depth {
                return Err(decode_error(format!(
                    "XWD XYPixmap requires bits_per_pixel 1 (or pixmap_depth), got {bpp}"
                )));
            }
            if fields.bitmap_unit > fields.bitmap_pad {
                return Err(decode_error(format!(
                    "XWD XY formats require bitmap_unit {} <= bitmap_pad {}",
                    fields.bitmap_unit, fields.bitmap_pad
                )));
            }
            let plane_count = usize::try_from(depth)
                .map_err(|_| CodecError::Unsupported("XWD plane count overflows usize".to_string()))?;
            let row_bits = u64::from(width)
                .checked_add(u64::from(fields.xoffset))
                .ok_or_else(|| CodecError::Unsupported("XWD bitmap row size overflows".to_string()))?;
            let row_needed_u64 = xcreate_image_row_bytes(row_bits, fields.bitmap_pad)
                .ok_or_else(|| CodecError::Unsupported("XWD bitmap row size overflows".to_string()))?;
            let row_needed = usize::try_from(row_needed_u64).map_err(|_| {
                CodecError::Unsupported("XWD bitmap row size overflows usize".to_string())
            })?;
            (plane_count, row_needed, true, depth as u16)
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "XWD pixmap format {other} is not supported"
            )));
        }
    };
    let bytes_per_line = usize::try_from(fields.bytes_per_line).map_err(|_| {
        CodecError::Unsupported("XWD bytes_per_line overflows usize".to_string())
    })?;
    if bytes_per_line < row_needed {
        return Err(decode_error(format!(
            "XWD bytes_per_line {bytes_per_line} is shorter than the required {row_needed} byte(s) for bitmap_pad {}",
            fields.bitmap_pad
        )));
    }
    let working_bytes = u64::from(fields.bytes_per_line)
        .checked_mul(u64::from(height))
        .and_then(|value| value.checked_mul(plane_count as u64))
        .ok_or_else(|| CodecError::Unsupported("XWD image data size overflows".to_string()))?;
    if working_bytes > MAX_XWD_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD image data exceeds the {MAX_XWD_WORKING_BYTES}-byte working limit"
        )));
    }
    let data_bytes = usize::try_from(working_bytes)
        .map_err(|_| CodecError::Unsupported("XWD image data overflows usize".to_string()))?;
    let ncolors = usize::try_from(fields.ncolors)
        .map_err(|_| CodecError::Unsupported("XWD ncolors overflows usize".to_string()))?;
    let palette_bytes = ncolors
        .checked_mul(XWD_COLOR_BYTES)
        .ok_or_else(|| CodecError::Unsupported("XWD color table size overflows".to_string()))?;
    let data_offset = header_size
        .checked_add(palette_bytes)
        .ok_or_else(|| CodecError::Unsupported("XWD data offset overflows".to_string()))?;
    if data_offset > bytes.len() {
        return Err(decode_error(format!(
            "truncated XWD color table: need {palette_bytes} byte(s) after the {header_size}-byte header, got {}",
            bytes.len().saturating_sub(header_size)
        )));
    }
    let remaining = bytes.len() - data_offset;
    if remaining < data_bytes {
        return Err(decode_error(format!(
            "truncated XWD image data: expected {data_bytes} byte(s), got {remaining}"
        )));
    }
    if remaining > data_bytes {
        return Err(decode_error(format!(
            "XWD image data has {} trailing byte(s) after the expected {data_bytes} byte(s)",
            remaining - data_bytes
        )));
    }

    let byte_order_lsb = fields.byte_order == 0;
    if !xy_planes && visual != VISUAL_TRUE_COLOR && depth != bpp {
        return Err(decode_error(format!(
            "XWD non-truecolor image requires pixmap_depth equal to bits_per_pixel, got depth {depth} and bits_per_pixel {bpp}"
        )));
    }
    let value_bits = if xy_planes { depth } else { bpp };
    let (layout, color_type, channels, bits_per_channel) = match visual {
        VISUAL_TRUE_COLOR => {
            if fields.ncolors != 0 {
                validate_truecolor_color_table(bytes, header_size, ncolors)?;
            }
            let red = parse_channel_mask(fields.red_mask, depth, fields.bits_per_rgb, "red")?;
            let green = parse_channel_mask(fields.green_mask, depth, fields.bits_per_rgb, "green")?;
            let blue = parse_channel_mask(fields.blue_mask, depth, fields.bits_per_rgb, "blue")?;
            if red.mask & green.mask != 0 || red.mask & blue.mask != 0 || green.mask & blue.mask != 0 {
                return Err(decode_error("XWD TrueColor masks overlap"));
            }
            let bits_per_channel = red.width.max(green.width).max(blue.width) as u8;
            (
                XwdLayout::TrueColor { red, green, blue },
                "rgb",
                3u8,
                bits_per_channel,
            )
        }
        VISUAL_PSEUDO_COLOR | VISUAL_STATIC_COLOR => {
            if !xy_planes && !matches!(bpp, 1 | 8) {
                return Err(CodecError::Unsupported(format!(
                    "XWD indexed visuals are not supported with {bpp}-bit pixels (supported: 1, 8)"
                )));
            }
            if value_bits > 8 {
                return Err(CodecError::Unsupported(format!(
                    "XWD indexed visuals with {value_bits}-bit pixels are not supported (supported: up to 8)"
                )));
            }
            if fields.ncolors == 0 {
                return Err(decode_error(
                    "XWD indexed image requires a nonzero color table (ncolors)",
                ));
            }
            let max_entries = 1u32 << value_bits;
            if fields.colormap_entries < fields.ncolors || fields.colormap_entries > max_entries {
                return Err(decode_error(format!(
                    "XWD indexed colormap_entries {} is incompatible with ncolors {} and {value_bits}-bit pixels",
                    fields.colormap_entries, fields.ncolors
                )));
            }
            let max_index = 1usize << value_bits;
            let palette = parse_xwd_palette(bytes, header_size, ncolors, max_index)?;
            (
                XwdLayout::Indexed {
                    palette,
                    pixel_bits: value_bits as u8,
                },
                "indexed",
                1u8,
                value_bits as u8,
            )
        }
        VISUAL_STATIC_GRAY | VISUAL_GRAY_SCALE => {
            if !xy_planes && !matches!(bpp, 1 | 8 | 16) {
                return Err(CodecError::Unsupported(format!(
                    "XWD grayscale visuals are not supported with {bpp}-bit pixels (supported: 1, 8, 16)"
                )));
            }
            if fields.ncolors > 0 {
                if value_bits > 8 {
                    return Err(CodecError::Unsupported(format!(
                        "XWD grayscale color tables are not supported for {value_bits}-bit pixels"
                    )));
                }
                let max_entries = 1u32 << value_bits;
                if fields.colormap_entries < fields.ncolors
                    || fields.colormap_entries > max_entries
                {
                    return Err(decode_error(format!(
                        "XWD grayscale colormap_entries {} is incompatible with ncolors {} and {value_bits}-bit pixels",
                        fields.colormap_entries, fields.ncolors
                    )));
                }
                let max_index = 1usize << value_bits;
                let palette = parse_xwd_palette(bytes, header_size, ncolors, max_index)?;
                (
                    XwdLayout::Indexed {
                        palette,
                        pixel_bits: value_bits as u8,
                    },
                    "indexed",
                    1u8,
                    value_bits as u8,
                )
            } else {
                let color_type = if value_bits == 1 {
                    "blackandwhite"
                } else {
                    "grayscale"
                };
                (
                    XwdLayout::Grayscale {
                        pixel_bits: value_bits as u8,
                    },
                    color_type,
                    1u8,
                    value_bits as u8,
                )
            }
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "XWD visual class {other} is not supported"
            )));
        }
    };
    let pixels_usize = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("XWD pixel count overflows usize".to_string()))?;
    let xoffset = usize::try_from(fields.xoffset)
        .map_err(|_| CodecError::Unsupported("XWD xoffset overflows usize".to_string()))?;
    Ok(XwdHeader {
        width,
        height,
        bits_per_pixel: bpp,
        xoffset,
        bitmap_unit_bits: fields.bitmap_unit as usize,
        byte_order_lsb,
        bit_order_msb: fields.bitmap_bit_order == 1,
        bytes_per_line,
        pixels: pixels_usize,
        data_offset,
        data_bytes,
        plane_count,
        xy_planes,
        layout,
        color_type,
        channels,
        bits_per_channel,
        probe_bits_per_pixel,
    })
}

fn xy_pixel_bit(row: &[u8], x: usize, header: &XwdHeader) -> Result<u32, CodecError> {
    let xoff = x
        .checked_add(header.xoffset)
        .ok_or_else(|| decode_error("XWD XY pixel coordinate overflows"))?;
    let unit_bits = header.bitmap_unit_bits;
    let unit_bytes = unit_bits / 8;
    let unit_start = (xoff / unit_bits)
        .checked_mul(unit_bytes)
        .ok_or_else(|| decode_error("XWD XY bitmap unit offset overflows"))?;
    let unit_end = unit_start
        .checked_add(unit_bytes)
        .ok_or_else(|| decode_error("XWD XY bitmap unit range overflows"))?;
    let raw = row
        .get(unit_start..unit_end)
        .ok_or_else(|| decode_error("XWD XY bitmap row is truncated"))?;
    let mut unit = [0u8; 4];
    unit[..unit_bytes].copy_from_slice(raw);
    // Xlib XYNORMALIZE: present the bitmap unit in LSBFirst byte and bit
    // order before indexing the bit inside the unit.
    if header.byte_order_lsb != !header.bit_order_msb {
        unit[..unit_bytes].reverse();
    }
    if header.bit_order_msb {
        for byte in &mut unit[..unit_bytes] {
            *byte = byte.reverse_bits();
        }
    }
    let bit = xoff % unit_bits;
    Ok(u32::from((unit[bit / 8] >> (bit % 8)) & 1))
}

/// Decode an XWD stream into a straight-alpha RGBA8 frame (alpha always 255).
///
/// The version 7 header (always big-endian), layout, masks or color table,
/// row stride, pixel byte order, and exact image data length are validated
/// before allocation. Unsupported formats/visuals/pixel depths return
/// `CodecError::Unsupported`; malformed, truncated, overrunning, or trailing
/// input returns `CodecError::Decode`. XWD has no alpha channel, so output is
/// always opaque.
pub fn decode_xwd(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_xwd_header(bytes)?;
    let width = header.width as usize;
    let height = header.height as usize;
    let data_end = header
        .data_offset
        .checked_add(header.data_bytes)
        .ok_or_else(|| decode_error("XWD image data range overflows"))?;
    let data = bytes
        .get(header.data_offset..data_end)
        .ok_or_else(|| decode_error("XWD image data is missing"))?;
    let output_len = header
        .pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("XWD RGBA output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    let plane_stride = header
        .bytes_per_line
        .checked_mul(height)
        .ok_or_else(|| decode_error("XWD plane stride overflows"))?;

    for y in 0..height {
        for x in 0..width {
            let value = if header.xy_planes {
                let row_offset = y * header.bytes_per_line;
                let mut value = 0u32;
                for plane in 0..header.plane_count {
                    let plane_row_offset = plane
                        .checked_mul(plane_stride)
                        .and_then(|offset| offset.checked_add(row_offset))
                        .ok_or_else(|| decode_error("XWD plane row offset overflows"))?;
                    let row_end = plane_row_offset
                        .checked_add(header.bytes_per_line)
                        .ok_or_else(|| decode_error("XWD plane row range overflows"))?;
                    let row = data
                        .get(plane_row_offset..row_end)
                        .ok_or_else(|| decode_error("XWD plane row is truncated"))?;
                    value = (value << 1) | xy_pixel_bit(row, x, &header)?;
                }
                value
            } else {
                let row_offset = y * header.bytes_per_line;
                let row_end = row_offset
                    .checked_add(header.bytes_per_line)
                    .ok_or_else(|| decode_error("XWD scanline range overflows"))?;
                let row = data
                    .get(row_offset..row_end)
                    .ok_or_else(|| decode_error("XWD scanline is truncated"))?;
                match header.bits_per_pixel {
                    1 => {
                        let byte = row
                            .get(x / 8)
                            .copied()
                            .ok_or_else(|| decode_error("XWD bitmap row is truncated"))?;
                        let shift = if header.bit_order_msb {
                            7 - (x % 8)
                        } else {
                            x % 8
                        };
                        u32::from((byte >> shift) & 1)
                    }
                    8 => u32::from(
                        row.get(x)
                            .copied()
                            .ok_or_else(|| decode_error("XWD pixel is truncated"))?,
                    ),
                    16 => {
                        let offset = x
                            .checked_mul(2)
                            .ok_or_else(|| decode_error("XWD pixel offset overflows"))?;
                        let bytes = row
                            .get(offset..offset + 2)
                            .ok_or_else(|| decode_error("XWD 16-bit pixel is truncated"))?;
                        u32::from(read_u16_endian(bytes, header.byte_order_lsb))
                    }
                    24 => {
                        let offset = x
                            .checked_mul(3)
                            .ok_or_else(|| decode_error("XWD pixel offset overflows"))?;
                        let bytes = row
                            .get(offset..offset + 3)
                            .ok_or_else(|| decode_error("XWD 24-bit pixel is truncated"))?;
                        if header.byte_order_lsb {
                            u32::from(bytes[0])
                                | (u32::from(bytes[1]) << 8)
                                | (u32::from(bytes[2]) << 16)
                        } else {
                            (u32::from(bytes[0]) << 16)
                                | (u32::from(bytes[1]) << 8)
                                | u32::from(bytes[2])
                        }
                    }
                    32 => {
                        let offset = x
                            .checked_mul(4)
                            .ok_or_else(|| decode_error("XWD pixel offset overflows"))?;
                        let bytes = row
                            .get(offset..offset + 4)
                            .ok_or_else(|| decode_error("XWD 32-bit pixel is truncated"))?;
                        read_u32_endian(bytes, header.byte_order_lsb)
                    }
                    other => {
                        return Err(CodecError::Unsupported(format!(
                            "XWD bits_per_pixel {other} is not supported"
                        )));
                    }
                }
            };
            let rgb = match &header.layout {
                XwdLayout::TrueColor { red, green, blue } => {
                    [red.extract(value), green.extract(value), blue.extract(value)]
                }
                XwdLayout::Indexed { palette, .. } => {
                    let index = usize::try_from(value)
                        .map_err(|_| decode_error("XWD palette index overflows"))?;
                    palette
                        .get(index)
                        .copied()
                        .flatten()
                        .ok_or_else(|| {
                            decode_error(format!(
                                "XWD palette index {index} at pixel ({x},{y}) is missing from the color table"
                            ))
                        })?
                }
                XwdLayout::Grayscale { pixel_bits } => {
                    let gray = scale_to_u8(value, u32::from(*pixel_bits));
                    [gray, gray, gray]
                }
            };
            let pixel_index = y
                .checked_mul(width)
                .and_then(|row| row.checked_add(x))
                .ok_or_else(|| decode_error("XWD pixel index overflows"))?;
            let pixel_offset = pixel_index
                .checked_mul(4)
                .ok_or_else(|| decode_error("XWD RGBA offset overflows"))?;
            let slot = rgba
                .get_mut(pixel_offset..pixel_offset + 4)
                .ok_or_else(|| decode_error("XWD RGBA output range overflows"))?;
            slot[0] = rgb[0];
            slot[1] = rgb[1];
            slot[2] = rgb[2];
            slot[3] = 255;
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic XWD v7 ZPixmap TrueColor image.
///
/// The header is always big-endian, while `byte_order` 0 declares LSBFirst
/// 32-bit pixel words. Output has 32 bits per pixel at depth 24, standard
/// red/green/blue masks, `bytes_per_line` = width * 4, window name
/// `NinoCut\0` (`header_size` 108), and B/G/R/0 pixel bytes. Alpha is
/// discarded (XWD has no alpha; decoded output is opaque). Dimensions and
/// output size are bounded to 16,384 per side, 64 Mi pixels, and 256 MiB;
/// oversized frames return `CodecError::Unsupported` and invalid frames
/// return `CodecError::InvalidFrame`.
pub fn encode_xwd(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "XWD dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_XWD_DIMENSION || height > MAX_XWD_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "XWD dimensions exceed the {MAX_XWD_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("XWD pixel count overflows".to_string()))?;
    if pixels > MAX_XWD_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "XWD dimensions exceed the {MAX_XWD_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("XWD RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_XWD_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD RGBA input exceeds the {MAX_XWD_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "XWD frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("XWD width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("XWD height overflows usize".to_string()))?;
    let bytes_per_line = width_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("XWD bytes_per_line overflows".to_string()))?;
    let bytes_per_line_u32 = u32::try_from(bytes_per_line)
        .map_err(|_| CodecError::Unsupported("XWD bytes_per_line exceeds u32".to_string()))?;
    let header_size = XWD_HEADER_BYTES
        .checked_add(XWD_WINDOW_NAME.len())
        .ok_or_else(|| CodecError::Unsupported("XWD header size overflows".to_string()))?;
    let header_size_u32 = u32::try_from(header_size)
        .map_err(|_| CodecError::Unsupported("XWD header size exceeds u32".to_string()))?;
    let data_bytes = bytes_per_line
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("XWD image data size overflows".to_string()))?;
    if data_bytes > MAX_XWD_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD output exceeds the {MAX_XWD_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_bytes = header_size
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Unsupported("XWD output size overflows".to_string()))?;
    if total_bytes > MAX_XWD_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XWD output exceeds the {MAX_XWD_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut bytes = Vec::with_capacity(total_bytes);
    let push = |bytes: &mut Vec<u8>, value: u32| {
        bytes.extend_from_slice(&value.to_be_bytes());
    };
    push(&mut bytes, header_size_u32);
    push(&mut bytes, XWD_FILE_VERSION);
    push(&mut bytes, FORMAT_ZPIXMAP);
    push(&mut bytes, 24);
    push(&mut bytes, width);
    push(&mut bytes, height);
    push(&mut bytes, 0);
    push(&mut bytes, 0);
    push(&mut bytes, ENCODE_BITMAP_UNIT);
    push(&mut bytes, 0);
    push(&mut bytes, ENCODE_BITMAP_PAD);
    push(&mut bytes, ENCODE_BITS_PER_PIXEL);
    push(&mut bytes, bytes_per_line_u32);
    push(&mut bytes, VISUAL_TRUE_COLOR);
    push(&mut bytes, ENCODE_RED_MASK);
    push(&mut bytes, ENCODE_GREEN_MASK);
    push(&mut bytes, ENCODE_BLUE_MASK);
    push(&mut bytes, ENCODE_BITS_PER_RGB);
    push(&mut bytes, 0);
    push(&mut bytes, 0);
    push(&mut bytes, width);
    push(&mut bytes, height);
    push(&mut bytes, 0);
    push(&mut bytes, 0);
    push(&mut bytes, 0);
    bytes.extend_from_slice(XWD_WINDOW_NAME);
    for pixel in rgba.chunks_exact(4) {
        let red = pixel[0];
        let green = pixel[1];
        let blue = pixel[2];
        bytes.push(blue);
        bytes.push(green);
        bytes.push(red);
        bytes.push(0);
    }
    Ok(bytes)
}

/// Probe an XWD stream without allocating its pixels.
pub(crate) fn probe_xwd(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_xwd_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Xwd);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("xwd".to_string());
    info.image_bits_per_channel = Some(header.bits_per_channel);
    info.image_channels = Some(header.channels);
    info.image_color_type = Some(header.color_type.to_string());
    info.image_compression = Some("raw".to_string());
    info.video_bits_per_pixel = Some(header.probe_bits_per_pixel);
    Ok(info)
}
