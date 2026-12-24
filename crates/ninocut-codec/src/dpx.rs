//! Native DPX (Digital Picture Exchange, .dpx) still-image decoder and
//! encoder.
//!
//! Decoding accepts big-endian (`SDPX`) and little-endian (`XPDS`) DPX
//! streams bounded to 16,384 pixels per side, 64 Mi pixels, 256 MiB
//! input/output, and 256 MiB image data. The 768-byte file information
//! header and the fixed 640-byte image information header at byte offset 768
//! are parsed using the magic-selected endianness. `generic_size` must cover
//! the file and image headers (>= 1408 bytes); `generic_size`,
//! `industry_size`, and `user_size` are bounds-checked within the input, and
//! the file-level offset to image data must be at least their sum and within
//! the input. Version `V1.0` and `V2.0` (first four version bytes; trailing
//! version padding ignored) are accepted. File name, creation time, creator,
//! project, copyright, encryption key validation (0 or 0xFFFFFFFF accepted),
//! ditto key, file size, reserved fields, transfer characteristic,
//! colorimetric specification, data sign, and reference low/high fields are
//! ignored without assuming UTF-8 or validating floating-point values.
//! Encrypted files (any other encryption key) return
//! `CodecError::Unsupported`.
//!
//! Only single-element images (`number_elements == 1`), orientation 0
//! (left-to-right, top-to-bottom), uncompressed data (`encoding == 0`), and
//! these image element descriptors are supported:
//! - `6` Luminance (Luma): one component expanded to opaque gray RGB.
//! - `50` RGB: three components, opaque alpha 255.
//! - `51` RGBA: four components in R, G, B, A order, straight alpha.
//! - `52` ABGR: four components in A, B, G, R order mapped to straight RGBA.
//!
//! Bit sizes 8, 10, and 16 are supported. Sample data uses the header
//! endianness for 16-bit samples and 32-bit 10-bit words. 8-bit data uses
//! packing 0 (contiguous row bytes: `width * components`). 16-bit data uses
//! packing 0 (contiguous row samples: `width * components * 2` bytes). 10-bit
//! data supports:
//! - packing 0 (packed): samples are packed 10 bits each, least-significant
//!   bit first, into 32-bit words; a sample may span two words; each row
//!   restarts on a 32-bit word boundary and unused trailing bits are ignored.
//! - packing 1 (filled Method A): three 10-bit samples per 32-bit word at bit
//!   positions 31..22, 21..12, and 11..2; bits 1..0 are ignored padding.
//! - packing 2 (filled Method B): three 10-bit samples per 32-bit word at bit
//!   positions 29..20, 19..10, and 9..0; bits 31..30 are ignored padding.
//!
//! 10-bit samples are masked to 10 bits and scaled to 8 bits by
//! `(value * 255 + 511) / 1023`; 16-bit samples are scaled by
//! `(value * 255 + 32767) / 65535` (round-to-nearest). 8-bit samples are
//! copied unchanged. Alpha is straight (not premultiplied); missing or
//! single-channel alpha is opaque 255. Output is always straight-alpha RGBA8.
//!
//! Element 0's `data_offset` must be 0, 0xFFFFFFFF (unspecified), or equal to
//! the file-level image data offset; image data starts at the file-level
//! offset. `end_of_line_padding` bytes after every row and
//! `end_of_image_padding` bytes after the last row are validated as part of
//! the exact input span and ignored (0xFFFFFFFF is treated as 0/no padding).
//! Truncated input, overrunning header bounds, offset mismatches, trailing
//! bytes beyond the declared padding, invalid orientation/number of
//! elements, and malformed fields return `CodecError::Decode`; multi-element
//! images, unsupported orientation/descriptor/bit size/packing/encoding,
//! encrypted files, and resource limits return `CodecError::Unsupported`.
//!
//! Encoding writes a deterministic big-endian (`SDPX`) V2.0 single-element
//! image at image offset 2048 (0x800), with generic header size 1664 (0x680),
//! industry header size 384 (0x180), user data size 0, ditto key 1, encryption
//! key 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, and a
//! 10-bit RGB descriptor (packing 1 = filled Method A, encoding 0 raw,
//! orientation 0, data offset 2048). Each RGBA8 pixel is scaled to 10-bit
//! R/G/B with `(value * 1023 + 127) / 255` and packed as
//! `(R << 22) | (G << 12) | (B << 2)` in one big-endian 32-bit word (bits
//! 1..0 zero). Alpha is discarded to opaque 255. Encoded 8-bit inputs
//! roundtrip exactly through decode.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported DPX side length in pixels.
pub const MAX_DPX_DIMENSION: u32 = 16_384;
/// Maximum supported DPX pixel count.
pub const MAX_DPX_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted DPX input size in bytes.
pub const MAX_DPX_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced DPX output size in bytes.
pub const MAX_DPX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded DPX image data in bytes.
pub const MAX_DPX_WORKING_BYTES: u64 = 256 * 1024 * 1024;

