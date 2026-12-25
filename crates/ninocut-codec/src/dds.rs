//! Native DDS (DirectDraw Surface) image decoder and encoder.
//!
//! Decoding validates the 4-byte magic, the 124-byte base header, the
//! 32-byte pixel format, header flags/caps/reserved fields, bounded dimensions,
//! and the bounded top-level mip size before allocating pixels. Only the
//! top-level mip level (level 0) is decoded; trailing mip levels are ignored.
//! Cubemaps, volume textures, texture arrays, DX10 1D/3D resources, and
//! premultiplied-alpha DX10 textures return typed `unsupported` errors.
//!
//! Legacy pixel formats:
//! - Uncompressed `DDPF_RGB` with 8/16/24/32-bit pixels and contiguous,
//!   non-overlapping R/G/B masks plus an optional `DDPF_ALPHAPIXELS` alpha
//!   mask (covers A8R8G8B8, X8R8G8B8, A8B8G8R8, X8B8G8R8, R8G8B8, B8G8R8,
//!   R5G6B5, A1R5G5B5, X1R5G5B5, A4R4G4B4, X4R4G4B4, and generic contiguous
//!   masks). Missing alpha mask is opaque (255). Channels are scaled to 8 bits
//!   with deterministic integer rounding: `(value * 255 + max / 2) / max`.
//! - `DDPF_LUMINANCE` 8-bit L8 (expanded to opaque gray RGBA).
//! - `DDPF_ALPHA` 8-bit A8 (decoded to RGBA `[0, 0, 0, a]`; accepts
//!   either A mask `0xFF` or all-zero masks, where the low byte is alpha).
//! - FourCC `DXT1` (BC1, 4 bpp, including the 1-bit transparent mode),
//!   `DXT3` (BC2, 8 bpp, explicit 4-bit alpha), `DXT5` (BC3, 8 bpp,
//!   interpolated alpha), `ATI1`/`BC4U` (BC4 UNORM, 4 bpp, one 8-byte block
//!   decoded to `[r, 0, 0, 255]`), and `ATI2`/`BC5U` (BC5 UNORM, 8 bpp,
//!   two BC4 blocks decoded to `[r, g, 0, 255]`). Signed `BC4S` is rejected as
//!   unsupported. BC2/BC3 color blocks always use the 4-color BC1 mode. Block
//!   grids crop dimensions not divisible by four and require every block
//!   byte to be present.
//! - `DX10` extended header with DXGI formats `R8G8B8A8_UNORM` (28),
//!   `R8G8B8A8_UNORM_SRGB` (29), `B8G8R8A8_UNORM` (87),
//!   `B8G8R8X8_UNORM` (88), `B8G8R8A8_UNORM_SRGB` (91),
//!   `B8G8R8X8_UNORM_SRGB` (93), `BC1_UNORM` (71), `BC1_UNORM_SRGB` (72),
//!   `BC2_UNORM` (74), `BC2_UNORM_SRGB` (75), `BC3_UNORM` (77),
//!   `BC3_UNORM_SRGB` (78), `BC4_UNORM` (80), `BC5_UNORM` (83),
//!   `BC6H_UF16` (95), `BC6H_SF16` (96), `BC7_UNORM` (98), and
//!   `BC7_UNORM_SRGB` (99). Signed `BC4_SNORM` (81) and `BC5_SNORM` (84) are
//!   rejected as unsupported. DX10 resource dimension must be `TEXTURE2D`
//!   (3), array size must be 1, cubemaps are rejected, and alpha mode
//!   `OPAQUE` forces output alpha 255 for uncompressed formats and
//!   BC1/BC2/BC3/BC7 block formats (BC4/BC5/BC6H are already opaque).
//!
//! BC7 supports all eight modes (1/2/3-subset partitions, P-bits, component
//! rotation, mode 4 index selection) and decodes to straight-alpha RGBA8;
//! the reserved all-zero mode decodes to transparent black. BC6H supports
//! all fourteen endpoint modes (2-subset modes with the 32 partition sets,
//! 1-subset modes 11-14), UF16/SF16 delta sign extension, inverse transforms,
//! unquantization, and 3/4-bit index interpolation; decoded half-float RGB
//! converts linearly to sRGB RGBA8 with values <= 0/NaN clipped to 0 and
//! values >= 1/infinity clipped to 255, alpha 255, and reserved modes decode
//! to opaque black.
//!
//! Encoding writes a deterministic uncompressed 128-byte-header DDS with
//! A8R8G8B8 masks (R 0x00FF0000, G 0x0000FF00, B 0x000000FF, A 0xFF000000),
//! 32-bit BGRA pixel bytes, `DDSD_PITCH` row pitch `width * 4`, mip count 1,
//! and `DDSCAPS_TEXTURE`. Alpha round-trips exactly (straight alpha).
//!
//! Decoding and encoding are bounded to 256 MiB input/output, 16,384 pixels
//! per side, and 64 Mi pixels. Malformed or truncated input returns
//! `CodecError::Decode`; unsupported formats/features and resource limits
//! return `CodecError::Unsupported`.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported DDS side length in pixels.
pub const MAX_DDS_DIMENSION: u32 = 16_384;
/// Maximum supported DDS pixel count.
pub const MAX_DDS_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted DDS input size in bytes.
pub const MAX_DDS_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced DDS output size in bytes.
pub const MAX_DDS_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const DDS_MAGIC: &[u8; 4] = b"DDS ";
const DDS_HEADER_SIZE: u32 = 124;
const DDS_PIXELFORMAT_SIZE: u32 = 32;
const DDS_BASE_HEADER_BYTES: usize = 128;
const DDS_DX10_HEADER_BYTES: usize = 20;

const DDSD_CAPS: u32 = 0x1;
const DDSD_HEIGHT: u32 = 0x2;
const DDSD_WIDTH: u32 = 0x4;
const DDSD_PITCH: u32 = 0x8;
const DDSD_PIXELFORMAT: u32 = 0x1000;
const DDSD_MIPMAPCOUNT: u32 = 0x2_0000;
const DDSD_LINEARSIZE: u32 = 0x8_0000;
const DDSD_DEPTH: u32 = 0x80_0000;
const DDS_REQUIRED_FLAGS: u32 = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT;
const DDS_KNOWN_FLAGS: u32 = DDSD_CAPS
    | DDSD_HEIGHT
    | DDSD_WIDTH
    | DDSD_PITCH
    | DDSD_PIXELFORMAT
    | DDSD_MIPMAPCOUNT
    | DDSD_LINEARSIZE
    | DDSD_DEPTH;

const DDPF_ALPHAPIXELS: u32 = 0x1;
const DDPF_ALPHA: u32 = 0x2;
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;
const DDPF_YUV: u32 = 0x200;
const DDPF_LUMINANCE: u32 = 0x2_0000;
const DDPF_KNOWN_FLAGS: u32 =
    DDPF_ALPHAPIXELS | DDPF_ALPHA | DDPF_FOURCC | DDPF_RGB | DDPF_YUV | DDPF_LUMINANCE;

const DDSCAPS_COMPLEX: u32 = 0x8;
const DDSCAPS_TEXTURE: u32 = 0x1000;
const DDSCAPS_MIPMAP: u32 = 0x40_0000;
const DDSCAPS_KNOWN_FLAGS: u32 = DDSCAPS_COMPLEX | DDSCAPS_TEXTURE | DDSCAPS_MIPMAP;

