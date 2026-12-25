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

fn luma_bt709_limited(r: u8, g: u8, b: u8) -> u8 {
    let ri = i32::from(r);
    let gi = i32::from(g);
    let bi = i32::from(b);
    let y_full = (54 * ri + 183 * gi + 19 * bi + 128) >> 8;
    let luma = 16 + ((219 * y_full + 127).div_euclid(255));
    clamp_channel(luma)
}

fn chroma_bt709_limited(row0: &[u8], row1: &[u8], x0: usize, x1: usize) -> (u8, u8) {
    let p00 = x0 * 4;
    let p01 = x1 * 4;
    let sum_r = i32::from(row0[p00])
        + i32::from(row0[p01])
        + i32::from(row1[p00])
        + i32::from(row1[p01]);
    let sum_g = i32::from(row0[p00 + 1])
        + i32::from(row0[p01 + 1])
        + i32::from(row1[p00 + 1])
        + i32::from(row1[p01 + 1]);
    let sum_b = i32::from(row0[p00 + 2])
        + i32::from(row0[p01 + 2])
        + i32::from(row1[p00 + 2])
        + i32::from(row1[p01 + 2]);
    let r = sum_r / 4;
    let g = sum_g / 4;
    let b = sum_b / 4;
    let cb_full = (-29 * r - 99 * g + 128 * b + 128) >> 8;
    let cr_full = (128 * r - 116 * g - 12 * b + 128) >> 8;
    let cb = 128 + ((224 * cb_full + 127).div_euclid(255));
    let cr = 128 + ((224 * cr_full + 127).div_euclid(255));
    (clamp_channel(cb), clamp_channel(cr))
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
    let width_usize = width as usize;
    let height_usize = height as usize;
    let rgba = frame.rgba();
    let row_bytes = width_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported(format!("{codec} frame dimensions overflow")))?;

    for row in 0..plane_height {
        let source_y = row.min(height_usize - 1);
        let source_start = source_y * row_bytes;
        let source_row = &rgba[source_start..source_start + row_bytes];
        let target_start = row * plane_width;
        let target_row = &mut y[target_start..target_start + plane_width];
        let direct = plane_width.min(width_usize);
        for col in 0..direct {
            let index = col * 4;
            target_row[col] =
                luma_bt709_limited(source_row[index], source_row[index + 1], source_row[index + 2]);
        }
        if plane_width > width_usize {
            let last = target_row[width_usize - 1];
            target_row[width_usize..plane_width].fill(last);
        }
    }

    let paired_cols = chroma_width.min(width_usize / 2);
    for cy in 0..chroma_height {
        let base_y = cy * 2;
        let sy0 = base_y.min(height_usize - 1);
        let sy1 = (base_y + 1).min(height_usize - 1);
        let row0 = &rgba[sy0 * row_bytes..sy0 * row_bytes + row_bytes];
        let row1 = &rgba[sy1 * row_bytes..sy1 * row_bytes + row_bytes];
        let target_start = cy * chroma_width;
        let u_row = &mut u[target_start..target_start + chroma_width];
        let v_row = &mut v[target_start..target_start + chroma_width];
        for cx in 0..paired_cols {
            let x0 = cx * 2;
            let (cb, cr) = chroma_bt709_limited(row0, row1, x0, x0 + 1);
            u_row[cx] = cb;
            v_row[cx] = cr;
        }
        let mut next_cx = paired_cols;
        if width_usize % 2 == 1 && next_cx < chroma_width {
            let x = width_usize - 1;
            let (cb, cr) = chroma_bt709_limited(row0, row1, x, x);
            u_row[next_cx] = cb;
            v_row[next_cx] = cr;
            next_cx += 1;
        }
        if next_cx < chroma_width {
            let x = width_usize - 1;
            let (cb, cr) = chroma_bt709_limited(row0, row1, x, x);
            for cx in next_cx..chroma_width {
                u_row[cx] = cb;
                v_row[cx] = cr;
            }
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

#[inline(always)]
fn convert_yuv_sample<
    const LUMA_SCALE: i32,
    const LUMA_OFFSET: i32,
    const R_CR: i32,
    const G_CB: i32,
    const G_CR: i32,
    const B_CB: i32,
>(
    luma: u8,
    cb: i32,
    cr: i32,
) -> [u8; 3] {
    let luma = i32::from(luma);
    let y = LUMA_SCALE * (luma - LUMA_OFFSET);
    [
        clamp_channel((y + R_CR * cr + 128) >> 8),
        clamp_channel((y - G_CB * cb - G_CR * cr + 128) >> 8),
        clamp_channel((y + B_CB * cb + 128) >> 8),
    ]
}

#[inline(always)]
fn store_rgb(output: &mut [u8], column: usize, rgb: [u8; 3]) {
    let index = column * 4;
    output[index] = rgb[0];
    output[index + 1] = rgb[1];
    output[index + 2] = rgb[2];
    output[index + 3] = 255;
}

#[allow(clippy::too_many_arguments)]
fn decode_yuv420<
    const LUMA_SCALE: i32,
    const LUMA_OFFSET: i32,
    const R_CR: i32,
    const G_CB: i32,
    const G_CR: i32,
    const B_CB: i32,
>(
    y_plane: &[u8],
    cb_plane: &[u8],
    cr_plane: &[u8],
    strides: [usize; 3],
    width: usize,
    height: usize,
    rgba: &mut [u8],
) {
    let row_bytes = width.saturating_mul(4);
    let chroma_width = width.div_ceil(2);
    let pairs = width / 2;
    let mut row = 0usize;
    while row + 1 < height {
        let y_row0_start = row * strides[0];
        let y_row1_start = (row + 1) * strides[0];
        let y_row0 = &y_plane[y_row0_start..y_row0_start + width];
        let y_row1 = &y_plane[y_row1_start..y_row1_start + width];
        let chroma_row = row / 2;
        let cb_start = chroma_row * strides[1];
        let cr_start = chroma_row * strides[2];
        let cb_row = &cb_plane[cb_start..cb_start + chroma_width];
        let cr_row = &cr_plane[cr_start..cr_start + chroma_width];
        let out_start = row * row_bytes;
        let (out_row0, tail) = rgba[out_start..out_start + 2 * row_bytes].split_at_mut(row_bytes);
        let out_row1 = &mut tail[..row_bytes];

        for bx in 0..pairs {
            let col = bx * 2;
            let cb = i32::from(cb_row[bx]) - 128;
            let cr = i32::from(cr_row[bx]) - 128;
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col],
                cb,
                cr,
            );
            store_rgb(out_row0, col, rgb);
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col + 1],
                cb,
                cr,
            );
            store_rgb(out_row0, col + 1, rgb);
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row1[col],
                cb,
                cr,
            );
            store_rgb(out_row1, col, rgb);
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row1[col + 1],
                cb,
                cr,
            );
            store_rgb(out_row1, col + 1, rgb);
        }
        if width % 2 == 1 {
            let col = width - 1;
            let bx = pairs;
            let cb = i32::from(cb_row[bx]) - 128;
            let cr = i32::from(cr_row[bx]) - 128;
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col],
                cb,
                cr,
            );
            store_rgb(out_row0, col, rgb);
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row1[col],
                cb,
                cr,
            );
            store_rgb(out_row1, col, rgb);
        }
        row += 2;
    }
    if row < height {
        let y_row0_start = row * strides[0];
        let y_row0 = &y_plane[y_row0_start..y_row0_start + width];
        let chroma_row = row / 2;
        let cb_start = chroma_row * strides[1];
        let cr_start = chroma_row * strides[2];
        let cb_row = &cb_plane[cb_start..cb_start + chroma_width];
        let cr_row = &cr_plane[cr_start..cr_start + chroma_width];
        let out_start = row * row_bytes;
        let out_row0 = &mut rgba[out_start..out_start + row_bytes];
        for bx in 0..pairs {
            let col = bx * 2;
            let cb = i32::from(cb_row[bx]) - 128;
            let cr = i32::from(cr_row[bx]) - 128;
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col],
                cb,
                cr,
            );
            store_rgb(out_row0, col, rgb);
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col + 1],
                cb,
                cr,
            );
            store_rgb(out_row0, col + 1, rgb);
        }
        if width % 2 == 1 {
            let col = width - 1;
            let bx = pairs;
            let cb = i32::from(cb_row[bx]) - 128;
            let cr = i32::from(cr_row[bx]) - 128;
            let rgb = convert_yuv_sample::<LUMA_SCALE, LUMA_OFFSET, R_CR, G_CB, G_CR, B_CB>(
                y_row0[col],
                cb,
                cr,
            );
            store_rgb(out_row0, col, rgb);
        }
    }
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
    match (matrix, full_range) {
        (YuvMatrix::Bt709, false) => decode_yuv420::<298, 16, 459, 55, 136, 541>(
            planes[0],
            planes[1],
            planes[2],
            strides,
            width_usize,
            height_usize,
            &mut rgba,
        ),
        (YuvMatrix::Bt709, true) => decode_yuv420::<256, 0, 403, 48, 120, 475>(
            planes[0],
            planes[1],
            planes[2],
            strides,
            width_usize,
            height_usize,
            &mut rgba,
        ),
        (YuvMatrix::Bt601, false) => decode_yuv420::<298, 16, 409, 100, 208, 516>(
            planes[0],
            planes[1],
            planes[2],
            strides,
            width_usize,
            height_usize,
            &mut rgba,
        ),
        (YuvMatrix::Bt601, true) => decode_yuv420::<256, 0, 359, 88, 183, 454>(
            planes[0],
            planes[1],
            planes[2],
            strides,
            width_usize,
            height_usize,
            &mut rgba,
        ),
    }
    Frame::new(width, height, rgba)
}

