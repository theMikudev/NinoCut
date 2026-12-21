//! Native PSD (Adobe Photoshop Document) composite decoder and deterministic encoder.
//!
//! Decoding accepts PSD version 1 files with the `8BPS` signature, zeroed
//! reserved header bytes, 1..=56 channels, positive dimensions bounded to the
//! shared image-codec limits (16,384 pixels per side, 64 Mi pixels, 256 MiB
//! input/output), 8-bit or 16-bit depth, and RGB (mode 3), Grayscale (mode 1),
//! or CMYK (mode 4) color modes. PSB (version 2), bitmap, indexed, duotone,
//! Lab, and multichannel modes return typed `unsupported` errors. The color
//! mode data, image resources, and layer and mask information sections are
//! bounds-validated and skipped: PSD layers are never decoded or edited, only
//! the flattened composite image data is read.
//!
//! Image data supports Raw (compression 0) and RLE/PackBits (compression 1)
//! with channel-planar samples. RLE row-length tables are validated against
//! the payload length before output allocation, every row must decode to
//! exactly `width * bytes_per_sample` bytes without overflow, and trailing
//! bytes inside a row or after the image data are rejected. ZIP compressions
//! (2 and 3) and unknown compression values return typed `unsupported`
//! errors. 16-bit samples are big-endian and normalized to 8 bits by taking
//! the high byte. RGB and grayscale samples map directly to RGBA8; CMYK uses
//! the deterministic naive conversion `(255 - c) * (255 - k) / 255` (rounded
//! to nearest, computed per high-byte sample) with the same formula for M and
//! Y.
//!
//! Channel convention: RGB with 3 channels is opaque RGB; RGB with exactly 4
//! channels treats channel 4 as straight alpha. Grayscale with 1 channel is
//! opaque gray; Grayscale with exactly 2 channels treats channel 2 as straight
//! alpha. CMYK with 4 channels is opaque; CMYK with exactly 5 channels treats
//! channel 5 as straight alpha. When the header declares more than
//! `base_channels + 1` channels (for example RGB with 5+ channels), the extra
//! channels are validated/bounded but ignored and the output is opaque.
//!
//! Encoding writes a deterministic minimal PSD version 1 RGB8 (color mode 3,
//! depth 8) with empty color mode data, image resource, and layer and mask
//! information sections and Raw compression. Frames whose every alpha byte is
//! 255 encode with 3 channels (opaque RGB); frames with any non-opaque alpha
//! encode with 4 channels where channel 4 is straight alpha. The encoder is
//! lossless for RGBA8 and roundtrips exactly through `decode_psd`.
//!
//! Bounds: 256 MiB input/output, 16,384 pixels per side, and 64 Mi pixels
//! (the PSD header format allows 30,000 per side, but NinoCut enforces the
//! shared 16,384 limit consistently across image codecs). Oversized inputs,
//! frames, or encoded output return `CodecError::Unsupported`; malformed,
//! truncated, overflowing, or trailing data returns `CodecError::Decode`.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported PSD side length in pixels.
pub const MAX_PSD_DIMENSION: u32 = 16_384;
/// Maximum supported PSD pixel count.
pub const MAX_PSD_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted PSD input size in bytes.
pub const MAX_PSD_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced PSD output size in bytes.
pub const MAX_PSD_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

/// Four-byte PSD file signature.
pub(crate) const PSD_SIGNATURE: &[u8; 4] = b"8BPS";

const PSD_HEADER_BYTES: usize = 26;
const PSD_VERSION: u16 = 1;
const PSD_PSB_VERSION: u16 = 2;
const PSD_MAX_CHANNELS: u16 = 56;

const COLOR_MODE_BITMAP: u16 = 0;
const COLOR_MODE_GRAYSCALE: u16 = 1;
const COLOR_MODE_INDEXED: u16 = 2;
const COLOR_MODE_RGB: u16 = 3;
const COLOR_MODE_CMYK: u16 = 4;
const COLOR_MODE_MULTICHANNEL: u16 = 7;
const COLOR_MODE_DUOTONE: u16 = 8;
const COLOR_MODE_LAB: u16 = 9;

