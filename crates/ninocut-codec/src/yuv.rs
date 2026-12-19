//! BT.709/BT.601 limited/full-range 4:2:0 YUV conversion shared by native
//! video codecs and AVIF still images.
//!
//! Encoders convert RGBA frames to 8-bit 4:2:0 YUV using the BT.709
//! limited-range matrix. Decoders convert back with the matrix and range
//! selected by the container (AVIF `colr` nclx) or default to BT.709 limited.
//! Alpha is ignored by the 4:2:0 path. Odd source dimensions are supported by
//! exact-size conversion (chroma dimensions round up); the legacy padded path
//! edge-replicates odd source dimensions to even dimensions for 4:2:0 and
//! crops back on decode.

use crate::{CodecError, Frame};

/// Colour matrix used to convert 4:2:0 YUV to RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum YuvMatrix {
    Bt709,
    Bt601,
}

fn clamp_channel(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

fn rgba_to_yuv420_planes(
    frame: &Frame,
    plane_width: usize,
    plane_height: usize,
    codec: &str,
) -> Result<([Vec<u8>; 3], [usize; 3]), CodecError> {
    if plane_width == 0 || plane_height == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} frame dimensions must be positive"
        )));
    }
    let chroma_width = plane_width.div_ceil(2);
    let chroma_height = plane_height.div_ceil(2);
    let luma_len = plane_width
        .checked_mul(plane_height)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    let chroma_len = chroma_width
        .checked_mul(chroma_height)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    let mut y = vec![0u8; luma_len];
    let mut u = vec![128u8; chroma_len];
    let mut v = vec![128u8; chroma_len];
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} frame dimensions must be positive"
        )));
    }
    let rgba = frame.rgba();
    let sample = |x: usize, y: usize| -> [u8; 3] {
        let sx = x.min(width as usize - 1);
        let sy = y.min(height as usize - 1);
        let index = (sy * width as usize + sx) * 4;
        [rgba[index], rgba[index + 1], rgba[index + 2]]
    };
    for row in 0..plane_height {
        for col in 0..plane_width {
            let [r, g, b] = sample(col, row);
            let ri = i32::from(r);
            let gi = i32::from(g);
            let bi = i32::from(b);
            let y_full = (54 * ri + 183 * gi + 19 * bi + 128) >> 8;
            let luma = 16 + ((219 * y_full + 127).div_euclid(255));
            y[row * plane_width + col] = clamp_channel(luma);
        }
    }
    for cy in 0..chroma_height {
        for cx in 0..chroma_width {
            let base_x = cx * 2;
            let base_y = cy * 2;
            let mut sum_r = 0i32;
            let mut sum_g = 0i32;
            let mut sum_b = 0i32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let [r, g, b] = sample(base_x + dx, base_y + dy);
                    sum_r += i32::from(r);
                    sum_g += i32::from(g);
                    sum_b += i32::from(b);
                }
            }
            let r = sum_r / 4;
            let g = sum_g / 4;
            let b = sum_b / 4;
            let cb_full = (-29 * r - 99 * g + 128 * b + 128) >> 8;
            let cr_full = (128 * r - 116 * g - 12 * b + 128) >> 8;
            let cb = 128 + ((224 * cb_full + 127).div_euclid(255));
            let cr = 128 + ((224 * cr_full + 127).div_euclid(255));
            u[cy * chroma_width + cx] = clamp_channel(cb);
            v[cy * chroma_width + cx] = clamp_channel(cr);
        }
    }
    Ok(([y, u, v], [plane_width, chroma_width, chroma_width]))
}

/// Convert one RGBA frame to 4:2:0 YUV planes at the padded even size.
///
/// Returns the Y, U and V planes together with their row strides.
pub(crate) fn rgba_to_yuv420(
    frame: &Frame,
    padded_width: usize,
    padded_height: usize,
    codec: &str,
) -> Result<([Vec<u8>; 3], [usize; 3]), CodecError> {
    if padded_width == 0 || padded_height == 0 || padded_width % 2 != 0 || padded_height % 2 != 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{codec} frame dimensions must be positive and even after padding"
        )));
    }
    rgba_to_yuv420_planes(frame, padded_width, padded_height, codec)
}