const FOURCC_DXT1: u32 = u32::from_le_bytes(*b"DXT1");
const FOURCC_DXT3: u32 = u32::from_le_bytes(*b"DXT3");
const FOURCC_DXT5: u32 = u32::from_le_bytes(*b"DXT5");
const FOURCC_ATI1: u32 = u32::from_le_bytes(*b"ATI1");
const FOURCC_BC4U: u32 = u32::from_le_bytes(*b"BC4U");
const FOURCC_BC4S: u32 = u32::from_le_bytes(*b"BC4S");
const FOURCC_ATI2: u32 = u32::from_le_bytes(*b"ATI2");
const FOURCC_BC5U: u32 = u32::from_le_bytes(*b"BC5U");
const FOURCC_DX10: u32 = u32::from_le_bytes(*b"DX10");

const DX10_MISC_TEXTURECUBE: u32 = 0x4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DdsRgbMode {
    Rgb,
    Luminance,
    Alpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DdsRgbFormat {
    r_mask: u32,
    g_mask: u32,
    b_mask: u32,
    a_mask: u32,
    bit_count: u32,
    bytes_per_pixel: usize,
    force_opaque: bool,
    mode: DdsRgbMode,
}

const DDS_LUT_MAX_BITS: u32 = 7;
const DDS_LUT_SIZE: usize = 1 << 7;
const DDS_RECIP_SHIFT: u32 = 96;

#[derive(Clone, Copy)]
struct DdsLutChannel {
    shift: u32,
    mask: u32,
    lut: [u8; DDS_LUT_SIZE],
}

/// Per-channel extraction and scaling precomputed once per parsed DDS format.
/// 8-bit full masks take the direct byte fast path; narrower channels use a
/// small lookup table; wider channels use an exact fixed-point reciprocal
/// instead of a per-pixel 64-bit division.
#[derive(Clone, Copy)]
enum DdsChannelDecoder {
    Constant(u8),
    Direct8 { shift: u32 },
    Lookup(DdsLutChannel),
    Scale {
        shift: u32,
        mask: u32,
        reciprocal: u128,
        half: u32,
    },
}

impl DdsChannelDecoder {
    fn from_mask(mask: u32) -> Self {
        if mask == 0 {
            return Self::Constant(255);
        }
        let shift = mask.trailing_zeros();
        let width = mask.count_ones();
        if width == 8 {
            return Self::Direct8 { shift };
        }
        let max = if width == 32 {
            u32::MAX
        } else {
            (1u32 << width) - 1
        };
        if width <= DDS_LUT_MAX_BITS {
            let mut lut = [0u8; DDS_LUT_SIZE];
            let half = u64::from(max / 2);
            let max_u64 = u64::from(max);
            for (value, entry) in lut[..(1usize << (width as usize))].iter_mut().enumerate() {
                *entry = ((value as u64 * 255 + half) / max_u64) as u8;
            }
            Self::Lookup(DdsLutChannel { shift, mask, lut })
        } else {
            let max_u128 = u128::from(max);
            let reciprocal = ((1u128 << DDS_RECIP_SHIFT) + max_u128 - 1) / max_u128;
            Self::Scale {
                shift,
                mask,
                reciprocal,
                half: max / 2,
            }
        }
    }

    #[inline(always)]
    fn decode(self, raw: u32) -> u8 {
        match self {
            Self::Constant(value) => value,
            Self::Direct8 { shift } => ((raw >> shift) & 0xFF) as u8,
            Self::Lookup(channel) => {
                let value = ((raw & channel.mask) >> channel.shift) as usize;
                channel.lut[value]
            }
            Self::Scale {
                shift,
                mask,
                reciprocal,
                half,
            } => {
                let value = (raw & mask) >> shift;
                let numerator = u64::from(value) * 255 + u64::from(half);
                ((u128::from(numerator) * reciprocal) >> DDS_RECIP_SHIFT) as u8
            }
        }
    }
}

#[derive(Clone, Copy)]
struct DdsRgbDecoder {
    red: DdsChannelDecoder,
    green: DdsChannelDecoder,
    blue: DdsChannelDecoder,
    alpha: DdsChannelDecoder,
}

impl DdsRgbDecoder {
    fn from_format(format: &DdsRgbFormat) -> Self {
        match format.mode {
            DdsRgbMode::Rgb => Self {
                red: DdsChannelDecoder::from_mask(format.r_mask),
                green: DdsChannelDecoder::from_mask(format.g_mask),
                blue: DdsChannelDecoder::from_mask(format.b_mask),
                alpha: if format.force_opaque || format.a_mask == 0 {
                    DdsChannelDecoder::Constant(255)
                } else {
                    DdsChannelDecoder::from_mask(format.a_mask)
                },
            },
            DdsRgbMode::Luminance => {
                let luminance = DdsChannelDecoder::from_mask(format.r_mask);
                Self {
                    red: luminance,
                    green: luminance,
                    blue: luminance,
                    alpha: DdsChannelDecoder::Constant(255),
                }
            }
            DdsRgbMode::Alpha => Self {
                red: DdsChannelDecoder::Constant(0),
                green: DdsChannelDecoder::Constant(0),
                blue: DdsChannelDecoder::Constant(0),
                alpha: DdsChannelDecoder::from_mask(format.a_mask),
            },
        }
    }

    #[inline(always)]
    fn sample(&self, raw: u32) -> [u8; 4] {
        [
            self.red.decode(raw),
            self.green.decode(raw),
            self.blue.decode(raw),
            self.alpha.decode(raw),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DdsBlockCodec {
    Bc1,
    Bc1Opaque,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bc6hUf16,
    Bc6hSf16,
    Bc7,
}

impl DdsBlockCodec {
    pub(crate) const fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 | Self::Bc1Opaque | Self::Bc4 => 8,
            Self::Bc2 | Self::Bc3 | Self::Bc5 | Self::Bc6hUf16 | Self::Bc6hSf16 | Self::Bc7 => 16,
        }
    }

    pub(crate) const fn bits_per_pixel(self) -> u16 {
        match self {
            Self::Bc1 | Self::Bc1Opaque | Self::Bc4 => 4,
            Self::Bc2 | Self::Bc3 | Self::Bc5 | Self::Bc6hUf16 | Self::Bc6hSf16 | Self::Bc7 => 8,
        }
    }

    pub(crate) const fn compression_label(self) -> &'static str {
        match self {
            Self::Bc1 | Self::Bc1Opaque => "bc1",
            Self::Bc2 => "bc2",
            Self::Bc3 => "bc3",
            Self::Bc4 => "bc4",
            Self::Bc5 => "bc5",
            Self::Bc6hUf16 | Self::Bc6hSf16 => "bc6h",
            Self::Bc7 => "bc7",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DdsPixelFormat {
    Uncompressed(DdsRgbFormat),
    Blocks {
        codec: DdsBlockCodec,
        force_opaque: bool,
    },
}

#[derive(Clone, Debug)]
struct DdsHeader {
    width: u32,
    height: u32,
    data_offset: usize,
    data_bytes: usize,
    bits_per_pixel: u16,
    pixel_format_label: String,
    pixel_format: DdsPixelFormat,
}

fn read_u32_le(bytes: &[u8], offset: usize, what: &str) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode(format!("DDS {what} offset overflows")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode(format!("truncated DDS {what}")))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode(format!("truncated DDS {what}")))?;
    Ok(u32::from_le_bytes(array))
}

fn validate_dimensions(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "DDS dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_DDS_DIMENSION || height > MAX_DDS_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "DDS dimensions exceed the {MAX_DDS_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("DDS pixel count overflows".to_string()))?;
    if pixels > MAX_DDS_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "DDS dimensions exceed the {MAX_DDS_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("DDS RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_DDS_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "DDS RGBA output exceeds the {MAX_DDS_OUTPUT_BYTES}-byte limit"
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

fn validate_channel_mask(mask: u32, bit_count: u32, name: &str) -> Result<(), CodecError> {
    if mask == 0 {
        return Ok(());
    }
    let shift = mask.trailing_zeros();
    let shifted = mask >> shift;
    if shifted & shifted.wrapping_add(1) != 0 {
        return Err(CodecError::Decode(format!(
            "DDS {name} bit mask 0x{mask:08X} is not contiguous"
        )));
    }
    if bit_count < 32 && (mask >> bit_count) != 0 {
        return Err(CodecError::Decode(format!(
            "DDS {name} bit mask 0x{mask:08X} exceeds {bit_count} bits per pixel"
        )));
    }
    Ok(())
}

fn validate_rgb_masks(
    r_mask: u32,
    g_mask: u32,
    b_mask: u32,
    a_mask: u32,
    bit_count: u32,
) -> Result<(), CodecError> {
    if r_mask == 0 || g_mask == 0 || b_mask == 0 {
        return Err(CodecError::Decode(
            "DDS RGB pixel format requires non-zero R, G, and B masks".to_string(),
        ));
    }
    validate_channel_mask(r_mask, bit_count, "red")?;
    validate_channel_mask(g_mask, bit_count, "green")?;
    validate_channel_mask(b_mask, bit_count, "blue")?;
    validate_channel_mask(a_mask, bit_count, "alpha")?;
    let masks = [
        ("red", r_mask),
        ("green", g_mask),
        ("blue", b_mask),
        ("alpha", a_mask),
    ];
    for left in 0..masks.len() {
        for right in (left + 1)..masks.len() {
            if masks[left].1 & masks[right].1 != 0 {
                return Err(CodecError::Decode(format!(
                    "DDS {} and {} bit masks overlap",
                    masks[left].0, masks[right].0
                )));
            }
        }
    }
    Ok(())
}

fn legacy_rgb_label(bit_count: u32, r_mask: u32, g_mask: u32, b_mask: u32, a_mask: u32) -> String {
    match (bit_count, r_mask, g_mask, b_mask, a_mask) {
        (32, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000) => "A8R8G8B8".to_string(),
        (32, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0) => "X8R8G8B8".to_string(),
        (32, 0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000) => "A8B8G8R8".to_string(),
        (32, 0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0) => "X8B8G8R8".to_string(),
        (24, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0) => "R8G8B8".to_string(),
        (24, 0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0) => "B8G8R8".to_string(),
        (16, 0xF800, 0x07E0, 0x001F, 0) => "R5G6B5".to_string(),
        (16, 0x7C00, 0x03E0, 0x001F, 0x8000) => "A1R5G5B5".to_string(),
        (16, 0x7C00, 0x03E0, 0x001F, 0) => "X1R5G5B5".to_string(),
        (16, 0x0F00, 0x00F0, 0x000F, 0xF000) => "A4R4G4B4".to_string(),
        (16, 0x0F00, 0x00F0, 0x000F, 0) => "X4R4G4B4".to_string(),
        _ => format!("RGB{bit_count}"),
    }
}

fn fourcc_text(fourcc: u32) -> String {
    fourcc
        .to_le_bytes()
        .iter()
        .map(|byte| {
            if byte.is_ascii_graphic() {
                char::from(*byte)
            } else {
                '?'
            }
        })
        .collect()
}

fn parse_dx10_format(
    bytes: &[u8],
    data_offset: usize,
) -> Result<(DdsPixelFormat, u16, String), CodecError> {
    if bytes.len() < data_offset + DDS_DX10_HEADER_BYTES {
        return Err(CodecError::Decode(
            "truncated DDS DX10 header".to_string(),
        ));
    }
    let dxgi_format = read_u32_le(bytes, data_offset, "DX10 header")?;
    let resource_dimension = read_u32_le(bytes, data_offset + 4, "DX10 header")?;
    let misc_flag = read_u32_le(bytes, data_offset + 8, "DX10 header")?;
    let array_size = read_u32_le(bytes, data_offset + 12, "DX10 header")?;
    let misc_flags2 = read_u32_le(bytes, data_offset + 16, "DX10 header")?;
    match resource_dimension {
        2 => {
            return Err(CodecError::Unsupported(
                "DDS DX10 1D textures are not supported (only TEXTURE2D)".to_string(),
            ));
        }
        3 => {}
        4 => {
            return Err(CodecError::Unsupported(
                "DDS DX10 volume/3D textures are not supported (only TEXTURE2D)".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Decode(format!(
                "DDS DX10 resource dimension {other} is invalid"
            )));
        }
    }
    if misc_flag & DX10_MISC_TEXTURECUBE != 0 {
        return Err(CodecError::Unsupported(
            "DDS DX10 cubemap textures are not supported".to_string(),
        ));
    }
    if misc_flag != 0 {
        return Err(CodecError::Unsupported(format!(
            "DDS DX10 resource misc flags 0x{misc_flag:08X} are not supported"
        )));
    }
    if array_size == 0 {
        return Err(CodecError::Decode(
            "DDS DX10 array size must be positive".to_string(),
        ));
    }
    if array_size > 1 {
        return Err(CodecError::Unsupported(format!(
            "DDS DX10 texture arrays (arraySize {array_size}) are not supported"
        )));
    }
    if misc_flags2 > 4 {
        return Err(CodecError::Decode(format!(
            "DDS DX10 alpha mode {misc_flags2} is invalid"
        )));
    }
    if misc_flags2 == 2 {
        return Err(CodecError::Unsupported(
            "DDS DX10 premultiplied-alpha textures are not supported".to_string(),
        ));
    }
    let force_opaque = misc_flags2 == 3;
    let (pixel_format, bits_per_pixel, label) = match dxgi_format {
        28 | 29 => (
            DdsPixelFormat::Uncompressed(DdsRgbFormat {
                r_mask: 0x0000_00FF,
                g_mask: 0x0000_FF00,
                b_mask: 0x00FF_0000,
                a_mask: 0xFF00_0000,
                bit_count: 32,
                bytes_per_pixel: 4,
                force_opaque,
                mode: DdsRgbMode::Rgb,
            }),
            32,
            if dxgi_format == 28 {
                "R8G8B8A8_UNORM"
            } else {
                "R8G8B8A8_UNORM_SRGB"
            },
        ),
        71 | 72 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc1,
                force_opaque,
            },
            4,
            if dxgi_format == 71 {
                "BC1_UNORM"
            } else {
                "BC1_UNORM_SRGB"
            },
        ),
        74 | 75 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc2,
                force_opaque,
            },
            8,
            if dxgi_format == 74 {
                "BC2_UNORM"
            } else {
                "BC2_UNORM_SRGB"
            },
        ),
        77 | 78 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc3,
                force_opaque,
            },
            8,
            if dxgi_format == 77 {
                "BC3_UNORM"
            } else {
                "BC3_UNORM_SRGB"
            },
        ),
        80 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc4,
                force_opaque,
            },
            4,
            "BC4_UNORM",
        ),
        81 => {
            return Err(CodecError::Unsupported(
                "DDS DX10 BC4_SNORM (81) is not supported; only BC4_UNORM is supported"
                    .to_string(),
            ));
        }
        83 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc5,
                force_opaque,
            },
            8,
            "BC5_UNORM",
        ),
        84 => {
            return Err(CodecError::Unsupported(
                "DDS DX10 BC5_SNORM (84) is not supported; only BC5_UNORM is supported"
                    .to_string(),
            ));
        }
        95 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc6hUf16,
                force_opaque: true,
            },
            8,
            "BC6H_UF16",
        ),
        96 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc6hSf16,
                force_opaque: true,
            },
            8,
            "BC6H_SF16",
        ),
        98 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc7,
                force_opaque,
            },
            8,
            "BC7_UNORM",
        ),
        99 => (
            DdsPixelFormat::Blocks {
                codec: DdsBlockCodec::Bc7,
                force_opaque,
            },
            8,
            "BC7_UNORM_SRGB",
        ),
        87 | 91 => (
            DdsPixelFormat::Uncompressed(DdsRgbFormat {
                r_mask: 0x00FF_0000,
                g_mask: 0x0000_FF00,
                b_mask: 0x0000_00FF,
                a_mask: 0xFF00_0000,
                bit_count: 32,
                bytes_per_pixel: 4,
                force_opaque,
                mode: DdsRgbMode::Rgb,
            }),
            32,
            if dxgi_format == 87 {
                "B8G8R8A8_UNORM"
            } else {
                "B8G8R8A8_UNORM_SRGB"
            },
        ),
        88 | 93 => (
            DdsPixelFormat::Uncompressed(DdsRgbFormat {
                r_mask: 0x00FF_0000,
                g_mask: 0x0000_FF00,
                b_mask: 0x0000_00FF,
                a_mask: 0,
                bit_count: 32,
                bytes_per_pixel: 4,
                force_opaque: true,
                mode: DdsRgbMode::Rgb,
            }),
            32,
            if dxgi_format == 88 {
                "B8G8R8X8_UNORM"
            } else {
                "B8G8R8X8_UNORM_SRGB"
            },
        ),
        other => {
            return Err(CodecError::Unsupported(format!(
                "DDS DX10 DXGI format {other} is not supported"
            )));
        }
    };
    Ok((pixel_format, bits_per_pixel, label.to_string()))
}