const COMPRESSION_RAW: u16 = 0;
const COMPRESSION_RLE: u16 = 1;
const COMPRESSION_ZIP: u16 = 2;
const COMPRESSION_ZIP_PREDICTION: u16 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PsdColorMode {
    Grayscale,
    Rgb,
    Cmyk,
}

impl PsdColorMode {
    const fn name(self) -> &'static str {
        match self {
            Self::Grayscale => "grayscale",
            Self::Rgb => "rgb",
            Self::Cmyk => "cmyk",
        }
    }

    const fn base_channels(self) -> u16 {
        match self {
            Self::Grayscale => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    /// Probe color type label for the header channel count. Extra channels
    /// beyond `base_channels + 1` are ignored, so only the exact one-extra
    /// channel case is reported as alpha-bearing.
    const fn color_type(self, channels: u16) -> &'static str {
        match self {
            Self::Grayscale => {
                if channels == 2 {
                    "grayscale_alpha"
                } else {
                    "grayscale"
                }
            }
            Self::Rgb => {
                if channels == 4 {
                    "rgba"
                } else {
                    "rgb"
                }
            }
            Self::Cmyk => {
                if channels == 5 {
                    "cmyk_alpha"
                } else {
                    "cmyk"
                }
            }
        }
    }

    const fn has_alpha_channel(self, channels: u16) -> bool {
        channels == self.base_channels() + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PsdHeader {
    width: u32,
    height: u32,
    channels: u16,
    depth: u16,
    color_mode: PsdColorMode,
    pixels: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PsdFileInfo {
    header: PsdHeader,
    compression: u16,
    data_offset: usize,
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn take<'a>(
    bytes: &'a [u8],
    position: &mut usize,
    count: usize,
    what: &str,
) -> Result<&'a [u8], CodecError> {
    let end = (*position)
        .checked_add(count)
        .ok_or_else(|| decode_error(format!("PSD {what} length overflows")))?;
    let slice = bytes
        .get(*position..end)
        .ok_or_else(|| decode_error(format!("truncated PSD {what}")))?;
    *position = end;
    Ok(slice)
}

fn read_u16(bytes: &[u8], position: &mut usize, what: &str) -> Result<u16, CodecError> {
    let slice = take(bytes, position, 2, what)?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], position: &mut usize, what: &str) -> Result<u32, CodecError> {
    let slice = take(bytes, position, 4, what)?;
    Ok(u32::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3],
    ]))
}