/// Convert one RGBA frame to exact-size 4:2:0 YUV planes (odd dimensions are
/// rounded up only for chroma, matching AV1 4:2:0 chroma dimensions).
pub(crate) fn rgba_to_yuv420_exact(
    frame: &Frame,
    codec: &str,
) -> Result<([Vec<u8>; 3], [usize; 3]), CodecError> {
    rgba_to_yuv420_planes(
        frame,
        frame.width() as usize,
        frame.height() as usize,
        codec,
    )
}

fn plane_valid(plane: &[u8], stride: usize, width: usize, height: usize) -> bool {
    if width == 0 || height == 0 || stride < width {
        return false;
    }
    let Some(last_row) = stride.checked_mul(height - 1) else {
        return false;
    };
    let Some(required) = last_row.checked_add(width) else {
        return false;
    };
    plane.len() >= required
}

/// Convert 4:2:0 YUV planes to an RGBA frame, cropping to the display size.
///
/// The legacy default is BT.709 limited range.
pub(crate) fn yuv420_to_rgba(
    planes: [&[u8]; 3],
    strides: [usize; 3],
    yuv_width: usize,
    yuv_height: usize,
    width: u32,
    height: u32,
    codec: &str,
) -> Result<Frame, CodecError> {
    yuv420_to_rgba_with_color(
        planes,
        strides,
        yuv_width,
        yuv_height,
        width,
        height,
        YuvMatrix::Bt709,
        false,
        codec,
    )
}

/// Convert 4:2:0 YUV planes to an RGBA frame using the selected matrix and
/// range (limited or full), cropping to the display size.
#[allow(clippy::too_many_arguments)]
pub(crate) fn yuv420_to_rgba_with_color(
    planes: [&[u8]; 3],
    strides: [usize; 3],
    yuv_width: usize,
    yuv_height: usize,
    width: u32,
    height: u32,
    matrix: YuvMatrix,
    full_range: bool,
    codec: &str,
) -> Result<Frame, CodecError> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    if yuv_width < width_usize || yuv_height < height_usize {
        return Err(CodecError::Decode(format!(
            "{codec} frame is {yuv_width}x{yuv_height}, smaller than declared {width}x{height}"
        )));
    }
    let chroma_width = yuv_width.div_ceil(2);
    let chroma_height = yuv_height.div_ceil(2);
    let valid = plane_valid(planes[0], strides[0], yuv_width, yuv_height)
        && plane_valid(planes[1], strides[1], chroma_width, chroma_height)
        && plane_valid(planes[2], strides[2], chroma_width, chroma_height);
    if !valid {
        return Err(CodecError::Decode(format!(
            "{codec} decoder returned an invalid YUV frame"
        )));
    }
    let pixel_count = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    let rgba_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;
    let mut rgba = vec![255u8; rgba_len];
    for row in 0..height_usize {
        for col in 0..width_usize {
            let luma = i32::from(planes[0][row * strides[0] + col]);
            let cb = i32::from(planes[1][(row / 2) * strides[1] + col / 2]) - 128;
            let cr = i32::from(planes[2][(row / 2) * strides[2] + col / 2]) - 128;
            let (r, g, b) = match (matrix, full_range) {
                (YuvMatrix::Bt709, false) => {
                    let c = luma - 16;
                    (
                        (298 * c + 459 * cr + 128) >> 8,
                        (298 * c - 55 * cb - 136 * cr + 128) >> 8,
                        (298 * c + 541 * cb + 128) >> 8,
                    )
                }
                (YuvMatrix::Bt709, true) => (
                    (256 * luma + 403 * cr + 128) >> 8,
                    (256 * luma - 48 * cb - 120 * cr + 128) >> 8,
                    (256 * luma + 475 * cb + 128) >> 8,
                ),
                (YuvMatrix::Bt601, false) => {
                    let c = luma - 16;
                    (
                        (298 * c + 409 * cr + 128) >> 8,
                        (298 * c - 100 * cb - 208 * cr + 128) >> 8,
                        (298 * c + 516 * cb + 128) >> 8,
                    )
                }
                (YuvMatrix::Bt601, true) => (
                    (256 * luma + 359 * cr + 128) >> 8,
                    (256 * luma - 88 * cb - 183 * cr + 128) >> 8,
                    (256 * luma + 454 * cb + 128) >> 8,
                ),
            };
            let index = (row * width_usize + col) * 4;
            rgba[index] = clamp_channel(r);
            rgba[index + 1] = clamp_channel(g);
            rgba[index + 2] = clamp_channel(b);
            rgba[index + 3] = 255;
        }
    }
    Frame::new(width, height, rgba)
}
