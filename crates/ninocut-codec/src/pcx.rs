//! Native PCX (ZSoft PC Paintbrush) still-image decoder and encoder.
//!
//! Decoding accepts the 128-byte PCX header with manufacturer byte `0x0A`,
//! versions 0/2/3/4/5, encoding 0 (raw) or 1 (PCX byte-run RLE), bits per pixel
//! 1/2/4/8, and 1..=4 planes. Dimensions are computed from the inclusive
//! `xmin/ymin/xmax/ymax` bounds (nonzero origins are accepted) and bounded to
//! 16,384 pixels per side, 64 Mi pixels, 256 MiB RGBA8 output, and 256 MiB
//! scanline working data. `hres`/`vres`, `palette_info`, screen sizes, reserved
//! header bytes, and the header 16-color palette for true-color images are
//! ignored safely.
//!
//! Supported pixel layouts to straight-alpha RGBA8:
//! - indexed 16-color: `bpp * planes <= 4` (1-bit 1..=4 planes, 2-bit 1..=2
//!   planes, 4-bit 1 plane) using the 16-entry RGB palette in header bytes
//!   16..64; plane 0 supplies the least significant index bits and pixels are
//!   packed MSB-first per plane row (row padding bits/bytes ignored);
//! - indexed 256-color: 8-bit 1 plane with the exact trailing 769-byte VGA
//!   palette (`0x0C` marker + 768 RGB bytes);
//! - 24-bit RGB: 8-bit 3 planes (R, G, B; opaque alpha 255);
//! - 32-bit RGBA: 8-bit 4 planes (R, G, B, A; straight alpha preserved).
//!
//! RLE decoding is strict per plane row: control bytes with `0xC0` set encode
//! a repeat count of 1..=63 (count 0 / `0xC0` is malformed), other bytes are
//! literals, and a run must not overrun the plane's `bytes_per_line`. Runs
//! may not cross plane-row boundaries. `bytes_per_line` must be positive and
//! at least `ceil(width * bits_per_pixel / 8)`; extra row padding is decoded
//! and ignored (odd `bytes_per_line` values are accepted when they satisfy
//! this bound). Truncated scanlines, invalid run counts, missing/invalid/
//! truncated VGA palettes, and trailing bytes (except the exact VGA palette
//! for 8-bit indexed 1-plane streams) return `CodecError::Decode`. Layouts
//! outside the supported set (8-bit 2 planes or low-bitplane combinations
//! exceeding 4 index bits), `bits_per_pixel > 8`, `planes > 4`, and resource
//! limits return `CodecError::Unsupported`.
//!
//! Encoding writes deterministic PCX version 5, encoding 1 (RLE), 8 bits per
//! pixel, 3 planes (24-bit RGB), `bytes_per_line` rounded up to an even number
//! with zero padding on odd widths, and drops alpha to opaque 255. RLE emits
//! literals below `0xC0` and `0xC0 | run` + byte for runs of 2..=63 or any
//! byte >= `0xC0`. Output length is checked incrementally against 256 MiB.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported PCX side length in pixels.
pub const MAX_PCX_DIMENSION: u32 = 16_384;
/// Maximum supported PCX pixel count.
pub const MAX_PCX_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted PCX input size in bytes.
pub const MAX_PCX_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced PCX output size in bytes.
pub const MAX_PCX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded scanline bytes (`bytes_per_line * planes * height`).
pub const MAX_PCX_WORKING_BYTES: u64 = 256 * 1024 * 1024;

const PCX_HEADER_BYTES: usize = 128;
const PCX_MANUFACTURER: u8 = 0x0A;
const PCX_ENCODING_RAW: u8 = 0;
const PCX_ENCODING_RLE: u8 = 1;
const PCX_HEADER_PALETTE_OFFSET: usize = 16;
const PCX_HEADER_PALETTE_BYTES: usize = 48;
const PCX_VGA_PALETTE_MARKER: u8 = 0x0C;
const PCX_VGA_PALETTE_BYTES: usize = 769;
const PCX_RLE_MARKER: u8 = 0xC0;
const PCX_RLE_COUNT_MASK: u8 = 0x3F;
const PCX_MAX_RLE_RUN: usize = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PcxLayout {
    Indexed16,
    Indexed256,
    Rgb24,
    Rgba32,
}

