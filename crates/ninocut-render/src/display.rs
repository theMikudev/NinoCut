//! Backend-independent display list consumed by CPU and GPU renderers.
//!
//! # Painting semantics
//!
//! Both backends share the same geometric rules:
//!
//! * Pixels are sampled at their centers: a target pixel `(x, y)` is covered
//!   by the layer-local point `inverse(x + 0.5, y + 0.5)`.
//! * Filled rounded rectangles and ellipses use analytic coverage
//!   `clamp(0.5 - d, 0, 1)`, where `d` is the local signed distance of the
//!   shape (negative inside). Ellipse distance uses the first-order implicit
//!   approximation `f / |grad f|` with
//!   `f = (x / rx)^2 + (y / ry)^2 - 1`, which is exact for circles and a
//!   documented approximation for high eccentricities.
//! * Coverage is evaluated in local space, so scaling a layer scales the
//!   antialiased edge width with it (the same rule rounded rectangles already
//!   used). Coverage is positive within 0.5 local units outside geometry
//!   bounds; CPU/GPU pixel loops and bounded effect supports include that
//!   fringe (and bounded-effect tail columns never sample it).
//! * Strokes are **inside** strokes, matching the CSS border model: the painted
//!   band lies between the shape outline and the outline inset by `width`, so
//!   a stroke never extends beyond `bounds`. Coverage is
//!   `coverage(d) - coverage(d + width)`; the inner outline is approximated by
//!   offsetting the signed distance, which is exact on straight edges and for
//!   circles where the corner radius is at least the stroke width.
//! * Gradient layers fill a rounded-rect or ellipse shape with the same
//!   analytic coverage, so rounded corners and ellipses are antialiased
//!   identically to solid fills. Stops are resolved once per layer and sampled
//!   in premultiplied linear colour space; geometry is documented on
//!   [`GradientGeometry`].
//! * Vector path layers use flattened polylines: fill coverage is analytic
//!   signed-distance coverage relative to the nearest edge with the requested
//!   fill rule, and strokes are centered round-cap/round-join distance bands.
//! * Masks multiply a layer's composed alpha in target space using each
//!   mask's stored shape-to-target affine, before effects run. A layer with
//!   masks always paints through an offscreen buffer.
//! * Track mattes multiply a layer's composed alpha in target space by a
//!   coverage map derived from the matte layers rendered standalone on a
//!   transparent buffer in the same target coordinates. Coverage is applied
//!   after masks and before effects: alpha uses the matte pixel alpha, luma
//!   uses `clamp(0.2126*r + 0.7152*g + 0.0722*b, 0, 1) * alpha` in linear
//!   straight-alpha working space, and inverted variants use `1 - coverage`.
//!   A layer with a matte always paints through an offscreen buffer.
//! * Effects are evaluated on a node's composed content through a
//!   region-bounded offscreen buffer derived from target-space content bounds
//!   expanded by each effect's kernel reach and clipped to the render target,
//!   preserving the target-sized result including clamped box-blur tails at
//!   the right/bottom target edges. Groups with nested effects fall back to a
//!   target-sized buffer. See [`LayerEffect`] for the deterministic kernels
//!   and region rules.

use std::sync::Arc;

use ninocut_core::{BlendMode, Color, NodeId, Rect, Transform, Vec2};

use crate::Frame;

