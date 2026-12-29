//! Native KTX2 (Khronos Texture 2.0) image decoder and encoder.
//!
//! Decoding validates the 12-byte KTX2 identifier, the 68-byte header after
//! the identifier, the level index, the bounded level data ranges, and the
//! Khronos Data Format Descriptor (DFD) before allocating pixels. Only
//! uncompressed (`supercompressionScheme == 0`) 2D single-face, non-array,
//! non-3D textures are supported. Uncompressed formats are `R8_UNORM` (9),
//! `R8G8_UNORM` (16), `R8G8B8_UNORM`/`SRGB` (23/29), `B8G8R8_UNORM`/`SRGB`
//! (30/36), `R8G8B8A8_UNORM`/`SRGB` (37/43), and `B8G8R8A8_UNORM`/`SRGB`
//! (44/50). Block-compressed formats are `BC1_RGB_UNORM`/`SRGB` (131/132),
//! `BC1_RGBA_UNORM`/`SRGB` (133/134), `BC3_UNORM`/`SRGB` (137/138),
//! `BC4_UNORM` (139), `BC5_UNORM` (141), `BC6H_UFLOAT`/`SFLOAT` (143/144),
//! and `BC7_UNORM`/`SRGB` (145/146); BC4/BC5 SNORM (140/142), ETC, ASTC, and
//! other formats are unsupported. `typeSize` must be 1 (as required for
//! unpacked 8-bit and `_BLOCK` formats), the DFD must be the Khronos basic
//! block matching the format's color model (BC6H model 133, BC7 model 134),
//! texel block dimensions, bytesPlane, and samples (straight alpha), and sRGB
//! vkFormats require the SRGB transfer function (with LINEAR-qualified alpha
//! samples for formats whose DFD carries an alpha sample; the single
//! BC7 block sample is channel 0 with no qualifier, the BC6H_UFLOAT sample
//! carries the FLOAT qualifier with range 0..=1.0, and the BC6H_SFLOAT sample
//! carries FLOAT|SIGNED with range -1.0..=1.0). BC blocks reuse the DDS decoders: BC1_RGB's special value is
//! opaque black while BC1_RGBA's is transparent; BC3 decodes color and
//! interpolated alpha; BC4 outputs `[r,0,0,255]`; BC5 outputs `[r,g,0,255]`;
//! BC7 decodes all eight modes to straight-alpha RGBA8; BC6H decodes all
//! fourteen modes to opaque RGBA8 through bounded half-float linear-to-sRGB
//! conversion (values <= 0/NaN clip to 0, values >= 1/infinity clip to 255).
//! Non-multiple-of-4 dimensions crop partial blocks. sRGB bytes are returned
//! as-is in RGBA8 without linearization. Only level 0 (the base mip) is decoded into the
//! output frame; trailing mip entries are still validated for expected level
//! dimensions and sizes (exact texel bytes for uncompressed formats,
//! block-multiple sizes for block-compressed formats using clamped
//! `max(1, dimension >> level)` dimensions), alignment, file bounds, and
//! non-overlap, then ignored.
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

use crate::dds::{decode_blocks, DdsBlockCodec};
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
const VK_FORMAT_BC1_RGB_UNORM_BLOCK: u32 = 131;
const VK_FORMAT_BC1_RGB_SRGB_BLOCK: u32 = 132;
const VK_FORMAT_BC1_RGBA_UNORM_BLOCK: u32 = 133;
const VK_FORMAT_BC1_RGBA_SRGB_BLOCK: u32 = 134;
const VK_FORMAT_BC3_UNORM_BLOCK: u32 = 137;
const VK_FORMAT_BC3_SRGB_BLOCK: u32 = 138;
const VK_FORMAT_BC4_UNORM_BLOCK: u32 = 139;
const VK_FORMAT_BC4_SNORM_BLOCK: u32 = 140;
const VK_FORMAT_BC5_UNORM_BLOCK: u32 = 141;
const VK_FORMAT_BC5_SNORM_BLOCK: u32 = 142;
const VK_FORMAT_BC6H_UFLOAT_BLOCK: u32 = 143;
const VK_FORMAT_BC6H_SFLOAT_BLOCK: u32 = 144;
const VK_FORMAT_BC7_UNORM_BLOCK: u32 = 145;
const VK_FORMAT_BC7_SRGB_BLOCK: u32 = 146;

