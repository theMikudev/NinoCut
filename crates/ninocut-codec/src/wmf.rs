//! Native Windows Metafile (`.wmf`) raster decoder and encoder.
//!
//! Decoding accepts little-endian WMF streams bounded to 16,384 pixels per
//! side, 64 Mi pixels, 256 MiB input/output, and 256 MiB working data. An
//! optional 22-byte placeable header (`0x9AC6CDD7`) is validated for its
//! reserved-zero field, XOR checksum over the first ten 16-bit words, and
//! positive bounding rectangle. The 18-byte standard header must start
//! immediately after the placeable header (or at byte 0), declare type 1 or 2,
//! header size 9 words, version `0x0300`, a 32-bit size in 16-bit words that
//! matches the exact remaining file length, and a `MaxRecord` of at least 3
//! words that fits the record area. Version `0x0100` returns
//! `CodecError::Unsupported`; other versions and header mismatches return
//! `CodecError::Decode`.
//!
//! Every record starts with a 32-bit `RecordSize` in 16-bit words (including
//! the 6-byte `RecordSize` and `RecordFunction` fields), must be at least 3
//! words and at most `MaxRecord`, and must fit the declared file size. The
//! low byte of `RecordFunction` selects the operation; for bitmap blits the
//! high byte is validated as specified below. `META_EOF` must be exactly
//! `0x0000` with size 3 words, and no bytes may follow it. Consecutive raster
//! records are composited onto an opaque white RGBA8 canvas. When a valid
//! placeable header is present, the canvas dimensions are its bounding-box
//! width and height and its origin is `(0, 0)` in raw logical coordinates.
//! Without a placeable header, the canvas is `(0, 0)` to the maximum positive
//! raster destination extent. Destinations are clipped to the canvas and may
//! start at negative logical coordinates.
//!
//! Supported raster records:
//! - `META_DIBBITBLT` (low byte `0x40`, 22-byte fixed header plus packed DIB):
//!   `SRCCOPY` only, `(xSrc, ySrc, Width, Height)` copied to
//!   `(xDest, yDest, Width, Height)`. With a bitmap the high byte of
//!   `RecordFunction` must be 9; the without-bitmap playback-DC variant
//!   (`RecordSize == high_byte + 3`) returns `CodecError::Unsupported`.
//! - `META_DIBSTRETCHBLT` (low byte `0x41`, 26-byte fixed header plus packed
//!   DIB): `SRCCOPY` only, `(xSrc, ySrc, SrcWidth, SrcHeight)` scaled with
//!   integer nearest-neighbor mapping to `(xDest, yDest, DestWidth,
//!   DestHeight)`. The high byte of `RecordFunction` must be 11; the
//!   without-bitmap variant (`RecordSize == high_byte + 3`) returns
//!   `CodecError::Unsupported`.
//! - `META_SETDIBTODEV` (low byte `0x33`, 24-byte fixed header plus packed
//!   DIB): signed destination `(xDest, yDest)` and signed source
//!   `(xDib, yDib)`/`Width`/`Height`, unsigned `StartScan`/`ScanCount`, and
//!   destination size `Width` by `Height`. Scanline clamping, lower-left
//!   source mapping, effective band height, source clipping, and no-draw
//!   cases follow the Wine `SetDIBitsToDevice` behavior with `SRCCOPY`
//!   semantics and `DIB_RGB_COLORS`; records that draw nothing are valid
//!   no-ops.
//! - `META_STRETCHDIB` (low byte `0x43`, 28-byte fixed header plus packed
//!   DIB): `SRCCOPY` only, `(xSrc, ySrc, SrcWidth, SrcHeight)` scaled to
//!   `(xDest, yDest, DestWidth, DestHeight)`; opposite signs of source and
//!   destination extents mirror that axis. For `META_SETDIBTODEV` and
//!   `META_STRETCHDIB`, the record-function high byte is ignored and the low
//!   byte must match.
//!
//! WMF packed DIBs use `BITMAPCOREHEADER` or `BITMAPINFOHEADER`/V2/V3/V4/V5
//! (40, 52, 56, 108, 124 bytes), 1/4/8-bit indexed palettes, 16-bit 5-5-5 or
//! `BI_BITFIELDS`, 24-bit BGR, and 32-bit BGRA or `BI_BITFIELDS`, with
//! 4-byte aligned rows. The packed header, masks, palette, and pixel bits must
//! consume the record payload, with at most one trailing zero pad byte; full-
//! bitmap records require the exact full pixel byte count, while
//! `META_SETDIBTODEV` also accepts a partial/banded DIB containing exactly
//! the effective band rows of its header layout.
//! Color usage other than `DIB_RGB_COLORS` (0), ROPs other than `SRCCOPY`,
//! RLE/JPEG/PNG/CMYK/compressed DIB layouts, and without-bitmap blits return
//! `CodecError::Unsupported`. Only safe cosmetic/object/palette metadata
//! records are accepted as deterministic no-ops. Mapping, window/viewport,
//! clipping, save/restore, vector, text, flood-fill, pattern-blit, escape, and
//! unknown records return `CodecError::Unsupported` naming the function. A
//! stream with no raster records returns `CodecError::Unsupported`.
//! Probing validates the header, records, raster plans, packed-DIB payloads,
//! readable source pixels, canvas limits, and work budget without allocating
//! pixels, and returns media info only for streams that decode accepts.
//!
//! Encoding writes a deterministic 22-byte placeable header (`bbox (0, 0,
//! width, height)`, `Inch=1440`, valid XOR checksum), an 18-byte standard
//! header (type 1, header size 9, version `0x0300`, exact total size in
//! words, zero objects/parameters, and `MaxRecord` equal to the `META_STRETCHDIB`
//! record size), one `META_STRETCHDIB` record (`0x0F43`, `SRCCOPY`,
//! `DIB_RGB_COLORS`, packed 32-bit `BI_RGB` bottom-up `BITMAPINFOHEADER` DIB
//! with opaque alpha), and a 6-byte `META_EOF`. Alpha is discarded to opaque
//! 255; RGB values roundtrip exactly. Oversized frames return
//! `CodecError::Unsupported` and invalid frames return
//! `CodecError::InvalidFrame`.

use crate::dib::{
    DibInfo, RasterOp, RasterWorkBudget, clipped_destination_pixels, compose_raster,
    parse_dib_header, plan_setdibits, put_u16, put_u32, read_i16, read_u16, read_u32,
    validate_raster_pixels, validate_source_rect, write_bgra_bottom_up,
    write_bitmap_info_header_40,
};
use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported WMF side length in pixels.
pub const MAX_WMF_DIMENSION: u32 = 16_384;
/// Maximum supported WMF pixel count.
pub const MAX_WMF_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted WMF input size in bytes.
pub const MAX_WMF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced WMF output size in bytes.
pub const MAX_WMF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded or encoded WMF image data in bytes.
pub const MAX_WMF_WORKING_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum cumulative clipped destination pixels composited across all raster
/// records of one decoded WMF stream (four full 64 Mi-pixel canvases).
pub const MAX_WMF_COMPOSITE_PIXELS: u64 = 4 * MAX_WMF_PIXELS;

