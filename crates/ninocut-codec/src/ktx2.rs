//! Native KTX2 (Khronos Texture 2.0) image decoder and encoder.
//!
//! Decoding validates the 12-byte KTX2 identifier, the 68-byte header after
//! the identifier, the level index, the bounded level data ranges, and the
//! Khronos Data Format Descriptor (DFD) before allocating pixels. Only
//! uncompressed (`supercompressionScheme == 0`) 2D single-face, non-array,
//! non-3D textures in a small set of 8-bit `vkFormat` values are supported:
//! `R8_UNORM` (9), `R8G8_UNORM` (16), `R8G8B8_UNORM`/`SRGB` (23/29),
//! `B8G8R8_UNORM`/`SRGB` (30/36), `R8G8B8A8_UNORM`/`SRGB` (37/43), and
//! `B8G8R8A8_UNORM`/`SRGB` (44/50). `typeSize` must be 1 (as required for
//! unpacked 8-bit component formats), the DFD must be the Khronos basic
//! RGBSDA block matching the format's bytesPlane and samples, and straight
//! alpha is required. Only level 0 (the base mip) is decoded; trailing mip
//! levels are ignored after their index entries and ranges are validated.
//!
//! BasisLZ, Zstandard, ZLIB, vendor, and other supercompression schemes,
//! `VK_FORMAT_UNDEFINED` (0), other `vkFormat` values, premultiplied-alpha
//! DFD flags, 1D/3D/array/cubemap textures, and resource limit violations
//! return `CodecError::Unsupported`. Malformed or truncated input returns
//! `CodecError::Decode`.
//!
//! Encoding writes a deterministic minimal uncompressed KTX2 with
//! `VK_FORMAT_R8G8B8A8_UNORM` (37), `typeSize` 1, levelCount 1, no
//! supercompression, no KVD/SGD, a 92-byte Khronos basic DFD (4 samples,
//! RGBSDA, BT709 primaries, LINEAR transfer, straight alpha, bytesPlane0 4),
//! and the top mip level only. RGBA pixels are stored straight in R,G,B,A byte
//! order and alpha round-trips exactly.
//!
//! Decoding and encoding are bounded to 256 MiB input/output, 16,384 pixels
//! per side, and 64 Mi pixels.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported KTX2 side length in pixels.
pub const MAX_KTX2_DIMENSION: u32 = 16_384;
/// Maximum supported KTX2 pixel count.
pub const MAX_KTX2_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted KTX2 input size in bytes.
pub const MAX_KTX2_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced KTX2 output size in bytes.
pub const MAX_KTX2_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

/// 12-byte KTX2 file identifier "\u{00AB}KTX 20\u{00BB}\r\n\x1A\n".
pub(crate) const KTX2_IDENTIFIER: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

const KTX2_HEADER_BYTES: usize = 80;
const KTX2_LEVEL_INDEX_ENTRY_BYTES: usize = 24;

const VK_FORMAT_R8_UNORM: u32 = 9;
const VK_FORMAT_R8G8_UNORM: u32 = 16;
const VK_FORMAT_R8G8B8_UNORM: u32 = 23;
const VK_FORMAT_R8G8B8_SRGB: u32 = 29;
const VK_FORMAT_B8G8R8_UNORM: u32 = 30;
const VK_FORMAT_B8G8R8_SRGB: u32 = 36;
const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
const VK_FORMAT_R8G8B8A8_SRGB: u32 = 43;
const VK_FORMAT_B8G8R8A8_UNORM: u32 = 44;
const VK_FORMAT_B8G8R8A8_SRGB: u32 = 50;

const KHR_DF_VENDOR_ID_KHRONOS: u32 = 0;
const KHR_DF_TYPE_BASIC_FORMAT: u32 = 0;
const KHR_DF_MAX_BASIC_VERSION: u32 = 2;
const KHR_DF_MODEL_RGBSDA: u8 = 1;
const KHR_DF_TRANSFER_UNSPECIFIED: u8 = 0;
const KHR_DF_TRANSFER_LINEAR: u8 = 1;
const KHR_DF_TRANSFER_SRGB: u8 = 2;
const KHR_DF_FLAG_ALPHA_PREMULTIPLIED: u8 = 1;
const KHR_DF_SAMPLE_DATATYPE_LINEAR: u8 = 0x10;
const KHR_DF_CHANNEL_RED: u8 = 0;
const KHR_DF_CHANNEL_GREEN: u8 = 1;
const KHR_DF_CHANNEL_BLUE: u8 = 2;
const KHR_DF_CHANNEL_ALPHA: u8 = 15;

