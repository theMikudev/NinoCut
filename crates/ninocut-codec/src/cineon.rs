//! Native Kodak Cineon (`.cin`) still-image decoder and encoder.
//!
//! Decoding accepts big-endian Cineon streams bounded to 16,384 pixels per
//! side, 64 Mi pixels, 256 MiB input/output, and 256 MiB image data. The
//! 1,024-byte generic header starts with the big-endian magic `0x802A5FD7`;
//! the image-data offset at byte 4, generic header length at byte 8,
//! industry header length at byte 12, and user header length at byte 16 are
//! bounds-checked. Generic header length must be at least 1,024 bytes, the
//! sum of generic, industry, and user header lengths must fit within the
//! input, and the image-data offset must be at least that header end and
//! within the input. Version, file size, file name, dates, reserved fields,
//! channel metric/descriptor pairs (including printing-density vs Rec709
//! transfer hints), chromaticity values, label text, origination device and
//! gamma fields, and industry/user header payloads are parsed or skipped
//! safely without assuming UTF-8 or validating floating-point values. The
//! 256-byte industry/television-style payload or extra gap bytes between the
//! declared header end and image offset are ignored.
//!
//! Only single still images with three channels (RGB) are supported.
//! `number_channels` must be 3 (0 or values above 8 are malformed,
//! 1/2/4..=8 return `CodecError::Unsupported`), orientation must be 0
//! left-to-right/top-to-bottom (1..=7 return `CodecError::Unsupported`,
//! other values are malformed), and all three channel descriptors must agree
//! on pixel bit size 10 (any other bit size returns `CodecError::Unsupported`)
//! and image dimensions (mismatches return `CodecError::Decode`). Data must
//! be pixel-interleaved RGB (`interleave == 0`) using the standard 32-bit
//! word left-justified packing (`packing == 5`), unsigned data
//! (`data_sign == 0`), and positive image sense (`image_sense == 0`); other
//! values return `CodecError::Unsupported`.
//!
//! Pixel data is packed big-endian with three 10-bit samples per 32-bit word:
//! red in bits 31..22, green in bits 21..12, and blue in bits 11..2; bits
//! 1..0 are ignored padding. Because RGB has exactly three samples per pixel,
//! each pixel occupies one 32-bit word and each row payload is
//! `width * 4` bytes. The end-of-line padding field at byte 684 adds that
//! many ignored bytes after every row, and the end-of-image (channel)
//! padding field at byte 688 adds that many ignored bytes after the last row
//! (both accept 0 for none and `0xFFFFFFFF` as unspecified/zero). The exact
//! padded span must end at the end of the input: truncation, overrun,
//! offset mismatches, and trailing bytes return `CodecError::Decode`.
//! Padding bytes and the two unused low bits of each word are ignored.
//!
//! 10-bit code values are scaled directly to 8 bits with round-to-nearest
//! `(value * 255 + 511) / 1023` and written to opaque RGBA8 (alpha 255).
//! No log-to-linear or printing-density transfer conversion is applied:
//! encoded Cineon code values are scaled to 8-bit code values as stored.
//!
//! Encoding writes a deterministic big-endian Cineon V4.5 single image at
//! image offset 2048 (generic header 1,024 bytes + industry header 1,024
//! bytes + user header 0), with zeroed file/industry/origination metadata,
//! orientation 0, three channels with metric 0, descriptors 1/2/3 (red,
//! green, blue), bit size 10, matching width/height, reference low 0 and high
//! data 1023 / quantity 2.048, pixel interleave 0, packing 5, unsigned data,
//! positive image sense, and zero padding. Each RGBA8 pixel is scaled to
//! 10-bit RGB with round-to-nearest `(value * 1023 + 127) / 255` and packed
//! as `(R << 22) | (G << 12) | (B << 2)` in one big-endian 32-bit word (bits
//! 1..0 zero). Alpha is discarded to opaque 255 on decode and encode; 8-bit
//! RGB inputs roundtrip exactly through decode. Dimensions and sizes are
//! bounded to 16,384 per side, 64 Mi pixels, and 256 MiB input/output/image
//! data; oversized frames return `CodecError::Unsupported` and invalid
//! frames return `CodecError::InvalidFrame`.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported Cineon side length in pixels.
pub const MAX_CINEON_DIMENSION: u32 = 16_384;
/// Maximum supported Cineon pixel count.
pub const MAX_CINEON_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted Cineon input size in bytes.
pub const MAX_CINEON_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced Cineon output size in bytes.
pub const MAX_CINEON_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded Cineon image data in bytes.
pub const MAX_CINEON_WORKING_BYTES: u64 = 256 * 1024 * 1024;