impl PcxLayout {
    const fn color_type(self) -> &'static str {
        match self {
            Self::Indexed16 | Self::Indexed256 => "indexed",
            Self::Rgb24 => "rgb",
            Self::Rgba32 => "rgba",
        }
    }

    const fn channels(self) -> u8 {
        match self {
            Self::Indexed16 | Self::Indexed256 => 1,
            Self::Rgb24 => 3,
            Self::Rgba32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PcxHeader {
    encoding: u8,
    bits_per_pixel: u8,
    width: u32,
    height: u32,
    planes: u8,
    bytes_per_line: usize,
    layout: PcxLayout,
    palette16: [u8; PCX_HEADER_PALETTE_BYTES],
    pixels: u64,
}

/// True when the prefix starts with the ZSoft PCX manufacturer byte.
pub(crate) fn looks_like_pcx(prefix: &[u8]) -> bool {
    prefix.first() == Some(&PCX_MANUFACTURER)
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn parse_pcx_header(bytes: &[u8]) -> Result<PcxHeader, CodecError> {
    if bytes.len() > MAX_PCX_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PCX input exceeds the {MAX_PCX_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < PCX_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated PCX header (need {PCX_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    if bytes[0] != PCX_MANUFACTURER {
        return Err(decode_error(format!(
            "not a PCX stream (manufacturer byte 0x{:02X}, expected 0x0A)",
            bytes[0]
        )));
    }
    let version = bytes[1];
    if !matches!(version, 0 | 2 | 3 | 4 | 5) {
        return Err(decode_error(format!(
            "unsupported/invalid PCX version {version}; expected 0, 2, 3, 4, or 5"
        )));
    }
    let encoding = bytes[2];
    if encoding != PCX_ENCODING_RAW && encoding != PCX_ENCODING_RLE {
        return Err(decode_error(format!(
            "invalid PCX encoding {encoding}; expected 0 (raw) or 1 (RLE)"
        )));
    }
    let bits_per_pixel = bytes[3];
    if bits_per_pixel == 0 {
        return Err(decode_error("PCX bits_per_pixel must be positive"));
    }
    if bits_per_pixel > 8 {
        return Err(CodecError::Unsupported(format!(
            "PCX bits_per_pixel {bits_per_pixel} exceeds the supported 1/2/4/8-bit range"
        )));
    }
    if !matches!(bits_per_pixel, 1 | 2 | 4 | 8) {
        return Err(decode_error(format!(
            "invalid PCX bits_per_pixel {bits_per_pixel}; expected 1, 2, 4, or 8"
        )));
    }
    let xmin = u16::from_le_bytes([bytes[4], bytes[5]]);
    let ymin = u16::from_le_bytes([bytes[6], bytes[7]]);
    let xmax = u16::from_le_bytes([bytes[8], bytes[9]]);
    let ymax = u16::from_le_bytes([bytes[10], bytes[11]]);
    if xmax < xmin {
        return Err(decode_error(format!(
            "invalid PCX x bounds: xmax {xmax} is less than xmin {xmin}"
        )));
    }
    if ymax < ymin {
        return Err(decode_error(format!(
            "invalid PCX y bounds: ymax {ymax} is less than ymin {ymin}"
        )));
    }
    let width = u32::from(xmax - xmin) + 1;
    let height = u32::from(ymax - ymin) + 1;
    if width > MAX_PCX_DIMENSION || height > MAX_PCX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "PCX dimensions {width}x{height} exceed the {MAX_PCX_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("PCX pixel count overflows".to_string()))?;
    if pixels > MAX_PCX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PCX dimensions {width}x{height} exceed the {MAX_PCX_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PCX RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_PCX_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PCX RGBA output exceeds the {MAX_PCX_OUTPUT_BYTES}-byte limit"
        )));
    }
    let planes = bytes[65];
    if planes == 0 {
        return Err(decode_error("PCX planes must be at least 1"));
    }
    if planes > 4 {
        return Err(CodecError::Unsupported(format!(
            "PCX planes {planes} exceeds the supported 1..=4 range"
        )));
    }
    let bytes_per_line = usize::from(u16::from_le_bytes([bytes[66], bytes[67]]));
    if bytes_per_line == 0 {
        return Err(decode_error("PCX bytes_per_line must be positive"));
    }
    let required_bytes_per_line =
        ((u64::from(width) * u64::from(bits_per_pixel) + 7) / 8) as usize;
    if bytes_per_line < required_bytes_per_line {
        return Err(decode_error(format!(
            "PCX bytes_per_line {bytes_per_line} is smaller than the required {required_bytes_per_line} for width {width} at {bits_per_pixel} bits_per_pixel"
        )));
    }
    let layout = match (bits_per_pixel, planes) {
        (1, 1..=4) | (2, 1 | 2) | (4, 1) => PcxLayout::Indexed16,
        (8, 1) => PcxLayout::Indexed256,
        (8, 3) => PcxLayout::Rgb24,
        (8, 4) => PcxLayout::Rgba32,
        (8, 2) => {
            return Err(CodecError::Unsupported(
                "PCX 8-bit 2-plane layout is not supported (supported: 1-plane indexed, 3-plane RGB, 4-plane RGBA)"
                    .to_string(),
            ));
        }
        (1..=4, _) => {
            return Err(CodecError::Unsupported(format!(
                "PCX {bits_per_pixel}-bit {planes}-plane indexed layout exceeds the 16-color header palette (more than 4 index bits)"
            )));
        }
        _ => {
            return Err(decode_error(format!(
                "unsupported PCX layout {bits_per_pixel}-bit {planes}-plane"
            )));
        }
    };
    let working_bytes = (bytes_per_line as u64)
        .checked_mul(u64::from(planes))
        .and_then(|value| value.checked_mul(u64::from(height)))
        .ok_or_else(|| CodecError::Unsupported("PCX scanline size overflows".to_string()))?;
    if working_bytes > MAX_PCX_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PCX decoded scanline data exceeds the {MAX_PCX_WORKING_BYTES}-byte working limit"
        )));
    }
    let mut palette16 = [0u8; PCX_HEADER_PALETTE_BYTES];
    palette16.copy_from_slice(&bytes[PCX_HEADER_PALETTE_OFFSET..PCX_HEADER_PALETTE_OFFSET + PCX_HEADER_PALETTE_BYTES]);
    Ok(PcxHeader {
        encoding,
        bits_per_pixel,
        width,
        height,
        planes,
        bytes_per_line,
        layout,
        palette16,
        pixels,
    })
}

