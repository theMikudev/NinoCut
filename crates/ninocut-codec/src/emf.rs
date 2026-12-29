//! Native Windows Enhanced Metafile (`.emf`) raster decoder and encoder.
//!
//! Decoding accepts little-endian EMF streams bounded to 16,384 pixels per
//! side, 64 Mi pixels, 256 MiB input/output, and 256 MiB working data. The
//! first record MUST be an `EMR_HEADER` record of at least 88 bytes whose
//! size is a multiple of four and fits the input. The record header checks the
//! EMF signature `0x464D4520`, version `0x10000`, exact total byte count at
//! `nBytes`, reserved field zero, positive bounds and frame rectangles,
//! description/pixel-format offsets when present, and the `nRecords` count.
//! Header sizes of 88, 100, and 108 or more bytes are accepted; extension
//! fields are read only when the declared record size includes them.
//!
//! Every record is four-byte aligned, at least eight bytes, and bounded by
//! the input. The first record is the header, no second header is allowed,
//! an `EMR_EOF` record is mandatory and must be last with no trailing data,
//! and its `SizeLast` field must equal the record size. Palette entries in
//! the EOF record are bounds-checked against the record before `SizeLast`
//! and otherwise ignored. The decoder composites the following raster record
//! subset onto an opaque white RGBA8 canvas derived from the header bounds
//! rectangle: the canvas origin is `(rclBounds.left, rclBounds.top)` and
//! its dimensions are `right - left` by `bottom - top`. Raster destination
//! coordinates are translated by subtracting that origin and clipped to the
//! canvas.
//!
//! Supported raster records:
//! - `EMR_BITBLT` (76): `SRCCOPY` only, source rectangle
//!   `(xSrc, ySrc, cxDest, cyDest)`, identity source transform required.
//! - `EMR_STRETCHBLT` (77): `SRCCOPY` only, source rectangle
//!   `(xSrc, ySrc, cxSrc, cySrc)` scaled with integer nearest-neighbor
//!   mapping to `(xDest, yDest, cxDest, cyDest)`, identity transform required.
//! - `EMR_SETDIBITSTODEVICE` (80): `SRCCOPY` semantics with signed
//!   destination `(xDest, yDest)` and signed lower-left source rectangle
//!   `(xSrc, ySrc, cxSrc, cySrc)`, unsigned `iStartScan`/`cScans`, and
//!   destination size `cxSrc` by `cySrc`. Scanline clamping, source-to-
//!   destination mapping, effective band height, source clipping, and
//!   no-draw cases follow the Wine `SetDIBitsToDevice` behavior; records that
//!   draw nothing are valid no-ops.
//! - `EMR_STRETCHDIBITS` (81): `SRCCOPY` only, source rectangle
//!   `(xSrc, ySrc, cxSrc, cySrc)` scaled to `(xDest, yDest, cxDest, cyDest)`;
//!   opposite signs of the source and destination extents mirror the
//!   corresponding axis.
//! - `EMR_ALPHABLEND` (114): `AC_SRC_OVER` only, with `AlphaFormat` 0
//!   (constant alpha) or 1 (`AC_SRC_ALPHA` and a 32-bit DIB), identity
//!   transform required. The effective alpha is
//!   `(src_a * const_a + 127) / 255` when source alpha is used and `const_a`
//!   otherwise; each color channel is blended over the opaque canvas with
//!   `(src_c * alpha + dst_c * (255 - alpha) + 127) / 255`.
//!
//! Raster records must use `DIB_RGB_COLORS` (0) and a source transform equal
//! to the identity matrix. Source DIBs are parsed from the record's
//! `BmiSrc`/`BitsSrc` ranges, which must be bounded, non-overlapping, and
//! outside the fixed record header. Full-bitmap raster records require
//! `BitsSrc` to match the exact full pixel byte count;
//! `EMR_SETDIBITSTODEVICE` also accepts a partial/banded DIB containing
//! exactly the effective band rows of its header layout. Supported DIB layouts are `BITMAPCOREHEADER` and
//! `BITMAPINFOHEADER`/V2/V3/V4/V5 (40, 52, 56, 108, 124 bytes), 1/4/8-bit
//! indexed palettes, 16-bit 5-5-5 or `BI_BITFIELDS`, 24-bit BGR, and 32-bit
//! BGRA or `BI_BITFIELDS`, with 4-byte aligned rows. RLE, JPEG, PNG, CMYK,
//! non-identity transforms, ROPs other than `SRCCOPY`, other color usage
//! modes, non-zero blend operations, and other alpha formats return
//! `CodecError::Unsupported`. Only safe metadata/object/palette/state records
//! that do not affect raster placement are accepted as deterministic no-ops.
//! All other records (mapping, clipping, transforms, paths, vector graphics,
//! text, masks, transparent blits, gradients, escapes, and unknown types)
//! return `CodecError::Unsupported` naming the record type. Streams with no
//! raster records also return `CodecError::Unsupported`.
//!
//! Encoding writes a deterministic 108-byte `EmfMetafileHeaderExtension2`-
//! style header, one `EMR_STRETCHDIBITS` record containing a bottom-up 32-bit
//! `BI_RGB` `BITMAPINFOHEADER` DIB, and a 20-byte `EMR_EOF`. The header uses
//! signature `0x464D4520`, version `0x10000`, bounds/frame `(0, 0, width,
//! height)`, zero handles/description/pixel-format fields, device size
//! `(width, height)`, and millimeter/micrometer sizes rounded from 96 DPI
//! (`width * 127 / 480`, `width * 3175 / 12`). The raster record uses
//! `SRCCOPY`, no mirroring, and opaque alpha; RGB values roundtrip exactly.
//! Invalid frames return `CodecError::InvalidFrame` and oversized dimensions
//! or outputs return `CodecError::Unsupported`.

use crate::dib::{
    BlendMode, DibInfo, RasterOp, RasterWorkBudget, clipped_destination_pixels, compose_raster,
    parse_dib_header, plan_setdibits, put_i32, put_u16, put_u32, read_i32, read_u16, read_u32,
    validate_source_rect, write_bgra_bottom_up, write_bitmap_info_header_40,
};
use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported EMF side length in pixels.
pub const MAX_EMF_DIMENSION: u32 = 16_384;
/// Maximum supported EMF pixel count.
pub const MAX_EMF_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted EMF input size in bytes.
pub const MAX_EMF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced EMF output size in bytes.
pub const MAX_EMF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded or encoded EMF image data in bytes.
pub const MAX_EMF_WORKING_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum cumulative clipped destination pixels composited across all raster
/// records of one decoded EMF stream (four full 64 Mi-pixel canvases).
pub const MAX_EMF_COMPOSITE_PIXELS: u64 = 4 * MAX_EMF_PIXELS;