fn parse_psd_header(bytes: &[u8]) -> Result<PsdHeader, CodecError> {
    if bytes.len() > MAX_PSD_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PSD input exceeds the {MAX_PSD_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < PSD_HEADER_BYTES {
        return Err(decode_error(format!(
            "truncated PSD header (need {PSD_HEADER_BYTES} bytes)"
        )));
    }
    if &bytes[0..4] != PSD_SIGNATURE {
        return Err(decode_error(
            "not a PSD stream (missing '8BPS' signature)".to_string(),
        ));
    }
    let version = u16::from_be_bytes([bytes[4], bytes[5]]);
    if version == PSD_PSB_VERSION {
        return Err(CodecError::Unsupported(
            "PSB (PSD version 2) is not supported; only PSD version 1 is supported".to_string(),
        ));
    }
    if version != PSD_VERSION {
        return Err(decode_error(format!(
            "invalid PSD version {version}; expected version 1"
        )));
    }
    if bytes[6..12].iter().any(|&byte| byte != 0) {
        return Err(decode_error(
            "PSD reserved header bytes must be zero".to_string(),
        ));
    }
    let channels = u16::from_be_bytes([bytes[12], bytes[13]]);
    if channels == 0 || channels > PSD_MAX_CHANNELS {
        return Err(decode_error(format!(
            "PSD channel count must be 1..={PSD_MAX_CHANNELS}, got {channels}"
        )));
    }
    let height = u32::from_be_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    let width = u32::from_be_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    if width == 0 || height == 0 {
        return Err(decode_error("PSD dimensions must be positive".to_string()));
    }
    if width > MAX_PSD_DIMENSION || height > MAX_PSD_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "PSD dimensions exceed the {MAX_PSD_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("PSD pixel count overflows".to_string()))?;
    if pixels > MAX_PSD_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PSD dimensions exceed the {MAX_PSD_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PSD RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_PSD_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "PSD RGBA output exceeds the {MAX_PSD_OUTPUT_BYTES}-byte limit"
        )));
    }
    let depth = u16::from_be_bytes([bytes[22], bytes[23]]);
    match depth {
        8 | 16 => {}
        1 | 32 => {
            return Err(CodecError::Unsupported(format!(
                "PSD depth {depth} is not supported; only 8-bit and 16-bit are supported"
            )));
        }
        other => {
            return Err(decode_error(format!("invalid PSD depth {other}")));
        }
    }
    let mode_raw = u16::from_be_bytes([bytes[24], bytes[25]]);
    let color_mode = match mode_raw {
        COLOR_MODE_GRAYSCALE => PsdColorMode::Grayscale,
        COLOR_MODE_RGB => PsdColorMode::Rgb,
        COLOR_MODE_CMYK => PsdColorMode::Cmyk,
        COLOR_MODE_BITMAP => {
            return Err(CodecError::Unsupported(
                "PSD color mode bitmap is not supported".to_string(),
            ));
        }
        COLOR_MODE_INDEXED => {
            return Err(CodecError::Unsupported(
                "PSD color mode indexed is not supported".to_string(),
            ));
        }
        COLOR_MODE_MULTICHANNEL => {
            return Err(CodecError::Unsupported(
                "PSD color mode multichannel is not supported".to_string(),
            ));
        }
        COLOR_MODE_DUOTONE => {
            return Err(CodecError::Unsupported(
                "PSD color mode duotone is not supported".to_string(),
            ));
        }
        COLOR_MODE_LAB => {
            return Err(CodecError::Unsupported(
                "PSD color mode lab is not supported".to_string(),
            ));
        }
        other => {
            return Err(decode_error(format!("invalid PSD color mode {other}")));
        }
    };
    if channels < color_mode.base_channels() {
        return Err(decode_error(format!(
            "PSD {} color mode requires at least {} channels, got {channels}",
            color_mode.name(),
            color_mode.base_channels()
        )));
    }
    Ok(PsdHeader {
        width,
        height,
        channels,
        depth,
        color_mode,
        pixels,
    })
}

fn skip_psd_section(
    bytes: &[u8],
    position: &mut usize,
    what: &str,
) -> Result<(), CodecError> {
    let length = usize::try_from(read_u32(bytes, position, what)?)
        .map_err(|_| CodecError::Unsupported(format!("PSD {what} length overflows usize")))?;
    let _ = take(bytes, position, length, what)?;
    Ok(())
}

fn parse_psd_info(bytes: &[u8]) -> Result<PsdFileInfo, CodecError> {
    let header = parse_psd_header(bytes)?;
    let mut position = PSD_HEADER_BYTES;
    skip_psd_section(bytes, &mut position, "color mode data section")?;
    skip_psd_section(bytes, &mut position, "image resources section")?;
    skip_psd_section(bytes, &mut position, "layer and mask information section")?;
    let compression = read_u16(bytes, &mut position, "image data compression")?;
    match compression {
        COMPRESSION_RAW | COMPRESSION_RLE => {}
        COMPRESSION_ZIP => {
            return Err(CodecError::Unsupported(
                "PSD ZIP compression (without prediction) is not supported; only Raw (0) and RLE (1) are supported".to_string(),
            ));
        }
        COMPRESSION_ZIP_PREDICTION => {
            return Err(CodecError::Unsupported(
                "PSD ZIP compression with prediction is not supported; only Raw (0) and RLE (1) are supported".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "PSD compression {other} is not supported; only Raw (0) and RLE (1) are supported"
            )));
        }
    }
    Ok(PsdFileInfo {
        header,
        compression,
        data_offset: position,
    })
}