const CINEON_MAGIC: u32 = 0x802A_5FD7;
const CINEON_HEADER_BYTES: usize = 1024;
const CINEON_ENCODE_GENERIC_HEADER_BYTES: u32 = 1024;
const CINEON_ENCODE_INDUSTRY_HEADER_BYTES: u32 = 1024;
const CINEON_ENCODE_USER_HEADER_BYTES: u32 = 0;
const CINEON_ENCODE_IMAGE_OFFSET: u32 =
    CINEON_ENCODE_GENERIC_HEADER_BYTES + CINEON_ENCODE_INDUSTRY_HEADER_BYTES + CINEON_ENCODE_USER_HEADER_BYTES;
const CINEON_ENCODE_VERSION: &[u8; 8] = b"V4.5\0\0\0\0";
const CINEON_UNDEFINED_PADDING: u32 = 0xFFFF_FFFF;

const CINEON_OFFSET_IMAGE_DATA: usize = 4;
const CINEON_OFFSET_GENERIC_HEADER_BYTES: usize = 8;
const CINEON_OFFSET_INDUSTRY_HEADER_BYTES: usize = 12;
const CINEON_OFFSET_USER_HEADER_BYTES: usize = 16;
const CINEON_OFFSET_FILE_BYTES: usize = 20;
const CINEON_OFFSET_VERSION: usize = 24;
const CINEON_OFFSET_ORIENTATION: usize = 192;
const CINEON_OFFSET_CHANNELS: usize = 193;
const CINEON_CHANNEL_INFO_OFFSET: usize = 196;
const CINEON_CHANNEL_INFO_BYTES: usize = 28;
const CINEON_OFFSET_INTERLEAVE: usize = 680;
const CINEON_OFFSET_PACKING: usize = 681;
const CINEON_OFFSET_DATA_SIGN: usize = 682;
const CINEON_OFFSET_IMAGE_SENSE: usize = 683;
const CINEON_OFFSET_EOL_PADDING: usize = 684;
const CINEON_OFFSET_EOI_PADDING: usize = 688;
const CINEON_CHANNEL_METRIC: usize = 0;
const CINEON_CHANNEL_DESCRIPTOR: usize = 1;
const CINEON_CHANNEL_BIT_SIZE: usize = 2;
const CINEON_CHANNEL_WIDTH: usize = 4;
const CINEON_CHANNEL_HEIGHT: usize = 8;
const CINEON_CHANNEL_LOW_DATA: usize = 12;
const CINEON_CHANNEL_LOW_QUANTITY: usize = 16;
const CINEON_CHANNEL_HIGH_DATA: usize = 20;
const CINEON_CHANNEL_HIGH_QUANTITY: usize = 24;

const CINEON_INTERLEAVE_PIXEL: u8 = 0;
const CINEON_PACKING_LONGWORD_LEFT: u8 = 5;
const CINEON_BIT_SIZE: u8 = 10;
const CINEON_RGB_CHANNELS: u8 = 3;

const CINEON_ENCODE_HIGH_DATA: f32 = 1023.0;
const CINEON_ENCODE_HIGH_QUANTITY: f32 = 2.048;

