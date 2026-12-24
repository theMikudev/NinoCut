//! Native Sun Raster (.ras/.sun) still-image decoder and encoder.
//!
//! Decoding accepts the 32-byte big-endian header (magic `0x59a66a95`, width,
//! height, depth, image length, type, maptype, maplength) bounded to 16,384
//! pixels per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB decoded
//! scanline working data. Supported depths are 1, 8, 24, and 32 bits per pixel.
//! Every scanline is padded to a 16-bit boundary.
//!
//! Supported raster types:
//! - 0 (RT_OLD) and 1 (RT_STANDARD): uncompressed rows; 24/32-bit pixels are
//!   stored B, G, R (plus a leading unused pad byte for 32-bit);
//! - 2 (RT_BYTE_ENCODED): Sun byte-run RLE read as one continuous byte stream
//!   across scanlines (rows and their padding are encoded in order). `0x80 0x00`
//!   is a literal `0x80`; `0x80 count value` with count 1..=255 repeats value
//!   `count + 1` times (2..=256 bytes); other bytes are literals; 24/32-bit
//!   pixels keep the standard B, G, R(+pad) order;
//! - 3 (RT_FORMAT_RGB): uncompressed rows with R, G, B order for 24/32-bit
//!   pixels (32-bit still has a leading unused pad byte).
//!
//! Types 4 (TIFF), 5 (IFF), 0xFFFF (experimental), and any other type return
//! `CodecError::Unsupported`. Colormaps:
//! - maptype 0 (none): no colormap bytes; depth 1 decodes bit 0 to opaque black
//!   and bit 1 to opaque white (bits MSB-first per row, padding bits ignored);
//!   depth 8 decodes grayscale; depth 24/32 are truecolor;
//! - maptype 1 (equal RGB): three planes of `entries = maplength / 3` bytes in
//!   R-plane, G-plane, B-plane order. Depth 1 requires exactly 2 entries
//!   (maplength 6) and maps bit 0/1 to entry 0/1. Depth 8 requires 1..=256
//!   entries and indexes them (out-of-range indices are `CodecError::Decode`);
//!   a colormap on depth 24/32 is `CodecError::Unsupported`;
//! - maptype 2 (raw/unknown) returns `CodecError::Unsupported`; other maptypes
//!   return `CodecError::Decode`.
//!
//! Depth 32 is the Sun 24-bit pixel with a pad byte preceding B/G/R (or R/G/B
//! for type 3): the pad byte is ignored and straight-alpha RGBA8 output always
//! has alpha 255 (Sun Raster does not define transparency). Depth 24/32 rows
//! are padded to even byte length; padding is ignored.
//!
//! Raw types require the exact expected image byte count with no trailing
//! data; the header length must be 0 (historical RT_OLD) or equal the expected
//! byte count. Byte-encoded input requires a nonzero header length equal to the
//! exact compressed byte count. Truncated headers/colormaps/rows/RLE packets,
//! malformed fields, overruns, and trailing bytes return `CodecError::Decode`.
//!
//! Encoding writes a deterministic uncompressed RT_STANDARD (type 1) 24-bit
//! BGR Sun Raster with maptype 0, exact header length, and zero padding on odd
//! widths; alpha is dropped to opaque 255. Output length is bounded and
//! checked against 256 MiB.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported Sun Raster side length in pixels.
pub const MAX_SUNRASTER_DIMENSION: u32 = 16_384;
/// Maximum supported Sun Raster pixel count.
pub const MAX_SUNRASTER_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted Sun Raster input size in bytes.
pub const MAX_SUNRASTER_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced Sun Raster output size in bytes.
pub const MAX_SUNRASTER_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded scanline working data in bytes.
pub const MAX_SUNRASTER_WORKING_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum supported colormap entries for indexed depths.
pub const MAX_SUNRASTER_COLORS: usize = 256;