#[cfg(test)]
mod tests {
    use super::{
        YuvMatrix, clamp_channel, rgba_to_yuv420, rgba_to_yuv420_exact,
        yuv420_to_rgba_with_color,
    };
    use crate::Frame;

    fn reference_encode(
        frame: &Frame,
        plane_width: usize,
        plane_height: usize,
    ) -> ([Vec<u8>; 3], [usize; 3]) {
        let chroma_width = plane_width.div_ceil(2);
        let chroma_height = plane_height.div_ceil(2);
        let mut y = vec![0u8; plane_width * plane_height];
        let mut u = vec![128u8; chroma_width * chroma_height];
        let mut v = vec![128u8; chroma_width * chroma_height];
        let width = frame.width() as usize;
        let height = frame.height() as usize;
        let rgba = frame.rgba();
        let sample = |x: usize, y: usize| -> [u8; 3] {
            let sx = x.min(width - 1);
            let sy = y.min(height - 1);
            let index = (sy * width + sx) * 4;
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
        ([y, u, v], [plane_width, chroma_width, chroma_width])
    }

    fn reference_decode(
        planes: [&[u8]; 3],
        strides: [usize; 3],
        width: usize,
        height: usize,
        matrix: YuvMatrix,
        full_range: bool,
    ) -> Frame {
        let mut rgba = vec![255u8; width * height * 4];
        for row in 0..height {
            for col in 0..width {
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
                let index = (row * width + col) * 4;
                rgba[index] = clamp_channel(r);
                rgba[index + 1] = clamp_channel(g);
                rgba[index + 2] = clamp_channel(b);
                rgba[index + 3] = 255;
            }
        }
        Frame::new(width as u32, height as u32, rgba).unwrap()
    }

    fn sample_frame(width: u32, height: u32) -> Frame {
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                let r = ((index * 7919 + 13) % 256) as u8;
                let g = ((index * 104_729 + 101) % 256) as u8;
                let b = if index % 5 == 0 {
                    255
                } else if index % 7 == 0 {
                    0
                } else {
                    ((index * 3571 + 59) % 256) as u8
                };
                let a = ((index * 31 + 7) % 256) as u8;
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
        Frame::new(width, height, rgba).unwrap()
    }

    fn plane_data(len: usize, stride: usize, salt: usize) -> Vec<u8> {
        let extremes = [0u8, 1, 15, 16, 17, 127, 128, 235, 254, 255];
        (0..len)
            .map(|index| {
                let x = index % stride;
                let y = index / stride;
                if (x + y + salt) % 11 == 0 {
                    extremes[(index + salt) % extremes.len()]
                } else {
                    ((index * 37 + x * 19 + y * 53 + salt * 29) % 256) as u8
                }
            })
            .collect()
    }

    #[test]
    fn encode_matches_reference_for_odd_edges_padding_and_all_sizes() {
        let sizes = [
            (1u32, 1u32),
            (1, 2),
            (2, 1),
            (2, 2),
            (3, 5),
            (5, 3),
            (7, 4),
            (8, 6),
        ];
        for (width, height) in sizes {
            let frame = sample_frame(width, height);
            let (planes, strides) = rgba_to_yuv420_exact(&frame, "test").unwrap();
            let (expected, expected_strides) =
                reference_encode(&frame, width as usize, height as usize);
            assert_eq!(planes, expected, "exact encode {width}x{height}");
            assert_eq!(strides, expected_strides);

            let padded_width = (width as usize).div_ceil(2) * 2 + 2;
            let padded_height = (height as usize).div_ceil(2) * 2 + 2;
            let (planes, strides) =
                rgba_to_yuv420(&frame, padded_width, padded_height, "test").unwrap();
            let (expected, expected_strides) =
                reference_encode(&frame, padded_width, padded_height);
            assert_eq!(
                planes, expected,
                "padded encode {width}x{height} -> {padded_width}x{padded_height}"
            );
            assert_eq!(strides, expected_strides);
        }
    }

    #[test]
    fn decode_matches_reference_for_all_matrices_ranges_odd_dimensions_and_clamping() {
        for yuv_width in [1usize, 2, 3, 5, 7] {
            for yuv_height in [1usize, 2, 4, 5] {
                let chroma_width = yuv_width.div_ceil(2);
                let chroma_height = yuv_height.div_ceil(2);
                let y_stride = yuv_width + 3;
                let c_stride = chroma_width + 2;
                let y = plane_data(y_stride * yuv_height, y_stride, 1);
                let u = plane_data(c_stride * chroma_height, c_stride, 2);
                let v = plane_data(c_stride * chroma_height, c_stride, 3);
                let planes = [y.as_slice(), u.as_slice(), v.as_slice()];
                let strides = [y_stride, c_stride, c_stride];
                for (width, height) in [
                    (yuv_width, yuv_height),
                    (yuv_width.saturating_sub(1).max(1), yuv_height),
                    (yuv_width, yuv_height.saturating_sub(1).max(1)),
                ] {
                    for matrix in [YuvMatrix::Bt709, YuvMatrix::Bt601] {
                        for full_range in [false, true] {
                            let actual = yuv420_to_rgba_with_color(
                                planes,
                                strides,
                                yuv_width,
                                yuv_height,
                                width as u32,
                                height as u32,
                                matrix,
                                full_range,
                                "test",
                            )
                            .unwrap();
                            let expected = reference_decode(
                                planes, strides, width, height, matrix, full_range,
                            );
                            assert_eq!(
                                actual, expected,
                                "decode {yuv_width}x{yuv_height} display {width}x{height} {matrix:?} full={full_range}"
                            );
                            assert!(actual.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
                        }
                    }
                }
            }
        }

        // Extreme luma/chroma values exercise high and low clamping for every
        // matrix/range combination.
        for matrix in [YuvMatrix::Bt709, YuvMatrix::Bt601] {
            for full_range in [false, true] {
                let y = [0u8, 255, 0, 255, 255, 16];
                let cb = [0u8, 255, 0, 0, 255, 128];
                let cr = [0u8, 255, 255, 0, 0, 128];
                let planes = [y.as_slice(), cb.as_slice(), cr.as_slice()];
                let strides = [3, 2, 2];
                let actual = yuv420_to_rgba_with_color(
                    planes, strides, 3, 2, 3, 2, matrix, full_range, "test",
                )
                .unwrap();
                let expected = reference_decode(planes, strides, 3, 2, matrix, full_range);
                assert_eq!(actual, expected, "clamp {matrix:?} full={full_range}");
                assert!(
                    actual.rgba().iter().any(|&value| value == 255)
                        && actual.rgba().chunks_exact(4).any(|pixel| {
                            pixel[0] == 0 || pixel[1] == 0 || pixel[2] == 0
                        }),
                    "clamping extremes should hit both bounds for {matrix:?} full={full_range}"
                );
            }
        }
    }

    #[test]
    fn encode_decode_round_trip_matches_reference_pipeline() {
        for (width, height) in [(4u32, 4u32), (3, 5), (5, 3), (7, 2), (1, 1)] {
            let frame = sample_frame(width, height);
            let (planes, strides) = rgba_to_yuv420_exact(&frame, "test").unwrap();
            for matrix in [YuvMatrix::Bt709, YuvMatrix::Bt601] {
                for full_range in [false, true] {
                    let actual = yuv420_to_rgba_with_color(
                        [
                            planes[0].as_slice(),
                            planes[1].as_slice(),
                            planes[2].as_slice(),
                        ],
                        strides,
                        width as usize,
                        height as usize,
                        width,
                        height,
                        matrix,
                        full_range,
                        "test",
                    )
                    .unwrap();
                    let expected = reference_decode(
                        [
                            planes[0].as_slice(),
                            planes[1].as_slice(),
                            planes[2].as_slice(),
                        ],
                        strides,
                        width as usize,
                        height as usize,
                        matrix,
                        full_range,
                    );
                    assert_eq!(actual, expected);
                    if matrix == YuvMatrix::Bt709 && !full_range {
                        let (reference_planes, reference_strides) =
                            reference_encode(&frame, width as usize, height as usize);
                        assert_eq!(planes, reference_planes);
                        assert_eq!(strides, reference_strides);
                    }
                }
            }
        }

        // Uniform color survives the BT.709 limited pipeline with only small
        // integer quantization error for odd exact dimensions.
        let uniform = Frame::new(3, 5, [200u8, 100, 50, 255].repeat(15)).unwrap();
        let (planes, strides) = rgba_to_yuv420_exact(&uniform, "test").unwrap();
        let decoded = yuv420_to_rgba_with_color(
            [
                planes[0].as_slice(),
                planes[1].as_slice(),
                planes[2].as_slice(),
            ],
            strides,
            3,
            5,
            3,
            5,
            YuvMatrix::Bt709,
            false,
            "test",
        )
        .unwrap();
        for pixel in decoded.rgba().chunks_exact(4) {
            assert!(pixel[0].abs_diff(200) <= 2, "{pixel:?}");
            assert!(pixel[1].abs_diff(100) <= 2, "{pixel:?}");
            assert!(pixel[2].abs_diff(50) <= 2, "{pixel:?}");
        }
    }
}