fn parse_dds(bytes: &[u8]) -> Result<DdsHeader, CodecError> {
    parse_dds_with_len(bytes, bytes.len())
}

fn parse_dds_with_len(bytes: &[u8], total_len: usize) -> Result<DdsHeader, CodecError> {
    if total_len > MAX_DDS_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "DDS input exceeds the {MAX_DDS_INPUT_BYTES}-byte limit"
        )));
    }
    if total_len < 4 || !bytes.starts_with(DDS_MAGIC) {
        return Err(CodecError::Decode(
            "not a DDS stream (missing 'DDS ' magic)".to_string(),
        ));
    }
    if total_len < DDS_BASE_HEADER_BYTES {
        return Err(CodecError::Decode("truncated DDS header".to_string()));
    }
    let header_size = read_u32_le(bytes, 4, "header")?;
    if header_size != DDS_HEADER_SIZE {
        return Err(CodecError::Decode(format!(
            "DDS header size {header_size} must be 124"
        )));
    }
    let flags = read_u32_le(bytes, 8, "header")?;
    if flags & DDS_REQUIRED_FLAGS != DDS_REQUIRED_FLAGS {
        return Err(CodecError::Decode(
            "DDS header flags are missing required CAPS/HEIGHT/WIDTH/PIXELFORMAT bits".to_string(),
        ));
    }
    if flags & !DDS_KNOWN_FLAGS != 0 {
        return Err(CodecError::Decode(format!(
            "DDS header flags contain reserved bits 0x{:08X}",
            flags & !DDS_KNOWN_FLAGS
        )));
    }
    let height = read_u32_le(bytes, 12, "header")?;
    let width = read_u32_le(bytes, 16, "header")?;
    let pitch_or_linear = read_u32_le(bytes, 20, "header")?;
    let depth = read_u32_le(bytes, 24, "header")?;
    let mip_map_count = read_u32_le(bytes, 28, "header")?;
    for index in 0..11usize {
        let reserved = read_u32_le(bytes, 32 + index * 4, "header")?;
        if reserved != 0 {
            return Err(CodecError::Decode(
                "DDS reserved header fields must be zero".to_string(),
            ));
        }
    }
    let pixel_format_size = read_u32_le(bytes, 76, "pixel format")?;
    if pixel_format_size != DDS_PIXELFORMAT_SIZE {
        return Err(CodecError::Decode(format!(
            "DDS pixel format size {pixel_format_size} must be 32"
        )));
    }
    let pf_flags = read_u32_le(bytes, 80, "pixel format")?;
    let fourcc = read_u32_le(bytes, 84, "pixel format")?;
    let bit_count = read_u32_le(bytes, 88, "pixel format")?;
    let r_mask = read_u32_le(bytes, 92, "pixel format")?;
    let g_mask = read_u32_le(bytes, 96, "pixel format")?;
    let b_mask = read_u32_le(bytes, 100, "pixel format")?;
    let a_mask = read_u32_le(bytes, 104, "pixel format")?;
    let caps = read_u32_le(bytes, 108, "header")?;
    let caps2 = read_u32_le(bytes, 112, "header")?;
    let caps3 = read_u32_le(bytes, 116, "header")?;
    let caps4 = read_u32_le(bytes, 120, "header")?;
    let reserved2 = read_u32_le(bytes, 124, "header")?;

    if caps & DDSCAPS_TEXTURE == 0 {
        return Err(CodecError::Decode(
            "DDS caps must include DDSCAPS_TEXTURE".to_string(),
        ));
    }
    if caps & !DDSCAPS_KNOWN_FLAGS != 0 {
        return Err(CodecError::Decode(format!(
            "DDS caps contain reserved bits 0x{:08X}",
            caps & !DDSCAPS_KNOWN_FLAGS
        )));
    }
    if caps2 != 0 {
        return Err(CodecError::Unsupported(format!(
            "DDS cubemap/volume textures (caps2 0x{caps2:08X}) are not supported"
        )));
    }
    if caps3 != 0 || caps4 != 0 || reserved2 != 0 {
        return Err(CodecError::Decode(
            "DDS reserved header fields must be zero".to_string(),
        ));
    }
    if depth > 1 || (flags & DDSD_DEPTH != 0 && depth == 0) {
        return Err(if depth > 1 {
            CodecError::Unsupported(format!(
                "DDS volume textures (depth {depth}) are not supported"
            ))
        } else {
            CodecError::Decode("DDS depth flag set with zero depth".to_string())
        });
    }
    if flags & DDSD_MIPMAPCOUNT != 0 && mip_map_count == 0 {
        return Err(CodecError::Decode(
            "DDS mipMapCount flag set with zero mip count".to_string(),
        ));
    }
    validate_dimensions(width, height).map_err(map_dimension_error)?;

    if pf_flags & !DDPF_KNOWN_FLAGS != 0 {
        return Err(CodecError::Decode(format!(
            "DDS pixel format flags contain reserved bits 0x{:08X}",
            pf_flags & !DDPF_KNOWN_FLAGS
        )));
    }
    if pf_flags & DDPF_YUV != 0 {
        return Err(CodecError::Unsupported(
            "DDS YUV pixel formats are not supported".to_string(),
        ));
    }
    let major_count = [DDPF_FOURCC, DDPF_RGB, DDPF_ALPHA, DDPF_LUMINANCE]
        .iter()
        .filter(|&&flag| pf_flags & flag != 0)
        .count();
    if major_count != 1 {
        return Err(CodecError::Decode(
            "DDS pixel format must declare exactly one of FOURCC, RGB, ALPHA, or LUMINANCE"
                .to_string(),
        ));
    }

    let (data_offset, pixel_format, bits_per_pixel, pixel_format_label) =
        if pf_flags & DDPF_FOURCC != 0 {
            if pf_flags != DDPF_FOURCC {
                return Err(CodecError::Decode(
                    "DDS FOURCC pixel format must not combine other pixel format flags"
                        .to_string(),
                ));
            }
            if fourcc == FOURCC_DX10 {
                let (format, bits, label) =
                    parse_dx10_format(bytes, DDS_BASE_HEADER_BYTES)?;
                (
                    DDS_BASE_HEADER_BYTES + DDS_DX10_HEADER_BYTES,
                    format,
                    bits,
                    label,
                )
            } else {
                match fourcc {
                    FOURCC_DXT1 => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc1,
                            force_opaque: false,
                        },
                        4,
                        "DXT1".to_string(),
                    ),
                    FOURCC_DXT3 => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc2,
                            force_opaque: false,
                        },
                        8,
                        "DXT3".to_string(),
                    ),
                    FOURCC_DXT5 => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc3,
                            force_opaque: false,
                        },
                        8,
                        "DXT5".to_string(),
                    ),
                    FOURCC_ATI1 => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc4,
                            force_opaque: false,
                        },
                        4,
                        "ATI1".to_string(),
                    ),
                    FOURCC_BC4U => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc4,
                            force_opaque: false,
                        },
                        4,
                        "BC4U".to_string(),
                    ),
                    FOURCC_BC4S => {
                        return Err(CodecError::Unsupported(
                            "DDS FourCC 'BC4S' (signed BC4) is not supported; only UNORM BC4 (ATI1/BC4U) is supported"
                                .to_string(),
                        ));
                    }
                    FOURCC_ATI2 => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc5,
                            force_opaque: false,
                        },
                        8,
                        "ATI2".to_string(),
                    ),
                    FOURCC_BC5U => (
                        DDS_BASE_HEADER_BYTES,
                        DdsPixelFormat::Blocks {
                            codec: DdsBlockCodec::Bc5,
                            force_opaque: false,
                        },
                        8,
                        "BC5U".to_string(),
                    ),
                    other => {
                        return Err(CodecError::Unsupported(format!(
                            "DDS FourCC '{}' is not supported; supported are DXT1, DXT3, DXT5, ATI1, BC4U, ATI2, BC5U, and DX10",
                            fourcc_text(other)
                        )));
                    }
                }
            }
        } else if pf_flags & DDPF_RGB != 0 {
            let alpha_pixels = pf_flags & DDPF_ALPHAPIXELS != 0;
            if alpha_pixels && a_mask == 0 {
                return Err(CodecError::Decode(
                    "DDS ALPHAPIXELS flag requires a non-zero alpha mask".to_string(),
                ));
            }
            if !alpha_pixels && a_mask != 0 {
                return Err(CodecError::Decode(
                    "DDS alpha mask requires the DDPF_ALPHAPIXELS flag".to_string(),
                ));
            }
            if !matches!(bit_count, 8 | 16 | 24 | 32) {
                return Err(CodecError::Unsupported(format!(
                    "DDS RGB pixel depth {bit_count} bits is not supported; supported depths are 8, 16, 24, and 32"
                )));
            }
            validate_rgb_masks(r_mask, g_mask, b_mask, a_mask, bit_count)?;
            let label = legacy_rgb_label(bit_count, r_mask, g_mask, b_mask, a_mask);
            (
                DDS_BASE_HEADER_BYTES,
                DdsPixelFormat::Uncompressed(DdsRgbFormat {
                    r_mask,
                    g_mask,
                    b_mask,
                    a_mask,
                    bit_count,
                    bytes_per_pixel: (bit_count / 8) as usize,
                    force_opaque: false,
                    mode: DdsRgbMode::Rgb,
                }),
                bit_count as u16,
                label,
            )
        } else if pf_flags & DDPF_LUMINANCE != 0 {
            if pf_flags & DDPF_ALPHAPIXELS != 0 {
                return Err(CodecError::Unsupported(
                    "DDS luminance-alpha pixel formats are not supported (only 8-bit L8)"
                        .to_string(),
                ));
            }
            if bit_count != 8 {
                return Err(CodecError::Unsupported(format!(
                    "DDS luminance pixel depth {bit_count} bits is not supported; only 8-bit L8 is supported"
                )));
            }
            if r_mask != 0xFF || g_mask != 0 || b_mask != 0 || a_mask != 0 {
                return Err(CodecError::Decode(
                    "DDS L8 pixel format requires R mask 0xFF and zero G/B/A masks".to_string(),
                ));
            }
            (
                DDS_BASE_HEADER_BYTES,
                DdsPixelFormat::Uncompressed(DdsRgbFormat {
                    r_mask,
                    g_mask,
                    b_mask,
                    a_mask,
                    bit_count,
                    bytes_per_pixel: 1,
                    force_opaque: true,
                    mode: DdsRgbMode::Luminance,
                }),
                8,
                "L8".to_string(),
            )
        } else {
            if pf_flags & DDPF_ALPHAPIXELS != 0 {
                return Err(CodecError::Decode(
                    "DDS ALPHA pixel format must not combine DDPF_ALPHAPIXELS".to_string(),
                ));
            }
            if bit_count != 8 {
                return Err(CodecError::Unsupported(format!(
                    "DDS alpha pixel depth {bit_count} bits is not supported; only 8-bit A8 is supported"
                )));
            }
            if r_mask != 0 || g_mask != 0 || b_mask != 0 || !matches!(a_mask, 0 | 0xFF) {
                return Err(CodecError::Decode(
                    "DDS A8 pixel format requires zero R/G/B masks and A mask 0xFF or all-zero masks"
                        .to_string(),
                ));
            }
            let effective_a_mask = if a_mask == 0 { 0xFF } else { a_mask };
            (
                DDS_BASE_HEADER_BYTES,
                DdsPixelFormat::Uncompressed(DdsRgbFormat {
                    r_mask,
                    g_mask,
                    b_mask,
                    a_mask: effective_a_mask,
                    bit_count,
                    bytes_per_pixel: 1,
                    force_opaque: false,
                    mode: DdsRgbMode::Alpha,
                }),
                8,
                "A8".to_string(),
            )
        };

    let data_bytes_u64 = match pixel_format {
        DdsPixelFormat::Uncompressed(format) => {
            let row_bytes = u64::from(width)
                .checked_mul(format.bytes_per_pixel as u64)
                .ok_or_else(|| CodecError::Unsupported("DDS row size overflows".to_string()))?;
            if flags & DDSD_PITCH != 0 && u64::from(pitch_or_linear) != row_bytes {
                return Err(CodecError::Decode(format!(
                    "DDS pitch {} does not match tightly packed row size {row_bytes}",
                    pitch_or_linear
                )));
            }
            row_bytes
                .checked_mul(u64::from(height))
                .ok_or_else(|| CodecError::Unsupported("DDS pixel data size overflows".to_string()))?
        }
        DdsPixelFormat::Blocks { codec, .. } => {
            let blocks_x = (u64::from(width) + 3) / 4;
            let blocks_y = (u64::from(height) + 3) / 4;
            let linear = blocks_x
                .checked_mul(blocks_y)
                .and_then(|blocks| blocks.checked_mul(codec.block_bytes() as u64))
                .ok_or_else(|| {
                    CodecError::Unsupported("DDS compressed pixel data size overflows".to_string())
                })?;
            if flags & DDSD_LINEARSIZE != 0 && u64::from(pitch_or_linear) != linear {
                return Err(CodecError::Decode(format!(
                    "DDS linear size {} does not match compressed level size {linear}",
                    pitch_or_linear
                )));
            }
            linear
        }
    };
    let remaining = total_len
        .checked_sub(data_offset)
        .ok_or_else(|| CodecError::Decode("truncated DDS pixel data".to_string()))?;
    if data_bytes_u64 > remaining as u64 {
        return Err(CodecError::Decode("truncated DDS pixel data".to_string()));
    }
    let data_bytes = usize::try_from(data_bytes_u64)
        .map_err(|_| CodecError::Decode("DDS pixel data size overflows".to_string()))?;

    Ok(DdsHeader {
        width,
        height,
        data_offset,
        data_bytes,
        bits_per_pixel,
        pixel_format_label,
        pixel_format,
    })
}