const SUNRASTER_HEADER_BYTES: usize = 32;
const SUNRASTER_MAGIC: u32 = 0x59A6_6A95;
const SUNRASTER_MAGIC_BYTES: [u8; 4] = [0x59, 0xA6, 0x6A, 0x95];

const TYPE_OLD: u32 = 0;
const TYPE_STANDARD: u32 = 1;
const TYPE_BYTE_ENCODED: u32 = 2;
const TYPE_FORMAT_RGB: u32 = 3;
const TYPE_FORMAT_TIFF: u32 = 4;
const TYPE_FORMAT_IFF: u32 = 5;
const TYPE_EXPERIMENTAL: u32 = 0xFFFF;

const MAPTYPE_NONE: u32 = 0;
const MAPTYPE_EQUAL_RGB: u32 = 1;
const MAPTYPE_RAW: u32 = 2;

const RLE_ESCAPE: u8 = 0x80;
const RLE_SINGLE_ESCAPE_COUNT: u8 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SunRasterHeader {
    width: u32,
    height: u32,
    depth: u32,
    palette_entries: usize,
    row_bytes: usize,
    data_bytes: usize,
    pixels: u64,
    encoded: bool,
    rgb_order: bool,
    color_type: &'static str,
    channels: u8,
}

/// True when the prefix starts with the big-endian Sun Raster magic.
pub(crate) fn looks_like_sunraster(prefix: &[u8]) -> bool {
    prefix.starts_with(&SUNRASTER_MAGIC_BYTES)
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn parse_sunraster_header(bytes: &[u8]) -> Result<SunRasterHeader, CodecError> {
    parse_sunraster_header_with_len(bytes, bytes.len())
}

fn parse_sunraster_header_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<SunRasterHeader, CodecError> {
    if total_len > MAX_SUNRASTER_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster input exceeds the {MAX_SUNRASTER_INPUT_BYTES}-byte limit"
        )));
    }
    if total_len < SUNRASTER_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated Sun Raster header (need {SUNRASTER_HEADER_BYTES} bytes, got {total_len})"
        )));
    }
    let field = |offset: usize| -> u32 {
        u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    let magic = field(0);
    if magic != SUNRASTER_MAGIC {
        return Err(decode_error(format!(
            "not a Sun Raster stream (magic 0x{magic:08X}, expected 0x{SUNRASTER_MAGIC:08X})"
        )));
    }
    let width = field(4);
    let height = field(8);
    let depth = field(12);
    let image_length = field(16);
    let raster_type = field(20);
    let map_type = field(24);
    let map_length = field(28);
    if width == 0 || height == 0 {
        return Err(decode_error(format!(
            "Sun Raster dimensions must be positive, got {width}x{height}"
        )));
    }
    if width > MAX_SUNRASTER_DIMENSION || height > MAX_SUNRASTER_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster dimensions {width}x{height} exceed the {MAX_SUNRASTER_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Sun Raster pixel count overflows".to_string()))?;
    if pixels > MAX_SUNRASTER_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster dimensions {width}x{height} exceed the {MAX_SUNRASTER_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Sun Raster RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_SUNRASTER_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster RGBA output exceeds the {MAX_SUNRASTER_OUTPUT_BYTES}-byte limit"
        )));
    }
    if depth == 0 {
        return Err(decode_error("Sun Raster depth must be positive"));
    }
    if !matches!(depth, 1 | 8 | 24 | 32) {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster depth {depth} is not supported (supported: 1, 8, 24, 32)"
        )));
    }
    let (encoded, rgb_order) = match raster_type {
        TYPE_OLD | TYPE_STANDARD => (false, false),
        TYPE_BYTE_ENCODED => (true, false),
        TYPE_FORMAT_RGB => {
            if depth < 24 {
                return Err(CodecError::Unsupported(format!(
                    "Sun Raster RGB format type 3 requires 24- or 32-bit depth, got {depth}"
                )));
            }
            (false, true)
        }
        TYPE_FORMAT_TIFF => {
            return Err(CodecError::Unsupported(
                "Sun Raster TIFF-compressed type 4 is not supported".to_string(),
            ));
        }
        TYPE_FORMAT_IFF => {
            return Err(CodecError::Unsupported(
                "Sun Raster IFF-compressed type 5 is not supported".to_string(),
            ));
        }
        TYPE_EXPERIMENTAL => {
            return Err(CodecError::Unsupported(
                "Sun Raster experimental type 0xFFFF is not supported".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "Sun Raster type {other} is not supported (supported: 0 old, 1 standard, 2 byte-encoded RLE, 3 RGB format)"
            )));
        }
    };
    let (palette_entries, color_type) = match map_type {
        MAPTYPE_NONE => {
            if map_length != 0 {
                return Err(decode_error(format!(
                    "Sun Raster maptype 0 (none) requires maplength 0, got {map_length}"
                )));
            }
            let color_type = match depth {
                1 => "blackandwhite",
                8 => "grayscale",
                24 => "rgb",
                _ => "rgba",
            };
            (0usize, color_type)
        }
        MAPTYPE_EQUAL_RGB => {
            if depth >= 24 {
                return Err(CodecError::Unsupported(
                    "Sun Raster truecolor (24/32-bit) images with a colormap are not supported"
                        .to_string(),
                ));
            }
            if map_length == 0 {
                return Err(decode_error(
                    "Sun Raster RGB colormap (maptype 1) requires a nonzero maplength",
                ));
            }
            if map_length % 3 != 0 {
                return Err(decode_error(format!(
                    "Sun Raster RGB colormap maplength {map_length} is not divisible by 3"
                )));
            }
            let entries = map_length / 3;
            if entries > MAX_SUNRASTER_COLORS as u32 {
                return Err(decode_error(format!(
                    "Sun Raster RGB colormap has {entries} entries, exceeding the {MAX_SUNRASTER_COLORS}-entry limit"
                )));
            }
            if depth == 1 && entries != 2 {
                return Err(decode_error(format!(
                    "Sun Raster 1-bit RGB colormap must have exactly 2 entries (maplength 6), got {entries}"
                )));
            }
            (entries as usize, "indexed")
        }
        MAPTYPE_RAW => {
            return Err(CodecError::Unsupported(
                "Sun Raster raw/unknown colormap (maptype 2) is not supported".to_string(),
            ));
        }
        other => {
            return Err(decode_error(format!(
                "invalid Sun Raster maptype {other}; expected 0 (none), 1 (equal RGB), or 2 (raw)"
            )));
        }
    };
    let bits_per_row = u64::from(width)
        .checked_mul(u64::from(depth))
        .ok_or_else(|| CodecError::Unsupported("Sun Raster scanline size overflows".to_string()))?;
    let unpadded_row_bytes = (bits_per_row + 7) / 8;
    let row_bytes_u64 = (unpadded_row_bytes + 1) & !1;
    let row_bytes = usize::try_from(row_bytes_u64)
        .map_err(|_| CodecError::Unsupported("Sun Raster scanline overflows usize".to_string()))?;
    let working_bytes = row_bytes_u64
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Sun Raster scanline data overflows".to_string()))?;
    if working_bytes > MAX_SUNRASTER_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster decoded scanline data exceeds the {MAX_SUNRASTER_WORKING_BYTES}-byte working limit"
        )));
    }
    let data_bytes = usize::try_from(working_bytes).map_err(|_| {
        CodecError::Unsupported("Sun Raster scanline data overflows usize".to_string())
    })?;
    let map_length_usize = usize::try_from(map_length)
        .map_err(|_| CodecError::Unsupported("Sun Raster colormap length overflows usize".to_string()))?;
    let image_offset = SUNRASTER_HEADER_BYTES
        .checked_add(map_length_usize)
        .ok_or_else(|| decode_error("Sun Raster colormap offset overflows"))?;
    if image_offset > total_len {
        return Err(decode_error(format!(
            "truncated Sun Raster colormap (need {map_length} byte(s) after the header, got {})",
            total_len - SUNRASTER_HEADER_BYTES
        )));
    }
    let remaining = total_len - image_offset;
    if encoded {
        let declared = usize::try_from(image_length)
            .map_err(|_| decode_error("Sun Raster encoded image length overflows usize"))?;
        if declared == 0 {
            return Err(decode_error(
                "Sun Raster byte-encoded image requires a nonzero header length",
            ));
        }
        if declared != remaining {
            return Err(decode_error(format!(
                "Sun Raster byte-encoded image length mismatch: header length {declared}, {remaining} byte(s) present after the colormap"
            )));
        }
    } else {
        if remaining != data_bytes {
            return Err(decode_error(format!(
                "Sun Raster raw image data length mismatch: expected {data_bytes} byte(s), got {remaining}"
            )));
        }
        if image_length != 0 && u64::from(image_length) != working_bytes {
            return Err(decode_error(format!(
                "Sun Raster header length {image_length} does not match expected raw image length {data_bytes}"
            )));
        }
    }
    let channels = match depth {
        1 | 8 => 1,
        24 => 3,
        _ => 4,
    };
    Ok(SunRasterHeader {
        width,
        height,
        depth,
        palette_entries,
        row_bytes,
        data_bytes,
        pixels,
        encoded,
        rgb_order,
        color_type,
        channels,
    })
}

