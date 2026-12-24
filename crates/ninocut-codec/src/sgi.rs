//! Native SGI RGB (.sgi/.rgb/.bw/.rgba) still-image decoder and encoder.
//!
//! Decoding accepts the 512-byte big-endian SGI header: magic 474
//! (`0x01DA`), storage 0 (verbatim) or 1 (RLE), bpc 1 (8-bit channels),
//! dimension 1, 2, or 3, positive xsize/ysize, and zsize 1..=4. The header
//! fields pixmin, pixmax, the two dummy areas, and the image name are ignored
//! safely. The colormap field must be 0 (normal); dithered (1), screen (2),
//! and colormap (3) IDs are typed unsupported, and other IDs are malformed.
//! Dimensions are bounded to 16,384 pixels per side, 64 Mi pixels, 256 Mi
//! input/output bytes, and 256 MiB decoded planar working data.
//!
//! Dimension/zsize combinations follow the SGI specification: dimension 1
//! requires ysize == 1 and zsize == 1 (single grayscale scanline), dimension
//! 2 requires zsize == 1 (grayscale), and dimension 3 carries zsize channels.
//! Channel counts map to straight-alpha RGBA8 output as follows:
//! - 1 channel: grayscale, opaque alpha 255;
//! - 2 channels: grayscale plus straight alpha (C0 gray, C1 alpha);
//! - 3 channels: R, G, B with opaque alpha 255;
//! - 4 channels: R, G, B, A with straight alpha preserved unchanged.
//! More than 4 channels are typed unsupported.
//!
//! Image data is planar in channel order (all scanlines of channel 0, then
//! channel 1, etc.). The SGI origin is the lower-left corner: stored scanline
//! row 0 is the bottom image row and row ysize-1 is the top row, so decoding
//! flips rows into top-down Frame order and encoding writes bottom-to-top.
//! Each bpc=1 scanline is exactly xsize bytes; the format defines no row
//! alignment or padding (unlike Sun Raster), and verbatim data must contain
//! exactly xsize * ysize * zsize bytes with no truncation or trailing bytes.
//!
//! RLE storage uses ysize * zsize 4-byte big-endian STARTTAB entries
//! (absolute file offsets including the 512-byte header) followed by the same
//! number of LENGTHTAB entries (compressed byte lengths). Each row range must
//! start after both tables, have a nonzero length, lie wholly inside the
//! input, and no bytes may follow the furthest row end (trailing bytes are
//! rejected). Per the specification, rows may be stored in arbitrary order
//! and equal rows may share the same offset/length range; shared and
//! non-monotonic entries are accepted. Each row independently decodes packets
//! until control byte `0x00`: high-bit-set packets (`0x80 | count`, count
//! 1..=127) copy the next count literal bytes; low-bit-set packets
//! (`0x01..=0x7F`) repeat the following value byte count times. `0x80`
//! (zero-count literal) is rejected, a row must expand to exactly xsize bytes,
//! its terminator must be the final byte of the declared row range, and
//! truncated packets, zero-length rows, early terminators, overruns, and
//! trailing bytes inside a row return `CodecError::Decode`. bpc=2 (16-bit)
//! and zsize > 4 return `CodecError::Unsupported`.
//!
//! Encoding writes a deterministic 512-byte SGI header with magic 474,
//! storage 0 (verbatim), bpc 1, dimension 3, zsize 3, pixmin 0, pixmax 255,
//! zeroed dummy/image-name/colormap fields, followed by 8-bit R/G/B planar
//! data in bottom-to-top row order with no row padding. Alpha is dropped to
//! opaque 255. Output is checked against the 256 MiB and dimension/pixel
//! bounds; empty/mismatched frames return `CodecError::InvalidFrame` and
//! oversized frames return `CodecError::Unsupported`. No alpha, grayscale,
//! RLE, or 16-bit encoding is provided, and SGI files hold one still image
//! only (no animation or multi-image support).

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported SGI RGB side length in pixels.
pub const MAX_SGI_DIMENSION: u32 = 16_384;
/// Maximum supported SGI RGB pixel count.
pub const MAX_SGI_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted SGI RGB input size in bytes.
pub const MAX_SGI_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced SGI RGB output size in bytes.
pub const MAX_SGI_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded planar scanline working data in bytes.
pub const MAX_SGI_WORKING_BYTES: u64 = 256 * 1024 * 1024;