fn rgb565(value: u16) -> [u8; 3] {
    let red = ((value >> 11) & 0x1F) as u8;
    let green = ((value >> 5) & 0x3F) as u8;
    let blue = (value & 0x1F) as u8;
    [
        (red << 3) | (red >> 2),
        (green << 2) | (green >> 4),
        (blue << 3) | (blue >> 2),
    ]
}

fn interpolate_channel(left: u8, right: u8, left_weight: u32, right_weight: u32, divisor: u32) -> u8 {
    ((u32::from(left) * left_weight + u32::from(right) * right_weight) / divisor) as u8
}

fn decode_bc1_color(block: &[u8], four_color: bool, out: &mut [[u8; 4]; 16]) {
    let color0 = u16::from_le_bytes([block[0], block[1]]);
    let color1 = u16::from_le_bytes([block[2], block[3]]);
    let rgb0 = rgb565(color0);
    let rgb1 = rgb565(color1);
    let mut palette = [[0u8; 4]; 4];
    palette[0] = [rgb0[0], rgb0[1], rgb0[2], 255];
    palette[1] = [rgb1[0], rgb1[1], rgb1[2], 255];
    if color0 > color1 || four_color {
        palette[2] = [
            interpolate_channel(rgb0[0], rgb1[0], 2, 1, 3),
            interpolate_channel(rgb0[1], rgb1[1], 2, 1, 3),
            interpolate_channel(rgb0[2], rgb1[2], 2, 1, 3),
            255,
        ];
        palette[3] = [
            interpolate_channel(rgb0[0], rgb1[0], 1, 2, 3),
            interpolate_channel(rgb0[1], rgb1[1], 1, 2, 3),
            interpolate_channel(rgb0[2], rgb1[2], 1, 2, 3),
            255,
        ];
    } else {
        palette[2] = [
            interpolate_channel(rgb0[0], rgb1[0], 1, 1, 2),
            interpolate_channel(rgb0[1], rgb1[1], 1, 1, 2),
            interpolate_channel(rgb0[2], rgb1[2], 1, 1, 2),
            255,
        ];
        palette[3] = [0, 0, 0, 0];
    }
    let bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    for index in 0..16u32 {
        let selector = ((bits >> (2 * index)) & 0x3) as usize;
        out[index as usize] = palette[selector];
    }
}

