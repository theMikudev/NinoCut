//! Linear premultiplied floating-point frames for temporal accumulation.

use ninocut_core::Color;

use crate::{Frame, RenderError, RenderResult};

/// Convert a straight-alpha linear working pixel into premultiplied linear form.
///
/// Non-finite channels become zero and all channels are clamped to `0..=1`
/// (matching the sRGB output pass of both renderers) before RGB is multiplied
/// by alpha.
#[must_use]
pub fn premultiply_linear_pixel(pixel: [f32; 4]) -> [f32; 4] {
    let alpha = sanitize(pixel[3]);
    [
        sanitize(pixel[0]) * alpha,
        sanitize(pixel[1]) * alpha,
        sanitize(pixel[2]) * alpha,
        alpha,
    ]
}

/// A linear-light premultiplied RGBA float frame used for temporal accumulation.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearFrame {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

impl LinearFrame {
    /// Build a linear premultiplied frame from pixels in row-major order.
    pub fn from_premultiplied(
        width: u32,
        height: u32,
        pixels: Vec<[f32; 4]>,
    ) -> RenderResult<Self> {
        if width == 0 || height == 0 {
            return Err(RenderError::invalid("frame dimensions must be positive"));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .ok_or_else(|| RenderError::invalid("frame dimensions are too large"))?;
        if pixels.len() != expected {
            return Err(RenderError::invalid(format!(
                "expected {expected} premultiplied linear pixels, got {}",
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[[f32; 4]] {
        &self.pixels
    }

    /// Unpremultiply, clamp, and sRGB-encode into the RGBA8 interchange frame.
    pub fn to_srgb_frame(&self) -> RenderResult<Frame> {
        let mut frame = Frame::new(self.width, self.height)?;
        for (destination, pixel) in frame.pixels_mut().chunks_exact_mut(4).zip(&self.pixels) {
            let alpha = sanitize(pixel[3]);
            let color = if alpha <= 0.0 {
                Color::TRANSPARENT
            } else {
                Color::new(
                    sanitize(pixel[0] / alpha),
                    sanitize(pixel[1] / alpha),
                    sanitize(pixel[2] / alpha),
                    alpha,
                )
            };
            destination.copy_from_slice(&color.to_srgba8());
        }
        Ok(frame)
    }
}

fn sanitize(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::Color;

    use super::{premultiply_linear_pixel, LinearFrame};

    #[test]
    fn premultiplied_pixels_clamp_and_multiply_by_alpha() {
        assert_eq!(
            premultiply_linear_pixel([2.0, -1.0, 0.5, 0.5]),
            [0.5, 0.0, 0.25, 0.5]
        );
        assert_eq!(
            premultiply_linear_pixel([f32::NAN, f32::INFINITY, 1.0, 1.0]),
            [0.0, 0.0, 1.0, 1.0]
        );
    }

    #[test]
    fn srgb_encoding_unpremultiplies_and_matches_color_conversion() {
        let frame = LinearFrame::from_premultiplied(
            3,
            1,
            vec![[1.0, 0.0, 0.0, 1.0], [0.5, 0.0, 0.0, 0.5], [0.0, 0.0, 0.0, 0.0]],
        )
        .unwrap();
        let encoded = frame.to_srgb_frame().unwrap();
        assert_eq!(encoded.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(
            encoded.pixel(1, 0),
            Some(Color::new(1.0, 0.0, 0.0, 0.5).to_srgba8())
        );
        assert_eq!(encoded.pixel(2, 0), Some([0, 0, 0, 0]));
    }

    #[test]
    fn invalid_linear_frames_are_rejected() {
        assert!(LinearFrame::from_premultiplied(0, 1, Vec::new()).is_err());
        assert!(LinearFrame::from_premultiplied(2, 1, vec![[0.0; 4]]).is_err());
    }
}