const CODEC: &str = "WMF";
const PLACEABLE_KEY: u32 = 0x9AC6_CDD7;
const PLACEABLE_HEADER_BYTES: usize = 22;
const STANDARD_HEADER_BYTES: usize = 18;
const STANDARD_HEADER_WORDS: u16 = 9;
const WMF_VERSION_0300: u16 = 0x0300;
const WMF_VERSION_0100: u16 = 0x0100;
const WMF_RECORD_HEADER_BYTES: usize = 6;
const WMF_EOF_BYTES: usize = 6;
const WMF_EOF_WORDS: u32 = 3;
const DIBBITBLT_FIXED_BYTES: usize = 22;
const DIBBITBLT_FIXED_WORDS: u32 = 11;
const DIBSTRETCHBLT_FIXED_BYTES: usize = 26;
const DIBSTRETCHBLT_FIXED_WORDS: u32 = 13;
const SETDIBTODEV_FIXED_BYTES: usize = 24;
const STRETCHDIB_FIXED_BYTES: usize = 28;
const STRETCHDIB_FIXED_WORDS: u32 = 14;
const WMF_ENCODE_STRETCHDIB_FIXED_AND_HEADER_BYTES: usize = 68;
const WMF_ENCODE_STRETCHDIB_FUNC: u16 = 0x0F43;
const WMF_ENCODE_PLACEABLE_INCH: u16 = 1440;
const SRCCOPY: u32 = 0x00CC_0020;
const DIB_RGB_COLORS_U16: u16 = 0;

const FN_META_EOF: u8 = 0x00;
const FN_META_DIBBITBLT: u8 = 0x40;
const FN_META_DIBSTRETCHBLT: u8 = 0x41;
const FN_META_SETDIBTODEV: u8 = 0x33;
const FN_META_STRETCHDIB: u8 = 0x43;

#[derive(Clone, Copy, Debug)]
struct WmfHeader {
    placeable_dims: Option<(u32, u32)>,
    wmf_start: usize,
    records_start: usize,
    max_record_words: u32,
}

#[derive(Clone, Copy, Debug)]
struct WmfScan {
    raster_records: usize,
    extent_right: i64,
    extent_bottom: i64,
}

#[derive(Clone, Copy, Debug)]
struct SetDibtodevGeometry {
    scan_count: u32,
    start_scan: u32,
    y_dib: i64,
    x_dib: i64,
    height: u32,
    width: u32,
    y_dest: i64,
    x_dest: i64,
}

fn decode_error(message: impl AsRef<str>) -> CodecError {
    CodecError::Decode(format!("{CODEC} {}", message.as_ref()))
}

fn unsupported(message: impl AsRef<str>) -> CodecError {
    CodecError::Unsupported(format!("{CODEC} {}", message.as_ref()))
}

