//! CPU depth-buffered triangle rasterization.
//!
//! Vertices arrive in clip space after the camera transform. The rasterizer
//! clips triangles against the near and far planes, rejects triangles outside
//! the frame, culls back faces, applies perspective-correct interpolation, and
//! resolves the depth test with a strict `depth < stored` comparison. Equal
//! depths keep the fragment drawn first, so scene traversal order is the
//! deterministic tie-breaker.

use ninocut_core::{Color, Vec2, Vec3};

use crate::math::Vec3Ext;
use crate::model::AlphaMode;
use crate::render::CullMode;
use crate::render::error::{RenderError, RenderErrorCode};

/// Upper bound on a single render target, to turn absurd requests into a typed
/// error instead of an allocation failure.
pub const MAX_FRAME_PIXELS: usize = 67_108_864;

/// Linear premultiplied RGBA color and depth buffer.
#[derive(Debug, Clone)]
pub struct Framebuffer {
    width: usize,
    height: usize,
    color: Vec<[f32; 4]>,
    depth: Vec<f32>,
}

impl Framebuffer {
    pub fn new(width: u32, height: u32, background: Color) -> Result<Self, RenderError> {
        let width_usize = usize::try_from(width).map_err(|_| {
            RenderError::new(
                RenderErrorCode::InvalidDimensions,
                "frame width does not fit this platform",
            )
        })?;
        let height_usize = usize::try_from(height).map_err(|_| {
            RenderError::new(
                RenderErrorCode::InvalidDimensions,
                "frame height does not fit this platform",
            )
        })?;
        if width == 0 || height == 0 {
            return Err(RenderError::new(
                RenderErrorCode::InvalidDimensions,
                "frame dimensions must be positive",
            ));
        }
        let pixel_count = width_usize
            .checked_mul(height_usize)
            .filter(|count| *count <= MAX_FRAME_PIXELS)
            .ok_or_else(|| {
                RenderError::new(
                    RenderErrorCode::InvalidDimensions,
                    format!(
                        "frame {width}x{height} exceeds the {MAX_FRAME_PIXELS}-pixel CPU renderer limit"
                    ),
                )
            })?;
        let alpha = background.a.clamp(0.0, 1.0);
        let premultiplied = [
            background.r * alpha,
            background.g * alpha,
            background.b * alpha,
            alpha,
        ];
        Ok(Self {
            width: width_usize,
            height: height_usize,
            color: vec![premultiplied; pixel_count],
            depth: vec![1.0; pixel_count],
        })
    }

    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// Convert to the shared frame type, un-premultiplying and encoding sRGB.
    pub fn into_frame(self) -> Result<ninocut_render::Frame, RenderError> {
        let mut pixels = Vec::with_capacity(self.color.len() * 4);
        for color in &self.color {
            let alpha = color[3].clamp(0.0, 1.0);
            let straight = if alpha > 0.0 {
                Color::new(
                    color[0] / alpha,
                    color[1] / alpha,
                    color[2] / alpha,
                    alpha,
                )
            } else {
                Color::new(0.0, 0.0, 0.0, 0.0)
            };
            pixels.extend_from_slice(&straight.to_srgba8());
        }
        let width = u32::try_from(self.width).map_err(|_| {
            RenderError::new(RenderErrorCode::FrameBuffer, "frame width is out of range")
        })?;
        let height = u32::try_from(self.height).map_err(|_| {
            RenderError::new(RenderErrorCode::FrameBuffer, "frame height is out of range")
        })?;
        Ok(ninocut_render::Frame::from_rgba8(width, height, pixels)?)
    }
}

/// A vertex after clipping and projection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterVertex {
    /// Pixel coordinate, origin at the top-left corner.
    pub x: f32,
    /// Pixel coordinate, origin at the top-left corner.
    pub y: f32,
    /// Depth in `[0, 1]`; smaller is nearer.
    pub depth: f32,
    /// Reciprocal clip-space `w`, used for perspective-correct interpolation.
    pub inv_w: f32,
    pub world: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    /// Perspective-correct UV set requested by the normal map, when present.
    pub uv_normal: Vec2,
}