const KTX2_ENCODE_SAMPLES: usize = 4;
const KTX2_ENCODE_DFD_BLOCK_BYTES: usize = 24 + 16 * KTX2_ENCODE_SAMPLES;
const KTX2_ENCODE_DFD_BYTES: usize = 4 + KTX2_ENCODE_DFD_BLOCK_BYTES;
const KTX2_ENCODE_DFD_OFFSET: usize = KTX2_HEADER_BYTES + KTX2_LEVEL_INDEX_ENTRY_BYTES;
const KTX2_ENCODE_LEVEL_OFFSET: usize = KTX2_ENCODE_DFD_OFFSET + KTX2_ENCODE_DFD_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ktx2Layout {
    R8,
    R8G8,
    Rgb,
    Bgr,
    Rgba,
    Bgra,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ktx2Format {
    vk_format: u32,
    name: &'static str,
    layout: Ktx2Layout,
    bytes_per_pixel: u8,
    srgb: bool,
}

impl Ktx2Format {
    const fn is_srgb(self) -> bool {
        self.srgb
    }

    fn memory_channels(self) -> &'static [u8] {
        match self.layout {
            Ktx2Layout::R8 => &[KHR_DF_CHANNEL_RED],
            Ktx2Layout::R8G8 => &[KHR_DF_CHANNEL_RED, KHR_DF_CHANNEL_GREEN],
            Ktx2Layout::Rgb => &[
                KHR_DF_CHANNEL_RED,
                KHR_DF_CHANNEL_GREEN,
                KHR_DF_CHANNEL_BLUE,
            ],
            Ktx2Layout::Bgr => &[
                KHR_DF_CHANNEL_BLUE,
                KHR_DF_CHANNEL_GREEN,
                KHR_DF_CHANNEL_RED,
            ],
            Ktx2Layout::Rgba => &[
                KHR_DF_CHANNEL_RED,
                KHR_DF_CHANNEL_GREEN,
                KHR_DF_CHANNEL_BLUE,
                KHR_DF_CHANNEL_ALPHA,
            ],
            Ktx2Layout::Bgra => &[
                KHR_DF_CHANNEL_BLUE,
                KHR_DF_CHANNEL_GREEN,
                KHR_DF_CHANNEL_RED,
                KHR_DF_CHANNEL_ALPHA,
            ],
        }
    }

    fn decode_pixel(self, source: &[u8]) -> [u8; 4] {
        match self.layout {
            Ktx2Layout::R8 => [source[0], 0, 0, 255],
            Ktx2Layout::R8G8 => [source[0], source[1], 0, 255],
            Ktx2Layout::Rgb => [source[0], source[1], source[2], 255],
            Ktx2Layout::Bgr => [source[2], source[1], source[0], 255],
            Ktx2Layout::Rgba => [source[0], source[1], source[2], source[3]],
            Ktx2Layout::Bgra => [source[2], source[1], source[0], source[3]],
        }
    }

    const fn bits_per_pixel(self) -> u16 {
        self.bytes_per_pixel as u16 * 8
    }
}

struct Ktx2Header {
    vk_format: u32,
    type_size: u32,
    width: u32,
    height: u32,
    mip_levels: u32,
    format: Ktx2Format,
    level0_offset: usize,
    level0_length: usize,
}

fn map_vk_format(vk_format: u32) -> Result<Ktx2Format, CodecError> {
    let format = match vk_format {
        VK_FORMAT_R8_UNORM => Ktx2Format {
            vk_format,
            name: "R8_UNORM",
            layout: Ktx2Layout::R8,
            bytes_per_pixel: 1,
            srgb: false,
        },
        VK_FORMAT_R8G8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8_UNORM",
            layout: Ktx2Layout::R8G8,
            bytes_per_pixel: 2,
            srgb: false,
        },
        VK_FORMAT_R8G8B8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8B8_UNORM",
            layout: Ktx2Layout::Rgb,
            bytes_per_pixel: 3,
            srgb: false,
        },
        VK_FORMAT_R8G8B8_SRGB => Ktx2Format {
            vk_format,
            name: "R8G8B8_SRGB",
            layout: Ktx2Layout::Rgb,
            bytes_per_pixel: 3,
            srgb: true,
        },
        VK_FORMAT_B8G8R8_UNORM => Ktx2Format {
            vk_format,
            name: "B8G8R8_UNORM",
            layout: Ktx2Layout::Bgr,
            bytes_per_pixel: 3,
            srgb: false,
        },
        VK_FORMAT_B8G8R8_SRGB => Ktx2Format {
            vk_format,
            name: "B8G8R8_SRGB",
            layout: Ktx2Layout::Bgr,
            bytes_per_pixel: 3,
            srgb: true,
        },
        VK_FORMAT_R8G8B8A8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8B8A8_UNORM",
            layout: Ktx2Layout::Rgba,
            bytes_per_pixel: 4,
            srgb: false,
        },
        VK_FORMAT_R8G8B8A8_SRGB => Ktx2Format {
            vk_format,
            name: "R8G8B8A8_SRGB",
            layout: Ktx2Layout::Rgba,
            bytes_per_pixel: 4,
            srgb: true,
        },
        VK_FORMAT_B8G8R8A8_UNORM => Ktx2Format {
            vk_format,
            name: "B8G8R8A8_UNORM",
            layout: Ktx2Layout::Bgra,
            bytes_per_pixel: 4,
            srgb: false,
        },
        VK_FORMAT_B8G8R8A8_SRGB => Ktx2Format {
            vk_format,
            name: "B8G8R8A8_SRGB",
            layout: Ktx2Layout::Bgra,
            bytes_per_pixel: 4,
            srgb: true,
        },
        0 => {
            return Err(CodecError::Unsupported(
                "KTX2 vkFormat 0 (VK_FORMAT_UNDEFINED) is not supported without a supported supercompression scheme"
                    .to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "KTX2 vkFormat {other} is not supported; supported formats are R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB (37/43), and B8G8R8A8_UNORM/SRGB (44/50)"
            )));
        }
    };
    Ok(format)
}