const KHR_DF_VENDOR_ID_KHRONOS: u32 = 0;
const KHR_DF_TYPE_BASIC_FORMAT: u32 = 0;
const KHR_DF_MAX_BASIC_VERSION: u32 = 2;
const KHR_DF_MODEL_RGBSDA: u8 = 1;
const KHR_DF_MODEL_BC1A: u8 = 128;
const KHR_DF_MODEL_BC3: u8 = 130;
const KHR_DF_MODEL_BC4: u8 = 131;
const KHR_DF_MODEL_BC5: u8 = 132;
const KHR_DF_MODEL_BC6H: u8 = 133;
const KHR_DF_MODEL_BC7: u8 = 134;
const KHR_DF_TRANSFER_UNSPECIFIED: u8 = 0;
const KHR_DF_TRANSFER_LINEAR: u8 = 1;
const KHR_DF_TRANSFER_SRGB: u8 = 2;
const KHR_DF_FLAG_ALPHA_PREMULTIPLIED: u8 = 1;
const KHR_DF_SAMPLE_DATATYPE_LINEAR: u8 = 0x10;
const KHR_DF_SAMPLE_DATATYPE_SIGNED: u8 = 0x40;
const KHR_DF_SAMPLE_DATATYPE_FLOAT: u8 = 0x80;
const KHR_DF_CHANNEL_RED: u8 = 0;
const KHR_DF_CHANNEL_GREEN: u8 = 1;
const KHR_DF_CHANNEL_BLUE: u8 = 2;
const KHR_DF_CHANNEL_ALPHA: u8 = 15;

const KTX2_ENCODE_SAMPLES: usize = 4;
const KTX2_ENCODE_DFD_BLOCK_BYTES: usize = 24 + 16 * KTX2_ENCODE_SAMPLES;
const KTX2_ENCODE_DFD_BYTES: usize = 4 + KTX2_ENCODE_DFD_BLOCK_BYTES;
const KTX2_ENCODE_DFD_OFFSET: usize = KTX2_HEADER_BYTES + KTX2_LEVEL_INDEX_ENTRY_BYTES;
const KTX2_ENCODE_LEVEL_OFFSET: usize = KTX2_ENCODE_DFD_OFFSET + KTX2_ENCODE_DFD_BYTES;

const KTX2_BLOCK_DIMENSIONS_4X4X1: u32 = 0x0000_0303;
const KHR_DF_CHANNEL_BC1A_ALPHA: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ktx2Layout {
    R8,
    R8G8,
    Rgb,
    Bgr,
    Rgba,
    Bgra,
}