fn decode_plane_row(
    bytes: &[u8],
    position: &mut usize,
    encoding: u8,
    bytes_per_line: usize,
    output: &mut [u8],
) -> Result<(), CodecError> {
    if encoding == PCX_ENCODING_RAW {
        let end = position
            .checked_add(bytes_per_line)
            .ok_or_else(|| decode_error("PCX raw scanline offset overflows"))?;
        if end > bytes.len() {
            return Err(decode_error("truncated PCX raw scanline data"));
        }
        output.copy_from_slice(&bytes[*position..end]);
        *position = end;
        return Ok(());
    }
    let mut filled = 0usize;
    while filled < bytes_per_line {
        let control = *bytes
            .get(*position)
            .ok_or_else(|| decode_error("truncated PCX RLE scanline data"))?;
        *position += 1;
        if control & PCX_RLE_MARKER == PCX_RLE_MARKER {
            let count = usize::from(control & PCX_RLE_COUNT_MASK);
            if count == 0 {
                return Err(decode_error(
                    "PCX RLE control byte 0xC0 has an invalid zero repeat count",
                ));
            }
            let value = *bytes
                .get(*position)
                .ok_or_else(|| decode_error("truncated PCX RLE run value"))?;
            *position += 1;
            let remaining = bytes_per_line - filled;
            if count > remaining {
                return Err(decode_error(format!(
                    "PCX RLE run of {count} byte(s) overruns the plane row ({remaining} byte(s) remaining of {bytes_per_line})"
                )));
            }
            output[filled..filled + count].fill(value);
            filled += count;
        } else {
            output[filled] = control;
            filled += 1;
        }
    }
    Ok(())
}

fn build_palette16_rgba(palette: &[u8; PCX_HEADER_PALETTE_BYTES]) -> [[u8; 4]; 16] {
    let mut colors = [[0u8; 4]; 16];
    for (index, color) in colors.iter_mut().enumerate() {
        let offset = index * 3;
        *color = [
            palette[offset],
            palette[offset + 1],
            palette[offset + 2],
            255,
        ];
    }
    colors
}