fn read_u32_le(bytes: &[u8], offset: usize, what: &str) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode(format!("KTX2 {what} offset overflows")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode(format!("truncated KTX2 {what}")))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode(format!("truncated KTX2 {what}")))?;
    Ok(u32::from_le_bytes(array))
}

fn read_u64_le(bytes: &[u8], offset: usize, what: &str) -> Result<u64, CodecError> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| CodecError::Decode(format!("KTX2 {what} offset overflows")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode(format!("truncated KTX2 {what}")))?;
    let array: [u8; 8] = slice
        .try_into()
        .map_err(|_| CodecError::Decode(format!("truncated KTX2 {what}")))?;
    Ok(u64::from_le_bytes(array))
}

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "KTX2 dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_KTX2_DIMENSION || height > MAX_KTX2_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "KTX2 dimensions exceed the {MAX_KTX2_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("KTX2 pixel count overflows".to_string()))?;
    if pixels > MAX_KTX2_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "KTX2 dimensions exceed the {MAX_KTX2_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("KTX2 RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_KTX2_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "KTX2 RGBA output exceeds the {MAX_KTX2_OUTPUT_BYTES}-byte limit"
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

fn required_alignment(bytes_per_pixel: u8) -> usize {
    let bpp = usize::from(bytes_per_pixel);
    // lcm(bpp, 4) for 1..=4 byte texels.
    match bpp {
        1 | 2 | 4 => 4,
        3 => 12,
        _ => 4,
    }
}

