//! Pure-Rust BC6H (BPTC HDR) and BC7 (BPTC LDR) block decoders.
//!
//! Both decoders consume one 16-byte block and emit sixteen RGBA8 pixels in
//! row-major order. They are allocation-free, bounded, and never panic on
//! arbitrary input.
//!
//! BC7 supports all eight modes, including 2- and 3-subset partitions,
//! shared and per-endpoint P-bits, component rotation, and the mode 4 index
//! selection bit. Endpoints are unquantized with bit replication and indices
//! use the BPTC interpolation weights with anchor-index fix-up. Alpha is
//! straight (not premultiplied). A block whose mode prefix is the reserved
//! all-zero pattern decodes to transparent black (`[0, 0, 0, 0]`), matching
//! the BPTC hardware and reference decoder convention; this is a defined
//! block-level result, not a container error.
//!
//! BC6H supports all fourteen endpoint modes (two-subset modes 1-10 with the
//! 32 partition sets and one-subset modes 11-14), unsigned UF16 and signed
//! SF16 endpoint reconstruction, delta sign extension, inverse endpoint
//! transforms, unquantization, 3/4-bit index interpolation, and the reserved
//! mode opaque-black result (`[0, 0, 0, 255]`). Decoded RGB half values are
//! converted to linear `f32` and then to RGBA8 by clipping values `<= 0` or
//! NaN to 0 and values `>= 1` (including positive infinity) to 255, followed
//! by the standard sRGB transfer curve with rounding; this reuses the same
//! conversion as the crate's OpenEXR/RGBE HDR RGBA8 output, so highlights
//! above 1.0 and negative SF16 values are clipped in the RGBA8 frame. Alpha
//! is always 255. The integer endpoint, transform, index, and interpolation
//! stages are exact; the final half-to-float and sRGB conversion follows the
//! crate's floating-point HDR conversion path.
//!
//! The block layouts, lookup tables, and decoding algorithm are ported from
//! `bcdec.h` v0.985 by Sergii Kudlai, available under MIT or the Unlicense
//! (see `docs/third-party/bcdec-MIT-Unlicense.txt`).

use crate::openexr::linear_to_srgb8;

struct BitReader {
    bits: u128,
    position: u32,
}

impl BitReader {
    fn new(block: &[u8]) -> Self {
        let mut bytes = [0u8; 16];
        let length = block.len().min(16);
        bytes[..length].copy_from_slice(&block[..length]);
        Self {
            bits: u128::from_le_bytes(bytes),
            position: 0,
        }
    }

    /// Read `count` bits in LSB-first order. Reads past the 128-bit block
    /// return zero bits deterministically.
    fn read(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        let shift = self.position;
        self.position = self.position.saturating_add(count);
        if shift >= 128 {
            return 0;
        }
        let mask = (1u128 << count) - 1;
        ((self.bits >> shift) & mask) as i32
    }

    /// Read `count` bits LSB-first and reverse their order (BC6H modes 13
    /// and 14 endpoint fields).
    fn read_reversed(&mut self, count: u32) -> i32 {
        let mut source = self.read(count) as u32;
        let mut result = 0u32;
        for _ in 0..count {
            result = (result << 1) | (source & 1);
            source >>= 1;
        }
        result as i32
    }
}

fn interpolate(a: i32, b: i32, weights: &[i32], index: i32) -> i32 {
    let weight = weights.get(index as usize).copied().unwrap_or(0);
    (a * (64 - weight) + b * weight + 32) >> 6
}

const BC7_RGBA_BITS: [u32; 8] = [4, 6, 5, 7, 5, 7, 7, 5];
const BC7_ALPHA_BITS: [u32; 8] = [0, 0, 0, 0, 6, 8, 7, 5];
const BC7_HAS_PBITS: u8 = 0b1100_1011;

const BC7_WEIGHT2: [i32; 4] = [0, 21, 43, 64];
const BC7_WEIGHT3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const BC7_WEIGHT4: [i32; 16] = [
    0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64,
];