fn compression_label(compression: u16) -> &'static str {
    if compression == COMPRESSION_RLE {
        "rle"
    } else {
        "raw"
    }
}

struct PsdRaster<'a> {
    width: usize,
    height: usize,
    bytes_per_sample: usize,
    row_bytes: usize,
    plane_bytes: usize,
    compression: u16,
    image_data: &'a [u8],
    row_table: &'a [u8],
    rle_data: &'a [u8],
    channel_starts: Vec<usize>,
}

impl<'a> PsdRaster<'a> {
    fn new(
        header: &PsdHeader,
        compression: u16,
        image_data: &'a [u8],
    ) -> Result<Self, CodecError> {
        let width = usize::try_from(header.width)
            .map_err(|_| CodecError::Unsupported("PSD width overflows usize".to_string()))?;
        let height = usize::try_from(header.height)
            .map_err(|_| CodecError::Unsupported("PSD height overflows usize".to_string()))?;
        let channels = usize::from(header.channels);
        let bytes_per_sample = if header.depth == 16 { 2usize } else { 1usize };
        let row_bytes = width
            .checked_mul(bytes_per_sample)
            .ok_or_else(|| CodecError::Unsupported("PSD row size overflows".to_string()))?;
        let plane_bytes = row_bytes.checked_mul(height).ok_or_else(|| {
            CodecError::Unsupported("PSD channel plane size overflows".to_string())
        })?;
        if compression == COMPRESSION_RAW {
            let expected = plane_bytes.checked_mul(channels).ok_or_else(|| {
                CodecError::Unsupported("PSD raw image data size overflows".to_string())
            })?;
            if image_data.len() < expected {
                return Err(decode_error(format!(
                    "truncated PSD raw image data: expected {expected} bytes, got {}",
                    image_data.len()
                )));
            }
            if image_data.len() > expected {
                return Err(decode_error(format!(
                    "PSD image data has {} trailing byte(s)",
                    image_data.len() - expected
                )));
            }
            return Ok(Self {
                width,
                height,
                bytes_per_sample,
                row_bytes,
                plane_bytes,
                compression,
                image_data,
                row_table: &[],
                rle_data: &[],
                channel_starts: Vec::new(),
            });
        }
        let row_count = channels.checked_mul(height).ok_or_else(|| {
            CodecError::Unsupported("PSD RLE row count overflows".to_string())
        })?;
        let table_bytes = row_count.checked_mul(2).ok_or_else(|| {
            CodecError::Unsupported("PSD RLE row table size overflows".to_string())
        })?;
        if image_data.len() < table_bytes {
            return Err(decode_error(format!(
                "truncated PSD RLE row-length table: expected {table_bytes} bytes, got {}",
                image_data.len()
            )));
        }
        let (row_table, rle_data) = image_data.split_at(table_bytes);
        let mut channel_starts = Vec::with_capacity(channels + 1);
        let mut total = 0usize;
        for channel in 0..channels {
            channel_starts.push(total);
            for row in 0..height {
                let entry = (channel * height + row) * 2;
                let compressed_len = usize::from(u16::from_be_bytes([
                    row_table[entry],
                    row_table[entry + 1],
                ]));
                total = total
                    .checked_add(compressed_len)
                    .ok_or_else(|| decode_error("PSD RLE row lengths overflow".to_string()))?;
                if total > rle_data.len() {
                    return Err(decode_error(format!(
                        "truncated PSD RLE image data: row lengths declare more than {} bytes",
                        rle_data.len()
                    )));
                }
            }
        }
        channel_starts.push(total);
        if total < rle_data.len() {
            return Err(decode_error(format!(
                "PSD RLE image data has {} trailing byte(s)",
                rle_data.len() - total
            )));
        }
        Ok(Self {
            width,
            height,
            bytes_per_sample,
            row_bytes,
            plane_bytes,
            compression,
            image_data,
            row_table,
            rle_data,
            channel_starts,
        })
    }