const DPX_FILE_HEADER_BYTES: usize = 768;
const DPX_IMAGE_HEADER_BYTES: usize = 640;
const DPX_IMAGE_HEADER_OFFSET: usize = DPX_FILE_HEADER_BYTES;
const DPX_HEADER_MIN_GENERIC: u32 = (DPX_FILE_HEADER_BYTES + DPX_IMAGE_HEADER_BYTES) as u32;
const DPX_ELEMENT_DESCRIPTOR_BYTES: usize = 72;
const DPX_FIRST_DESCRIPTOR_OFFSET: usize = DPX_IMAGE_HEADER_OFFSET + 12;

const DPX_ENCODE_IMAGE_OFFSET: u32 = 2048;
const DPX_ENCODE_GENERIC_SIZE: u32 = 1664;
const DPX_ENCODE_INDUSTRY_SIZE: u32 = 384;
const DPX_VERSION_V1: &[u8; 4] = b"V1.0";
const DPX_VERSION_V2: &[u8; 4] = b"V2.0";
const DPX_ENCODE_VERSION: &[u8; 8] = b"V2.0\0\0\0\0";

const DPX_ENCRYPTION_NONE: u32 = 0xFFFF_FFFF;

const DPX_DESCRIPTOR_LUMA: u8 = 6;
const DPX_DESCRIPTOR_RGB: u8 = 50;
const DPX_DESCRIPTOR_RGBA: u8 = 51;
const DPX_DESCRIPTOR_ABGR: u8 = 52;

const DPX_PACKING_PACKED: u16 = 0;
const DPX_PACKING_FILLED_A: u16 = 1;
const DPX_PACKING_FILLED_B: u16 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DpxLayout {
    Luma,
    Rgb,
    Rgba,
    Abgr,
}

impl DpxLayout {
    fn from_descriptor(descriptor: u8) -> Result<Self, CodecError> {
        match descriptor {
            DPX_DESCRIPTOR_LUMA => Ok(Self::Luma),
            DPX_DESCRIPTOR_RGB => Ok(Self::Rgb),
            DPX_DESCRIPTOR_RGBA => Ok(Self::Rgba),
            DPX_DESCRIPTOR_ABGR => Ok(Self::Abgr),
            other => Err(CodecError::Unsupported(format!(
                "DPX image element descriptor {other} is not supported (supported: Luma 6, RGB 50, RGBA 51, ABGR 52)"
            ))),
        }
    }

    const fn components(self) -> usize {
        match self {
            Self::Luma => 1,
            Self::Rgb => 3,
            Self::Rgba | Self::Abgr => 4,
        }
    }

    const fn channels(self) -> u8 {
        self.components() as u8
    }

