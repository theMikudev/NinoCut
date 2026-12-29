//! Shared device-independent bitmap (DIB) parsing and bounded raster
//! compositing for the Enhanced Metafile (EMF) and Windows Metafile (WMF)
//! codecs.
//!
//! A DIB payload starts with a 12-byte `BITMAPCOREHEADER` or a
//! `BITMAPINFOHEADER`/`BITMAPV2`..`BITMAPV5` header (40, 52, 56, 108, or 124
//! bytes), followed by optional channel masks (only for 40-byte
//! `BI_BITFIELDS` headers; larger headers store masks inside the header),
//! an optional color table, and pixel bits. The single-plane rule is
//! enforced. Supported layouts are `BI_RGB` with 1/4/8/16/24/32-bit pixels
//! (palette-indexed 1/4/8-bit uses RGBQUAD entries for info headers and
//! 3-byte RGBTRIPLE entries for core headers; 16-bit defaults to 5-5-5;
//! 24-bit is BGR; 32-bit is BGRA with the fourth byte exposed as source
//! alpha) and `BI_BITFIELDS` with 16- or 32-bit pixels and contiguous,
//! non-overlapping masks (an optional alpha mask is honored). RLE, JPEG,
//! PNG, CMYK, and other compressed or unknown DIB variants return
//! `CodecError::Unsupported`. Rows are 4-byte aligned and ordered bottom-up
//! unless an info header declares a negative height (top-down). Palettes
//! must cover every sampled index; out-of-range indices return
//! `CodecError::Decode`.
//!
//! Compositing maps a source rectangle onto a destination rectangle with
//! nearest-neighbor integer scaling, optional axis mirroring, clipping to
//! the canvas, and either opaque `SRCCOPY` replacement or deterministic
//! integer alpha blending. The canvas is always opaque RGBA8. For
//! `ALPHABLEND` the effective alpha is `(src_a * const_a + 127) / 255` when
//! source alpha is used and `const_a` otherwise, and each color channel is
//! blended as `(src_c * alpha + dst_c * (255 - alpha) + 127) / 255`.
//!
//! All offsets and sizes are bounds-checked, dimensions are capped to
//! 16,384 pixels per side and 64 Mi pixels, and pixel data is capped to
//! 256 MiB. Each decode also charges a cumulative work budget of clipped
//! destination pixels (`MAX_EMF_COMPOSITE_PIXELS` or
//! `MAX_WMF_COMPOSITE_PIXELS`) before any per-record compositing work runs;
//! exceeding it returns `CodecError::Unsupported`.

use crate::CodecError;

pub(crate) const BI_RGB: u32 = 0;
pub(crate) const BI_BITFIELDS: u32 = 3;

const MAX_DIB_DIMENSION: u32 = 16_384;
const MAX_DIB_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_DIB_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ChannelMasks {
    pub red: u32,
    pub green: u32,
    pub blue: u32,
    pub alpha: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct DibInfo {
    pub width: u32,
    pub height: u32,
    pub top_down: bool,
    pub bit_count: u16,
    pub compression: u32,
    pub row_stride: usize,
    pub bits_bytes: usize,
    pub header_bytes: usize,
    pub source_uses_alpha: bool,
    palette: Vec<[u8; 4]>,
    masks: Option<ChannelMasks>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum BlendMode {
    Alpha {
        constant: u8,
        use_source_alpha: bool,
    },
}

/// A validated raster blit ready to be clipped, charged against the decode
/// work budget, and composited onto the destination canvas.
pub(crate) struct RasterOp<'a> {
    pub info: DibInfo,
    pub bits: &'a [u8],
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub dest_x: i64,
    pub dest_y: i64,
    pub dest_w: u32,
    pub dest_h: u32,
    pub mirror_x: bool,
    pub mirror_y: bool,
    pub blend: Option<BlendMode>,
}

/// Cumulative clipped destination-pixel work budget for one metafile decode.
pub(crate) struct RasterWorkBudget {
    used: u64,
    limit: u64,
}

impl RasterWorkBudget {
    pub(crate) fn new(limit: u64) -> Self {
        Self { used: 0, limit }
    }

    /// Charge `pixels` clipped destination pixels, failing with the codec's
    /// typed limit error when the cumulative total would exceed `limit`.
    pub(crate) fn charge(&mut self, pixels: u64, codec: &str) -> Result<(), CodecError> {
        let Some(next) = self.used.checked_add(pixels) else {
            return Err(self.exceeded(codec));
        };
        if next > self.limit {
            return Err(self.exceeded(codec));
        }
        self.used = next;
        Ok(())
    }

    fn exceeded(&self, codec: &str) -> CodecError {
        CodecError::Unsupported(format!(
            "{codec} cumulative raster destination pixels exceed the {}-pixel limit",
            self.limit
        ))
    }
}

fn decode_error(codec: &str, message: impl AsRef<str>) -> CodecError {
    CodecError::Decode(format!("{codec} {}", message.as_ref()))
}

pub(crate) fn read_u16(bytes: &[u8], offset: usize, codec: &str) -> Result<u16, CodecError> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| decode_error(codec, "bitmap header offset overflows"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| decode_error(codec, "truncated bitmap header"))?;
    let array: [u8; 2] = slice
        .try_into()
        .map_err(|_| decode_error(codec, "truncated bitmap header"))?;
    Ok(u16::from_le_bytes(array))
}

pub(crate) fn read_u32(bytes: &[u8], offset: usize, codec: &str) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| decode_error(codec, "bitmap header offset overflows"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| decode_error(codec, "truncated bitmap header"))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| decode_error(codec, "truncated bitmap header"))?;
    Ok(u32::from_le_bytes(array))
}

pub(crate) fn read_i32(bytes: &[u8], offset: usize, codec: &str) -> Result<i32, CodecError> {
    read_u32(bytes, offset, codec).map(|value| value as i32)
}

pub(crate) fn read_i16(bytes: &[u8], offset: usize, codec: &str) -> Result<i16, CodecError> {
    read_u16(bytes, offset, codec).map(|value| value as i16)
}

pub(crate) fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    if let Some(slice) = bytes.get_mut(offset..offset.saturating_add(2)) {
        slice.copy_from_slice(&value.to_le_bytes());
    }
}

pub(crate) fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    if let Some(slice) = bytes.get_mut(offset..offset.saturating_add(4)) {
        slice.copy_from_slice(&value.to_le_bytes());
    }
}

pub(crate) fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
    put_u32(bytes, offset, value as u32);
}

pub(crate) fn write_bitmap_info_header_40(dst: &mut [u8], width: u32, height: u32) -> Result<(), CodecError> {
    if dst.len() < 40 {
        return Err(CodecError::InvalidFrame(
            "DIB output buffer is too small for BITMAPINFOHEADER".to_string(),
        ));
    }
    let image_bytes = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("DIB image size overflows".to_string()))?;
    dst[..40].fill(0);
    put_u32(dst, 0, 40);
    put_i32(dst, 4, width as i32);
    put_i32(dst, 8, height as i32);
    put_u16(dst, 12, 1);
    put_u16(dst, 14, 32);
    put_u32(dst, 16, BI_RGB);
    put_u32(dst, 20, image_bytes);
    Ok(())
}