const SGI_HEADER_BYTES: usize = 512;
const SGI_MAGIC: u16 = 474;
const SGI_MAGIC_BYTES: [u8; 2] = [0x01, 0xDA];
const SGI_STORAGE_VERBATIM: u8 = 0;
const SGI_STORAGE_RLE: u8 = 1;
const SGI_COLORMAP_NORMAL: u32 = 0;
const SGI_HEADER_COLORMAP_OFFSET: usize = 104;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SgiRleRow {
    start: usize,
    length: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SgiHeader {
    width: u32,
    height: u32,
    channels: u8,
    storage: u8,
    color_type: &'static str,
    data_bytes: usize,
    rle_rows: Option<Vec<SgiRleRow>>,
}

/// True when the prefix starts with the big-endian SGI RGB magic.
pub(crate) fn looks_like_sgi(prefix: &[u8]) -> bool {
    prefix.starts_with(&SGI_MAGIC_BYTES)
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn be_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn be_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn parse_sgi_header(bytes: &[u8]) -> Result<SgiHeader, CodecError> {
    if bytes.len() > MAX_SGI_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB input exceeds the {MAX_SGI_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < SGI_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated SGI RGB header (need {SGI_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    let magic = be_u16(bytes, 0);
    if magic != SGI_MAGIC {
        return Err(decode_error(format!(
            "not an SGI RGB stream (magic {magic}, expected {SGI_MAGIC})"
        )));
    }
    let storage = bytes[2];
    if storage != SGI_STORAGE_VERBATIM && storage != SGI_STORAGE_RLE {
        return Err(decode_error(format!(
            "invalid SGI RGB storage {storage}; expected 0 (verbatim) or 1 (RLE)"
        )));
    }
    let bpc = bytes[3];
    if bpc == 2 {
        return Err(CodecError::Unsupported(
            "SGI RGB 16-bit channels (bpc=2) are not supported (8-bit bpc=1 only)".to_string(),
        ));
    }
    if bpc != 1 {
        return Err(decode_error(format!(
            "invalid SGI RGB bpc {bpc}; expected 1 (8-bit) or 2 (16-bit)"
        )));
    }
    let dimension = be_u16(bytes, 4);
    let xsize = u32::from(be_u16(bytes, 6));
    let ysize = u32::from(be_u16(bytes, 8));
    let zsize = u32::from(be_u16(bytes, 10));
    if xsize == 0 || ysize == 0 {
        return Err(decode_error(format!(
            "SGI RGB dimensions must be positive, got {xsize}x{ysize}"
        )));
    }
    if zsize == 0 {
        return Err(decode_error("SGI RGB zsize must be positive"));
    }
    if !matches!(dimension, 1 | 2 | 3) {
        return Err(decode_error(format!(
            "invalid SGI RGB dimension {dimension}; expected 1, 2, or 3"
        )));
    }
    if zsize > 4 {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB zsize {zsize} exceeds the supported 1..=4 channel range"
        )));
    }
    match dimension {
        1 if zsize != 1 || ysize != 1 => {
            return Err(decode_error(format!(
                "SGI RGB dimension 1 requires zsize 1 and ysize 1, got zsize {zsize} and ysize {ysize}"
            )));
        }
        2 if zsize != 1 => {
            return Err(decode_error(format!(
                "SGI RGB dimension 2 requires zsize 1, got zsize {zsize}"
            )));
        }
        _ => {}
    }
    let colormap = be_u32(bytes, SGI_HEADER_COLORMAP_OFFSET);
    if colormap != SGI_COLORMAP_NORMAL {
        return if colormap <= 3 {
            Err(CodecError::Unsupported(format!(
                "SGI RGB colormap ID {colormap} (dithered/screen/colormap) is not supported (normal colormap 0 only)"
            )))
        } else {
            Err(decode_error(format!(
                "invalid SGI RGB colormap ID {colormap}; expected 0 (normal), 1 (dithered), 2 (screen), or 3 (colormap)"
            )))
        };
    }
    let width = xsize;
    let height = ysize;
    if width > MAX_SGI_DIMENSION || height > MAX_SGI_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB dimensions {width}x{height} exceed the {MAX_SGI_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("SGI RGB pixel count overflows".to_string()))?;
    if pixels > MAX_SGI_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB dimensions {width}x{height} exceed the {MAX_SGI_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("SGI RGB RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_SGI_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB RGBA output exceeds the {MAX_SGI_OUTPUT_BYTES}-byte limit"
        )));
    }
    let channels = zsize as u8;
    let data_bytes_u64 = pixels
        .checked_mul(u64::from(channels))
        .ok_or_else(|| CodecError::Unsupported("SGI RGB image data size overflows".to_string()))?;
    if data_bytes_u64 > MAX_SGI_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB decoded planar data exceeds the {MAX_SGI_WORKING_BYTES}-byte working limit"
        )));
    }
    let data_bytes = usize::try_from(data_bytes_u64)
        .map_err(|_| CodecError::Unsupported("SGI RGB image data size overflows usize".to_string()))?;
    let rle_rows = if storage == SGI_STORAGE_VERBATIM {
        let expected_len = SGI_HEADER_BYTES
            .checked_add(data_bytes)
            .ok_or_else(|| CodecError::Unsupported("SGI RGB output size overflows".to_string()))?;
        if bytes.len() < expected_len {
            return Err(decode_error(format!(
                "truncated SGI RGB verbatim image data: expected {data_bytes} byte(s) after the header, got {}",
                bytes.len() - SGI_HEADER_BYTES
            )));
        }
        if bytes.len() > expected_len {
            return Err(decode_error(format!(
                "SGI RGB verbatim image has {} trailing byte(s)",
                bytes.len() - expected_len
            )));
        }
        None
    } else {
        let height_usize = usize::try_from(height)
            .map_err(|_| CodecError::Unsupported("SGI RGB height overflows usize".to_string()))?;
        let row_count = height_usize
            .checked_mul(usize::from(channels))
            .ok_or_else(|| CodecError::Unsupported("SGI RGB RLE row count overflows".to_string()))?;
        let table_bytes = row_count
            .checked_mul(4)
            .and_then(|value| value.checked_mul(2))
            .ok_or_else(|| CodecError::Unsupported("SGI RGB RLE tables overflow".to_string()))?;
        let data_start = SGI_HEADER_BYTES
            .checked_add(table_bytes)
            .ok_or_else(|| CodecError::Unsupported("SGI RGB RLE table size overflows".to_string()))?;
        if bytes.len() < data_start {
            return Err(decode_error(format!(
                "truncated SGI RGB RLE offset tables: need {table_bytes} byte(s) after the header, got {}",
                bytes.len() - SGI_HEADER_BYTES
            )));
        }
        let starts_offset = SGI_HEADER_BYTES;
        let lengths_offset = starts_offset
            .checked_add(row_count * 4)
            .ok_or_else(|| CodecError::Unsupported("SGI RGB RLE table offset overflows".to_string()))?;
        let mut rows = Vec::with_capacity(row_count);
        let mut max_end = data_start;
        for index in 0..row_count {
            let start = be_u32(bytes, starts_offset + index * 4);
            let length = be_u32(bytes, lengths_offset + index * 4);
            if length == 0 {
                return Err(decode_error(format!(
                    "SGI RGB RLE scanline {index} has zero compressed length"
                )));
            }
            let start = usize::try_from(start).map_err(|_| {
                decode_error(format!("SGI RGB RLE scanline {index} offset overflows usize"))
            })?;
            let length = usize::try_from(length).map_err(|_| {
                decode_error(format!("SGI RGB RLE scanline {index} length overflows usize"))
            })?;
            if start < data_start {
                return Err(decode_error(format!(
                    "SGI RGB RLE scanline {index} offset {start} overlaps the header/offset tables (data starts at {data_start})"
                )));
            }
            let end = start.checked_add(length).ok_or_else(|| {
                decode_error(format!("SGI RGB RLE scanline {index} range overflows"))
            })?;
            if end > bytes.len() {
                return Err(decode_error(format!(
                    "SGI RGB RLE scanline {index} range {start}..{end} exceeds the {}-byte file",
                    bytes.len()
                )));
            }
            if end > max_end {
                max_end = end;
            }
            rows.push(SgiRleRow { start, length });
        }
        if max_end < bytes.len() {
            return Err(decode_error(format!(
                "SGI RGB RLE data has {} trailing byte(s) after the final scanline range",
                bytes.len() - max_end
            )));
        }
        Some(rows)
    };
    let color_type = match channels {
        1 => "grayscale",
        2 => "grayscale_alpha",
        3 => "rgb",
        _ => "rgba",
    };
    Ok(SgiHeader {
        width,
        height,
        channels,
        storage,
        color_type,
        data_bytes,
        rle_rows,
    })
}