fn decode_indexed16_row(
    row_planes: &[Vec<u8>],
    bits_per_pixel: u8,
    width: usize,
    palette: &[[u8; 4]; 16],
    row_rgba: &mut [u8],
) {
    match bits_per_pixel {
        1 => {
            for x in 0..width {
                let byte_index = x >> 3;
                let shift = 7 - (x & 7);
                let mut index = 0u8;
                for (plane_number, plane) in row_planes.iter().enumerate() {
                    index |= ((plane[byte_index] >> shift) & 1) << plane_number;
                }
                let offset = x * 4;
                row_rgba[offset..offset + 4].copy_from_slice(&palette[usize::from(index)]);
            }
        }
        2 => {
            for x in 0..width {
                let byte_index = x >> 2;
                let shift = (3 - (x & 3)) * 2;
                let mut index = 0u8;
                for (plane_number, plane) in row_planes.iter().enumerate() {
                    index |= ((plane[byte_index] >> shift) & 3) << (plane_number * 2);
                }
                let offset = x * 4;
                row_rgba[offset..offset + 4].copy_from_slice(&palette[usize::from(index)]);
            }
        }
        4 => {
            let Some(plane) = row_planes.first() else {
                return;
            };
            for x in 0..width {
                let shift: usize = if x & 1 == 0 { 4 } else { 0 };
                let index = (plane[x >> 1] >> shift) & 0x0F;
                let offset = x * 4;
                row_rgba[offset..offset + 4].copy_from_slice(&palette[usize::from(index)]);
            }
        }
        _ => {}
    }
}

/// Decode a PCX stream into an RGBA8 frame with straight alpha.
///
/// The 128-byte header is validated and bounded before allocation. Scanlines
/// are decoded per row/plane with strict PCX RLE runs (1..=63 bytes, no run
/// overrun and no cross-plane runs) or raw bytes for encoding 0. 8-bit
/// indexed streams require the exact trailing `0x0C` + 768-byte VGA palette;
/// all other layouts require no trailing bytes. Malformed/truncated/trailing
/// input returns `CodecError::Decode`; unsupported layouts and resource
/// limits return `CodecError::Unsupported`.
pub fn decode_pcx(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_pcx_header(bytes)?;
    let width = header.width as usize;
    let height = header.height as usize;
    let planes = usize::from(header.planes);
    let pixels = usize::try_from(header.pixels)
        .map_err(|_| CodecError::Unsupported("PCX pixel count overflows usize".to_string()))?;
    let output_len = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PCX RGBA output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    let palette16 = build_palette16_rgba(&header.palette16);
    let mut row_planes = vec![vec![0u8; header.bytes_per_line]; planes];
    let mut position = PCX_HEADER_BYTES;
    for y in 0..height {
        for plane in &mut row_planes {
            decode_plane_row(
                bytes,
                &mut position,
                header.encoding,
                header.bytes_per_line,
                plane,
            )?;
        }
        match header.layout {
            PcxLayout::Indexed16 => {
                let row_start = y * width * 4;
                let row_rgba = &mut rgba[row_start..row_start + width * 4];
                decode_indexed16_row(
                    &row_planes,
                    header.bits_per_pixel,
                    width,
                    &palette16,
                    row_rgba,
                );
            }
            PcxLayout::Indexed256 => {
                let row_offset = y * width;
                for x in 0..width {
                    rgba[(row_offset + x) * 4] = row_planes[0][x];
                }
            }
            PcxLayout::Rgb24 => {
                for x in 0..width {
                    let offset = (y * width + x) * 4;
                    rgba[offset] = row_planes[0][x];
                    rgba[offset + 1] = row_planes[1][x];
                    rgba[offset + 2] = row_planes[2][x];
                    rgba[offset + 3] = 255;
                }
            }
            PcxLayout::Rgba32 => {
                for x in 0..width {
                    let offset = (y * width + x) * 4;
                    rgba[offset] = row_planes[0][x];
                    rgba[offset + 1] = row_planes[1][x];
                    rgba[offset + 2] = row_planes[2][x];
                    rgba[offset + 3] = row_planes[3][x];
                }
            }
        }
    }
    if header.layout == PcxLayout::Indexed256 {
        let remaining = bytes
            .get(position..)
            .ok_or_else(|| decode_error("PCX VGA palette offset is past end of input"))?;
        if remaining.len() < PCX_VGA_PALETTE_BYTES {
            return Err(decode_error(format!(
                "truncated PCX 256-color VGA palette: expected {PCX_VGA_PALETTE_BYTES} bytes, got {}",
                remaining.len()
            )));
        }
        if remaining.len() > PCX_VGA_PALETTE_BYTES {
            return Err(decode_error(format!(
                "PCX has {} trailing byte(s) after the {PCX_VGA_PALETTE_BYTES}-byte VGA palette",
                remaining.len() - PCX_VGA_PALETTE_BYTES
            )));
        }
        if remaining[0] != PCX_VGA_PALETTE_MARKER {
            return Err(decode_error(format!(
                "invalid PCX VGA palette marker 0x{:02X}, expected 0x0C",
                remaining[0]
            )));
        }
        let palette = &remaining[1..PCX_VGA_PALETTE_BYTES];
        for pixel in rgba.chunks_exact_mut(4) {
            let palette_offset = usize::from(pixel[0]) * 3;
            pixel[0] = palette[palette_offset];
            pixel[1] = palette[palette_offset + 1];
            pixel[2] = palette[palette_offset + 2];
            pixel[3] = 255;
        }
    } else if position < bytes.len() {
        return Err(decode_error(format!(
            "PCX has {} trailing byte(s) after image data",
            bytes.len() - position
        )));
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn push_pcx_bytes(bytes: &mut Vec<u8>, extra: &[u8]) -> Result<(), CodecError> {
    let new_len = bytes
        .len()
        .checked_add(extra.len())
        .ok_or_else(|| CodecError::Unsupported("PCX output size overflows".to_string()))?;
    if new_len > MAX_PCX_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PCX output exceeds the {MAX_PCX_OUTPUT_BYTES}-byte limit"
        )));
    }
    bytes.extend_from_slice(extra);
    Ok(())
}