pub(crate) fn write_bgra_bottom_up(
    dst: &mut [u8],
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("DIB width overflows".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("DIB height overflows".to_string()))?;
    let row_bytes = width_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("DIB row size overflows".to_string()))?;
    let bits_bytes = row_bytes
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("DIB pixel size overflows".to_string()))?;
    if dst.len() < bits_bytes || rgba.len() != bits_bytes {
        return Err(CodecError::InvalidFrame(
            "RGBA frame length does not match DIB dimensions".to_string(),
        ));
    }
    for row in 0..height_usize {
        let source_row = height_usize - 1 - row;
        let source_base = source_row
            .checked_mul(row_bytes)
            .ok_or_else(|| CodecError::Unsupported("DIB row offset overflows".to_string()))?;
        let dest_base = row
            .checked_mul(row_bytes)
            .ok_or_else(|| CodecError::Unsupported("DIB row offset overflows".to_string()))?;
        for x in 0..width_usize {
            let source = source_base + x * 4;
            let dest = dest_base + x * 4;
            let pixel = rgba
                .get(source..source + 4)
                .ok_or_else(|| CodecError::InvalidFrame("RGBA frame is truncated".to_string()))?;
            let target = dst
                .get_mut(dest..dest + 4)
                .ok_or_else(|| CodecError::InvalidFrame("DIB output is too small".to_string()))?;
            target[0] = pixel[2];
            target[1] = pixel[1];
            target[2] = pixel[0];
            target[3] = 255;
        }
    }
    Ok(())
}

fn validate_bit_count(bit_count: u16, codec: &str) -> Result<(), CodecError> {
    match bit_count {
        1 | 4 | 8 | 16 | 24 | 32 => Ok(()),
        0 => Err(decode_error(
            codec,
            "bitmap bit depth 0 requires a compressed DIB format that is not supported",
        )),
        other => Err(decode_error(
            codec,
            format!("invalid bitmap bit depth {other}"),
        )),
    }
}

fn default_masks_for_bit_count(bit_count: u16) -> ChannelMasks {
    if bit_count == 16 {
        ChannelMasks {
            red: 0x7C00,
            green: 0x03E0,
            blue: 0x001F,
            alpha: 0,
        }
    } else {
        ChannelMasks {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 0,
        }
    }
}

fn validate_masks(masks: &ChannelMasks, bit_count: u16, codec: &str) -> Result<(), CodecError> {
    let allowed = if bit_count >= 32 {
        u32::MAX
    } else {
        (1u32 << bit_count) - 1
    };
    let check = |name: &str, mask: u32, required: bool| -> Result<(), CodecError> {
        if mask == 0 {
            if required {
                return Err(decode_error(
                    codec,
                    format!("bitmap {name} mask must not be zero"),
                ));
            }
            return Ok(());
        }
        if mask & !allowed != 0 {
            return Err(decode_error(
                codec,
                format!("bitmap {name} mask exceeds the {bit_count}-bit pixel width"),
            ));
        }
        let shifted = mask >> mask.trailing_zeros();
        if shifted & shifted.wrapping_add(1) != 0 {
            return Err(decode_error(
                codec,
                format!("bitmap {name} mask is not contiguous"),
            ));
        }
        Ok(())
    };
    check("red", masks.red, true)?;
    check("green", masks.green, true)?;
    check("blue", masks.blue, true)?;
    check("alpha", masks.alpha, false)?;
    if masks.red & masks.green != 0 || masks.red & masks.blue != 0 || masks.green & masks.blue != 0
    {
        return Err(decode_error(codec, "bitmap channel masks overlap"));
    }
    if masks.alpha != 0
        && (masks.alpha & masks.red != 0
            || masks.alpha & masks.green != 0
            || masks.alpha & masks.blue != 0)
    {
        return Err(decode_error(
            codec,
            "bitmap alpha mask overlaps color masks",
        ));
    }
    Ok(())
}

fn extract_channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = u64::from(mask >> shift);
    let raw = u64::from((value & mask) >> shift);
    ((raw * 255 + max / 2) / max) as u8
}