#[derive(Clone, Copy, Debug)]
struct CineonHeader {
    width: u32,
    height: u32,
    row_stride: usize,
    data_start: usize,
    output_bytes: usize,
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn read_u8(bytes: &[u8], offset: usize) -> u8 {
    bytes.get(offset).copied().unwrap_or(0)
}

fn read_u32_be(bytes: &[u8], offset: usize) -> u32 {
    let mut raw = [0u8; 4];
    if let Some(slice) = bytes.get(offset..offset.saturating_add(4)) {
        if let Ok(array) = <[u8; 4]>::try_from(slice) {
            raw = array;
        }
    }
    u32::from_be_bytes(raw)
}

fn scale_u10(value: u32) -> u8 {
    let value = value & 0x3FF;
    ((value * 255 + 511) / 1023) as u8
}

fn encode_u8_to_u10(value: u8) -> u32 {
    (u32::from(value) * 1023 + 127) / 255
}

/// True when the prefix starts with the big-endian Cineon magic
/// `0x802A5FD7`.
pub(crate) fn looks_like_cineon(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0x80, 0x2A, 0x5F, 0xD7])
}

fn parse_cineon_header(bytes: &[u8]) -> Result<CineonHeader, CodecError> {
    if bytes.len() > MAX_CINEON_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Cineon input exceeds the {MAX_CINEON_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 4 {
        return Err(decode_error(format!(
            "truncated Cineon magic (need 4 bytes, got {})",
            bytes.len()
        )));
    }
    if read_u32_be(bytes, 0) != CINEON_MAGIC {
        return Err(decode_error(
            "missing Cineon magic; expected big-endian 0x802A5FD7",
        ));
    }
    if bytes.len() < CINEON_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated Cineon header (need {CINEON_HEADER_BYTES} bytes, got {})",
            bytes.len()
        )));
    }
    let image_offset_field = read_u32_be(bytes, CINEON_OFFSET_IMAGE_DATA);
    let generic_header_bytes = read_u32_be(bytes, CINEON_OFFSET_GENERIC_HEADER_BYTES);
    let industry_header_bytes = read_u32_be(bytes, CINEON_OFFSET_INDUSTRY_HEADER_BYTES);
    let user_header_bytes = read_u32_be(bytes, CINEON_OFFSET_USER_HEADER_BYTES);
    if generic_header_bytes < CINEON_HEADER_BYTES as u32 {
        return Err(decode_error(format!(
            "Cineon generic header length {generic_header_bytes} is smaller than the {CINEON_HEADER_BYTES}-byte minimum"
        )));
    }
    let header_end = u64::from(generic_header_bytes)
        .checked_add(u64::from(industry_header_bytes))
        .and_then(|value| value.checked_add(u64::from(user_header_bytes)))
        .ok_or_else(|| decode_error("Cineon header length sum overflows"))?;
    if header_end > bytes.len() as u64 {
        return Err(decode_error(format!(
            "Cineon header lengths (generic {generic_header_bytes} + industry {industry_header_bytes} + user {user_header_bytes} = {header_end}) exceed the {}-byte input",
            bytes.len()
        )));
    }
    let image_offset = u64::from(image_offset_field);
    if image_offset < header_end {
        return Err(decode_error(format!(
            "Cineon offset to image data {image_offset} precedes the end of headers {header_end}"
        )));
    }
    if image_offset > bytes.len() as u64 {
        return Err(decode_error(format!(
            "Cineon offset to image data {image_offset} exceeds the {}-byte input",
            bytes.len()
        )));
    }

    let orientation = read_u8(bytes, CINEON_OFFSET_ORIENTATION);
    if orientation != 0 {
        if orientation <= 7 {
            return Err(CodecError::Unsupported(format!(
                "Cineon image orientation {orientation} is not supported (only orientation 0 left-to-right top-to-bottom)"
            )));
        }
        return Err(decode_error(format!(
            "invalid Cineon image orientation {orientation} (expected 0..=7)"
        )));
    }
    let channels = read_u8(bytes, CINEON_OFFSET_CHANNELS);
    if channels == 0 || channels > 8 {
        return Err(decode_error(format!(
            "invalid Cineon channel count {channels} (expected 1..=8)"
        )));
    }
    if channels != CINEON_RGB_CHANNELS {
        return Err(CodecError::Unsupported(format!(
            "Cineon {channels}-channel images are not supported (only 3-channel RGB)"
        )));
    }

    let first_channel = CINEON_CHANNEL_INFO_OFFSET;
    let width = read_u32_be(bytes, first_channel + CINEON_CHANNEL_WIDTH);
    let height = read_u32_be(bytes, first_channel + CINEON_CHANNEL_HEIGHT);
    for channel in 0..usize::from(CINEON_RGB_CHANNELS) {
        let base = CINEON_CHANNEL_INFO_OFFSET + channel * CINEON_CHANNEL_INFO_BYTES;
        // Parse channel metadata without trusting text, floats, or transfer
        // hints; metric/descriptor and reference values are ignored.
        let _metric = read_u8(bytes, base + CINEON_CHANNEL_METRIC);
        let _descriptor = read_u8(bytes, base + CINEON_CHANNEL_DESCRIPTOR);
        let _low_data = read_u32_be(bytes, base + CINEON_CHANNEL_LOW_DATA);
        let _low_quantity = read_u32_be(bytes, base + CINEON_CHANNEL_LOW_QUANTITY);
        let _high_data = read_u32_be(bytes, base + CINEON_CHANNEL_HIGH_DATA);
        let _high_quantity = read_u32_be(bytes, base + CINEON_CHANNEL_HIGH_QUANTITY);
        let bit_size = read_u8(bytes, base + CINEON_CHANNEL_BIT_SIZE);
        if bit_size != CINEON_BIT_SIZE {
            return Err(CodecError::Unsupported(format!(
                "Cineon channel {channel} pixel bit size {bit_size} is not supported (only 10-bit RGB)"
            )));
        }
        let channel_width = read_u32_be(bytes, base + CINEON_CHANNEL_WIDTH);
        let channel_height = read_u32_be(bytes, base + CINEON_CHANNEL_HEIGHT);
        if channel_width != width || channel_height != height {
            return Err(decode_error(format!(
                "Cineon channel {channel} dimensions {channel_width}x{channel_height} disagree with channel 0 {width}x{height}"
            )));
        }
    }
    if width == 0 || height == 0 {
        return Err(decode_error(format!(
            "Cineon dimensions must be positive, got {width}x{height}"
        )));
    }
    if width > MAX_CINEON_DIMENSION || height > MAX_CINEON_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Cineon dimensions {width}x{height} exceed the {MAX_CINEON_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Cineon pixel count overflows".to_string()))?;
    if pixels > MAX_CINEON_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Cineon dimensions {width}x{height} exceed the {MAX_CINEON_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Cineon RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_CINEON_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "Cineon RGBA output exceeds the {MAX_CINEON_OUTPUT_BYTES}-byte limit"
        )));
    }

    let interleave = read_u8(bytes, CINEON_OFFSET_INTERLEAVE);
    if interleave != CINEON_INTERLEAVE_PIXEL {
        return Err(CodecError::Unsupported(format!(
            "Cineon data interleave {interleave} is not supported (only pixel interleave 0)"
        )));
    }
    let packing = read_u8(bytes, CINEON_OFFSET_PACKING);
    if packing != CINEON_PACKING_LONGWORD_LEFT {
        return Err(CodecError::Unsupported(format!(
            "Cineon packing {packing} is not supported (only 32-bit left-justified word packing 5)"
        )));
    }
    let data_sign = read_u8(bytes, CINEON_OFFSET_DATA_SIGN);
    if data_sign != 0 {
        return Err(CodecError::Unsupported(format!(
            "Cineon signed pixel data (data sign {data_sign}) is not supported"
        )));
    }
    let image_sense = read_u8(bytes, CINEON_OFFSET_IMAGE_SENSE);
    if image_sense != 0 {
        return Err(CodecError::Unsupported(format!(
            "Cineon negative/undefined image sense {image_sense} is not supported (only positive sense 0)"
        )));
    }
    let eol_padding_field = read_u32_be(bytes, CINEON_OFFSET_EOL_PADDING);
    let eoi_padding_field = read_u32_be(bytes, CINEON_OFFSET_EOI_PADDING);
    let end_of_line_padding = if eol_padding_field == CINEON_UNDEFINED_PADDING {
        0u64
    } else {
        u64::from(eol_padding_field)
    };
    let end_of_image_padding = if eoi_padding_field == CINEON_UNDEFINED_PADDING {
        0u64
    } else {
        u64::from(eoi_padding_field)
    };

    let width64 = u64::from(width);
    let height64 = u64::from(height);
    let row_payload_bytes = width64
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Cineon row size overflows".to_string()))?;
    let row_stride = row_payload_bytes
        .checked_add(end_of_line_padding)
        .ok_or_else(|| CodecError::Unsupported("Cineon row stride overflows".to_string()))?;
    let data_bytes = row_stride
        .checked_mul(height64)
        .and_then(|value| value.checked_add(end_of_image_padding))
        .ok_or_else(|| CodecError::Unsupported("Cineon image data size overflows".to_string()))?;
    if data_bytes > MAX_CINEON_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Cineon image data ({data_bytes} bytes) exceeds the {MAX_CINEON_WORKING_BYTES}-byte limit"
        )));
    }
    let data_end = image_offset
        .checked_add(data_bytes)
        .ok_or_else(|| CodecError::Unsupported("Cineon image data end overflows".to_string()))?;
    if data_end > bytes.len() as u64 {
        return Err(decode_error(format!(
            "truncated Cineon image data: need {data_bytes} byte(s) at offset {image_offset}, got {}",
            bytes.len().saturating_sub(image_offset as usize)
        )));
    }
    if data_end < bytes.len() as u64 {
        return Err(decode_error(format!(
            "trailing {} byte(s) after Cineon image data",
            bytes.len() as u64 - data_end
        )));
    }
    let row_stride_usize = usize::try_from(row_stride)
        .map_err(|_| CodecError::Unsupported("Cineon row stride overflows usize".to_string()))?;
    let data_start = usize::try_from(image_offset)
        .map_err(|_| CodecError::Unsupported("Cineon image offset overflows usize".to_string()))?;
    let output_bytes_usize = usize::try_from(output_bytes)
        .map_err(|_| CodecError::Unsupported("Cineon output size overflows usize".to_string()))?;

    Ok(CineonHeader {
        width,
        height,
        row_stride: row_stride_usize,
        data_start,
        output_bytes: output_bytes_usize,
    })
}