/// Interpolated fragment attributes handed to the shading callback.
#[derive(Debug, Clone, Copy)]
pub struct Fragment {
    pub world: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    /// Perspective-correct UV set requested by the normal map, when present.
    pub uv_normal: Vec2,
}

/// Result of attempting to rasterize one triangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterOutcome {
    Drawn { pixels: usize },
    Culled,
    Degenerate,
}

/// Rasterize a projected triangle and shade covered pixel centers.
///
/// `alpha_mode` and `cutoff` come from the material. Blended fragments test the
/// depth buffer but do not write it, so opaque geometry drawn later still wins.
pub fn rasterize(
    framebuffer: &mut Framebuffer,
    vertices: [RasterVertex; 3],
    cull: CullMode,
    alpha_mode: AlphaMode,
    cutoff: f32,
    mut shade: impl FnMut(Fragment) -> Color,
) -> RasterOutcome {
    let [v0, v1, v2] = vertices;
    if ![v0, v1, v2]
        .iter()
        .all(|vertex| vertex.x.is_finite() && vertex.y.is_finite() && vertex.depth.is_finite())
    {
        return RasterOutcome::Degenerate;
    }

    let mut area = edge(v0, v1, v2.x, v2.y);
    if !area.is_finite() || area.abs() < 1.0e-7 {
        return RasterOutcome::Degenerate;
    }

    // With a y-down viewport, a front-facing (counter-clockwise in NDC)
    // triangle has a negative signed area.
    let back_facing = area > 0.0;
    if back_facing && cull == CullMode::Back {
        return RasterOutcome::Culled;
    }
    // Flip edge values so the inside of the triangle is always positive.
    let orientation = if area < 0.0 { -1.0 } else { 1.0 };
    area = area.abs();

    let min_x = v0.x.min(v1.x).min(v2.x).floor().max(0.0);
    let max_x = v0.x.max(v1.x).max(v2.x).ceil().min((framebuffer.width - 1) as f32);
    let min_y = v0.y.min(v1.y).min(v2.y).floor().max(0.0);
    let max_y = v0.y.max(v1.y).max(v2.y).ceil().min((framebuffer.height - 1) as f32);
    if min_x > max_x || min_y > max_y {
        return RasterOutcome::Culled;
    }
    let x_start = min_x as usize;
    let x_end = max_x as usize;
    let y_start = min_y as usize;
    let y_end = max_y as usize;

    let inverse_area = area.recip();
    let mut written = 0usize;

    for y in y_start..=y_end {
        let sample_y = y as f32 + 0.5;
        for x in x_start..=x_end {
            let sample_x = x as f32 + 0.5;
            let mut w0 = edge(v1, v2, sample_x, sample_y) * orientation;
            let mut w1 = edge(v2, v0, sample_x, sample_y) * orientation;
            let mut w2 = edge(v0, v1, sample_x, sample_y) * orientation;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            w0 *= inverse_area;
            w1 *= inverse_area;
            w2 *= inverse_area;

            let depth = w0 * v0.depth + w1 * v1.depth + w2 * v2.depth;
            if !depth.is_finite() || depth < 0.0 || depth > 1.0 {
                continue;
            }
            let index = y * framebuffer.width + x;
            if depth >= framebuffer.depth[index] {
                continue;
            }

            // Perspective-correct attribute interpolation.
            let i0 = w0 * v0.inv_w;
            let i1 = w1 * v1.inv_w;
            let i2 = w2 * v2.inv_w;
            let sum = i0 + i1 + i2;
            if !sum.is_finite() || sum.abs() <= f32::EPSILON {
                continue;
            }
            let a0 = i0 / sum;
            let a1 = i1 / sum;
            let a2 = i2 / sum;
            let mut normal = Vec3::new(
                a0 * v0.normal.x + a1 * v1.normal.x + a2 * v2.normal.x,
                a0 * v0.normal.y + a1 * v1.normal.y + a2 * v2.normal.y,
                a0 * v0.normal.z + a1 * v1.normal.z + a2 * v2.normal.z,
            );
            if back_facing {
                normal = normal.scale(-1.0);
            }
            let fragment = Fragment {
                world: Vec3::new(
                    a0 * v0.world.x + a1 * v1.world.x + a2 * v2.world.x,
                    a0 * v0.world.y + a1 * v1.world.y + a2 * v2.world.y,
                    a0 * v0.world.z + a1 * v1.world.z + a2 * v2.world.z,
                ),
                normal,
                uv: Vec2::new(
                    a0 * v0.uv.x + a1 * v1.uv.x + a2 * v2.uv.x,
                    a0 * v0.uv.y + a1 * v1.uv.y + a2 * v2.uv.y,
                ),
                uv_normal: Vec2::new(
                    a0 * v0.uv_normal.x + a1 * v1.uv_normal.x + a2 * v2.uv_normal.x,
                    a0 * v0.uv_normal.y + a1 * v1.uv_normal.y + a2 * v2.uv_normal.y,
                ),
            };

            let shaded = shade(fragment);
            let mut alpha = shaded.a.clamp(0.0, 1.0);
            let mut source = shaded;
            match alpha_mode {
                AlphaMode::Opaque => {
                    alpha = 1.0;
                    source.a = 1.0;
                }
                AlphaMode::Mask => {
                    if alpha < cutoff {
                        continue;
                    }
                    alpha = 1.0;
                    source.a = 1.0;
                }
                AlphaMode::Blend => {
                    if alpha <= 0.0 {
                        continue;
                    }
                }
            }

            if alpha_mode == AlphaMode::Blend {
                let inverse = 1.0 - alpha;
                let destination = &mut framebuffer.color[index];
                destination[0] = source.r * alpha + destination[0] * inverse;
                destination[1] = source.g * alpha + destination[1] * inverse;
                destination[2] = source.b * alpha + destination[2] * inverse;
                destination[3] = alpha + destination[3] * inverse;
            } else {
                framebuffer.color[index] = [source.r, source.g, source.b, 1.0];
                framebuffer.depth[index] = depth;
            }
            written += 1;
        }
    }

    if written == 0 {
        RasterOutcome::Culled
    } else {
        RasterOutcome::Drawn { pixels: written }
    }
}