/// Column-vector 2D affine transform:
/// `x' = m11*x + m21*y + tx`, `y' = m12*x + m22*y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Affine {
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    #[must_use]
    pub fn from_transform(bounds: Rect, transform: Transform) -> Self {
        let radians = transform.rotation.z.to_radians();
        let (sin, cos) = radians.sin_cos();
        let m11 = cos * transform.scale.x;
        let m12 = sin * transform.scale.x;
        let m21 = -sin * transform.scale.y;
        let m22 = cos * transform.scale.y;
        let anchor_x = bounds.x + transform.anchor.x * bounds.width;
        let anchor_y = bounds.y + transform.anchor.y * bounds.height;
        Self {
            m11,
            m12,
            m21,
            m22,
            tx: bounds.x + transform.position.x - (m11 * anchor_x + m21 * anchor_y),
            ty: bounds.y + transform.position.y - (m12 * anchor_x + m22 * anchor_y),
        }
    }

    #[must_use]
    pub fn compose(self, child: Self) -> Self {
        Self {
            m11: self.m11 * child.m11 + self.m21 * child.m12,
            m12: self.m12 * child.m11 + self.m22 * child.m12,
            m21: self.m11 * child.m21 + self.m21 * child.m22,
            m22: self.m12 * child.m21 + self.m22 * child.m22,
            tx: self.m11 * child.tx + self.m21 * child.ty + self.tx,
            ty: self.m12 * child.tx + self.m22 * child.ty + self.ty,
        }
    }

    #[must_use]
    pub fn transform_point(self, point: Vec2) -> Vec2 {
        Vec2::new(
            self.m11 * point.x + self.m21 * point.y + self.tx,
            self.m12 * point.x + self.m22 * point.y + self.ty,
        )
    }

    #[must_use]
    pub fn transform_rect(self, rect: Rect) -> Rect {
        let corners = [
            self.transform_point(Vec2::new(rect.left(), rect.top())),
            self.transform_point(Vec2::new(rect.right(), rect.top())),
            self.transform_point(Vec2::new(rect.right(), rect.bottom())),
            self.transform_point(Vec2::new(rect.left(), rect.bottom())),
        ];
        let mut left = corners[0].x;
        let mut right = corners[0].x;
        let mut top = corners[0].y;
        let mut bottom = corners[0].y;
        for corner in &corners[1..] {
            left = left.min(corner.x);
            right = right.max(corner.x);
            top = top.min(corner.y);
            bottom = bottom.max(corner.y);
        }
        Rect::new(left, top, right - left, bottom - top)
    }

    #[must_use]
    pub fn inverse(self) -> Option<Self> {
        let determinant = self.m11 * self.m22 - self.m21 * self.m12;
        if determinant.abs() < 1.0e-9 {
            return None;
        }
        let m11 = self.m22 / determinant;
        let m12 = -self.m12 / determinant;
        let m21 = -self.m21 / determinant;
        let m22 = self.m11 / determinant;
        Some(Self {
            m11,
            m12,
            m21,
            m22,
            tx: -(m11 * self.tx + m21 * self.ty),
            ty: -(m12 * self.tx + m22 * self.ty),
        })
    }
}

/// Rounded-corner radii, in local pixels, in CSS order.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CornerRadii {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_right: f32,
    pub bottom_left: f32,
}

impl CornerRadii {
    #[must_use]
    pub const fn uniform(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.top_left == 0.0
            && self.top_right == 0.0
            && self.bottom_right == 0.0
            && self.bottom_left == 0.0
    }
}

/// Rounded-rectangle clip evaluated in layer-local coordinates.
///
/// Both renderers clip painted image content to this shape in the same local
/// space used for image sampling, so the clip follows the layer's full affine
/// (including rotation and scale) instead of an axis-aligned target-space
/// approximation. All-zero corner radii form an exact plain rectangle clip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundedRectClip {
    pub bounds: Rect,
    pub corner_radii: CornerRadii,
}

/// Shape outline used by a stroke layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StrokeShape {
    /// Rounded rectangle inscribed in the layer bounds.
    RoundedRect { radius: f32 },
    /// Ellipse inscribed in the layer bounds.
    Ellipse,
}

/// One color stop of a gradient paint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// Stop color in linear working space (straight alpha).
    pub color: Color,
    /// Position along the gradient in `0..=1`, or `None` for CSS auto
    /// distribution. [`Gradient::resolved_stops`] fills every missing position.
    pub position: Option<f32>,
}

/// Shape of a radial gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadialShape {
    /// Equal horizontal and vertical radius.
    Circle,
    /// Radius follows the bounds aspect ratio.
    Ellipse,
}

/// Geometry of a gradient inside a layer's `bounds`.
///
/// Both mappings follow the CSS Images 3 defaults for the supported subset:
///
/// * Linear gradients use the CSS angle convention: `0deg` points to the top
///   and `90deg` to the right. The gradient line passes through the bounds
///   center and has length `|w sin a| + |h cos a|`, so the first stop lies on
///   the corner side furthest against the direction and the last stop on the
///   corner side furthest along it.
/// * Radial gradients use `farthest-corner` sizing because the parsed style
///   has no explicit size. A circle's radius is the distance from `center` to
///   the farthest bounds corner; an ellipse keeps the bounds aspect ratio and
///   passes through that corner. `center` is in layer-local pixels relative to
///   the top-left of `bounds`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientGeometry {
    /// CSS linear gradient.
    Linear {
        /// Angle in degrees, 0 = to top, 90 = to right.
        angle_deg: f32,
    },
    /// CSS radial gradient sized to the farthest corner.
    Radial {
        /// Circle or ellipse.
        shape: RadialShape,
        /// Center in layer-local pixels, relative to `bounds.x` / `bounds.y`.
        center: Vec2,
    },
}