fn bc4_palette(block: &[u8]) -> [u8; 8] {
    let alpha0 = block[0];
    let alpha1 = block[1];
    let mut palette = [0u8; 8];
    palette[0] = alpha0;
    palette[1] = alpha1;
    if alpha0 > alpha1 {
        for step in 1..=6u32 {
            palette[(1 + step) as usize] = interpolate_channel(
                alpha0,
                alpha1,
                7 - step,
                step,
                7,
            );
        }
    } else {
        for step in 1..=4u32 {
            palette[(1 + step) as usize] = interpolate_channel(
                alpha0,
                alpha1,
                5 - step,
                step,
                5,
            );
        }
        palette[6] = 0;
        palette[7] = 255;
    }
    palette
}

fn decode_bc4_alpha(block: &[u8]) -> [u8; 16] {
    let palette = bc4_palette(block);
    let mut bits: u64 = 0;
    for byte_index in 0..6u32 {
        bits |= u64::from(block[(2 + byte_index) as usize]) << (8 * byte_index);
    }
    let mut out = [0u8; 16];
    for index in 0..16u32 {
        let selector = ((bits >> (3 * index)) & 0x7) as usize;
        out[index as usize] = palette[selector];
    }
    out
}

fn decode_dxt1_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    decode_bc1_color(block, false, out);
}