/// Twice the signed area of `(a, b, p)`; positive when `p` lies to the right of
/// the directed edge in a y-down coordinate system.
fn edge(a: RasterVertex, b: RasterVertex, px: f32, py: f32) -> f32 {
    (b.x - a.x) * (py - a.y) - (b.y - a.y) * (px - a.x)
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, Vec2, Vec3};

    use super::{RasterVertex, RasterOutcome, Framebuffer, rasterize};
    use crate::model::AlphaMode;
    use crate::render::CullMode;

    fn vertex(x: f32, y: f32, depth: f32) -> RasterVertex {
        RasterVertex {
            x,
            y,
            depth,
            inv_w: 1.0,
            world: Vec3::ZERO,
            normal: Vec3::new(0.0, 0.0, 1.0),
            uv: Vec2::ZERO,
            uv_normal: Vec2::ZERO,
        }
    }

    #[test]
    fn fills_the_expected_pixels() {
        let mut framebuffer =
            Framebuffer::new(4, 4, Color::BLACK).expect("framebuffer");
        let outcome = rasterize(
            &mut framebuffer,
            [vertex(0.0, 0.0, 0.5), vertex(0.0, 4.0, 0.5), vertex(4.0, 0.0, 0.5)],
            CullMode::Back,
            AlphaMode::Opaque,
            0.5,
            |_| Color::WHITE,
        );
        assert!(matches!(outcome, RasterOutcome::Drawn { .. }));
        let frame = framebuffer.into_frame().expect("frame");
        // Interior pixel of the lower-left triangle.
        assert_eq!(frame.pixel(1, 1), Some([255, 255, 255, 255]));
        // Outside the triangle.
        assert_eq!(frame.pixel(3, 3), Some([0, 0, 0, 255]));
    }

    #[test]
    fn depth_test_keeps_the_near_fragment() {
        let mut framebuffer = Framebuffer::new(4, 4, Color::BLACK).expect("framebuffer");
        let _ = rasterize(
            &mut framebuffer,
            [vertex(0.0, 0.0, 0.2), vertex(0.0, 4.0, 0.2), vertex(4.0, 0.0, 0.2)],
            CullMode::None,
            AlphaMode::Opaque,
            0.5,
            |_| Color::WHITE,
        );
        let _ = rasterize(
            &mut framebuffer,
            [vertex(0.0, 0.0, 0.5), vertex(0.0, 4.0, 0.5), vertex(4.0, 0.0, 0.5)],
            CullMode::None,
            AlphaMode::Opaque,
            0.5,
            |_| Color::BLACK,
        );
        let frame = framebuffer.into_frame().expect("frame");
        assert_eq!(frame.pixel(1, 1), Some([255, 255, 255, 255]));
    }

    #[test]
    fn interpolates_attributes_perspective_correctly() {
        let mut framebuffer = Framebuffer::new(4, 4, Color::BLACK).expect("framebuffer");
        let a = RasterVertex {
            inv_w: 1.0,
            uv: Vec2::new(0.0, 0.0),
            ..vertex(0.0, 0.0, 0.5)
        };
        let c = RasterVertex {
            inv_w: 0.05,
            uv: Vec2::new(0.0, 0.0),
            ..vertex(0.0, 4.0, 0.5)
        };
        let b = RasterVertex {
            inv_w: 1.0,
            uv: Vec2::new(1.0, 0.0),
            ..vertex(4.0, 0.0, 0.5)
        };
        let mut first_uv = None;
        let outcome = rasterize(
            &mut framebuffer,
            [a, c, b],
            CullMode::Back,
            AlphaMode::Opaque,
            0.5,
            |fragment| {
                if first_uv.is_none() {
                    first_uv = Some(fragment.uv.x);
                }
                Color::WHITE
            },
        );
        assert!(matches!(outcome, RasterOutcome::Drawn { .. }));
        let uv = first_uv.expect("a fragment was shaded");
        // Affine interpolation would give 0.125 here; perspective-correct
        // weights account for the smaller inv_w at the top vertex.
        assert!((uv - 0.1418).abs() < 1.0e-3, "got {uv}");
    }

    #[test]
    fn equal_depths_keep_the_first_fragment() {
        let mut framebuffer = Framebuffer::new(4, 4, Color::BLACK).expect("framebuffer");
        let triangle = |depth: f32| {
            [
                vertex(0.0, 0.0, depth),
                vertex(0.0, 4.0, depth),
                vertex(4.0, 0.0, depth),
            ]
        };
        let _ = rasterize(
            &mut framebuffer,
            triangle(0.5),
            CullMode::Back,
            AlphaMode::Opaque,
            0.5,
            |_| Color::WHITE,
        );
        let _ = rasterize(
            &mut framebuffer,
            triangle(0.5),
            CullMode::Back,
            AlphaMode::Opaque,
            0.5,
            |_| Color::BLACK,
        );
        let frame = framebuffer.into_frame().expect("frame");
        assert_eq!(frame.pixel(1, 1), Some([255, 255, 255, 255]));
    }

    #[test]
    fn back_faces_are_culled() {
        let mut framebuffer = Framebuffer::new(4, 4, Color::BLACK).expect("framebuffer");
        let outcome = rasterize(
            &mut framebuffer,
            [vertex(0.0, 0.0, 0.5), vertex(4.0, 0.0, 0.5), vertex(0.0, 4.0, 0.5)],
            CullMode::Back,
            AlphaMode::Opaque,
            0.5,
            |_| Color::WHITE,
        );
        assert_eq!(outcome, RasterOutcome::Culled);
        let frame = framebuffer.into_frame().expect("frame");
        assert_eq!(frame.pixel(1, 1), Some([0, 0, 0, 255]));
    }
}