/// Outline a gradient layer is clipped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GradientShape {
    /// Rounded rectangle using [`Gradient::radius`].
    #[default]
    RoundedRect,
    /// Ellipse inscribed in the layer bounds.
    Ellipse,
}

/// A gradient paint that fills a rounded rectangle or ellipse.
///
/// Stops are interpolated in premultiplied linear color space: each stop color
/// is multiplied by its alpha, the four channels are interpolated linearly, and
/// the result is un-premultiplied for compositing. This keeps a fade to
/// `transparent` from darkening the visible color. Sampling is clamped to the
/// first and last stop outside the gradient line.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    /// Gradient line or radial mapping.
    pub geometry: GradientGeometry,
    /// Color stops in source order.
    pub stops: Vec<GradientStop>,
    /// Rounded-rect clip radius in local pixels; ignored for ellipse shape.
    pub radius: f32,
    /// Shape coverage applied to the gradient.
    pub shape: GradientShape,
}

impl Gradient {
    /// Create a square-cornered gradient.
    #[must_use]
    pub fn new(geometry: GradientGeometry, stops: Vec<GradientStop>) -> Self {
        Self {
            geometry,
            stops,
            radius: 0.0,
            shape: GradientShape::RoundedRect,
        }
    }

    /// Set the rounded-rect clip radius.
    #[must_use]
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Set the outline (rounded rectangle or ellipse).
    #[must_use]
    pub fn with_shape(mut self, shape: GradientShape) -> Self {
        self.shape = shape;
        self
    }

    /// Resolve CSS auto stop positions.
    ///
    /// The first and last unspecified positions become `0` and `1`. Runs of
    /// unspecified stops between two positioned stops are distributed evenly;
    /// specified positions are clamped to be non-decreasing and inside
    /// `0..=1`. Returns stops in source order with every position set.
    #[must_use]
    pub fn resolved_stops(&self) -> Vec<GradientStop> {
        resolve_gradient_stops(&self.stops)
    }

    /// Sample the gradient at a layer-local point inside `bounds`.
    ///
    /// Convenience wrapper for tests and inspection; renderers resolve the
    /// stops once and call [`sample_gradient_stops`] directly.
    #[must_use]
    pub fn sample(&self, bounds: Rect, x: f32, y: f32) -> Color {
        let stops = self.resolved_stops();
        sample_gradient_stops(&stops, self.geometry.parameter_at(bounds, x, y))
    }
}

/// Resolve CSS auto stop positions; see [`Gradient::resolved_stops`].
#[must_use]
pub fn resolve_gradient_stops(stops: &[GradientStop]) -> Vec<GradientStop> {
    let count = stops.len();
    if count == 0 {
        return Vec::new();
    }
    let mut positions: Vec<Option<f32>> = stops
        .iter()
        .map(|stop| {
            stop.position
                .filter(|position| position.is_finite())
                .map(|position| position.clamp(0.0, 1.0))
        })
        .collect();
    if positions[0].is_none() {
        positions[0] = Some(0.0);
    }
    if positions[count - 1].is_none() {
        positions[count - 1] = Some(1.0);
    }
    let mut index = 1;
    while index + 1 < count {
        if positions[index].is_some() {
            index += 1;
            continue;
        }
        let start = index;
        while index + 1 < count && positions[index].is_none() {
            index += 1;
        }
        let end = index;
        let before = positions[start - 1].unwrap_or(0.0);
        let after = positions[end].unwrap_or(1.0);
        let steps = (end - start + 1) as f32;
        for (offset, slot) in (start..end).enumerate() {
            positions[slot] = Some(before + (after - before) * ((offset + 1) as f32 / steps));
        }
    }
    let mut previous = 0.0f32;
    for position in positions.iter_mut() {
        if let Some(value) = *position {
            let clamped = value.clamp(0.0, 1.0).max(previous);
            *position = Some(clamped);
            previous = clamped;
        }
    }
    stops
        .iter()
        .zip(positions)
        .map(|(stop, position)| GradientStop {
            color: stop.color,
            position,
        })
        .collect()
}