struct SunRasterRleReader<'a> {
    encoded: &'a [u8],
    position: usize,
    written: usize,
    total_bytes: usize,
    run_value: u8,
    run_remaining: usize,
}

impl<'a> SunRasterRleReader<'a> {
    fn new(encoded: &'a [u8], total_bytes: usize) -> Self {
        Self {
            encoded,
            position: 0,
            written: 0,
            total_bytes,
            run_value: 0,
            run_remaining: 0,
        }
    }

    fn read_exact_row(&mut self, row: &mut [u8]) -> Result<(), CodecError> {
        let mut filled = 0usize;
        while filled < row.len() {
            if self.run_remaining > 0 {
                let take = self.run_remaining.min(row.len() - filled);
                row[filled..filled + take].fill(self.run_value);
                filled += take;
                self.run_remaining -= take;
                self.written += take;
                continue;
            }
            let control = *self.encoded.get(self.position).ok_or_else(|| {
                decode_error(format!(
                    "truncated Sun Raster RLE stream: expected {} decoded byte(s), got {}",
                    self.total_bytes, self.written
                ))
            })?;
            self.position += 1;
            if control != RLE_ESCAPE {
                row[filled] = control;
                filled += 1;
                self.written += 1;
                continue;
            }
            let count = *self
                .encoded
                .get(self.position)
                .ok_or_else(|| decode_error("truncated Sun Raster RLE run count"))?;
            self.position += 1;
            if count == RLE_SINGLE_ESCAPE_COUNT {
                row[filled] = RLE_ESCAPE;
                filled += 1;
                self.written += 1;
                continue;
            }
            let value = *self
                .encoded
                .get(self.position)
                .ok_or_else(|| decode_error("truncated Sun Raster RLE run value"))?;
            self.position += 1;
            let run = usize::from(count) + 1;
            let remaining = self.total_bytes - self.written;
            if run > remaining {
                return Err(decode_error(format!(
                    "Sun Raster RLE run of {run} byte(s) overruns decoded scanline data ({remaining} byte(s) remaining of {})",
                    self.total_bytes
                )));
            }
            self.run_value = value;
            self.run_remaining = run;
        }
        Ok(())
    }