    fn write_channel(
        &self,
        channel: usize,
        rgba: &mut [u8],
        target_offset: usize,
        scratch: &mut [u8],
    ) -> Result<(), CodecError> {
        if self.compression == COMPRESSION_RAW {
            let start = channel.checked_mul(self.plane_bytes).ok_or_else(|| {
                CodecError::Unsupported("PSD channel offset overflows".to_string())
            })?;
            let end = start.checked_add(self.plane_bytes).ok_or_else(|| {
                CodecError::Unsupported("PSD channel offset overflows".to_string())
            })?;
            let plane = self.image_data.get(start..end).ok_or_else(|| {
                decode_error(format!("PSD raw image data is missing channel {channel}"))
            })?;
            for row in 0..self.height {
                let row_start = row * self.row_bytes;
                let row_data = &plane[row_start..row_start + self.row_bytes];
                let out_row = &mut rgba[row * self.width * 4..(row + 1) * self.width * 4];
                for column in 0..self.width {
                    out_row[column * 4 + target_offset] = row_data[column * self.bytes_per_sample];
                }
            }
            return Ok(());
        }
        self.for_each_rle_row(channel, scratch, |row, row_data| {
            let out_row = &mut rgba[row * self.width * 4..(row + 1) * self.width * 4];
            for column in 0..self.width {
                out_row[column * 4 + target_offset] = row_data[column * self.bytes_per_sample];
            }
        })
    }

    fn validate_channel(&self, channel: usize, scratch: &mut [u8]) -> Result<(), CodecError> {
        if self.compression == COMPRESSION_RAW {
            return Ok(());
        }
        self.for_each_rle_row(channel, scratch, |_, _| {})
    }

    fn for_each_rle_row(
        &self,
        channel: usize,
        scratch: &mut [u8],
        mut consume: impl FnMut(usize, &[u8]),
    ) -> Result<(), CodecError> {
        let start = *self.channel_starts.get(channel).ok_or_else(|| {
            decode_error(format!("PSD RLE data is missing channel {channel}"))
        })?;
        let end = *self.channel_starts.get(channel + 1).ok_or_else(|| {
            decode_error(format!("PSD RLE data is missing channel {channel}"))
        })?;
        let mut offset = start;
        for row in 0..self.height {
            let entry = (channel * self.height + row) * 2;
            let compressed_len = usize::from(u16::from_be_bytes([
                self.row_table[entry],
                self.row_table[entry + 1],
            ]));
            let row_end = offset
                .checked_add(compressed_len)
                .ok_or_else(|| decode_error("PSD RLE row offset overflows".to_string()))?;
            let compressed = self.rle_data.get(offset..row_end).ok_or_else(|| {
                decode_error(format!(
                    "truncated PSD RLE data for channel {channel} row {row}"
                ))
            })?;
            decode_packbits_row(compressed, self.row_bytes, scratch, channel, row)?;
            consume(row, &*scratch);
            offset = row_end;
        }
        if offset != end {
            return Err(decode_error(format!(
                "PSD RLE row lengths disagree with data for channel {channel}"
            )));
        }
        Ok(())
    }
}