/// Sample resolved gradient stops at `t` in `0..=1`.
///
/// Interpolation is premultiplied and linear in the working color space. A
/// degenerate segment (two stops at the same position) paints the later stop.
#[must_use]
pub fn sample_gradient_stops(stops: &[GradientStop], t: f32) -> Color {
    let Some(first) = stops.first() else {
        return Color::TRANSPARENT;
    };
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    if stops.len() == 1 {
        return sanitize_gradient_color(first.color);
    }
    let first_position = first.position.unwrap_or(0.0).clamp(0.0, 1.0);
    if t <= first_position {
        return sanitize_gradient_color(first.color);
    }
    for pair in stops.windows(2) {
        let [left, right] = pair else {
            continue;
        };
        let left_position = left.position.unwrap_or(0.0).clamp(0.0, 1.0);
        let right_position = right.position.unwrap_or(1.0).clamp(0.0, 1.0);
        if t > right_position {
            continue;
        }
        if right_position - left_position <= 1.0e-6 {
            return sanitize_gradient_color(right.color);
        }
        let local = ((t - left_position) / (right_position - left_position)).clamp(0.0, 1.0);
        return lerp_premultiplied(left.color, right.color, local);
    }
    stops
        .last()
        .map_or(Color::TRANSPARENT, |stop| sanitize_gradient_color(stop.color))
}

