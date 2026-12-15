//! Deterministic image metrics: SSIM, PSNR, difference maps, and DCT pHash.

use serde::{Deserialize, Serialize};

use crate::error::VerifyError;
use crate::frame::{FrameImage, PerceptualHash};

const SSIM_C1: f64 = 6.5025; // (0.01 * 255)^2
const SSIM_C2: f64 = 58.5225; // (0.03 * 255)^2
const HASH_SIZE: usize = 32;
const HASH_LOW_FREQ: usize = 8;

/// Per-pixel difference summary for two frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DifferenceStats {
    /// Pixels where at least one RGBA channel differs.
    pub differing_pixels: u64,
    /// Largest per-pixel channel delta, 0..255.
    pub max_delta: u8,
    /// Mean per-pixel channel delta across the whole frame.
    pub mean_delta: f64,
    /// Share of differing pixels, 0.0..1.0.
    pub ratio: f64,
    /// Total pixel count of the compared frames.
    pub total_pixels: u64,
}

/// Combined visual comparison of a candidate frame against a reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualComparison {
    /// Perceptual hash of the reference frame.
    pub reference_phash: PerceptualHash,
    /// Perceptual hash of the candidate frame.
    pub candidate_phash: PerceptualHash,
    /// Hamming distance between the two hashes.
    pub phash_distance: u32,
    /// Global SSIM in the -1..1 range (1.0 means identical).
    pub ssim: f64,
    /// Mean SSIM over non-overlapping windows.
    pub windowed_ssim: f64,
    /// PSNR over RGB in dB; `None` when the frames are identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psnr_db: Option<f64>,
    /// Per-pixel difference summary.
    pub difference: DifferenceStats,
}

/// Extract the Rec. 709 luma plane as floating-point values in the 0..255 range.
#[must_use]
pub fn luma_plane(image: &FrameImage) -> Vec<f64> {
    let mut plane = Vec::with_capacity((image.width() as usize) * (image.height() as usize));
    for pixel in image.rgba().chunks_exact(FrameImage::CHANNELS) {
        plane.push(
            0.212_6 * f64::from(pixel[0])
                + 0.715_2 * f64::from(pixel[1])
                + 0.072_2 * f64::from(pixel[2]),
        );
    }
    plane
}

fn require_same_size(left: &FrameImage, right: &FrameImage) -> Result<(), VerifyError> {
    if left.width() != right.width() || left.height() != right.height() {
        return Err(VerifyError::DimensionMismatch {
            left: (left.width(), left.height()),
            right: (right.width(), right.height()),
        });
    }
    Ok(())
}

/// Global structural similarity index over the luma planes.
///
/// Uses the standard constants `C1 = (0.01 * 255)^2` and
/// `C2 = (0.03 * 255)^2`. Identical frames return exactly `1.0`.
pub fn ssim_global(left: &FrameImage, right: &FrameImage) -> Result<f64, VerifyError> {
    require_same_size(left, right)?;
    let left_plane = luma_plane(left);
    let right_plane = luma_plane(right);
    Ok(window_ssim(
        &left_plane,
        &right_plane,
        left.width() as usize,
        0,
        0,
        left.width() as usize,
        left.height() as usize,
    ))
}

/// Mean SSIM over non-overlapping windows of `window` pixels.
///
/// Windows that reach the right or bottom edge are clipped. Images smaller
/// than one window collapse to the global value. `window` must be positive.
pub fn ssim_windowed(
    left: &FrameImage,
    right: &FrameImage,
    window: u32,
) -> Result<f64, VerifyError> {
    require_same_size(left, right)?;
    if window == 0 {
        return Err(VerifyError::invalid_argument("SSIM window must be at least 1"));
    }
    let left_plane = luma_plane(left);
    let right_plane = luma_plane(right);
    let width = left.width() as usize;
    let height = left.height() as usize;
    let step = window as usize;
    let mut sum = 0.0f64;
    let mut count = 0u32;
    let mut y = 0usize;
    while y < height {
        let y1 = (y + step).min(height);
        let mut x = 0usize;
        while x < width {
            let x1 = (x + step).min(width);
            sum += window_ssim(&left_plane, &right_plane, width, x, y, x1, y1);
            count += 1;
            x = x1;
        }
        y = y1;
    }
    if count == 0 {
        return Ok(1.0);
    }
    Ok(sum / f64::from(count))
}