    const fn color_type(self) -> &'static str {
        match self {
            Self::Luma => "grayscale",
            Self::Rgb => "rgb",
            Self::Rgba | Self::Abgr => "rgba",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum DpxRowLayout {
    Bits8,
    Bits16,
    Bits10FilledA,
    Bits10FilledB,
    Bits10Packed,
}

#[derive(Clone, Copy, Debug)]
struct DpxHeader {
    big_endian: bool,
    width: u32,
    height: u32,
    bits: u8,
    layout: DpxLayout,
    row_layout: DpxRowLayout,
    row_bytes: usize,
    row_stride: usize,
    data_start: usize,
    output_bytes: usize,
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn read_u16_endian(bytes: &[u8], big_endian: bool) -> u16 {
    if big_endian {
        u16::from_be_bytes([bytes[0], bytes[1]])
    } else {
        u16::from_le_bytes([bytes[0], bytes[1]])
    }
}

fn read_u32_endian(bytes: &[u8], big_endian: bool) -> u32 {
    if big_endian {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
}

fn scale_u10(value: u32) -> u8 {
    let value = value & 0x3FF;
    ((value * 255 + 511) / 1023) as u8
}

fn scale_u16(value: u16) -> u8 {
    ((u32::from(value) * 255 + 32_767) / 65_535) as u8
}

fn encode_u8_to_u10(value: u8) -> u32 {
    (u32::from(value) * 1023 + 127) / 255
}

fn read_packed_10_sample(row: &[u8], sample: usize, big_endian: bool) -> Result<u32, CodecError> {
    let bit_offset = sample
        .checked_mul(10)
        .ok_or_else(|| decode_error("DPX packed 10-bit bit offset overflows"))?;
    let word_index = bit_offset / 32;
    let bit_in_word = bit_offset % 32;
    let word_offset = word_index
        .checked_mul(4)
        .ok_or_else(|| decode_error("DPX packed 10-bit word offset overflows"))?;
    let word_bytes = row
        .get(word_offset..word_offset + 4)
        .ok_or_else(|| decode_error("DPX packed 10-bit word is truncated"))?;
    let first = read_u32_endian(word_bytes, big_endian);
    if bit_in_word <= 22 {
        return Ok((first >> bit_in_word) & 0x3FF);
    }
    let low_bits = 32 - bit_in_word;
    let next_offset = word_offset
        .checked_add(4)
        .ok_or_else(|| decode_error("DPX packed 10-bit next word offset overflows"))?;
    let next_bytes = row
        .get(next_offset..next_offset + 4)
        .ok_or_else(|| decode_error("DPX packed 10-bit spanning word is truncated"))?;
    let second = read_u32_endian(next_bytes, big_endian);
    let high_bits = 10 - low_bits;
    let low = first >> bit_in_word;
    let high = second & ((1u32 << high_bits) - 1);
    Ok((low | (high << low_bits)) & 0x3FF)
}

/// True when the prefix starts with the DPX big-endian (`SDPX`) or
/// little-endian (`XPDS`) magic.
pub(crate) fn looks_like_dpx(prefix: &[u8]) -> bool {
    prefix.starts_with(b"SDPX") || prefix.starts_with(b"XPDS")
}

fn parse_dpx_header(bytes: &[u8]) -> Result<DpxHeader, CodecError> {
    if bytes.len() > MAX_DPX_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DPX input exceeds the {MAX_DPX_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 4 {
        return Err(decode_error(format!(
            "truncated DPX magic (need 4 bytes, got {})",
            bytes.len()
        )));
    }
    let big_endian = if &bytes[0..4] == b"SDPX" {
        true
    } else if &bytes[0..4] == b"XPDS" {
        false
    } else {
        return Err(decode_error(
            "missing DPX magic; expected big-endian SDPX or little-endian XPDS",
        ));
    };
    if bytes.len() < DPX_FILE_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated DPX file header (need {DPX_FILE_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    let version = &bytes[8..16];
    if &version[0..4] != &DPX_VERSION_V1[..] && &version[0..4] != &DPX_VERSION_V2[..] {
        return Err(CodecError::Unsupported(format!(
            "DPX header version bytes {:02X?} are not supported (expected V1.0 or V2.0)",
            version
        )));
    }
    let image_offset_field = read_u32_endian(&bytes[4..8], big_endian);
    let generic_size = read_u32_endian(&bytes[24..28], big_endian);
    let industry_size = read_u32_endian(&bytes[28..32], big_endian);
    let user_size = read_u32_endian(&bytes[32..36], big_endian);
    let encryption_key = read_u32_endian(&bytes[660..664], big_endian);
    if encryption_key != 0 && encryption_key != DPX_ENCRYPTION_NONE {
        return Err(CodecError::Unsupported(format!(
            "encrypted DPX files (encryption key 0x{encryption_key:08X}) are not supported"
        )));
    }
    if generic_size < DPX_HEADER_MIN_GENERIC {
        return Err(decode_error(format!(
            "DPX generic header size {generic_size} is smaller than the {DPX_HEADER_MIN_GENERIC}-byte file+image header minimum"
        )));
    }
    let header_end = u64::from(generic_size)
        .checked_add(u64::from(industry_size))
        .and_then(|value| value.checked_add(u64::from(user_size)))
        .ok_or_else(|| decode_error("DPX header size sum overflows"))?;
    if header_end > bytes.len() as u64 {
        return Err(decode_error(format!(
            "DPX header sizes (generic {generic_size} + industry {industry_size} + user {user_size} = {header_end}) exceed the {}-byte input",
            bytes.len()
        )));
    }
    let image_offset = u64::from(image_offset_field);
    if image_offset < header_end {
        return Err(decode_error(format!(
            "DPX offset to image data {image_offset} precedes the end of headers {header_end}"
        )));
    }
    if image_offset > bytes.len() as u64 {
        return Err(decode_error(format!(
            "DPX offset to image data {image_offset} exceeds the {}-byte input",
            bytes.len()
        )));
    }
    let minimum_image_header_end = DPX_IMAGE_HEADER_OFFSET
        .checked_add(DPX_IMAGE_HEADER_BYTES)
        .ok_or_else(|| decode_error("DPX image header offset overflows"))?;
    if bytes.len() < minimum_image_header_end {
        return Err(decode_error(format!(
            "truncated DPX image header (need {minimum_image_header_end} bytes, got {})",
            bytes.len()
        )));
    }

    let orientation = read_u16_endian(&bytes[768..770], big_endian);
    if orientation != 0 {
        if orientation <= 7 {
            return Err(CodecError::Unsupported(format!(
                "DPX image orientation {orientation} is not supported (only orientation 0 left-to-right top-to-bottom)"
            )));
        }
        return Err(decode_error(format!(
            "invalid DPX image orientation {orientation} (expected 0..=7)"
        )));
    }
    let number_elements = read_u16_endian(&bytes[770..772], big_endian);
    if number_elements == 0 {
        return Err(decode_error("DPX number of elements must be at least 1"));
    }
    if number_elements != 1 {
        return Err(CodecError::Unsupported(format!(
            "DPX multi-element images ({number_elements} elements) are not supported (only single-element)"
        )));
    }
    let width = read_u32_endian(&bytes[772..776], big_endian);
    let height = read_u32_endian(&bytes[776..780], big_endian);
    if width == 0 || height == 0 {
        return Err(decode_error(format!(
            "DPX dimensions must be positive, got {width}x{height}"
        )));
    }
    if width > MAX_DPX_DIMENSION || height > MAX_DPX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "DPX dimensions {width}x{height} exceed the {MAX_DPX_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("DPX pixel count overflows".to_string()))?;
    if pixels > MAX_DPX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "DPX dimensions {width}x{height} exceed the {MAX_DPX_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("DPX RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_DPX_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "DPX RGBA output exceeds the {MAX_DPX_OUTPUT_BYTES}-byte limit"
        )));
    }

    let descriptor_offset = DPX_FIRST_DESCRIPTOR_OFFSET;
    let descriptor_end = descriptor_offset + DPX_ELEMENT_DESCRIPTOR_BYTES;
    if descriptor_end > bytes.len() {
        return Err(decode_error("truncated DPX image element descriptor"));
    }
    let descriptor = &bytes[descriptor_offset..descriptor_end];
    let layout = DpxLayout::from_descriptor(descriptor[20])?;
    let bit_size = descriptor[23];
    if !matches!(bit_size, 8 | 10 | 16) {
        return Err(CodecError::Unsupported(format!(
            "DPX bit size {bit_size} is not supported (supported: 8, 10, 16)"
        )));
    }
    let packing = read_u16_endian(&descriptor[24..26], big_endian);
    if packing > DPX_PACKING_FILLED_B {
        return Err(CodecError::Unsupported(format!(
            "DPX packing {packing} is not supported (supported: 0 packed, 1 filled method A, 2 filled method B)"
        )));
    }
    if bit_size != 10 && packing != DPX_PACKING_PACKED {
        return Err(CodecError::Unsupported(format!(
            "DPX {bit_size}-bit packing {packing} is not supported (only packing 0 packed is supported for 8/16-bit)"
        )));
    }
    let encoding = read_u16_endian(&descriptor[26..28], big_endian);
    if encoding != 0 {
        if encoding == 1 {
            return Err(CodecError::Unsupported(
                "DPX RLE encoding (encoding 1) is not supported".to_string(),
            ));
        }
        return Err(CodecError::Unsupported(format!(
            "DPX encoding {encoding} is not supported (only encoding 0 raw)"
        )));
    }
    let element_data_offset = read_u32_endian(&descriptor[28..32], big_endian);
    if element_data_offset != 0
        && element_data_offset != DPX_ENCRYPTION_NONE
        && element_data_offset != image_offset_field
    {
        return Err(decode_error(format!(
            "DPX element data offset {element_data_offset} does not match file image data offset {image_offset_field}"
        )));
    }
    let end_of_line_padding_field = read_u32_endian(&descriptor[32..36], big_endian);
    let end_of_image_padding_field = read_u32_endian(&descriptor[36..40], big_endian);
    let end_of_line_padding = if end_of_line_padding_field == DPX_ENCRYPTION_NONE {
        0u64
    } else {
        u64::from(end_of_line_padding_field)
    };
    let end_of_image_padding = if end_of_image_padding_field == DPX_ENCRYPTION_NONE {
        0u64
    } else {
        u64::from(end_of_image_padding_field)
    };

    let components = layout.components() as u64;
    let width64 = u64::from(width);
    let height64 = u64::from(height);
    let samples_per_row = width64
        .checked_mul(components)
        .ok_or_else(|| CodecError::Unsupported("DPX component count overflows".to_string()))?;
    let (row_layout, row_payload_bytes) = match (bit_size, packing) {
        (8, _) => (DpxRowLayout::Bits8, samples_per_row),
        (16, _) => (
            DpxRowLayout::Bits16,
            samples_per_row
                .checked_mul(2)
                .ok_or_else(|| CodecError::Unsupported("DPX 16-bit row size overflows".to_string()))?,
        ),
        (10, DPX_PACKING_PACKED) => {
            let row_bits = samples_per_row
                .checked_mul(10)
                .ok_or_else(|| CodecError::Unsupported("DPX 10-bit row size overflows".to_string()))?;
            let row_words = row_bits
                .checked_add(31)
                .ok_or_else(|| CodecError::Unsupported("DPX 10-bit row size overflows".to_string()))?
                / 32;
            (
                DpxRowLayout::Bits10Packed,
                row_words
                    .checked_mul(4)
                    .ok_or_else(|| CodecError::Unsupported("DPX 10-bit row size overflows".to_string()))?,
            )
        }
        (10, DPX_PACKING_FILLED_A) | (10, DPX_PACKING_FILLED_B) => {
            let row_words = samples_per_row
                .checked_add(2)
                .ok_or_else(|| CodecError::Unsupported("DPX 10-bit row size overflows".to_string()))?
                / 3;
            let row_layout = if packing == DPX_PACKING_FILLED_A {
                DpxRowLayout::Bits10FilledA
            } else {
                DpxRowLayout::Bits10FilledB
            };
            (
                row_layout,
                row_words
                    .checked_mul(4)
                    .ok_or_else(|| CodecError::Unsupported("DPX 10-bit row size overflows".to_string()))?,
            )
        }
        _ => {
            return Err(CodecError::Unsupported(format!(
                "DPX bit size {bit_size} with packing {packing} is not supported"
            )));
        }
    };
    let row_stride = row_payload_bytes
        .checked_add(end_of_line_padding)
        .ok_or_else(|| CodecError::Unsupported("DPX row stride overflows".to_string()))?;
    let data_bytes = row_stride
        .checked_mul(height64)
        .and_then(|value| value.checked_add(end_of_image_padding))
        .ok_or_else(|| CodecError::Unsupported("DPX image data size overflows".to_string()))?;
    if data_bytes > MAX_DPX_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DPX image data ({data_bytes} bytes) exceeds the {MAX_DPX_WORKING_BYTES}-byte limit"
        )));
    }
    let data_end = image_offset
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Unsupported("DPX image data end overflows".to_string()))?;
    if data_end > bytes.len() as u64 {
        return Err(decode_error(format!(
            "truncated DPX image data: need {data_bytes} byte(s) at offset {image_offset}, got {}",
            bytes.len().saturating_sub(image_offset as usize)
        )));
    }
    if data_end < bytes.len() as u64 {
        return Err(decode_error(format!(
            "trailing {} byte(s) after DPX image data",
            bytes.len() as u64 - data_end
        )));
    }
    let row_payload_bytes_usize = usize::try_from(row_payload_bytes)
        .map_err(|_| CodecError::Unsupported("DPX row size overflows usize".to_string()))?;
    let row_stride_usize = usize::try_from(row_stride)
        .map_err(|_| CodecError::Unsupported("DPX row stride overflows usize".to_string()))?;
    let data_start = usize::try_from(image_offset)
        .map_err(|_| CodecError::Unsupported("DPX image offset overflows usize".to_string()))?;
    let output_bytes_usize = usize::try_from(output_bytes)
        .map_err(|_| CodecError::Unsupported("DPX output size overflows usize".to_string()))?;

    Ok(DpxHeader {
        big_endian,
        width,
        height,
        bits: bit_size,
        layout,
        row_layout,
        row_bytes: row_payload_bytes_usize,
        row_stride: row_stride_usize,
        data_start,
        output_bytes: output_bytes_usize,
    })
}