impl GradientGeometry {
    /// Map a layer-local point to the gradient parameter `t` in `0..=1`.
    ///
    /// Points outside the gradient line are clamped when sampling. Non-finite
    /// geometry or degenerate bounds return `0`.
    #[must_use]
    pub fn parameter_at(self, bounds: Rect, x: f32, y: f32) -> f32 {
        if !rect_is_finite(bounds) || !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        match self {
            Self::Linear { angle_deg } => {
                if !angle_deg.is_finite() {
                    return 0.0;
                }
                let radians = angle_deg.to_radians();
                let (sin, cos) = radians.sin_cos();
                let direction_x = sin;
                let direction_y = -cos;
                let length =
                    bounds.width.abs() * sin.abs() + bounds.height.abs() * cos.abs();
                if !(length > 1.0e-6) {
                    return 0.0;
                }
                let center_x = bounds.x + bounds.width * 0.5;
                let center_y = bounds.y + bounds.height * 0.5;
                let projection =
                    (x - center_x) * direction_x + (y - center_y) * direction_y;
                let parameter = 0.5 + projection / length;
                if parameter.is_finite() {
                    parameter.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            Self::Radial { shape, center } => {
                if !center.x.is_finite() || !center.y.is_finite() {
                    return 0.0;
                }
                let center_x = bounds.x + center.x;
                let center_y = bounds.y + center.y;
                let (radius_x, radius_y) = radial_radii(shape, bounds, center_x, center_y);
                if !(radius_x > 1.0e-6) || !(radius_y > 1.0e-6) {
                    return 0.0;
                }
                let normalized_x = (x - center_x) / radius_x;
                let normalized_y = (y - center_y) / radius_y;
                let parameter = (normalized_x * normalized_x + normalized_y * normalized_y).sqrt();
                if parameter.is_finite() {
                    parameter.clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
        }
    }
}

fn radial_radii(shape: RadialShape, bounds: Rect, center_x: f32, center_y: f32) -> (f32, f32) {
    let half_width = bounds.width.abs() * 0.5;
    let half_height = bounds.height.abs() * 0.5;
    let left = bounds.x;
    let right = bounds.x + bounds.width;
    let top = bounds.y;
    let bottom = bounds.y + bounds.height;
    let mut farthest_squared = 0.0f32;
    let mut ratio_squared = 0.0f32;
    for (corner_x, corner_y) in [
        (left, top),
        (right, top),
        (right, bottom),
        (left, bottom),
    ] {
        let dx = corner_x - center_x;
        let dy = corner_y - center_y;
        farthest_squared = farthest_squared.max(dx * dx + dy * dy);
        if half_width > 1.0e-6 && half_height > 1.0e-6 {
            let nx = dx / half_width;
            let ny = dy / half_height;
            ratio_squared = ratio_squared.max(nx * nx + ny * ny);
        }
    }
    match shape {
        RadialShape::Circle => {
            let radius = farthest_squared.sqrt();
            (radius, radius)
        }
        RadialShape::Ellipse => {
            let scale = ratio_squared.sqrt();
            (scale * half_width, scale * half_height)
        }
    }
}

fn lerp_premultiplied(from: Color, to: Color, t: f32) -> Color {
    let from = sanitize_gradient_color(from);
    let to = sanitize_gradient_color(to);
    let alpha = from.a + (to.a - from.a) * t;
    if !(alpha > 1.0e-6) {
        return Color::TRANSPARENT;
    }
    let red = (from.r * from.a * (1.0 - t) + to.r * to.a * t) / alpha;
    let green = (from.g * from.a * (1.0 - t) + to.g * to.a * t) / alpha;
    let blue = (from.b * from.a * (1.0 - t) + to.b * to.a * t) / alpha;
    Color::new(
        red.clamp(0.0, 1.0),
        green.clamp(0.0, 1.0),
        blue.clamp(0.0, 1.0),
        alpha.clamp(0.0, 1.0),
    )
}

fn sanitize_gradient_color(color: Color) -> Color {
    if color.r.is_finite()
        && color.g.is_finite()
        && color.b.is_finite()
        && color.a.is_finite()
    {
        Color::new(
            color.r.clamp(0.0, 1.0),
            color.g.clamp(0.0, 1.0),
            color.b.clamp(0.0, 1.0),
            color.a.clamp(0.0, 1.0),
        )
    } else {
        Color::TRANSPARENT
    }
}

fn rect_is_finite(rect: Rect) -> bool {
    rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite() && rect.height.is_finite()
}
/// A deterministic post-processing effect applied to a layer's content.
///
/// Effects are evaluated on a straight-alpha offscreen buffer bounded to the
/// layer's target-space content bounds expanded by each effect's kernel reach
/// in declaration order and clipped to the render target. The path is
/// bit-identical to a transparent, target-sized buffer: exact kernel reach is
/// evaluated in the bounded region, one extra right/bottom sample captures
/// constant floating-point sliding-sum tails that are clamped into the
/// remaining target, and paint groups with nested effects fall back to a
/// target-sized buffer. Clamping at the render-target edge is unchanged.
///
/// * [`LayerEffect::Blur`] applies a separable three-pass box blur to the
///   premultiplied colour and alpha. The requested radius is expressed in
///   target pixels and converted with `sigma = radius / 2`; the integer box
///   radius is `round((sqrt(1 + 4 * sigma^2) - 1) / 2)`, at least 1 for any
///   positive radius and at most 64. Radii above [`crate::MAX_BLUR_RADIUS`]
///   are clamped. The three-box kernel is a documented Gaussian
///   approximation, not an exact Gaussian.
/// * [`LayerEffect::Shadow`] blurs the content alpha with the same kernel,
///   tints it with the shadow colour, offsets it by the offset rounded to whole
///   target pixels (`f32::round`, half away from zero), and composites it
///   behind the content. Effect regions are clipped to the render target, so a
///   shadow can never leak outside the target.
/// * [`LayerEffect::ColorAdjust`] transforms straight-alpha RGB in linear
///   working space in order: multiply by `brightness`, contrast around 0.5
///   with `contrast`, saturation around Rec.709 luma with `saturation`, then
///   clamp RGB to 0..=1; alpha is unchanged. Neutral values are 1.0.
/// * [`LayerEffect::Glow`] blurs content alpha with the blur kernel, tints it
///   with `color` and scales the tinted alpha by `intensity`, then composites
///   the halo behind the content (zero offset).
///
/// Effects are evaluated in declaration order. A blur or color adjust replaces
/// the current content; a shadow or glow is inserted *behind* the content at
/// that point in the list. A zero radius is a no-op.
///
/// Effects are applied to a layer's *composed* content. When a node emits more
/// than one paint layer (for example fill plus stroke), wrap them in a
/// [`LayerContent::Group`] so the effects see the combined result. Masks are
/// applied to the composed content before effects. Each effect extends the
/// bounded region by its exact reach: three quantized box passes for blur and
/// glow, those three passes plus the rounded shadow offset for shadow, and
/// nothing for color adjust.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayerEffect {
    Blur { radius: f32 },
    Shadow { color: Color, offset: Vec2, blur: f32 },
    ColorAdjust { brightness: f32, contrast: f32, saturation: f32 },
    Glow { color: Color, radius: f32, intensity: f32 },
}

/// Paint of a vector path layer.
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    /// Solid straight-alpha working-space colour.
    Solid(Color),
    /// Native gradient sampled in layer-local bounds coordinates.
    Gradient(Gradient),
}

/// Fill rule for vector path coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

/// One flattened contour in layer-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PathContour {
    pub points: Vec<Vec2>,
    pub closed: bool,
}

/// Flattened vector path geometry in layer-local coordinates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PathShape {
    pub contours: Vec<PathContour>,
    pub fill_rule: FillRule,
}