fn window_ssim(
    left: &[f64],
    right: &[f64],
    width: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> f64 {
    let mut sum_left = 0.0f64;
    let mut sum_right = 0.0f64;
    let mut sum_left_sq = 0.0f64;
    let mut sum_right_sq = 0.0f64;
    let mut sum_product = 0.0f64;
    let mut count = 0.0f64;
    for y in y0..y1 {
        let row = y * width;
        for x in x0..x1 {
            let a = left[row + x];
            let b = right[row + x];
            sum_left += a;
            sum_right += b;
            sum_left_sq += a * a;
            sum_right_sq += b * b;
            sum_product += a * b;
            count += 1.0;
        }
    }
    if count == 0.0 {
        return 1.0;
    }
    let mean_left = sum_left / count;
    let mean_right = sum_right / count;
    let variance_left = (sum_left_sq / count - mean_left * mean_left).max(0.0);
    let variance_right = (sum_right_sq / count - mean_right * mean_right).max(0.0);
    let covariance = sum_product / count - mean_left * mean_right;
    let numerator = (2.0 * mean_left * mean_right + SSIM_C1) * (2.0 * covariance + SSIM_C2);
    let denominator = (mean_left * mean_left + mean_right * mean_right + SSIM_C1)
        * (variance_left + variance_right + SSIM_C2);
    if denominator == 0.0 {
        return if numerator == 0.0 { 1.0 } else { 0.0 };
    }
    (numerator / denominator).clamp(-1.0, 1.0)
}

/// PSNR over RGB in dB. Returns `None` when the RGB samples are identical.
pub fn psnr_rgb(left: &FrameImage, right: &FrameImage) -> Result<Option<f64>, VerifyError> {
    require_same_size(left, right)?;
    let mut squared_error = 0.0f64;
    let mut samples = 0u64;
    for (a, b) in left
        .rgba()
        .chunks_exact(FrameImage::CHANNELS)
        .zip(right.rgba().chunks_exact(FrameImage::CHANNELS))
    {
        for channel in 0..3 {
            let delta = f64::from(a[channel]) - f64::from(b[channel]);
            squared_error += delta * delta;
            samples += 1;
        }
    }
    if samples == 0 || squared_error == 0.0 {
        return Ok(None);
    }
    let mse = squared_error / samples as f64;
    Ok(Some(10.0 * (255.0f64 * 255.0 / mse).log10()))
}

/// Absolute per-channel difference map.
///
/// RGB stores the absolute difference of the color channels. Alpha stores the
/// largest delta across all four channels, so an unchanged pixel is fully
/// transparent black and any change becomes visible.
pub fn difference_map(left: &FrameImage, right: &FrameImage) -> Result<FrameImage, VerifyError> {
    require_same_size(left, right)?;
    let mut output = FrameImage::new(left.width(), left.height())?;
    for (index, (a, b)) in left
        .rgba()
        .chunks_exact(FrameImage::CHANNELS)
        .zip(right.rgba().chunks_exact(FrameImage::CHANNELS))
        .enumerate()
    {
        let delta = [
            a[0].abs_diff(b[0]),
            a[1].abs_diff(b[1]),
            a[2].abs_diff(b[2]),
            a[3].abs_diff(b[3]),
        ];
        let alpha = delta[0].max(delta[1]).max(delta[2]).max(delta[3]);
        let offset = index * FrameImage::CHANNELS;
        let rgba = output.rgba_mut();
        rgba[offset] = delta[0];
        rgba[offset + 1] = delta[1];
        rgba[offset + 2] = delta[2];
        rgba[offset + 3] = alpha;
    }
    Ok(output)
}

/// Summarize per-pixel differences without materializing a difference image.
pub fn difference_stats(
    left: &FrameImage,
    right: &FrameImage,
) -> Result<DifferenceStats, VerifyError> {
    require_same_size(left, right)?;
    let mut differing_pixels = 0u64;
    let mut max_delta = 0u8;
    let mut sum_delta = 0u64;
    let mut total_pixels = 0u64;
    for (a, b) in left
        .rgba()
        .chunks_exact(FrameImage::CHANNELS)
        .zip(right.rgba().chunks_exact(FrameImage::CHANNELS))
    {
        let mut delta = 0u8;
        for channel in 0..FrameImage::CHANNELS {
            delta = delta.max(a[channel].abs_diff(b[channel]));
        }
        if delta > 0 {
            differing_pixels += 1;
        }
        max_delta = max_delta.max(delta);
        sum_delta += u64::from(delta);
        total_pixels += 1;
    }
    let mean_delta = if total_pixels == 0 {
        0.0
    } else {
        sum_delta as f64 / total_pixels as f64
    };
    let ratio = if total_pixels == 0 {
        0.0
    } else {
        differing_pixels as f64 / total_pixels as f64
    };
    Ok(DifferenceStats {
        differing_pixels,
        max_delta,
        mean_delta,
        ratio,
        total_pixels,
    })
}

/// DCT perceptual hash of the luma plane.
///
/// The frame is box-averaged to 32x32, a 2-D DCT-II is computed, and the
/// 8x8 low-frequency block (excluding DC) is thresholded at its median.
/// The result uses 63 of 64 bits; bit 63 is always zero. Identical frames
/// always produce identical hashes.
pub fn perceptual_hash(image: &FrameImage) -> Result<PerceptualHash, VerifyError> {
    if image.width() == 0 || image.height() == 0 {
        return Err(VerifyError::invalid_argument("cannot hash an empty image"));
    }
    let plane = luma_plane(image);
    let mut reduced = [0.0f64; HASH_SIZE * HASH_SIZE];
    let width = image.width() as usize;
    let height = image.height() as usize;
    for y in 0..HASH_SIZE {
        let y0 = y * height / HASH_SIZE;
        let mut y1 = (y + 1) * height / HASH_SIZE;
        if y1 <= y0 {
            y1 = y0 + 1;
        }
        let y1 = y1.min(height);
        for x in 0..HASH_SIZE {
            let x0 = x * width / HASH_SIZE;
            let mut x1 = (x + 1) * width / HASH_SIZE;
            if x1 <= x0 {
                x1 = x0 + 1;
            }
            let x1 = x1.min(width);
            let mut sum = 0.0f64;
            let mut count = 0u32;
            for row in y0..y1 {
                let base = row * width;
                for column in x0..x1 {
                    sum += plane[base + column];
                    count += 1;
                }
            }
            reduced[y * HASH_SIZE + x] = if count == 0 {
                0.0
            } else {
                sum / f64::from(count)
            };
        }
    }

    let mut cosine = [[0.0f64; HASH_SIZE]; HASH_SIZE];
    for (coordinate, row) in cosine.iter_mut().enumerate() {
        for (frequency, value) in row.iter_mut().enumerate() {
            *value = (((2 * coordinate + 1) as f64) * frequency as f64 * std::f64::consts::PI
                / (2.0 * HASH_SIZE as f64))
                .cos();
        }
    }

    let mut coefficients = [0.0f64; HASH_LOW_FREQ * HASH_LOW_FREQ];
    for u in 0..HASH_LOW_FREQ {
        let cu = if u == 0 { 1.0 / 2.0f64.sqrt() } else { 1.0 };
        for v in 0..HASH_LOW_FREQ {
            let cv = if v == 0 { 1.0 / 2.0f64.sqrt() } else { 1.0 };
            let mut sum = 0.0f64;
            for y in 0..HASH_SIZE {
                let row = y * HASH_SIZE;
                let cy = cosine[y][v];
                for x in 0..HASH_SIZE {
                    sum += reduced[row + x] * cosine[x][u] * cy;
                }
            }
            coefficients[u * HASH_LOW_FREQ + v] = 0.25 * cu * cv * sum;
        }
    }

    let mut values: Vec<f64> = coefficients
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != 0)
        .map(|(_, value)| *value)
        .collect();
    values.sort_by(f64::total_cmp);
    let median = values.get(values.len() / 2).copied().unwrap_or(0.0);

    let mut bits = 0u64;
    let mut bit = 0u32;
    for (index, coefficient) in coefficients.iter().enumerate() {
        if index == 0 {
            continue;
        }
        if *coefficient > median {
            bits |= 1u64 << bit;
        }
        bit += 1;
    }
    Ok(PerceptualHash(bits))
}