    fn finish(self) -> Result<(), CodecError> {
        if self.run_remaining != 0 || self.written != self.total_bytes {
            return Err(decode_error(format!(
                "truncated Sun Raster RLE stream: expected {} decoded byte(s), got {}",
                self.total_bytes, self.written
            )));
        }
        if self.position < self.encoded.len() {
            return Err(decode_error(format!(
                "Sun Raster RLE stream has {} trailing byte(s) after decoded scanline data",
                self.encoded.len() - self.position
            )));
        }
        Ok(())
    }
}

fn decode_sunraster_scanline(
    header: &SunRasterHeader,
    palette: &[u8],
    row: &[u8],
    y: usize,
    width: usize,
    rgba: &mut [u8],
) -> Result<(), CodecError> {
    let row_base = y * width * 4;
    match header.depth {
        1 => {
            for x in 0..width {
                let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
                let rgb = if header.palette_entries == 2 {
                    palette_rgb(palette, 2, usize::from(bit))
                } else if bit == 0 {
                    [0, 0, 0]
                } else {
                    [255, 255, 255]
                };
                let offset = row_base + x * 4;
                rgba[offset] = rgb[0];
                rgba[offset + 1] = rgb[1];
                rgba[offset + 2] = rgb[2];
                rgba[offset + 3] = 255;
            }
        }
        8 => {
            for x in 0..width {
                let index = usize::from(row[x]);
                let rgb = if header.palette_entries > 0 {
                    if index >= header.palette_entries {
                        return Err(decode_error(format!(
                            "Sun Raster palette index {index} at pixel ({x},{y}) is out of range for the {}-entry colormap",
                            header.palette_entries
                        )));
                    }
                    palette_rgb(palette, header.palette_entries, index)
                } else {
                    [row[x], row[x], row[x]]
                };
                let offset = row_base + x * 4;
                rgba[offset] = rgb[0];
                rgba[offset + 1] = rgb[1];
                rgba[offset + 2] = rgb[2];
                rgba[offset + 3] = 255;
            }
        }
        24 => {
            for x in 0..width {
                let base = x * 3;
                let rgb = if header.rgb_order {
                    [row[base], row[base + 1], row[base + 2]]
                } else {
                    [row[base + 2], row[base + 1], row[base]]
                };
                let offset = row_base + x * 4;
                rgba[offset] = rgb[0];
                rgba[offset + 1] = rgb[1];
                rgba[offset + 2] = rgb[2];
                rgba[offset + 3] = 255;
            }
        }
        _ => {
            for x in 0..width {
                let base = x * 4;
                let rgb = if header.rgb_order {
                    [row[base + 1], row[base + 2], row[base + 3]]
                } else {
                    [row[base + 3], row[base + 2], row[base + 1]]
                };
                let offset = row_base + x * 4;
                rgba[offset] = rgb[0];
                rgba[offset + 1] = rgb[1];
                rgba[offset + 2] = rgb[2];
                rgba[offset + 3] = 255;
            }
        }
    }
    Ok(())
}