fn parse_dfd(dfd: &[u8], format: Ktx2Format) -> Result<(), CodecError> {
    if dfd.len() < 4 {
        return Err(CodecError::Decode(
            "truncated KTX2 DFD (missing dfdTotalSize)".to_string(),
        ));
    }
    let declared_total = read_u32_le(dfd, 0, "DFD")?;
    if declared_total as usize != dfd.len() {
        return Err(CodecError::Decode(format!(
            "KTX2 DFD total size {declared_total} does not match dfdByteLength {}",
            dfd.len()
        )));
    }
    let mut position = 4usize;
    let mut parsed_basic = false;
    while position < dfd.len() {
        if dfd.len() - position < 8 {
            return Err(CodecError::Decode(
                "truncated KTX2 DFD descriptor block".to_string(),
            ));
        }
        let word0 = read_u32_le(dfd, position, "DFD descriptor block")?;
        let word1 = read_u32_le(dfd, position + 4, "DFD descriptor block")?;
        let vendor_id = word0 & 0x1_FFFF;
        let descriptor_type = word0 >> 17;
        let version = word1 & 0xFFFF;
        let block_size = usize::try_from(word1 >> 16)
            .map_err(|_| CodecError::Decode("KTX2 DFD block size overflows".to_string()))?;
        if block_size < 8
            || block_size % 4 != 0
            || block_size > dfd.len() - position
        {
            return Err(CodecError::Decode(format!(
                "KTX2 DFD descriptor block size {block_size} is invalid"
            )));
        }
        if !parsed_basic {
            if vendor_id != KHR_DF_VENDOR_ID_KHRONOS || descriptor_type != KHR_DF_TYPE_BASIC_FORMAT
            {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD must start with a Khronos basic descriptor block (vendorId {vendor_id}, descriptorType {descriptor_type})"
                )));
            }
            if version > KHR_DF_MAX_BASIC_VERSION {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD version {version} is not supported"
                )));
            }
            if block_size < 24 || (block_size - 24) % 16 != 0 {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD basic block size {block_size} is invalid"
                )));
            }
            let model_word = read_u32_le(dfd, position + 8, "DFD basic block")?;
            let color_model = (model_word & 0xFF) as u8;
            let transfer = ((model_word >> 16) & 0xFF) as u8;
            let flags = ((model_word >> 24) & 0xFF) as u8;
            let block_dimensions = read_u32_le(dfd, position + 12, "DFD basic block")?;
            let plane_word0 = read_u32_le(dfd, position + 16, "DFD basic block")?;
            let plane_word1 = read_u32_le(dfd, position + 20, "DFD basic block")?;

            if color_model != KHR_DF_MODEL_RGBSDA {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD color model {color_model} must be RGBSDA (1) for vkFormat {} ({})",
                    format.vk_format, format.name
                )));
            }
            if format.is_srgb() {
                if transfer != KHR_DF_TRANSFER_SRGB {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD transfer function {transfer} must be SRGB (2) for sRGB vkFormat {} ({})",
                        format.vk_format, format.name
                    )));
                }
            } else if transfer == KHR_DF_TRANSFER_SRGB
                || (transfer != KHR_DF_TRANSFER_LINEAR && transfer != KHR_DF_TRANSFER_UNSPECIFIED)
            {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD transfer function {transfer} does not match UNORM vkFormat {} ({})",
                    format.vk_format, format.name
                )));
            }
            if flags & KHR_DF_FLAG_ALPHA_PREMULTIPLIED != 0 {
                return Err(CodecError::Unsupported(
                    "KTX2 premultiplied-alpha DFD flag is not supported (alpha must be straight)"
                        .to_string(),
                ));
            }
            if flags != 0 {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD flags 0x{flags:02X} contain reserved bits"
                )));
            }
            if block_dimensions != 0 {
                return Err(CodecError::Decode(
                    "KTX2 DFD texel block dimensions must be 1x1x1x1 for uncompressed formats"
                        .to_string(),
                ));
            }
            if plane_word0 & 0xFF != u32::from(format.bytes_per_pixel)
                || (plane_word0 >> 8) != 0
                || plane_word1 != 0
            {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD bytesPlane does not match the {}-byte texel size of vkFormat {} ({})",
                    format.bytes_per_pixel, format.vk_format, format.name
                )));
            }

            let sample_count = (block_size - 24) / 16;
            let expected_channels = format.memory_channels();
            if sample_count != expected_channels.len() {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD sample count {sample_count} does not match vkFormat {} ({}) which requires {} samples",
                    format.vk_format,
                    format.name,
                    expected_channels.len()
                )));
            }
            let mut seen_mask = 0u8;
            for sample_index in 0..sample_count {
                let sample_offset = position + 24 + sample_index * 16;
                let sample_word0 = read_u32_le(dfd, sample_offset, "DFD sample")?;
                let sample_word1 = read_u32_le(dfd, sample_offset + 4, "DFD sample")?;
                let lower = read_u32_le(dfd, sample_offset + 8, "DFD sample")?;
                let upper = read_u32_le(dfd, sample_offset + 12, "DFD sample")?;
                let bit_offset = (sample_word0 & 0xFFFF) as usize;
                let bit_length = ((sample_word0 >> 16) & 0xFF) + 1;
                let channel_byte = ((sample_word0 >> 24) & 0xFF) as u8;
                if bit_length != 8 {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD sample {sample_index} bit length must be 8 for 8-bit vkFormat {}",
                        format.name
                    )));
                }
                if bit_offset % 8 != 0 {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD sample {sample_index} bit offset {bit_offset} is not byte-aligned"
                    )));
                }
                let byte_index = bit_offset / 8;
                if byte_index >= expected_channels.len() {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD sample {sample_index} bit offset {bit_offset} is out of range for {}",
                        format.name
                    )));
                }
                let bit = 1u8 << byte_index;
                if seen_mask & bit != 0 {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD contains duplicate samples for texel byte {byte_index}"
                    )));
                }
                seen_mask |= bit;
                let expected_channel = expected_channels[byte_index];
                let qualifiers = if expected_channel == KHR_DF_CHANNEL_ALPHA && format.is_srgb() {
                    KHR_DF_SAMPLE_DATATYPE_LINEAR
                } else {
                    0
                };
                let expected_byte = expected_channel | qualifiers;
                if channel_byte != expected_byte {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD sample {sample_index} channel/qualifiers 0x{channel_byte:02X} does not match expected 0x{expected_byte:02X} for texel byte {byte_index} of {}",
                        format.name
                    )));
                }
                if sample_word1 != 0 {
                    return Err(CodecError::Decode(
                        "KTX2 DFD sample positions must be zero for uncompressed 2D formats"
                            .to_string(),
                    ));
                }
                if lower != 0 || upper != 255 {
                    return Err(CodecError::Decode(format!(
                        "KTX2 DFD sample {sample_index} range must be 0..=255 for 8-bit normalized {}",
                        format.name
                    )));
                }
            }
            let expected_mask = (1u8 << expected_channels.len()) - 1;
            if seen_mask != expected_mask {
                return Err(CodecError::Decode(
                    "KTX2 DFD samples do not cover every texel byte".to_string(),
                ));
            }
            parsed_basic = true;
        }
        position += block_size;
    }
    if !parsed_basic {
        return Err(CodecError::Decode(
            "KTX2 DFD is missing a basic descriptor block".to_string(),
        ));
    }
    Ok(())
}