const CODEC: &str = "EMF";
const EMF_MIN_HEADER_BYTES: usize = 88;
const EMF_HEADER_EXTENSION1_BYTES: usize = 100;
const EMF_HEADER_EXTENSION2_BYTES: usize = 108;
const EMF_SIGNATURE: u32 = 0x464D_4520;
const EMF_VERSION: u32 = 0x0001_0000;
const EMF_RECORD_HEADER_BYTES: usize = 8;
const EMF_EOF_BYTES: usize = 20;
const EMF_STRETCHDIBITS_FIXED_BYTES: usize = 80;
const EMF_BITBLT_FIXED_BYTES: usize = 100;
const EMF_STRETCHBLT_FIXED_BYTES: usize = 108;
const EMF_SETDIBITSTODEVICE_FIXED_BYTES: usize = 76;
const EMF_ALPHABLEND_FIXED_BYTES: usize = 108;
const EMF_DIB_HEADER_BYTES: usize = 40;
const EMF_ENCODE_STRETCHDIBITS_HEADER_BYTES: usize = 120;
const EMF_ENCODE_STRETCHDIBITS_BITS_OFFSET: u32 = 120;
const EMF_ENCODE_OUTPUT_HEADER_BYTES: usize = EMF_HEADER_EXTENSION2_BYTES;

const EMR_HEADER: u32 = 1;
const EMR_EOF: u32 = 14;
const EMR_BITBLT: u32 = 76;
const EMR_STRETCHBLT: u32 = 77;
const EMR_SETDIBITSTODEVICE: u32 = 80;
const EMR_STRETCHDIBITS: u32 = 81;
const EMR_ALPHABLEND: u32 = 114;

const SRCCOPY: u32 = 0x00CC_0020;
const DIB_RGB_COLORS: u32 = 0;

#[derive(Clone, Copy, Debug)]
struct EmfHeader {
    width: u32,
    height: u32,
    origin_x: i64,
    origin_y: i64,
    record_size: usize,
    n_records: u32,
}

fn decode_error(message: impl AsRef<str>) -> CodecError {
    CodecError::Decode(format!("{CODEC} {}", message.as_ref()))
}

fn unsupported(message: impl AsRef<str>) -> CodecError {
    CodecError::Unsupported(format!("{CODEC} {}", message.as_ref()))
}

fn read_bytes_u32(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    read_u32(bytes, offset, CODEC)
}