/// Parse a DIB header, optional masks, and color table from the start of
/// `bytes`. `bytes` may include the pixel bits after the color table; the
/// returned `header_bytes` marks where the bits begin.
pub(crate) fn parse_dib_header(bytes: &[u8], codec: &str) -> Result<DibInfo, CodecError> {
    let header_size = read_u32(bytes, 0, codec)?;
    let header_size_usize = usize::try_from(header_size)
        .map_err(|_| decode_error(codec, "bitmap header size overflows"))?;
    if bytes.len() < header_size_usize {
        return Err(decode_error(
            codec,
            format!(
                "truncated bitmap header (need {header_size} bytes, got {})",
                bytes.len()
            ),
        ));
    }
    let (
        width,
        height,
        top_down,
        bit_count,
        compression,
        clr_used,
        palette_entry_size,
        palette_start,
        masks,
        palette_indexed,
    ) = if header_size == 12 {
        let width = u32::from(read_u16(bytes, 4, codec)?);
        let height = u32::from(read_u16(bytes, 6, codec)?);
        let planes = read_u16(bytes, 8, codec)?;
        let bit_count = read_u16(bytes, 10, codec)?;
        if planes != 1 {
            return Err(decode_error(
                codec,
                format!("bitmap planes must be 1, got {planes}"),
            ));
        }
        if width == 0 || height == 0 {
            return Err(decode_error(
                codec,
                "bitmap dimensions must be positive",
            ));
        }
        validate_bit_count(bit_count, codec)?;
        let masks = default_masks_for_bit_count(bit_count);
        (
            width,
            height,
            false,
            bit_count,
            BI_RGB,
            0u32,
            3usize,
            12usize,
            masks,
            bit_count <= 8,
        )
    } else if matches!(header_size, 40 | 52 | 56 | 108 | 124) {
        let width_i = read_i32(bytes, 4, codec)?;
        let height_i = read_i32(bytes, 8, codec)?;
        let planes = read_u16(bytes, 12, codec)?;
        let bit_count = read_u16(bytes, 14, codec)?;
        let compression = read_u32(bytes, 16, codec)?;
        let clr_used = read_u32(bytes, 32, codec)?;
        if planes != 1 {
            return Err(decode_error(
                codec,
                format!("bitmap planes must be 1, got {planes}"),
            ));
        }
        if width_i <= 0 {
            return Err(decode_error(
                codec,
                format!("bitmap width {width_i} must be positive"),
            ));
        }
        if height_i == 0 || height_i == i32::MIN {
            return Err(decode_error(
                codec,
                format!("invalid bitmap height {height_i}"),
            ));
        }
        let width = width_i as u32;
        let top_down = height_i < 0;
        let height = height_i.unsigned_abs();
        if compression != BI_RGB && compression != BI_BITFIELDS {
            return Err(CodecError::Unsupported(format!(
                "{codec} bitmap compression {compression} is not supported (only BI_RGB and BI_BITFIELDS)"
            )));
        }
        validate_bit_count(bit_count, codec)?;
        let mut masks = default_masks_for_bit_count(bit_count);
        let mut palette_start = header_size_usize;
        if compression == BI_BITFIELDS {
            if bit_count != 16 && bit_count != 32 {
                return Err(decode_error(
                    codec,
                    format!("BI_BITFIELDS requires 16- or 32-bit pixels, got {bit_count}"),
                ));
            }
            if header_size == 40 {
                let red = read_u32(bytes, 40, codec)?;
                let green = read_u32(bytes, 44, codec)?;
                let blue = read_u32(bytes, 48, codec)?;
                masks = ChannelMasks {
                    red,
                    green,
                    blue,
                    alpha: 0,
                };
                palette_start = 52;
            } else {
                let red = read_u32(bytes, 40, codec)?;
                let green = read_u32(bytes, 44, codec)?;
                let blue = read_u32(bytes, 48, codec)?;
                let alpha = if header_size >= 56 {
                    read_u32(bytes, 52, codec)?
                } else {
                    0
                };
                masks = ChannelMasks {
                    red,
                    green,
                    blue,
                    alpha,
                };
            }
            validate_masks(&masks, bit_count, codec)?;
        } else if bit_count == 1 || bit_count == 4 || bit_count == 8 {
            // BI_RGB indexed palettes are validated below.
        }
        let palette_indexed = bit_count <= 8;
        (
            width,
            height,
            top_down,
            bit_count,
            compression,
            clr_used,
            4usize,
            palette_start,
            masks,
            palette_indexed,
        )
    } else {
        return Err(decode_error(
            codec,
            format!("invalid bitmap header size {header_size}"),
        ));
    };

    if width > MAX_DIB_DIMENSION || height > MAX_DIB_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "{codec} bitmap dimensions {width}x{height} exceed the {MAX_DIB_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} bitmap pixel count overflows")))?;
    if pixels > MAX_DIB_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "{codec} bitmap dimensions {width}x{height} exceed the {MAX_DIB_PIXELS}-pixel limit"
        )));
    }
    let row_bits = u64::from(width)
        .checked_mul(u64::from(bit_count))
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} bitmap row size overflows")))?;
    let row_stride_u64 = ((row_bits + 31) / 32) * 4;
    let bits_bytes_u64 = row_stride_u64
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} bitmap pixel size overflows")))?;
    if bits_bytes_u64 > MAX_DIB_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{codec} bitmap pixel data exceeds the {MAX_DIB_BYTES}-byte limit"
        )));
    }
    let row_stride = usize::try_from(row_stride_u64)
        .map_err(|_| CodecError::Unsupported(format!("{codec} bitmap row stride overflows")))?;
    let bits_bytes = usize::try_from(bits_bytes_u64)
        .map_err(|_| CodecError::Unsupported(format!("{codec} bitmap pixel size overflows")))?;

    let palette_count: usize = if palette_indexed {
        let maximum = 1usize << bit_count;
        let entry_count = if header_size == 12 {
            maximum
        } else if clr_used == 0 {
            maximum
        } else {
            usize::try_from(clr_used)
                .map_err(|_| decode_error(codec, "bitmap color table size overflows"))?
        };
        if entry_count == 0 || entry_count > maximum || entry_count > 256 {
            return Err(decode_error(
                codec,
                format!(
                    "invalid bitmap color table size {entry_count} for {bit_count}-bit pixels"
                ),
            ));
        }
        entry_count
    } else if header_size != 12 && clr_used != 0 {
        if clr_used > 256 {
            return Err(decode_error(
                codec,
                format!("bitmap color table size {clr_used} exceeds 256 entries"),
            ));
        }
        clr_used as usize
    } else {
        0
    };
    let palette_bytes = palette_count
        .checked_mul(palette_entry_size)
        .ok_or_else(|| decode_error(codec, "bitmap color table size overflows"))?;
    let header_bytes = palette_start
        .checked_add(palette_bytes)
        .ok_or_else(|| decode_error(codec, "bitmap header size overflows"))?;
    if header_bytes > bytes.len() {
        return Err(decode_error(
            codec,
            format!(
                "truncated bitmap color table (need {header_bytes} bytes, got {})",
                bytes.len()
            ),
        ));
    }
    let mut palette = Vec::new();
    if palette_indexed {
        palette.try_reserve_exact(palette_count).map_err(|_| {
            CodecError::Unsupported(format!("unable to allocate {codec} bitmap palette"))
        })?;
        for index in 0..palette_count {
            let offset = palette_start + index * palette_entry_size;
            let blue = *bytes
                .get(offset)
                .ok_or_else(|| decode_error(codec, "truncated bitmap color table"))?;
            let green = *bytes
                .get(offset + 1)
                .ok_or_else(|| decode_error(codec, "truncated bitmap color table"))?;
            let red = *bytes
                .get(offset + 2)
                .ok_or_else(|| decode_error(codec, "truncated bitmap color table"))?;
            palette.push([red, green, blue, 255]);
        }
    }
    let source_uses_alpha = (bit_count == 32 && compression == BI_RGB) || masks.alpha != 0;
    Ok(DibInfo {
        width,
        height,
        top_down,
        bit_count,
        compression,
        row_stride,
        bits_bytes,
        header_bytes,
        source_uses_alpha,
        palette,
        masks: Some(masks),
    })
}

impl DibInfo {
    fn palette_color(&self, index: u32, codec: &str) -> Result<[u8; 4], CodecError> {
        self.palette.get(index as usize).copied().ok_or_else(|| {
            decode_error(codec, format!("bitmap palette index {index} is out of range"))
        })
    }

    fn mask_color(&self, value: u32, codec: &str) -> Result<[u8; 4], CodecError> {
        let masks = self
            .masks
            .ok_or_else(|| decode_error(codec, "bitmap is missing channel masks"))?;
        let alpha = if masks.alpha == 0 {
            255
        } else {
            extract_channel(value, masks.alpha)
        };
        Ok([
            extract_channel(value, masks.red),
            extract_channel(value, masks.green),
            extract_channel(value, masks.blue),
            alpha,
        ])
    }

    /// Fetch a logical top-down source pixel as RGBA8.
    pub(crate) fn pixel(
        &self,
        bits: &[u8],
        x: u32,
        y: u32,
        codec: &str,
    ) -> Result<[u8; 4], CodecError> {
        if x >= self.width || y >= self.height {
            return Err(decode_error(
                codec,
                "source pixel is outside bitmap bounds",
            ));
        }
        let row_index = if self.top_down {
            y
        } else {
            self.height - 1 - y
        };
        let row_start = usize::try_from(row_index)
            .ok()
            .and_then(|row| row.checked_mul(self.row_stride))
            .ok_or_else(|| decode_error(codec, "bitmap row offset overflows"))?;
        let row_end = row_start
            .checked_add(self.row_stride)
            .ok_or_else(|| decode_error(codec, "bitmap row offset overflows"))?;
        let row = bits
            .get(row_start..row_end)
            .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
        let xu = usize::try_from(x).map_err(|_| decode_error(codec, "bitmap x overflows"))?;
        match self.bit_count {
            1 => {
                let byte = *row
                    .get(xu / 8)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                let index = u32::from((byte >> (7 - (xu % 8))) & 1);
                self.palette_color(index, codec)
            }
            4 => {
                let byte = *row
                    .get(xu / 2)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                let shift = if xu % 2 == 0 { 4 } else { 0 };
                let index = u32::from((byte >> shift) & 0x0F);
                self.palette_color(index, codec)
            }
            8 => {
                let byte = *row
                    .get(xu)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                self.palette_color(u32::from(byte), codec)
            }
            16 => {
                let offset = xu
                    .checked_mul(2)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let end = offset
                    .checked_add(2)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let slice = row
                    .get(offset..end)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                let raw = u16::from_le_bytes([slice[0], slice[1]]);
                self.mask_color(u32::from(raw), codec)
            }
            24 => {
                let offset = xu
                    .checked_mul(3)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let end = offset
                    .checked_add(3)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let pixel = row
                    .get(offset..end)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                Ok([pixel[2], pixel[1], pixel[0], 255])
            }
            32 => {
                let offset = xu
                    .checked_mul(4)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let end = offset
                    .checked_add(4)
                    .ok_or_else(|| decode_error(codec, "bitmap pixel offset overflows"))?;
                let pixel = row
                    .get(offset..end)
                    .ok_or_else(|| decode_error(codec, "truncated bitmap pixel data"))?;
                if self.compression == BI_BITFIELDS {
                    self.mask_color(
                        u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]),
                        codec,
                    )
                } else {
                    Ok([
                        pixel[2],
                        pixel[1],
                        pixel[0],
                        if self.source_uses_alpha { pixel[3] } else { 255 },
                    ])
                }
            }
            _ => Err(decode_error(codec, "invalid bitmap bit depth")),
        }
    }
}