fn palette_rgb(palette: &[u8], entries: usize, index: usize) -> [u8; 3] {
    [palette[index], palette[entries + index], palette[2 * entries + index]]
}

/// Decode a Sun Raster stream into a straight-alpha RGBA8 frame.
///
/// The header is validated and bounded before allocation. Raw types 0/1/3
/// require exact row bytes (16-bit padded rows, no trailing data); type 2 is
/// decoded as one continuous strict byte-run stream across all padded rows.
/// Depth 1/8 colormaps (maptype 1, three R/G/B planes) and grayscale/black-and-
/// white defaults decode per the module documentation. Unsupported types,
/// depths, raw colormaps, truecolor colormaps, and resource limits return
/// `CodecError::Unsupported`; malformed/truncated/trailing input returns
/// `CodecError::Decode`.
pub fn decode_sunraster(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_sunraster_header(bytes)?;
    let width = header.width as usize;
    let height = header.height as usize;
    let pixels = usize::try_from(header.pixels)
        .map_err(|_| CodecError::Unsupported("Sun Raster pixel count overflows usize".to_string()))?;
    let output_len = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Sun Raster RGBA output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    let palette_start = SUNRASTER_HEADER_BYTES;
    let palette_end = palette_start
        .checked_add(header.palette_entries * 3)
        .ok_or_else(|| decode_error("Sun Raster colormap end overflows"))?;
    let palette = bytes
        .get(palette_start..palette_end)
        .ok_or_else(|| decode_error("truncated Sun Raster colormap"))?;
    let image_data = bytes
        .get(palette_end..)
        .ok_or_else(|| decode_error("Sun Raster image data is missing"))?;
    if header.encoded {
        let mut reader = SunRasterRleReader::new(image_data, header.data_bytes);
        let mut row = vec![0u8; header.row_bytes];
        let mut pixel_error: Option<CodecError> = None;
        for y in 0..height {
            reader.read_exact_row(&mut row)?;
            if pixel_error.is_none() {
                if let Err(error) =
                    decode_sunraster_scanline(&header, palette, &row, y, width, &mut rgba)
                {
                    pixel_error = Some(error);
                }
            }
        }
        // RLE validation errors (including trailing bytes) take precedence over
        // pixel decode errors, matching full-stream validation semantics.
        reader.finish()?;
        if let Some(error) = pixel_error {
            return Err(error);
        }
    } else {
        for y in 0..height {
            let row_start = y * header.row_bytes;
            let row = &image_data[row_start..row_start + header.row_bytes];
            decode_sunraster_scanline(&header, palette, row, y, width, &mut rgba)?;
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic uncompressed 24-bit Sun Raster.
///
/// The output is RT_STANDARD (type 1), depth 24, maptype 0, big-endian header,
/// standard B, G, R pixel byte order, and 16-bit row padding (one zero byte on
/// odd widths). Alpha is dropped to opaque 255. Dimensions and output size are
/// bounded to 16,384 per side, 64 Mi pixels, and 256 MiB; oversized frames
/// return `CodecError::Unsupported` and empty/mismatched frames return
/// `CodecError::InvalidFrame`.
pub fn encode_sunraster(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "Sun Raster dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_SUNRASTER_DIMENSION || height > MAX_SUNRASTER_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster dimensions exceed the {MAX_SUNRASTER_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Sun Raster pixel count overflows".to_string()))?;
    if pixels > MAX_SUNRASTER_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster dimensions exceed the {MAX_SUNRASTER_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("Sun Raster RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_SUNRASTER_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster RGBA input exceeds the {MAX_SUNRASTER_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "Sun Raster frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("Sun Raster width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("Sun Raster height overflows usize".to_string()))?;
    let row_bytes = (width_usize * 3 + 1) & !1;
    let image_length = row_bytes
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("Sun Raster image length overflows".to_string()))?;
    let image_length_u32 = u32::try_from(image_length)
        .map_err(|_| CodecError::Unsupported("Sun Raster image length exceeds u32".to_string()))?;
    let total_bytes = SUNRASTER_HEADER_BYTES
        .checked_add(image_length)
        .ok_or_else(|| CodecError::Unsupported("Sun Raster output size overflows".to_string()))?;
    if total_bytes > MAX_SUNRASTER_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Sun Raster output exceeds the {MAX_SUNRASTER_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut bytes = Vec::with_capacity(total_bytes);
    bytes.extend_from_slice(&SUNRASTER_MAGIC.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&24u32.to_be_bytes());
    bytes.extend_from_slice(&image_length_u32.to_be_bytes());
    bytes.extend_from_slice(&TYPE_STANDARD.to_be_bytes());
    bytes.extend_from_slice(&MAPTYPE_NONE.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    for y in 0..height_usize {
        for x in 0..width_usize {
            let offset = (y * width_usize + x) * 4;
            bytes.push(rgba[offset + 2]);
            bytes.push(rgba[offset + 1]);
            bytes.push(rgba[offset]);
        }
        if width_usize % 2 == 1 {
            bytes.push(0);
        }
    }
    Ok(bytes)
}

/// Probe a Sun Raster stream without allocating its pixels.
pub(crate) fn probe_sunraster(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_sunraster_with_len(bytes, bytes.len())
}

/// Probe Sun Raster metadata from a bounded header prefix plus total file length.
pub(crate) fn probe_sunraster_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<MediaInfo, CodecError> {
    let header = parse_sunraster_header_with_len(bytes, total_len)?;
    let mut info = MediaInfo::empty(ContainerFormat::SunRaster);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("sunraster".to_string());
    info.image_bits_per_channel = Some(if header.depth == 1 { 1 } else { 8 });
    info.image_channels = Some(header.channels);
    info.image_color_type = Some(header.color_type.to_string());
    info.image_compression = Some(if header.encoded { "rle" } else { "raw" }.to_string());
    info.video_bits_per_pixel = Some(header.depth as u16);
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(
        width: u32,
        height: u32,
        depth: u32,
        image_length: u32,
        raster_type: u32,
        map_type: u32,
        map_length: u32,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [
            SUNRASTER_MAGIC,
            width,
            height,
            depth,
            image_length,
            raster_type,
            map_type,
            map_length,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn rle_stream_decodes_across_scanline_boundaries() {
        // width 3, depth 8 => even-padded row_bytes 4, total decoded 8 bytes.
        let image = [1u8, 2, 3, 0, 0x80, 3, 4];
        let mut bytes = header(
            3,
            2,
            8,
            image.len() as u32,
            TYPE_BYTE_ENCODED,
            MAPTYPE_NONE,
            0,
        );
        bytes.extend_from_slice(&image);
        let frame = decode_sunraster(&bytes).expect("decode RLE Sun Raster");
        assert_eq!((frame.width(), frame.height()), (3, 2));
        let rgba = frame.rgba();
        for (x, value) in [1u8, 2, 3].into_iter().enumerate() {
            let offset = x * 4;
            assert_eq!(&rgba[offset..offset + 4], &[value, value, value, 255][..]);
        }
        for x in 0..3usize {
            let offset = (3 + x) * 4;
            assert_eq!(&rgba[offset..offset + 4], &[4, 4, 4, 255][..]);
        }
    }

    #[test]
    fn rle_validation_errors_take_precedence_over_palette_errors() {
        let mut palette = Vec::new();
        palette.extend_from_slice(&[10, 20, 30, 40, 50, 60]);
        let mut bytes = header(
            2,
            2,
            8,
            5,
            TYPE_BYTE_ENCODED,
            MAPTYPE_EQUAL_RGB,
            palette.len() as u32,
        );
        bytes.extend_from_slice(&palette);
        // Decoded indices [2, 2, 2, 2] are out of range for the 2-entry map,
        // and the trailing byte is an RLE stream error reported first.
        bytes.extend_from_slice(&[2, 2, 2, 2, 0x7F]);
        let error = decode_sunraster(&bytes).unwrap_err();
        assert_eq!(error.code(), "decode");
        assert!(
            error.to_string().contains("trailing byte(s)"),
            "unexpected error: {error}"
        );

        let mut palette_error_bytes = header(
            2,
            2,
            8,
            4,
            TYPE_BYTE_ENCODED,
            MAPTYPE_EQUAL_RGB,
            palette.len() as u32,
        );
        palette_error_bytes.extend_from_slice(&palette);
        palette_error_bytes.extend_from_slice(&[2, 2, 2, 2]);
        let error = decode_sunraster(&palette_error_bytes).unwrap_err();
        assert_eq!(error.code(), "decode");
        assert!(
            error
                .to_string()
                .contains("palette index 2 at pixel (0,0)"),
            "unexpected error: {error}"
        );

        let mut overrun_bytes = header(
            2,
            2,
            8,
            3,
            TYPE_BYTE_ENCODED,
            MAPTYPE_NONE,
            0,
        );
        overrun_bytes.extend_from_slice(&[0x80, 0x04, 0xAA]);
        let error = decode_sunraster(&overrun_bytes).unwrap_err();
        assert_eq!(error.code(), "decode");
        assert!(
            error
                .to_string()
                .contains("overruns decoded scanline data"),
            "unexpected error: {error}"
        );
    }
}