fn validate_canvas_dimensions(width: u32, height: u32) -> Result<(u32, u32, u64), CodecError> {
    if width > MAX_WMF_DIMENSION || height > MAX_WMF_DIMENSION {
        return Err(unsupported(format!(
            "dimensions {width}x{height} exceed the {MAX_WMF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| unsupported("canvas pixel count overflows"))?;
    if pixels > MAX_WMF_PIXELS {
        return Err(unsupported(format!(
            "dimensions {width}x{height} exceed the {MAX_WMF_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| unsupported("canvas RGBA size overflows"))?;
    if output_bytes > MAX_WMF_WORKING_BYTES as u64 {
        return Err(unsupported(format!(
            "canvas RGBA data exceeds the {MAX_WMF_WORKING_BYTES}-byte limit"
        )));
    }
    Ok((width, height, output_bytes))
}

fn parse_wmf_header(bytes: &[u8]) -> Result<WmfHeader, CodecError> {
    if bytes.len() > MAX_WMF_INPUT_BYTES {
        return Err(unsupported(format!(
            "input exceeds the {MAX_WMF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < STANDARD_HEADER_BYTES {
        return Err(decode_error("truncated WMF header"));
    }
    let mut wmf_start = 0usize;
    let mut placeable_dims = None;
    if bytes.len() >= 4 && read_u32(bytes, 0, CODEC)? == PLACEABLE_KEY {
        if bytes.len() < PLACEABLE_HEADER_BYTES {
            return Err(decode_error("truncated WMF placeable header"));
        }
        let left = i64::from(read_i16(bytes, 6, CODEC)?);
        let top = i64::from(read_i16(bytes, 8, CODEC)?);
        let right = i64::from(read_i16(bytes, 10, CODEC)?);
        let bottom = i64::from(read_i16(bytes, 12, CODEC)?);
        if right <= left || bottom <= top {
            return Err(decode_error(
                "placeable bounding rectangle must have positive width and height",
            ));
        }
        let width = u32::try_from(right - left)
            .map_err(|_| unsupported("placeable bounding box width exceeds u32"))?;
        let height = u32::try_from(bottom - top)
            .map_err(|_| unsupported("placeable bounding box height exceeds u32"))?;
        let reserved = read_u32(bytes, 16, CODEC)?;
        if reserved != 0 {
            return Err(decode_error(format!(
                "placeable reserved field must be 0, got {reserved}"
            )));
        }
        let mut checksum: u16 = 0;
        for word_index in 0..10usize {
            checksum ^= read_u16(bytes, word_index * 2, CODEC)?;
        }
        let stored_checksum = read_u16(bytes, 20, CODEC)?;
        if checksum != stored_checksum {
            return Err(decode_error(format!(
                "placeable checksum 0x{stored_checksum:04X} does not match computed 0x{checksum:04X}"
            )));
        }
        placeable_dims = Some((width, height));
        wmf_start = PLACEABLE_HEADER_BYTES;
    }

    if bytes.len() < wmf_start + STANDARD_HEADER_BYTES {
        return Err(decode_error("truncated WMF standard header"));
    }
    let header = &bytes[wmf_start..];
    let mt_type = read_u16(header, 0, CODEC)?;
    if mt_type != 1 && mt_type != 2 {
        return Err(decode_error(format!(
            "standard header type must be 1 or 2, got {mt_type}"
        )));
    }
    let header_words = read_u16(header, 2, CODEC)?;
    if header_words != STANDARD_HEADER_WORDS {
        return Err(decode_error(format!(
            "standard header size must be {STANDARD_HEADER_WORDS} words, got {header_words}"
        )));
    }
    let version = read_u16(header, 4, CODEC)?;
    if version == WMF_VERSION_0100 {
        return Err(unsupported(
            "WMF version 0x0100 (Aldus DIB) is not supported",
        ));
    }
    if version != WMF_VERSION_0300 {
        return Err(decode_error(format!(
            "invalid WMF standard header version 0x{version:04X}"
        )));
    }
    let size_low = u32::from(read_u16(header, 6, CODEC)?);
    let size_high = u32::from(read_u16(header, 8, CODEC)?);
    let size_words = size_low | (size_high << 16);
    if size_words < 9 {
        return Err(decode_error(format!(
            "WMF declared size {size_words} words is smaller than the 9-word header"
        )));
    }
    let declared_bytes = u64::from(size_words)
        .checked_mul(2)
        .ok_or_else(|| decode_error("WMF declared byte size overflows"))?;
    let expected_total = (wmf_start as u64)
        .checked_add(declared_bytes)
        .ok_or_else(|| decode_error("WMF total size overflows"))?;
    if expected_total != bytes.len() as u64 {
        return Err(decode_error(format!(
            "WMF declared size {size_words} words ({expected_total} bytes from file start) does not match file length {}",
            bytes.len()
        )));
    }
    let _number_of_objects = read_u16(header, 10, CODEC)?;
    let max_record_words = read_u32(header, 12, CODEC)?;
    if max_record_words < WMF_EOF_WORDS {
        return Err(decode_error(format!(
            "MaxRecord must be at least {WMF_EOF_WORDS} words, got {max_record_words}"
        )));
    }
    let records_start = wmf_start
        .checked_add(STANDARD_HEADER_BYTES)
        .ok_or_else(|| decode_error("WMF records offset overflows"))?;
    let record_area_bytes = bytes
        .len()
        .checked_sub(records_start)
        .ok_or_else(|| decode_error("WMF file is shorter than its header"))?;
    let max_record_bytes = u64::from(max_record_words)
        .checked_mul(2)
        .ok_or_else(|| decode_error("MaxRecord byte size overflows"))?;
    if max_record_bytes > record_area_bytes as u64 {
        return Err(decode_error(format!(
            "MaxRecord {max_record_words} words exceeds the {record_area_bytes}-byte record area"
        )));
    }
    let _number_of_members = read_u16(header, 16, CODEC)?;
    Ok(WmfHeader {
        placeable_dims,
        wmf_start,
        records_start,
        max_record_words,
    })
}

fn parse_packed_dib_sections<'a>(
    dib: &'a [u8],
    record_name: &str,
) -> Result<(DibInfo, &'a [u8]), CodecError> {
    let info = parse_dib_header(dib, CODEC)?;
    let bits_region = dib.get(info.header_bytes..).ok_or_else(|| {
        decode_error(format!(
            "{record_name} packed DIB is missing its pixel data"
        ))
    })?;
    Ok((info, bits_region))
}

fn validate_packed_dib_payload<'a>(
    record_name: &str,
    expected_bytes: usize,
    bits_region: &'a [u8],
) -> Result<&'a [u8], CodecError> {
    if bits_region.len() < expected_bytes {
        return Err(decode_error(format!(
            "{record_name} packed DIB pixel data is truncated (need {expected_bytes} bytes, got {})",
            bits_region.len()
        )));
    }
    let bits = bits_region.get(..expected_bytes).ok_or_else(|| {
        decode_error(format!(
            "{record_name} packed DIB pixel data is truncated (need {expected_bytes} bytes, got {})",
            bits_region.len()
        ))
    })?;
    let trailing = bits_region.get(expected_bytes..).ok_or_else(|| {
        decode_error(format!("{record_name} packed DIB pixel data is truncated"))
    })?;
    if trailing.len() > 1 {
        return Err(decode_error(format!(
            "{record_name} packed DIB has {} trailing bytes after pixel data",
            trailing.len()
        )));
    }
    if let Some(&pad) = trailing.first() {
        if pad != 0 {
            return Err(decode_error(format!(
                "{record_name} packed DIB trailing pad byte must be 0"
            )));
        }
    }
    Ok(bits)
}

fn parse_packed_dib<'a>(
    dib: &'a [u8],
    record_name: &str,
) -> Result<(DibInfo, &'a [u8]), CodecError> {
    let (info, bits_region) = parse_packed_dib_sections(dib, record_name)?;
    let bits = validate_packed_dib_payload(record_name, info.bits_bytes, bits_region)?;
    Ok((info, bits))
}

fn validate_setdibtodev_bits<'a>(
    record_name: &str,
    bits_region: &'a [u8],
    full_bytes: usize,
    band_bytes: usize,
    effective_height: u32,
) -> Result<&'a [u8], CodecError> {
    if effective_height == 0 || band_bytes == full_bytes {
        return validate_packed_dib_payload(record_name, full_bytes, bits_region);
    }
    let len = bits_region.len();
    let full_matches = len == full_bytes || full_bytes.checked_add(1) == Some(len);
    let band_matches = len == band_bytes || band_bytes.checked_add(1) == Some(len);
    if full_matches {
        return validate_packed_dib_payload(record_name, full_bytes, bits_region);
    }
    if band_matches {
        return validate_packed_dib_payload(record_name, band_bytes, bits_region);
    }
    if len > full_bytes {
        return Err(decode_error(format!(
            "{record_name} packed DIB has {} trailing bytes after pixel data",
            len - full_bytes
        )));
    }
    if len < band_bytes {
        return Err(decode_error(format!(
            "{record_name} packed DIB pixel data is truncated (need {band_bytes} bytes, got {len})"
        )));
    }
    Err(decode_error(format!(
        "{record_name} packed DIB pixel data size {len} does not match the expected {band_bytes} band bytes ({effective_height} scanline(s)) or full bitmap {full_bytes} bytes"
    )))
}

fn require_src_copy(record_name: &str, rop: u32) -> Result<(), CodecError> {
    if rop == SRCCOPY {
        Ok(())
    } else {
        Err(unsupported(format!(
            "{record_name} ROP 0x{rop:08X} is not supported (only SRCCOPY 0x{SRCCOPY:08X})"
        )))
    }
}

fn require_rgb_colors(record_name: &str, usage: u16) -> Result<(), CodecError> {
    if usage == DIB_RGB_COLORS_U16 {
        Ok(())
    } else {
        Err(unsupported(format!(
            "{record_name} color usage {usage} is not supported (only DIB_RGB_COLORS 0)"
        )))
    }
}

fn validate_bitmap_blit_function(
    rd_size: u32,
    function: u16,
    fixed_words: u32,
    fixed_bytes: usize,
    record_len: usize,
    record_name: &str,
) -> Result<(), CodecError> {
    if record_len < fixed_bytes || rd_size < fixed_words {
        return Err(decode_error(format!(
            "{record_name} record is truncated (need at least {fixed_bytes} bytes / {fixed_words} words)"
        )));
    }
    let high_byte = u32::from(function >> 8);
    if rd_size == high_byte.saturating_add(3) {
        return Err(unsupported(format!(
            "{record_name} without bitmap (playback DC source) is not supported"
        )));
    }
    let target_words = rd_size - fixed_words;
    let expected_high = rd_size
        .checked_sub(2)
        .and_then(|value| value.checked_sub(target_words))
        .ok_or_else(|| decode_error(format!("{record_name} record size underflows")))?;
    if high_byte != expected_high {
        return Err(decode_error(format!(
            "{record_name} RecordFunction high byte {high_byte} must be {expected_high}"
        )));
    }
    Ok(())
}

fn dibbitblt_geometry(
    record: &[u8],
    rd_size: u32,
    function: u16,
) -> Result<(i64, i64, u32, u32, i64, i64), CodecError> {
    const NAME: &str = "META_DIBBITBLT";
    validate_bitmap_blit_function(
        rd_size,
        function,
        DIBBITBLT_FIXED_WORDS,
        DIBBITBLT_FIXED_BYTES,
        record.len(),
        NAME,
    )?;
    let y_src = i64::from(read_i16(record, 10, CODEC)?);
    let x_src = i64::from(read_i16(record, 12, CODEC)?);
    let height = read_i16(record, 14, CODEC)?;
    let width = read_i16(record, 16, CODEC)?;
    let y_dest = i64::from(read_i16(record, 18, CODEC)?);
    let x_dest = i64::from(read_i16(record, 20, CODEC)?);
    if width <= 0 || height <= 0 {
        return Err(decode_error(format!(
            "{NAME} width and height must be positive"
        )));
    }
    let width_u32 = u32::try_from(width).map_err(|_| decode_error("width overflows"))?;
    let height_u32 = u32::try_from(height).map_err(|_| decode_error("height overflows"))?;
    Ok((x_src, y_src, width_u32, height_u32, x_dest, y_dest))
}

fn dibstretchblt_geometry(
    record: &[u8],
    rd_size: u32,
    function: u16,
) -> Result<(i64, i64, u32, u32, i64, i64, u32, u32), CodecError> {
    const NAME: &str = "META_DIBSTRETCHBLT";
    validate_bitmap_blit_function(
        rd_size,
        function,
        DIBSTRETCHBLT_FIXED_WORDS,
        DIBSTRETCHBLT_FIXED_BYTES,
        record.len(),
        NAME,
    )?;
    let src_height = read_i16(record, 10, CODEC)?;
    let src_width = read_i16(record, 12, CODEC)?;
    let y_src = i64::from(read_i16(record, 14, CODEC)?);
    let x_src = i64::from(read_i16(record, 16, CODEC)?);
    let dest_height = read_i16(record, 18, CODEC)?;
    let dest_width = read_i16(record, 20, CODEC)?;
    let y_dest = i64::from(read_i16(record, 22, CODEC)?);
    let x_dest = i64::from(read_i16(record, 24, CODEC)?);
    if src_height <= 0 || src_width <= 0 || dest_height <= 0 || dest_width <= 0 {
        return Err(decode_error(format!(
            "{NAME} source and destination dimensions must be positive"
        )));
    }
    let src_width_u32 =
        u32::try_from(src_width).map_err(|_| decode_error("source width overflows"))?;
    let src_height_u32 =
        u32::try_from(src_height).map_err(|_| decode_error("source height overflows"))?;
    let dest_width_u32 =
        u32::try_from(dest_width).map_err(|_| decode_error("destination width overflows"))?;
    let dest_height_u32 =
        u32::try_from(dest_height).map_err(|_| decode_error("destination height overflows"))?;
    Ok((
        x_src,
        y_src,
        src_width_u32,
        src_height_u32,
        x_dest,
        y_dest,
        dest_width_u32,
        dest_height_u32,
    ))
}

fn setdibtodev_geometry(record: &[u8]) -> Result<SetDibtodevGeometry, CodecError> {
    const NAME: &str = "META_SETDIBTODEV";
    if record.len() < SETDIBTODEV_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {SETDIBTODEV_FIXED_BYTES} bytes)"
        )));
    }
    let color_usage = read_u16(record, 6, CODEC)?;
    require_rgb_colors(NAME, color_usage)?;
    let scan_count = u32::from(read_u16(record, 8, CODEC)?);
    let start_scan = u32::from(read_u16(record, 10, CODEC)?);
    let y_dib = i64::from(read_i16(record, 12, CODEC)?);
    let x_dib = i64::from(read_i16(record, 14, CODEC)?);
    let height_i = read_i16(record, 16, CODEC)?;
    let width_i = read_i16(record, 18, CODEC)?;
    let y_dest = i64::from(read_i16(record, 20, CODEC)?);
    let x_dest = i64::from(read_i16(record, 22, CODEC)?);
    if width_i <= 0 || height_i <= 0 {
        return Err(decode_error(format!(
            "{NAME} width and height must be positive"
        )));
    }
    let width = u32::try_from(width_i).map_err(|_| decode_error("width overflows"))?;
    let height = u32::try_from(height_i).map_err(|_| decode_error("height overflows"))?;
    Ok(SetDibtodevGeometry {
        scan_count,
        start_scan,
        y_dib,
        x_dib,
        height,
        width,
        y_dest,
        x_dest,
    })
}