/// Validate that a source rectangle lies fully inside the bitmap.
pub(crate) fn validate_source_rect(
    info: &DibInfo,
    x: i64,
    y: i64,
    w: u32,
    h: u32,
    codec: &str,
) -> Result<(u32, u32), CodecError> {
    if x < 0 || y < 0 {
        return Err(decode_error(
            codec,
            "source rectangle starts outside the bitmap",
        ));
    }
    let xu = u32::try_from(x)
        .map_err(|_| decode_error(codec, "source x coordinate overflows"))?;
    let yu = u32::try_from(y)
        .map_err(|_| decode_error(codec, "source y coordinate overflows"))?;
    let x_end = xu
        .checked_add(w)
        .ok_or_else(|| decode_error(codec, "source rectangle overflows"))?;
    let y_end = yu
        .checked_add(h)
        .ok_or_else(|| decode_error(codec, "source rectangle overflows"))?;
    if x_end > info.width || y_end > info.height {
        return Err(decode_error(
            codec,
            "source rectangle exceeds bitmap dimensions",
        ));
    }
    Ok((xu, yu))
}

/// Visible 1:1 source-to-destination mapping for a SetDIBitsToDevice-style
/// banded copy after scanline adjustment and source clipping.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SetDibDraw {
    pub src_x: u32,
    pub src_y: u32,
    pub width: u32,
    pub height: u32,
    pub dest_x: i64,
    pub dest_y: i64,
}

/// Result of planning a SetDIBitsToDevice-style banded copy. A zero
/// `effective_height` or an absent `draw` rectangle is a valid no-op record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SetDibPlan {
    pub effective_height: u32,
    pub draw: Option<SetDibDraw>,
}

/// Plan the Wine-compatible SetDIBitsToDevice band geometry: clamp bottom-up
/// scanlines to the declared bitmap height, map the signed lower-left source
/// rectangle into top-down coordinates, clamp the requested lines, clip the
/// source rectangle to the effective band DIB and translate the visible source
/// rectangle onto the destination. The effective DIB always reads the first
/// `effective_height` rows of the pixel data in its declared orientation.
pub(crate) fn plan_setdibits(
    info: &DibInfo,
    x_dest: i64,
    y_dest: i64,
    x_src: i64,
    y_src: i64,
    width: u32,
    height: u32,
    start_scan: u32,
    lines: u32,
    codec: &str,
    record_name: &str,
) -> Result<SetDibPlan, CodecError> {
    if width == 0 || height == 0 {
        return Err(decode_error(
            codec,
            format!("{record_name} source dimensions must be positive"),
        ));
    }
    if lines == 0 {
        return Ok(SetDibPlan {
            effective_height: 0,
            draw: None,
        });
    }
    let full_height = i64::from(info.height);
    let start_scan_i = i64::from(start_scan);
    if start_scan_i >= full_height {
        return Ok(SetDibPlan {
            effective_height: 0,
            draw: None,
        });
    }
    let mut scan_lines = i64::from(lines);
    if !info.top_down {
        let available = full_height
            .checked_sub(start_scan_i)
            .ok_or_else(|| decode_error(codec, format!("{record_name} scan range overflows")))?;
        if scan_lines > available {
            scan_lines = available;
        }
    }
    let requested_bottom = y_src
        .checked_add(i64::from(height))
        .ok_or_else(|| decode_error(codec, format!("{record_name} source rectangle overflows")))?;
    let mut src_y = start_scan_i
        .checked_add(scan_lines)
        .and_then(|value| value.checked_sub(requested_bottom))
        .ok_or_else(|| decode_error(codec, format!("{record_name} source rectangle overflows")))?;
    let mut no_draw = false;
    if src_y > 0 {
        if !info.top_down {
            if src_y >= scan_lines {
                no_draw = true;
            } else {
                scan_lines -= src_y;
                src_y = 0;
            }
        } else if src_y >= scan_lines {
            no_draw = true;
        }
    }
    let effective_height_i = if info.top_down {
        scan_lines.min(full_height)
    } else {
        scan_lines
    };
    let effective_height = u32::try_from(effective_height_i)
        .map_err(|_| decode_error(codec, format!("{record_name} effective height overflows")))?;
    if no_draw || effective_height == 0 {
        return Ok(SetDibPlan {
            effective_height,
            draw: None,
        });
    }
    let src_right = x_src
        .checked_add(i64::from(width))
        .ok_or_else(|| decode_error(codec, format!("{record_name} source rectangle overflows")))?;
    let src_bottom = src_y
        .checked_add(i64::from(height))
        .ok_or_else(|| decode_error(codec, format!("{record_name} source rectangle overflows")))?;
    let visible_left = x_src.max(0);
    let visible_right = src_right.min(i64::from(info.width));
    let visible_top = src_y.max(0);
    let visible_bottom = src_bottom.min(effective_height_i);
    if visible_left >= visible_right || visible_top >= visible_bottom {
        return Ok(SetDibPlan {
            effective_height,
            draw: None,
        });
    }
    let visible_width = u32::try_from(visible_right - visible_left)
        .map_err(|_| decode_error(codec, format!("{record_name} visible width overflows")))?;
    let visible_height = u32::try_from(visible_bottom - visible_top)
        .map_err(|_| decode_error(codec, format!("{record_name} visible height overflows")))?;
    let visible_src_x = u32::try_from(visible_left)
        .map_err(|_| decode_error(codec, format!("{record_name} source x coordinate overflows")))?;
    let visible_src_y = u32::try_from(visible_top)
        .map_err(|_| decode_error(codec, format!("{record_name} source y coordinate overflows")))?;
    let offset_x = visible_left
        .checked_sub(x_src)
        .ok_or_else(|| decode_error(codec, format!("{record_name} destination x coordinate overflows")))?;
    let offset_y = visible_top
        .checked_sub(src_y)
        .ok_or_else(|| decode_error(codec, format!("{record_name} destination y coordinate overflows")))?;
    let dest_x = x_dest
        .checked_add(offset_x)
        .ok_or_else(|| decode_error(codec, format!("{record_name} destination x coordinate overflows")))?;
    let dest_y = y_dest
        .checked_add(offset_y)
        .ok_or_else(|| decode_error(codec, format!("{record_name} destination y coordinate overflows")))?;
    Ok(SetDibPlan {
        effective_height,
        draw: Some(SetDibDraw {
            src_x: visible_src_x,
            src_y: visible_src_y,
            width: visible_width,
            height: visible_height,
            dest_x,
            dest_y,
        }),
    })
}