const BC7_PARTITION_SETS_TWO: [[[u8; 4]; 4]; 64] = [
    [[128, 0, 1, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 0, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 129]],
    [[128, 1, 1, 1], [0, 1, 1, 1], [0, 1, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [0, 1, 1, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 1, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 0, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 1], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [0, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [1, 1, 1, 0], [1, 1, 1, 129]],
    [[128, 1, 129, 1], [0, 0, 0, 1], [0, 0, 0, 0], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 0, 0, 0], [1, 1, 1, 0]],
    [[128, 1, 129, 1], [0, 0, 1, 1], [0, 0, 0, 1], [0, 0, 0, 0]],
    [[128, 0, 129, 1], [0, 0, 0, 1], [0, 0, 0, 0], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [129, 1, 0, 0], [1, 1, 1, 0]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 0, 0, 0], [1, 1, 0, 0]],
    [[128, 1, 1, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 0, 0, 129]],
    [[128, 0, 129, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [129, 0, 0, 0], [1, 1, 0, 0]],
    [[128, 1, 129, 0], [0, 1, 1, 0], [0, 1, 1, 0], [0, 1, 1, 0]],
    [[128, 0, 129, 1], [0, 1, 1, 0], [0, 1, 1, 0], [1, 1, 0, 0]],
    [[128, 0, 0, 1], [0, 1, 1, 1], [129, 1, 1, 0], [1, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [129, 1, 1, 1], [0, 0, 0, 0]],
    [[128, 1, 129, 1], [0, 0, 0, 1], [1, 0, 0, 0], [1, 1, 1, 0]],
    [[128, 0, 129, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 1, 0, 0]],
    [[128, 1, 0, 1], [0, 1, 0, 1], [0, 1, 0, 1], [0, 1, 0, 129]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [0, 0, 0, 0], [1, 1, 1, 129]],
    [[128, 1, 0, 1], [1, 0, 129, 0], [0, 1, 0, 1], [1, 0, 1, 0]],
    [[128, 0, 1, 1], [0, 0, 1, 1], [129, 1, 0, 0], [1, 1, 0, 0]],
    [[128, 0, 129, 1], [1, 1, 0, 0], [0, 0, 1, 1], [1, 1, 0, 0]],
    [[128, 1, 0, 1], [0, 1, 0, 1], [129, 0, 1, 0], [1, 0, 1, 0]],
    [[128, 1, 1, 0], [1, 0, 0, 1], [0, 1, 1, 0], [1, 0, 0, 129]],
    [[128, 1, 0, 1], [1, 0, 1, 0], [1, 0, 1, 0], [0, 1, 0, 129]],
    [[128, 1, 129, 1], [0, 0, 1, 1], [1, 1, 0, 0], [1, 1, 1, 0]],
    [[128, 0, 0, 1], [0, 0, 1, 1], [129, 1, 0, 0], [1, 0, 0, 0]],
    [[128, 0, 129, 1], [0, 0, 1, 0], [0, 1, 0, 0], [1, 1, 0, 0]],
    [[128, 0, 129, 1], [1, 0, 1, 1], [1, 1, 0, 1], [1, 1, 0, 0]],
    [[128, 1, 129, 0], [1, 0, 0, 1], [1, 0, 0, 1], [0, 1, 1, 0]],
    [[128, 0, 1, 1], [1, 1, 0, 0], [1, 1, 0, 0], [0, 0, 1, 129]],
    [[128, 1, 1, 0], [0, 1, 1, 0], [1, 0, 0, 1], [1, 0, 0, 129]],
    [[128, 0, 0, 0], [0, 1, 129, 0], [0, 1, 1, 0], [0, 0, 0, 0]],
    [[128, 1, 0, 0], [1, 1, 129, 0], [0, 1, 0, 0], [0, 0, 0, 0]],
    [[128, 0, 129, 0], [0, 1, 1, 1], [0, 0, 1, 0], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [0, 0, 129, 0], [0, 1, 1, 1], [0, 0, 1, 0]],
    [[128, 0, 0, 0], [0, 1, 0, 0], [129, 1, 1, 0], [0, 1, 0, 0]],
    [[128, 1, 1, 0], [1, 1, 0, 0], [1, 0, 0, 1], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [0, 1, 1, 0], [1, 1, 0, 0], [1, 0, 0, 129]],
    [[128, 1, 129, 0], [0, 0, 1, 1], [1, 0, 0, 1], [1, 1, 0, 0]],
    [[128, 0, 129, 1], [1, 0, 0, 1], [1, 1, 0, 0], [0, 1, 1, 0]],
    [[128, 1, 1, 0], [1, 1, 0, 0], [1, 1, 0, 0], [1, 0, 0, 129]],
    [[128, 1, 1, 0], [0, 0, 1, 1], [0, 0, 1, 1], [1, 0, 0, 129]],
    [[128, 1, 1, 1], [1, 1, 1, 0], [1, 0, 0, 0], [0, 0, 0, 129]],
    [[128, 0, 0, 1], [1, 0, 0, 0], [1, 1, 1, 0], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [0, 0, 1, 1], [0, 0, 1, 129]],
    [[128, 0, 129, 1], [0, 0, 1, 1], [1, 1, 1, 1], [0, 0, 0, 0]],
    [[128, 0, 129, 0], [0, 0, 1, 0], [1, 1, 1, 0], [1, 1, 1, 0]],
    [[128, 1, 0, 0], [0, 1, 0, 0], [0, 1, 1, 1], [0, 1, 1, 129]],
];

const BC7_PARTITION_SETS_THREE: [[[u8; 4]; 4]; 64] = [
    [[128, 0, 1, 129], [0, 0, 1, 1], [0, 2, 2, 1], [2, 2, 2, 130]],
    [[128, 0, 0, 129], [0, 0, 1, 1], [130, 2, 1, 1], [2, 2, 2, 1]],
    [[128, 0, 0, 0], [2, 0, 0, 1], [130, 2, 1, 1], [2, 2, 1, 129]],
    [[128, 2, 2, 130], [0, 0, 2, 2], [0, 0, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 1, 2, 2], [1, 1, 2, 130]],
    [[128, 0, 1, 129], [0, 0, 1, 1], [0, 0, 2, 2], [0, 0, 2, 130]],
    [[128, 0, 2, 130], [0, 0, 2, 2], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 1, 1], [0, 0, 1, 1], [130, 2, 1, 1], [2, 2, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 1, 1, 1], [2, 2, 2, 130]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [129, 1, 1, 1], [2, 2, 2, 130]],
    [[128, 0, 0, 0], [1, 1, 129, 1], [2, 2, 2, 2], [2, 2, 2, 130]],
    [[128, 0, 1, 2], [0, 0, 129, 2], [0, 0, 1, 2], [0, 0, 1, 130]],
    [[128, 1, 1, 2], [0, 1, 129, 2], [0, 1, 1, 2], [0, 1, 1, 130]],
    [[128, 1, 2, 2], [0, 129, 2, 2], [0, 1, 2, 2], [0, 1, 2, 130]],
    [[128, 0, 1, 129], [0, 1, 1, 2], [1, 1, 2, 2], [1, 2, 2, 130]],
    [[128, 0, 1, 129], [2, 0, 0, 1], [130, 2, 0, 0], [2, 2, 2, 0]],
    [[128, 0, 0, 129], [0, 0, 1, 1], [0, 1, 1, 2], [1, 1, 2, 130]],
    [[128, 1, 1, 129], [0, 0, 1, 1], [130, 0, 0, 1], [2, 2, 0, 0]],
    [[128, 0, 0, 0], [1, 1, 2, 2], [129, 1, 2, 2], [1, 1, 2, 130]],
    [[128, 0, 2, 130], [0, 0, 2, 2], [0, 0, 2, 2], [1, 1, 1, 129]],
    [[128, 1, 1, 129], [0, 1, 1, 1], [0, 2, 2, 2], [0, 2, 2, 130]],
    [[128, 0, 0, 129], [0, 0, 0, 1], [130, 2, 2, 1], [2, 2, 2, 1]],
    [[128, 0, 0, 0], [0, 0, 129, 1], [0, 1, 2, 2], [0, 1, 2, 130]],
    [[128, 0, 0, 0], [1, 1, 0, 0], [130, 2, 129, 0], [2, 2, 1, 0]],
    [[128, 1, 2, 130], [0, 129, 2, 2], [0, 0, 1, 1], [0, 0, 0, 0]],
    [[128, 0, 1, 2], [0, 0, 1, 2], [129, 1, 2, 2], [2, 2, 2, 130]],
    [[128, 1, 1, 0], [1, 2, 130, 1], [129, 2, 2, 1], [0, 1, 1, 0]],
    [[128, 0, 0, 0], [0, 1, 129, 0], [1, 2, 130, 1], [1, 2, 2, 1]],
    [[128, 0, 2, 2], [1, 1, 0, 2], [129, 1, 0, 2], [0, 0, 2, 130]],
    [[128, 1, 1, 0], [0, 129, 1, 0], [2, 0, 0, 2], [2, 2, 2, 130]],
    [[128, 0, 1, 1], [0, 1, 2, 2], [0, 1, 130, 2], [0, 0, 1, 129]],
    [[128, 0, 0, 0], [2, 0, 0, 0], [130, 2, 1, 1], [2, 2, 2, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 2], [129, 1, 2, 2], [1, 2, 2, 130]],
    [[128, 2, 2, 130], [0, 0, 2, 2], [0, 0, 1, 2], [0, 0, 1, 129]],
    [[128, 0, 1, 129], [0, 0, 1, 2], [0, 0, 2, 2], [0, 2, 2, 130]],
    [[128, 1, 2, 0], [0, 129, 2, 0], [0, 1, 130, 0], [0, 1, 2, 0]],
    [[128, 0, 0, 0], [1, 1, 129, 1], [2, 2, 130, 2], [0, 0, 0, 0]],
    [[128, 1, 2, 0], [1, 2, 0, 1], [130, 0, 129, 2], [0, 1, 2, 0]],
    [[128, 1, 2, 0], [2, 0, 1, 2], [129, 130, 0, 1], [0, 1, 2, 0]],
    [[128, 0, 1, 1], [2, 2, 0, 0], [1, 1, 130, 2], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [1, 1, 130, 2], [2, 2, 0, 0], [0, 0, 1, 129]],
    [[128, 1, 0, 129], [0, 1, 0, 1], [2, 2, 2, 2], [2, 2, 2, 130]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [130, 1, 2, 1], [2, 1, 2, 129]],
    [[128, 0, 2, 2], [1, 129, 2, 2], [0, 0, 2, 2], [1, 1, 2, 130]],
    [[128, 0, 2, 130], [0, 0, 1, 1], [0, 0, 2, 2], [0, 0, 1, 129]],
    [[128, 2, 2, 0], [1, 2, 130, 1], [0, 2, 2, 0], [1, 2, 2, 129]],
    [[128, 1, 0, 1], [2, 2, 130, 2], [2, 2, 2, 2], [0, 1, 0, 129]],
    [[128, 0, 0, 0], [2, 1, 2, 1], [130, 1, 2, 1], [2, 1, 2, 129]],
    [[128, 1, 0, 129], [0, 1, 0, 1], [0, 1, 0, 1], [2, 2, 2, 130]],
    [[128, 2, 2, 130], [0, 1, 1, 1], [0, 2, 2, 2], [0, 1, 1, 129]],
    [[128, 0, 0, 2], [1, 129, 1, 2], [0, 0, 0, 2], [1, 1, 1, 130]],
    [[128, 0, 0, 0], [2, 129, 1, 2], [2, 1, 1, 2], [2, 1, 1, 130]],
    [[128, 2, 2, 2], [0, 129, 1, 1], [0, 1, 1, 1], [0, 2, 2, 130]],
    [[128, 0, 0, 2], [1, 1, 1, 2], [129, 1, 1, 2], [0, 0, 0, 130]],
    [[128, 1, 1, 0], [0, 129, 1, 0], [0, 1, 1, 0], [2, 2, 2, 130]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [2, 1, 129, 2], [2, 1, 1, 130]],
    [[128, 1, 1, 0], [0, 129, 1, 0], [2, 2, 2, 2], [2, 2, 2, 130]],
    [[128, 0, 2, 2], [0, 0, 1, 1], [0, 0, 129, 1], [0, 0, 2, 130]],
    [[128, 0, 2, 2], [1, 1, 2, 2], [129, 1, 2, 2], [0, 0, 2, 130]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0], [2, 129, 1, 130]],
    [[128, 0, 0, 130], [0, 0, 0, 1], [0, 0, 0, 2], [0, 0, 0, 129]],
    [[128, 2, 2, 2], [1, 2, 2, 2], [0, 2, 2, 2], [129, 2, 2, 130]],
    [[128, 1, 0, 129], [2, 2, 2, 2], [2, 2, 2, 2], [2, 2, 2, 130]],
    [[128, 1, 1, 129], [2, 0, 1, 1], [130, 2, 0, 1], [2, 2, 2, 0]],
];