fn stretchdib_geometry(record: &[u8]) -> Result<(i64, i64, u32, u32, bool, bool), CodecError> {
    const NAME: &str = "META_STRETCHDIB";
    if record.len() < STRETCHDIB_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {STRETCHDIB_FIXED_BYTES} bytes)"
        )));
    }
    let rop = read_u32(record, 6, CODEC)?;
    require_src_copy(NAME, rop)?;
    let color_usage = read_u16(record, 10, CODEC)?;
    require_rgb_colors(NAME, color_usage)?;
    let src_height_i = read_i16(record, 12, CODEC)?;
    let src_width_i = read_i16(record, 14, CODEC)?;
    let _y_src = read_i16(record, 16, CODEC)?;
    let _x_src = read_i16(record, 18, CODEC)?;
    let dest_height_i = read_i16(record, 20, CODEC)?;
    let dest_width_i = read_i16(record, 22, CODEC)?;
    let y_dest = i64::from(read_i16(record, 24, CODEC)?);
    let x_dest = i64::from(read_i16(record, 26, CODEC)?);
    if src_height_i == 0 || src_width_i == 0 || dest_height_i == 0 || dest_width_i == 0 {
        return Err(decode_error(format!(
            "{NAME} source and destination dimensions must be nonzero"
        )));
    }
    let mirror_x = (src_width_i < 0) != (dest_width_i < 0);
    let mirror_y = (src_height_i < 0) != (dest_height_i < 0);
    let dest_w = u32::from(dest_width_i.unsigned_abs());
    let dest_h = u32::from(dest_height_i.unsigned_abs());
    Ok((x_dest, y_dest, dest_w, dest_h, mirror_x, mirror_y))
}