fn decode_packbits_row(
    compressed: &[u8],
    expected: usize,
    output: &mut [u8],
    channel: usize,
    row: usize,
) -> Result<(), CodecError> {
    if output.len() != expected {
        return Err(decode_error(
            "internal PSD RLE row buffer mismatch".to_string(),
        ));
    }
    let mut source = 0usize;
    let mut destination = 0usize;
    while source < compressed.len() {
        let control = compressed[source];
        source += 1;
        if control < 0x80 {
            let count = usize::from(control) + 1;
            let literal_end = source.checked_add(count).ok_or_else(|| {
                decode_error(format!(
                    "PSD RLE literal run overflows in channel {channel} row {row}"
                ))
            })?;
            let literal = compressed.get(source..literal_end).ok_or_else(|| {
                decode_error(format!(
                    "truncated PSD RLE literal run in channel {channel} row {row}"
                ))
            })?;
            let end = destination
                .checked_add(count)
                .filter(|&value| value <= expected)
                .ok_or_else(|| {
                    decode_error(format!(
                        "PSD RLE row {row} channel {channel} overflows the {expected}-byte row"
                    ))
                })?;
            output[destination..end].copy_from_slice(literal);
            source = literal_end;
            destination = end;
        } else if control > 0x80 {
            let count = 257 - usize::from(control);
            let value = *compressed.get(source).ok_or_else(|| {
                decode_error(format!(
                    "truncated PSD RLE repeat run in channel {channel} row {row}"
                ))
            })?;
            source += 1;
            let end = destination
                .checked_add(count)
                .filter(|&value| value <= expected)
                .ok_or_else(|| {
                    decode_error(format!(
                        "PSD RLE row {row} channel {channel} overflows the {expected}-byte row"
                    ))
                })?;
            output[destination..end].fill(value);
            destination = end;
        }
    }
    if destination != expected {
        return Err(decode_error(format!(
            "PSD RLE row {row} channel {channel} decoded {destination} of {expected} bytes"
        )));
    }
    Ok(())
}