impl Ktx2Layout {
    fn memory_channels(self) -> &'static [u8] {
        match self {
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
        match self {
            Ktx2Layout::R8 => [source[0], 0, 0, 255],
            Ktx2Layout::R8G8 => [source[0], source[1], 0, 255],
            Ktx2Layout::Rgb => [source[0], source[1], source[2], 255],
            Ktx2Layout::Bgr => [source[2], source[1], source[0], 255],
            Ktx2Layout::Rgba => [source[0], source[1], source[2], source[3]],
            Ktx2Layout::Bgra => [source[2], source[1], source[0], source[3]],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ktx2Pixels {
    Uncompressed(Ktx2Layout),
    Blocks(DdsBlockCodec),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ktx2ExpectedSample {
    bit_offset: u16,
    bit_length: u8,
    channel: u8,
    qualifiers: u8,
    sample_lower: u32,
    sample_upper: u32,
}

const KTX2_BLOCK_SAMPLE_UPPER: u32 = u32::MAX;
const KTX2_FLOAT_ONE: u32 = 0x3F80_0000;
const KTX2_FLOAT_NEGATIVE_ONE: u32 = 0xBF80_0000;

static KTX2_BC1_RGB_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 64,
    channel: KHR_DF_CHANNEL_RED,
    qualifiers: 0,
    sample_lower: 0,
    sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
}];
static KTX2_BC1_RGBA_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 64,
    channel: KHR_DF_CHANNEL_BC1A_ALPHA,
    qualifiers: 0,
    sample_lower: 0,
    sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
}];
static KTX2_BC3_SAMPLES: [Ktx2ExpectedSample; 2] = [
    Ktx2ExpectedSample {
        bit_offset: 0,
        bit_length: 64,
        channel: KHR_DF_CHANNEL_ALPHA,
        qualifiers: 0,
        sample_lower: 0,
        sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
    },
    Ktx2ExpectedSample {
        bit_offset: 64,
        bit_length: 64,
        channel: KHR_DF_CHANNEL_RED,
        qualifiers: 0,
        sample_lower: 0,
        sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
    },
];
static KTX2_BC4_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 64,
    channel: KHR_DF_CHANNEL_RED,
    qualifiers: 0,
    sample_lower: 0,
    sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
}];
static KTX2_BC5_SAMPLES: [Ktx2ExpectedSample; 2] = [
    Ktx2ExpectedSample {
        bit_offset: 0,
        bit_length: 64,
        channel: KHR_DF_CHANNEL_RED,
        qualifiers: 0,
        sample_lower: 0,
        sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
    },
    Ktx2ExpectedSample {
        bit_offset: 64,
        bit_length: 64,
        channel: KHR_DF_CHANNEL_GREEN,
        qualifiers: 0,
        sample_lower: 0,
        sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
    },
];
static KTX2_BC6H_UFLOAT_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 128,
    channel: KHR_DF_CHANNEL_RED,
    qualifiers: KHR_DF_SAMPLE_DATATYPE_FLOAT,
    sample_lower: 0,
    sample_upper: KTX2_FLOAT_ONE,
}];
static KTX2_BC6H_SFLOAT_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 128,
    channel: KHR_DF_CHANNEL_RED,
    qualifiers: KHR_DF_SAMPLE_DATATYPE_FLOAT | KHR_DF_SAMPLE_DATATYPE_SIGNED,
    sample_lower: KTX2_FLOAT_NEGATIVE_ONE,
    sample_upper: KTX2_FLOAT_ONE,
}];
static KTX2_BC7_SAMPLES: [Ktx2ExpectedSample; 1] = [Ktx2ExpectedSample {
    bit_offset: 0,
    bit_length: 128,
    channel: KHR_DF_CHANNEL_RED,
    qualifiers: 0,
    sample_lower: 0,
    sample_upper: KTX2_BLOCK_SAMPLE_UPPER,
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ktx2Format {
    vk_format: u32,
    name: &'static str,
    pixels: Ktx2Pixels,
    texel_size: u8,
    srgb: bool,
}

impl Ktx2Format {
    const fn is_srgb(self) -> bool {
        self.srgb
    }

    const fn is_block_compressed(self) -> bool {
        match self.pixels {
            Ktx2Pixels::Uncompressed(_) => false,
            Ktx2Pixels::Blocks(_) => true,
        }
    }

    const fn block_codec(self) -> Option<DdsBlockCodec> {
        match self.pixels {
            Ktx2Pixels::Uncompressed(_) => None,
            Ktx2Pixels::Blocks(codec) => Some(codec),
        }
    }

    const fn bits_per_pixel(self) -> u16 {
        match self.pixels {
            Ktx2Pixels::Uncompressed(_) => self.texel_size as u16 * 8,
            Ktx2Pixels::Blocks(codec) => codec.bits_per_pixel(),
        }
    }

    const fn compression_label(self) -> &'static str {
        match self.pixels {
            Ktx2Pixels::Uncompressed(_) => "raw",
            Ktx2Pixels::Blocks(codec) => codec.compression_label(),
        }
    }

    fn color_model(self) -> u8 {
        match self.vk_format {
            VK_FORMAT_BC1_RGB_UNORM_BLOCK
            | VK_FORMAT_BC1_RGB_SRGB_BLOCK
            | VK_FORMAT_BC1_RGBA_UNORM_BLOCK
            | VK_FORMAT_BC1_RGBA_SRGB_BLOCK => KHR_DF_MODEL_BC1A,
            VK_FORMAT_BC3_UNORM_BLOCK | VK_FORMAT_BC3_SRGB_BLOCK => KHR_DF_MODEL_BC3,
            VK_FORMAT_BC4_UNORM_BLOCK => KHR_DF_MODEL_BC4,
            VK_FORMAT_BC5_UNORM_BLOCK => KHR_DF_MODEL_BC5,
            VK_FORMAT_BC6H_UFLOAT_BLOCK | VK_FORMAT_BC6H_SFLOAT_BLOCK => KHR_DF_MODEL_BC6H,
            VK_FORMAT_BC7_UNORM_BLOCK | VK_FORMAT_BC7_SRGB_BLOCK => KHR_DF_MODEL_BC7,
            _ => KHR_DF_MODEL_RGBSDA,
        }
    }

    fn block_dimensions(self) -> u32 {
        if self.is_block_compressed() {
            KTX2_BLOCK_DIMENSIONS_4X4X1
        } else {
            0
        }
    }

    fn expected_block_samples(self) -> &'static [Ktx2ExpectedSample] {
        match self.vk_format {
            VK_FORMAT_BC1_RGB_UNORM_BLOCK | VK_FORMAT_BC1_RGB_SRGB_BLOCK => {
                &KTX2_BC1_RGB_SAMPLES[..]
            }
            VK_FORMAT_BC1_RGBA_UNORM_BLOCK | VK_FORMAT_BC1_RGBA_SRGB_BLOCK => {
                &KTX2_BC1_RGBA_SAMPLES[..]
            }
            VK_FORMAT_BC3_UNORM_BLOCK | VK_FORMAT_BC3_SRGB_BLOCK => &KTX2_BC3_SAMPLES[..],
            VK_FORMAT_BC4_UNORM_BLOCK => &KTX2_BC4_SAMPLES[..],
            VK_FORMAT_BC5_UNORM_BLOCK => &KTX2_BC5_SAMPLES[..],
            VK_FORMAT_BC6H_UFLOAT_BLOCK => &KTX2_BC6H_UFLOAT_SAMPLES[..],
            VK_FORMAT_BC6H_SFLOAT_BLOCK => &KTX2_BC6H_SFLOAT_SAMPLES[..],
            VK_FORMAT_BC7_UNORM_BLOCK | VK_FORMAT_BC7_SRGB_BLOCK => &KTX2_BC7_SAMPLES[..],
            _ => &[],
        }
    }

    fn memory_channels(self) -> &'static [u8] {
        match self.pixels {
            Ktx2Pixels::Uncompressed(layout) => layout.memory_channels(),
            Ktx2Pixels::Blocks(_) => &[],
        }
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
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::R8),
            texel_size: 1,
            srgb: false,
        },
        VK_FORMAT_R8G8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8_UNORM",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::R8G8),
            texel_size: 2,
            srgb: false,
        },
        VK_FORMAT_R8G8B8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8B8_UNORM",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Rgb),
            texel_size: 3,
            srgb: false,
        },
        VK_FORMAT_R8G8B8_SRGB => Ktx2Format {
            vk_format,
            name: "R8G8B8_SRGB",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Rgb),
            texel_size: 3,
            srgb: true,
        },
        VK_FORMAT_B8G8R8_UNORM => Ktx2Format {
            vk_format,
            name: "B8G8R8_UNORM",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Bgr),
            texel_size: 3,
            srgb: false,
        },
        VK_FORMAT_B8G8R8_SRGB => Ktx2Format {
            vk_format,
            name: "B8G8R8_SRGB",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Bgr),
            texel_size: 3,
            srgb: true,
        },
        VK_FORMAT_R8G8B8A8_UNORM => Ktx2Format {
            vk_format,
            name: "R8G8B8A8_UNORM",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Rgba),
            texel_size: 4,
            srgb: false,
        },
        VK_FORMAT_R8G8B8A8_SRGB => Ktx2Format {
            vk_format,
            name: "R8G8B8A8_SRGB",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Rgba),
            texel_size: 4,
            srgb: true,
        },
        VK_FORMAT_B8G8R8A8_UNORM => Ktx2Format {
            vk_format,
            name: "B8G8R8A8_UNORM",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Bgra),
            texel_size: 4,
            srgb: false,
        },
        VK_FORMAT_B8G8R8A8_SRGB => Ktx2Format {
            vk_format,
            name: "B8G8R8A8_SRGB",
            pixels: Ktx2Pixels::Uncompressed(Ktx2Layout::Bgra),
            texel_size: 4,
            srgb: true,
        },
        VK_FORMAT_BC1_RGB_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC1_RGB_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc1Opaque),
            texel_size: 8,
            srgb: false,
        },
        VK_FORMAT_BC1_RGB_SRGB_BLOCK => Ktx2Format {
            vk_format,
            name: "BC1_RGB_SRGB",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc1Opaque),
            texel_size: 8,
            srgb: true,
        },
        VK_FORMAT_BC1_RGBA_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC1_RGBA_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc1),
            texel_size: 8,
            srgb: false,
        },
        VK_FORMAT_BC1_RGBA_SRGB_BLOCK => Ktx2Format {
            vk_format,
            name: "BC1_RGBA_SRGB",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc1),
            texel_size: 8,
            srgb: true,
        },
        VK_FORMAT_BC3_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC3_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc3),
            texel_size: 16,
            srgb: false,
        },
        VK_FORMAT_BC3_SRGB_BLOCK => Ktx2Format {
            vk_format,
            name: "BC3_SRGB",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc3),
            texel_size: 16,
            srgb: true,
        },
        VK_FORMAT_BC4_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC4_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc4),
            texel_size: 8,
            srgb: false,
        },
        VK_FORMAT_BC5_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC5_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc5),
            texel_size: 16,
            srgb: false,
        },
        VK_FORMAT_BC4_SNORM_BLOCK => {
            return Err(CodecError::Unsupported(
                "KTX2 vkFormat 140 (BC4_SNORM) is not supported; only UNORM BC4 (139) is supported"
                    .to_string(),
            ));
        }
        VK_FORMAT_BC5_SNORM_BLOCK => {
            return Err(CodecError::Unsupported(
                "KTX2 vkFormat 142 (BC5_SNORM) is not supported; only UNORM BC5 (141) is supported"
                    .to_string(),
            ));
        }
        VK_FORMAT_BC6H_UFLOAT_BLOCK => Ktx2Format {
            vk_format,
            name: "BC6H_UFLOAT",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc6hUf16),
            texel_size: 16,
            srgb: false,
        },
        VK_FORMAT_BC6H_SFLOAT_BLOCK => Ktx2Format {
            vk_format,
            name: "BC6H_SFLOAT",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc6hSf16),
            texel_size: 16,
            srgb: false,
        },
        VK_FORMAT_BC7_UNORM_BLOCK => Ktx2Format {
            vk_format,
            name: "BC7_UNORM",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc7),
            texel_size: 16,
            srgb: false,
        },
        VK_FORMAT_BC7_SRGB_BLOCK => Ktx2Format {
            vk_format,
            name: "BC7_SRGB",
            pixels: Ktx2Pixels::Blocks(DdsBlockCodec::Bc7),
            texel_size: 16,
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
                "KTX2 vkFormat {other} is not supported; supported formats are R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB (37/43), B8G8R8A8_UNORM/SRGB (44/50), BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134), BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141), BC6H_UFLOAT/SFLOAT (143/144), and BC7_UNORM/SRGB (145/146)"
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

fn required_alignment(texel_size: u8) -> usize {
    let size = usize::from(texel_size);
    // lcm(texel_size, 4); compressed 8/16-byte blocks align to 8/16.
    let gcd = if size % 4 == 0 {
        4
    } else if size % 2 == 0 {
        2
    } else {
        1
    };
    size / gcd * 4
}

fn level_dimensions(width: u32, height: u32, level: u32) -> (u32, u32) {
    (
        width.checked_shr(level).unwrap_or(0).max(1),
        height.checked_shr(level).unwrap_or(0).max(1),
    )
}

fn expected_level_size(
    format: Ktx2Format,
    width: u32,
    height: u32,
    level: u32,
) -> Result<u64, CodecError> {
    let (level_width, level_height) = level_dimensions(width, height, level);
    if let Some(codec) = format.block_codec() {
        let blocks_x = (u64::from(level_width) + 3) / 4;
        let blocks_y = (u64::from(level_height) + 3) / 4;
        blocks_x
            .checked_mul(blocks_y)
            .and_then(|blocks| blocks.checked_mul(codec.block_bytes() as u64))
            .ok_or_else(|| {
                CodecError::Unsupported(format!("KTX2 level {level} size overflows"))
            })
    } else {
        u64::from(level_width)
            .checked_mul(u64::from(level_height))
            .and_then(|pixels| pixels.checked_mul(u64::from(format.texel_size)))
            .ok_or_else(|| {
                CodecError::Unsupported(format!("KTX2 level {level} size overflows"))
            })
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
        if block_size < 8 || block_size % 4 != 0 || block_size > dfd.len() - position {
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

            let expected_color_model = format.color_model();
            if color_model != expected_color_model {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD color model {color_model} must be {expected_color_model} for vkFormat {} ({})",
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
                    "KTX2 DFD transfer function {transfer} does not match non-sRGB vkFormat {} ({})",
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
            let expected_block_dimensions = format.block_dimensions();
            if block_dimensions != expected_block_dimensions {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD texel block dimensions 0x{block_dimensions:08X} must be 0x{expected_block_dimensions:08X} for vkFormat {} ({})",
                    format.vk_format, format.name
                )));
            }
            let expected_plane = u32::from(format.texel_size);
            if plane_word0 & 0xFF != expected_plane
                || (plane_word0 >> 8) != 0
                || plane_word1 != 0
            {
                let unit = if format.is_block_compressed() {
                    "texel block"
                } else {
                    "texel"
                };
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD bytesPlane does not match the {}-byte {unit} size of vkFormat {} ({})",
                    format.texel_size, format.vk_format, format.name
                )));
            }

            let sample_count = (block_size - 24) / 16;
            let expected_samples = format.expected_block_samples();
            let expected_channels = format.memory_channels();
            let expected_sample_count = if format.is_block_compressed() {
                expected_samples.len()
            } else {
                expected_channels.len()
            };
            if sample_count != expected_sample_count {
                return Err(CodecError::Decode(format!(
                    "KTX2 DFD sample count {sample_count} does not match vkFormat {} ({}) which requires {} samples",
                    format.vk_format, format.name, expected_sample_count
                )));
            }
            if format.is_block_compressed() {
                for sample_index in 0..sample_count {
                    let sample_offset = position + 24 + sample_index * 16;
                    let sample_word0 = read_u32_le(dfd, sample_offset, "DFD sample")?;
                    let sample_word1 = read_u32_le(dfd, sample_offset + 4, "DFD sample")?;
                    let lower = read_u32_le(dfd, sample_offset + 8, "DFD sample")?;
                    let upper = read_u32_le(dfd, sample_offset + 12, "DFD sample")?;
                    let bit_offset = (sample_word0 & 0xFFFF) as usize;
                    let bit_length = ((sample_word0 >> 16) & 0xFF) + 1;
                    let channel_byte = ((sample_word0 >> 24) & 0xFF) as u8;
                    let Some(&expected_sample) = expected_samples.get(sample_index) else {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample {sample_index} is missing for block-compressed {}",
                            format.name
                        )));
                    };
                    if bit_length != u32::from(expected_sample.bit_length) {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample {sample_index} bit length must be {} for block-compressed vkFormat {}",
                            expected_sample.bit_length, format.name
                        )));
                    }
                    if bit_offset != usize::from(expected_sample.bit_offset) {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample {sample_index} bit offset {bit_offset} must be {} for block-compressed vkFormat {}",
                            expected_sample.bit_offset, format.name
                        )));
                    }
                    let qualifiers = if expected_sample.channel == KHR_DF_CHANNEL_ALPHA
                        && format.is_srgb()
                    {
                        KHR_DF_SAMPLE_DATATYPE_LINEAR
                    } else {
                        0
                    };
                    let expected_byte =
                        expected_sample.channel | qualifiers | expected_sample.qualifiers;
                    if channel_byte != expected_byte {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample {sample_index} channel/qualifiers 0x{channel_byte:02X} does not match expected 0x{expected_byte:02X} for block-compressed {}",
                            format.name
                        )));
                    }
                    if sample_word1 != 0 {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample positions must be zero for 2D block-compressed vkFormat {} (sample {sample_index})",
                            format.name
                        )));
                    }
                    if lower != expected_sample.sample_lower || upper != expected_sample.sample_upper {
                        return Err(CodecError::Decode(format!(
                            "KTX2 DFD sample {sample_index} range must be {}..={} for block-compressed {}",
                            expected_sample.sample_lower, expected_sample.sample_upper, format.name
                        )));
                    }
                }
            } else {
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
                    let qualifiers = if expected_channel == KHR_DF_CHANNEL_ALPHA && format.is_srgb()
                    {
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
    parse_ktx2_with_len(bytes, bytes.len())
}

fn parse_ktx2_with_len(bytes: &[u8], total_len: usize) -> Result<Ktx2Header, CodecError> {
    if total_len > MAX_KTX2_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "KTX2 input exceeds the {MAX_KTX2_INPUT_BYTES}-byte limit"
        )));
    }
    if total_len < KTX2_IDENTIFIER.len() {
        return Err(CodecError::Decode(
            "truncated KTX2 identifier".to_string(),
        ));
    }
    if bytes[..KTX2_IDENTIFIER.len()] != KTX2_IDENTIFIER {
        return Err(CodecError::Decode(
            "not a KTX2 stream (invalid KTX 20 identifier)".to_string(),
        ));
    }
    if total_len < KTX2_HEADER_BYTES {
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
    validate_dimensions(width, height).map_err(map_dimension_error)?;
    let format = map_vk_format(vk_format)?;
    if type_size != 1 {
        return Err(CodecError::Decode(format!(
            "KTX2 typeSize {type_size} must be 1 for vkFormat {} ({})",
            format.vk_format, format.name
        )));
    }
    if format.is_block_compressed() && level_count == 0 {
        return Err(CodecError::Decode(format!(
            "KTX2 levelCount 0 is not allowed for block-compressed vkFormat {} ({})",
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

    let alignment = required_alignment(format.texel_size);
    let mut seen_ranges: Vec<(usize, usize)> = Vec::new();
    let mut level0_offset = 0usize;
    let mut level0_length = 0usize;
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
        if format.is_block_compressed()
            && byte_length % u64::from(format.texel_size) != 0
        {
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} byteLength {byte_length} must be a multiple of the {}-byte block size for {}",
                format.texel_size, format.name
            )));
        }
        let expected = expected_level_size(format, width, height, level)?;
        if byte_length != expected {
            let (level_width, level_height) = level_dimensions(width, height, level);
            return Err(CodecError::Decode(format!(
                "KTX2 level {level} data size {byte_length} does not match expected {expected} bytes for {} ({level_width}x{level_height})",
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
        if end > total_len {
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
/// Only level 0 (the base mip) is decoded into the returned RGBA8 frame.
/// Trailing mip levels are validated for their expected dimensions and byte
/// sizes (exact size for uncompressed formats, block-multiple sizes for
/// block-compressed formats), alignment, file bounds, and non-overlap, then
/// ignored. Block-compressed BC1/BC3/BC4/BC5/BC6H/BC7 level 0 crops partial
/// blocks for dimensions not divisible by four; sRGB variants return their
/// stored encoded bytes unchanged, and BC6H converts half-float RGB to opaque
/// sRGB RGBA8 with clipping.
/// Supercompression schemes, unsupported formats, cubemaps, arrays, 3D/1D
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
    let expected_data_length = usize::try_from(expected_level_size(
        header.format,
        header.width,
        header.height,
        0,
    )?)
    .map_err(|_| CodecError::Decode("KTX2 level 0 size overflows".to_string()))?;
    if data.len() != expected_data_length {
        return Err(CodecError::Decode(
            "KTX2 level 0 data size does not match dimensions".to_string(),
        ));
    }
    let mut rgba = vec![0u8; output_bytes];
    match header.format.pixels {
        Ktx2Pixels::Uncompressed(layout) => {
            let bytes_per_pixel = usize::from(header.format.texel_size);
            let mut destination = 0usize;
            for source in data.chunks_exact(bytes_per_pixel) {
                let pixel = layout.decode_pixel(source);
                rgba[destination..destination + 4].copy_from_slice(&pixel);
                destination += 4;
            }
        }
        Ktx2Pixels::Blocks(codec) => {
            let width = usize::try_from(header.width)
                .map_err(|_| CodecError::Decode("KTX2 width overflows".to_string()))?;
            let height = usize::try_from(header.height)
                .map_err(|_| CodecError::Decode("KTX2 height overflows".to_string()))?;
            decode_blocks(codec, data, width, height, &mut rgba)?;
        }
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
    probe_ktx2_with_len(bytes, bytes.len())
}

/// Probe KTX2 metadata from header/level-index/DFD/KVD bytes plus total length.
pub(crate) fn probe_ktx2_with_len(
    bytes: &[u8],
    total_len: usize,
) -> Result<MediaInfo, CodecError> {
    let header = parse_ktx2_with_len(bytes, total_len)?;
    let mut info = MediaInfo::empty(ContainerFormat::Ktx2);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("ktx2".to_string());
    info.image_vk_format = Some(header.vk_format);
    info.image_type_size = Some(header.type_size);
    info.image_mip_levels = Some(header.mip_levels);
    info.video_bits_per_pixel = Some(header.format.bits_per_pixel());
    info.image_compression = Some(header.format.compression_label().to_string());
    info.video_pixel_format = Some(header.format.name.to_string());
    Ok(info)
}