fn decode_sgi_rle_row(
    compressed: &[u8],
    width: usize,
    output: &mut [u8],
) -> Result<(), CodecError> {
    let mut position = 0usize;
    let mut filled = 0usize;
    loop {
        let control = *compressed.get(position).ok_or_else(|| {
            decode_error(format!(
                "truncated SGI RGB RLE row: decoded {filled} of {width} byte(s) and reached the end before the 0x00 terminator"
            ))
        })?;
        position += 1;
        if control == 0 {
            if filled != width {
                return Err(decode_error(format!(
                    "SGI RGB RLE row terminated after {filled} byte(s), expected {width}"
                )));
            }
            if position != compressed.len() {
                return Err(decode_error(format!(
                    "SGI RGB RLE row has {} trailing byte(s) after its 0x00 terminator",
                    compressed.len() - position
                )));
            }
            return Ok(());
        }
        let count = usize::from(control & 0x7F);
        if count == 0 {
            return Err(decode_error(
                "invalid SGI RGB RLE literal packet 0x80 with zero count",
            ));
        }
        if control & 0x80 != 0 {
            let end = position.checked_add(count).ok_or_else(|| {
                decode_error("SGI RGB RLE literal packet offset overflows")
            })?;
            let literal = compressed.get(position..end).ok_or_else(|| {
                decode_error(format!(
                    "truncated SGI RGB RLE literal packet: need {count} byte(s), got {}",
                    compressed.len() - position
                ))
            })?;
            let remaining = width - filled;
            if count > remaining {
                return Err(decode_error(format!(
                    "SGI RGB RLE literal packet of {count} byte(s) overruns the {width}-byte row ({remaining} byte(s) remaining)"
                )));
            }
            output[filled..filled + count].copy_from_slice(literal);
            filled += count;
            position = end;
        } else {
            let value = *compressed.get(position).ok_or_else(|| {
                decode_error(format!(
                    "truncated SGI RGB RLE run packet of {count} byte(s): missing value byte"
                ))
            })?;
            position += 1;
            let remaining = width - filled;
            if count > remaining {
                return Err(decode_error(format!(
                    "SGI RGB RLE run packet of {count} byte(s) overruns the {width}-byte row ({remaining} byte(s) remaining)"
                )));
            }
            output[filled..filled + count].fill(value);
            filled += count;
        }
    }
}