fn validate_canvas_dimensions(width: u32, height: u32) -> Result<(u32, u32, u64), CodecError> {
    if width > MAX_EMF_DIMENSION || height > MAX_EMF_DIMENSION {
        return Err(unsupported(format!(
            "dimensions {width}x{height} exceed the {MAX_EMF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| unsupported("canvas pixel count overflows"))?;
    if pixels > MAX_EMF_PIXELS {
        return Err(unsupported(format!(
            "dimensions {width}x{height} exceed the {MAX_EMF_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| unsupported("canvas RGBA size overflows"))?;
    if output_bytes > MAX_EMF_WORKING_BYTES as u64 {
        return Err(unsupported(format!(
            "canvas RGBA data exceeds the {MAX_EMF_WORKING_BYTES}-byte limit"
        )));
    }
    Ok((width, height, output_bytes))
}

fn parse_emf_header(bytes: &[u8]) -> Result<EmfHeader, CodecError> {
    if bytes.len() > MAX_EMF_INPUT_BYTES {
        return Err(unsupported(format!(
            "input exceeds the {MAX_EMF_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < EMF_MIN_HEADER_BYTES {
        return Err(decode_error("truncated header record"));
    }
    let record_type = read_bytes_u32(bytes, 0)?;
    if record_type != EMR_HEADER {
        return Err(decode_error(format!(
            "first record type must be EMR_HEADER (1), got {record_type}"
        )));
    }
    let record_size_u32 = read_bytes_u32(bytes, 4)?;
    let record_size = usize::try_from(record_size_u32)
        .map_err(|_| decode_error("header record size overflows"))?;
    if record_size < EMF_MIN_HEADER_BYTES || record_size % 4 != 0 {
        return Err(decode_error(format!(
            "header record size {record_size} must be a multiple of 4 and at least {EMF_MIN_HEADER_BYTES}"
        )));
    }
    if record_size > bytes.len() {
        return Err(decode_error(format!(
            "truncated header record (declared {record_size} bytes, file has {})",
            bytes.len()
        )));
    }
    let signature = read_bytes_u32(bytes, 40)?;
    if signature != EMF_SIGNATURE {
        return Err(decode_error(format!(
            "header signature 0x{signature:08X} does not match 0x{EMF_SIGNATURE:08X}"
        )));
    }
    let version = read_bytes_u32(bytes, 44)?;
    if version != EMF_VERSION {
        return Err(decode_error(format!(
            "unsupported EMF header version 0x{version:08X} (expected 0x{EMF_VERSION:08X})"
        )));
    }
    let file_bytes = read_bytes_u32(bytes, 48)?;
    let file_bytes_usize = usize::try_from(file_bytes)
        .map_err(|_| decode_error("header nBytes overflows"))?;
    if file_bytes_usize != bytes.len() {
        return Err(decode_error(format!(
            "header nBytes {file_bytes} does not match file length {}",
            bytes.len()
        )));
    }
    let n_records = read_bytes_u32(bytes, 52)?;
    let reserved = read_u16(bytes, 58, CODEC)?;
    if reserved != 0 {
        return Err(decode_error(format!(
            "header reserved field must be 0, got {reserved}"
        )));
    }

    let left = i64::from(read_i32(bytes, 8, CODEC)?);
    let top = i64::from(read_i32(bytes, 12, CODEC)?);
    let right = i64::from(read_i32(bytes, 16, CODEC)?);
    let bottom = i64::from(read_i32(bytes, 20, CODEC)?);
    let bounds_width = right - left;
    let bounds_height = bottom - top;
    if bounds_width <= 0 || bounds_height <= 0 {
        return Err(decode_error(
            "header bounds rectangle must have positive width and height",
        ));
    }
    let width = u32::try_from(bounds_width)
        .map_err(|_| unsupported("header bounds width exceeds u32"))?;
    let height = u32::try_from(bounds_height)
        .map_err(|_| unsupported("header bounds height exceeds u32"))?;
    validate_canvas_dimensions(width, height)?;

    let frame_left = i64::from(read_i32(bytes, 24, CODEC)?);
    let frame_top = i64::from(read_i32(bytes, 28, CODEC)?);
    let frame_right = i64::from(read_i32(bytes, 32, CODEC)?);
    let frame_bottom = i64::from(read_i32(bytes, 36, CODEC)?);
    if frame_right <= frame_left || frame_bottom <= frame_top {
        return Err(decode_error(
            "header frame rectangle must have positive width and height",
        ));
    }

    let header_base = if record_size >= EMF_HEADER_EXTENSION2_BYTES {
        EMF_HEADER_EXTENSION2_BYTES
    } else if record_size >= EMF_HEADER_EXTENSION1_BYTES {
        EMF_HEADER_EXTENSION1_BYTES
    } else {
        EMF_MIN_HEADER_BYTES
    };

    let n_description = read_bytes_u32(bytes, 60)?;
    let off_description = read_bytes_u32(bytes, 64)?;
    let description_range = if n_description == 0 {
        if off_description != 0 {
            return Err(decode_error(
                "header description offset must be 0 when nDescription is 0",
            ));
        }
        None
    } else {
        if off_description == 0 {
            return Err(decode_error(
                "header description offset must be nonzero when nDescription is nonzero",
            ));
        }
        let offset = usize::try_from(off_description)
            .map_err(|_| decode_error("header description offset overflows"))?;
        let chars = usize::try_from(n_description)
            .map_err(|_| decode_error("header description length overflows"))?;
        let description_bytes = chars
            .checked_mul(2)
            .ok_or_else(|| decode_error("header description length overflows"))?;
        let end = offset
            .checked_add(description_bytes)
            .ok_or_else(|| decode_error("header description range overflows"))?;
        if offset < header_base || end > record_size {
            return Err(decode_error(
                "header description range lies outside the header record",
            ));
        }
        Some((offset, end))
    };

    let pixel_format_range = if record_size >= EMF_HEADER_EXTENSION1_BYTES {
        let cb_pixel_format = read_bytes_u32(bytes, 88)?;
        let off_pixel_format = read_bytes_u32(bytes, 92)?;
        let open_gl = read_bytes_u32(bytes, 96)?;
        if open_gl > 1 {
            return Err(decode_error(format!(
                "header bOpenGL must be 0 or 1, got {open_gl}"
            )));
        }
        if cb_pixel_format == 0 {
            if off_pixel_format != 0 {
                return Err(decode_error(
                    "header pixel format offset must be 0 when cbPixelFormat is 0",
                ));
            }
            None
        } else {
            if off_pixel_format == 0 {
                return Err(decode_error(
                    "header pixel format offset must be nonzero when cbPixelFormat is nonzero",
                ));
            }
            let offset = usize::try_from(off_pixel_format)
                .map_err(|_| decode_error("header pixel format offset overflows"))?;
            let length = usize::try_from(cb_pixel_format)
                .map_err(|_| decode_error("header pixel format size overflows"))?;
            let end = offset
                .checked_add(length)
                .ok_or_else(|| decode_error("header pixel format range overflows"))?;
            if offset < header_base || end > record_size {
                return Err(decode_error(
                    "header pixel format range lies outside the header record",
                ));
            }
            Some((offset, end))
        }
    } else {
        None
    };
    if let (Some((desc_start, desc_end)), Some((pf_start, pf_end))) =
        (description_range, pixel_format_range)
    {
        if desc_start < pf_end && pf_start < desc_end {
            return Err(decode_error(
                "header description and pixel format ranges overlap",
            ));
        }
    }

    Ok(EmfHeader {
        width,
        height,
        origin_x: left,
        origin_y: top,
        record_size,
        n_records,
    })
}

fn validate_eof_record(record: &[u8]) -> Result<(), CodecError> {
    if record.len() < EMF_EOF_BYTES {
        return Err(decode_error(format!(
            "EOF record is truncated (need at least {EMF_EOF_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let n_pal_entries = read_bytes_u32(record, 8)?;
    let off_pal_entries = read_bytes_u32(record, 12)?;
    let size_last_offset = record
        .len()
        .checked_sub(4)
        .ok_or_else(|| decode_error("EOF record size underflows"))?;
    let size_last = read_bytes_u32(record, size_last_offset)?;
    if usize::try_from(size_last).ok() != Some(record.len()) {
        return Err(decode_error(format!(
            "EOF SizeLast {size_last} does not match record size {}",
            record.len()
        )));
    }
    if n_pal_entries == 0 {
        if off_pal_entries != 16 {
            return Err(decode_error(format!(
                "EOF offPalEntries must be 16 when nPalEntries is 0, got {off_pal_entries}"
            )));
        }
    } else {
        let offset = usize::try_from(off_pal_entries)
            .map_err(|_| decode_error("EOF palette offset overflows"))?;
        let count = usize::try_from(n_pal_entries)
            .map_err(|_| decode_error("EOF palette count overflows"))?;
        let bytes = count
            .checked_mul(4)
            .ok_or_else(|| decode_error("EOF palette byte count overflows"))?;
        let end = offset
            .checked_add(bytes)
            .ok_or_else(|| decode_error("EOF palette range overflows"))?;
        if offset < 16 || end > size_last_offset {
            return Err(decode_error(
                "EOF palette entries exceed the record bounds",
            ));
        }
    }
    Ok(())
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

fn require_rgb_colors(record_name: &str, usage: u32) -> Result<(), CodecError> {
    if usage == DIB_RGB_COLORS {
        Ok(())
    } else {
        Err(unsupported(format!(
            "{record_name} source color usage {usage} is not supported (only DIB_RGB_COLORS 0)"
        )))
    }
}

fn require_identity_transform(record: &[u8], record_name: &str) -> Result<(), CodecError> {
    const EXPECTED: [u32; 6] = [
        0x3F80_0000, // eM11 = 1.0
        0x0000_0000, // eM12 = 0.0
        0x0000_0000, // eM21 = 0.0
        0x3F80_0000, // eM22 = 1.0
        0x0000_0000, // eDx = 0.0
        0x0000_0000, // eDy = 0.0
    ];
    for (index, expected) in EXPECTED.iter().enumerate() {
        let offset = 52usize
            .checked_add(
                index
                    .checked_mul(4)
                    .ok_or_else(|| decode_error("transform offset overflows"))?,
            )
            .ok_or_else(|| decode_error("transform offset overflows"))?;
        let actual = read_bytes_u32(record, offset)?;
        if actual != *expected {
            return Err(unsupported(format!(
                "{record_name} source transform is not the identity transform"
            )));
        }
    }
    Ok(())
}

fn parse_emf_dib_sections<'a>(
    record: &'a [u8],
    fixed_bytes: usize,
    off_bmi: u32,
    cb_bmi: u32,
    off_bits: u32,
    cb_bits: u32,
    record_name: &str,
) -> Result<(DibInfo, &'a [u8], usize), CodecError> {
    let bmi_offset = usize::try_from(off_bmi)
        .map_err(|_| decode_error("source DIB header offset overflows"))?;
    let bmi_size = usize::try_from(cb_bmi)
        .map_err(|_| decode_error("source DIB header size overflows"))?;
    let bits_offset = usize::try_from(off_bits)
        .map_err(|_| decode_error("source DIB bits offset overflows"))?;
    let bits_size = usize::try_from(cb_bits)
        .map_err(|_| decode_error("source DIB bits size overflows"))?;
    if bmi_size == 0 || bits_size == 0 {
        return Err(decode_error(format!(
            "{record_name} source DIB header and bits sizes must be nonzero"
        )));
    }
    if bmi_offset < fixed_bytes || bits_offset < fixed_bytes {
        return Err(decode_error(format!(
            "{record_name} source DIB range overlaps the fixed record header"
        )));
    }
    let bmi_end = bmi_offset
        .checked_add(bmi_size)
        .ok_or_else(|| decode_error("source DIB header range overflows"))?;
    let bits_end = bits_offset
        .checked_add(bits_size)
        .ok_or_else(|| decode_error("source DIB bits range overflows"))?;
    if bmi_end > record.len() || bits_end > record.len() {
        return Err(decode_error(format!(
            "{record_name} source DIB range exceeds the record bounds"
        )));
    }
    if bmi_offset < bits_end && bits_offset < bmi_end {
        return Err(decode_error(format!(
            "{record_name} source DIB header and bits ranges overlap"
        )));
    }
    let bmi = record
        .get(bmi_offset..bmi_end)
        .ok_or_else(|| decode_error("truncated source DIB header"))?;
    let info = parse_dib_header(bmi, CODEC)?;
    if info.header_bytes != bmi_size {
        return Err(decode_error(format!(
            "{record_name} source DIB header size {bmi_size} does not match the complete header and palette size {}",
            info.header_bytes
        )));
    }
    let bits = record
        .get(bits_offset..bits_end)
        .ok_or_else(|| decode_error("truncated source DIB bits"))?;
    Ok((info, bits, bits_size))
}

fn parse_emf_dib<'a>(
    record: &'a [u8],
    fixed_bytes: usize,
    off_bmi: u32,
    cb_bmi: u32,
    off_bits: u32,
    cb_bits: u32,
    record_name: &str,
) -> Result<(DibInfo, &'a [u8]), CodecError> {
    let (info, bits, bits_size) = parse_emf_dib_sections(
        record,
        fixed_bytes,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        record_name,
    )?;
    if info.bits_bytes != bits_size {
        return Err(decode_error(format!(
            "{record_name} source DIB bits size {bits_size} does not match the expected {} bytes",
            info.bits_bytes
        )));
    }
    Ok((info, bits))
}

fn plan_bitblt(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "EMR_BITBLT";
    if record.len() < EMF_BITBLT_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {EMF_BITBLT_FIXED_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let x_dest = read_i32(record, 24, CODEC)?;
    let y_dest = read_i32(record, 28, CODEC)?;
    let cx_dest = read_i32(record, 32, CODEC)?;
    let cy_dest = read_i32(record, 36, CODEC)?;
    if cx_dest <= 0 || cy_dest <= 0 {
        return Err(decode_error(format!(
            "{NAME} destination dimensions must be positive"
        )));
    }
    let rop = read_bytes_u32(record, 40)?;
    require_src_copy(NAME, rop)?;
    let x_src = i64::from(read_i32(record, 44, CODEC)?);
    let y_src = i64::from(read_i32(record, 48, CODEC)?);
    require_identity_transform(record, NAME)?;
    let usage = read_bytes_u32(record, 80)?;
    require_rgb_colors(NAME, usage)?;
    let off_bmi = read_bytes_u32(record, 84)?;
    let cb_bmi = read_bytes_u32(record, 88)?;
    let off_bits = read_bytes_u32(record, 92)?;
    let cb_bits = read_bytes_u32(record, 96)?;
    let (info, bits) = parse_emf_dib(
        record,
        EMF_BITBLT_FIXED_BYTES,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        NAME,
    )?;
    let dest_w = u32::try_from(cx_dest)
        .map_err(|_| decode_error("destination width overflows"))?;
    let dest_h = u32::try_from(cy_dest)
        .map_err(|_| decode_error("destination height overflows"))?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, dest_w, dest_h, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w: dest_w,
        src_h: dest_h,
        dest_x: i64::from(x_dest),
        dest_y: i64::from(y_dest),
        dest_w,
        dest_h,
        mirror_x: false,
        mirror_y: false,
        blend: None,
    })
}

fn plan_stretchblt(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "EMR_STRETCHBLT";
    if record.len() < EMF_STRETCHBLT_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {EMF_STRETCHBLT_FIXED_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let x_dest = read_i32(record, 24, CODEC)?;
    let y_dest = read_i32(record, 28, CODEC)?;
    let cx_dest = read_i32(record, 32, CODEC)?;
    let cy_dest = read_i32(record, 36, CODEC)?;
    if cx_dest <= 0 || cy_dest <= 0 {
        return Err(decode_error(format!(
            "{NAME} destination dimensions must be positive"
        )));
    }
    let rop = read_bytes_u32(record, 40)?;
    require_src_copy(NAME, rop)?;
    let x_src = i64::from(read_i32(record, 44, CODEC)?);
    let y_src = i64::from(read_i32(record, 48, CODEC)?);
    require_identity_transform(record, NAME)?;
    let usage = read_bytes_u32(record, 80)?;
    require_rgb_colors(NAME, usage)?;
    let off_bmi = read_bytes_u32(record, 84)?;
    let cb_bmi = read_bytes_u32(record, 88)?;
    let off_bits = read_bytes_u32(record, 92)?;
    let cb_bits = read_bytes_u32(record, 96)?;
    let cx_src = read_i32(record, 100, CODEC)?;
    let cy_src = read_i32(record, 104, CODEC)?;
    if cx_src <= 0 || cy_src <= 0 {
        return Err(decode_error(format!(
            "{NAME} source dimensions must be positive"
        )));
    }
    let (info, bits) = parse_emf_dib(
        record,
        EMF_STRETCHBLT_FIXED_BYTES,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        NAME,
    )?;
    let dest_w = u32::try_from(cx_dest)
        .map_err(|_| decode_error("destination width overflows"))?;
    let dest_h = u32::try_from(cy_dest)
        .map_err(|_| decode_error("destination height overflows"))?;
    let src_w = u32::try_from(cx_src)
        .map_err(|_| decode_error("source width overflows"))?;
    let src_h = u32::try_from(cy_src)
        .map_err(|_| decode_error("source height overflows"))?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, src_w, src_h, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w,
        src_h,
        dest_x: i64::from(x_dest),
        dest_y: i64::from(y_dest),
        dest_w,
        dest_h,
        mirror_x: false,
        mirror_y: false,
        blend: None,
    })
}

fn plan_setdibitstodevice(record: &[u8]) -> Result<Option<RasterOp<'_>>, CodecError> {
    const NAME: &str = "EMR_SETDIBITSTODEVICE";
    if record.len() < EMF_SETDIBITSTODEVICE_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {EMF_SETDIBITSTODEVICE_FIXED_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let x_dest = read_i32(record, 24, CODEC)?;
    let y_dest = read_i32(record, 28, CODEC)?;
    let x_src = read_i32(record, 32, CODEC)?;
    let y_src = read_i32(record, 36, CODEC)?;
    let cx_src = read_i32(record, 40, CODEC)?;
    let cy_src = read_i32(record, 44, CODEC)?;
    if cx_src <= 0 || cy_src <= 0 {
        return Err(decode_error(format!(
            "{NAME} source rectangle must have positive dimensions"
        )));
    }
    let usage = read_bytes_u32(record, 64)?;
    require_rgb_colors(NAME, usage)?;
    let start_scan = read_bytes_u32(record, 68)?;
    let c_scans = read_bytes_u32(record, 72)?;
    let off_bmi = read_bytes_u32(record, 48)?;
    let cb_bmi = read_bytes_u32(record, 52)?;
    let off_bits = read_bytes_u32(record, 56)?;
    let cb_bits = read_bytes_u32(record, 60)?;
    let (info, bits, bits_size) = parse_emf_dib_sections(
        record,
        EMF_SETDIBITSTODEVICE_FIXED_BYTES,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        NAME,
    )?;
    let width = u32::try_from(cx_src)
        .map_err(|_| decode_error("source width overflows"))?;
    let height = u32::try_from(cy_src)
        .map_err(|_| decode_error("source height overflows"))?;
    let plan = plan_setdibits(
        &info,
        i64::from(x_dest),
        i64::from(y_dest),
        i64::from(x_src),
        i64::from(y_src),
        width,
        height,
        start_scan,
        c_scans,
        CODEC,
        NAME,
    )?;
    let band_bytes = usize::try_from(plan.effective_height)
        .ok()
        .and_then(|rows| rows.checked_mul(info.row_stride))
        .ok_or_else(|| decode_error("source DIB band size overflows"))?;
    if bits_size != info.bits_bytes && bits_size != band_bytes {
        if plan.effective_height == info.height {
            return Err(decode_error(format!(
                "{NAME} source DIB bits size {bits_size} does not match the expected {} bytes",
                info.bits_bytes
            )));
        }
        return Err(decode_error(format!(
            "{NAME} source DIB bits size {bits_size} does not match the expected {band_bytes} band bytes ({} scanline(s)) or full bitmap {} bytes",
            plan.effective_height, info.bits_bytes
        )));
    }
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

fn plan_stretchdibits(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "EMR_STRETCHDIBITS";
    if record.len() < EMF_STRETCHDIBITS_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {EMF_STRETCHDIBITS_FIXED_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let x_dest = read_i32(record, 24, CODEC)?;
    let y_dest = read_i32(record, 28, CODEC)?;
    let x_src = i64::from(read_i32(record, 32, CODEC)?);
    let y_src = i64::from(read_i32(record, 36, CODEC)?);
    let cx_src_i = read_i32(record, 40, CODEC)?;
    let cy_src_i = read_i32(record, 44, CODEC)?;
    let off_bmi = read_bytes_u32(record, 48)?;
    let cb_bmi = read_bytes_u32(record, 52)?;
    let off_bits = read_bytes_u32(record, 56)?;
    let cb_bits = read_bytes_u32(record, 60)?;
    let usage = read_bytes_u32(record, 64)?;
    require_rgb_colors(NAME, usage)?;
    let rop = read_bytes_u32(record, 68)?;
    require_src_copy(NAME, rop)?;
    let cx_dest_i = read_i32(record, 72, CODEC)?;
    let cy_dest_i = read_i32(record, 76, CODEC)?;
    if cx_src_i == 0 || cy_src_i == 0 || cx_dest_i == 0 || cy_dest_i == 0 {
        return Err(decode_error(format!(
            "{NAME} source and destination dimensions must be nonzero"
        )));
    }
    let src_w = cx_src_i.unsigned_abs();
    let src_h = cy_src_i.unsigned_abs();
    let dest_w = cx_dest_i.unsigned_abs();
    let dest_h = cy_dest_i.unsigned_abs();
    let mirror_x = (cx_src_i < 0) != (cx_dest_i < 0);
    let mirror_y = (cy_src_i < 0) != (cy_dest_i < 0);
    let (info, bits) = parse_emf_dib(
        record,
        EMF_STRETCHDIBITS_FIXED_BYTES,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        NAME,
    )?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, src_w, src_h, CODEC)?;
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w,
        src_h,
        dest_x: i64::from(x_dest),
        dest_y: i64::from(y_dest),
        dest_w,
        dest_h,
        mirror_x,
        mirror_y,
        blend: None,
    })
}

fn plan_alphablend(record: &[u8]) -> Result<RasterOp<'_>, CodecError> {
    const NAME: &str = "EMR_ALPHABLEND";
    if record.len() < EMF_ALPHABLEND_FIXED_BYTES {
        return Err(decode_error(format!(
            "{NAME} record is truncated (need at least {EMF_ALPHABLEND_FIXED_BYTES} bytes, got {})",
            record.len()
        )));
    }
    let x_dest = read_i32(record, 24, CODEC)?;
    let y_dest = read_i32(record, 28, CODEC)?;
    let cx_dest = read_i32(record, 32, CODEC)?;
    let cy_dest = read_i32(record, 36, CODEC)?;
    if cx_dest <= 0 || cy_dest <= 0 {
        return Err(decode_error(format!(
            "{NAME} destination dimensions must be positive"
        )));
    }
    let blend_operation = record[40];
    let blend_flags = record[41];
    let constant_alpha = record[42];
    let alpha_format = record[43];
    if blend_operation != 0 {
        return Err(unsupported(format!(
            "{NAME} blend operation {blend_operation} is not supported (only AC_SRC_OVER 0)"
        )));
    }
    if blend_flags != 0 {
        return Err(decode_error(format!(
            "{NAME} blend flags must be 0, got {blend_flags}"
        )));
    }
    let use_source_alpha = match alpha_format {
        0 => false,
        1 => true,
        other => {
            return Err(unsupported(format!(
                "{NAME} alpha format {other} is not supported (only 0 and AC_SRC_ALPHA 1)"
            )));
        }
    };
    let x_src = i64::from(read_i32(record, 44, CODEC)?);
    let y_src = i64::from(read_i32(record, 48, CODEC)?);
    require_identity_transform(record, NAME)?;
    let usage = read_bytes_u32(record, 80)?;
    require_rgb_colors(NAME, usage)?;
    let off_bmi = read_bytes_u32(record, 84)?;
    let cb_bmi = read_bytes_u32(record, 88)?;
    let off_bits = read_bytes_u32(record, 92)?;
    let cb_bits = read_bytes_u32(record, 96)?;
    let cx_src = read_i32(record, 100, CODEC)?;
    let cy_src = read_i32(record, 104, CODEC)?;
    if cx_src <= 0 || cy_src <= 0 {
        return Err(decode_error(format!(
            "{NAME} source dimensions must be positive"
        )));
    }
    let (info, bits) = parse_emf_dib(
        record,
        EMF_ALPHABLEND_FIXED_BYTES,
        off_bmi,
        cb_bmi,
        off_bits,
        cb_bits,
        NAME,
    )?;
    if use_source_alpha && info.bit_count != 32 {
        return Err(decode_error(format!(
            "{NAME} AC_SRC_ALPHA requires a 32-bit source DIB, got {}-bit",
            info.bit_count
        )));
    }
    let dest_w = u32::try_from(cx_dest)
        .map_err(|_| decode_error("destination width overflows"))?;
    let dest_h = u32::try_from(cy_dest)
        .map_err(|_| decode_error("destination height overflows"))?;
    let src_w = u32::try_from(cx_src)
        .map_err(|_| decode_error("source width overflows"))?;
    let src_h = u32::try_from(cy_src)
        .map_err(|_| decode_error("source height overflows"))?;
    let (src_x, src_y) = validate_source_rect(&info, x_src, y_src, src_w, src_h, CODEC)?;
    let blend = BlendMode::Alpha {
        constant: constant_alpha,
        use_source_alpha,
    };
    Ok(RasterOp {
        info,
        bits,
        src_x,
        src_y,
        src_w,
        src_h,
        dest_x: i64::from(x_dest),
        dest_y: i64::from(y_dest),
        dest_w,
        dest_h,
        mirror_x: false,
        mirror_y: false,
        blend: Some(blend),
    })
}

fn is_emf_raster_record(record_type: u32) -> bool {
    matches!(
        record_type,
        EMR_BITBLT | EMR_STRETCHBLT | EMR_SETDIBITSTODEVICE | EMR_STRETCHDIBITS | EMR_ALPHABLEND
    )
}

fn is_emf_noop_record(record_type: u32) -> bool {
    matches!(
        record_type,
        16 // EMR_SETMAPPERFLAGS
            | 18 // EMR_SETBKMODE
            | 19 // EMR_SETPOLYFILLMODE
            | 20 // EMR_SETROP2
            | 21 // EMR_SETSTRETCHBLTMODE
            | 22 // EMR_SETTEXTALIGN
            | 23 // EMR_SETCOLORADJUSTMENT
            | 24 // EMR_SETTEXTCOLOR
            | 25 // EMR_SETBKCOLOR
            | 37 // EMR_SELECTOBJECT
            | 38 // EMR_CREATEPEN
            | 39 // EMR_CREATEBRUSHINDIRECT
            | 40 // EMR_DELETEOBJECT
            | 48 // EMR_SELECTPALETTE
            | 49 // EMR_CREATEPALETTE
            | 50 // EMR_SETPALETTEENTRIES
            | 51 // EMR_RESIZEPALETTE
            | 52 // EMR_REALIZEPALETTE
            | 57 // EMR_SETARCDIRECTION
            | 58 // EMR_SETMITERLIMIT
            | 70 // EMR_GDICOMMENT
            | 82 // EMR_EXTCREATEFONTINDIRECTW
            | 93 // EMR_CREATEMONOBRUSH
            | 94 // EMR_CREATEDIBPATTERNBRUSHPT
            | 95 // EMR_EXTCREATEPEN
            | 98 // EMR_SETICMMODE
            | 99 // EMR_CREATECOLORSPACE
            | 100 // EMR_SETCOLORSPACE
            | 101 // EMR_DELETECOLORSPACE
            | 115 // EMR_SETLAYOUT
            | 120 // EMR_SETTEXTJUSTIFICATION
            | 122 // EMR_CREATECOLORSPACEW
    )
}

fn emf_record_name(record_type: u32) -> &'static str {
    match record_type {
        2 => "EMR_POLYBEZIER",
        3 => "EMR_POLYGON",
        4 => "EMR_POLYLINE",
        5 => "EMR_POLYBEZIERTO",
        6 => "EMR_POLYLINETO",
        7 => "EMR_POLYPOLYLINE",
        8 => "EMR_POLYPOLYGON",
        9 => "EMR_SETWINDOWEXTEX",
        10 => "EMR_SETWINDOWORGEX",
        11 => "EMR_SETVIEWPORTEXTEX",
        12 => "EMR_SETVIEWPORTORGEX",
        13 => "EMR_SETBRUSHORGEX",
        15 => "EMR_SETPIXELV",
        17 => "EMR_SETMAPMODE",
        26 => "EMR_OFFSETCLIPRGN",
        27 => "EMR_MOVETOEX",
        28 => "EMR_SETMETARGN",
        29 => "EMR_EXCLUDECLIPRECT",
        30 => "EMR_INTERSECTCLIPRECT",
        31 => "EMR_SCALEVIEWPORTEXTEX",
        32 => "EMR_SCALEWINDOWEXTEX",
        33 => "EMR_SAVEDC",
        34 => "EMR_RESTOREDC",
        35 => "EMR_SETWORLDTRANSFORM",
        36 => "EMR_MODIFYWORLDTRANSFORM",
        41 => "EMR_ANGLEARC",
        42 => "EMR_ELLIPSE",
        43 => "EMR_RECTANGLE",
        44 => "EMR_ROUNDRECT",
        45 => "EMR_ARC",
        46 => "EMR_CHORD",
        47 => "EMR_PIE",
        53 => "EMR_EXTFLOODFILL",
        54 => "EMR_LINETO",
        55 => "EMR_ARCTO",
        56 => "EMR_POLYDRAW",
        59 => "EMR_BEGINPATH",
        60 => "EMR_ENDPATH",
        61 => "EMR_CLOSEFIGURE",
        62 => "EMR_FILLPATH",
        63 => "EMR_STROKEANDFILLPATH",
        64 => "EMR_STROKEPATH",
        65 => "EMR_FLATTENPATH",
        66 => "EMR_WIDENPATH",
        67 => "EMR_SELECTCLIPPATH",
        68 => "EMR_ABORTPATH",
        71 => "EMR_FILLRGN",
        72 => "EMR_FRAMERGN",
        73 => "EMR_INVERTRGN",
        74 => "EMR_PAINTRGN",
        75 => "EMR_EXTSELECTCLIPRGN",
        78 => "EMR_MASKBLT",
        79 => "EMR_PLGBLT",
        83 => "EMR_EXTTEXTOUTA",
        84 => "EMR_EXTTEXTOUTW",
        85 => "EMR_POLYBEZIER16",
        86 => "EMR_POLYGON16",
        87 => "EMR_POLYLINE16",
        88 => "EMR_POLYBEZIERTO16",
        89 => "EMR_POLYLINETO16",
        90 => "EMR_POLYPOLYLINE16",
        91 => "EMR_POLYPOLYGON16",
        92 => "EMR_POLYDRAW16",
        96 => "EMR_POLYTEXTOUTA",
        97 => "EMR_POLYTEXTOUTW",
        102 => "EMR_GLSRECORD",
        103 => "EMR_GLSBOUNDEDRECORD",
        104 => "EMR_PIXELFORMAT",
        105 => "EMR_DRAWESCAPE",
        106 => "EMR_EXTESCAPE",
        108 => "EMR_SMALLTEXTOUT",
        109 => "EMR_FORCEUFIMAPPING",
        110 => "EMR_NAMEDESCAPE",
        111 => "EMR_COLORCORRECTPALETTE",
        112 => "EMR_SETICMPROFILEA",
        113 => "EMR_SETICMPROFILEW",
        116 => "EMR_TRANSPARENTBLT",
        118 => "EMR_GRADIENTFILL",
        119 => "EMR_SETLINKEDUFIS",
        121 => "EMR_COLORMATCHTOTARGETW",
        _ => "unrecognized record type",
    }
}

fn process_emf_records(
    bytes: &[u8],
    header: &EmfHeader,
    width: u32,
    height: u32,
    mut canvas: Option<&mut [u8]>,
    budget: &mut RasterWorkBudget,
) -> Result<(), CodecError> {
    let mut offset = header.record_size;
    let mut record_count: u32 = 1;
    let mut raster_records: usize = 0;
    let mut saw_eof = false;
    while offset < bytes.len() {
        if bytes.len() - offset < EMF_RECORD_HEADER_BYTES {
            return Err(decode_error("truncated EMF record header"));
        }
        let record_type = read_bytes_u32(bytes, offset)?;
        let record_size_u32 = read_bytes_u32(bytes, offset + 4)?;
        let record_size = usize::try_from(record_size_u32)
            .map_err(|_| decode_error("EMF record size overflows"))?;
        if record_size < EMF_RECORD_HEADER_BYTES || record_size % 4 != 0 {
            return Err(decode_error(format!(
                "EMF record type {record_type} has invalid size {record_size}"
            )));
        }
        let end = offset
            .checked_add(record_size)
            .ok_or_else(|| decode_error("EMF record range overflows"))?;
        if end > bytes.len() {
            return Err(decode_error(format!(
                "truncated EMF record type {record_type} (declared {record_size} bytes)"
            )));
        }
        let record = &bytes[offset..end];
        if record_type == EMR_HEADER {
            return Err(decode_error("EMF contains more than one header record"));
        }
        if record_type == EMR_EOF {
            validate_eof_record(record)?;
            record_count = record_count
                .checked_add(1)
                .ok_or_else(|| decode_error("EMF record count overflows"))?;
            saw_eof = true;
            if end != bytes.len() {
                return Err(decode_error("EMF contains data after the EOF record"));
            }
            break;
        }
        if is_emf_raster_record(record_type) {
            let op = match record_type {
                EMR_BITBLT => Some(plan_bitblt(record)?),
                EMR_STRETCHBLT => Some(plan_stretchblt(record)?),
                EMR_SETDIBITSTODEVICE => plan_setdibitstodevice(record)?,
                EMR_STRETCHDIBITS => Some(plan_stretchdibits(record)?),
                EMR_ALPHABLEND => Some(plan_alphablend(record)?),
                _ => {
                    return Err(decode_error("unreachable EMF raster record type"));
                }
            };
            if let Some(op) = op {
                if let Some(canvas) = canvas.as_deref_mut() {
                    compose_raster(
                        canvas,
                        width,
                        height,
                        &op,
                        header.origin_x,
                        header.origin_y,
                        budget,
                        CODEC,
                    )?;
                } else {
                    let pixels = clipped_destination_pixels(
                        op.dest_x,
                        op.dest_y,
                        op.dest_w,
                        op.dest_h,
                        header.origin_x,
                        header.origin_y,
                        width,
                        height,
                        CODEC,
                    )?;
                    budget.charge(pixels, CODEC)?;
                }
            }
            raster_records = raster_records
                .checked_add(1)
                .ok_or_else(|| decode_error("EMF raster record count overflows"))?;
        } else if !is_emf_noop_record(record_type) {
            return Err(unsupported(format!(
                "EMF record type {record_type} ({}) is not supported",
                emf_record_name(record_type)
            )));
        }
        record_count = record_count
            .checked_add(1)
            .ok_or_else(|| decode_error("EMF record count overflows"))?;
        offset = end;
    }
    if !saw_eof {
        return Err(decode_error("EMF is missing its EOF record"));
    }
    if record_count != header.n_records {
        return Err(decode_error(format!(
            "header declares {} records but found {record_count}",
            header.n_records
        )));
    }
    if raster_records == 0 {
        return Err(unsupported("EMF contains no raster records"));
    }
    Ok(())
}

/// Decode an EMF stream to an opaque RGBA8 frame.
///
/// The supported header and raster-record subset, compositing rules, typed
/// unsupported errors, strict bounds checks, and deterministic alpha-blend
/// formula are documented in the module documentation. Valid EMF streams with
/// no supported raster records, unsupported records, non-identity transforms,
/// non-`SRCCOPY` raster operations, non-DIB color usage, other blend modes,
/// and compressed or unsupported DIB layouts return `CodecError::Unsupported`.
/// Exceeding the cumulative `MAX_EMF_COMPOSITE_PIXELS` work budget returns
/// `CodecError::Unsupported`. Malformed, truncated, mismatched, or overflowing
/// structures return `CodecError::Decode`.
pub fn decode_emf(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_emf_header(bytes)?;
    let (width, height, output_bytes_u64) =
        validate_canvas_dimensions(header.width, header.height)?;
    let output_bytes = usize::try_from(output_bytes_u64)
        .map_err(|_| unsupported("canvas RGBA size overflows usize"))?;
    if output_bytes > MAX_EMF_OUTPUT_BYTES {
        return Err(unsupported(format!(
            "canvas RGBA output exceeds the {MAX_EMF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut preflight_budget = RasterWorkBudget::new(MAX_EMF_COMPOSITE_PIXELS);
    process_emf_records(bytes, &header, width, height, None, &mut preflight_budget)?;
    let mut canvas = Vec::new();
    canvas.try_reserve_exact(output_bytes).map_err(|_| {
        unsupported(format!(
            "unable to allocate {output_bytes} byte(s) for EMF RGBA output"
        ))
    })?;
    canvas.resize(output_bytes, 255);
    let mut decode_budget = RasterWorkBudget::new(MAX_EMF_COMPOSITE_PIXELS);
    process_emf_records(
        bytes,
        &header,
        width,
        height,
        Some(&mut canvas),
        &mut decode_budget,
    )?;
    Frame::new(width, height, canvas).map_err(|error| decode_error(error.to_string()))
}

fn write_i32(bytes: &mut [u8], offset: usize, value: i32) {
    put_i32(bytes, offset, value);
}

fn millimeters_from_pixels(width: u32) -> i32 {
    let numerator = u64::from(width) * 127 + 240;
    (numerator / 480) as i32
}

fn micrometers_from_pixels(width: u32) -> i32 {
    let numerator = u64::from(width) * 3175 + 6;
    (numerator / 12) as i32
}

/// Encode an RGBA8 frame as a deterministic EMF metafile.
///
/// Output consists of a 108-byte header record, one `EMR_STRETCHDIBITS`
/// record containing a bottom-up 32-bit `BI_RGB` `BITMAPINFOHEADER` DIB with
/// opaque alpha, and a 20-byte `EMR_EOF` record. Bounds and frame are
/// `(0, 0, width, height)`, the signature/version are `0x464D4520`/`0x10000`,
/// device extents are `(width, height)`, and millimeter/micrometer extents are
/// rounded from 96 DPI. Alpha is discarded to opaque 255; RGB values roundtrip
/// exactly. Oversized frames return `CodecError::Unsupported` and invalid
/// frames return `CodecError::InvalidFrame`.
pub fn encode_emf(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "EMF dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_EMF_DIMENSION || height > MAX_EMF_DIMENSION {
        return Err(unsupported(format!(
            "dimensions exceed the {MAX_EMF_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| unsupported("pixel count overflows"))?;
    if pixels > MAX_EMF_PIXELS {
        return Err(unsupported(format!(
            "dimensions exceed the {MAX_EMF_PIXELS}-pixel limit"
        )));
    }
    let rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| unsupported("RGBA size overflows"))?;
    if rgba_bytes as u64 > MAX_EMF_WORKING_BYTES {
        return Err(unsupported(format!(
            "image data exceeds the {MAX_EMF_WORKING_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "EMF frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let bits_u32 = u32::try_from(rgba_bytes)
        .map_err(|_| unsupported("DIB bits size exceeds u32"))?;
    let stretch_size = EMF_ENCODE_STRETCHDIBITS_HEADER_BYTES
        .checked_add(rgba_bytes)
        .ok_or_else(|| unsupported("stretch record size overflows"))?;
    let stretch_size_u32 = u32::try_from(stretch_size)
        .map_err(|_| unsupported("stretch record size exceeds u32"))?;
    let total_bytes = EMF_ENCODE_OUTPUT_HEADER_BYTES
        .checked_add(stretch_size)
        .and_then(|value| value.checked_add(EMF_EOF_BYTES))
        .ok_or_else(|| unsupported("output size overflows"))?;
    if total_bytes > MAX_EMF_OUTPUT_BYTES {
        return Err(unsupported(format!(
            "output exceeds the {MAX_EMF_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_u32 = u32::try_from(total_bytes)
        .map_err(|_| unsupported("output size exceeds u32"))?;
    let width_i32 = i32::try_from(width).map_err(|_| unsupported("width exceeds i32"))?;
    let height_i32 = i32::try_from(height).map_err(|_| unsupported("height exceeds i32"))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(total_bytes).map_err(|_| {
        unsupported(format!(
            "unable to allocate {total_bytes} byte(s) for EMF output"
        ))
    })?;
    bytes.resize(total_bytes, 0);

    // EMR_HEADER (108-byte EmfMetafileHeaderExtension2 layout).
    put_u32(&mut bytes, 0, EMR_HEADER);
    put_u32(&mut bytes, 4, EMF_HEADER_EXTENSION2_BYTES as u32);
    write_i32(&mut bytes, 8, 0);
    write_i32(&mut bytes, 12, 0);
    write_i32(&mut bytes, 16, width_i32);
    write_i32(&mut bytes, 20, height_i32);
    write_i32(&mut bytes, 24, 0);
    write_i32(&mut bytes, 28, 0);
    write_i32(&mut bytes, 32, width_i32);
    write_i32(&mut bytes, 36, height_i32);
    put_u32(&mut bytes, 40, EMF_SIGNATURE);
    put_u32(&mut bytes, 44, EMF_VERSION);
    put_u32(&mut bytes, 48, total_u32);
    put_u32(&mut bytes, 52, 3);
    put_u16(&mut bytes, 56, 0);
    put_u16(&mut bytes, 58, 0);
    put_u32(&mut bytes, 60, 0);
    put_u32(&mut bytes, 64, 0);
    put_u32(&mut bytes, 68, 0);
    write_i32(&mut bytes, 72, width_i32);
    write_i32(&mut bytes, 76, height_i32);
    write_i32(&mut bytes, 80, millimeters_from_pixels(width));
    write_i32(&mut bytes, 84, millimeters_from_pixels(height));
    put_u32(&mut bytes, 88, 0);
    put_u32(&mut bytes, 92, 0);
    put_u32(&mut bytes, 96, 0);
    write_i32(&mut bytes, 100, micrometers_from_pixels(width));
    write_i32(&mut bytes, 104, micrometers_from_pixels(height));

    // EMR_STRETCHDIBITS record.
    let record_start = EMF_ENCODE_OUTPUT_HEADER_BYTES;
    put_u32(&mut bytes, record_start, EMR_STRETCHDIBITS);
    put_u32(&mut bytes, record_start + 4, stretch_size_u32);
    write_i32(&mut bytes, record_start + 8, 0);
    write_i32(&mut bytes, record_start + 12, 0);
    write_i32(&mut bytes, record_start + 16, width_i32);
    write_i32(&mut bytes, record_start + 20, height_i32);
    write_i32(&mut bytes, record_start + 24, 0);
    write_i32(&mut bytes, record_start + 28, 0);
    write_i32(&mut bytes, record_start + 32, 0);
    write_i32(&mut bytes, record_start + 36, 0);
    write_i32(&mut bytes, record_start + 40, width_i32);
    write_i32(&mut bytes, record_start + 44, height_i32);
    put_u32(
        &mut bytes,
        record_start + 48,
        EMF_STRETCHDIBITS_FIXED_BYTES as u32,
    );
    put_u32(
        &mut bytes,
        record_start + 52,
        EMF_DIB_HEADER_BYTES as u32,
    );
    put_u32(
        &mut bytes,
        record_start + 56,
        EMF_ENCODE_STRETCHDIBITS_BITS_OFFSET,
    );
    put_u32(&mut bytes, record_start + 60, bits_u32);
    put_u32(&mut bytes, record_start + 64, DIB_RGB_COLORS);
    put_u32(&mut bytes, record_start + 68, SRCCOPY);
    write_i32(&mut bytes, record_start + 72, width_i32);
    write_i32(&mut bytes, record_start + 76, height_i32);
    write_bitmap_info_header_40(
        &mut bytes[record_start + EMF_STRETCHDIBITS_FIXED_BYTES
            ..record_start + EMF_ENCODE_STRETCHDIBITS_HEADER_BYTES],
        width,
        height,
    )?;
    let bits_start = record_start + EMF_ENCODE_STRETCHDIBITS_HEADER_BYTES;
    write_bgra_bottom_up(
        &mut bytes[bits_start..bits_start + rgba_bytes],
        rgba,
        width,
        height,
    )?;

    // EMR_EOF record.
    let eof_start = record_start + stretch_size;
    put_u32(&mut bytes, eof_start, EMR_EOF);
    put_u32(&mut bytes, eof_start + 4, EMF_EOF_BYTES as u32);
    put_u32(&mut bytes, eof_start + 8, 0);
    put_u32(&mut bytes, eof_start + 12, 16);
    put_u32(&mut bytes, eof_start + 16, EMF_EOF_BYTES as u32);
    Ok(bytes)
}

pub(crate) fn looks_like_emf(prefix: &[u8]) -> bool {
    if prefix.len() < 48 {
        return false;
    }
    let record_type = u32::from_le_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
    let record_size = u32::from_le_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
    let signature = u32::from_le_bytes([prefix[40], prefix[41], prefix[42], prefix[43]]);
    let version = u32::from_le_bytes([prefix[44], prefix[45], prefix[46], prefix[47]]);
    record_type == EMR_HEADER
        && record_size >= EMF_MIN_HEADER_BYTES as u32
        && record_size % 4 == 0
        && signature == EMF_SIGNATURE
        && version == EMF_VERSION
}

/// Probe an EMF stream without allocating its pixels.
pub(crate) fn probe_emf(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_emf_header(bytes)?;
    let (width, height, _) = validate_canvas_dimensions(header.width, header.height)?;
    let mut info = MediaInfo::empty(ContainerFormat::Emf);
    info.width = Some(width);
    info.height = Some(height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("emf".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_channels = Some(4);
    info.image_color_type = Some("rgba".to_string());
    info.image_compression = Some("metafile".to_string());
    info.video_bits_per_pixel = Some(32);
    Ok(info)
}