fn interpolate_color(
    endpoints: &[[i32; 4]; 6],
    subset: usize,
    weights: &[i32],
    index: i32,
) -> [i32; 4] {
    let first = subset * 2;
    let second = first + 1;
    [
        interpolate(endpoints[first][0], endpoints[second][0], weights, index),
        interpolate(endpoints[first][1], endpoints[second][1], weights, index),
        interpolate(endpoints[first][2], endpoints[second][2], weights, index),
        interpolate(endpoints[first][3], endpoints[second][3], weights, index),
    ]
}

/// Decode one BC7 block into sixteen straight-alpha RGBA8 pixels.
pub(crate) fn decode_bc7_block(block: &[u8], out: &mut [[u8; 4]; 16]) {
    let mut reader = BitReader::new(block);

    let mut mode = 0usize;
    while mode < 8 && reader.read(1) == 0 {
        mode += 1;
    }
    if mode >= 8 {
        for pixel in out.iter_mut() {
            *pixel = [0, 0, 0, 0];
        }
        return;
    }

    let mut partition = 0usize;
    let mut num_partitions = 1usize;
    let mut rotation = 0i32;
    let mut index_selection_bit = 0i32;

    if matches!(mode, 0 | 1 | 2 | 3 | 7) {
        num_partitions = if mode == 0 || mode == 2 { 3 } else { 2 };
        let partition_bits = if mode == 0 { 4 } else { 6 };
        partition = reader.read(partition_bits) as usize;
    }
    let num_endpoints = num_partitions * 2;

    if mode == 4 || mode == 5 {
        rotation = reader.read(2);
        if mode == 4 {
            index_selection_bit = reader.read(1);
        }
    }

    let mut endpoints = [[0i32; 4]; 6];
    for component in 0..3 {
        for endpoint in 0..num_endpoints {
            endpoints[endpoint][component] = reader.read(BC7_RGBA_BITS[mode]);
        }
    }
    if BC7_ALPHA_BITS[mode] > 0 {
        for endpoint in 0..num_endpoints {
            endpoints[endpoint][3] = reader.read(BC7_ALPHA_BITS[mode]);
        }
    }

    let mode_has_pbits = matches!(mode, 0 | 1 | 3 | 6 | 7);
    if mode_has_pbits {
        for endpoint in endpoints.iter_mut().take(num_endpoints) {
            for component in endpoint.iter_mut() {
                *component <<= 1;
            }
        }
        if mode == 1 {
            let first = reader.read(1);
            let second = reader.read(1);
            for component in 0..3 {
                endpoints[0][component] |= first;
                endpoints[1][component] |= first;
                endpoints[2][component] |= second;
                endpoints[3][component] |= second;
            }
        } else if (u32::from(BC7_HAS_PBITS) >> mode) & 1 != 0 {
            for endpoint in endpoints.iter_mut().take(num_endpoints) {
                let pbit = reader.read(1);
                for component in endpoint.iter_mut() {
                    *component |= pbit;
                }
            }
        }
    }

    let shared_pbit = (u32::from(BC7_HAS_PBITS) >> mode) & 1;
    for endpoint in endpoints.iter_mut().take(num_endpoints) {
        let color_bits = BC7_RGBA_BITS[mode] + shared_pbit;
        for component in 0..3 {
            endpoint[component] <<= 8 - color_bits;
            endpoint[component] |= endpoint[component] >> color_bits;
        }
        let alpha_bits = BC7_ALPHA_BITS[mode] + shared_pbit;
        endpoint[3] <<= 8 - alpha_bits;
        endpoint[3] |= endpoint[3] >> alpha_bits;
    }
    if BC7_ALPHA_BITS[mode] == 0 {
        for endpoint in endpoints.iter_mut().take(num_endpoints) {
            endpoint[3] = 0xFF;
        }
    }

    let index_bits: u32 = match mode {
        0 | 1 => 3,
        6 => 4,
        _ => 2,
    };
    let index_bits2: u32 = match mode {
        4 => 3,
        5 => 2,
        _ => 0,
    };
    let weights: &[i32] = match index_bits {
        2 => &BC7_WEIGHT2[..],
        3 => &BC7_WEIGHT3[..],
        _ => &BC7_WEIGHT4[..],
    };
    let weights2: &[i32] = match index_bits2 {
        2 => &BC7_WEIGHT2[..],
        _ => &BC7_WEIGHT3[..],
    };

    let mut indices = [[0i32; 4]; 4];
    for i in 0..4usize {
        for j in 0..4usize {
            let partition_set = if num_partitions == 1 {
                if (i | j) != 0 { 0u8 } else { 128u8 }
            } else {
                let table = if num_partitions == 2 {
                    &BC7_PARTITION_SETS_TWO
                } else {
                    &BC7_PARTITION_SETS_THREE
                };
                table[partition][i][j]
            };
            let mut bits = index_bits;
            if partition_set & 0x80 != 0 {
                bits -= 1;
            }
            indices[i][j] = reader.read(bits);
        }
    }

    for i in 0..4usize {
        for j in 0..4usize {
            let mut partition_set = if num_partitions == 1 {
                if (i | j) != 0 { 0u8 } else { 128u8 }
            } else {
                let table = if num_partitions == 2 {
                    &BC7_PARTITION_SETS_TWO
                } else {
                    &BC7_PARTITION_SETS_THREE
                };
                table[partition][i][j]
            };
            partition_set &= 0x03;
            let subset = partition_set as usize;
            let index = indices[i][j];
            let mut pixel = if index_bits2 == 0 {
                interpolate_color(&endpoints, subset, weights, index)
            } else {
                let secondary_bits = if (i | j) != 0 {
                    index_bits2
                } else {
                    index_bits2 - 1
                };
                let index2 = reader.read(secondary_bits);
                if index_selection_bit == 0 {
                    let mut rgba = interpolate_color(&endpoints, subset, weights, index);
                    rgba[3] = interpolate(
                        endpoints[subset * 2][3],
                        endpoints[subset * 2 + 1][3],
                        weights2,
                        index2,
                    );
                    rgba
                } else {
                    let mut rgba = interpolate_color(&endpoints, subset, weights2, index2);
                    rgba[3] = interpolate(
                        endpoints[subset * 2][3],
                        endpoints[subset * 2 + 1][3],
                        weights,
                        index,
                    );
                    rgba
                }
            };
            match rotation {
                1 => pixel.swap(0, 3),
                2 => pixel.swap(1, 3),
                3 => pixel.swap(2, 3),
                _ => {}
            }
            out[i * 4 + j] = [
                pixel[0] as u8,
                pixel[1] as u8,
                pixel[2] as u8,
                pixel[3] as u8,
            ];
        }
    }
}

const BC6H_BITS: [[i32; 14]; 4] = [
    [10, 7, 11, 11, 11, 9, 8, 8, 8, 6, 10, 11, 12, 16],
    [5, 6, 5, 4, 4, 5, 6, 5, 5, 6, 10, 9, 8, 4],
    [5, 6, 4, 5, 4, 5, 5, 6, 5, 6, 10, 9, 8, 4],
    [5, 6, 4, 4, 5, 5, 5, 5, 6, 6, 10, 9, 8, 4],
];