fn validate_sgi_rle_rows(bytes: &[u8], header: &SgiHeader) -> Result<(), CodecError> {
    let rows = header.rle_rows.as_ref().ok_or_else(|| {
        CodecError::Unsupported("SGI RGB RLE rows are unavailable".to_string())
    })?;
    let width = usize::try_from(header.width)
        .map_err(|_| CodecError::Unsupported("SGI RGB width overflows usize".to_string()))?;
    let mut row = vec![0u8; width];
    for range in rows {
        let end = range
            .start
            .checked_add(range.length)
            .ok_or_else(|| decode_error("SGI RGB RLE row range overflows"))?;
        let compressed = bytes.get(range.start..end).ok_or_else(|| {
            decode_error("SGI RGB RLE row range is outside the input")
        })?;
        decode_sgi_rle_row(compressed, width, &mut row)?;
    }
    Ok(())
}

fn write_channel_row(
    rgba: &mut [u8],
    width: usize,
    height: usize,
    stored_row: usize,
    channel: usize,
    channels: usize,
    row: &[u8],
) {
    let y = height - 1 - stored_row;
    let row_offset = y * width * 4;
    match channels {
        1 => {
            for (x, value) in row.iter().enumerate() {
                let offset = row_offset + x * 4;
                rgba[offset] = *value;
                rgba[offset + 1] = *value;
                rgba[offset + 2] = *value;
            }
        }
        2 => {
            if channel == 0 {
                for (x, value) in row.iter().enumerate() {
                    let offset = row_offset + x * 4;
                    rgba[offset] = *value;
                    rgba[offset + 1] = *value;
                    rgba[offset + 2] = *value;
                }
            } else {
                for (x, value) in row.iter().enumerate() {
                    rgba[row_offset + x * 4 + 3] = *value;
                }
            }
        }
        3 => {
            for (x, value) in row.iter().enumerate() {
                rgba[row_offset + x * 4 + channel] = *value;
            }
        }
        _ => {
            for (x, value) in row.iter().enumerate() {
                rgba[row_offset + x * 4 + channel] = *value;
            }
        }
    }
}