fn update_wmf_extent(
    extent_right: &mut i64,
    extent_bottom: &mut i64,
    x_dest: i64,
    y_dest: i64,
    dest_w: u32,
    dest_h: u32,
) -> Result<(), CodecError> {
    let right = x_dest
        .checked_add(i64::from(dest_w))
        .ok_or_else(|| decode_error("destination right edge overflows"))?;
    let bottom = y_dest
        .checked_add(i64::from(dest_h))
        .ok_or_else(|| decode_error("destination bottom edge overflows"))?;
    *extent_right = (*extent_right).max(right.max(0));
    *extent_bottom = (*extent_bottom).max(bottom.max(0));
    Ok(())
}

fn scan_wmf_records(bytes: &[u8], header: &WmfHeader) -> Result<WmfScan, CodecError> {
    let mut offset = header.records_start;
    let mut raster_records = 0usize;
    let mut extent_right: i64 = 0;
    let mut extent_bottom: i64 = 0;
    let mut saw_eof = false;
    while offset < bytes.len() {
        if bytes.len() - offset < WMF_RECORD_HEADER_BYTES {
            return Err(decode_error("truncated WMF record header"));
        }
        let rd_size = read_u32(bytes, offset, CODEC)?;
        if rd_size < 3 {
            return Err(decode_error(format!(
                "WMF record size must be at least 3 words, got {rd_size}"
            )));
        }
        if rd_size > header.max_record_words {
            return Err(decode_error(format!(
                "WMF record size {rd_size} words exceeds MaxRecord {}",
                header.max_record_words
            )));
        }
        let record_bytes = usize::try_from(rd_size)
            .ok()
            .and_then(|words| words.checked_mul(2))
            .ok_or_else(|| decode_error("WMF record byte size overflows"))?;
        let end = offset
            .checked_add(record_bytes)
            .ok_or_else(|| decode_error("WMF record range overflows"))?;
        if end > bytes.len() {
            return Err(decode_error(format!(
                "truncated WMF record (declared {record_bytes} bytes)"
            )));
        }
        let function = read_u16(bytes, offset + 4, CODEC)?;
        let record = &bytes[offset..end];
        if function == 0x0000 {
            if rd_size != WMF_EOF_WORDS {
                return Err(decode_error(format!(
                    "META_EOF RecordSize must be {WMF_EOF_WORDS} words, got {rd_size}"
                )));
            }
            if end != bytes.len() {
                return Err(decode_error("WMF contains data after the META_EOF record"));
            }
            saw_eof = true;
            break;
        }
        let low = (function & 0x00FF) as u8;
        match low {
            FN_META_DIBBITBLT => {
                let op = plan_dibbitblt(record)?;
                update_wmf_extent(
                    &mut extent_right,
                    &mut extent_bottom,
                    op.dest_x,
                    op.dest_y,
                    op.dest_w,
                    op.dest_h,
                )?;
                raster_records = raster_records
                    .checked_add(1)
                    .ok_or_else(|| decode_error("raster record count overflows"))?;
            }
            FN_META_DIBSTRETCHBLT => {
                let op = plan_dibstretchblt(record)?;
                update_wmf_extent(
                    &mut extent_right,
                    &mut extent_bottom,
                    op.dest_x,
                    op.dest_y,
                    op.dest_w,
                    op.dest_h,
                )?;
                raster_records = raster_records
                    .checked_add(1)
                    .ok_or_else(|| decode_error("raster record count overflows"))?;
            }
            FN_META_SETDIBTODEV => {
                let _ = plan_setdibtodev(record)?;
                let geometry = setdibtodev_geometry(record)?;
                update_wmf_extent(
                    &mut extent_right,
                    &mut extent_bottom,
                    geometry.x_dest,
                    geometry.y_dest,
                    geometry.width,
                    geometry.height,
                )?;
                raster_records = raster_records
                    .checked_add(1)
                    .ok_or_else(|| decode_error("raster record count overflows"))?;
            }
            FN_META_STRETCHDIB => {
                let op = plan_stretchdib(record)?;
                update_wmf_extent(
                    &mut extent_right,
                    &mut extent_bottom,
                    op.dest_x,
                    op.dest_y,
                    op.dest_w,
                    op.dest_h,
                )?;
                raster_records = raster_records
                    .checked_add(1)
                    .ok_or_else(|| decode_error("raster record count overflows"))?;
            }
            _ if is_wmf_noop_function(function) => {}
            _ => {
                return Err(unsupported(format!(
                    "WMF record function 0x{function:04X} ({}) is not supported",
                    wmf_function_name(low)
                )));
            }
        }
        offset = end;
    }
    if !saw_eof {
        return Err(decode_error("WMF is missing its META_EOF record"));
    }
    Ok(WmfScan {
        raster_records,
        extent_right,
        extent_bottom,
    })
}

fn is_wmf_noop_function(function: u16) -> bool {
    matches!(
        (function & 0x00FF) as u8,
        0x01 // META_SETBKCOLOR
            | 0x02 // META_SETBKMODE
            | 0x04 // META_SETROP2
            | 0x06 // META_SETPOLYFILLMODE
            | 0x07 // META_SETSTRETCHBLTMODE
            | 0x08 // META_SETTEXTCHAREXTRA
            | 0x09 // META_SETTEXTCOLOR
            | 0x0A // META_SETTEXTJUSTIFICATION
            | 0x2D // META_SELECTOBJECT
            | 0x2E // META_SETTEXTALIGN
            | 0x31 // META_SETMAPPERFLAGS
            | 0x34 // META_SELECTPALETTE
            | 0x35 // META_REALIZEPALETTE
            | 0x36 // META_ANIMATEPALETTE
            | 0x37 // META_SETPALENTRIES
            | 0x39 // META_RESIZEPALETTE
            | 0x42 // META_DIBCREATEPATTERNBRUSH
            | 0x49 // META_SETLAYOUT
            | 0xF0 // META_DELETEOBJECT
            | 0xF7 // META_CREATEPALETTE
            | 0xF9 // META_CREATEPATTERNBRUSH
            | 0xFA // META_CREATEPENINDIRECT
            | 0xFB // META_CREATEFONTINDIRECT
            | 0xFC // META_CREATEBRUSHINDIRECT
            | 0xFF // META_CREATEREGION
    )
}