/// Geometry of a node mask in mask-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum MaskShape {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        corner_radius: f32,
    },
    Ellipse {
        center: Vec2,
        radii: Vec2,
    },
    Polygon {
        points: Vec<Vec2>,
    },
}

/// How one mask combines with earlier enabled masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaskCombine {
    #[default]
    Add,
    Subtract,
    Intersect,
}

/// One deterministic node mask, stored with its shape-local-to-target
/// affine so renderers can evaluate it at target pixel centres. Feather is in
/// mask-local units.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerMask {
    pub shape: MaskShape,
    /// Maps mask-shape local coordinates to target pixels.
    pub affine: Affine,
    pub feather: f32,
    pub invert: bool,
    pub opacity: f32,
    pub mode: MaskCombine,
}

/// Coverage extraction mode for a [`LayerMatte`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatteMode {
    /// Matte layer alpha.
    Alpha,
    /// Rec.709 luminance of straight RGB multiplied by matte alpha.
    Luma,
    /// Inverted alpha coverage.
    AlphaInverted,
    /// Inverted luma coverage.
    LumaInverted,
}

/// One deterministic track matte: layers rendered standalone onto a
/// transparent target-sized buffer, then converted to coverage in target
/// space. Applied after masks and before effects.
#[derive(Debug, Clone)]
pub struct LayerMatte {
    pub mode: MatteMode,
    pub layers: Vec<Layer>,
}

impl LayerMatte {
    #[must_use]
    pub fn new(mode: MatteMode, layers: Vec<Layer>) -> Self {
        Self { mode, layers }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderTarget {
    pub width: u32,
    pub height: u32,
    pub background: Color,
}

impl RenderTarget {
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            background: Color::TRANSPARENT,
        }
    }
}

/// One per-layer WASM effect plugin invocation.
///
/// Plugin effects always see the CPU reference's sRGB premultiplied RGBA8
/// scratch frame for the layer's bounded content-plus-reach region. `padding`
/// expands that region in target pixels (clamped to the render target).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerPluginEffect {
    pub plugin: String,
    pub params: serde_json::Value,
    pub padding: f32,
}

#[derive(Debug, Clone)]
pub struct DisplayList {
    pub target: RenderTarget,
    pub layers: Vec<Layer>,
    /// Zero-based frame index passed to plugin hosts as part of
    /// `PluginEffectContext`; defaults to 0 for standalone display lists.
    pub frame_index: u64,
}

impl DisplayList {
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            target: RenderTarget::new(width, height),
            layers: Vec::new(),
            frame_index: 0,
        }
    }

    #[must_use]
    pub fn with_frame_index(mut self, frame_index: u64) -> Self {
        self.frame_index = frame_index;
        self
    }

    /// True when this display list or any nested group contains a plugin
    /// effect.
    #[must_use]
    pub fn has_plugin_effects(&self) -> bool {
        self.layers.iter().any(Layer::has_plugin_effects)
    }

    #[must_use]
    pub fn with_background(mut self, background: Color) -> Self {
        self.target.background = background;
        self
    }

    pub fn push(&mut self, layer: Layer) {
        self.layers.push(layer);
    }

    #[must_use]
    pub fn with_layer(mut self, layer: Layer) -> Self {
        self.layers.push(layer);
        self
    }
}

#[derive(Debug, Clone)]
pub struct Layer {
    pub id: NodeId,
    pub bounds: Rect,
    /// Local TRS transform, ignored when `affine` is set.
    pub transform: Transform,
    /// Fully composed local-to-target transform, including parent transforms.
    pub affine: Option<Affine>,
    pub opacity: f32,
    pub visible: bool,
    pub blend: BlendMode,
    /// Optional axis-aligned clip in target space.
    pub clip: Option<Rect>,
    /// Post-processing applied to this layer's composed content.
    pub effects: Vec<LayerEffect>,
    /// WASM plugin post-processing applied after native `effects` in order.
    pub plugin_effects: Vec<LayerPluginEffect>,
    /// Optional masks in target space (applied before effects).
    pub masks: Vec<LayerMask>,
    /// Optional track matte applied after masks and before effects.
    pub matte: Option<LayerMatte>,
    pub content: LayerContent,
}