fn decode_bc1_opaque_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    decode_bc1_color(block, false, out);
    for pixel in out.iter_mut() {
        pixel[3] = 255;
    }
}

fn decode_dxt3_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    let mut color = [[0u8; 4]; 16];
    decode_bc1_color(&block[8..16], true, &mut color);
    for index in 0..16usize {
        let nibble = if index % 2 == 0 {
            block[index / 2] & 0x0F
        } else {
            block[index / 2] >> 4
        };
        out[index] = [color[index][0], color[index][1], color[index][2], nibble * 17];
    }
}

fn decode_dxt5_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    let alpha = decode_bc4_alpha(&block[0..8]);
    let mut color = [[0u8; 4]; 16];
    decode_bc1_color(&block[8..16], true, &mut color);
    for index in 0..16usize {
        out[index] = [color[index][0], color[index][1], color[index][2], alpha[index]];
    }
}

fn decode_bc4_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    let red = decode_bc4_alpha(&block[0..8]);
    for index in 0..16usize {
        out[index] = [red[index], 0, 0, 255];
    }
}

fn decode_bc5_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    let red = decode_bc4_alpha(&block[0..8]);
    let green = decode_bc4_alpha(&block[8..16]);
    for index in 0..16usize {
        out[index] = [red[index], green[index], 0, 255];
    }
}

fn decode_block(codec: DdsBlockCodec, block: &[u8], out: &mut [[u8; 4]; 16]) {
    match codec {
        DdsBlockCodec::Bc1 => decode_dxt1_block(block, out),
        DdsBlockCodec::Bc1Opaque => decode_bc1_opaque_block(block, out),
        DdsBlockCodec::Bc2 => decode_dxt3_block(block, out),
        DdsBlockCodec::Bc3 => decode_dxt5_block(block, out),
        DdsBlockCodec::Bc4 => decode_bc4_block(block, out),
        DdsBlockCodec::Bc5 => decode_bc5_block(block, out),
        DdsBlockCodec::Bc6hUf16 => crate::bc67::decode_bc6h_block(block, false, out),
        DdsBlockCodec::Bc6hSf16 => crate::bc67::decode_bc6h_block(block, true, out),
        DdsBlockCodec::Bc7 => crate::bc67::decode_bc7_block(block, out),
    }
}