fn validate_kvd(kvd: &[u8]) -> Result<(), CodecError> {
    let mut position = 0usize;
    while position < kvd.len() {
        if kvd.len() - position < 4 {
            return Err(CodecError::Decode(
                "truncated KTX2 key/value data".to_string(),
            ));
        }
        let length = read_u32_le(kvd, position, "key/value data")? as usize;
        position += 4;
        if length < 2 {
            return Err(CodecError::Decode(format!(
                "KTX2 key/value entry length {length} must be at least 2"
            )));
        }
        let padded = length
            .checked_add(3)
            .map(|value| value & !3)
            .ok_or_else(|| CodecError::Decode("KTX2 key/value entry length overflows".to_string()))?;
        if padded > kvd.len() - position {
            return Err(CodecError::Decode(
                "truncated KTX2 key/value data".to_string(),
            ));
        }
        let entry = &kvd[position..position + length];
        let nul = entry.iter().position(|byte| *byte == 0).ok_or_else(|| {
            CodecError::Decode("KTX2 key/value key is missing its NUL terminator".to_string())
        })?;
        if nul == 0 {
            return Err(CodecError::Decode(
                "KTX2 key/value key must not be empty".to_string(),
            ));
        }
        if std::str::from_utf8(&entry[..nul]).is_err() {
            return Err(CodecError::Decode(
                "KTX2 key/value key is not valid UTF-8".to_string(),
            ));
        }
        if kvd[position + length..position + padded]
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err(CodecError::Decode(
                "KTX2 key/value padding bytes must be zero".to_string(),
            ));
        }
        position += padded;
    }
    Ok(())
}