/// Number of destination pixels a raster operation writes after clipping its
/// destination rectangle to the canvas. Returns zero when fully clipped.
pub(crate) fn clipped_destination_pixels(
    dest_x: i64,
    dest_y: i64,
    dest_w: u32,
    dest_h: u32,
    origin_x: i64,
    origin_y: i64,
    canvas_w: u32,
    canvas_h: u32,
    codec: &str,
) -> Result<u64, CodecError> {
    let dest_x0 = dest_x
        .checked_sub(origin_x)
        .ok_or_else(|| decode_error(codec, "destination x coordinate overflows"))?;
    let dest_y0 = dest_y
        .checked_sub(origin_y)
        .ok_or_else(|| decode_error(codec, "destination y coordinate overflows"))?;
    let start_x = dest_x0.max(0);
    let end_x = dest_x0
        .saturating_add(i64::from(dest_w))
        .min(i64::from(canvas_w));
    let start_y = dest_y0.max(0);
    let end_y = dest_y0
        .saturating_add(i64::from(dest_h))
        .min(i64::from(canvas_h));
    if start_x >= end_x || start_y >= end_y {
        return Ok(0);
    }
    let width = u64::try_from(end_x - start_x)
        .map_err(|_| decode_error(codec, "destination width overflows"))?;
    let height = u64::try_from(end_y - start_y)
        .map_err(|_| decode_error(codec, "destination height overflows"))?;
    width
        .checked_mul(height)
        .ok_or_else(|| decode_error(codec, "destination pixel count overflows"))
}

/// Validate every source pixel read for a raster operation without allocating
/// or writing a destination canvas, charging the clipped destination pixels
/// against `budget` before any pixel work runs.
pub(crate) fn validate_raster_pixels(
    op: &RasterOp<'_>,
    origin_x: i64,
    origin_y: i64,
    canvas_w: u32,
    canvas_h: u32,
    budget: &mut RasterWorkBudget,
    codec: &str,
) -> Result<(), CodecError> {
    if op.src_w == 0 || op.src_h == 0 || op.dest_w == 0 || op.dest_h == 0 {
        return Err(decode_error(
            codec,
            "raster rectangle must have positive dimensions",
        ));
    }
    if op.bits.len() < op.info.bits_bytes {
        return Err(decode_error(codec, "truncated bitmap pixel data"));
    }
    let clipped_pixels = clipped_destination_pixels(
        op.dest_x,
        op.dest_y,
        op.dest_w,
        op.dest_h,
        origin_x,
        origin_y,
        canvas_w,
        canvas_h,
        codec,
    )?;
    budget.charge(clipped_pixels, codec)?;
    let dest_x0 = op
        .dest_x
        .checked_sub(origin_x)
        .ok_or_else(|| decode_error(codec, "destination x coordinate overflows"))?;
    let dest_y0 = op
        .dest_y
        .checked_sub(origin_y)
        .ok_or_else(|| decode_error(codec, "destination y coordinate overflows"))?;
    let dest_w = i64::from(op.dest_w);
    let dest_h = i64::from(op.dest_h);
    let start_x = dest_x0.max(0);
    let end_x = dest_x0
        .saturating_add(dest_w)
        .min(i64::from(canvas_w));
    let start_y = dest_y0.max(0);
    let end_y = dest_y0
        .saturating_add(dest_h)
        .min(i64::from(canvas_h));
    if start_x >= end_x || start_y >= end_y {
        return Ok(());
    }
    for cy in start_y..end_y {
        let dy = (cy - dest_y0) as u64;
        let src_off_y = (dy * u64::from(op.src_h) / u64::from(op.dest_h)) as u32;
        let src_off_y = if op.mirror_y {
            op.src_h - 1 - src_off_y
        } else {
            src_off_y
        };
        let src_y = op
            .src_y
            .checked_add(src_off_y)
            .ok_or_else(|| decode_error(codec, "source y coordinate overflows"))?;
        for cx in start_x..end_x {
            let dx = (cx - dest_x0) as u64;
            let src_off_x = (dx * u64::from(op.src_w) / u64::from(op.dest_w)) as u32;
            let src_off_x = if op.mirror_x {
                op.src_w - 1 - src_off_x
            } else {
                src_off_x
            };
            let src_x = op
                .src_x
                .checked_add(src_off_x)
                .ok_or_else(|| decode_error(codec, "source x coordinate overflows"))?;
            let _ = op.info.pixel(op.bits, src_x, src_y, codec)?;
        }
    }
    Ok(())
}