/// Decode a grid of BC blocks into a tightly packed RGBA8 buffer, cropping
/// partial blocks at the width and height.
pub(crate) fn decode_blocks(
    codec: DdsBlockCodec,
    data: &[u8],
    width: usize,
    height: usize,
    rgba: &mut [u8],
) -> Result<(), CodecError> {
    let block_bytes = codec.block_bytes();
    let blocks_x = (width + 3) / 4;
    let blocks_y = (height + 3) / 4;
    let mut offset = 0usize;
    let mut pixels = [[0u8; 4]; 16];
    for block_y in 0..blocks_y {
        let block_top = block_y * 4;
        let valid_height = (height - block_top).min(4);
        for block_x in 0..blocks_x {
            let block = data
                .get(offset..offset + block_bytes)
                .ok_or_else(|| CodecError::Decode("truncated compressed pixel data".to_string()))?;
            offset += block_bytes;
            decode_block(codec, block, &mut pixels);
            let block_left = block_x * 4;
            let valid_width = (width - block_left).min(4);
            if valid_width == 4 && valid_height == 4 {
                let flat_pixels = pixels.as_flattened();
                for pixel_y in 0..4usize {
                    let row_start = ((block_top + pixel_y) * width + block_left) * 4;
                    let source_start = pixel_y * 16;
                    rgba[row_start..row_start + 16]
                        .copy_from_slice(&flat_pixels[source_start..source_start + 16]);
                }
            } else {
                for pixel_y in 0..valid_height {
                    let y = block_top + pixel_y;
                    let row_start = (y * width + block_left) * 4;
                    for pixel_x in 0..valid_width {
                        let source = pixels[pixel_y * 4 + pixel_x];
                        let destination = row_start + pixel_x * 4;
                        rgba[destination..destination + 4].copy_from_slice(&source);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Decode a DDS stream into an RGBA8 frame (straight alpha).
///
/// Only the top-level mip level is decoded; unsupported formats, cubemaps,
/// volume textures, texture arrays, and resource limit violations return
/// `CodecError::Unsupported`. Malformed or truncated input returns
/// `CodecError::Decode`.
pub fn decode_dds(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_dds(bytes)?;
    let pixels = validate_dimensions(header.width, header.height).map_err(map_dimension_error)?;
    let pixels_usize = usize::try_from(pixels)
        .map_err(|_| CodecError::Decode("DDS pixel count overflows".to_string()))?;
    let output_bytes = pixels_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("DDS output size overflows".to_string()))?;
    let data_end = header
        .data_offset
        .checked_add(header.data_bytes)
        .ok_or_else(|| CodecError::Decode("DDS pixel data offset overflows".to_string()))?;
    let data = bytes
        .get(header.data_offset..data_end)
        .ok_or_else(|| CodecError::Decode("truncated DDS pixel data".to_string()))?;
    let width = usize::try_from(header.width)
        .map_err(|_| CodecError::Decode("DDS width overflows".to_string()))?;
    let height = usize::try_from(header.height)
        .map_err(|_| CodecError::Decode("DDS height overflows".to_string()))?;
    let mut rgba = vec![0u8; output_bytes];
    match header.pixel_format {
        DdsPixelFormat::Uncompressed(format) => {
            let decoder = DdsRgbDecoder::from_format(&format);
            let bytes_per_pixel = format.bytes_per_pixel;
            let row_bytes = width
                .checked_mul(bytes_per_pixel)
                .ok_or_else(|| CodecError::Decode("DDS row size overflows".to_string()))?;
            for y in 0..height {
                let row_offset = y
                    .checked_mul(row_bytes)
                    .ok_or_else(|| CodecError::Decode("DDS row offset overflows".to_string()))?;
                let row = data
                    .get(row_offset..row_offset + row_bytes)
                    .ok_or_else(|| CodecError::Decode("truncated DDS pixel data".to_string()))?;
                for x in 0..width {
                    let offset = x * bytes_per_pixel;
                    let raw = match bytes_per_pixel {
                        1 => u32::from(row[offset]),
                        2 => u32::from(u16::from_le_bytes([row[offset], row[offset + 1]])),
                        3 => {
                            u32::from(row[offset])
                                | (u32::from(row[offset + 1]) << 8)
                                | (u32::from(row[offset + 2]) << 16)
                        }
                        4 => u32::from_le_bytes([
                            row[offset],
                            row[offset + 1],
                            row[offset + 2],
                            row[offset + 3],
                        ]),
                        _ => {
                            return Err(CodecError::Decode(
                                "DDS unsupported bytes per pixel".to_string(),
                            ));
                        }
                    };
                    let pixel = decoder.sample(raw);
                    let destination = (y * width + x) * 4;
                    rgba[destination..destination + 4].copy_from_slice(&pixel);
                }
            }
        }
        DdsPixelFormat::Blocks {
            codec,
            force_opaque,
        } => {
            decode_blocks(codec, data, width, height, &mut rgba)?;
            if force_opaque {
                for pixel in rgba.chunks_exact_mut(4) {
                    pixel[3] = 255;
                }
            }
        }
    }
    Frame::new(header.width, header.height, rgba).map_err(|error| CodecError::Decode(error.to_string()))
}

fn push_u32_le(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

/// Encode an RGBA8 frame as a deterministic uncompressed A8R8G8B8 DDS.
///
/// Frames with any alpha value round-trip exactly because all pixels are
/// written as 32-bit BGRA with 8-bit alpha. The output is bounded to 256 MiB
/// including the 128-byte header (so maximum-pixel frames may fail the total
/// output bound), 16,384 pixels per side, and 64 Mi pixels; oversize frames
/// return `CodecError::Unsupported`.
pub fn encode_dds(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions(width, height)?;
    let rgba = frame.rgba();
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::InvalidFrame("DDS RGBA size overflows".to_string()))?;
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "DDS frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let pixel_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("DDS output size overflows".to_string()))?;
    let total_bytes = (DDS_BASE_HEADER_BYTES as u64)
        .checked_add(pixel_bytes)
        .ok_or_else(|| CodecError::Unsupported("DDS output size overflows".to_string()))?;
    if total_bytes > MAX_DDS_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "DDS output exceeds the {MAX_DDS_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("DDS output size overflows".to_string()))?;
    let pitch = width
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("DDS pitch overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(DDS_MAGIC);
    push_u32_le(&mut bytes, DDS_HEADER_SIZE);
    push_u32_le(
        &mut bytes,
        DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PITCH | DDSD_PIXELFORMAT | DDSD_MIPMAPCOUNT,
    );
    push_u32_le(&mut bytes, height);
    push_u32_le(&mut bytes, width);
    push_u32_le(&mut bytes, pitch);
    push_u32_le(&mut bytes, 0);
    push_u32_le(&mut bytes, 1);
    for _ in 0..11 {
        push_u32_le(&mut bytes, 0);
    }
    push_u32_le(&mut bytes, DDS_PIXELFORMAT_SIZE);
    push_u32_le(&mut bytes, DDPF_RGB | DDPF_ALPHAPIXELS);
    push_u32_le(&mut bytes, 0);
    push_u32_le(&mut bytes, 32);
    push_u32_le(&mut bytes, 0x00FF_0000);
    push_u32_le(&mut bytes, 0x0000_FF00);
    push_u32_le(&mut bytes, 0x0000_00FF);
    push_u32_le(&mut bytes, 0xFF00_0000);
    push_u32_le(&mut bytes, DDSCAPS_TEXTURE);
    push_u32_le(&mut bytes, 0);
    push_u32_le(&mut bytes, 0);
    push_u32_le(&mut bytes, 0);
    push_u32_le(&mut bytes, 0);
    for pixel in rgba.chunks_exact(4) {
        bytes.push(pixel[2]);
        bytes.push(pixel[1]);
        bytes.push(pixel[0]);
        bytes.push(pixel[3]);
    }
    Ok(bytes)
}

/// Probe a DDS stream without allocating its pixels.
pub(crate) fn probe_dds(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    probe_dds_with_len(bytes, bytes.len())
}

/// Probe a DDS stream from a bounded header prefix plus the known file length.
pub(crate) fn probe_dds_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<MediaInfo, CodecError> {
    let header = parse_dds_with_len(bytes, total_len)?;
    let mut info = MediaInfo::empty(ContainerFormat::Dds);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("dds".to_string());
    info.video_bits_per_pixel = Some(header.bits_per_pixel);
    info.image_compression = Some(match header.pixel_format {
        DdsPixelFormat::Uncompressed(_) => "raw".to_string(),
        DdsPixelFormat::Blocks { codec, .. } => codec.compression_label().to_string(),
    });
    info.video_pixel_format = Some(header.pixel_format_label);
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_channel(raw: u32, mask: u32) -> u8 {
        if mask == 0 {
            return 255;
        }
        let shift = mask.trailing_zeros();
        let width = mask.count_ones();
        let max = if width == 32 {
            u32::MAX
        } else {
            (1u32 << width) - 1
        };
        let value = (raw & mask) >> shift;
        ((u64::from(value) * 255 + u64::from(max) / 2) / u64::from(max)) as u8
    }

    #[test]
    fn channel_decoder_matches_reference_for_all_mask_widths() {
        for width in 1..=32u32 {
            let shift_limit = 32 - width;
            for shift in 0..=shift_limit {
                let mask = if width == 32 {
                    u32::MAX
                } else {
                    ((1u32 << width) - 1) << shift
                };
                let decoder = DdsChannelDecoder::from_mask(mask);
                let max = if width == 32 {
                    u32::MAX
                } else {
                    (1u32 << width) - 1
                };
                let mut samples = vec![0u32, 1, max / 2, max, max.saturating_sub(1)];
                let mut state = (mask ^ (shift << 8))
                    .wrapping_mul(2_654_435_761)
                    .max(1);
                for _ in 0..64 {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    samples.push(state & max);
                }
                if width == 8 {
                    for value in 0..=max {
                        samples.push(value);
                    }
                }
                for value in samples {
                    let raw = if width == 32 {
                        value
                    } else {
                        (value << shift) | !mask
                    };
                    assert_eq!(
                        decoder.decode(raw),
                        reference_channel(raw, mask),
                        "width {width} shift {shift} raw {raw:#010X}"
                    );
                }
            }
        }
        assert_eq!(DdsChannelDecoder::from_mask(0).decode(0), 255);
    }

    #[test]
    fn probe_with_len_uses_logical_file_length() {
        let frame = Frame::new(2, 2, vec![255; 16]).expect("valid frame");
        let bytes = encode_dds(&frame).expect("encode DDS");
        let info = probe_dds_with_len(&bytes, 64 * 1024).expect("large padded DDS probe");
        assert_eq!(info.width, Some(2));
        assert_eq!(info.height, Some(2));
        assert_eq!(info.video_pixel_format.as_deref(), Some("A8R8G8B8"));
        let error = probe_dds_with_len(&bytes, bytes.len() - 1).unwrap_err();
        assert_eq!(error.code(), "decode");
    }

    fn reference_decode_blocks(
        codec: DdsBlockCodec,
        data: &[u8],
        width: usize,
        height: usize,
    ) -> Vec<u8> {
        let block_bytes = codec.block_bytes();
        let blocks_x = (width + 3) / 4;
        let blocks_y = (height + 3) / 4;
        let mut rgba = vec![0u8; width * height * 4];
        let mut pixels = [[0u8; 4]; 16];
        let mut offset = 0usize;
        for block_y in 0..blocks_y {
            for block_x in 0..blocks_x {
                let block = &data[offset..offset + block_bytes];
                offset += block_bytes;
                decode_block(codec, block, &mut pixels);
                for pixel_y in 0..4usize {
                    let y = block_y * 4 + pixel_y;
                    if y >= height {
                        continue;
                    }
                    for pixel_x in 0..4usize {
                        let x = block_x * 4 + pixel_x;
                        if x >= width {
                            continue;
                        }
                        let destination = (y * width + x) * 4;
                        rgba[destination..destination + 4]
                            .copy_from_slice(&pixels[pixel_y * 4 + pixel_x]);
                    }
                }
            }
        }
        rgba
    }

    #[test]
    fn decode_blocks_interior_and_cropped_matches_reference() {
        let codecs = [
            DdsBlockCodec::Bc1,
            DdsBlockCodec::Bc1Opaque,
            DdsBlockCodec::Bc2,
            DdsBlockCodec::Bc3,
            DdsBlockCodec::Bc4,
            DdsBlockCodec::Bc5,
            DdsBlockCodec::Bc6hUf16,
            DdsBlockCodec::Bc6hSf16,
            DdsBlockCodec::Bc7,
        ];
        let sizes = [
            (1usize, 1usize),
            (4, 4),
            (4, 8),
            (8, 4),
            (8, 8),
            (12, 8),
            (5, 3),
            (4, 5),
            (5, 4),
            (5, 5),
            (9, 9),
            (13, 7),
        ];
        for codec in codecs {
            for (width, height) in sizes {
                let blocks_x = (width + 3) / 4;
                let blocks_y = (height + 3) / 4;
                let data_len = blocks_x * blocks_y * codec.block_bytes();
                let data: Vec<u8> = (0..data_len)
                    .map(|index| (index * 73 + width * 11 + height * 7) as u8)
                    .collect();
                let mut actual = vec![0u8; width * height * 4];
                decode_blocks(codec, &data, width, height, &mut actual).expect("decode blocks");
                let expected = reference_decode_blocks(codec, &data, width, height);
                assert_eq!(actual, expected, "codec {codec:?} size {width}x{height}");
            }
        }
        let mut output = vec![0u8; 4 * 4 * 4];
        let error = decode_blocks(DdsBlockCodec::Bc1, &[0u8; 7], 4, 4, &mut output).unwrap_err();
        assert_eq!(error.code(), "decode");
    }

    #[test]
    fn decode_blocks_full_width_blocks_preserve_pixel_order_including_edge_rows() {
        let codecs = [
            DdsBlockCodec::Bc1,
            DdsBlockCodec::Bc1Opaque,
            DdsBlockCodec::Bc2,
            DdsBlockCodec::Bc3,
            DdsBlockCodec::Bc4,
            DdsBlockCodec::Bc5,
            DdsBlockCodec::Bc6hUf16,
            DdsBlockCodec::Bc6hSf16,
            DdsBlockCodec::Bc7,
        ];
        let sizes = [
            (4usize, 4usize),
            (8, 4),
            (4, 8),
            (12, 8),
            (4, 5),
            (8, 6),
            (7, 4),
            (11, 9),
        ];
        for codec in codecs {
            for (width, height) in sizes {
                let blocks_x = (width + 3) / 4;
                let blocks_y = (height + 3) / 4;
                let data_len = blocks_x * blocks_y * codec.block_bytes();
                let data: Vec<u8> = (0..data_len)
                    .map(|index| (index * 31 + width * 17 + height * 13 + 5) as u8)
                    .collect();
                let mut actual = vec![0xA5u8; width * height * 4];
                decode_blocks(codec, &data, width, height, &mut actual).expect("decode blocks");
                let expected = reference_decode_blocks(codec, &data, width, height);
                assert_eq!(
                    actual, expected,
                    "codec {codec:?} size {width}x{height}"
                );
            }
        }
    }
}