fn wmf_function_name(low: u8) -> &'static str {
    match low {
        0x00 => "META_EOF",
        0x03 => "META_SETMAPMODE",
        0x0B => "META_SETWINDOWORG",
        0x0C => "META_SETWINDOWEXT",
        0x0D => "META_SETVIEWPORTORG",
        0x0E => "META_SETVIEWPORTEXT",
        0x0F => "META_OFFSETWINDOWORG",
        0x10 => "META_SCALEWINDOWEXT",
        0x11 => "META_OFFSETVIEWPORTORG",
        0x12 => "META_SCALEVIEWPORTEXT",
        0x15 => "META_EXCLUDECLIPRECT",
        0x16 => "META_INTERSECTCLIPRECT",
        0x18 => "META_ELLIPSE",
        0x19 => "META_FLOODFILL",
        0x1B => "META_RECTANGLE",
        0x1C => "META_ROUNDRECT",
        0x1D => "META_PATBLT",
        0x1E => "META_SAVEDC",
        0x20 => "META_OFFSETCLIPRGN",
        0x21 => "META_TEXTOUT",
        0x22 => "META_BITBLT",
        0x23 => "META_STRETCHBLT",
        0x24 => "META_POLYGON",
        0x25 => "META_POLYLINE",
        0x26 => "META_ESCAPE",
        0x27 => "META_RESTOREDC",
        0x28 => "META_FILLREGION",
        0x29 => "META_FRAMEREGION",
        0x38 => "META_POLYPOLYGON",
        _ => "unrecognized function",
    }
}

fn canvas_dimensions(header: &WmfHeader, scan: &WmfScan) -> Result<(u32, u32), CodecError> {
    if let Some((width, height)) = header.placeable_dims {
        validate_canvas_dimensions(width, height)?;
        return Ok((width, height));
    }
    if scan.extent_right <= 0 || scan.extent_bottom <= 0 {
        return Err(decode_error(
            "WMF raster destination extents are empty",
        ));
    }
    if scan.extent_right > i64::from(MAX_WMF_DIMENSION)
        || scan.extent_bottom > i64::from(MAX_WMF_DIMENSION)
    {
        return Err(unsupported(format!(
            "raster destination extents {}x{} exceed the {MAX_WMF_DIMENSION}-pixel side limit",
            scan.extent_right, scan.extent_bottom
        )));
    }
    let width = u32::try_from(scan.extent_right)
        .map_err(|_| unsupported("canvas width exceeds u32"))?;
    let height = u32::try_from(scan.extent_bottom)
        .map_err(|_| unsupported("canvas height exceeds u32"))?;
    validate_canvas_dimensions(width, height)?;
    Ok((width, height))
}

fn plan_dibbitblt(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "META_DIBBITBLT";
    let rd_size = read_u32(record, 0, CODEC)?;
    let function = read_u16(record, 4, CODEC)?;
    let (x_src, y_src, width, height, x_dest, y_dest) =
        dibbitblt_geometry(record, rd_size, function)?;
    let rop = read_u32(record, 6, CODEC)?;
    require_src_copy(NAME, rop)?;
    let (info, bits) = parse_packed_dib(&record[DIBBITBLT_FIXED_BYTES..], NAME)?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, width, height, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w: width,
        src_h: height,
        dest_x: x_dest,
        dest_y: y_dest,
        dest_w: width,
        dest_h: height,
        mirror_x: false,
        mirror_y: false,
        blend: None,
    })
}

fn plan_dibstretchblt(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "META_DIBSTRETCHBLT";
    let rd_size = read_u32(record, 0, CODEC)?;
    let function = read_u16(record, 4, CODEC)?;
    let (x_src, y_src, src_w, src_h, x_dest, y_dest, dest_w, dest_h) =
        dibstretchblt_geometry(record, rd_size, function)?;
    let rop = read_u32(record, 6, CODEC)?;
    require_src_copy(NAME, rop)?;
    let (info, bits) = parse_packed_dib(&record[DIBSTRETCHBLT_FIXED_BYTES..], NAME)?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, src_w, src_h, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w,
        src_h,
        dest_x: x_dest,
        dest_y: y_dest,
        dest_w,
        dest_h,
        mirror_x: false,
        mirror_y: false,
        blend: None,
    })
}

fn plan_setdibtodev(record: &[u8]) -> Result<Option<RasterOp<'_>>, CodecError> {
    const NAME: &str = "META_SETDIBTODEV";
    let geometry = setdibtodev_geometry(record)?;
    let (info, bits_region) = parse_packed_dib_sections(
        &record[SETDIBTODEV_FIXED_BYTES..],
        NAME,
    )?;
    let plan = plan_setdibits(
        &info,
        geometry.x_dest,
        geometry.y_dest,
        geometry.x_dib,
        geometry.y_dib,
        geometry.width,
        geometry.height,
        geometry.start_scan,
        geometry.scan_count,
        CODEC,
        NAME,
    )?;
    let band_bytes = usize::try_from(plan.effective_height)
        .ok()
        .and_then(|rows| rows.checked_mul(info.row_stride))
        .ok_or_else(|| decode_error("packed DIB band size overflows"))?;
    let bits = validate_setdibtodev_bits(
        NAME,
        bits_region,
        info.bits_bytes,
        band_bytes,
        plan.effective_height,
    )?;
    let Some(draw) = plan.draw else {
        return Ok(None);
    };
    let mut info = info;
    info.height = plan.effective_height;
    info.bits_bytes = band_bytes;
    Ok(Some(RasterOp {
        info,
        bits,
        src_x: draw.src_x,
        src_y: draw.src_y,
        src_w: draw.width,
        src_h: draw.height,
        dest_x: draw.dest_x,
        dest_y: draw.dest_y,
        dest_w: draw.width,
        dest_h: draw.height,
        mirror_x: false,
        mirror_y: false,
        blend: None,
    }))
}

fn plan_stretchdib(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "META_STRETCHDIB";
    let rd_size = read_u32(record, 0, CODEC)?;
    if rd_size < STRETCHDIB_FIXED_WORDS || record.len() < STRETCHDIB_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {STRETCHDIB_FIXED_BYTES} bytes)"
        )));
    }
    let (x_dest, y_dest, _dest_w, _dest_h, mirror_x, mirror_y) = stretchdib_geometry(record)?;
    let src_height_i = read_i16(record, 12, CODEC)?;
    let src_width_i = read_i16(record, 14, CODEC)?;
    let y_src = i64::from(read_i16(record, 16, CODEC)?);
    let x_src = i64::from(read_i16(record, 18, CODEC)?);
    let dest_height_i = read_i16(record, 20, CODEC)?;
    let dest_width_i = read_i16(record, 22, CODEC)?;
    let src_w = u32::from(src_width_i.unsigned_abs());
    let src_h = u32::from(src_height_i.unsigned_abs());
    let dest_w = u32::from(dest_width_i.unsigned_abs());
    let dest_h = u32::from(dest_height_i.unsigned_abs());
    let (info, bits) = parse_packed_dib(&record[STRETCHDIB_FIXED_BYTES..], NAME)?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, src_w, src_h, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w,
        src_h,
        dest_x: x_dest,
        dest_y: y_dest,
        dest_w,
        dest_h,
        mirror_x,
        mirror_y,
        blend: None,
    })
}