fn map_pixel(layout: DpxLayout, components: [u8; 4]) -> [u8; 4] {
    match layout {
        DpxLayout::Luma => [components[0], components[0], components[0], 255],
        DpxLayout::Rgb => [components[0], components[1], components[2], 255],
        DpxLayout::Rgba => [components[0], components[1], components[2], components[3]],
        DpxLayout::Abgr => [components[3], components[2], components[1], components[0]],
    }
}

/// Decode a DPX stream to a straight-alpha RGBA8 frame.
///
/// Supported layouts, padding rules, scaling, ignored metadata, and typed
/// errors are documented in the module documentation. Dimensions and sizes are
/// bounded to 16,384 per side, 64 Mi pixels, and 256 MiB input/output/image
/// data; malformed or truncated input returns `CodecError::Decode`, and
/// unsupported variants or limits return `CodecError::Unsupported`.
pub fn decode_dpx(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_dpx_header(bytes)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(header.output_bytes).map_err(|_| {
        CodecError::Unsupported(format!(
            "unable to allocate {} byte(s) for DPX RGBA output",
            header.output_bytes
        ))
    })?;
    rgba.resize(header.output_bytes, 0);
    let width = usize::try_from(header.width)
        .map_err(|_| CodecError::Unsupported("DPX width overflows usize".to_string()))?;
    let height = usize::try_from(header.height)
        .map_err(|_| CodecError::Unsupported("DPX height overflows usize".to_string()))?;
    let components = header.layout.components();
    for y in 0..height {
        let row_start = header
            .data_start
            .checked_add(
                y.checked_mul(header.row_stride)
                    .ok_or_else(|| decode_error("DPX row offset overflows"))?,
            )
            .ok_or_else(|| decode_error("DPX row offset overflows"))?;
        let row_end = row_start
            .checked_add(header.row_bytes)
            .ok_or_else(|| decode_error("DPX row end overflows"))?;
        let row = bytes
            .get(row_start..row_end)
            .ok_or_else(|| decode_error("DPX image row is truncated"))?;
        for x in 0..width {
            let mut samples = [0u8; 4];
            for (component_index, slot) in samples.iter_mut().take(components).enumerate() {
                let sample_index = x
                    .checked_mul(components)
                    .and_then(|value| value.checked_add(component_index))
                    .ok_or_else(|| decode_error("DPX sample index overflows"))?;
                let value = match header.row_layout {
                    DpxRowLayout::Bits8 => *row.get(sample_index).ok_or_else(|| {
                        decode_error("DPX 8-bit sample is truncated")
                    })?,
                    DpxRowLayout::Bits16 => {
                        let offset = sample_index
                            .checked_mul(2)
                            .ok_or_else(|| decode_error("DPX 16-bit sample offset overflows"))?;
                        let sample_bytes = row.get(offset..offset + 2).ok_or_else(|| {
                            decode_error("DPX 16-bit sample is truncated")
                        })?;
                        scale_u16(read_u16_endian(sample_bytes, header.big_endian))
                    }
                    DpxRowLayout::Bits10FilledA | DpxRowLayout::Bits10FilledB => {
                        let word_index = sample_index / 3;
                        let sample_in_word = sample_index % 3;
                        let offset = word_index
                            .checked_mul(4)
                            .ok_or_else(|| decode_error("DPX 10-bit word offset overflows"))?;
                        let word_bytes = row.get(offset..offset + 4).ok_or_else(|| {
                            decode_error("DPX 10-bit word is truncated")
                        })?;
                        let word = read_u32_endian(word_bytes, header.big_endian);
                        let shift = match (header.row_layout, sample_in_word) {
                            (DpxRowLayout::Bits10FilledA, 0) => 22,
                            (DpxRowLayout::Bits10FilledA, 1) => 12,
                            (DpxRowLayout::Bits10FilledA, _) => 2,
                            (DpxRowLayout::Bits10FilledB, 0) => 20,
                            (DpxRowLayout::Bits10FilledB, 1) => 10,
                            (DpxRowLayout::Bits10FilledB, _) => 0,
                            _ => {
                                return Err(decode_error("invalid DPX 10-bit row layout"));
                            }
                        };
                        scale_u10((word >> shift) & 0x3FF)
                    }
                    DpxRowLayout::Bits10Packed => {
                        let value = read_packed_10_sample(row, sample_index, header.big_endian)?;
                        scale_u10(value)
                    }
                };
                *slot = value;
            }
            let pixel = map_pixel(header.layout, samples);
            let pixel_index = y
                .checked_mul(width)
                .and_then(|value| value.checked_add(x))
                .ok_or_else(|| decode_error("DPX pixel index overflows"))?;
            let pixel_offset = pixel_index
                .checked_mul(4)
                .ok_or_else(|| decode_error("DPX RGBA offset overflows"))?;
            let destination = rgba
                .get_mut(pixel_offset..pixel_offset + 4)
                .ok_or_else(|| decode_error("DPX RGBA output range overflows"))?;
            destination.copy_from_slice(&pixel);
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn put_u16_be(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32_be(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

/// Encode an RGBA8 frame as a deterministic big-endian DPX image.
///
/// Output is `SDPX` big-endian V2.0, image offset 2048, generic header size
/// 1664, industry header size 384, user data size 0, ditto key 1, encryption
/// key 0xFFFFFFFF, orientation 0, single element, 10-bit RGB descriptor
/// (packing 1 filled Method A, encoding 0 raw), zeroed text/reserved fields,
/// and `(R << 22) | (G << 12) | (B << 2)` big-endian words. Alpha is dropped
/// to opaque 255. Dimensions and output size are bounded to 16,384 per side,
/// 64 Mi pixels, and 256 MiB; oversized frames return
/// `CodecError::Unsupported` and invalid frames return
/// `CodecError::InvalidFrame`.
pub fn encode_dpx(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "DPX dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_DPX_DIMENSION || height > MAX_DPX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "DPX dimensions exceed the {MAX_DPX_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("DPX pixel count overflows".to_string()))?;
    if pixels > MAX_DPX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "DPX dimensions exceed the {MAX_DPX_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("DPX RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_DPX_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DPX RGBA input exceeds the {MAX_DPX_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "DPX frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let image_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("DPX image data size overflows".to_string()))?;
    let header_offset = DPX_ENCODE_IMAGE_OFFSET as usize;
    let total_bytes = header_offset
        .checked_add(image_bytes)
        .ok_or_else(|| CodecError::Unsupported("DPX output size overflows".to_string()))?;
    if total_bytes > MAX_DPX_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DPX output exceeds the {MAX_DPX_OUTPUT_BYTES}-byte limit"
        )));
    }
    if image_bytes as u64 > MAX_DPX_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DPX image data exceeds the {MAX_DPX_WORKING_BYTES}-byte limit"
        )));
    }
    let total_u32 = u32::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("DPX output size exceeds u32".to_string()))?;

    let mut bytes = vec![0u8; total_bytes];
    bytes[0..4].copy_from_slice(b"SDPX");
    put_u32_be(&mut bytes, 4, DPX_ENCODE_IMAGE_OFFSET);
    bytes[8..16].copy_from_slice(DPX_ENCODE_VERSION);
    put_u32_be(&mut bytes, 16, total_u32);
    put_u32_be(&mut bytes, 20, 1); // ditto key: new frame
    put_u32_be(&mut bytes, 24, DPX_ENCODE_GENERIC_SIZE);
    put_u32_be(&mut bytes, 28, DPX_ENCODE_INDUSTRY_SIZE);
    put_u32_be(&mut bytes, 32, 0); // user data size
    put_u32_be(&mut bytes, 660, DPX_ENCRYPTION_NONE);

    put_u16_be(&mut bytes, 768, 0); // orientation: left-to-right, top-to-bottom
    put_u16_be(&mut bytes, 770, 1); // number of elements
    put_u32_be(&mut bytes, 772, width);
    put_u32_be(&mut bytes, 776, height);
    let descriptor = 780usize;
    put_u32_be(&mut bytes, descriptor, 0); // data sign unsigned
    put_u32_be(&mut bytes, descriptor + 4, 0); // reference low data
    put_u32_be(&mut bytes, descriptor + 8, 0); // reference low quantity 0.0
    put_u32_be(&mut bytes, descriptor + 12, 1023); // reference high data
    put_u32_be(&mut bytes, descriptor + 16, 1.0f32.to_bits());
    bytes[descriptor + 20] = DPX_DESCRIPTOR_RGB;
    bytes[descriptor + 21] = 0; // transfer characteristic: user defined/ignored
    bytes[descriptor + 22] = 0; // colorimetric: user defined/ignored
    bytes[descriptor + 23] = 10;
    put_u16_be(&mut bytes, descriptor + 24, DPX_PACKING_FILLED_A);
    put_u16_be(&mut bytes, descriptor + 26, 0); // encoding: raw
    put_u32_be(&mut bytes, descriptor + 28, DPX_ENCODE_IMAGE_OFFSET);
    put_u32_be(&mut bytes, descriptor + 32, 0); // end of line padding
    put_u32_be(&mut bytes, descriptor + 36, 0); // end of image padding

    let data = &mut bytes[header_offset..];
    for (pixel, destination) in rgba.chunks_exact(4).zip(data.chunks_exact_mut(4)) {
        let red = encode_u8_to_u10(pixel[0]);
        let green = encode_u8_to_u10(pixel[1]);
        let blue = encode_u8_to_u10(pixel[2]);
        let word = (red << 22) | (green << 12) | (blue << 2);
        destination.copy_from_slice(&word.to_be_bytes());
    }
    Ok(bytes)
}

/// Probe a DPX stream without allocating its pixels.
pub(crate) fn probe_dpx(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_dpx_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Dpx);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("dpx".to_string());
    info.image_bits_per_channel = Some(header.bits);
    info.image_channels = Some(header.layout.channels());
    info.image_color_type = Some(header.layout.color_type().to_string());
    info.image_compression = Some("raw".to_string());
    info.video_bits_per_pixel = Some(u16::from(header.bits) * u16::from(header.layout.channels()));
    Ok(info)
}