#[derive(Debug, Clone)]
pub enum LayerContent {
    Solid(Color),
    RoundedRect { fill: Color, radius: f32 },
    /// Ellipse inscribed in `bounds`.
    Ellipse { fill: Color },
    /// Image sampled across `bounds`, optionally clipped to a rounded
    /// rectangle (or plain rectangle when all radii are zero) in layer-local
    /// coordinates.
    Image {
        frame: Arc<Frame>,
        clip: Option<RoundedRectClip>,
    },
    /// Inside stroke along the outline of `bounds`.
    Stroke {
        color: Color,
        width: f32,
        shape: StrokeShape,
    },
    /// A linear or radial gradient filling the outline selected by
    /// [`Gradient::shape`] inside `bounds`, with the same analytic coverage as
    /// solid shapes.
    Gradient(Gradient),
    /// Inside stroke painted with a gradient. Coverage follows the solid
    /// stroke band for `shape`; colour is sampled at layer-local points.
    GradientStroke {
        gradient: Gradient,
        width: f32,
        shape: StrokeShape,
    },
    /// Vector path fill. Geometry is in layer-local coordinates and `bounds`
    /// is the path bounding box used for gradient mapping and pixel bounds.
    PathFill { shape: PathShape, paint: Paint },
    /// Vector path stroke centered on the outline with round caps and joins.
    PathStroke {
        shape: PathShape,
        width: f32,
        paint: Paint,
    },
    /// A nested paint scope. The child layers are painted into an offscreen
    /// buffer in order, this layer's effects are applied to the combined
    /// result, and the result is composited with this layer's opacity, blend
    /// mode, and clip. A group ignores its own `bounds`, `transform`, and
    /// `affine`; children already carry fully composed placements.
    Group(Vec<Layer>),
}