/// Compare two frames and return every supported visual metric.
pub fn compare(left: &FrameImage, right: &FrameImage) -> Result<VisualComparison, VerifyError> {
    require_same_size(left, right)?;
    let reference_phash = perceptual_hash(left)?;
    let candidate_phash = perceptual_hash(right)?;
    Ok(VisualComparison {
        reference_phash,
        candidate_phash,
        phash_distance: reference_phash.distance(candidate_phash),
        ssim: ssim_global(left, right)?,
        windowed_ssim: ssim_windowed(left, right, 8)?,
        psnr_db: psnr_rgb(left, right)?,
        difference: difference_stats(left, right)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        compare, difference_map, difference_stats, perceptual_hash, psnr_rgb, ssim_global,
        ssim_windowed,
    };
    use crate::error::VerifyError;
    use crate::frame::test_support::{checkerboard, ramp};
    use crate::frame::FrameImage;

    #[test]
    fn identical_frames_score_perfectly() {
        let image = ramp(32, 24);
        assert_eq!(ssim_global(&image, &image).unwrap(), 1.0);
        assert_eq!(ssim_windowed(&image, &image, 8).unwrap(), 1.0);
        assert_eq!(psnr_rgb(&image, &image).unwrap(), None);
        assert_eq!(difference_stats(&image, &image).unwrap().differing_pixels, 0);
        assert_eq!(perceptual_hash(&image).unwrap(), perceptual_hash(&image).unwrap());
    }

    #[test]
    fn different_patterns_score_lower() {
        let left = ramp(32, 32);
        let right = checkerboard(32, 32, 4);
        let ssim = ssim_global(&left, &right).unwrap();
        assert!(ssim < 0.99, "expected a visible difference, got {ssim}");
        assert!(ssim >= -1.0);
        let windowed = ssim_windowed(&left, &right, 8).unwrap();
        assert!(windowed < 0.99);
        let psnr = psnr_rgb(&left, &right).unwrap().expect("finite PSNR");
        assert!(psnr > 0.0 && psnr < 60.0);
        let stats = difference_stats(&left, &right).unwrap();
        assert_eq!(stats.total_pixels, 32 * 32);
        assert!(stats.differing_pixels > 0 && stats.differing_pixels <= stats.total_pixels);
        assert_eq!(stats.max_delta, 255);
        assert!(stats.ratio > 0.9 && stats.ratio <= 1.0);
        let distance = perceptual_hash(&left)
            .unwrap()
            .distance(perceptual_hash(&right).unwrap());
        assert!(distance > 0);
    }

    #[test]
    fn hash_is_repeatable_for_identical_pixels() {
        let image = checkerboard(40, 30, 5);
        let first = perceptual_hash(&image).unwrap();
        let second = perceptual_hash(&image).unwrap();
        assert_eq!(first, second);
        let other = ramp(40, 30);
        assert!(first.distance(perceptual_hash(&other).unwrap()) > 0);
    }

    #[test]
    fn difference_map_marks_changed_channels() {
        let mut left = FrameImage::filled(2, 1, [0, 0, 0, 255]).unwrap();
        let mut right = FrameImage::filled(2, 1, [0, 0, 0, 255]).unwrap();
        right.set_pixel(1, 0, [10, 0, 0, 255]).unwrap();
        let map = difference_map(&left, &right).unwrap();
        assert_eq!(map.pixel(0, 0), Some([0, 0, 0, 0]));
        assert_eq!(map.pixel(1, 0), Some([10, 0, 0, 10]));
        left.set_pixel(0, 0, [0, 0, 0, 0]).unwrap();
        assert_eq!(difference_stats(&left, &right).unwrap().max_delta, 255);
    }

    #[test]
    fn comparisons_reject_mismatched_sizes() {
        let left = FrameImage::new(2, 2).unwrap();
        let right = FrameImage::new(2, 3).unwrap();
        assert!(matches!(
            ssim_global(&left, &right),
            Err(VerifyError::DimensionMismatch { .. })
        ));
        assert!(ssim_windowed(&left, &left, 0).is_err());
    }

    #[test]
    fn comparison_bundle_reports_every_metric() {
        let left = ramp(16, 16);
        let right = checkerboard(16, 16, 4);
        let comparison = compare(&left, &right).unwrap();
        assert!(comparison.ssim < 1.0);
        assert!(comparison.psnr_db.is_some());
        assert!(comparison.phash_distance > 0);
        assert_eq!(comparison.difference.total_pixels, 256);
    }
}