const BC6H_WEIGHT3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const BC6H_WEIGHT4: [i32; 16] = [
    0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64,
];

const BC6H_PARTITION_SETS: [[[u8; 4]; 4]; 32] = [
    [[128, 0, 1, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 0, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 129]],
    [[128, 1, 1, 1], [0, 1, 1, 1], [0, 1, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [0, 1, 1, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 0, 1, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 0, 1, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 1], [0, 0, 1, 129]],
    [[128, 0, 1, 1], [0, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 1], [0, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 1], [0, 1, 1, 129]],
    [[128, 0, 0, 1], [0, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [1, 1, 1, 1], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0], [1, 1, 1, 129]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [1, 1, 1, 0], [1, 1, 1, 129]],
    [[128, 1, 129, 1], [0, 0, 0, 1], [0, 0, 0, 0], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 0, 0, 0], [1, 1, 1, 0]],
    [[128, 1, 129, 1], [0, 0, 1, 1], [0, 0, 0, 1], [0, 0, 0, 0]],
    [[128, 0, 129, 1], [0, 0, 0, 1], [0, 0, 0, 0], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [129, 1, 0, 0], [1, 1, 1, 0]],
    [[128, 0, 0, 0], [0, 0, 0, 0], [129, 0, 0, 0], [1, 1, 0, 0]],
    [[128, 1, 1, 1], [0, 0, 1, 1], [0, 0, 1, 1], [0, 0, 0, 129]],
    [[128, 0, 129, 1], [0, 0, 0, 1], [0, 0, 0, 1], [0, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 0, 0, 0], [129, 0, 0, 0], [1, 1, 0, 0]],
    [[128, 1, 129, 0], [0, 1, 1, 0], [0, 1, 1, 0], [0, 1, 1, 0]],
    [[128, 0, 129, 1], [0, 1, 1, 0], [0, 1, 1, 0], [1, 1, 0, 0]],
    [[128, 0, 0, 1], [0, 1, 1, 1], [129, 1, 1, 0], [1, 0, 0, 0]],
    [[128, 0, 0, 0], [1, 1, 1, 1], [129, 1, 1, 1], [0, 0, 0, 0]],
    [[128, 1, 129, 1], [0, 0, 0, 1], [1, 0, 0, 0], [1, 1, 1, 0]],
    [[128, 0, 129, 1], [1, 0, 0, 1], [1, 0, 0, 1], [1, 1, 0, 0]],
];

fn extend_sign(val: i32, bits: i32) -> i32 {
    (val << (32 - bits)) >> (32 - bits)
}

fn transform_inverse(val: i32, a0: i32, bits: i32, signed: bool) -> i32 {
    let mut value = (val + a0) & ((1 << bits) - 1);
    if signed {
        value = extend_sign(value, bits);
    }
    value
}

fn unquantize(mut val: i32, bits: i32, signed: bool) -> i32 {
    if !signed {
        if bits >= 15 {
            val
        } else if val == 0 {
            0
        } else if val == (1 << bits) - 1 {
            0xFFFF
        } else {
            ((val << 16) + 0x8000) >> bits
        }
    } else if bits >= 16 {
        val
    } else {
        let mut sign = false;
        if val < 0 {
            sign = true;
            val = -val;
        }
        let mut unq = if val == 0 {
            0
        } else if val >= (1 << (bits - 1)) - 1 {
            0x7FFF
        } else {
            ((val << 15) + 0x4000) >> (bits - 1)
        };
        if sign {
            unq = -unq;
        }
        unq
    }
}

fn finish_unquantize(val: i32, signed: bool) -> u16 {
    if !signed {
        ((val * 31) >> 6) as u16
    } else {
        let mut magnitude = if val < 0 {
            -(((-val) * 31) >> 5)
        } else {
            (val * 31) >> 5
        };
        let mut sign = 0u16;
        if magnitude < 0 {
            sign = 0x8000;
            magnitude = -magnitude;
        }
        sign | (magnitude as u16)
    }
}

/// Fast IEEE-754 binary16 to binary32 conversion matching the bcdec
/// reference helper, including zeros, denormals, infinities, and NaN.
fn half_to_float_quick(half: u16) -> f32 {
    const SHIFTED_EXP: u32 = 0x7c00 << 13;
    const MAGIC_BITS: u32 = 113 << 23;
    let sign = u32::from(half & 0x8000) << 16;

    let mut value = u32::from(half & 0x7FFF) << 13;
    let exp = SHIFTED_EXP & value;
    value = value.wrapping_add((127 - 15) << 23);
    if exp == SHIFTED_EXP {
        value = value.wrapping_add((128 - 16) << 23);
        f32::from_bits(value | sign)
    } else if exp == 0 {
        value = value.wrapping_add(1 << 23);
        let renormalized = f32::from_bits(value) - f32::from_bits(MAGIC_BITS);
        f32::from_bits(renormalized.to_bits() | sign)
    } else {
        f32::from_bits(value | sign)
    }
}