impl Layer {
    #[must_use]
    pub fn solid(id: NodeId, bounds: Rect, color: Color) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Solid(color),
        }
    }

    #[must_use]
    pub fn rounded(id: NodeId, bounds: Rect, color: Color, radius: f32) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::RoundedRect {
                fill: color,
                radius,
            },
        }
    }

    #[must_use]
    pub fn image(id: NodeId, bounds: Rect, image: Arc<Frame>) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Image {
                frame: image,
                clip: None,
            },
        }
    }

    /// An image layer clipped to a rounded rectangle (or plain rectangle when
    /// all radii are zero) in layer-local coordinates.
    #[must_use]
    pub fn rounded_image(
        id: NodeId,
        bounds: Rect,
        image: Arc<Frame>,
        clip: RoundedRectClip,
    ) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Image {
                frame: image,
                clip: Some(clip),
            },
        }
    }

    #[must_use]
    pub fn ellipse(id: NodeId, bounds: Rect, fill: Color) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Ellipse { fill },
        }
    }

    /// Inside stroke along the outline of `bounds`.
    #[must_use]
    pub fn stroke(
        id: NodeId,
        bounds: Rect,
        color: Color,
        width: f32,
        shape: StrokeShape,
    ) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Stroke {
                color,
                width,
                shape,
            },
        }
    }

    /// A gradient fill clipped to a rounded rectangle inscribed in `bounds`.
    #[must_use]
    pub fn gradient(id: NodeId, bounds: Rect, gradient: Gradient) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Gradient(gradient),
        }
    }

    /// A gradient-painted inside stroke along `bounds`.
    #[must_use]
    pub fn gradient_stroke(
        id: NodeId,
        bounds: Rect,
        gradient: Gradient,
        width: f32,
        shape: StrokeShape,
    ) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::GradientStroke {
                gradient,
                width,
                shape,
            },
        }
    }

    /// A vector path fill layer.
    #[must_use]
    pub fn path_fill(id: NodeId, bounds: Rect, shape: PathShape, paint: Paint) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::PathFill { shape, paint },
        }
    }

    /// A vector path stroke layer (centered round stroke).
    #[must_use]
    pub fn path_stroke(
        id: NodeId,
        bounds: Rect,
        shape: PathShape,
        width: f32,
        paint: Paint,
    ) -> Self {
        Self {
            id,
            bounds,
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::PathStroke {
                shape,
                width,
                paint,
            },
        }
    }

    /// A paint scope whose combined content receives `effects`.
    #[must_use]
    pub fn group(id: NodeId, layers: Vec<Layer>) -> Self {
        Self {
            id,
            bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            transform: Transform::identity(),
            affine: None,
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clip: None,
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            matte: None,
            content: LayerContent::Group(layers),
        }
    }

    #[must_use]
    pub fn with_transform(mut self, transform: Transform) -> Self {
        self.transform = transform;
        self
    }

    #[must_use]
    pub fn with_affine(mut self, affine: Affine) -> Self {
        self.affine = Some(affine);
        self
    }

    #[must_use]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    #[must_use]
    pub fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    #[must_use]
    pub fn with_clip(mut self, clip: Rect) -> Self {
        self.clip = Some(clip);
        self
    }

    #[must_use]
    pub fn with_effects(mut self, effects: Vec<LayerEffect>) -> Self {
        self.effects = effects;
        self
    }

    #[must_use]
    pub fn with_effect(mut self, effect: LayerEffect) -> Self {
        self.effects.push(effect);
        self
    }

    #[must_use]
    pub fn with_plugin_effects(mut self, plugin_effects: Vec<LayerPluginEffect>) -> Self {
        self.plugin_effects = plugin_effects;
        self
    }

    #[must_use]
    pub fn with_plugin_effect(mut self, effect: LayerPluginEffect) -> Self {
        self.plugin_effects.push(effect);
        self
    }

    /// True when this layer or any descendant group layer uses a non-normal
    /// blend mode. Flattening a group without an offscreen isolation buffer is
    /// only valid when every descendant blends normally, because a non-normal
    /// descendant must blend against the group's transparent buffer instead of
    /// the surrounding scene backdrop.
    #[must_use]
    pub(crate) fn subtree_has_non_normal_blend(&self) -> bool {
        self.blend != BlendMode::Normal
            || matches!(
                &self.content,
                LayerContent::Group(children)
                    if children.iter().any(Layer::subtree_has_non_normal_blend)
            )
    }

    /// True when this layer, a nested group, or its track matte layers contain
    /// a plugin effect.
    #[must_use]
    pub fn has_plugin_effects(&self) -> bool {
        !self.plugin_effects.is_empty()
            || matches!(&self.content, LayerContent::Group(children) if children.iter().any(Layer::has_plugin_effects))
            || self
                .matte
                .as_ref()
                .is_some_and(|matte| matte.layers.iter().any(Layer::has_plugin_effects))
    }

    #[must_use]
    pub fn with_masks(mut self, masks: Vec<LayerMask>) -> Self {
        self.masks = masks;
        self
    }

    #[must_use]
    pub fn with_mask(mut self, mask: LayerMask) -> Self {
        self.masks.push(mask);
        self
    }

    #[must_use]
    pub fn with_matte(mut self, matte: LayerMatte) -> Self {
        self.matte = Some(matte);
        self
    }

    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.visible = false;
        self
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Rect, Transform};

    use super::{Affine, DisplayList};

    #[test]
    fn display_list_preserves_paint_order() {
        let a = NodeId::new("a").unwrap();
        let b = NodeId::new("b").unwrap();
        let list = DisplayList::new(10, 10)
            .with_layer(super::Layer::solid(
                a.clone(),
                Rect::new(0.0, 0.0, 2.0, 2.0),
                Color::WHITE,
            ))
            .with_layer(super::Layer::solid(
                b.clone(),
                Rect::new(1.0, 1.0, 2.0, 2.0),
                Color::BLACK,
            ));
        assert_eq!(list.layers[0].id, a);
        assert_eq!(list.layers[1].id, b);
    }

    #[test]
    fn affine_inverse_round_trips() {
        let affine = Affine::from_transform(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Transform {
                position: ninocut_core::Vec3::new(10.0, 20.0, 0.0),
                rotation: ninocut_core::Vec3::new(0.0, 0.0, 30.0),
                scale: ninocut_core::Vec3::new(1.5, 0.75, 1.0),
                anchor: ninocut_core::Vec2::new(0.5, 0.5),
            },
        );
        let inverse = affine.inverse().unwrap();
        let point = ninocut_core::Vec2::new(25.0, 12.0);
        let round_trip = inverse.transform_point(affine.transform_point(point));
        assert!((round_trip.x - point.x).abs() < 1.0e-4);
        assert!((round_trip.y - point.y).abs() < 1.0e-4);
    }

    #[test]
    fn affine_composition_matches_manual_order() {
        let parent = Affine {
            tx: 10.0,
            ty: 5.0,
            ..Affine::IDENTITY
        };
        let child = Affine {
            m11: 2.0,
            m22: 3.0,
            ..Affine::IDENTITY
        };
        let composed = parent.compose(child);
        assert_eq!(
            composed.transform_point(ninocut_core::Vec2::new(1.0, 1.0)),
            ninocut_core::Vec2::new(12.0, 8.0)
        );
    }
}