/// Decode a Cineon stream to an opaque RGBA8 frame.
///
/// Supported layout, padding rules, scaling, ignored metadata, and typed
/// errors are documented in the module documentation. Dimensions and sizes are
/// bounded to 16,384 per side, 64 Mi pixels, and 256 MiB input/output/image
/// data; malformed or truncated input returns `CodecError::Decode`, and
/// unsupported variants or limits return `CodecError::Unsupported`.
pub fn decode_cineon(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_cineon_header(bytes)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(header.output_bytes).map_err(|_| {
        CodecError::Unsupported(format!(
            "unable to allocate {} byte(s) for Cineon RGBA output",
            header.output_bytes
        ))
    })?;
    rgba.resize(header.output_bytes, 0);
    let width = usize::try_from(header.width)
        .map_err(|_| CodecError::Unsupported("Cineon width overflows usize".to_string()))?;
    let height = usize::try_from(header.height)
        .map_err(|_| CodecError::Unsupported("Cineon height overflows usize".to_string()))?;
    for y in 0..height {
        let row_start = header
            .data_start
            .checked_add(
                y.checked_mul(header.row_stride)
                    .ok_or_else(|| decode_error("Cineon row offset overflows"))?,
            )
            .ok_or_else(|| decode_error("Cineon row offset overflows"))?;
        for x in 0..width {
            let offset = row_start
                .checked_add(x.checked_mul(4).ok_or_else(|| decode_error("Cineon pixel offset overflows"))?)
                .ok_or_else(|| decode_error("Cineon pixel offset overflows"))?;
            let word_bytes = bytes
                .get(offset..offset + 4)
                .ok_or_else(|| decode_error("Cineon pixel word is truncated"))?;
            let word = u32::from_be_bytes([word_bytes[0], word_bytes[1], word_bytes[2], word_bytes[3]]);
            let red = scale_u10((word >> 22) & 0x3FF);
            let green = scale_u10((word >> 12) & 0x3FF);
            let blue = scale_u10((word >> 2) & 0x3FF);
            let pixel_index = y
                .checked_mul(width)
                .and_then(|value| value.checked_add(x))
                .ok_or_else(|| decode_error("Cineon pixel index overflows"))?;
            let pixel_offset = pixel_index
                .checked_mul(4)
                .ok_or_else(|| decode_error("Cineon RGBA offset overflows"))?;
            let destination = rgba
                .get_mut(pixel_offset..pixel_offset + 4)
                .ok_or_else(|| decode_error("Cineon RGBA output range overflows"))?;
            destination.copy_from_slice(&[red, green, blue, 255]);
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn put_u32_be(bytes: &mut [u8], offset: usize, value: u32) {
    if let Some(slice) = bytes.get_mut(offset..offset.saturating_add(4)) {
        slice.copy_from_slice(&value.to_be_bytes());
    }
}

/// Encode an RGBA8 frame as a deterministic big-endian Cineon image.
///
/// Output is V4.5 with image offset 2048, generic header length 1024,
/// industry header length 1024, user header length 0, three 10-bit RGB
/// channels (metric 0, descriptors 1/2/3), orientation 0, zeroed
/// metadata/industry/origination fields, and `(R << 22) | (G << 12) | (B << 2)`
/// big-endian words. Alpha is discarded to opaque 255. Dimensions and output
/// size are bounded to 16,384 per side, 64 Mi pixels, and 256 MiB; oversized
/// frames return `CodecError::Unsupported` and invalid frames return
/// `CodecError::InvalidFrame`.
pub fn encode_cineon(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "Cineon dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_CINEON_DIMENSION || height > MAX_CINEON_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Cineon dimensions exceed the {MAX_CINEON_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Cineon pixel count overflows".to_string()))?;
    if pixels > MAX_CINEON_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Cineon dimensions exceed the {MAX_CINEON_PIXELS}-pixel limit"
        )));
    }
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("Cineon RGBA size overflows".to_string()))?;
    if expected_rgba_bytes > MAX_CINEON_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Cineon RGBA input exceeds the {MAX_CINEON_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "Cineon frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let image_bytes = expected_rgba_bytes;
    if image_bytes as u64 > MAX_CINEON_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Cineon image data exceeds the {MAX_CINEON_WORKING_BYTES}-byte limit"
        )));
    }
    let header_bytes = CINEON_ENCODE_IMAGE_OFFSET as usize;
    let total_bytes = header_bytes
        .checked_add(image_bytes)
        .ok_or_else(|| CodecError::Unsupported("Cineon output size overflows".to_string()))?;
    if total_bytes > MAX_CINEON_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Cineon output exceeds the {MAX_CINEON_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_u32 = u32::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("Cineon output size exceeds u32".to_string()))?;

    let mut bytes = vec![0u8; total_bytes];
    put_u32_be(&mut bytes, 0, CINEON_MAGIC);
    put_u32_be(&mut bytes, CINEON_OFFSET_IMAGE_DATA, CINEON_ENCODE_IMAGE_OFFSET);
    put_u32_be(
        &mut bytes,
        CINEON_OFFSET_GENERIC_HEADER_BYTES,
        CINEON_ENCODE_GENERIC_HEADER_BYTES,
    );
    put_u32_be(
        &mut bytes,
        CINEON_OFFSET_INDUSTRY_HEADER_BYTES,
        CINEON_ENCODE_INDUSTRY_HEADER_BYTES,
    );
    put_u32_be(
        &mut bytes,
        CINEON_OFFSET_USER_HEADER_BYTES,
        CINEON_ENCODE_USER_HEADER_BYTES,
    );
    put_u32_be(&mut bytes, CINEON_OFFSET_FILE_BYTES, total_u32);
    bytes[CINEON_OFFSET_VERSION..CINEON_OFFSET_VERSION + 8]
        .copy_from_slice(CINEON_ENCODE_VERSION);
    bytes[CINEON_OFFSET_ORIENTATION] = 0;
    bytes[CINEON_OFFSET_CHANNELS] = CINEON_RGB_CHANNELS;
    for channel in 0..usize::from(CINEON_RGB_CHANNELS) {
        let base = CINEON_CHANNEL_INFO_OFFSET + channel * CINEON_CHANNEL_INFO_BYTES;
        bytes[base + CINEON_CHANNEL_METRIC] = 0;
        bytes[base + CINEON_CHANNEL_DESCRIPTOR] = (channel + 1) as u8;
        bytes[base + CINEON_CHANNEL_BIT_SIZE] = CINEON_BIT_SIZE;
        put_u32_be(&mut bytes, base + CINEON_CHANNEL_WIDTH, width);
        put_u32_be(&mut bytes, base + CINEON_CHANNEL_HEIGHT, height);
        put_u32_be(&mut bytes, base + CINEON_CHANNEL_LOW_DATA, 0.0f32.to_bits());
        put_u32_be(&mut bytes, base + CINEON_CHANNEL_LOW_QUANTITY, 0.0f32.to_bits());
        put_u32_be(
            &mut bytes,
            base + CINEON_CHANNEL_HIGH_DATA,
            CINEON_ENCODE_HIGH_DATA.to_bits(),
        );
        put_u32_be(
            &mut bytes,
            base + CINEON_CHANNEL_HIGH_QUANTITY,
            CINEON_ENCODE_HIGH_QUANTITY.to_bits(),
        );
    }
    bytes[CINEON_OFFSET_INTERLEAVE] = CINEON_INTERLEAVE_PIXEL;
    bytes[CINEON_OFFSET_PACKING] = CINEON_PACKING_LONGWORD_LEFT;
    bytes[CINEON_OFFSET_DATA_SIGN] = 0;
    bytes[CINEON_OFFSET_IMAGE_SENSE] = 0;
    put_u32_be(&mut bytes, CINEON_OFFSET_EOL_PADDING, 0);
    put_u32_be(&mut bytes, CINEON_OFFSET_EOI_PADDING, 0);

    let data = &mut bytes[header_bytes..];
    for (pixel, destination) in rgba.chunks_exact(4).zip(data.chunks_exact_mut(4)) {
        let red = encode_u8_to_u10(pixel[0]);
        let green = encode_u8_to_u10(pixel[1]);
        let blue = encode_u8_to_u10(pixel[2]);
        let word = (red << 22) | (green << 12) | (blue << 2);
        destination.copy_from_slice(&word.to_be_bytes());
    }
    Ok(bytes)
}

/// Probe a Cineon stream without allocating its pixels.
pub(crate) fn probe_cineon(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_cineon_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Cineon);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("cineon".to_string());
    info.image_bits_per_channel = Some(CINEON_BIT_SIZE);
    info.image_channels = Some(CINEON_RGB_CHANNELS);
    info.image_color_type = Some("rgb".to_string());
    info.image_compression = Some("raw".to_string());
    info.video_bits_per_pixel = Some(u16::from(CINEON_BIT_SIZE) * u16::from(CINEON_RGB_CHANNELS));
    Ok(info)
}