#[inline]
fn push_pcx_byte(bytes: &mut Vec<u8>, byte: u8) -> Result<(), CodecError> {
    if bytes.len() >= MAX_PCX_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PCX output exceeds the {MAX_PCX_OUTPUT_BYTES}-byte limit"
        )));
    }
    bytes.push(byte);
    Ok(())
}

fn encode_pcx_scanline(bytes: &mut Vec<u8>, line: &[u8]) -> Result<(), CodecError> {
    let mut index = 0usize;
    while index < line.len() {
        let value = line[index];
        let mut run = 1usize;
        while run < PCX_MAX_RLE_RUN
            && index + run < line.len()
            && line[index + run] == value
        {
            run += 1;
        }
        if run > 1 || value >= PCX_RLE_MARKER {
            push_pcx_byte(bytes, PCX_RLE_MARKER | (run as u8))?;
            push_pcx_byte(bytes, value)?;
        } else {
            push_pcx_byte(bytes, value)?;
        }
        index += run;
    }
    Ok(())
}

/// Encode an RGBA8 frame as a deterministic 24-bit RGB PCX (version 5, RLE).
///
/// Alpha is dropped to opaque 255. `bytes_per_line` is rounded up to an even
/// number with zero padding on odd widths; each plane row is RLE-encoded with
/// `0xC0` markers for runs and bytes >= `0xC0`. Dimensions and output size are
/// bounded to 16,384 per side, 64 Mi pixels, and 256 MiB; oversized frames
/// return `CodecError::Unsupported`.
pub fn encode_pcx(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "PCX dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_PCX_DIMENSION || height > MAX_PCX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "PCX dimensions exceed the {MAX_PCX_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("PCX pixel count overflows".to_string()))?;
    if pixels > MAX_PCX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PCX dimensions exceed the {MAX_PCX_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("PCX RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_PCX_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PCX RGBA input exceeds the {MAX_PCX_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "PCX frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("PCX width overflows usize".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("PCX height overflows usize".to_string()))?;
    let bytes_per_line = (width_usize + 1) & !1;
    let xmax = u16::try_from(width - 1)
        .map_err(|_| CodecError::Unsupported("PCX width exceeds u16 bounds".to_string()))?;
    let ymax = u16::try_from(height - 1)
        .map_err(|_| CodecError::Unsupported("PCX height exceeds u16 bounds".to_string()))?;
    let bytes_per_line_u16 = u16::try_from(bytes_per_line)
        .map_err(|_| CodecError::Unsupported("PCX bytes_per_line exceeds u16 bounds".to_string()))?;
    let mut header = [0u8; PCX_HEADER_BYTES];
    header[0] = PCX_MANUFACTURER;
    header[1] = 5;
    header[2] = PCX_ENCODING_RLE;
    header[3] = 8;
    header[4..6].copy_from_slice(&0u16.to_le_bytes());
    header[6..8].copy_from_slice(&0u16.to_le_bytes());
    header[8..10].copy_from_slice(&xmax.to_le_bytes());
    header[10..12].copy_from_slice(&ymax.to_le_bytes());
    header[12..14].copy_from_slice(&72u16.to_le_bytes());
    header[14..16].copy_from_slice(&72u16.to_le_bytes());
    header[65] = 3;
    header[66..68].copy_from_slice(&bytes_per_line_u16.to_le_bytes());
    header[68..70].copy_from_slice(&1u16.to_le_bytes());
    let worst_case_output = bytes_per_line
        .checked_mul(2)
        .and_then(|line| line.checked_mul(3))
        .and_then(|rows| rows.checked_mul(height_usize))
        .and_then(|body| body.checked_add(PCX_HEADER_BYTES))
        .unwrap_or(usize::MAX)
        .min(MAX_PCX_OUTPUT_BYTES);
    let mut bytes = Vec::with_capacity(worst_case_output);
    push_pcx_bytes(&mut bytes, &header)?;
    let mut line = vec![0u8; bytes_per_line];
    for y in 0..height_usize {
        for plane in 0..3usize {
            for x in 0..width_usize {
                line[x] = rgba[(y * width_usize + x) * 4 + plane];
            }
            if width_usize < bytes_per_line {
                line[width_usize..].fill(0);
            }
            encode_pcx_scanline(&mut bytes, &line)?;
        }
    }
    Ok(bytes)
}

/// Probe a PCX stream without allocating its pixels.
pub(crate) fn probe_pcx(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_pcx_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Pcx);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("pcx".to_string());
    info.image_bits_per_channel = Some(header.bits_per_pixel);
    info.image_channels = Some(header.layout.channels());
    info.image_color_type = Some(header.layout.color_type().to_string());
    info.image_compression = Some(
        if header.encoding == PCX_ENCODING_RLE {
            "rle"
        } else {
            "raw"
        }
        .to_string(),
    );
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_sample(plane: &[u8], bits_per_pixel: u8, x: usize) -> u8 {
        let bit_offset = x * usize::from(bits_per_pixel);
        let byte_index = bit_offset / 8;
        let shift = 8 - usize::from(bits_per_pixel) - (bit_offset % 8);
        let mask = (1u8 << bits_per_pixel) - 1;
        (plane[byte_index] >> shift) & mask
    }

    #[test]
    fn indexed16_row_matches_reference_bit_extraction() {
        let mut palette16 = [0u8; PCX_HEADER_PALETTE_BYTES];
        for (index, byte) in palette16.iter_mut().enumerate() {
            *byte = (index * 5 + 3) as u8;
        }
        let palette_rgba = build_palette16_rgba(&palette16);
        let width = 19usize;
        for (bits_per_pixel, planes) in
            [(1u8, 1usize), (1, 2), (1, 3), (1, 4), (2, 1), (2, 2), (4, 1)]
        {
            let required = (width * usize::from(bits_per_pixel) + 7) / 8;
            let bytes_per_line = required + 1;
            let row_planes: Vec<Vec<u8>> = (0..planes)
                .map(|plane| {
                    (0..bytes_per_line)
                        .map(|byte| {
                            (byte * 37 + plane * 71 + usize::from(bits_per_pixel) * 13) as u8
                        })
                        .collect()
                })
                .collect();
            let mut actual = vec![0u8; width * 4];
            decode_indexed16_row(
                &row_planes,
                bits_per_pixel,
                width,
                &palette_rgba,
                &mut actual,
            );
            for x in 0..width {
                let mut index = 0u8;
                for (plane_number, plane) in row_planes.iter().enumerate() {
                    let sample = reference_sample(plane, bits_per_pixel, x);
                    index |= sample << (plane_number * usize::from(bits_per_pixel));
                }
                let offset = x * 4;
                assert_eq!(
                    &actual[offset..offset + 4],
                    &palette_rgba[usize::from(index)][..],
                    "bpp {bits_per_pixel} planes {planes} x {x}"
                );
            }
        }
    }

    #[test]
    fn encoder_pre_reserve_preserves_deterministic_output() {
        let mut rgba = Vec::new();
        for y in 0..2u32 {
            for x in 0..3u32 {
                rgba.extend_from_slice(&[(x * 80) as u8, (y * 120 + 40) as u8, 200, 255]);
            }
        }
        let frame = Frame::new(3, 2, rgba).expect("valid frame");
        let first = encode_pcx(&frame).expect("encode PCX");
        let second = encode_pcx(&frame).expect("encode PCX again");
        assert_eq!(first, second);
        assert!(first.len() <= MAX_PCX_OUTPUT_BYTES);
        assert_eq!(first[0], PCX_MANUFACTURER);
        let decoded = decode_pcx(&first).expect("decode PCX");
        assert_eq!(decoded.rgba(), frame.rgba());
    }
}