/// Composite a DIB rectangle onto an opaque RGBA8 canvas, charging the
/// clipped destination pixels against `budget` before any pixel work runs.
pub(crate) fn compose_raster(
    canvas: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    op: &RasterOp<'_>,
    origin_x: i64,
    origin_y: i64,
    budget: &mut RasterWorkBudget,
    codec: &str,
) -> Result<(), CodecError> {
    if op.src_w == 0 || op.src_h == 0 || op.dest_w == 0 || op.dest_h == 0 {
        return Err(decode_error(
            codec,
            "raster rectangle must have positive dimensions",
        ));
    }
    if op.bits.len() < op.info.bits_bytes {
        return Err(decode_error(codec, "truncated bitmap pixel data"));
    }
    let clipped_pixels = clipped_destination_pixels(
        op.dest_x,
        op.dest_y,
        op.dest_w,
        op.dest_h,
        origin_x,
        origin_y,
        canvas_w,
        canvas_h,
        codec,
    )?;
    budget.charge(clipped_pixels, codec)?;
    let dest_x0 = op
        .dest_x
        .checked_sub(origin_x)
        .ok_or_else(|| decode_error(codec, "destination x coordinate overflows"))?;
    let dest_y0 = op
        .dest_y
        .checked_sub(origin_y)
        .ok_or_else(|| decode_error(codec, "destination y coordinate overflows"))?;
    let dest_w = i64::from(op.dest_w);
    let dest_h = i64::from(op.dest_h);
    let start_x = dest_x0.max(0);
    let end_x = dest_x0
        .saturating_add(dest_w)
        .min(i64::from(canvas_w));
    let start_y = dest_y0.max(0);
    let end_y = dest_y0
        .saturating_add(dest_h)
        .min(i64::from(canvas_h));
    if start_x >= end_x || start_y >= end_y {
        return Ok(());
    }
    let canvas_w_usize = usize::try_from(canvas_w)
        .map_err(|_| decode_error(codec, "canvas width overflows"))?;
    if op.blend.is_none()
        && op.src_w == op.dest_w
        && op.src_h == op.dest_h
    {
        let row_pixels = usize::try_from(end_x - start_x)
            .map_err(|_| decode_error(codec, "destination x coordinate overflows"))?;
        let row_bytes = row_pixels
            .checked_mul(4)
            .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
        let mut decoded_row = vec![0u8; row_bytes];
        let start_x_usize = usize::try_from(start_x)
            .map_err(|_| decode_error(codec, "destination x coordinate overflows"))?;
        let end_x_usize = usize::try_from(end_x)
            .map_err(|_| decode_error(codec, "destination x coordinate overflows"))?;
        for cy in start_y..end_y {
            let dy = (cy - dest_y0) as u64;
            let src_off_y = (dy * u64::from(op.src_h) / u64::from(op.dest_h)) as u32;
            let src_off_y = if op.mirror_y {
                op.src_h - 1 - src_off_y
            } else {
                src_off_y
            };
            let src_y = op
                .src_y
                .checked_add(src_off_y)
                .ok_or_else(|| decode_error(codec, "source y coordinate overflows"))?;
            for (index, cx) in (start_x..end_x).enumerate() {
                let dx = (cx - dest_x0) as u32;
                let src_off_x = if op.mirror_x {
                    op.src_w - 1 - dx
                } else {
                    dx
                };
                let src_x = op
                    .src_x
                    .checked_add(src_off_x)
                    .ok_or_else(|| decode_error(codec, "source x coordinate overflows"))?;
                let source = op.info.pixel(op.bits, src_x, src_y, codec)?;
                let destination = index * 4;
                decoded_row[destination] = source[0];
                decoded_row[destination + 1] = source[1];
                decoded_row[destination + 2] = source[2];
                decoded_row[destination + 3] = 255;
            }
            let cy_usize = usize::try_from(cy)
                .map_err(|_| decode_error(codec, "destination y coordinate overflows"))?;
            let row_base = cy_usize
                .checked_mul(canvas_w_usize)
                .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
            let row_start = row_base
                .checked_add(start_x_usize)
                .and_then(|index| index.checked_mul(4))
                .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
            let row_end = row_base
                .checked_add(end_x_usize)
                .and_then(|index| index.checked_mul(4))
                .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
            let destination = canvas
                .get_mut(row_start..row_end)
                .ok_or_else(|| decode_error(codec, "canvas buffer is too small"))?;
            destination.copy_from_slice(&decoded_row);
        }
        return Ok(());
    }
    for cy in start_y..end_y {
        let dy = (cy - dest_y0) as u64;
        let src_off_y = (dy * u64::from(op.src_h) / u64::from(op.dest_h)) as u32;
        let src_off_y = if op.mirror_y {
            op.src_h - 1 - src_off_y
        } else {
            src_off_y
        };
        let src_y = op
            .src_y
            .checked_add(src_off_y)
            .ok_or_else(|| decode_error(codec, "source y coordinate overflows"))?;
        let cy_usize = usize::try_from(cy)
            .map_err(|_| decode_error(codec, "destination y coordinate overflows"))?;
        let row_base = cy_usize
            .checked_mul(canvas_w_usize)
            .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
        for cx in start_x..end_x {
            let dx = (cx - dest_x0) as u64;
            let src_off_x = (dx * u64::from(op.src_w) / u64::from(op.dest_w)) as u32;
            let src_off_x = if op.mirror_x {
                op.src_w - 1 - src_off_x
            } else {
                src_off_x
            };
            let src_x = op
                .src_x
                .checked_add(src_off_x)
                .ok_or_else(|| decode_error(codec, "source x coordinate overflows"))?;
            let source = op.info.pixel(op.bits, src_x, src_y, codec)?;
            let cx_usize = usize::try_from(cx)
                .map_err(|_| decode_error(codec, "destination x coordinate overflows"))?;
            let pixel_offset = row_base
                .checked_add(cx_usize)
                .and_then(|index| index.checked_mul(4))
                .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
            let destination = canvas
                .get_mut(pixel_offset..pixel_offset + 4)
                .ok_or_else(|| decode_error(codec, "canvas buffer is too small"))?;
            match op.blend {
                None => {
                    destination[0] = source[0];
                    destination[1] = source[1];
                    destination[2] = source[2];
                    destination[3] = 255;
                }
                Some(BlendMode::Alpha {
                    constant,
                    use_source_alpha,
                }) => {
                    let alpha = if use_source_alpha {
                        let combined = u32::from(source[3]) * u32::from(constant) + 127;
                        combined / 255
                    } else {
                        u32::from(constant)
                    };
                    for channel in 0..3 {
                        let blended = u32::from(source[channel]) * alpha
                            + u32::from(destination[channel]) * (255 - alpha)
                            + 127;
                        destination[channel] = (blended / 255) as u8;
                    }
                    destination[3] = 255;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_compose_raster(
        canvas: &mut [u8],
        canvas_w: u32,
        canvas_h: u32,
        params: &RasterOp<'_>,
        origin_x: i64,
        origin_y: i64,
        codec: &str,
    ) -> Result<(), CodecError> {
        if params.src_w == 0
            || params.src_h == 0
            || params.dest_w == 0
            || params.dest_h == 0
        {
            return Err(decode_error(
                codec,
                "raster rectangle must have positive dimensions",
            ));
        }
        if params.bits.len() < params.info.bits_bytes {
            return Err(decode_error(codec, "truncated bitmap pixel data"));
        }
        let dest_x0 = params
            .dest_x
            .checked_sub(origin_x)
            .ok_or_else(|| decode_error(codec, "destination x coordinate overflows"))?;
        let dest_y0 = params
            .dest_y
            .checked_sub(origin_y)
            .ok_or_else(|| decode_error(codec, "destination y coordinate overflows"))?;
        let dest_w = i64::from(params.dest_w);
        let dest_h = i64::from(params.dest_h);
        let start_x = dest_x0.max(0);
        let end_x = dest_x0.saturating_add(dest_w).min(i64::from(canvas_w));
        let start_y = dest_y0.max(0);
        let end_y = dest_y0.saturating_add(dest_h).min(i64::from(canvas_h));
        if start_x >= end_x || start_y >= end_y {
            return Ok(());
        }
        let canvas_w_usize = usize::try_from(canvas_w)
            .map_err(|_| decode_error(codec, "canvas width overflows"))?;
        for cy in start_y..end_y {
            let dy = (cy - dest_y0) as u64;
            let src_off_y = (dy * u64::from(params.src_h) / u64::from(params.dest_h)) as u32;
            let src_off_y = if params.mirror_y {
                params.src_h - 1 - src_off_y
            } else {
                src_off_y
            };
            let src_y = params
                .src_y
                .checked_add(src_off_y)
                .ok_or_else(|| decode_error(codec, "source y coordinate overflows"))?;
            let cy_usize = usize::try_from(cy)
                .map_err(|_| decode_error(codec, "destination y coordinate overflows"))?;
            let row_base = cy_usize
                .checked_mul(canvas_w_usize)
                .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
            for cx in start_x..end_x {
                let dx = (cx - dest_x0) as u64;
                let src_off_x = (dx * u64::from(params.src_w) / u64::from(params.dest_w)) as u32;
                let src_off_x = if params.mirror_x {
                    params.src_w - 1 - src_off_x
                } else {
                    src_off_x
                };
                let src_x = params
                    .src_x
                    .checked_add(src_off_x)
                    .ok_or_else(|| decode_error(codec, "source x coordinate overflows"))?;
                let source = params.info.pixel(params.bits, src_x, src_y, codec)?;
                let cx_usize = usize::try_from(cx)
                    .map_err(|_| decode_error(codec, "destination x coordinate overflows"))?;
                let pixel_offset = row_base
                    .checked_add(cx_usize)
                    .and_then(|index| index.checked_mul(4))
                    .ok_or_else(|| decode_error(codec, "canvas pixel offset overflows"))?;
                let destination = canvas
                    .get_mut(pixel_offset..pixel_offset + 4)
                    .ok_or_else(|| decode_error(codec, "canvas buffer is too small"))?;
                match params.blend {
                    None => {
                        destination[0] = source[0];
                        destination[1] = source[1];
                        destination[2] = source[2];
                        destination[3] = 255;
                    }
                    Some(BlendMode::Alpha {
                        constant,
                        use_source_alpha,
                    }) => {
                        let alpha = if use_source_alpha {
                            let combined = u32::from(source[3]) * u32::from(constant) + 127;
                            combined / 255
                        } else {
                            u32::from(constant)
                        };
                        for channel in 0..3 {
                            let blended = u32::from(source[channel]) * alpha
                                + u32::from(destination[channel]) * (255 - alpha)
                                + 127;
                            destination[channel] = (blended / 255) as u8;
                        }
                        destination[3] = 255;
                    }
                }
            }
        }
        Ok(())
    }

    fn make_dib_info(
        bit_count: u16,
        width: u32,
        height: u32,
        top_down: bool,
        compression: u32,
        masks: Option<(u32, u32, u32, u32)>,
    ) -> (DibInfo, Vec<u8>) {
        let header_size = if masks.is_some() { 56u32 } else { 40u32 };
        let mut header = vec![0u8; header_size as usize];
        put_u32(&mut header, 0, header_size);
        put_i32(&mut header, 4, width as i32);
        put_i32(
            &mut header,
            8,
            if top_down {
                -(height as i32)
            } else {
                height as i32
            },
        );
        put_u16(&mut header, 12, 1);
        put_u16(&mut header, 14, bit_count);
        put_u32(&mut header, 16, compression);
        put_u32(&mut header, 32, 0);
        if let Some((red, green, blue, alpha)) = masks {
            put_u32(&mut header, 40, red);
            put_u32(&mut header, 44, green);
            put_u32(&mut header, 48, blue);
            put_u32(&mut header, 52, alpha);
        }
        if bit_count <= 8 {
            let entries = 1usize << bit_count;
            for index in 0..entries {
                let byte = index as u8;
                header.extend_from_slice(&[
                    byte.wrapping_mul(7),
                    byte.wrapping_mul(13),
                    byte.wrapping_mul(29),
                    0,
                ]);
            }
        }
        let info = parse_dib_header(&header, "TEST").expect("valid test DIB header");
        let bits = (0..info.bits_bytes)
            .map(|index| {
                (index * 37 + width as usize * 11 + height as usize * 5 + 3) as u8
            })
            .collect();
        (info, bits)
    }

    #[derive(Clone, Copy)]
    struct Case {
        src_x: u32,
        src_y: u32,
        src_w: u32,
        src_h: u32,
        dest_x: i64,
        dest_y: i64,
        dest_w: u32,
        dest_h: u32,
        origin_x: i64,
        origin_y: i64,
        mirror_x: bool,
        mirror_y: bool,
        blend: Option<BlendMode>,
        canvas_w: u32,
        canvas_h: u32,
    }

    impl Case {
        fn params<'a>(&self, info: &'a DibInfo, bits: &'a [u8]) -> RasterOp<'a> {
            RasterOp {
                info: info.clone(),
                bits,
                src_x: self.src_x,
                src_y: self.src_y,
                src_w: self.src_w,
                src_h: self.src_h,
                dest_x: self.dest_x,
                dest_y: self.dest_y,
                dest_w: self.dest_w,
                dest_h: self.dest_h,
                mirror_x: self.mirror_x,
                mirror_y: self.mirror_y,
                blend: self.blend,
            }
        }
    }

    fn initial_canvas(canvas_w: u32, canvas_h: u32) -> Vec<u8> {
        (0..canvas_w as usize * canvas_h as usize * 4)
            .map(|index| ((index * 29 + 17) & 0xFF) as u8)
            .collect()
    }

    fn call_compose_raster(
        canvas: &mut [u8],
        canvas_w: u32,
        canvas_h: u32,
        params: &RasterOp<'_>,
        origin_x: i64,
        origin_y: i64,
        codec: &str,
    ) -> Result<(), CodecError> {
        let mut budget = RasterWorkBudget::new(u64::MAX);
        compose_raster(
            canvas,
            canvas_w,
            canvas_h,
            params,
            origin_x,
            origin_y,
            &mut budget,
            codec,
        )
    }

    fn assert_matches_reference(label: &str, case: &Case, info: &DibInfo, bits: &[u8]) {
        let params = case.params(info, bits);
        let base = initial_canvas(case.canvas_w, case.canvas_h);
        let mut fast = base.clone();
        let mut reference = base;
        let fast_result = call_compose_raster(
            &mut fast,
            case.canvas_w,
            case.canvas_h,
            &params,
            case.origin_x,
            case.origin_y,
            "TEST",
        );
        let reference_result = reference_compose_raster(
            &mut reference,
            case.canvas_w,
            case.canvas_h,
            &params,
            case.origin_x,
            case.origin_y,
            "TEST",
        );
        assert!(fast_result.is_ok(), "{label}: fast error {fast_result:?}");
        assert!(
            reference_result.is_ok(),
            "{label}: reference error {reference_result:?}"
        );
        assert_eq!(fast, reference, "{label}: canvas mismatch");
    }

    #[test]
    fn identity_fast_path_matches_reference_across_layouts_clipping_and_strides() {
        let layouts = [
            (
                "bgra32-top-down",
                make_dib_info(32, 5, 4, true, BI_RGB, None),
            ),
            (
                "bgra32-bottom-up-odd-stride",
                make_dib_info(32, 3, 5, false, BI_RGB, None),
            ),
            (
                "bgr24-padded-bottom-up",
                make_dib_info(24, 3, 5, false, BI_RGB, None),
            ),
            (
                "bgr24-padded-top-down",
                make_dib_info(24, 5, 3, true, BI_RGB, None),
            ),
            ("mask16-555", make_dib_info(16, 5, 3, false, BI_RGB, None)),
            (
                "palette8-padded",
                make_dib_info(8, 5, 3, false, BI_RGB, None),
            ),
            ("palette4-top-down", make_dib_info(4, 5, 3, true, BI_RGB, None)),
            ("palette1", make_dib_info(1, 5, 3, false, BI_RGB, None)),
            (
                "bitfields32-rgba",
                make_dib_info(
                    32,
                    4,
                    3,
                    false,
                    BI_BITFIELDS,
                    Some((0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000)),
                ),
            ),
        ];
        for (layout_name, (info, bits)) in layouts {
            let w = info.width;
            let h = info.height;
            let mut cases = Vec::new();
            for (mirror_x, mirror_y) in [
                (false, false),
                (true, false),
                (false, true),
                (true, true),
            ] {
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 0,
                    dest_y: 0,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 2,
                    dest_y: 1,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w + 3,
                    canvas_h: h + 2,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: -2,
                    dest_y: -1,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 1,
                    dest_y: 1,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 3,
                    dest_y: 2,
                    dest_w: w,
                    dest_h: h,
                    origin_x: -1,
                    origin_y: 1,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w + 1,
                    canvas_h: h + 1,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: i64::from(w) + 2,
                    dest_y: 0,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: -i64::from(w) - 2,
                    dest_y: 0,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 1,
                    dest_y: -1,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: Some(BlendMode::Alpha {
                        constant: 128,
                        use_source_alpha: true,
                    }),
                    canvas_w: w + 1,
                    canvas_h: h,
                });
                cases.push(Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 0,
                    dest_y: 0,
                    dest_w: w,
                    dest_h: h,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x,
                    mirror_y,
                    blend: Some(BlendMode::Alpha {
                        constant: 200,
                        use_source_alpha: false,
                    }),
                    canvas_w: w,
                    canvas_h: h,
                });
                if w > 1 && h > 1 {
                    cases.push(Case {
                        src_x: 1,
                        src_y: 1,
                        src_w: w - 1,
                        src_h: h - 1,
                        dest_x: 0,
                        dest_y: 0,
                        dest_w: w - 1,
                        dest_h: h - 1,
                        origin_x: 0,
                        origin_y: 0,
                        mirror_x,
                        mirror_y,
                        blend: None,
                        canvas_w: w - 1,
                        canvas_h: h - 1,
                    });
                }
            }
            for (case_index, case) in cases.iter().enumerate() {
                assert_matches_reference(
                    &format!("{layout_name} identity case {case_index}"),
                    case,
                    &info,
                    &bits,
                );
            }
        }
    }

    #[test]
    fn mixed_size_scaling_matches_reference_with_clipping_mirroring_and_blend() {
        let layouts = [
            make_dib_info(32, 5, 4, true, BI_RGB, None),
            make_dib_info(24, 3, 5, false, BI_RGB, None),
            make_dib_info(8, 5, 3, false, BI_RGB, None),
            make_dib_info(1, 5, 3, false, BI_RGB, None),
        ];
        for (layout_index, (info, bits)) in layouts.iter().enumerate() {
            let w = info.width;
            let h = info.height;
            let cases = [
                Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 0,
                    dest_y: 0,
                    dest_w: w + 2,
                    dest_h: h + 1,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x: false,
                    mirror_y: false,
                    blend: None,
                    canvas_w: w + 3,
                    canvas_h: h + 2,
                },
                Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: -1,
                    dest_y: -2,
                    dest_w: w - 1,
                    dest_h: h + 2,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x: true,
                    mirror_y: false,
                    blend: None,
                    canvas_w: w,
                    canvas_h: h,
                },
                Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 2,
                    dest_y: 1,
                    dest_w: w + 1,
                    dest_h: h - 1,
                    origin_x: -1,
                    origin_y: 0,
                    mirror_x: false,
                    mirror_y: true,
                    blend: Some(BlendMode::Alpha {
                        constant: 173,
                        use_source_alpha: true,
                    }),
                    canvas_w: w + 2,
                    canvas_h: h + 1,
                },
                Case {
                    src_x: 0,
                    src_y: 0,
                    src_w: w,
                    src_h: h,
                    dest_x: 0,
                    dest_y: 0,
                    dest_w: w * 2,
                    dest_h: h * 2,
                    origin_x: 0,
                    origin_y: 0,
                    mirror_x: true,
                    mirror_y: true,
                    blend: Some(BlendMode::Alpha {
                        constant: 91,
                        use_source_alpha: false,
                    }),
                    canvas_w: w * 2,
                    canvas_h: h * 2,
                },
            ];
            for (case_index, case) in cases.iter().enumerate() {
                assert_matches_reference(
                    &format!("layout {layout_index} mixed case {case_index}"),
                    case,
                    info,
                    bits,
                );
            }
        }
    }

    #[test]
    fn identity_fast_path_preserves_error_codes_and_untouched_canvas() {
        let (info, bits) = make_dib_info(24, 3, 3, false, BI_RGB, None);
        let case = Case {
            src_x: 0,
            src_y: 0,
            src_w: 3,
            src_h: 3,
            dest_x: 0,
            dest_y: 0,
            dest_w: 3,
            dest_h: 3,
            origin_x: 0,
            origin_y: 0,
            mirror_x: false,
            mirror_y: false,
            blend: None,
            canvas_w: 3,
            canvas_h: 3,
        };
        let short_bits = &bits[..bits.len() - 1];
        let short_params = case.params(&info, short_bits);
        let base = initial_canvas(3, 3);
        let mut fast = base.clone();
        let mut reference = base;
        let fast_error = call_compose_raster(&mut fast, 3, 3, &short_params, 0, 0, "TEST").unwrap_err();
        let reference_error =
            reference_compose_raster(&mut reference, 3, 3, &short_params, 0, 0, "TEST").unwrap_err();
        assert_eq!(fast_error, reference_error);
        assert_eq!(fast, reference);

        let full_params = case.params(&info, &bits);
        let base = initial_canvas(3, 3);
        let mut fast = base[..base.len() - 4].to_vec();
        let mut reference = fast.clone();
        let fast_error = call_compose_raster(&mut fast, 3, 3, &full_params, 0, 0, "TEST").unwrap_err();
        let reference_error =
            reference_compose_raster(&mut reference, 3, 3, &full_params, 0, 0, "TEST").unwrap_err();
        assert_eq!(fast_error, reference_error);
        assert_eq!(fast_error.code(), "decode");

        let mut zero = case;
        zero.dest_w = 0;
        let base = initial_canvas(3, 3);
        let mut fast = base.clone();
        let mut reference = base;
        let zero_params = zero.params(&info, &bits);
        let fast_error = call_compose_raster(&mut fast, 3, 3, &zero_params, 0, 0, "TEST").unwrap_err();
        let reference_error =
            reference_compose_raster(&mut reference, 3, 3, &zero_params, 0, 0, "TEST").unwrap_err();
        assert_eq!(fast_error, reference_error);
        assert_eq!(fast, reference);
    }


    #[test]
    fn clipped_destination_pixels_accounts_for_origin_and_canvas() {
        assert_eq!(
            clipped_destination_pixels(0, 0, 10, 10, 0, 0, 5, 4, "EMF").unwrap(),
            20
        );
        assert_eq!(
            clipped_destination_pixels(-2, -1, 4, 4, 0, 0, 5, 5, "EMF").unwrap(),
            6
        );
        assert_eq!(
            clipped_destination_pixels(10, 10, 5, 5, 0, 0, 5, 5, "EMF").unwrap(),
            0
        );
        assert_eq!(
            clipped_destination_pixels(2, 2, 3, 3, 1, 1, 4, 4, "WMF").unwrap(),
            9
        );
        assert!(matches!(
            clipped_destination_pixels(i64::MIN, 0, 1, 1, 1, 0, 5, 5, "EMF"),
            Err(CodecError::Decode(_))
        ));
    }

    #[test]
    fn raster_work_budget_charges_up_to_exact_limit_and_rejects_overrun() {
        let mut budget = RasterWorkBudget::new(10);
        budget.charge(6, "EMF").unwrap();
        budget.charge(4, "EMF").unwrap();
        match budget.charge(1, "EMF") {
            Err(CodecError::Unsupported(message)) => {
                assert!(message.contains("cumulative raster destination pixels"));
                assert!(message.contains("10-pixel limit"));
            }
            other => panic!("expected Unsupported budget error, got {other:?}"),
        }

        let mut overflow = RasterWorkBudget::new(u64::MAX);
        overflow.charge(u64::MAX, "WMF").unwrap();
        assert!(matches!(
            overflow.charge(1, "WMF"),
            Err(CodecError::Unsupported(_))
        ));
    }
}
