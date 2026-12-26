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
    use super::{RasterWorkBudget, clipped_destination_pixels};
    use crate::CodecError;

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
            4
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