fn process_wmf_records(
    bytes: &[u8],
    header: &WmfHeader,
    width: u32,
    height: u32,
    mut canvas: Option<&mut [u8]>,
    validate_pixels: bool,
    budget: &mut RasterWorkBudget,
) -> Result<(), CodecError> {
    let mut offset = header.records_start;
    while offset < bytes.len() {
        let rd_size = read_u32(bytes, offset, CODEC)?;
        let function = read_u16(bytes, offset + 4, CODEC)?;
        if function == 0x0000 {
            break;
        }
        let record_bytes = usize::try_from(rd_size)
            .ok()
            .and_then(|words| words.checked_mul(2))
            .ok_or_else(|| decode_error("WMF record byte size overflows"))?;
        let end = offset
            .checked_add(record_bytes)
            .ok_or_else(|| decode_error("WMF record range overflows"))?;
        if end > bytes.len() {
            return Err(decode_error("truncated WMF record"));
        }
        let record = &bytes[offset..end];
        let low = (function & 0x00FF) as u8;
        let op = match low {
            FN_META_DIBBITBLT => Some(plan_dibbitblt(record)?),
            FN_META_DIBSTRETCHBLT => Some(plan_dibstretchblt(record)?),
            FN_META_SETDIBTODEV => plan_setdibtodev(record)?,
            FN_META_STRETCHDIB => Some(plan_stretchdib(record)?),
            _ => None,
        };
        if let Some(op) = op {
            if let Some(canvas) = canvas.as_deref_mut() {
                compose_raster(canvas, width, height, &op, 0, 0, budget, CODEC)?;
            } else if validate_pixels {
                validate_raster_pixels(&op, 0, 0, width, height, budget, CODEC)?;
            } else {
                let pixels = clipped_destination_pixels(
                    op.dest_x,
                    op.dest_y,
                    op.dest_w,
                    op.dest_h,
                    0,
                    0,
                    width,
                    height,
                    CODEC,
                )?;
                budget.charge(pixels, CODEC)?;
            }
        }
        offset = end;
    }
    Ok(())
}