/// Decode one BC6H block (UF16 when `signed` is false, SF16 when true) into
/// sixteen opaque RGBA8 pixels.
pub(crate) fn decode_bc6h_block(block: &[u8], signed: bool, out: &mut [[u8; 4]; 16]) {
    let mut reader = BitReader::new(block);
    let mut r = [0i32; 4];
    let mut g = [0i32; 4];
    let mut b = [0i32; 4];
    let mut partition = 0i32;
    let mut mode = reader.read(2);
    if mode > 1 {
        mode |= reader.read(3) << 2;
    }

    match mode {
        0 => {
            g[2] |= reader.read(1) << 4;
            b[2] |= reader.read(1) << 4;
            b[3] |= reader.read(1) << 4;
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(5);
            g[3] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(5);
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(5);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(5);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(5);
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 0;
        }
        1 => {
            g[2] |= reader.read(1) << 5;
            g[3] |= reader.read(1) << 4;
            g[3] |= reader.read(1) << 5;
            r[0] |= reader.read(7);
            b[3] |= reader.read(1);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(7);
            b[2] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 2;
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(7);
            b[3] |= reader.read(1) << 3;
            b[3] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(6);
            g[2] |= reader.read(4);
            g[1] |= reader.read(6);
            g[3] |= reader.read(4);
            b[1] |= reader.read(6);
            b[2] |= reader.read(4);
            r[2] |= reader.read(6);
            r[3] |= reader.read(6);
            partition = reader.read(5);
            mode = 1;
        }
        2 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(5);
            r[0] |= reader.read(1) << 10;
            g[2] |= reader.read(4);
            g[1] |= reader.read(4);
            g[0] |= reader.read(1) << 10;
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(4);
            b[0] |= reader.read(1) << 10;
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(5);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(5);
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 2;
        }
        6 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(4);
            r[0] |= reader.read(1) << 10;
            g[3] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(5);
            g[0] |= reader.read(1) << 10;
            g[3] |= reader.read(4);
            b[1] |= reader.read(4);
            b[0] |= reader.read(1) << 10;
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(4);
            b[3] |= reader.read(1);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(4);
            g[2] |= reader.read(1) << 4;
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 3;
        }
        10 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(4);
            r[0] |= reader.read(1) << 10;
            b[2] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(4);
            g[0] |= reader.read(1) << 10;
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(5);
            b[0] |= reader.read(1) << 10;
            b[2] |= reader.read(4);
            r[2] |= reader.read(4);
            b[3] |= reader.read(1) << 1;
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(4);
            b[3] |= reader.read(1) << 4;
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 4;
        }
        14 => {
            r[0] |= reader.read(9);
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(9);
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(9);
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(5);
            g[3] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(5);
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(5);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(5);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(5);
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 5;
        }
        18 => {
            r[0] |= reader.read(8);
            g[3] |= reader.read(1) << 4;
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(8);
            b[3] |= reader.read(1) << 2;
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(8);
            b[3] |= reader.read(1) << 3;
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(6);
            g[2] |= reader.read(4);
            g[1] |= reader.read(5);
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(5);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(6);
            r[3] |= reader.read(6);
            partition = reader.read(5);
            mode = 6;
        }
        22 => {
            r[0] |= reader.read(8);
            b[3] |= reader.read(1);
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(8);
            g[2] |= reader.read(1) << 5;
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(8);
            g[3] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(5);
            g[3] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(6);
            g[3] |= reader.read(4);
            b[1] |= reader.read(5);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(4);
            r[2] |= reader.read(5);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(5);
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 7;
        }
        26 => {
            r[0] |= reader.read(8);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(8);
            b[2] |= reader.read(1) << 5;
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(8);
            b[3] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(5);
            g[3] |= reader.read(1) << 4;
            g[2] |= reader.read(4);
            g[1] |= reader.read(5);
            b[3] |= reader.read(1);
            g[3] |= reader.read(4);
            b[1] |= reader.read(6);
            b[2] |= reader.read(4);
            r[2] |= reader.read(5);
            b[3] |= reader.read(1) << 2;
            r[3] |= reader.read(5);
            b[3] |= reader.read(1) << 3;
            partition = reader.read(5);
            mode = 8;
        }
        30 => {
            r[0] |= reader.read(6);
            g[3] |= reader.read(1) << 4;
            b[3] |= reader.read(1);
            b[3] |= reader.read(1) << 1;
            b[2] |= reader.read(1) << 4;
            g[0] |= reader.read(6);
            g[2] |= reader.read(1) << 5;
            b[2] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 2;
            g[2] |= reader.read(1) << 4;
            b[0] |= reader.read(6);
            g[3] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 3;
            b[3] |= reader.read(1) << 5;
            b[3] |= reader.read(1) << 4;
            r[1] |= reader.read(6);
            g[2] |= reader.read(4);
            g[1] |= reader.read(6);
            g[3] |= reader.read(4);
            b[1] |= reader.read(6);
            b[2] |= reader.read(4);
            r[2] |= reader.read(6);
            r[3] |= reader.read(6);
            partition = reader.read(5);
            mode = 9;
        }
        3 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(10);
            g[1] |= reader.read(10);
            b[1] |= reader.read(10);
            mode = 10;
        }
        7 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(9);
            r[0] |= reader.read(1) << 10;
            g[1] |= reader.read(9);
            g[0] |= reader.read(1) << 10;
            b[1] |= reader.read(9);
            b[0] |= reader.read(1) << 10;
            mode = 11;
        }
        11 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(8);
            r[0] |= reader.read_reversed(2) << 10;
            g[1] |= reader.read(8);
            g[0] |= reader.read_reversed(2) << 10;
            b[1] |= reader.read(8);
            b[0] |= reader.read_reversed(2) << 10;
            mode = 12;
        }
        15 => {
            r[0] |= reader.read(10);
            g[0] |= reader.read(10);
            b[0] |= reader.read(10);
            r[1] |= reader.read(4);
            r[0] |= reader.read_reversed(6) << 10;
            g[1] |= reader.read(4);
            g[0] |= reader.read_reversed(6) << 10;
            b[1] |= reader.read(4);
            b[0] |= reader.read_reversed(6) << 10;
            mode = 13;
        }
        _ => {
            for pixel in out.iter_mut() {
                *pixel = [0, 0, 0, 255];
            }
            return;
        }
    }

    let mode = mode as usize;
    let num_partitions = if mode >= 10 { 0usize } else { 1usize };
    let base_bits = BC6H_BITS[0][mode];
    if signed {
        r[0] = extend_sign(r[0], base_bits);
        g[0] = extend_sign(g[0], base_bits);
        b[0] = extend_sign(b[0], base_bits);
    }

    let endpoint_count = (num_partitions + 1) * 2;
    if (mode != 9 && mode != 10) || signed {
        for i in 1..endpoint_count {
            r[i] = extend_sign(r[i], BC6H_BITS[1][mode]);
            g[i] = extend_sign(g[i], BC6H_BITS[2][mode]);
            b[i] = extend_sign(b[i], BC6H_BITS[3][mode]);
        }
    }
    if mode != 9 && mode != 10 {
        for i in 1..endpoint_count {
            r[i] = transform_inverse(r[i], r[0], base_bits, signed);
            g[i] = transform_inverse(g[i], g[0], base_bits, signed);
            b[i] = transform_inverse(b[i], b[0], base_bits, signed);
        }
    }
    for i in 0..endpoint_count {
        r[i] = unquantize(r[i], base_bits, signed);
        g[i] = unquantize(g[i], base_bits, signed);
        b[i] = unquantize(b[i], base_bits, signed);
    }

    let weights: &[i32] = if mode >= 10 {
        &BC6H_WEIGHT4[..]
    } else {
        &BC6H_WEIGHT3[..]
    };
    let partition_index = partition as usize;
    for i in 0..4usize {
        for j in 0..4usize {
            let partition_set = if mode >= 10 {
                if (i | j) != 0 { 0u8 } else { 128u8 }
            } else {
                BC6H_PARTITION_SETS[partition_index][i][j]
            };
            let mut index_bits: u32 = if mode >= 10 { 4 } else { 3 };
            if partition_set & 0x80 != 0 {
                index_bits -= 1;
            }
            let subset = (partition_set & 0x01) as usize;
            let index = reader.read(index_bits);
            let first = subset * 2;
            let second = first + 1;
            let red = finish_unquantize(
                interpolate(r[first], r[second], weights, index),
                signed,
            );
            let green = finish_unquantize(
                interpolate(g[first], g[second], weights, index),
                signed,
            );
            let blue = finish_unquantize(
                interpolate(b[first], b[second], weights, index),
                signed,
            );
            out[i * 4 + j] = [
                linear_to_srgb8(half_to_float_quick(red)),
                linear_to_srgb8(half_to_float_quick(green)),
                linear_to_srgb8(half_to_float_quick(blue)),
                255,
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_block(hex: &str) -> [u8; 16] {
        assert_eq!(hex.len(), 32, "block hex length");
        let mut block = [0u8; 16];
        for (index, byte) in block.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex byte");
        }
        block
    }

    fn parse_pixels(hex: &str) -> Vec<[u8; 4]> {
        assert_eq!(hex.len(), 128, "pixel hex length");
        let mut pixels = Vec::with_capacity(16);
        for pixel in 0..16usize {
            let mut rgba = [0u8; 4];
            for channel in 0..4usize {
                let start = pixel * 8 + channel * 2;
                rgba[channel] =
                    u8::from_str_radix(&hex[start..start + 2], 16).expect("hex channel");
            }
            pixels.push(rgba);
        }
        pixels
    }

    fn decode_bc7(hex: &str) -> Vec<[u8; 4]> {
        let block = parse_block(hex);
        let mut out = [[0u8; 4]; 16];
        decode_bc7_block(&block, &mut out);
        out.to_vec()
    }

    fn decode_bc6h(hex: &str, signed: bool) -> Vec<[u8; 4]> {
        let block = parse_block(hex);
        let mut out = [[0u8; 4]; 16];
        decode_bc6h_block(&block, signed, &mut out);
        out.to_vec()
    }

    fn push_bits(bits: &mut u128, position: &mut u32, value: u32, count: u32) {
        assert!(count > 0 && count <= 16);
        let mask = (1u128 << count) - 1;
        *bits |= (u128::from(value) & mask) << *position;
        *position += count;
    }

    fn push_reversed_bits(bits: &mut u128, position: &mut u32, value: u32, count: u32) {
        let mut reversed = 0u32;
        for index in 0..count {
            reversed |= ((value >> index) & 1) << (count - 1 - index);
        }
        push_bits(bits, position, reversed, count);
    }

    fn block_from_bits(bits: u128) -> [u8; 16] {
        bits.to_le_bytes()
    }

    // Expected RGBA8 rows are independent bcdec reference outputs cross-checked
    // against a separately written JS bit-packer and half/sRGB converter.
    const BC7_REFERENCE_VECTORS: &[(&str, &str, &str)] = &[
        ("bc7-mode0", "6b5c1eedb22b9cc974c54aa33e0c7697", "4c79b5ff667fa3ff80a383ff29de6bffba906dffd4965bfff752a5ff29de6bffd4965bff3173c6ff749063ff6fad4dff818492ffef9c4aff805291ff805291ff"),
        ("bc7-mode1", "96687f7c54a8c737c3f2128df59f72d4", "a150ddff2ce6bcffb95facff47dcceffd26f79ff63d1e1ffe97e48ff7ec7f3ff47dcceffc46694ff39e1c5ffad57c5ff7ec7f3ffa150ddff63d1e1ffe97e48ff"),
        ("bc7-mode2", "7c0afba882e8454eaf8fe9f897373a36", "298cefff3cafa8ff809080ffc14e8fff007bffff50d45fff3cafa8ffff109cff745aefff396bf7ff63f718ff298cefff396bf7ff745aefff007bffff298cefff"),
        ("bc7-mode3", "089319d89b079f48ff812c4176649c87", "8f78d5ff849420ff18f080ffc93dffff849420ffb01258ff9b513dff8f78d5ffc93dffff6fd305ff8f78d5ff52b5aaff18f080ff8f78d5ffc93dffff52b5aaff"),
        ("bc7-mode4-rot1-isel0", "30c4270a9570cb8d633778672a07ad2e", "084a8421df687467a38762b163a552f7c18762b184687467444a842126a552f7df687467084a842184a552f7c18762b144a552f7a38762b163687467264a8421"),
        ("bc7-mode4-rot2-isel1-alpha", "d036fdb23600a393d90e87d587b0f632", "880092a5b5005aff5940cb4797c37fc36840b9654a83de29a6006de177c3a683b5005aff59c3cb4797837fc3884092a54ac3de296840b9657700a683a6836de1"),
        ("bc7-mode4-transparent", "108c62253dc0cb1be53638e574c72a87", "63c6940079a0b4f38f78d78ca552f74479a0b4d1a552f72263c694af8f78d7678f78d7f363c69400a552f76779a0b4afa552f7448f78d7d179a0b42263c6948c"),
        ("bc7-mode5-rot3", "e06e0850dbe91f20cb1be5361ae44eb1", "dd81463a9f9289795ea446bc20b507fb9f92077920b546fbdd81893a5ea4c8bc5ea489bcdd81c83a20b507fb9f92467920b546fb5ea407bc9f92c879dd81893a"),
        ("bc7-mode5-transparent", "2028b296c2c00370cb8d6337d8278d72", "50b5180078875f94a156aa48c928f1dca156aadc78875f4850b51894c928f10078875f4850b518dcc928f100a156aa94c928f194a156aa0078875fdc50b51848"),
        ("bc7-mode6-alpha", "4020f95f60e0075a1132547698badcfe", "80fe180685ef26118adc371f8fcd442a93bd523498ae5f3f9e9b704da28c7e58a77d8b63ab6e996eb15baa7cb64cb787ba3cc591bf2dd29cc41ae3aac90bf1b5"),
        ("bc7-mode7-alpha", "80db2773213d6c64bf807e7eca8d1b72", "ff458e04b6747f509a18fb385db62cffb6747f505db62cff9a18fb3869a4709f20d361eb718270be864cb779ff458e04718270be9a18fb3820d361ebb6747f50"),
    ];

    const BC6H_REFERENCE_VECTORS: &[(&str, &str, &str, bool)] = &[
        ("bc6h-mode1-part0", "9c34d248030100002008000000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part1", "9c34d248030100002028000000000000", "808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff", false),
        ("bc6h-mode1-part2", "9c34d248030100002048000000000000", "808080ff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part3", "9c34d248030100002068000000000000", "808080ff808080ff808080ff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part4", "9c34d248030100002088000000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part5", "9c34d2480301000020a8000000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part6", "9c34d2480301000020c8000000000000", "808080ff808080ff808080ff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part7", "9c34d2480301000020e8000000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part8", "9c34d248030100002008010000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part9", "9c34d248030100002028010000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part10", "9c34d248030100002048010000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part11", "9c34d248030100002068010000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part12", "9c34d248030100002088010000000000", "808080ff808080ff808080ff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part13", "9c34d2480301000020a8010000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part14", "9c34d2480301000020c8010000000000", "808080ff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part15", "9c34d2480301000020e8010000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part16", "9c34d248030100002008020000000000", "808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff", false),
        ("bc6h-mode1-part17", "9c34d248030100002028020000000000", "808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part18", "9c34d248030100002048020000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff", false),
        ("bc6h-mode1-part19", "9c34d248030100002068020000000000", "808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part20", "9c34d248030100002088020000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part21", "9c34d2480301000020a8020000000000", "808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff", false),
        ("bc6h-mode1-part22", "9c34d2480301000020c8020000000000", "808080ff808080ff808080ff808080ff808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff", false),
        ("bc6h-mode1-part23", "9c34d2480301000020e8020000000000", "808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff", false),
        ("bc6h-mode1-part24", "9c34d248030100002008030000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part25", "9c34d248030100002028030000000000", "808080ff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff", false),
        ("bc6h-mode1-part26", "9c34d248030100002048030000000000", "808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff", false),
        ("bc6h-mode1-part27", "9c34d248030100002068030000000000", "808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff6e6e6eff6e6e6eff808080ff808080ff", false),
        ("bc6h-mode1-part28", "9c34d248030100002088030000000000", "808080ff808080ff808080ff6e6e6eff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff808080ff6e6e6eff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part29", "9c34d2480301000020a8030000000000", "808080ff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff808080ff808080ff", false),
        ("bc6h-mode1-part30", "9c34d2480301000020c8030000000000", "808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff", false),
        ("bc6h-mode1-part31", "9c34d2480301000020e8030000000000", "808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff808080ff808080ff6e6e6eff6e6e6eff6e6e6eff808080ff808080ff", false),
        ("bc6h-mode1-code0", "8c31eacc6039ace6384f9f45f1058dd2", "6acb01ff60be01ff61ba01ff68cb01ff6dcb01ff61bc01ff61b901ff73cc01ff6fcc01ff60c101ff61b901ff71cc01ff63ca01ff61b801ff61b901ff71cc01ff", false),
        ("bc6h-mode2-code1", "21ab5050de4d00e9801ec2e1b6dc9413", "ff172fffff1b71ffff1a5affff172fffff1709ffff1da7ffff1da7ffff1948ffff1a07ffff1c05ffff2802ffff1c87ffff1f04ffff2103ffff2502ffff2b01ff", false),
        ("bc6h-mode3-code2", "42f15143af8e53630173e87d424fa4f6", "adffc3ffa9ffc7ffacffc4ffb3ffb9ffacffc4ffadffc3ffafffbbffb2ffbaffa7ffc8ffabffc5ffafffbbffb0ffbbffaaffc6ffb3ffbaffb3ffbaffb1ffbaff", false),
        ("bc6h-mode4-code6", "0644f3049e08622400f6f151a3dab867", "ff105bffff0e57ffff0f59ffff0f59ffff105affff0f59ffff0f59ffff105affff0f58ffff0f58ffff105affff0e58ffff1258ffff1257ffff1259ffff115bff", false),
        ("bc6h-mode5-code10", "ead4869e0674e687abd993c727464aec", "38ff83ff3aff88ff3aff86ff3aff86ff38ff88ff38ff8cff38ff84ff3aff88ff3aff82ff38ff83ff38ff84ff38ff89ff3aff85ff3aff8aff3aff86ff38ff8cff", false),
        ("bc6h-mode6-code14", "ee10c215d522d7024616dcc35ad9fb26", "16ff1cff15ff1dff21ff18ff1bff1bff15ff1eff17ff1cff1dff1aff1fff19ff16ff1dff15ff1dff21ff18ff20ff19ff14ff1eff15ff1eff1eff19ff1bff1bff", false),
        ("bc6h-mode7-code18", "b27077c53e85adb68ccc1bb5bd777a83", "ffff73ffffff41ffffff43ffffff43fff9ff7bfff9ff7bff91ffa5ffffff4bffffff51ffa8ff99ffffff6affbbff8dffffff51ffffff4effffff3fffdbff84ff", false),
        ("bc6h-mode8-code22", "1602bbc90ca611dd45514b61f459a2bb", "00f362ff00b481ff009a9bff00d66bff00ff58ff0082b6ff00c277ff00ff55ff00e566ff00a78cff008ba9ff00e566ff00f362ff00e761ff00d56cff00ff5aff", false),
        ("bc6h-mode9-code26", "9abd9b18f31caa611de227967d275aa5", "ff09ffffff08ffffff1bdfffff15bcffff19d4ffff06ffffff03ffffff15bcffff109fffff05ffffff0bffffff13aeffff13aeffff17c9ffff09ffffff04ffff", false),
        ("bc6h-mode10-code30", "fe836661c8c4aa0388b973c168fc082a", "ff0affff724501ffdd14ffffff0affffff0600ff00ffffffff1f02ff04ffa6ff1dff51ffff0100ff5eff23ffff600bffff0affffa92364ffdd14fffff60effff", false),
        ("bc6h-mode11-code3", "63eeeeb4b5dbb6dda75d6124cc8e7fcd", "ffcdffffffadffffffa2ffffffc1ffffffd9ffffffbaffffffc7ffffffd2ffffffa5ffffffa5ffffff9dffffffb4ffffff99ffffffb7ffffffa2ffffffa5ffff", false),
        ("bc6h-mode12-code7", "a785f8d19534bbdc667ad10b9c51e3f5", "ffff48ffffff44fffff83effffff42ffffff4dfffff23afffff63dffffff50fffff43bfffffb40ffffff4dffffff45ffffff48ffffef38ffffff45ffffed36ff", false),
        ("bc6h-mode13-code11", "cb9bfe105291cd5f2e18a6051bd3e246", "2c6300ff2a5c00ff2c6500ff2a5b00ff2b6200ff2d6a00ff2b6000ff295900ff2d6c00ff2a5b00ff2a5e00ff2d7000ff2a5c00ff2e7300ff2b6200ff2b5f00ff", false),
        ("bc6h-mode14-code15", "efb8b160d3e66c8556509f7f53b6b367", "ff9700ffff9700ffff9700ffff9700ffff9800ffff9800ffff9800ffff9800ffff9700ffff9700ffff9800ffff9800ffff9700ffff9800ffff9800ffff9800ff", false),
        ("bc6h-uf16-solid-mid", "03400001041040007f77777777777777", "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff", false),
        ("bc6h-uf16-solid-dim", "030140fe470090ff3733333333333333", "0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff0002ffff", false),
        ("bc6h-uf16-gradient", "032dbe20c38d34e67e77777777777777", "656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff", false),
        ("bc6h-sf16-positive", "03205000010814405a55555555555555", "ff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ffff2e14ff", true),
        ("bc6h-sf16-negative-clipped", "83256420630919c89299999999999999", "ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff", true),
        ("bc6h-reserved-19", "13ffffffffffffffffffffffffffffff", "000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff", false),
        ("bc6h-reserved-23", "17ffffffffffffffffffffffffffffff", "000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff", false),
        ("bc6h-reserved-27", "1bffffffffffffffffffffffffffffff", "000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff", false),
        ("bc6h-reserved-31", "1fffffffffffffffffffffffffffffff", "000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff000000ff", false),
    ];

    #[test]
    fn bc7_reference_vectors_cover_all_modes() {
        let mut covered_modes = 0u8;
        for (name, block, expected) in BC7_REFERENCE_VECTORS {
            let parsed = parse_block(block);
            let mode = parsed[0].trailing_zeros();
            assert!(mode < 8, "{name}: reserved mode prefix");
            covered_modes |= 1u8 << mode;
            assert_eq!(
                decode_bc7(block),
                parse_pixels(expected),
                "BC7 vector {name} (mode {mode})"
            );
        }
        assert_eq!(covered_modes, 0xFF, "BC7 vectors must cover modes 0-7");
    }

    #[test]
    fn bc7_reserved_mode_decodes_transparent_black() {
        for block in [
            [0u8; 16],
            [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ] {
            let mut out = [[1u8; 4]; 16];
            decode_bc7_block(&block, &mut out);
            assert_eq!(out, [[0u8; 4]; 16]);
        }
    }

    #[test]
    fn bc7_mode4_rotation_and_transparency_vectors_are_nontrivial() {
        let transparent = BC7_REFERENCE_VECTORS
            .iter()
            .find(|(name, _, _)| *name == "bc7-mode4-transparent")
            .expect("transparent vector");
        let pixels = decode_bc7(transparent.1);
        assert_eq!(pixels, parse_pixels(transparent.2));
        assert!(pixels.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.iter().any(|pixel| pixel[3] != 0 && pixel[3] != 255));

        let rotated = BC7_REFERENCE_VECTORS
            .iter()
            .find(|(name, _, _)| *name == "bc7-mode4-rot1-isel0")
            .expect("rotated vector");
        let pixels = decode_bc7(rotated.1);
        assert_eq!(pixels, parse_pixels(rotated.2));
        let mut alphas = std::collections::BTreeSet::new();
        for pixel in &pixels {
            alphas.insert(pixel[3]);
        }
        assert!(alphas.len() > 2, "rotation vector must carry varied alpha");
        assert!(
            !alphas.contains(&255),
            "rotated channels must not be forced opaque"
        );
    }

    // Independent hand-built BC7 mode 6 block: 7 mode bits, 8 endpoint
    // components (7 bits each), 2 P-bits, then 63 index bits (anchor pixel has
    // 3 bits). Endpoint 0 is black (P-bit 0), endpoint 1 is white (P-bit 1).
    fn bc7_mode6_two_endpoint_block(
        endpoint0: [u32; 4],
        pbit0: u32,
        endpoint1: [u32; 4],
        pbit1: u32,
        indices: [u32; 16],
    ) -> [u8; 16] {
        let mut bits = 0u128;
        let mut position = 0u32;
        push_bits(&mut bits, &mut position, 1 << 6, 7); // mode 6 = 0000001 (LSB-first)
        for component in 0..4usize {
            push_bits(&mut bits, &mut position, endpoint0[component], 7);
            push_bits(&mut bits, &mut position, endpoint1[component], 7);
        }
        push_bits(&mut bits, &mut position, pbit0, 1);
        push_bits(&mut bits, &mut position, pbit1, 1);
        for (index, value) in indices.iter().enumerate() {
            let count = if index == 0 { 3 } else { 4 };
            push_bits(&mut bits, &mut position, *value, count);
        }
        assert_eq!(position, 128);
        block_from_bits(bits)
    }

    #[test]
    fn bc7_hand_built_mode6_blocks_match_spec_arithmetic() {
        let black = [0u32; 4];
        let white = [127u32; 4];
        let all_max = bc7_mode6_two_endpoint_block(black, 0, white, 1, [15u32; 16]);
        let mut out = [[0u8; 4]; 16];
        decode_bc7_block(&all_max, &mut out);
        // Pixel 0 is the anchor: its 4-bit index stores only 3 bits (the MSB
        // is implicitly zero), so the maximum stored value 7 selects weight 30
        // and gives 120 grey; the remaining pixels can use index 15.
        assert_eq!(out[0], [0x78, 0x78, 0x78, 0x78]);
        assert!(out[1..]
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255]));

        let all_zero = bc7_mode6_two_endpoint_block(black, 0, white, 1, [0u32; 16]);
        decode_bc7_block(&all_zero, &mut out);
        assert_eq!(out, [[0, 0, 0, 0]; 16]);

        // Endpoint 0 has P-bit 1 and endpoint 1 has P-bit 0. The shared P-bit
        // applies to every component including alpha, so endpoint 0 becomes
        // [255, 1, 1, 255] and endpoint 1 becomes [0, 0, 254, 0].
        let red = [127, 0, 0, 127];
        let blue = [0, 0, 127, 0];
        let mut indices = [15u32; 16];
        indices[0] = 0;
        indices[5] = 0;
        indices[10] = 8;
        let mixed = bc7_mode6_two_endpoint_block(red, 1, blue, 0, indices);
        decode_bc7_block(&mixed, &mut out);
        assert_eq!(out[0], [255, 1, 1, 255]);
        assert_eq!(out[5], [255, 1, 1, 255]);
        assert_eq!(out[1], [0, 0, 254, 0]);
        // Index 8 selects weight 34: r=(255*30+32)>>6=120,
        // g=(1*30+32)>>6=0, b=(1*30+254*34+32)>>6=135, a=(255*30+32)>>6=120.
        assert_eq!(out[10], [120, 0, 135, 120]);
    }

    #[test]
    fn bc6h_reference_vectors_match_all_modes_and_partitions() {
        let mut saw_mode = [false; 14];
        let mut partition_patterns = std::collections::BTreeSet::new();
        for (name, block, expected, signed) in BC6H_REFERENCE_VECTORS {
            let pixels = decode_bc6h(block, *signed);
            assert_eq!(pixels, parse_pixels(expected), "BC6H vector {name}");
            assert!(
                pixels.iter().all(|pixel| pixel[3] == 255),
                "BC6H vector {name} must be opaque"
            );
            if let Some(rest) = name.strip_prefix("bc6h-mode1-part") {
                let partition: usize = rest.parse().expect("partition number");
                assert!(partition < 32);
                let mut colors = std::collections::BTreeSet::new();
                for pixel in &pixels {
                    colors.insert(*pixel);
                }
                assert_eq!(
                    colors.len(),
                    2,
                    "partition {partition} must use both subset colors"
                );
                assert!(colors.contains(&[0x80, 0x80, 0x80, 255]));
                assert!(colors.contains(&[0x6e, 0x6e, 0x6e, 255]));
                let pattern: Vec<bool> = pixels.iter().map(|pixel| pixel[0] == 0x80).collect();
                assert!(partition_patterns.insert(pattern), "duplicate partition {partition}");
            }
            if let Some(rest) = name.strip_prefix("bc6h-mode") {
                if rest.contains("-part") {
                    continue;
                }
                let mode: usize = rest
                    .split('-')
                    .next()
                    .and_then(|value| value.parse().ok())
                    .expect("mode number");
                if (1..=14).contains(&mode) {
                    saw_mode[mode - 1] = true;
                }
            }
        }
        assert!(saw_mode.iter().all(|seen| *seen), "all BC6H modes 1-14 covered");
        assert_eq!(partition_patterns.len(), 32);
    }

    #[test]
    fn bc6h_reserved_modes_decode_opaque_black() {
        for code in [19u32, 23, 27, 31] {
            let mut block = [0xFFu8; 16];
            block[0] = code as u8;
            for signed in [false, true] {
                let mut out = [[7u8; 4]; 16];
                decode_bc6h_block(&block, signed, &mut out);
                assert_eq!(out, [[0, 0, 0, 255]; 16], "reserved mode {code}");
            }
        }
    }

    // Independent hand-built BC6H one-subset mode 11 (internal mode 10) block:
    // 5 mode bits, two explicit 10-bit endpoints for each of R/G/B, and 63
    // index bits (anchor pixel has 3 bits, remaining pixels 4 bits). This mode
    // has no delta transform, so UF16 and SF16 endpoints are stored directly.
    fn bc6h_mode11_block(
        endpoint0: [u32; 3],
        endpoint1: [u32; 3],
        indices: [u32; 16],
    ) -> [u8; 16] {
        let mut bits = 0u128;
        let mut position = 0u32;
        push_bits(&mut bits, &mut position, 3, 5);
        for component in 0..3usize {
            push_bits(&mut bits, &mut position, endpoint0[component], 10);
        }
        for component in 0..3usize {
            push_bits(&mut bits, &mut position, endpoint1[component], 10);
        }
        for (index, value) in indices.iter().enumerate() {
            let count = if index == 0 { 3 } else { 4 };
            push_bits(&mut bits, &mut position, *value, count);
        }
        assert_eq!(position, 128);
        block_from_bits(bits)
    }

    #[test]
    fn bc6h_hand_built_mode11_blocks_match_spec_arithmetic() {
        let black = [0u32; 3];
        let white = [1023u32; 3];
        let mut out = [[0u8; 4]; 16];
        decode_bc6h_block(&bc6h_mode11_block(black, white, [0u32; 16]), false, &mut out);
        assert_eq!(out, [[0, 0, 0, 255]; 16]);

        // Anchor pixel 0 has a 3-bit field (MSB implicitly zero), so index 15
        // can only be stored on the 15 non-anchor pixels.
        let mut anchor_mid = [15u32; 16];
        anchor_mid[0] = 7;
        decode_bc6h_block(&bc6h_mode11_block(black, white, anchor_mid), false, &mut out);
        assert_eq!(out[0], [0xE3, 0xE3, 0xE3, 255]);
        assert!(out[1..]
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255]));

        let mut anchor_zero = [15u32; 16];
        anchor_zero[0] = 0;
        decode_bc6h_block(&bc6h_mode11_block(black, white, anchor_zero), false, &mut out);
        assert_eq!(out[0], [0, 0, 0, 255]);
        assert!(out[1..]
            .iter()
            .all(|pixel| *pixel == [255, 255, 255, 255]));

        // Channel order: endpoint 0 is blue, so index 0 pixels are blue.
        let blue = [0, 0, 1023];
        decode_bc6h_block(&bc6h_mode11_block(blue, black, [0u32; 16]), false, &mut out);
        assert_eq!(out, [[0, 0, 255, 255]; 16]);

        // UF16 raw 1023 is the maximum endpoint (0x7BFF half = 65504.0),
        // which clips to 255; raw 0 decodes to 0 with opaque alpha.
        let half_max = [1023u32, 0, 0];
        decode_bc6h_block(&bc6h_mode11_block(half_max, half_max, [0u32; 16]), false, &mut out);
        assert_eq!(out, [[255, 0, 0, 255]; 16]);

        // SF16 endpoint values are sign-extended to 10 bits. 511 is positive
        // maximum (0x7FFF unquantized -> 0x7BFF half -> 255); 1023 is -1 and
        // yields a negative half value that clips to 0.
        let positive_max = [511u32; 3];
        decode_bc6h_block(&bc6h_mode11_block(positive_max, positive_max, [0u32; 16]), true, &mut out);
        assert_eq!(out, [[255, 255, 255, 255]; 16]);
        let negative_one = [1023u32; 3];
        decode_bc6h_block(&bc6h_mode11_block(black, negative_one, [15u32; 16]), true, &mut out);
        assert_eq!(out, [[0, 0, 0, 255]; 16]);

        // Signed channel order.
        let magenta = [511u32, 0, 511];
        decode_bc6h_block(&bc6h_mode11_block(magenta, black, [0u32; 16]), true, &mut out);
        assert_eq!(out, [[255, 0, 255, 255]; 16]);
    }

    #[test]
    fn bc7_and_bc6h_decoders_are_deterministic_and_bounded() {
        let short = [0xABu8; 3];
        let mut first = [[0u8; 4]; 16];
        let mut second = [[0u8; 4]; 16];
        for _ in 0..4 {
            decode_bc7_block(&short, &mut first);
            decode_bc7_block(&short, &mut second);
            assert_eq!(first, second);
            decode_bc6h_block(&short, false, &mut first);
            decode_bc6h_block(&short, false, &mut second);
            assert_eq!(first, second);
            decode_bc6h_block(&short, true, &mut first);
            decode_bc6h_block(&short, true, &mut second);
            assert_eq!(first, second);
        }
    }
}