/// Decode an SGI RGB stream into a straight-alpha RGBA8 frame.
///
/// Verbatim (storage 0) and RLE (storage 1) bpc=1 files with dimensions 1/2/3
/// and 1..=4 channels are supported as documented in the module docs.
/// Scanlines are stored bottom-to-top with no padding; 2D/1D grayscale expands
/// to opaque gray, 2-channel zsize=3 data decodes as grayscale plus straight
/// alpha, 3 channels decode to opaque RGB, and 4 channels preserve straight
/// RGBA. Malformed, truncated, overrunning, invalid-packet, or trailing input
/// returns `CodecError::Decode`; 16-bit bpc=2, colormap IDs 1..=3, zsize > 4,
/// unsupported dimension/channel combinations, and resource limits return
/// typed errors as documented.
pub fn decode_sgi_rgb(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_sgi_header(bytes)?;
    let width = usize::try_from(header.width)
        .map_err(|_| CodecError::Unsupported("SGI RGB width overflows usize".to_string()))?;
    let height = usize::try_from(header.height)
        .map_err(|_| CodecError::Unsupported("SGI RGB height overflows usize".to_string()))?;
    let channels = usize::from(header.channels);
    let pixels = width
        .checked_mul(height)
        .ok_or_else(|| CodecError::Unsupported("SGI RGB pixel count overflows".to_string()))?;
    let output_len = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("SGI RGB output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    if channels == 1 || channels == 3 {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    if header.storage == SGI_STORAGE_VERBATIM {
        let data_end = SGI_HEADER_BYTES
            .checked_add(header.data_bytes)
            .ok_or_else(|| decode_error("SGI RGB image data end overflows"))?;
        let data = bytes
            .get(SGI_HEADER_BYTES..data_end)
            .ok_or_else(|| decode_error("SGI RGB verbatim image data is missing"))?;
        for channel in 0..channels {
            for stored_row in 0..height {
                let start = (channel * height + stored_row)
                    .checked_mul(width)
                    .ok_or_else(|| decode_error("SGI RGB row offset overflows"))?;
                let end = start
                    .checked_add(width)
                    .ok_or_else(|| decode_error("SGI RGB row end overflows"))?;
                let row = data
                    .get(start..end)
                    .ok_or_else(|| decode_error("SGI RGB verbatim row is outside image data"))?;
                write_channel_row(
                    &mut rgba,
                    width,
                    height,
                    stored_row,
                    channel,
                    channels,
                    row,
                );
            }
        }
    } else {
        let rows = header.rle_rows.as_ref().ok_or_else(|| {
            CodecError::Unsupported("SGI RGB RLE rows are unavailable".to_string())
        })?;
        let mut scratch = vec![0u8; width];
        for channel in 0..channels {
            for stored_row in 0..height {
                let index = channel
                    .checked_mul(height)
                    .and_then(|value| value.checked_add(stored_row))
                    .ok_or_else(|| decode_error("SGI RGB RLE row index overflows"))?;
                let range = rows
                    .get(index)
                    .ok_or_else(|| decode_error("SGI RGB RLE row table is incomplete"))?;
                let end = range
                    .start
                    .checked_add(range.length)
                    .ok_or_else(|| decode_error("SGI RGB RLE row range overflows"))?;
                let compressed = bytes
                    .get(range.start..end)
                    .ok_or_else(|| decode_error("SGI RGB RLE row is outside the input"))?;
                decode_sgi_rle_row(compressed, width, &mut scratch)?;
                write_channel_row(
                    &mut rgba,
                    width,
                    height,
                    stored_row,
                    channel,
                    channels,
                    &scratch,
                );
            }
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic uncompressed SGI RGB file.
///
/// The output has a 512-byte big-endian header with magic 474, storage 0
/// (verbatim), bpc 1, dimension 3, zsize 3, pixmin 0, pixmax 255, zeroed
/// dummy/image-name/colormap fields, and exact R/G/B planar 8-bit scanlines
/// stored bottom-to-top with no row padding. Alpha is dropped to opaque 255.
/// Dimensions and output are bounded to 16,384 per side, 64 Mi pixels, and
/// 256 MiB; oversized frames return `CodecError::Unsupported` and empty or
/// mismatched frames return `CodecError::InvalidFrame`.
pub fn encode_sgi_rgb(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "SGI RGB dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_SGI_DIMENSION || height > MAX_SGI_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB dimensions exceed the {MAX_SGI_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("SGI RGB pixel count overflows".to_string()))?;
    if pixels > MAX_SGI_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB dimensions exceed the {MAX_SGI_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("SGI RGB RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_SGI_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB RGBA input exceeds the {MAX_SGI_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "SGI RGB frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("SGI RGB width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("SGI RGB height overflows usize".to_string()))?;
    let data_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(3))
        .ok_or_else(|| CodecError::Unsupported("SGI RGB image data size overflows".to_string()))?;
    let total_bytes = SGI_HEADER_BYTES
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Unsupported("SGI RGB output size overflows".to_string()))?;
    if total_bytes > MAX_SGI_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "SGI RGB output exceeds the {MAX_SGI_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Unsupported("SGI RGB width exceeds u16".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Unsupported("SGI RGB height exceeds u16".to_string()))?;
    let mut bytes = Vec::with_capacity(total_bytes);
    bytes.extend_from_slice(&SGI_MAGIC.to_be_bytes());
    bytes.push(SGI_STORAGE_VERBATIM);
    bytes.push(1);
    bytes.extend_from_slice(&3u16.to_be_bytes());
    bytes.extend_from_slice(&width_u16.to_be_bytes());
    bytes.extend_from_slice(&height_u16.to_be_bytes());
    bytes.extend_from_slice(&3u16.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&255u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&[0u8; 80]);
    bytes.extend_from_slice(&SGI_COLORMAP_NORMAL.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 404]);
    for channel in 0..3usize {
        for stored_row in 0..height_usize {
            let y = height_usize - 1 - stored_row;
            let row_offset = y * width_usize * 4;
            for x in 0..width_usize {
                bytes.push(rgba[row_offset + x * 4 + channel]);
            }
        }
    }
    Ok(bytes)
}

/// Probe an SGI RGB stream without allocating its pixels.
pub(crate) fn probe_sgi(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_sgi_header(bytes)?;
    if header.storage == SGI_STORAGE_RLE {
        validate_sgi_rle_rows(bytes, &header)?;
    }
    let mut info = MediaInfo::empty(ContainerFormat::SgiRgb);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("sgi".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_channels = Some(header.channels);
    info.image_color_type = Some(header.color_type.to_string());
    info.image_compression = Some(
        if header.storage == SGI_STORAGE_RLE {
            "rle"
        } else {
            "raw"
        }
        .to_string(),
    );
    info.video_bits_per_pixel = Some(u16::from(header.channels) * 8);
    Ok(info)
}