/// Decode a WMF stream to an opaque RGBA8 frame.
///
/// The supported header, placeable-header, record, packed-DIB, and
/// compositing rules, typed unsupported errors, strict bounds checks, and
/// canvas derivation are documented in the module documentation. Valid WMF
/// streams with no supported raster records, unsupported records, without-
/// bitmap blits, non-`SRCCOPY` raster operations, non-DIB color usage, version
/// `0x0100`, and compressed or unsupported DIB layouts return
/// `CodecError::Unsupported`. Exceeding the cumulative
/// `MAX_WMF_COMPOSITE_PIXELS` work budget returns `CodecError::Unsupported`.
/// Malformed, truncated, mismatched, or overflowing structures return
/// `CodecError::Decode`.
pub fn decode_wmf(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_wmf_header(bytes)?;
    let scan = scan_wmf_records(bytes, &header)?;
    if scan.raster_records == 0 {
        return Err(unsupported("WMF contains no raster records"));
    }
    let (width, height) = canvas_dimensions(&header, &scan)?;
    let (_, _, output_bytes_u64) = validate_canvas_dimensions(width, height)?;
    let output_bytes = usize::try_from(output_bytes_u64)
        .map_err(|_| unsupported("canvas RGBA size overflows usize"))?;
    if output_bytes > MAX_WMF_OUTPUT_BYTES {
        return Err(unsupported(format!(
            "canvas RGBA output exceeds the {MAX_WMF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut preflight_budget = RasterWorkBudget::new(MAX_WMF_COMPOSITE_PIXELS);
    process_wmf_records(
        bytes,
        &header,
        width,
        height,
        None,
        false,
        &mut preflight_budget,
    )?;
    let mut canvas = Vec::new();
    canvas.try_reserve_exact(output_bytes).map_err(|_| {
        unsupported(format!(
            "unable to allocate {output_bytes} byte(s) for WMF RGBA output"
        ))
    })?;
    canvas.resize(output_bytes, 255);
    let mut decode_budget = RasterWorkBudget::new(MAX_WMF_COMPOSITE_PIXELS);
    process_wmf_records(
        bytes,
        &header,
        width,
        height,
        Some(&mut canvas),
        false,
        &mut decode_budget,
    )?;
    Frame::new(width, height, canvas).map_err(|error| decode_error(error.to_string()))
}

fn write_i16(bytes: &mut [u8], offset: usize, value: i16) {
    put_u16(bytes, offset, value as u16);
}

fn placeable_checksum(bytes: &[u8]) -> u16 {
    let mut checksum: u16 = 0;
    for word_index in 0..10usize {
        if let Some(slice) = bytes.get(word_index * 2..word_index * 2 + 2) {
            checksum ^= u16::from_le_bytes([slice[0], slice[1]]);
        }
    }
    checksum
}

/// Encode an RGBA8 frame as a deterministic placeable WMF metafile.
///
/// Output consists of a 22-byte placeable header with bounding box
/// `(0, 0, width, height)`, `Inch=1440`, reserved zero, and a valid XOR
/// checksum; an 18-byte standard header with type 1, header size 9, version
/// `0x0300`, exact size in 16-bit words, zero objects/parameters, and
/// `MaxRecord` equal to the stretch record size; one `META_STRETCHDIB` record
/// (`0x0F43`, `SRCCOPY`, `DIB_RGB_COLORS`, packed 32-bit `BI_RGB` bottom-up
/// `BITMAPINFOHEADER` DIB with opaque alpha); and a 6-byte `META_EOF`. Alpha
/// is discarded to opaque 255; RGB values roundtrip exactly. Oversized frames
/// return `CodecError::Unsupported` and invalid frames return
/// `CodecError::InvalidFrame`.
pub fn encode_wmf(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "WMF dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_WMF_DIMENSION || height > MAX_WMF_DIMENSION {
        return Err(unsupported(format!(
            "dimensions exceed the {MAX_WMF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| unsupported("pixel count overflows"))?;
    if pixels > MAX_WMF_PIXELS {
        return Err(unsupported(format!(
            "dimensions exceed the {MAX_WMF_PIXELS}-pixel limit"
        )));
    }
    let rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| unsupported("RGBA size overflows"))?;
    if rgba_bytes as u64 > MAX_WMF_WORKING_BYTES {
        return Err(unsupported(format!(
            "image data exceeds the {MAX_WMF_WORKING_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "WMF frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let stretch_bytes = WMF_ENCODE_STRETCHDIB_FIXED_AND_HEADER_BYTES
        .checked_add(rgba_bytes)
        .ok_or_else(|| unsupported("stretch record size overflows"))?;
    if stretch_bytes % 2 != 0 {
        return Err(unsupported("stretch record byte size is not word-aligned"));
    }
    let stretch_words = u32::try_from(stretch_bytes / 2)
        .map_err(|_| unsupported("stretch record size exceeds u32 words"))?;
    let total_words = u64::from(STANDARD_HEADER_WORDS)
        .checked_add(u64::from(stretch_words))
        .and_then(|value| value.checked_add(u64::from(WMF_EOF_WORDS)))
        .ok_or_else(|| unsupported("WMF total word size overflows"))?;
    let total_words_u32 = u32::try_from(total_words)
        .map_err(|_| unsupported("WMF total size exceeds u32 words"))?;
    let standard_header_bytes = usize::try_from(total_words_u32)
        .ok()
        .and_then(|words| words.checked_mul(2))
        .ok_or_else(|| unsupported("WMF total byte size overflows"))?;
    let total_bytes = PLACEABLE_HEADER_BYTES
        .checked_add(standard_header_bytes)
        .ok_or_else(|| unsupported("WMF output size overflows"))?;
    if total_bytes > MAX_WMF_OUTPUT_BYTES {
        return Err(unsupported(format!(
            "output exceeds the {MAX_WMF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_i16 = i16::try_from(width).map_err(|_| unsupported("width exceeds i16"))?;
    let height_i16 = i16::try_from(height).map_err(|_| unsupported("height exceeds i16"))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(total_bytes).map_err(|_| {
        unsupported(format!(
            "unable to allocate {total_bytes} byte(s) for WMF output"
        ))
    })?;
    bytes.resize(total_bytes, 0);

    // Placeable header (22 bytes).
    put_u32(&mut bytes, 0, PLACEABLE_KEY);
    put_u16(&mut bytes, 4, 0);
    write_i16(&mut bytes, 6, 0);
    write_i16(&mut bytes, 8, 0);
    write_i16(&mut bytes, 10, width_i16);
    write_i16(&mut bytes, 12, height_i16);
    put_u16(&mut bytes, 14, WMF_ENCODE_PLACEABLE_INCH);
    put_u32(&mut bytes, 16, 0);
    let checksum = placeable_checksum(&bytes[..20]);
    put_u16(&mut bytes, 20, checksum);

    // Standard METAHEADER (18 bytes).
    let header_start = PLACEABLE_HEADER_BYTES;
    put_u16(&mut bytes, header_start, 1);
    put_u16(&mut bytes, header_start + 2, STANDARD_HEADER_WORDS);
    put_u16(&mut bytes, header_start + 4, WMF_VERSION_0300);
    put_u16(
        &mut bytes,
        header_start + 6,
        (total_words_u32 & 0xFFFF) as u16,
    );
    put_u16(
        &mut bytes,
        header_start + 8,
        (total_words_u32 >> 16) as u16,
    );
    put_u16(&mut bytes, header_start + 10, 0);
    put_u32(&mut bytes, header_start + 12, stretch_words);
    put_u16(&mut bytes, header_start + 16, 0);

    // META_STRETCHDIB record.
    let record_start = header_start + STANDARD_HEADER_BYTES;
    put_u32(&mut bytes, record_start, stretch_words);
    put_u16(&mut bytes, record_start + 4, WMF_ENCODE_STRETCHDIB_FUNC);
    put_u32(&mut bytes, record_start + 6, SRCCOPY);
    put_u16(&mut bytes, record_start + 10, DIB_RGB_COLORS_U16);
    write_i16(&mut bytes, record_start + 12, height_i16);
    write_i16(&mut bytes, record_start + 14, width_i16);
    write_i16(&mut bytes, record_start + 16, 0);
    write_i16(&mut bytes, record_start + 18, 0);
    write_i16(&mut bytes, record_start + 20, height_i16);
    write_i16(&mut bytes, record_start + 22, width_i16);
    write_i16(&mut bytes, record_start + 24, 0);
    write_i16(&mut bytes, record_start + 26, 0);
    write_bitmap_info_header_40(
        &mut bytes[record_start + STRETCHDIB_FIXED_BYTES
            ..record_start + WMF_ENCODE_STRETCHDIB_FIXED_AND_HEADER_BYTES],
        width,
        height,
    )?;
    let bits_start = record_start + WMF_ENCODE_STRETCHDIB_FIXED_AND_HEADER_BYTES;
    write_bgra_bottom_up(
        &mut bytes[bits_start..bits_start + rgba_bytes],
        rgba,
        width,
        height,
    )?;

    // META_EOF record.
    let eof_start = record_start + stretch_bytes;
    put_u32(&mut bytes, eof_start, WMF_EOF_WORDS);
    put_u16(&mut bytes, eof_start + 4, 0);
    Ok(bytes)
}

pub(crate) fn looks_like_wmf(prefix: &[u8]) -> bool {
    if prefix.len() >= 4 {
        let key = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
        if key == PLACEABLE_KEY {
            return true;
        }
    }
    if prefix.len() >= STANDARD_HEADER_BYTES {
        let mt_type = u16::from_le_bytes([prefix[0], prefix[1]]);
        let header_words = u16::from_le_bytes([prefix[2], prefix[3]]);
        let version = u16::from_le_bytes([prefix[4], prefix[5]]);
        let size_low = u32::from(u16::from_le_bytes([prefix[6], prefix[7]]));
        let size_high = u32::from(u16::from_le_bytes([prefix[8], prefix[9]]));
        let size_words = size_low | (size_high << 16);
        let max_record = u32::from_le_bytes([prefix[12], prefix[13], prefix[14], prefix[15]]);
        return (mt_type == 1 || mt_type == 2)
            && header_words == STANDARD_HEADER_WORDS
            && (version == WMF_VERSION_0300 || version == WMF_VERSION_0100)
            && size_words >= 12
            && max_record >= WMF_EOF_WORDS;
    }
    false
}

/// Probe a WMF stream without allocating its pixels.
pub(crate) fn probe_wmf(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_wmf_header(bytes)?;
    let scan = scan_wmf_records(bytes, &header)?;
    if scan.raster_records == 0 {
        return Err(unsupported("WMF contains no raster records"));
    }
    let (width, height) = canvas_dimensions(&header, &scan)?;
    let mut preflight_budget = RasterWorkBudget::new(MAX_WMF_COMPOSITE_PIXELS);
    process_wmf_records(
        bytes,
        &header,
        width,
        height,
        None,
        true,
        &mut preflight_budget,
    )?;
    let mut info = MediaInfo::empty(ContainerFormat::Wmf);
    info.width = Some(width);
    info.height = Some(height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("wmf".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_channels = Some(4);
    info.image_color_type = Some("rgba".to_string());
    info.image_compression = Some("metafile".to_string());
    info.video_bits_per_pixel = Some(32);
    Ok(info)
}