/// Decode a PSD v1 composite image into an RGBA8 frame with straight alpha.
///
/// The header, section bounds, compression, dimensions, and image-data length
/// (including the RLE row-length table and exact payload length) are validated
/// before the RGBA output buffer is allocated. Layers, resources, and color
/// mode data are skipped; only the flattened composite is decoded. Malformed,
/// truncated, overflowing, or trailing data returns `CodecError::Decode`;
/// unsupported versions, modes, depths, compressions, and resource limits
/// return `CodecError::Unsupported`.
pub fn decode_psd(bytes: &[u8]) -> Result<Frame, CodecError> {
    let info = parse_psd_info(bytes)?;
    let image_data = bytes
        .get(info.data_offset..)
        .ok_or_else(|| decode_error("truncated PSD image data".to_string()))?;
    let raster = PsdRaster::new(&info.header, info.compression, image_data)?;
    let pixels = usize::try_from(info.header.pixels)
        .map_err(|_| CodecError::Unsupported("PSD pixel count overflows usize".to_string()))?;
    let output_len = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PSD RGBA output size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    let mut scratch = vec![0u8; raster.row_bytes];
    let header = &info.header;
    let channels = usize::from(header.channels);
    let has_alpha = header.color_mode.has_alpha_channel(header.channels);
    match header.color_mode {
        PsdColorMode::Rgb => {
            for target_offset in 0..3 {
                raster.write_channel(
                    target_offset,
                    &mut rgba,
                    target_offset,
                    &mut scratch,
                )?;
            }
            if has_alpha {
                raster.write_channel(3, &mut rgba, 3, &mut scratch)?;
            } else {
                for channel in 3..channels {
                    raster.validate_channel(channel, &mut scratch)?;
                }
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel[3] = 255;
                }
            }
        }
        PsdColorMode::Grayscale => {
            raster.write_channel(0, &mut rgba, 0, &mut scratch)?;
            if has_alpha {
                raster.write_channel(1, &mut rgba, 3, &mut scratch)?;
            } else {
                for channel in 1..channels {
                    raster.validate_channel(channel, &mut scratch)?;
                }
            }
            for pixel in rgba.chunks_exact_mut(4) {
                let gray = pixel[0];
                pixel[1] = gray;
                pixel[2] = gray;
                if !has_alpha {
                    pixel[3] = 255;
                }
            }
        }
        PsdColorMode::Cmyk => {
            for target_offset in 0..4 {
                raster.write_channel(
                    target_offset,
                    &mut rgba,
                    target_offset,
                    &mut scratch,
                )?;
            }
            for pixel in rgba.chunks_exact_mut(4) {
                let c = u16::from(pixel[0]);
                let m = u16::from(pixel[1]);
                let y = u16::from(pixel[2]);
                let k = u16::from(pixel[3]);
                let inverse_k = 255u16 - k;
                pixel[0] = (((255u16 - c) * inverse_k + 127) / 255) as u8;
                pixel[1] = (((255u16 - m) * inverse_k + 127) / 255) as u8;
                pixel[2] = (((255u16 - y) * inverse_k + 127) / 255) as u8;
                pixel[3] = 255;
            }
            if has_alpha {
                raster.write_channel(4, &mut rgba, 3, &mut scratch)?;
            } else {
                for channel in 4..channels {
                    raster.validate_channel(channel, &mut scratch)?;
                }
            }
        }
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic minimal PSD v1 RGB8/RGBA8 file.
///
/// Encoding writes the `8BPS` signature, version 1, zeroed reserved bytes,
/// depth 8, color mode 3 (RGB), empty color mode data/image resources/layer
/// and mask sections, Raw compression, and channel-planar samples. Frames
/// with every alpha byte equal to 255 use 3 channels (opaque RGB); frames
/// with any non-opaque alpha use 4 channels with channel 4 as straight alpha.
/// The output is lossless for RGBA8 and roundtrips exactly through
/// `decode_psd`. Bounded to 256 MiB output, 16,384 pixels per side, and 64 Mi
/// pixels; oversized frames or output return `CodecError::Unsupported`.
pub fn encode_psd(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "PSD dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_PSD_DIMENSION || height > MAX_PSD_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "PSD dimensions exceed the {MAX_PSD_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("PSD pixel count overflows".to_string()))?;
    if pixels > MAX_PSD_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PSD dimensions exceed the {MAX_PSD_PIXELS}-pixel limit"
        )));
    }
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("PSD pixel count overflows usize".to_string()))?;
    let expected_rgba_bytes = pixel_count
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PSD RGBA size overflows".to_string()))?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "PSD frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let has_alpha = rgba.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let channels: u16 = if has_alpha { 4 } else { 3 };
    let data_bytes = pixel_count
        .checked_mul(usize::from(channels))
        .ok_or_else(|| CodecError::Unsupported("PSD output size overflows".to_string()))?;
    let total_bytes = PSD_HEADER_BYTES
        .checked_add(12)
        .and_then(|value| value.checked_add(2))
        .and_then(|value| value.checked_add(data_bytes))
        .ok_or_else(|| CodecError::Unsupported("PSD output size overflows".to_string()))?;
    if total_bytes > MAX_PSD_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PSD output exceeds the {MAX_PSD_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut bytes = Vec::with_capacity(total_bytes);
    bytes.extend_from_slice(PSD_SIGNATURE);
    bytes.extend_from_slice(&PSD_VERSION.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 6]);
    bytes.extend_from_slice(&channels.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&8u16.to_be_bytes());
    bytes.extend_from_slice(&COLOR_MODE_RGB.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 12]);
    bytes.extend_from_slice(&COMPRESSION_RAW.to_be_bytes());
    for channel in 0..usize::from(channels) {
        for pixel_index in 0..pixel_count {
            bytes.push(rgba[pixel_index * 4 + channel]);
        }
    }
    debug_assert_eq!(bytes.len(), total_bytes);
    Ok(bytes)
}

/// Probe a PSD stream without allocating its pixels.
pub(crate) fn probe_psd(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let info = parse_psd_info(bytes)?;
    let header = info.header;
    let mut media = MediaInfo::empty(ContainerFormat::Psd);
    media.width = Some(header.width);
    media.height = Some(header.height);
    media.frame_count = Some(1);
    media.has_video = true;
    media.video_codec = Some("psd".to_string());
    media.image_bits_per_channel = Some(if header.depth == 16 { 16 } else { 8 });
    media.image_channels = Some(
        u8::try_from(header.channels)
            .map_err(|_| decode_error("PSD channel count overflows u8".to_string()))?,
    );
    media.image_color_type = Some(header.color_mode.color_type(header.channels).to_string());
    media.image_color_mode = Some(header.color_mode.name().to_string());
    media.image_compression = Some(compression_label(info.compression).to_string());
    Ok(media)
}