fn parse_ktx2(bytes: &[u8]) -> Result<Ktx2Header, CodecError> {
    if bytes.len() > MAX_KTX2_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "KTX2 input exceeds the {MAX_KTX2_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < KTX2_IDENTIFIER.len() {
        return Err(CodecError::Decode(
            "truncated KTX2 identifier".to_string(),
        ));
    }
    if bytes[..KTX2_IDENTIFIER.len()] != KTX2_IDENTIFIER {
        return Err(CodecError::Decode(
            "not a KTX2 stream (invalid KTX 20 identifier)".to_string(),
        ));
    }
    if bytes.len() < KTX2_HEADER_BYTES {
        return Err(CodecError::Decode("truncated KTX2 header".to_string()));
    }
    let vk_format = read_u32_le(bytes, 12, "header")?;
    let type_size = read_u32_le(bytes, 16, "header")?;
    let width = read_u32_le(bytes, 20, "header")?;
    let height = read_u32_le(bytes, 24, "header")?;
    let depth = read_u32_le(bytes, 28, "header")?;
    let layer_count = read_u32_le(bytes, 32, "header")?;
    let face_count = read_u32_le(bytes, 36, "header")?;
    let level_count = read_u32_le(bytes, 40, "header")?;
    let supercompression_scheme = read_u32_le(bytes, 44, "header")?;
    let dfd_offset = read_u32_le(bytes, 48, "header")?;
    let dfd_length = read_u32_le(bytes, 52, "header")?;
    let kvd_offset = read_u32_le(bytes, 56, "header")?;
    let kvd_length = read_u32_le(bytes, 60, "header")?;
    let sgd_offset = read_u64_le(bytes, 64, "header")?;
    let sgd_length = read_u64_le(bytes, 72, "header")?;

    match supercompression_scheme {
        0 => {}
        1 => {
            return Err(CodecError::Unsupported(
                "KTX2 BasisLZ supercompression is not supported".to_string(),
            ));
        }
        2 => {
            return Err(CodecError::Unsupported(
                "KTX2 Zstandard supercompression is not supported".to_string(),
            ));
        }
        3 => {
            return Err(CodecError::Unsupported(
                "KTX2 ZLIB supercompression is not supported".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "KTX2 supercompression scheme {other} is not supported"
            )));
        }
    }

    if width == 0 {
        return Err(CodecError::Decode(
            "KTX2 pixelWidth must be greater than zero".to_string(),
        ));
    }
    if height == 0 {
        return Err(CodecError::Unsupported(
            "KTX2 1D textures (pixelHeight 0) are not supported".to_string(),
        ));
    }
    if depth != 0 {
        return Err(CodecError::Unsupported(format!(
            "KTX2 3D/volume textures (pixelDepth {depth}) are not supported"
        )));
    }
    if layer_count != 0 {
        return Err(CodecError::Unsupported(format!(
            "KTX2 array textures (layerCount {layer_count}) are not supported"
        )));
    }
    match face_count {
        1 => {}
        6 => {
            return Err(CodecError::Unsupported(
                "KTX2 cubemaps (faceCount 6) are not supported".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Decode(format!(
                "KTX2 faceCount {other} is invalid (must be 1 or 6)"
            )));
        }
    }
    let pixels = validate_dimensions(width, height).map_err(map_dimension_error)?;
    let format = map_vk_format(vk_format)?;
    if type_size != 1 {
        return Err(CodecError::Decode(format!(
            "KTX2 typeSize {type_size} must be 1 for vkFormat {} ({})",
            format.vk_format, format.name
        )));
    }

    let max_dimension = width.max(height);
    let max_levels = 32 - max_dimension.leading_zeros();
    if level_count > max_levels {
        return Err(CodecError::Decode(format!(
            "KTX2 levelCount {level_count} exceeds the maximum {max_levels} for {width}x{height}"
        )));
    }
    let mip_levels = level_count.max(1);
    let level_index_end = KTX2_HEADER_BYTES
        .checked_add(
            usize::try_from(mip_levels)
                .map_err(|_| CodecError::Decode("KTX2 level count overflows".to_string()))?
                .checked_mul(KTX2_LEVEL_INDEX_ENTRY_BYTES)
                .ok_or_else(|| {
                    CodecError::Decode("KTX2 level index size overflows".to_string())
                })?,
        )
        .ok_or_else(|| CodecError::Decode("KTX2 level index size overflows".to_string()))?;

    let dfd_start = usize::try_from(dfd_offset)
        .map_err(|_| CodecError::Decode("KTX2 DFD offset overflows".to_string()))?;
    if dfd_start != level_index_end {
        return Err(CodecError::Decode(format!(
            "KTX2 DFD offset {dfd_offset} must equal {level_index_end} (immediately after the level index)"
        )));
    }
    if dfd_length < 4 {
        return Err(CodecError::Decode(format!(
            "KTX2 DFD length {dfd_length} is too small"
        )));
    }
    let dfd_length_usize = usize::try_from(dfd_length)
        .map_err(|_| CodecError::Decode("KTX2 DFD length overflows".to_string()))?;
    let dfd_end = dfd_start
        .checked_add(dfd_length_usize)
        .ok_or_else(|| CodecError::Decode("KTX2 DFD range overflows".to_string()))?;
    let dfd_bytes = bytes
        .get(dfd_start..dfd_end)
        .ok_or_else(|| CodecError::Decode("truncated KTX2 DFD".to_string()))?;
    parse_dfd(dfd_bytes, format)?;

    let mut metadata_end = dfd_end;
    if kvd_length == 0 {
        if kvd_offset != 0 {
            return Err(CodecError::Decode(
                "KTX2 kvdByteOffset must be 0 when kvdByteLength is 0".to_string(),
            ));
        }
    } else {
        if kvd_offset == 0 {
            return Err(CodecError::Decode(
                "KTX2 kvdByteOffset must be non-zero when kvdByteLength is non-zero".to_string(),
            ));
        }
        let kvd_start = usize::try_from(kvd_offset)
            .map_err(|_| CodecError::Decode("KTX2 key/value offset overflows".to_string()))?;
        if kvd_start != dfd_end {
            return Err(CodecError::Decode(format!(
                "KTX2 key/value data offset {kvd_offset} must immediately follow the DFD at {dfd_end}"
            )));
        }
        let kvd_length_usize = usize::try_from(kvd_length)
            .map_err(|_| CodecError::Decode("KTX2 key/value length overflows".to_string()))?;
        let kvd_end = kvd_start
            .checked_add(kvd_length_usize)
            .ok_or_else(|| CodecError::Decode("KTX2 key/value range overflows".to_string()))?;
        let kvd_bytes = bytes
            .get(kvd_start..kvd_end)
            .ok_or_else(|| CodecError::Decode("truncated KTX2 key/value data".to_string()))?;
        validate_kvd(kvd_bytes)?;
        metadata_end = kvd_end;
    }
    if sgd_length != 0 {
        return Err(CodecError::Decode(
            "KTX2 supercompression global data is not allowed when supercompressionScheme is 0"
                .to_string(),
        ));
    }
    if sgd_offset != 0 {
        return Err(CodecError::Decode(
            "KTX2 sgdByteOffset must be 0 when sgdByteLength is 0".to_string(),
        ));
    }

    let alignment = required_alignment(format.bytes_per_pixel);
    let mut seen_ranges: Vec<(usize, usize)> = Vec::new();
    let mut level0_offset = 0usize;
    let mut level0_length = 0usize;
    let level0_expected = pixels
        .checked_mul(u64::from(format.bytes_per_pixel))
        .ok_or_else(|| CodecError::Unsupported("KTX2 level 0 size overflows".to_string()))?;
    for level in 0..mip_levels {
        let entry_offset = KTX2_HEADER_BYTES
            + usize::try_from(level)
                .map_err(|_| CodecError::Decode("KTX2 level index overflows".to_string()))?
                * KTX2_LEVEL_INDEX_ENTRY_BYTES;
        let byte_offset = read_u64_le(bytes, entry_offset, "level index")?;
        let byte_length = read_u64_le(bytes, entry_offset + 8, "level index")?;
        let uncompressed_length = read_u64_le(bytes, entry_offset + 16, "level index")?;
        if byte_length != uncompressed_length {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} byteLength {byte_length} must equal uncompressedByteLength {uncompressed_length} for uncompressed textures"
            )));
        }
        if byte_length == 0 {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} byteLength must be positive"
            )));
        }
        if level == 0 && byte_length != level0_expected {
            return Err(CodecError::Decode(format!(
                "KTX2 level 0 data size {byte_length} does not match expected {level0_expected} bytes for {} ({width}x{height})",
                format.name
            )));
        }
        let start = usize::try_from(byte_offset)
            .map_err(|_| CodecError::Decode(format!("KTX2 level {level} byteOffset overflows")))?;
        let length = usize::try_from(byte_length)
            .map_err(|_| CodecError::Decode(format!("KTX2 level {level} byteLength overflows")))?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode(format!("KTX2 level {level} range overflows")))?;
        if start < metadata_end {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} data at offset {start} overlaps the header, level index, DFD, or metadata"
            )));
        }
        if end > bytes.len() {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} data at offset {start} length {length} is truncated or exceeds file bounds"
            )));
        }
        if start % alignment != 0 {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} byteOffset {start} is not aligned to {alignment} bytes"
            )));
        }
        for &(previous_start, previous_end) in &seen_ranges {
            if start < previous_end && previous_start < end {
                return Err(CodecError::Decode(format!(
                    "KTX2 level {level} data range overlaps another level"
                )));
            }
        }
        seen_ranges.push((start, end));
        if level == 0 {
            level0_offset = start;
            level0_length = length;
        }
    }

    Ok(Ktx2Header {
        vk_format,
        type_size,
        width,
        height,
        mip_levels,
        format,
        level0_offset,
        level0_length,
    })
}

/// Decode a KTX2 stream into an RGBA8 frame (straight alpha).
///
/// Only level 0 (the base mip) is decoded; trailing mip levels are ignored
/// after their level index entries and bounds are validated. Compressed
/// supercompression schemes, unsupported formats, cubemaps, arrays, 3D/1D
/// textures, premultiplied alpha, and resource limit violations return
/// `CodecError::Unsupported`. Malformed or truncated input returns
/// `CodecError::Decode`.
pub fn decode_ktx2(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_ktx2(bytes)?;
    let pixels = validate_dimensions(header.width, header.height).map_err(map_dimension_error)?;
    let output_bytes = usize::try_from(
        pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Decode("KTX2 RGBA output size overflows".to_string()))?,
    )
    .map_err(|_| CodecError::Decode("KTX2 RGBA output size overflows".to_string()))?;
    let data_end = header
        .level0_offset
        .checked_add(header.level0_length)
        .ok_or_else(|| CodecError::Decode("KTX2 level 0 range overflows".to_string()))?;
    let data = bytes
        .get(header.level0_offset..data_end)
        .ok_or_else(|| CodecError::Decode("truncated KTX2 level 0 data".to_string()))?;
    let bytes_per_pixel = usize::from(header.format.bytes_per_pixel);
    let expected_data_length = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(bytes_per_pixel))
        .ok_or_else(|| CodecError::Decode("KTX2 level 0 size overflows".to_string()))?;
    if data.len() != expected_data_length {
        return Err(CodecError::Decode(
            "KTX2 level 0 data size does not match dimensions".to_string(),
        ));
    }
    let mut rgba = vec![0u8; output_bytes];
    let mut destination = 0usize;
    for source in data.chunks_exact(bytes_per_pixel) {
        let pixel = header.format.decode_pixel(source);
        rgba[destination..destination + 4].copy_from_slice(&pixel);
        destination += 4;
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn push_u32_le(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push_u64_le(bytes: &mut Vec<u8>, value: u64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

/// Encode an RGBA8 frame as a deterministic uncompressed KTX2
/// (`VK_FORMAT_R8G8B8A8_UNORM`, 37) with straight alpha.
///
/// The encoder writes a minimal valid file: 80-byte header, one 24-byte level
/// index entry, a 92-byte Khronos basic DFD (RGBSDA, BT709 primaries, LINEAR
/// transfer, straight alpha, four 8-bit samples), no key/value data, no
/// supercompression global data, and level 0 (top mip) only. Alpha
/// round-trips exactly. The output is bounded to 256 MiB including the
/// 196-byte header/index/DFD prefix (so maximum-pixel frames may fail the
/// total output bound), 16,384 pixels per side, and 64 Mi pixels; oversize
/// frames return `CodecError::Unsupported`.
pub fn encode_ktx2(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions(width, height)?;
    let rgba = frame.rgba();
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::InvalidFrame("KTX2 RGBA size overflows".to_string()))?;
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "KTX2 frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let pixel_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("KTX2 output size overflows".to_string()))?;
    let total_bytes = (KTX2_ENCODE_LEVEL_OFFSET as u64)
        .checked_add(pixel_bytes)
        .ok_or_else(|| CodecError::Unsupported("KTX2 output size overflows".to_string()))?;
    if total_bytes > MAX_KTX2_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "KTX2 output exceeds the {MAX_KTX2_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("KTX2 output size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(&KTX2_IDENTIFIER);
    push_u32_le(&mut bytes, VK_FORMAT_R8G8B8A8_UNORM);
    push_u32_le(&mut bytes, 1); // typeSize
    push_u32_le(&mut bytes, width);
    push_u32_le(&mut bytes, height);
    push_u32_le(&mut bytes, 0); // pixelDepth
    push_u32_le(&mut bytes, 0); // layerCount
    push_u32_le(&mut bytes, 1); // faceCount
    push_u32_le(&mut bytes, 1); // levelCount
    push_u32_le(&mut bytes, 0); // supercompressionScheme
    push_u32_le(&mut bytes, KTX2_ENCODE_DFD_OFFSET as u32); // dfdByteOffset
    push_u32_le(&mut bytes, KTX2_ENCODE_DFD_BYTES as u32); // dfdByteLength
    push_u32_le(&mut bytes, 0); // kvdByteOffset
    push_u32_le(&mut bytes, 0); // kvdByteLength
    push_u64_le(&mut bytes, 0); // sgdByteOffset
    push_u64_le(&mut bytes, 0); // sgdByteLength
    push_u64_le(&mut bytes, KTX2_ENCODE_LEVEL_OFFSET as u64);
    push_u64_le(&mut bytes, pixel_bytes);
    push_u64_le(&mut bytes, pixel_bytes);
    push_u32_le(&mut bytes, KTX2_ENCODE_DFD_BYTES as u32); // dfdTotalSize
    push_u32_le(&mut bytes, 0); // vendorId 0, descriptorType 0 (basic)
    push_u32_le(
        &mut bytes,
        2 | ((KTX2_ENCODE_DFD_BLOCK_BYTES as u32) << 16), // version 2, descriptorBlockSize
    );
    push_u32_le(
        &mut bytes,
        u32::from(KHR_DF_MODEL_RGBSDA)
            | (1u32 << 8) // BT709 primaries
            | (u32::from(KHR_DF_TRANSFER_LINEAR) << 16)
            | (0u32 << 24), // straight alpha
    );
    push_u32_le(&mut bytes, 0); // texelBlockDimension 0..3 = 1x1x1x1
    push_u32_le(&mut bytes, 4); // bytesPlane0 = 4, bytesPlane1..3 = 0
    push_u32_le(&mut bytes, 0); // bytesPlane4..7 = 0
    let samples = [
        (0u32, u32::from(KHR_DF_CHANNEL_RED)),
        (8, u32::from(KHR_DF_CHANNEL_GREEN)),
        (16, u32::from(KHR_DF_CHANNEL_BLUE)),
        (24, u32::from(KHR_DF_CHANNEL_ALPHA)),
    ];
    for (bit_offset, channel) in samples {
        push_u32_le(
            &mut bytes,
            bit_offset | (7u32 << 16) | (channel << 24), // bitLength 8 encoded as 7
        );
        push_u32_le(&mut bytes, 0); // samplePosition
        push_u32_le(&mut bytes, 0); // sampleLower
        push_u32_le(&mut bytes, 255); // sampleUpper
    }
    bytes.extend_from_slice(rgba);
    Ok(bytes)
}

/// Probe a KTX2 stream without allocating its pixels.
pub(crate) fn probe_ktx2(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_ktx2(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Ktx2);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("ktx2".to_string());
    info.image_vk_format = Some(header.vk_format);
    info.image_type_size = Some(header.type_size);
    info.image_mip_levels = Some(header.mip_levels);
    info.video_bits_per_pixel = Some(header.format.bits_per_pixel());
    Ok(info)
}
