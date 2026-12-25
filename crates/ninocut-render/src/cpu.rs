//! Deterministic CPU reference rasterizer.
//!
//! This backend is slower than the GPU path but runs everywhere, is easy to
//! inspect, and serves as the correctness oracle for GPU output.
//!
//! # Sampling rule
//!
//! Each target pixel `(x, y)` samples the layer-local point
//! `inverse_affine(x + 0.5, y + 0.5)` (pixel centers). Filled shapes and
//! strokes use the analytic coverage described in [crate::display], so edges
//! are antialiased and fully deterministic: no random sampling, no wall clock,
//! no floating-point order that depends on iteration over hash maps.
//!
//! # Effects
//!
//! Offscreen layer effects run on a region-bounded scratch buffer clipped to
//! the render target instead of a full target-sized buffer. The region starts
//! from the layer's target-space content bounds (the union of child output
//! bounds for paint groups) intersected with the target, then expands by each
//! effect's kernel reach in declaration order: three box passes for blur or
//! glow, the same blur reach plus the quantized shadow offset for a shadow,
//! and no expansion for color adjust. Kernel work stays inside that region,
//! plus one extra right/bottom sample when within the target to capture the
//! constant sliding-sum tails produced by the box filter; compositing copies
//! the region and clamps those tails into the remaining right/bottom target
//! area, while left/top pixels remain transparent. Paint groups whose
//! descendants also carry effects fall back to a target-sized buffer because
//! nested kernels can propagate each other's tails. The kernels are three
//! separable box passes; the radius mapping and quantization are documented on
//! [crate::display::LayerEffect]. Output stays bit-identical to the
//! full-target algorithm, including transparent padding and target-edge
//! clamping. Blurred results are not cached inside this renderer: repeated
//! frames are served by the engine's content-hash frame cache, which replays
//! the complete display list only when the scene hash changes.
//!
//! Gradient layers resolve their stops once per layer and sample them per
//! covered pixel using [crate::display::sample_gradient_stops]; the shape
//! coverage and antialiasing are identical to a solid rounded rectangle.

use std::sync::Arc;

use ninocut_core::{BlendMode, Color, Rect, Transform, Vec2};

use crate::display::{
    Affine, CornerRadii, DisplayList, FillRule, Gradient, GradientShape, GradientStop, Layer,
    LayerContent, LayerEffect, LayerMask, LayerPluginEffect, MaskCombine, MaskShape, MatteMode,
    Paint, PathShape, RoundedRectClip, StrokeShape,
};
use crate::{
    plugin_effect_padding_pixels, Frame, LinearFrame, PixelRect, PluginEffectContext,
    PluginEffectHost, RenderError, RenderResult,
    ANALYTIC_COVERAGE_AA_REACH as COVERAGE_AA_REACH,
};

/// Maximum integer box radius used by the three-pass blur approximation.
const MAX_BOX_RADIUS: usize = 64;

/// Maximum nested paint-group depth the CPU rasterizer recurses into.
const MAX_GROUP_DEPTH: usize = 8;

#[derive(Debug, Default, Clone, Copy)]
pub struct CpuRenderer;

impl CpuRenderer {
    /// Render the complete target.
    pub fn render(display: &DisplayList) -> RenderResult<Frame> {
        Self::render_with_plugins(display, None)
    }

    /// Render the complete target with an optional plugin effect host.
    pub fn render_with_plugins(
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        let region = PixelRect::full(display.target.width, display.target.height);
        render_pixels(display, region, true, true, plugins)
    }

    /// Render only the pixels inside `region`.
    ///
    /// The rasterizer loops over region pixels only and the result is
    /// byte-identical to cropping [`Self::render`]. Layers, clips, affines,
    /// opacity, blending, text/image sampling, groups, masks, and effects all
    /// use the same per-pixel rules as the full render. Effect offscreen
    /// scratch buffers are still derived from the full display list's bounds
    /// (never shrunk to the requested crop), and nested effect groups use a
    /// target-sized scratch buffer when needed, so content outside the crop
    /// contributes exactly as it does to the full render while the final
    /// compositing canvas only touches region pixels.
    pub fn render_region(display: &DisplayList, region: PixelRect) -> RenderResult<Frame> {
        Self::render_region_with_plugins(display, region, None)
    }

    /// Render only the pixels inside region with an optional plugin host.
    pub fn render_region_with_plugins(
        display: &DisplayList,
        region: PixelRect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<Frame> {
        if region.is_empty() {
            return Err(RenderError::invalid("render region must not be empty"));
        }
        if region.right() > display.target.width || region.bottom() > display.target.height {
            return Err(RenderError::invalid(format!(
                "render region {}x{}+{}+{} exceeds the {}x{} target",
                region.width,
                region.height,
                region.x,
                region.y,
                display.target.width,
                display.target.height
            )));
        }
        render_pixels(display, region, true, true, plugins)
    }

    /// Render the complete target as a linear premultiplied RGBA float frame
    /// with an optional plugin host, using the same canvas as the sRGB render.
    pub fn render_linear_with_plugins(
        display: &DisplayList,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> RenderResult<LinearFrame> {
        let region = PixelRect::full(display.target.width, display.target.height);
        let canvas = render_canvas(display, region, true, true, plugins)?;
        let pixels = canvas
            .pixels
            .into_iter()
            .map(crate::premultiply_linear_pixel)
            .collect();
        LinearFrame::from_premultiplied(display.target.width, display.target.height, pixels)
    }
}

/// A region-sized float colour buffer that remembers where it sits in the
/// target. All painting functions index through it, so only region pixels are
/// touched.
struct Canvas {
    pixels: Vec<[f32; 4]>,
    region: PixelRect,
    target_width: u32,
    target_height: u32,
}

impl Canvas {
    fn filled(
        region: PixelRect,
        target_width: u32,
        target_height: u32,
        fill: [f32; 4],
    ) -> RenderResult<Self> {
        Ok(Self {
            pixels: vec![fill; region_pixel_count(region)?],
            region,
            target_width,
            target_height,
        })
    }

    fn blank(region: PixelRect, target_width: u32, target_height: u32) -> RenderResult<Self> {
        Self::filled(region, target_width, target_height, [0.0; 4])
    }

    #[inline]
    fn index(&self, x: u32, y: u32) -> usize {
        ((y - self.region.y) as usize * self.region.width as usize) + (x - self.region.x) as usize
    }
}

fn region_pixel_count(region: PixelRect) -> RenderResult<usize> {
    usize::try_from(region.width)
        .ok()
        .and_then(|width| {
            usize::try_from(region.height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .ok_or_else(|| RenderError::invalid("render region is too large"))
}

fn render_pixels(
    display: &DisplayList,
    region: PixelRect,
    allow_effects: bool,
    bounded_effects: bool,
    plugins: Option<&dyn PluginEffectHost>,
) -> RenderResult<Frame> {
    let canvas = render_canvas(
        display,
        region,
        allow_effects,
        bounded_effects,
        plugins,
    )?;
    let mut frame = Frame::new(region.width, region.height)?;
    let pixels = frame.pixels_mut();
    for (index, color) in canvas.pixels.into_iter().enumerate() {
        let rgba = Color::new(color[0], color[1], color[2], color[3]).to_srgba8();
        let offset = index * 4;
        pixels[offset..offset + 4].copy_from_slice(&rgba);
    }
    Ok(frame)
}

fn render_canvas(
    display: &DisplayList,
    region: PixelRect,
    allow_effects: bool,
    bounded_effects: bool,
    plugins: Option<&dyn PluginEffectHost>,
) -> RenderResult<Canvas> {
    let width = display.target.width;
    let height = display.target.height;
    if width == 0 || height == 0 {
        return Err(RenderError::invalid("render target must not be empty"));
    }
    if display.has_plugin_effects() && plugins.is_none() {
        return Err(RenderError::invalid(
            "display list contains plugin effects but no plugin host was provided",
        ));
    }
    if region.is_empty()
        || region.right() > width
        || region.bottom() > height
        || region.x > width
        || region.y > height
    {
        return Err(RenderError::invalid(
            "render region is outside the render target",
        ));
    }

    let background = display.target.background;
    let mut canvas = Canvas::filled(
        region,
        width,
        height,
        [background.r, background.g, background.b, background.a],
    )?;
    for layer in &display.layers {
        paint_layer(
            layer,
            &mut canvas,
            0,
            allow_effects,
            bounded_effects,
            display.frame_index,
            plugins,
        )?;
    }
    Ok(canvas)
}

/// Bounding result for a layer's output in target pixel coordinates.
#[derive(Debug, Clone, Copy)]
enum LayerBounds {
    /// The layer is invisible or paints no pixels inside the target.
    Empty,
    /// Conservative integer pixel region containing every pixel the layer can
    /// write, clipped to the target.
    Bounded(PixelRect),
    /// Bounds could not be derived; callers fall back to a full-target buffer.
    FullTarget,
}

fn layer_pre_clip_bounds(
    layer: &Layer,
    depth: usize,
    target_w: u32,
    target_h: u32,
) -> LayerBounds {
    if !layer.visible
        || depth > MAX_GROUP_DEPTH
        || !layer.opacity.is_finite()
        || layer.opacity <= 0.0
    {
        return LayerBounds::Empty;
    }
    let mut bounds = match &layer.content {
        LayerContent::Group(children) => {
            // Nested effects produce floating-point box-blur tails that reach
            // the target's right and bottom edges; fall back to a target-sized
            // buffer so the parent group observes the exact same pixels.
            if children.iter().any(subtree_has_effects) {
                return LayerBounds::FullTarget;
            }
            let mut union: Option<PixelRect> = None;
            for child in children {
                match layer_bounds(child, depth + 1, target_w, target_h) {
                    LayerBounds::Empty => {}
                    LayerBounds::FullTarget => return LayerBounds::FullTarget,
                    LayerBounds::Bounded(rect) => union = union_pixel_rect(union, rect),
                }
            }
            match union {
                Some(rect) => LayerBounds::Bounded(rect),
                None => LayerBounds::Empty,
            }
        }
        _ => raw_content_bounds(layer, target_w, target_h),
    };
    if let LayerBounds::Bounded(rect) = bounds {
        if !layer.effects.is_empty() || !layer.plugin_effects.is_empty() {
            let expanded = effect_region_bounds(rect, &layer.effects, target_w, target_h);
            bounds = LayerBounds::Bounded(plugin_effect_region_bounds(
                expanded,
                &layer.plugin_effects,
                target_w,
                target_h,
            ));
        }
    }
    bounds
}

fn layer_bounds(layer: &Layer, depth: usize, target_w: u32, target_h: u32) -> LayerBounds {
    let mut bounds = layer_pre_clip_bounds(layer, depth, target_w, target_h);
    if let Some(clip) = layer.clip {
        if !clip_is_finite(clip) {
            return LayerBounds::Empty;
        }
        let clip_bounds = pixel_bounds_in_target(clip, target_w, target_h);
        bounds = match (bounds, clip_bounds) {
            (LayerBounds::Empty, _) | (_, None) => LayerBounds::Empty,
            (LayerBounds::FullTarget, Some(rect)) => LayerBounds::Bounded(rect),
            (LayerBounds::Bounded(rect), Some(clip_rect)) => {
                match intersect_pixel_rect(rect, clip_rect) {
                    Some(intersected) => LayerBounds::Bounded(intersected),
                    None => LayerBounds::Empty,
                }
            }
        };
    }
    bounds
}

fn subtree_has_effects(layer: &Layer) -> bool {
    !layer.effects.is_empty()
        || !layer.plugin_effects.is_empty()
        || matches!(&layer.content, LayerContent::Group(children) if children.iter().any(subtree_has_effects))
}

fn raw_content_bounds(layer: &Layer, target_w: u32, target_h: u32) -> LayerBounds {
    let target = PixelRect::full(target_w, target_h);
    match &layer.content {
        LayerContent::PathFill { .. } => {
            return path_content_bounds(layer, PathPaint::Fill, target);
        }
        LayerContent::PathStroke { width, .. } => {
            return path_content_bounds(layer, PathPaint::Stroke(*width), target);
        }
        LayerContent::Group(_) => return LayerBounds::FullTarget,
        _ => {}
    }
    let Some(bounds) = content_local_bounds(layer) else {
        return LayerBounds::Empty;
    };
    if !rect_is_finite(bounds) || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return LayerBounds::Empty;
    }
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return LayerBounds::Empty;
    };
    match &layer.content {
        LayerContent::Stroke { width, .. } | LayerContent::GradientStroke { width, .. } => {
            if !width.is_finite() || *width <= 0.0 {
                return LayerBounds::Empty;
            }
        }
        LayerContent::Solid(_)
        | LayerContent::RoundedRect { .. }
        | LayerContent::Ellipse { .. }
        | LayerContent::Image { .. }
        | LayerContent::Gradient(_) => {}
        LayerContent::PathFill { .. }
        | LayerContent::PathStroke { .. }
        | LayerContent::Group(_) => return LayerBounds::FullTarget,
    }
    let target_aabb = placement.aabb(expand_local_bounds(bounds, COVERAGE_AA_REACH));
    match coverage_pixel_bounds_in_target(target_aabb, target_w, target_h) {
        Some(rect) => LayerBounds::Bounded(rect),
        None => LayerBounds::Empty,
    }
}

/// Local-space bounds that can receive painted content. Image layers clipped
/// to a rounded or plain rectangle use the intersection of the fitted image
/// bounds and the clip bounds so bounded effects and scratch regions match the
/// visible content.
fn content_local_bounds(layer: &Layer) -> Option<Rect> {
    match &layer.content {
        LayerContent::Image {
            clip: Some(clip), ..
        } => intersect_rect(layer.bounds, clip.bounds),
        _ => Some(layer.bounds),
    }
}

fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    if !rect_is_finite(a) || !rect_is_finite(b) {
        return None;
    }
    let left = a.left().max(b.left());
    let right = a.right().min(b.right());
    let top = a.top().max(b.top());
    let bottom = a.bottom().min(b.bottom());
    if left < right && top < bottom {
        Some(Rect::new(left, top, right - left, bottom - top))
    } else {
        None
    }
}

fn path_content_bounds(layer: &Layer, mode: PathPaint, target: PixelRect) -> LayerBounds {
    let bounds = layer.bounds;
    if !rect_is_finite(bounds) {
        return LayerBounds::Empty;
    }
    let stroke_half = match mode {
        PathPaint::Stroke(width) => {
            if !width.is_finite() || width <= 0.0 {
                return LayerBounds::Empty;
            }
            width * 0.5
        }
        PathPaint::Fill => 0.0,
    };
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return LayerBounds::Empty;
    };
    let local_aabb = expand_local_bounds(bounds, stroke_half + COVERAGE_AA_REACH);
    let target_aabb = placement.aabb(local_aabb);
    match coverage_pixel_bounds(target_aabb, target) {
        Some((start_x, start_y, end_x, end_y)) => LayerBounds::Bounded(PixelRect::new(
            start_x,
            start_y,
            end_x - start_x,
            end_y - start_y,
        )),
        None => LayerBounds::Empty,
    }
}

fn expand_local_bounds(bounds: Rect, reach: f32) -> Rect {
    Rect::new(
        bounds.x - reach,
        bounds.y - reach,
        bounds.width + reach * 2.0,
        bounds.height + reach * 2.0,
    )
}

/// Pixel range whose centers can fall strictly inside the analytic coverage
/// support. Unlike pixel_bounds, boundary pixels with centers exactly on the
/// support edge are excluded (their coverage is zero), so integer-aligned
/// shapes do not grow an artificial transparent border for bounded effects or
/// plugin frames.
fn coverage_pixel_bounds(bounds: Rect, region: PixelRect) -> Option<(u32, u32, u32, u32)> {
    if !rect_is_finite(bounds) {
        return None;
    }
    let region_left = region.x as f32;
    let region_top = region.y as f32;
    let region_right = region.right() as f32;
    let region_bottom = region.bottom() as f32;
    let start_x = ((bounds.left() - 0.5).floor() + 1.0).clamp(region_left, region_right) as u32;
    let start_y = ((bounds.top() - 0.5).floor() + 1.0).clamp(region_top, region_bottom) as u32;
    let end_x = (bounds.right() - 0.5).ceil().clamp(region_left, region_right) as u32;
    let end_y = (bounds.bottom() - 0.5).ceil().clamp(region_top, region_bottom) as u32;
    if start_x >= end_x || start_y >= end_y {
        return None;
    }
    Some((start_x, start_y, end_x, end_y))
}

fn coverage_pixel_bounds_in_target(
    rect: Rect,
    target_w: u32,
    target_h: u32,
) -> Option<PixelRect> {
    let target = PixelRect::full(target_w, target_h);
    coverage_pixel_bounds(rect, target).map(|(start_x, start_y, end_x, end_y)| {
        PixelRect::new(start_x, start_y, end_x - start_x, end_y - start_y)
    })
}

fn pixel_bounds_in_target(rect: Rect, target_w: u32, target_h: u32) -> Option<PixelRect> {
    let target = PixelRect::full(target_w, target_h);
    pixel_bounds(rect, target).map(|(start_x, start_y, end_x, end_y)| {
        PixelRect::new(start_x, start_y, end_x - start_x, end_y - start_y)
    })
}

fn union_pixel_rect(a: Option<PixelRect>, b: PixelRect) -> Option<PixelRect> {
    match a {
        None => Some(b),
        Some(a) => {
            let left = a.x.min(b.x);
            let top = a.y.min(b.y);
            let right = a.right().max(b.right());
            let bottom = a.bottom().max(b.bottom());
            Some(PixelRect::new(left, top, right - left, bottom - top))
        }
    }
}

fn intersect_pixel_rect(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if left < right && top < bottom {
        Some(PixelRect::new(left, top, right - left, bottom - top))
    } else {
        None
    }
}

fn expand_pixel_rect(
    rect: PixelRect,
    reach: u32,
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    let left = rect.x.saturating_sub(reach);
    let top = rect.y.saturating_sub(reach);
    let right = rect.right().saturating_add(reach).min(target_w);
    let bottom = rect.bottom().saturating_add(reach).min(target_h);
    PixelRect::new(left, top, right - left, bottom - top)
}

/// Add one pixel column/row past the right and bottom bounds (clipped to the
/// target) to hold the first floating-point box-blur tail value. Full-target
/// box blurs accumulate tiny sliding-sum residuals after content leaves the
/// window; these residuals stay constant along the remaining right/bottom
/// tail and are reproduced by clamping the extended border.
fn extend_effect_scratch_region(
    rect: PixelRect,
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    let right = rect.right().saturating_add(1).min(target_w);
    let bottom = rect.bottom().saturating_add(1).min(target_h);
    PixelRect::new(rect.x, rect.y, right - rect.x, bottom - rect.y)
}

fn shift_pixel_rect(
    rect: PixelRect,
    dx: i64,
    dy: i64,
    target_w: u32,
    target_h: u32,
) -> Option<PixelRect> {
    let width = target_w as i64;
    let height = target_h as i64;
    let left = (rect.x as i64 + dx).clamp(0, width);
    let right = (rect.right() as i64 + dx).clamp(0, width);
    let top = (rect.y as i64 + dy).clamp(0, height);
    let bottom = (rect.bottom() as i64 + dy).clamp(0, height);
    if left < right && top < bottom {
        Some(PixelRect::new(
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        ))
    } else {
        None
    }
}

fn blur_reach(radius: f32) -> u32 {
    (box_radius(radius) as u32).saturating_mul(3)
}

/// Target-space scratch region needed to evaluate `effects` on content bounded
/// by `bounds`. Expansion mirrors the exact kernel support: three box passes
/// per blur/glow and the quantized shadow offset for shadows.
fn effect_region_bounds(
    mut bounds: PixelRect,
    effects: &[LayerEffect],
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    for effect in effects {
        match *effect {
            LayerEffect::Blur { radius } => {
                bounds = expand_pixel_rect(bounds, blur_reach(radius), target_w, target_h);
            }
            LayerEffect::Glow { radius, .. } => {
                bounds = expand_pixel_rect(bounds, blur_reach(radius), target_w, target_h);
            }
            LayerEffect::ColorAdjust { .. } => {}
            LayerEffect::Shadow { offset, blur, .. } => {
                let expanded =
                    expand_pixel_rect(bounds, blur_reach(blur), target_w, target_h);
                let shifted = shift_pixel_rect(
                    expanded,
                    quantize_offset(offset.x),
                    quantize_offset(offset.y),
                    target_w,
                    target_h,
                );
                bounds = match shifted {
                    Some(shifted) => {
                        union_pixel_rect(Some(expanded), shifted).unwrap_or(expanded)
                    }
                    None => expanded,
                };
            }
        }
    }
    bounds
}

/// Expand a bounded pixel region by each plugin effect's target-pixel
/// padding in declaration order, clamped to the render target.
fn plugin_effect_region_bounds(
    mut bounds: PixelRect,
    plugin_effects: &[LayerPluginEffect],
    target_w: u32,
    target_h: u32,
) -> PixelRect {
    for effect in plugin_effects {
        bounds = expand_pixel_rect(
            bounds,
            plugin_effect_padding_pixels(effect.padding),
            target_w,
            target_h,
        );
    }
    bounds
}

#[cfg(test)]
std::thread_local! {
    static EFFECT_REGIONS: std::cell::RefCell<Vec<PixelRect>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn record_effect_region(region: PixelRect) {
    EFFECT_REGIONS.with(|regions| regions.borrow_mut().push(region));
}

#[cfg(test)]
fn take_effect_regions_for_test() -> Vec<PixelRect> {
    EFFECT_REGIONS.with(|regions| regions.borrow_mut().drain(..).collect())
}

#[allow(clippy::too_many_arguments)]
fn paint_layer(
    layer: &Layer,
    canvas: &mut Canvas,
    depth: usize,
    allow_effects: bool,
    bounded_effects: bool,
    frame_index: u64,
    plugins: Option<&dyn PluginEffectHost>,
) -> RenderResult<()> {
    if !layer.visible || depth > MAX_GROUP_DEPTH {
        return Ok(());
    }
    if !layer.opacity.is_finite() || layer.opacity <= 0.0 {
        return Ok(());
    }
    let opacity = layer.opacity.clamp(0.0, 1.0);
    let has_native_effects = !layer.effects.is_empty();
    let has_plugin_effects = !layer.plugin_effects.is_empty();
    let has_effects = has_native_effects || has_plugin_effects;

    // A paint group with default opacity/blend and no clip or effects is
    // equivalent to painting its children directly (compositing is
    // associative for normal blending), so skip the offscreen buffer.
    let is_group = matches!(layer.content, LayerContent::Group(_));
    let flatten = is_group
        && layer.effects.is_empty()
        && layer.plugin_effects.is_empty()
        && layer.masks.is_empty()
        && layer.matte.is_none()
        && layer.clip.is_none()
        && layer.blend == BlendMode::Normal
        && (layer.opacity - 1.0).abs() <= 1.0e-4
        && !layer.subtree_has_non_normal_blend();
    let offscreen = has_effects
        || !layer.masks.is_empty()
        || layer.matte.is_some()
        || (is_group && !flatten);
    if !offscreen {
        match &layer.content {
            LayerContent::Group(children) => {
                for child in children {
                    paint_layer(
                        child,
                        canvas,
                        depth + 1,
                        allow_effects,
                        bounded_effects,
                        frame_index,
                        plugins,
                    )?;
                }
            }
            _ => paint_content(layer, canvas, opacity),
        }
        return Ok(());
    }
    // Region renders now allow effects; this guard remains for callers that
    // explicitly disable effect evaluation (used by full-target reference
    // checks in tests).
    if !allow_effects && has_effects {
        return Ok(());
    }

    let bounded_support =
        if bounded_effects && allow_effects && has_effects {
            match layer_pre_clip_bounds(layer, depth, canvas.target_width, canvas.target_height) {
                LayerBounds::Empty => return Ok(()),
                LayerBounds::Bounded(region) => Some(region),
                LayerBounds::FullTarget => None,
            }
        } else {
            None
        };
    let scratch_region = match bounded_support {
        Some(region) => {
            if has_native_effects {
                extend_effect_scratch_region(
                    region,
                    canvas.target_width,
                    canvas.target_height,
                )
            } else {
                region
            }
        }
        None => {
            // Full-target bounded effect evaluation needs the whole target
            // even when the final compositing canvas is a requested sub-region
            // (nested effect groups can propagate box-blur tails to the
            // target's right/bottom edges).
            if bounded_effects && allow_effects && has_effects {
                PixelRect::full(canvas.target_width, canvas.target_height)
            } else {
                canvas.region
            }
        }
    };
    let mut scratch =
        Canvas::blank(scratch_region, canvas.target_width, canvas.target_height)?;
    match &layer.content {
        LayerContent::Group(children) => {
            for child in children {
                paint_layer(
                    child,
                    &mut scratch,
                    depth + 1,
                    allow_effects,
                    bounded_effects,
                    frame_index,
                    plugins,
                )?;
            }
        }
        _ => paint_content(layer, &mut scratch, 1.0),
    }
    if !layer.masks.is_empty() {
        apply_masks(&mut scratch, &layer.masks);
    }
    if let Some(matte) = &layer.matte {
        let mut matte_canvas = Canvas::blank(
            scratch.region,
            canvas.target_width,
            canvas.target_height,
        )?;
        for matte_layer in &matte.layers {
            paint_layer(
                matte_layer,
                &mut matte_canvas,
                depth + 1,
                allow_effects,
                bounded_effects,
                frame_index,
                plugins,
            )?;
        }
        apply_matte(&mut scratch, &matte_canvas, matte.mode);
    }
    if has_effects {
        #[cfg(test)]
        if bounded_effects {
            record_effect_region(scratch.region);
        }
    }
    if has_native_effects {
        scratch.pixels = apply_effects(
            scratch.pixels,
            &layer.effects,
            scratch.region,
            canvas.target_width,
            canvas.target_height,
        );
    }
    if has_plugin_effects {
        apply_plugin_effects(
            &mut scratch,
            &layer.plugin_effects,
            &layer.id,
            frame_index,
            plugins,
        )?;
    }
    match bounded_support {
        Some(support) => {
            composite_offscreen_bounded(canvas, &scratch, layer, opacity, support);
        }
        None => composite_offscreen(canvas, &scratch, layer, opacity),
    }
    Ok(())
}

fn apply_plugin_effects(
    scratch: &mut Canvas,
    effects: &[LayerPluginEffect],
    node: &ninocut_core::NodeId,
    frame_index: u64,
    plugins: Option<&dyn PluginEffectHost>,
) -> RenderResult<()> {
    if effects.is_empty() {
        return Ok(());
    }
    let Some(host) = plugins else {
        return Err(RenderError::invalid(format!(
            "node `{node}` has plugin effects but no plugin host was provided"
        )));
    };
    for (effect_index, effect) in effects.iter().enumerate() {
        let frame = crate::linear_straight_pixels_to_plugin_frame(
            &scratch.pixels,
            scratch.region.width,
            scratch.region.height,
        )?;
        let context = PluginEffectContext {
            node: node.clone(),
            effect_index,
            frame_index,
        };
        let output = host.apply(effect, &context, &frame)?;
        if output.width() != frame.width() || output.height() != frame.height() {
            return Err(RenderError::invalid(format!(
                "plugin effect `{}` on node `{node}` (index {effect_index}) returned {}x{}, expected {}x{}",
                effect.plugin,
                output.width(),
                output.height(),
                frame.width(),
                frame.height()
            )));
        }
        scratch.pixels = crate::plugin_frame_to_linear_straight_pixels(&output);
    }
    Ok(())
}

/// Paint one non-group layer (no effects) into `canvas`.
fn paint_content(layer: &Layer, canvas: &mut Canvas, opacity: f32) {
    let bounds = layer.bounds;
    match &layer.content {
        LayerContent::PathFill { shape, paint } => {
            paint_path_layer(layer, shape, PathPaint::Fill, paint, canvas, opacity);
            return;
        }
        LayerContent::PathStroke { shape, width, paint } => {
            paint_path_layer(
                layer,
                shape,
                PathPaint::Stroke(*width),
                paint,
                canvas,
                opacity,
            );
            return;
        }
        _ => {}
    }
    if !rect_is_finite(bounds) || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return;
    };
    let bounds_aabb = placement.aabb(expand_local_bounds(bounds, COVERAGE_AA_REACH));
    let Some((start_x, start_y, end_x, end_y)) =
        coverage_pixel_bounds(bounds_aabb, canvas.region)
    else {
        return;
    };

    let image = match &layer.content {
        LayerContent::Image { frame, .. } => Some(LinearImage::from_frame(frame)),
        _ => None,
    };
    let image_clip = match &layer.content {
        LayerContent::Image {
            clip: Some(clip), ..
        } => Some(*clip),
        _ => None,
    };
    let gradient = match &layer.content {
        LayerContent::Gradient(gradient) => Some((gradient, gradient.resolved_stops())),
        LayerContent::GradientStroke { gradient, .. } => {
            Some((gradient, gradient.resolved_stops()))
        }
        _ => None,
    };

    let (source_color, shape) = match &layer.content {
        LayerContent::Solid(color) => (sanitize_color(*color), Shape::RoundedRect { radius: 0.0 }),
        LayerContent::RoundedRect { fill, radius } => {
            (sanitize_color(*fill), Shape::RoundedRect { radius: sanitize_radius(*radius) })
        }
        LayerContent::Ellipse { fill } => (sanitize_color(*fill), Shape::Ellipse),
        LayerContent::Stroke { color, width, shape } => {
            if !width.is_finite() || *width <= 0.0 {
                return;
            }
            let shape = match shape {
                StrokeShape::RoundedRect { radius } => Shape::RoundedRectStroke {
                    radius: sanitize_radius(*radius),
                    width: *width,
                },
                StrokeShape::Ellipse => Shape::EllipseStroke { width: *width },
            };
            (sanitize_color(*color), shape)
        }
        LayerContent::GradientStroke {
            gradient,
            width,
            shape,
        } => {
            if !width.is_finite() || *width <= 0.0 {
                return;
            }
            let shape = match shape {
                StrokeShape::RoundedRect { radius } => Shape::RoundedRectStroke {
                    radius: sanitize_radius(*radius),
                    width: *width,
                },
                StrokeShape::Ellipse => Shape::EllipseStroke { width: *width },
            };
            let _ = gradient;
            (Color::WHITE, shape)
        }
        LayerContent::Image { .. } => (Color::WHITE, Shape::RoundedRect { radius: 0.0 }),
        LayerContent::Gradient(gradient) => (
            Color::WHITE,
            match gradient.shape {
                GradientShape::RoundedRect => Shape::RoundedRect {
                    radius: sanitize_radius(gradient.radius),
                },
                GradientShape::Ellipse => Shape::Ellipse,
            },
        ),
        LayerContent::PathFill { .. }
        | LayerContent::PathStroke { .. }
        | LayerContent::Group(_) => return,
    };

    for y in start_y..end_y {
        for x in start_x..end_x {
            let center_x = x as f32 + 0.5;
            let center_y = y as f32 + 0.5;
            if let Some(clip) = layer.clip {
                if !clip_is_finite(clip)
                    || center_x < clip.left()
                    || center_x > clip.right()
                    || center_y < clip.top()
                    || center_y > clip.bottom()
                {
                    continue;
                }
            }

            let (local_x, local_y) = placement.target_to_local(center_x, center_y);
            let mut coverage = shape_coverage(local_x, local_y, bounds, shape);
            if coverage > 0.0 {
                if let Some(clip) = image_clip {
                    coverage = coverage.min(rounded_rect_clip_coverage(local_x, local_y, clip));
                }
            }
            if !(coverage > 0.0) {
                continue;
            }

            let mut source = if let Some(image) = &image {
                sample_image(image, bounds, local_x, local_y)
            } else if let Some((gradient, stops)) = &gradient {
                let parameter = gradient.geometry.parameter_at(bounds, local_x, local_y);
                crate::display::sample_gradient_stops(stops, parameter).to_array()
            } else {
                source_color.to_array()
            };
            source[3] = (source[3] * opacity * coverage).clamp(0.0, 1.0);
            if source[3] <= 0.0 {
                continue;
            }

            let index = canvas.index(x, y);
            canvas.pixels[index] = composite(canvas.pixels[index], source, layer.blend);
        }
    }
}


#[derive(Debug, Clone, Copy)]
enum PathPaint {
    Fill,
    Stroke(f32),
}

fn clip_allows(clip: Option<Rect>, center_x: f32, center_y: f32) -> bool {
    match clip {
        Some(clip) => {
            clip_is_finite(clip)
                && center_x >= clip.left()
                && center_x <= clip.right()
                && center_y >= clip.top()
                && center_y <= clip.bottom()
        }
        None => true,
    }
}

fn paint_path_layer(
    layer: &Layer,
    shape: &PathShape,
    mode: PathPaint,
    paint: &Paint,
    canvas: &mut Canvas,
    opacity: f32,
) {
    let bounds = layer.bounds;
    if !rect_is_finite(bounds) {
        return;
    }
    let stroke_half = match mode {
        PathPaint::Stroke(width) => {
            if !width.is_finite() || width <= 0.0 {
                return;
            }
            width * 0.5
        }
        PathPaint::Fill => 0.0,
    };
    let Some(placement) = Placement::new(bounds, layer.transform, layer.affine) else {
        return;
    };
    let local_aabb = expand_local_bounds(bounds, stroke_half + COVERAGE_AA_REACH);
    let target_aabb = placement.aabb(local_aabb);
    let Some((start_x, start_y, end_x, end_y)) =
        coverage_pixel_bounds(target_aabb, canvas.region)
    else {
        return;
    };
    let resolved_stops = match paint {
        Paint::Gradient(gradient) => Some(gradient.resolved_stops()),
        Paint::Solid(_) => None,
    };

    for y in start_y..end_y {
        for x in start_x..end_x {
            let center_x = x as f32 + 0.5;
            let center_y = y as f32 + 0.5;
            if !clip_allows(layer.clip, center_x, center_y) {
                continue;
            }
            let (local_x, local_y) = placement.target_to_local(center_x, center_y);
            let coverage = match mode {
                PathPaint::Fill => path_fill_coverage(shape, local_x, local_y),
                PathPaint::Stroke(width) => path_stroke_coverage(shape, width, local_x, local_y),
            };
            if !(coverage > 0.0) {
                continue;
            }
            let mut source = match paint {
                Paint::Solid(color) => sanitize_color(*color).to_array(),
                Paint::Gradient(gradient) => {
                    let parameter = gradient.geometry.parameter_at(bounds, local_x, local_y);
                    let stops = resolved_stops.as_deref().unwrap_or(&[]);
                    crate::display::sample_gradient_stops(stops, parameter).to_array()
                }
            };
            source[3] = (source[3] * opacity * coverage).clamp(0.0, 1.0);
            if source[3] <= 0.0 {
                continue;
            }
            let index = canvas.index(x, y);
            canvas.pixels[index] = composite(canvas.pixels[index], source, layer.blend);
        }
    }
}

fn distance_point_to_segment(x: f32, y: f32, a: Vec2, b: Vec2) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared > 1.0e-12 {
        (((x - a.x) * dx + (y - a.y) * dy) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let point_x = a.x + dx * t;
    let point_y = a.y + dy * t;
    let delta_x = x - point_x;
    let delta_y = y - point_y;
    let distance = (delta_x * delta_x + delta_y * delta_y).sqrt();
    if distance.is_finite() {
        distance
    } else {
        f32::INFINITY
    }
}

fn polygon_winding(points: &[Vec2], x: f32, y: f32) -> i32 {
    let count = points.len();
    if count < 3 {
        return 0;
    }
    let mut winding = 0i32;
    for index in 0..count {
        let a = points[index];
        let b = points[(index + 1) % count];
        let cross = (b.x - a.x) * (y - a.y) - (x - a.x) * (b.y - a.y);
        if a.y <= y {
            if b.y > y && cross > 0.0 {
                winding = winding.saturating_add(1);
            }
        } else if b.y <= y && cross < 0.0 {
            winding = winding.saturating_sub(1);
        }
    }
    winding
}

fn polygon_edge_distance(points: &[Vec2], x: f32, y: f32) -> f32 {
    let count = points.len();
    if count < 2 {
        return f32::INFINITY;
    }
    let mut nearest = f32::INFINITY;
    for index in 0..count {
        let a = points[index];
        let b = points[(index + 1) % count];
        let distance = distance_point_to_segment(x, y, a, b);
        if distance < nearest {
            nearest = distance;
        }
    }
    nearest
}

fn path_fill_coverage(shape: &PathShape, x: f32, y: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() || shape.contours.is_empty() {
        return 0.0;
    }
    let mut winding = 0i32;
    let mut nearest = f32::INFINITY;
    for contour in &shape.contours {
        if contour.points.len() < 3 {
            continue;
        }
        winding = winding.saturating_add(polygon_winding(&contour.points, x, y));
        let distance = polygon_edge_distance(&contour.points, x, y);
        if distance < nearest {
            nearest = distance;
        }
    }
    if !nearest.is_finite() {
        return 0.0;
    }
    let inside = match shape.fill_rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    };
    let signed = if inside { -nearest } else { nearest };
    (0.5 - signed).clamp(0.0, 1.0)
}

fn path_stroke_coverage(shape: &PathShape, width: f32, x: f32, y: f32) -> f32 {
    if !width.is_finite() || width <= 0.0 || !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let mut nearest = f32::INFINITY;
    for contour in &shape.contours {
        let count = contour.points.len();
        if count < 2 {
            continue;
        }
        let edge_count = if contour.closed { count } else { count - 1 };
        for index in 0..edge_count {
            let a = contour.points[index];
            let b = contour.points[(index + 1) % count];
            let distance = distance_point_to_segment(x, y, a, b);
            if distance < nearest {
                nearest = distance;
            }
        }
    }
    if !nearest.is_finite() {
        return 0.0;
    }
    ((width * 0.5 + 0.5) - nearest).clamp(0.0, 1.0)
}

fn mask_distance_coverage(distance: f32, feather: f32) -> f32 {
    if !distance.is_finite() {
        return if distance.is_sign_negative() { 1.0 } else { 0.0 };
    }
    if feather.is_finite() && feather > 0.0 {
        (0.5 - distance / feather).clamp(0.0, 1.0)
    } else {
        (0.5 - distance).clamp(0.0, 1.0)
    }
}

fn mask_shape_coverage(shape: &MaskShape, feather: f32, x: f32, y: f32) -> f32 {
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let distance = match shape {
        MaskShape::Rect {
            x: rect_x,
            y: rect_y,
            width,
            height,
            corner_radius,
        } => rounded_distance(
            x,
            y,
            Rect::new(*rect_x, *rect_y, *width, *height),
            sanitize_radius(*corner_radius),
        ),
        MaskShape::Ellipse { center, radii } => ellipse_distance(
            x,
            y,
            Rect::new(
                center.x - radii.x,
                center.y - radii.y,
                radii.x * 2.0,
                radii.y * 2.0,
            ),
        ),
        MaskShape::Polygon { points } => {
            if points.len() < 3 {
                return 0.0;
            }
            let inside = polygon_winding(points, x, y) != 0;
            let distance = polygon_edge_distance(points, x, y);
            if !distance.is_finite() {
                return 0.0;
            }
            if inside {
                -distance
            } else {
                distance
            }
        }
    };
    mask_distance_coverage(distance, feather)
}

fn single_mask_coverage(mask: &LayerMask, target_x: f32, target_y: f32) -> f32 {
    if !affine_is_finite(mask.affine) {
        return 0.0;
    }
    let Some(inverse) = mask.affine.inverse() else {
        return 0.0;
    };
    let point = inverse.transform_point(Vec2::new(target_x, target_y));
    let raw = mask_shape_coverage(&mask.shape, mask.feather, point.x, point.y);
    let inverted = if mask.invert { 1.0 - raw } else { raw };
    let opacity = if mask.opacity.is_finite() {
        mask.opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (inverted * opacity).clamp(0.0, 1.0)
}

fn mask_stack_coverage(masks: &[LayerMask], target_x: f32, target_y: f32) -> f32 {
    let mut combined = 0.0f32;
    let mut initialized = false;
    for mask in masks {
        let alpha = single_mask_coverage(mask, target_x, target_y);
        if !initialized {
            combined = alpha;
            initialized = true;
        } else {
            combined = match mask.mode {
                MaskCombine::Add => combined + alpha * (1.0 - combined),
                MaskCombine::Subtract => combined * (1.0 - alpha),
                MaskCombine::Intersect => combined * alpha,
            };
        }
        combined = combined.clamp(0.0, 1.0);
    }
    if initialized {
        combined
    } else {
        1.0
    }
}

fn apply_masks(canvas: &mut Canvas, masks: &[LayerMask]) {
    if masks.is_empty() {
        return;
    }
    let region = canvas.region;
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            let center_x = x as f32 + 0.5;
            let center_y = y as f32 + 0.5;
            let coverage = mask_stack_coverage(masks, center_x, center_y);
            let index = canvas.index(x, y);
            if coverage <= 0.0 {
                canvas.pixels[index] = [0.0; 4];
            } else if coverage < 1.0 {
                let alpha = (canvas.pixels[index][3] * coverage).clamp(0.0, 1.0);
                canvas.pixels[index][3] = alpha;
                if alpha <= 0.0 {
                    canvas.pixels[index] = [0.0; 4];
                }
            }
        }
    }
}

fn matte_coverage(pixel: [f32; 4], mode: MatteMode) -> f32 {
    let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
    let alpha = finite(pixel[3]).clamp(0.0, 1.0);
    let base = match mode {
        MatteMode::Alpha | MatteMode::AlphaInverted => alpha,
        MatteMode::Luma | MatteMode::LumaInverted => {
            let luma = 0.2126 * finite(pixel[0])
                + 0.7152 * finite(pixel[1])
                + 0.0722 * finite(pixel[2]);
            luma.clamp(0.0, 1.0) * alpha
        }
    }
    .clamp(0.0, 1.0);
    match mode {
        MatteMode::Alpha | MatteMode::Luma => base,
        MatteMode::AlphaInverted | MatteMode::LumaInverted => (1.0 - base).clamp(0.0, 1.0),
    }
}

fn apply_matte(target: &mut Canvas, matte: &Canvas, mode: MatteMode) {
    let region = target.region;
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            let coverage = matte_coverage(matte.pixels[matte.index(x, y)], mode);
            let index = target.index(x, y);
            if coverage <= 0.0 {
                target.pixels[index] = [0.0; 4];
            } else if coverage < 1.0 {
                let alpha = (target.pixels[index][3] * coverage).clamp(0.0, 1.0);
                target.pixels[index][3] = alpha;
                if alpha <= 0.0 {
                    target.pixels[index] = [0.0; 4];
                }
            }
        }
    }
}

/// Composite a region-sized offscreen buffer with the layer's opacity, blend
/// mode, and clip. The clip lives in target space, so it is evaluated on the
/// same pixel centres as the full render.
fn composite_offscreen(target: &mut Canvas, source: &Canvas, layer: &Layer, opacity: f32) {
    if let Some(clip) = layer.clip {
        if !clip_is_finite(clip) {
            return;
        }
    }
    let left = source.region.x.max(target.region.x);
    let top = source.region.y.max(target.region.y);
    let right = source.region.right().min(target.region.right());
    let bottom = source.region.bottom().min(target.region.bottom());
    for y in top..bottom {
        for x in left..right {
            let center_x = x as f32 + 0.5;
            let center_y = y as f32 + 0.5;
            if let Some(clip) = layer.clip {
                if center_x < clip.left()
                    || center_x > clip.right()
                    || center_y < clip.top()
                    || center_y > clip.bottom()
                {
                    continue;
                }
            }
            let mut pixel = source.pixels[source.index(x, y)];
            if !(pixel[3] > 0.0) {
                continue;
            }
            pixel[3] = (pixel[3] * opacity).clamp(0.0, 1.0);
            if pixel[3] <= 0.0 {
                continue;
            }
            let index = target.index(x, y);
            target.pixels[index] = composite(target.pixels[index], pixel, layer.blend);
        }
    }
}

/// Composite a bounded effect buffer, extrapolating the right/bottom tail
/// values that a target-sized box blur produces from floating-point sliding-sum
/// residuals. Values left of or above the effect support are exact zeros, and
/// values beyond the right/bottom support match the last computed column/row
/// (clamped inside the target). This preserves byte parity with the full-target
/// algorithm without allocating target-sized effect buffers.
fn composite_offscreen_bounded(
    target: &mut Canvas,
    source: &Canvas,
    layer: &Layer,
    opacity: f32,
    support: PixelRect,
) {
    if let Some(clip) = layer.clip {
        if !clip_is_finite(clip) {
            return;
        }
    }
    let mut left = support.x.max(target.region.x);
    let mut top = support.y.max(target.region.y);
    // Native blur/shadow tails extend one column/row past the bounded support
    // and clamp into the remaining right/bottom target. Plugin-only scratch
    // regions are exactly the support rectangle and must not replicate their
    // edge pixels across the rest of the target.
    let source_tail_x = source.region.right() > support.right();
    let source_tail_y = source.region.bottom() > support.bottom();
    let mut right = if source_tail_x {
        target.region.right()
    } else {
        target.region.right().min(support.right())
    };
    let mut bottom = if source_tail_y {
        target.region.bottom()
    } else {
        target.region.bottom().min(support.bottom())
    };
    if let Some(clip) = layer.clip {
        match pixel_bounds_in_target(clip, target.target_width, target.target_height) {
            Some(clip_bounds) => {
                left = left.max(clip_bounds.x);
                top = top.max(clip_bounds.y);
                right = right.min(clip_bounds.right());
                bottom = bottom.min(clip_bounds.bottom());
            }
            None => return,
        }
    }
    if left >= right || top >= bottom || source.region.is_empty() {
        return;
    }
    let source_right = source.region.right() - 1;
    let source_bottom = source.region.bottom() - 1;
    for y in top..bottom {
        let source_y = y.min(source_bottom);
        for x in left..right {
            let center_x = x as f32 + 0.5;
            let center_y = y as f32 + 0.5;
            if let Some(clip) = layer.clip {
                if center_x < clip.left()
                    || center_x > clip.right()
                    || center_y < clip.top()
                    || center_y > clip.bottom()
                {
                    continue;
                }
            }
            let source_x = x.min(source_right);
            let mut pixel = source.pixels[source.index(source_x, source_y)];
            if !(pixel[3] > 0.0) {
                continue;
            }
            pixel[3] = (pixel[3] * opacity).clamp(0.0, 1.0);
            if pixel[3] <= 0.0 {
                continue;
            }
            let index = target.index(x, y);
            target.pixels[index] = composite(target.pixels[index], pixel, layer.blend);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    RoundedRect { radius: f32 },
    Ellipse,
    RoundedRectStroke { radius: f32, width: f32 },
    EllipseStroke { width: f32 },
}

fn shape_coverage(x: f32, y: f32, bounds: Rect, shape: Shape) -> f32 {
    match shape {
        Shape::RoundedRect { radius } => {
            coverage_from_distance(rounded_distance(x, y, bounds, radius), 0.0)
        }
        Shape::Ellipse => coverage_from_distance(ellipse_distance(x, y, bounds), 0.0),
        Shape::RoundedRectStroke { radius, width } => {
            coverage_from_distance(rounded_distance(x, y, bounds, radius), width)
        }
        Shape::EllipseStroke { width } => {
            coverage_from_distance(ellipse_distance(x, y, bounds), width)
        }
    }
}

/// Coverage of an inside stroke band: the shape minus the same shape inset by
/// `width` (approximated by offsetting the signed distance).
fn coverage_from_distance(distance: f32, stroke_width: f32) -> f32 {
    if distance.is_nan() || !stroke_width.is_finite() {
        return 0.0;
    }
    let outer = (0.5 - distance).clamp(0.0, 1.0);
    if stroke_width <= 0.0 {
        return outer;
    }
    let inner = (0.5 - distance - stroke_width).clamp(0.0, 1.0);
    (outer - inner).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Copy)]
struct Placement {
    affine: Affine,
    inverse: Affine,
}

impl Placement {
    fn new(bounds: Rect, transform: Transform, affine: Option<Affine>) -> Option<Self> {
        let affine = affine.unwrap_or_else(|| Affine::from_transform(bounds, transform));
        if !affine_is_finite(affine) {
            return None;
        }
        let inverse = affine.inverse()?;
        if !affine_is_finite(inverse) {
            return None;
        }
        Some(Self { affine, inverse })
    }

    fn target_to_local(&self, x: f32, y: f32) -> (f32, f32) {
        let point = self.inverse.transform_point(Vec2::new(x, y));
        (point.x, point.y)
    }

    fn aabb(&self, bounds: Rect) -> Rect {
        self.affine.transform_rect(bounds)
    }
}

fn affine_is_finite(affine: Affine) -> bool {
    affine.m11.is_finite()
        && affine.m12.is_finite()
        && affine.m21.is_finite()
        && affine.m22.is_finite()
        && affine.tx.is_finite()
        && affine.ty.is_finite()
}

fn rect_is_finite(rect: Rect) -> bool {
    rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite() && rect.height.is_finite()
}

fn clip_is_finite(clip: Rect) -> bool {
    rect_is_finite(clip)
}

fn sanitize_radius(radius: f32) -> f32 {
    if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    }
}

fn sanitize_color(color: Color) -> Color {
    if color.r.is_finite()
        && color.g.is_finite()
        && color.b.is_finite()
        && color.a.is_finite()
    {
        color
    } else {
        Color::TRANSPARENT
    }
}

fn pixel_bounds(bounds: Rect, region: PixelRect) -> Option<(u32, u32, u32, u32)> {
    if !rect_is_finite(bounds) {
        return None;
    }
    let region_left = region.x as f32;
    let region_top = region.y as f32;
    let region_right = region.right() as f32;
    let region_bottom = region.bottom() as f32;
    let start_x = bounds.left().floor().clamp(region_left, region_right) as u32;
    let start_y = bounds.top().floor().clamp(region_top, region_bottom) as u32;
    let end_x = bounds.right().ceil().clamp(region_left, region_right) as u32;
    let end_y = bounds.bottom().ceil().clamp(region_top, region_bottom) as u32;
    if start_x >= end_x || start_y >= end_y {
        return None;
    }
    Some((start_x, start_y, end_x, end_y))
}

fn rounded_rect_clip_coverage(x: f32, y: f32, clip: RoundedRectClip) -> f32 {
    coverage_from_distance(
        rounded_rect_clip_distance(x, y, clip.bounds, clip.corner_radii),
        0.0,
    )
}

/// Signed distance to a rounded rectangle with independent corner radii in
/// CSS order (top-left, top-right, bottom-right, bottom-left). Matches the
/// WGSL `rounded_box_radii_distance` used by the GPU paint shader.
fn rounded_rect_clip_distance(x: f32, y: f32, bounds: Rect, radii: CornerRadii) -> f32 {
    let half_width = bounds.width * 0.5;
    let half_height = bounds.height * 0.5;
    if !(half_width > 0.0) || !(half_height > 0.0) {
        return f32::INFINITY;
    }
    let center_x = bounds.x + half_width;
    let center_y = bounds.y + half_height;
    let px = x - center_x;
    let py = y - center_y;
    let max_radius = half_width.min(half_height);
    let requested = if px >= 0.0 {
        if py >= 0.0 {
            radii.bottom_right
        } else {
            radii.top_right
        }
    } else if py >= 0.0 {
        radii.bottom_left
    } else {
        radii.top_left
    };
    let radius = if requested.is_finite() {
        requested.clamp(0.0, max_radius)
    } else {
        0.0
    };
    let qx = px.abs() - (half_width - radius);
    let qy = py.abs() - (half_height - radius);
    let outside_x = qx.max(0.0);
    let outside_y = qy.max(0.0);
    (outside_x * outside_x + outside_y * outside_y).sqrt() + qx.max(qy).min(0.0) - radius
}

fn rounded_distance(x: f32, y: f32, bounds: Rect, radius: f32) -> f32 {
    let half_width = bounds.width * 0.5;
    let half_height = bounds.height * 0.5;
    if !(half_width > 0.0) || !(half_height > 0.0) {
        return f32::INFINITY;
    }
    let center_x = bounds.x + half_width;
    let center_y = bounds.y + half_height;
    let radius = radius.clamp(0.0, half_width.min(half_height));
    let qx = (x - center_x).abs() - (half_width - radius);
    let qy = (y - center_y).abs() - (half_height - radius);
    let outside_x = qx.max(0.0);
    let outside_y = qy.max(0.0);
    (outside_x * outside_x + outside_y * outside_y).sqrt() + qx.max(qy).min(0.0) - radius
}

/// First-order signed distance of the ellipse inscribed in `bounds`:
/// `f / |grad f|` with `f = (x / rx)^2 + (y / ry)^2 - 1`.
fn ellipse_distance(x: f32, y: f32, bounds: Rect) -> f32 {
    let rx = bounds.width * 0.5;
    let ry = bounds.height * 0.5;
    if !(rx > 0.0) || !(ry > 0.0) {
        return f32::INFINITY;
    }
    let dx = x - (bounds.x + rx);
    let dy = y - (bounds.y + ry);
    let nx = dx / rx;
    let ny = dy / ry;
    let implicit = nx * nx + ny * ny - 1.0;
    let gx = 2.0 * dx / (rx * rx);
    let gy = 2.0 * dy / (ry * ry);
    let gradient = (gx * gx + gy * gy).sqrt();
    if gradient > 1.0e-6 {
        implicit / gradient
    } else if implicit < 0.0 {
        -1.0
    } else {
        1.0
    }
}

// ---------------------------------------------------------------------------
// Effects
// ---------------------------------------------------------------------------

fn apply_effects(
    mut pixels: Vec<[f32; 4]>,
    effects: &[LayerEffect],
    region: PixelRect,
    target_width: u32,
    target_height: u32,
) -> Vec<[f32; 4]> {
    let width = region.width as usize;
    let height = region.height as usize;
    if effects.is_empty() || width == 0 || height == 0 {
        return pixels;
    }
    for effect in effects {
        match *effect {
            LayerEffect::Blur { radius } => blur_rgba(&mut pixels, width, height, radius),
            LayerEffect::Shadow { color, offset, blur } => {
                pixels = composite_shadow(
                    &pixels,
                    width,
                    height,
                    color,
                    offset,
                    blur,
                    region.x,
                    region.y,
                    target_width,
                    target_height,
                );
            }
            LayerEffect::ColorAdjust {
                brightness,
                contrast,
                saturation,
            } => apply_color_adjust(&mut pixels, brightness, contrast, saturation),
            LayerEffect::Glow {
                color,
                radius,
                intensity,
            } => {
                pixels = composite_glow(&pixels, width, height, color, radius, intensity);
            }
        }
    }
    pixels
}

fn sanitize_unit_or_neutral(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        1.0
    }
}

/// Apply linear working-space brightness, contrast, and Rec.709 saturation to
/// straight-alpha pixels. RGB is clamped per effect; alpha is unchanged.
fn apply_color_adjust(
    pixels: &mut [[f32; 4]],
    brightness: f32,
    contrast: f32,
    saturation: f32,
) {
    let brightness = sanitize_unit_or_neutral(brightness);
    let contrast = sanitize_unit_or_neutral(contrast);
    let saturation = sanitize_unit_or_neutral(saturation);
    for pixel in pixels.iter_mut() {
        let red = (pixel[0] * brightness - 0.5) * contrast + 0.5;
        let green = (pixel[1] * brightness - 0.5) * contrast + 0.5;
        let blue = (pixel[2] * brightness - 0.5) * contrast + 0.5;
        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        pixel[0] = (luma + (red - luma) * saturation).clamp(0.0, 1.0);
        pixel[1] = (luma + (green - luma) * saturation).clamp(0.0, 1.0);
        pixel[2] = (luma + (blue - luma) * saturation).clamp(0.0, 1.0);
        pixel[3] = pixel[3].clamp(0.0, 1.0);
    }
}

/// Composite a tinted, intensity-scaled blur of the content alpha behind the
/// content (zero-offset glow).
fn composite_glow(
    content: &[[f32; 4]],
    width: usize,
    height: usize,
    color: Color,
    radius: f32,
    intensity: f32,
) -> Vec<[f32; 4]> {
    let mut mask: Vec<f32> = content
        .iter()
        .map(|pixel| pixel[3].clamp(0.0, 1.0))
        .collect();
    blur_alpha(&mut mask, width, height, radius);
    let color = sanitize_color(color);
    let red = color.r.clamp(0.0, 1.0);
    let green = color.g.clamp(0.0, 1.0);
    let blue = color.b.clamp(0.0, 1.0);
    let tint = color.a.clamp(0.0, 1.0);
    let intensity = if intensity.is_finite() {
        intensity.max(0.0)
    } else {
        0.0
    };
    let mut output = Vec::with_capacity(content.len());
    for (index, pixel) in content.iter().enumerate() {
        let halo_alpha = (mask[index].clamp(0.0, 1.0) * tint * intensity).clamp(0.0, 1.0);
        let glow = [red, green, blue, halo_alpha];
        output.push(composite(glow, *pixel, BlendMode::Normal));
    }
    output
}

/// Replace `content` with `content` composited over its blurred, tinted,
/// offset alpha mask. The shadow is drawn behind the content.
#[allow(clippy::too_many_arguments)]
fn composite_shadow(
    content: &[[f32; 4]],
    width: usize,
    height: usize,
    color: Color,
    offset: Vec2,
    blur: f32,
    region_x: u32,
    region_y: u32,
    target_width: u32,
    target_height: u32,
) -> Vec<[f32; 4]> {
    let mut mask: Vec<f32> = content
        .iter()
        .map(|pixel| pixel[3].clamp(0.0, 1.0))
        .collect();
    blur_alpha(&mut mask, width, height, blur);

    let dx = quantize_offset(offset.x);
    let dy = quantize_offset(offset.y);
    let color = sanitize_color(color);
    let red = color.r.clamp(0.0, 1.0);
    let green = color.g.clamp(0.0, 1.0);
    let blue = color.b.clamp(0.0, 1.0);
    let tint = color.a.clamp(0.0, 1.0);

    let region_x = i64::from(region_x);
    let region_y = i64::from(region_y);
    let target_width = i64::from(target_width);
    let target_height = i64::from(target_height);
    let mut output = Vec::with_capacity(content.len());
    for y in 0..height {
        for x in 0..width {
            // Coordinates are checked against the full target first (matching
            // the target-sized kernel). Inside the target, a bounded region
            // clamps reads past its right/bottom edge to the stored tail
            // column/row; reads to its left/top are known zeros.
            let global_x = region_x + x as i64 - dx;
            let global_y = region_y + y as i64 - dy;
            let shadow_mask = if global_x >= 0
                && global_x < target_width
                && global_y >= 0
                && global_y < target_height
            {
                let local_x = global_x - region_x;
                let local_y = global_y - region_y;
                if local_x < 0 || local_y < 0 {
                    0.0
                } else {
                    let source_x = (local_x as usize).min(width - 1);
                    let source_y = (local_y as usize).min(height - 1);
                    mask[(source_y * width) + source_x]
                }
            } else {
                0.0
            };
            let shadow = [
                red,
                green,
                blue,
                (shadow_mask * tint).clamp(0.0, 1.0),
            ];
            output.push(composite(shadow, content[(y * width) + x], BlendMode::Normal));
        }
    }
    output
}

fn quantize_offset(value: f32) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(-1_000_000.0, 1_000_000.0) as i64
}

fn blur_alpha(mask: &mut [f32], width: usize, height: usize, radius: f32) {
    let box_radius = box_radius(radius);
    if box_radius == 0 {
        return;
    }
    let mut temporary = vec![0.0f32; mask.len()];
    for _ in 0..3 {
        box_blur_horizontal(mask, &mut temporary, width, height, box_radius);
        box_blur_vertical(&temporary, mask, width, height, box_radius);
    }
}

/// Blur premultiplied colour and alpha so transparent pixels do not leak
/// colour into the result.
///
/// Channels are blurred one at a time (premultiplied RGB, then alpha) so the
/// temporary footprint stays at two full-target `f32` planes instead of one
/// plane per channel.
fn blur_rgba(pixels: &mut [[f32; 4]], width: usize, height: usize, radius: f32) {
    let box_radius = box_radius(radius);
    if box_radius == 0 || pixels.is_empty() {
        return;
    }
    let count = pixels.len();
    let mut plane = vec![0.0f32; count];
    let mut temporary = vec![0.0f32; count];
    for channel in 0..4 {
        for (index, pixel) in pixels.iter().enumerate() {
            let alpha = pixel[3].clamp(0.0, 1.0);
            plane[index] = if channel == 3 {
                alpha
            } else {
                pixel[channel] * alpha
            };
        }
        for _ in 0..3 {
            box_blur_horizontal(&plane, &mut temporary, width, height, box_radius);
            box_blur_vertical(&temporary, &mut plane, width, height, box_radius);
        }
        for (index, pixel) in pixels.iter_mut().enumerate() {
            pixel[channel] = plane[index];
        }
    }
    for pixel in pixels.iter_mut() {
        let alpha = pixel[3].clamp(0.0, 1.0);
        if alpha <= 1.0e-5 {
            *pixel = [0.0; 4];
        } else {
            *pixel = [
                (pixel[0] / alpha).clamp(0.0, 1.0),
                (pixel[1] / alpha).clamp(0.0, 1.0),
                (pixel[2] / alpha).clamp(0.0, 1.0),
                alpha,
            ];
        }
    }
}

/// Quantize a blur radius (target pixels) to an integer box radius.
///
/// `sigma = radius / 2`; three box passes of integer radius `r` have variance
/// `r^2 + r`, so `r = round((sqrt(1 + 4 * sigma^2) - 1) / 2)`. Any positive
/// radius gets at least one box pass; the radius is clamped to
/// [`crate::MAX_BLUR_RADIUS`] and the pass radius to [`MAX_BOX_RADIUS`].
fn box_radius(radius: f32) -> usize {
    if radius.is_nan() {
        return 0;
    }
    let radius = radius.clamp(0.0, crate::MAX_BLUR_RADIUS);
    if radius <= 0.0 {
        return 0;
    }
    let sigma = radius * 0.5;
    let quantized = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) * 0.5).round();
    if quantized < 1.0 {
        1
    } else {
        (quantized as usize).min(MAX_BOX_RADIUS)
    }
}

fn box_blur_horizontal(
    source: &[f32],
    destination: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
) {
    let radius = radius as isize;
    let window = (2 * radius + 1) as f32;
    for y in 0..height {
        let row = y * width;
        let mut sum = 0.0f32;
        for offset in -radius..=radius {
            sum += source[row + clamped_index(offset, width)];
        }
        for x in 0..width {
            destination[row + x] = sum / window;
            let remove = clamped_index(x as isize - radius, width);
            let add = clamped_index(x as isize + radius + 1, width);
            sum += source[row + add] - source[row + remove];
        }
    }
}

fn box_blur_vertical(
    source: &[f32],
    destination: &mut [f32],
    width: usize,
    height: usize,
    radius: usize,
) {
    let radius = radius as isize;
    let window = (2 * radius + 1) as f32;
    for x in 0..width {
        let mut sum = 0.0f32;
        for offset in -radius..=radius {
            sum += source[(clamped_index(offset, height) * width) + x];
        }
        for y in 0..height {
            destination[(y * width) + x] = sum / window;
            let remove = clamped_index(y as isize - radius, height);
            let add = clamped_index(y as isize + radius + 1, height);
            sum += source[(add * width) + x] - source[(remove * width) + x];
        }
    }
}

fn clamped_index(index: isize, length: usize) -> usize {
    if index < 0 {
        0
    } else {
        (index as usize).min(length - 1)
    }
}

fn composite(destination: [f32; 4], source: [f32; 4], blend: BlendMode) -> [f32; 4] {
    let source_alpha = source[3].clamp(0.0, 1.0);
    let destination_alpha = destination[3].clamp(0.0, 1.0);
    if source_alpha <= 0.0 {
        return destination;
    }
    let output_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
    if output_alpha <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }

    let mut output = [0.0; 4];
    for channel in 0..3 {
        let blended = blend_channel(destination[channel], source[channel], blend);
        let mixed = (1.0 - destination_alpha) * source[channel]
            + destination_alpha * blended;
        let premultiplied = source_alpha * mixed
            + destination_alpha * (1.0 - source_alpha) * destination[channel];
        output[channel] = (premultiplied / output_alpha).clamp(0.0, 1.0);
    }
    output[3] = output_alpha.clamp(0.0, 1.0);
    output
}

fn blend_channel(destination: f32, source: f32, blend: BlendMode) -> f32 {
    match blend {
        BlendMode::Normal => source,
        BlendMode::Multiply => destination * source,
        BlendMode::Screen => destination + source - destination * source,
        BlendMode::Add => (destination + source).min(1.0),
        BlendMode::Overlay => {
            if destination <= 0.5 {
                2.0 * destination * source
            } else {
                1.0 - 2.0 * (1.0 - destination) * (1.0 - source)
            }
        }
    }
}

struct LinearImage {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

impl LinearImage {
    fn from_frame(frame: &Arc<Frame>) -> Self {
        let mut pixels = Vec::with_capacity(frame.pixels().len() / 4);
        for chunk in frame.pixels().chunks_exact(4) {
            let color = Color::from_srgba8(chunk[0], chunk[1], chunk[2], chunk[3]);
            pixels.push(color.to_array());
        }
        Self {
            width: frame.width(),
            height: frame.height(),
            pixels,
        }
    }

    fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 {
            return [0.0; 4];
        }
        let x = x.clamp(0.0, (self.width - 1) as f32);
        let y = y.clamp(0.0, (self.height - 1) as f32);
        let x0 = x.floor() as u32;
        let y0 = y.floor() as u32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = x - x0 as f32;
        let ty = y - y0 as f32;
        let top_left = self.pixels[(y0 * self.width + x0) as usize];
        let top_right = self.pixels[(y0 * self.width + x1) as usize];
        let bottom_left = self.pixels[(y1 * self.width + x0) as usize];
        let bottom_right = self.pixels[(y1 * self.width + x1) as usize];
        let mut result = [0.0; 4];
        for channel in 0..4 {
            let top = top_left[channel] * (1.0 - tx) + top_right[channel] * tx;
            let bottom = bottom_left[channel] * (1.0 - tx) + bottom_right[channel] * tx;
            result[channel] = top * (1.0 - ty) + bottom * ty;
        }
        result
    }
}

fn sample_image(image: &LinearImage, bounds: Rect, local_x: f32, local_y: f32) -> [f32; 4] {
    let u = (local_x - bounds.x) / bounds.width;
    let v = (local_y - bounds.y) / bounds.height;
    let x = u * image.width as f32 - 0.5;
    let y = v * image.height as f32 - 0.5;
    image.sample(x, y)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use ninocut_core::{BlendMode, Color, NodeId, Rect, Transform};

    use super::CpuRenderer;
    use crate::display::{
        DisplayList, Layer, LayerEffect, LayerMatte, LayerPluginEffect, MatteMode,
    };
    use crate::{
        Backend, Frame, PluginEffectContext, PluginEffectHost, RenderError, RenderResult, Renderer,
    };

    fn id(value: &str) -> NodeId {
        NodeId::new(value).unwrap()
    }

    fn opaque(r: u8, g: u8, b: u8) -> Color {
        Color::from_srgba8(r, g, b, 255)
    }

    #[test]
    fn renders_solid_rectangles_at_integer_pixels() {
        let list = DisplayList::new(4, 4).with_layer(Layer::solid(
            id("rect"),
            Rect::new(1.0, 1.0, 2.0, 2.0),
            Color::from_srgba8(255, 0, 0, 255),
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(1, 1), Some([255, 0, 0, 255]));
        assert_eq!(frame.pixel(2, 2), Some([255, 0, 0, 255]));
        assert_eq!(frame.pixel(0, 0), Some([0, 0, 0, 0]));
    }

    #[test]
    fn composites_alpha_over_background() {
        let list = DisplayList::new(4, 4)
            .with_background(Color::from_srgba8(0, 0, 255, 255))
            .with_layer(
                Layer::solid(
                    id("red"),
                    Rect::new(0.0, 0.0, 4.0, 4.0),
                    Color::from_srgba8(255, 0, 0, 255),
                )
                .with_opacity(0.5),
            );
        let frame = CpuRenderer::render(&list).unwrap();
        let pixel = frame.pixel(2, 2).unwrap();
        assert_eq!(pixel[3], 255);
        assert!(pixel[0] > 170 && pixel[0] < 200, "red was {}", pixel[0]);
        assert!(pixel[2] > 170 && pixel[2] < 200, "blue was {}", pixel[2]);
    }

    #[test]
    fn applies_target_space_clips() {
        let list = DisplayList::new(4, 4).with_layer(
            Layer::solid(
                id("strip"),
                Rect::new(0.0, 0.0, 4.0, 4.0),
                Color::from_srgba8(255, 255, 255, 255),
            )
            .with_clip(Rect::new(0.0, 0.0, 2.0, 4.0)),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(1, 1).unwrap()[3], 255);
        assert_eq!(frame.pixel(3, 1).unwrap()[3], 0);
    }

    #[test]
    fn applies_translation_and_scale() {
        let list = DisplayList::new(6, 6).with_layer(
            Layer::solid(
                id("scaled"),
                Rect::new(0.0, 0.0, 2.0, 2.0),
                Color::from_srgba8(0, 255, 0, 255),
            )
            .with_transform(Transform {
                position: ninocut_core::Vec3::new(2.0, 1.0, 0.0),
                scale: ninocut_core::Vec3::new(2.0, 2.0, 1.0),
                ..Transform::identity()
            }),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(3, 2).unwrap()[3], 255);
        assert_eq!(frame.pixel(4, 3).unwrap()[3], 255);
        assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);
    }

    #[test]
    fn renders_images() {
        let image = Arc::new(Frame::filled(2, 2, Color::from_srgba8(0, 255, 0, 255)).unwrap());
        let list = DisplayList::new(4, 4).with_layer(Layer::image(
            id("image"),
            Rect::new(0.0, 0.0, 4.0, 4.0),
            image,
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(2, 2), Some([0, 255, 0, 255]));
    }

    #[test]
    fn offscreen_and_clipped_images_match_background_only_output() {
        let background = Color::from_srgba8(10, 20, 30, 255);
        let expected =
            CpuRenderer::render(&DisplayList::new(8, 8).with_background(background)).unwrap();
        let image = Arc::new(
            Frame::from_rgba8(
                2,
                2,
                vec![
                    255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 255, 255, 255, 0,
                ],
            )
            .unwrap(),
        );

        // Entirely outside the target region: placement coverage bounds are empty.
        let offscreen = DisplayList::new(8, 8)
            .with_background(background)
            .with_layer(Layer::image(
                id("offscreen-image"),
                Rect::new(12.0, 12.0, 4.0, 4.0),
                image.clone(),
            ));
        assert_eq!(
            CpuRenderer::render(&offscreen).unwrap().pixels(),
            expected.pixels()
        );

        // Inside the target but clipped away by the target-space clip.
        let clipped = DisplayList::new(8, 8)
            .with_background(background)
            .with_layer(
                Layer::image(
                    id("clipped-image"),
                    Rect::new(0.0, 0.0, 4.0, 4.0),
                    image,
                )
                .with_clip(Rect::new(12.0, 12.0, 4.0, 4.0)),
            );
        assert_eq!(
            CpuRenderer::render(&clipped).unwrap().pixels(),
            expected.pixels()
        );
    }

    #[test]
    fn multiply_blend_darkens() {
        let list = DisplayList::new(2, 2)
            .with_background(Color::from_srgba8(128, 128, 128, 255))
            .with_layer(
                Layer::solid(
                    id("tint"),
                    Rect::new(0.0, 0.0, 2.0, 2.0),
                    Color::from_srgba8(128, 128, 128, 255),
                )
                .with_blend(BlendMode::Multiply),
            );
        let frame = CpuRenderer::render(&list).unwrap();
        let pixel = frame.pixel(1, 1).unwrap();
        assert!(pixel[0] < 80, "multiply should be darker, got {}", pixel[0]);
    }

    #[test]
    fn repeated_renders_are_identical() {
        let list = DisplayList::new(8, 8)
            .with_background(Color::from_srgba8(10, 20, 30, 255))
            .with_layer(Layer::rounded(
                id("card"),
                Rect::new(1.0, 1.0, 6.0, 6.0),
                Color::from_srgba8(200, 100, 50, 200),
                2.0,
            ));
        let first = CpuRenderer::render(&list).unwrap();
        let second = CpuRenderer::render(&list).unwrap();
        assert_eq!(first.content_hash(), second.content_hash());
    }

    #[test]
    fn renders_filled_ellipses_with_antialiased_edges() {
        let list = DisplayList::new(32, 32).with_layer(Layer::ellipse(
            id("ellipse"),
            Rect::new(4.5, 4.5, 25.0, 25.0),
            opaque(255, 0, 0),
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(17, 17), Some([255, 0, 0, 255]));
        // Pixel centers that fall exactly on the left edge are partially
        // covered by the documented 0.5-pixel-wide coverage ramp.
        let edge = frame.pixel(4, 16).unwrap()[3];
        assert!((100..=160).contains(&edge), "edge alpha was {edge}");
        assert_eq!(frame.pixel(3, 16).unwrap()[3], 0);
    }

    #[test]
    fn ellipse_corners_stay_transparent() {
        let list = DisplayList::new(32, 32).with_layer(Layer::ellipse(
            id("circle"),
            Rect::new(4.0, 4.0, 24.0, 24.0),
            Color::WHITE,
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(4, 4).unwrap()[3], 0);
        assert_eq!(frame.pixel(27, 27).unwrap()[3], 0);
        assert_eq!(frame.pixel(4, 27).unwrap()[3], 0);
        assert_eq!(frame.pixel(16, 16).unwrap()[3], 255);
    }

    #[test]
    fn strokes_are_inside_the_outline() {
        let list = DisplayList::new(24, 24).with_layer(Layer::stroke(
            id("stroke"),
            Rect::new(4.0, 4.0, 16.0, 16.0),
            Color::WHITE,
            2.0,
            crate::StrokeShape::RoundedRect { radius: 0.0 },
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        // Inside band: x in [4, 6).
        assert_eq!(frame.pixel(4, 12).unwrap()[3], 255);
        assert_eq!(frame.pixel(5, 12).unwrap()[3], 255);
        // No stroke outside the bounds.
        assert_eq!(frame.pixel(3, 12).unwrap()[3], 0);
        // No stroke in the interior.
        assert_eq!(frame.pixel(12, 12).unwrap()[3], 0);
    }

    #[test]
    fn wide_strokes_cover_the_whole_shape_without_panicking() {
        for width in [16.0, 64.0, 1.0e9] {
            let list = DisplayList::new(24, 24).with_layer(Layer::stroke(
                id("stroke"),
                Rect::new(4.0, 4.0, 16.0, 16.0),
                Color::WHITE,
                width,
                crate::StrokeShape::RoundedRect { radius: 0.0 },
            ));
            let frame = CpuRenderer::render(&list).unwrap();
            assert_eq!(frame.pixel(12, 12).unwrap()[3], 255);
            assert_eq!(frame.pixel(3, 12).unwrap()[3], 0);
        }
    }

    #[test]
    fn rounded_strokes_follow_the_corner_radius() {
        let list = DisplayList::new(24, 24).with_layer(Layer::stroke(
            id("pill"),
            Rect::new(4.0, 4.0, 16.0, 16.0),
            Color::WHITE,
            2.0,
            crate::StrokeShape::RoundedRect { radius: 8.0 },
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(5, 5).unwrap()[3], 0);
        assert_eq!(frame.pixel(12, 5).unwrap()[3], 255);
        assert_eq!(frame.pixel(12, 12).unwrap()[3], 0);
    }

    #[test]
    fn ellipse_strokes_are_inside_and_antialiased() {
        let list = DisplayList::new(32, 32).with_layer(Layer::stroke(
            id("ring"),
            Rect::new(4.0, 4.0, 24.0, 24.0),
            Color::WHITE,
            3.0,
            crate::StrokeShape::Ellipse,
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        // x = 5.5 is one pixel inside the left edge at the vertical center.
        assert!(frame.pixel(5, 16).unwrap()[3] > 200);
        assert_eq!(frame.pixel(16, 16).unwrap()[3], 0);
        assert_eq!(frame.pixel(3, 16).unwrap()[3], 0);
    }

    #[test]
    fn shadows_are_offset_tinted_and_behind_the_content() {
        let list = DisplayList::new(24, 12).with_layer(
            Layer::solid(id("card"), Rect::new(2.0, 2.0, 6.0, 6.0), Color::WHITE)
                .with_effect(LayerEffect::Shadow {
                    color: Color::from_srgba8(0, 0, 0, 255),
                    offset: ninocut_core::Vec2::new(8.0, 0.0),
                    blur: 0.0,
                }),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        // Content stays opaque white.
        assert_eq!(frame.pixel(4, 4), Some([255, 255, 255, 255]));
        // Shadow (6 px wide, shifted by 8) covers x in [10, 16).
        assert_eq!(frame.pixel(10, 4), Some([0, 0, 0, 255]));
        assert_eq!(frame.pixel(15, 4), Some([0, 0, 0, 255]));
        assert_eq!(frame.pixel(16, 4).unwrap()[3], 0);
        assert_eq!(frame.pixel(1, 4).unwrap()[3], 0);
    }

    #[test]
    fn shadow_alpha_respects_the_shadow_color_alpha() {
        let list = DisplayList::new(24, 12).with_layer(
            Layer::solid(id("card"), Rect::new(2.0, 2.0, 6.0, 6.0), Color::WHITE).with_effect(
                LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.5),
                    offset: ninocut_core::Vec2::new(8.0, 0.0),
                    blur: 0.0,
                },
            ),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        let shadow = frame.pixel(12, 4).unwrap()[3];
        assert!((120..=135).contains(&shadow), "shadow alpha was {shadow}");
    }

    #[test]
    fn blur_spreads_edges_and_keeps_the_core_opaque() {
        let list = DisplayList::new(64, 64).with_layer(
            Layer::solid(id("card"), Rect::new(16.0, 16.0, 32.0, 32.0), Color::WHITE)
                .with_effect(LayerEffect::Blur { radius: 8.0 }),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(32, 32).unwrap()[3], 255);
        let soft = frame.pixel(15, 32).unwrap()[3];
        assert!(soft > 0 && soft < 255, "edge alpha was {soft}");
        assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);
    }

    #[test]
    fn effects_respect_clips_and_the_render_target() {
        let list = DisplayList::new(32, 16).with_layer(
            Layer::solid(id("card"), Rect::new(2.0, 2.0, 4.0, 4.0), Color::WHITE)
                .with_effect(LayerEffect::Shadow {
                    color: Color::BLACK.with_alpha(1.0),
                    offset: ninocut_core::Vec2::new(6.0, 0.0),
                    blur: 2.0,
                })
                .with_clip(Rect::new(0.0, 0.0, 10.0, 16.0)),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        // Inside the clip, right of the content: the shadow is visible.
        assert!(frame.pixel(8, 4).unwrap()[3] > 0);
        // Outside the clip: nothing, even though the shadow would reach it.
        assert_eq!(frame.pixel(10, 4).unwrap()[3], 0);
        assert_eq!(frame.pixel(11, 4).unwrap()[3], 0);
    }

    #[test]
    fn effects_do_not_leak_outside_the_render_target() {
        let list = DisplayList::new(16, 16).with_layer(
            Layer::solid(id("edge"), Rect::new(12.0, 4.0, 4.0, 4.0), Color::WHITE).with_effect(
                LayerEffect::Shadow {
                    color: Color::BLACK.with_alpha(1.0),
                    offset: ninocut_core::Vec2::new(64.0, -64.0),
                    blur: 4.0,
                },
            ),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        // The shadow's entire mass moved off-target; only the content remains.
        assert_eq!(frame.pixel(13, 5), Some([255, 255, 255, 255]));
        assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);
        assert_eq!(frame.pixel(15, 15).unwrap()[3], 0);
    }

    #[test]
    fn effects_are_applied_to_combined_group_content() {
        let group = Layer::group(
            id("badge"),
            vec![
                Layer::ellipse(
                    id("badge-fill"),
                    Rect::new(8.0, 8.0, 24.0, 24.0),
                    Color::from_srgba8(255, 0, 0, 255),
                ),
                Layer::stroke(
                    id("badge-stroke"),
                    Rect::new(8.0, 8.0, 24.0, 24.0),
                    Color::WHITE,
                    2.0,
                    crate::StrokeShape::Ellipse,
                ),
            ],
        )
        .with_effect(LayerEffect::Blur { radius: 6.0 });
        let list = DisplayList::new(40, 40).with_layer(group);
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(20, 20).unwrap()[3], 255);
        // The blur spreads the composed fill + stroke outside the shape.
        assert!(frame.pixel(6, 20).unwrap()[3] > 0);
    }

    #[test]
    fn effect_renders_are_deterministic() {
        let list = DisplayList::new(32, 32)
            .with_background(Color::from_srgba8(10, 20, 30, 255))
            .with_layer(
                Layer::ellipse(
                    id("blob"),
                    Rect::new(6.0, 6.0, 18.0, 18.0),
                    Color::from_srgba8(200, 100, 50, 220),
                )
                .with_effects(vec![
                    LayerEffect::Blur { radius: 5.0 },
                    LayerEffect::Shadow {
                        color: Color::BLACK.with_alpha(0.6),
                        offset: ninocut_core::Vec2::new(3.0, -2.0),
                        blur: 4.0,
                    },
                ]),
            );
        let first = CpuRenderer::render(&list).unwrap();
        let second = CpuRenderer::render(&list).unwrap();
        assert_eq!(first.pixels(), second.pixels());
    }

    fn gradient_stops(
        values: &[(Color, Option<f32>)],
    ) -> Vec<crate::display::GradientStop> {
        values
            .iter()
            .map(|(color, position)| crate::display::GradientStop {
                color: *color,
                position: *position,
            })
            .collect()
    }

    fn gradient_layer(
        name: &str,
        bounds: Rect,
        geometry: crate::display::GradientGeometry,
        stops: Vec<crate::display::GradientStop>,
    ) -> Layer {
        Layer::gradient(
            id(name),
            bounds,
            crate::display::Gradient::new(geometry, stops),
        )
    }

    #[test]
    fn linear_gradients_follow_css_angles() {
        use crate::display::GradientGeometry;

        // 90deg points to the right: first stop on the left edge, last on the
        // right edge.
        let horizontal = DisplayList::new(64, 16).with_layer(gradient_layer(
            "horizontal",
            Rect::new(0.0, 0.0, 64.0, 16.0),
            GradientGeometry::Linear { angle_deg: 90.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&horizontal).unwrap();
        let left = frame.pixel(1, 8).unwrap();
        assert!(left[0] > 240 && left[2] < 80, "left was {left:?}");
        let right = frame.pixel(62, 8).unwrap();
        assert!(right[2] > 240 && right[0] < 80, "right was {right:?}");
        let middle = frame.pixel(32, 8).unwrap();
        assert!(
            (160..=215).contains(&middle[0]) && (160..=215).contains(&middle[2]),
            "midpoint was {middle:?}"
        );

        // 0deg points to the top: the last stop is at the top edge.
        let vertical = DisplayList::new(16, 64).with_layer(gradient_layer(
            "vertical",
            Rect::new(0.0, 0.0, 16.0, 64.0),
            GradientGeometry::Linear { angle_deg: 0.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&vertical).unwrap();
        assert!(frame.pixel(8, 1).unwrap()[2] > 245);
        assert!(frame.pixel(8, 62).unwrap()[0] > 245);

        // 45deg points to the top-right corner.
        let angled = DisplayList::new(32, 32).with_layer(gradient_layer(
            "angled",
            Rect::new(0.0, 0.0, 32.0, 32.0),
            GradientGeometry::Linear { angle_deg: 45.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&angled).unwrap();
        let bottom_left = frame.pixel(1, 30).unwrap();
        assert!(
            bottom_left[0] > 220 && bottom_left[2] < 80,
            "bottom-left was {bottom_left:?}"
        );
        let top_right = frame.pixel(30, 1).unwrap();
        assert!(
            top_right[2] > 220 && top_right[0] < 80,
            "top-right was {top_right:?}"
        );
    }

    #[test]
    fn radial_gradients_use_farthest_corner_sizing() {
        use crate::display::{GradientGeometry, RadialShape};

        let circle = DisplayList::new(64, 64).with_layer(gradient_layer(
            "circle",
            Rect::new(0.0, 0.0, 64.0, 64.0),
            GradientGeometry::Radial {
                shape: RadialShape::Circle,
                center: ninocut_core::Vec2::new(32.0, 32.0),
            },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&circle).unwrap();
        assert!(frame.pixel(32, 32).unwrap()[0] > 245);
        let corner = frame.pixel(0, 0).unwrap();
        assert!(
            corner[2] > 200 && corner[0] < 80,
            "circle corner was {corner:?}"
        );

        // An ellipse keeps the bounds aspect ratio; the farthest corner of a
        // wide box reaches the last stop.
        let ellipse = DisplayList::new(80, 20).with_layer(gradient_layer(
            "ellipse",
            Rect::new(0.0, 0.0, 80.0, 20.0),
            GradientGeometry::Radial {
                shape: RadialShape::Ellipse,
                center: ninocut_core::Vec2::new(40.0, 10.0),
            },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&ellipse).unwrap();
        assert!(frame.pixel(40, 10).unwrap()[0] > 245);
        let corner = frame.pixel(0, 0).unwrap();
        assert!(
            corner[2] > 200 && corner[0] < 80,
            "ellipse corner was {corner:?}"
        );
    }

    #[test]
    fn multi_stop_gradients_interpolate_each_segment() {
        use crate::display::GradientGeometry;

        let list = DisplayList::new(64, 16).with_layer(gradient_layer(
            "three-stop",
            Rect::new(0.0, 0.0, 64.0, 16.0),
            GradientGeometry::Linear { angle_deg: 90.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 255, 0, 255), Some(0.5)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&list).unwrap();
        let quarter = frame.pixel(16, 8).unwrap();
        assert!(
            quarter[0] > 150 && quarter[1] > 150 && quarter[2] < 60,
            "quarter was {quarter:?}"
        );
        let middle = frame.pixel(32, 8).unwrap();
        assert!(
            middle[1] > 240 && middle[0] < 10 && middle[2] < 60,
            "middle was {middle:?}"
        );
        let three_quarters = frame.pixel(48, 8).unwrap();
        assert!(
            three_quarters[1] > 150 && three_quarters[2] > 150 && three_quarters[0] < 60,
            "three quarters was {three_quarters:?}"
        );
    }

    #[test]
    fn auto_positions_and_alpha_stops_stay_premultiplied() {
        use crate::display::GradientGeometry;

        // All positions unspecified: CSS distributes them evenly.
        let even = DisplayList::new(64, 16).with_layer(gradient_layer(
            "even",
            Rect::new(0.0, 0.0, 64.0, 16.0),
            GradientGeometry::Linear { angle_deg: 90.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), None),
                (Color::from_srgba8(0, 255, 0, 255), None),
                (Color::from_srgba8(0, 0, 255, 255), None),
            ]),
        ));
        let frame = CpuRenderer::render(&even).unwrap();
        let middle = frame.pixel(32, 8).unwrap();
        assert!(
            middle[1] > 240 && middle[0] < 10 && middle[2] < 60,
            "even middle was {middle:?}"
        );

        // Fading to transparent must not darken the visible red: premultiplied
        // interpolation keeps the straight red channel at full intensity.
        let fade = DisplayList::new(64, 16).with_layer(gradient_layer(
            "fade",
            Rect::new(0.0, 0.0, 64.0, 16.0),
            GradientGeometry::Linear { angle_deg: 90.0 },
            gradient_stops(&[
                (Color::new(1.0, 0.0, 0.0, 1.0), Some(0.0)),
                (Color::TRANSPARENT, Some(1.0)),
            ]),
        ));
        let frame = CpuRenderer::render(&fade).unwrap();
        let first = frame.pixel(1, 8).unwrap();
        assert!(first[0] == 255 && first[3] >= 245, "first was {first:?}");
        let middle = frame.pixel(32, 8).unwrap();
        assert!(
            (120..=135).contains(&middle[3]),
            "fade alpha was {}",
            middle[3]
        );
        assert!(
            middle[0] > 245,
            "premultiplied fade darkened red: {middle:?}"
        );
        assert!(frame.pixel(62, 8).unwrap()[3] <= 10);
    }

    #[test]
    fn native_gradient_stop_alpha_fades_to_transparent() {
        use crate::display::{Gradient, GradientGeometry, GradientShape, RadialShape};

        let blue = Color::from_srgba8(0x2e, 0x6b, 0xff, 255);
        let clear_blue = Color::from_srgba8(0x2e, 0x6b, 0xff, 0);
        let fade_stops = gradient_stops(&[
            (blue, Some(0.0)),
            (clear_blue, Some(1.0)),
        ]);

        // Linear 90deg fade left to right.
        let linear = DisplayList::new(64, 64).with_layer(gradient_layer(
            "linear-fade",
            Rect::new(0.0, 0.0, 64.0, 64.0),
            GradientGeometry::Linear { angle_deg: 90.0 },
            fade_stops.clone(),
        ));
        let frame = CpuRenderer::render(&linear).unwrap();
        let left = frame.pixel(0, 32).unwrap();
        let middle = frame.pixel(32, 32).unwrap();
        let right = frame.pixel(63, 32).unwrap();
        assert!(left[3] >= 245, "linear fade inner alpha {left:?}");
        assert!(
            (120..=135).contains(&middle[3]),
            "linear fade mid alpha {}",
            middle[3]
        );
        assert!(right[3] <= 10, "linear fade outer alpha {right:?}");
        let mut previous_alpha = 255i32;
        for x in 0..64 {
            let pixel = frame.pixel(x, 32).unwrap();
            assert!(
                i32::from(pixel[3]) <= previous_alpha + 1,
                "linear fade alpha increased at {x}: {pixel:?}"
            );
            previous_alpha = i32::from(pixel[3]);
            for (channel, expected) in [46u8, 107, 255].into_iter().enumerate() {
                assert!(
                    pixel[channel].abs_diff(expected) <= 2,
                    "linear fade changed straight RGB at {x}: {pixel:?}"
                );
            }
        }

        // Radial circle farthest-corner: the bounding-box corners reach the
        // outer stop while the center stays opaque.
        let radial_rect = DisplayList::new(64, 64).with_layer(gradient_layer(
            "radial-rect",
            Rect::new(0.0, 0.0, 64.0, 64.0),
            GradientGeometry::Radial {
                shape: RadialShape::Circle,
                center: ninocut_core::Vec2::new(32.0, 32.0),
            },
            fade_stops.clone(),
        ));
        let frame = CpuRenderer::render(&radial_rect).unwrap();
        let center = frame.pixel(32, 32).unwrap();
        assert!(center[3] >= 245, "radial fade center alpha {center:?}");
        let mut corner_alpha = 0u8;
        for (x, y) in [(0, 0), (63, 0), (0, 63), (63, 63)] {
            let corner = frame.pixel(x, y).unwrap();
            corner_alpha = corner_alpha.max(corner[3]);
            assert!(corner[3] <= 10, "radial fade corner alpha {corner:?}");
        }
        assert!(corner_alpha <= 10);
        let half = frame.pixel(16, 32).unwrap();
        assert!(
            (155..=180).contains(&half[3]),
            "radial fade midpoint alpha {}",
            half[3]
        );

        // Radial ellipse clipped to an ellipse: center opaque, visible edge
        // follows the farthest-corner ellipse at t ~= 0.707, outside alpha 0.
        let radial_ellipse = DisplayList::new(64, 64).with_layer(
            Layer::gradient(
                id("radial-ellipse"),
                Rect::new(0.0, 0.0, 64.0, 64.0),
                Gradient::new(
                    GradientGeometry::Radial {
                        shape: RadialShape::Ellipse,
                        center: ninocut_core::Vec2::new(32.0, 32.0),
                    },
                    fade_stops,
                )
                .with_shape(GradientShape::Ellipse),
            ),
        );
        let frame = CpuRenderer::render(&radial_ellipse).unwrap();
        let center = frame.pixel(32, 32).unwrap();
        assert!(center[3] >= 245, "radial ellipse center alpha {center:?}");
        let edge = frame.pixel(0, 32).unwrap();
        assert!(
            (65..=90).contains(&edge[3]),
            "radial ellipse edge alpha {}",
            edge[3]
        );
        assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);
        assert_eq!(frame.pixel(63, 63).unwrap()[3], 0);
        let mut previous_alpha = 0i32;
        for x in 0..32 {
            let pixel = frame.pixel(x, 32).unwrap();
            assert!(
                i32::from(pixel[3]) + 1 >= previous_alpha,
                "radial ellipse fade decreased inward at {x}: {pixel:?}"
            );
            previous_alpha = i32::from(pixel[3]);
        }
    }

    #[test]
    fn opaque_gradients_have_no_center_seam() {
        use crate::display::{Gradient, GradientGeometry, GradientShape, RadialShape};

        let blue = Color::from_srgba8(0x2e, 0x6b, 0xff, 255);
        let black = Color::from_srgba8(0, 0, 0, 255);
        let stops = gradient_stops(&[(blue, Some(0.0)), (black, Some(1.0))]);

        for angle in [0.0f32, 90.0, 45.0] {
            let frame = CpuRenderer::render(
                &DisplayList::new(64, 64).with_layer(gradient_layer(
                    "linear-opaque",
                    Rect::new(0.0, 0.0, 64.0, 64.0),
                    GradientGeometry::Linear { angle_deg: angle },
                    stops.clone(),
                )),
            )
            .unwrap();
            let row: Vec<[u8; 4]> = (0..64).map(|x| frame.pixel(x, 32).unwrap()).collect();
            let col: Vec<[u8; 4]> = (0..64).map(|y| frame.pixel(32, y).unwrap()).collect();
            for line in [&row, &col] {
                for pair in line[20..43].windows(2) {
                    assert!(
                        pair[0][2].abs_diff(pair[1][2]) <= 5,
                        "linear angle {angle} center seam jump: {pair:?}"
                    );
                }
            }
            if angle == 90.0 {
                for x in 0..63 {
                    assert!(
                        row[x][2] >= row[x + 1][2],
                        "linear 90 not monotone at {x}: {:?} {:?}",
                        row[x],
                        row[x + 1]
                    );
                }
                assert!(
                    row[31][2].abs_diff(row[32][2]) <= 4,
                    "linear 90 center jump: {:?} {:?}",
                    row[31],
                    row[32]
                );
                assert!(row[0][2] > 240 && row[63][2] < 80);
                assert!((175..=200).contains(&row[32][2]), "linear 90 mid {row:?}");
                assert!(i32::from(row[2][2]) - i32::from(row[31][2]) > 40);
                assert!(i32::from(row[32][2]) - i32::from(row[61][2]) > 40);
                for (x, y) in [(8, 8), (32, 8), (55, 8)] {
                    let top = frame.pixel(x, y).unwrap();
                    let bottom = frame.pixel(x, 56).unwrap();
                    assert!(
                        top[2].abs_diff(bottom[2]) <= 1,
                        "linear 90 changed vertically at ({x},{y}): {top:?} {bottom:?}"
                    );
                }
            } else if angle == 0.0 {
                for y in 0..63 {
                    assert!(
                        col[y][2] <= col[y + 1][2],
                        "linear 0 not monotone at {y}: {:?} {:?}",
                        col[y],
                        col[y + 1]
                    );
                }
                assert!(
                    col[31][2].abs_diff(col[32][2]) <= 4,
                    "linear 0 center jump: {:?} {:?}",
                    col[31],
                    col[32]
                );
                assert!(col[0][2] < 80 && col[63][2] > 240);
                assert!((175..=200).contains(&col[32][2]), "linear 0 mid {col:?}");
                assert!(i32::from(col[61][2]) - i32::from(col[32][2]) > 40);
                assert!(i32::from(col[31][2]) - i32::from(col[2][2]) > 40);
                for (x, y) in [(8, 8), (8, 32), (8, 55)] {
                    let left = frame.pixel(x, y).unwrap();
                    let right = frame.pixel(56, y).unwrap();
                    assert!(
                        left[2].abs_diff(right[2]) <= 1,
                        "linear 0 changed horizontally at ({x},{y}): {left:?} {right:?}"
                    );
                }
            } else {
                for x in 0..63 {
                    assert!(
                        row[x][2] + 1 >= row[x + 1][2],
                        "linear 45 row not monotone at {x}: {:?} {:?}",
                        row[x],
                        row[x + 1]
                    );
                }
                for y in 0..63 {
                    assert!(
                        col[y][2] <= col[y + 1][2] + 1,
                        "linear 45 column not monotone at {y}: {:?} {:?}",
                        col[y],
                        col[y + 1]
                    );
                }
                assert!(
                    row[31][2].abs_diff(row[32][2]) <= 4,
                    "linear 45 center row jump: {:?} {:?}",
                    row[31],
                    row[32]
                );
                assert!(
                    col[31][2].abs_diff(col[32][2]) <= 4,
                    "linear 45 center column jump: {:?} {:?}",
                    col[31],
                    col[32]
                );
                assert!((175..=200).contains(&row[32][2]), "linear 45 mid {row:?}");
                assert!(i32::from(row[2][2]) - i32::from(row[31][2]) > 25);
                assert!(i32::from(row[32][2]) - i32::from(row[61][2]) > 25);
            }
        }

        // Radial circle and ellipse gradients stay symmetric about the center
        // and continuous along the center row for square and non-square boxes.
        for (width, height, center_x, center_y) in [
            (64.0f32, 64.0f32, 32.0f32, 32.0f32),
            (80.0f32, 40.0f32, 40.0f32, 20.0f32),
        ] {
            for shape in [RadialShape::Circle, RadialShape::Ellipse] {
                let pixel_width = width as u32;
                let pixel_height = height as u32;
                let frame = CpuRenderer::render(
                    &DisplayList::new(pixel_width, pixel_height).with_layer(
                        Layer::gradient(
                            id("radial-opaque"),
                            Rect::new(0.0, 0.0, width, height),
                            Gradient::new(
                                GradientGeometry::Radial {
                                    shape,
                                    center: ninocut_core::Vec2::new(center_x, center_y),
                                },
                                stops.clone(),
                            )
                            .with_shape(GradientShape::Ellipse),
                        ),
                    ),
                )
                .unwrap();
                for y in 0..pixel_height {
                    for x in 0..pixel_width {
                        let pixel = frame.pixel(x, y).unwrap();
                        let mirror_x = frame.pixel(pixel_width - 1 - x, y).unwrap();
                        let mirror_y = frame.pixel(x, pixel_height - 1 - y).unwrap();
                        assert!(
                            pixel[2].abs_diff(mirror_x[2]) <= 2
                                && pixel[3].abs_diff(mirror_x[3]) <= 2,
                            "radial {shape:?} {width}x{height} x symmetry at ({x},{y}): {pixel:?} vs {mirror_x:?}"
                        );
                        assert!(
                            pixel[2].abs_diff(mirror_y[2]) <= 2
                                && pixel[3].abs_diff(mirror_y[3]) <= 2,
                            "radial {shape:?} {width}x{height} y symmetry at ({x},{y}): {pixel:?} vs {mirror_y:?}"
                        );
                    }
                }
                let row_y = (center_y as u32).min(pixel_height - 1);
                let mut maximum_blue = 0u8;
                let mut minimum_blue = 255u8;
                let mut distinct = std::collections::BTreeSet::new();
                for x in 0..pixel_width {
                    let pixel = frame.pixel(x, row_y).unwrap();
                    maximum_blue = maximum_blue.max(pixel[2]);
                    minimum_blue = minimum_blue.min(pixel[2]);
                    if pixel[3] > 0 {
                        distinct.insert(pixel[2]);
                    }
                    if x + 1 < pixel_width {
                        let next = frame.pixel(x + 1, row_y).unwrap();
                        assert!(
                            pixel[2].abs_diff(next[2]) <= 10,
                            "radial {shape:?} {width}x{height} jump at x={x}: {pixel:?} {next:?}"
                        );
                    }
                }
                assert!(maximum_blue >= 235, "radial center not bright: {maximum_blue}");
                assert!(minimum_blue <= 170, "radial edge not faded: {minimum_blue}");
                assert!(
                    distinct.len() >= 12,
                    "radial {shape:?} {width}x{height} half-flat: {} distinct blues",
                    distinct.len()
                );
                let left_center_x = center_x.floor() as u32 - 1;
                let right_center_x = center_x.floor() as u32;
                if right_center_x < pixel_width {
                    let left = frame.pixel(left_center_x, row_y).unwrap();
                    let right = frame.pixel(right_center_x, row_y).unwrap();
                    assert!(
                        left[2].abs_diff(right[2]) <= 3,
                        "radial {shape:?} center seam: {left:?} {right:?}"
                    );
                    assert!(left[2] >= 235 && right[2] >= 235);
                }
            }
        }
    }

    #[test]
    fn gradients_honor_radius_opacity_clip_and_affine() {
        use crate::display::{Affine, GradientGeometry};

        let gradient = crate::display::Gradient::new(
            GradientGeometry::Linear { angle_deg: 90.0 },
            gradient_stops(&[
                (Color::from_srgba8(255, 0, 0, 255), Some(0.0)),
                (Color::from_srgba8(0, 0, 255, 255), Some(1.0)),
            ]),
        )
        .with_radius(8.0);
        let list = DisplayList::new(32, 32).with_layer(
            Layer::gradient(id("rounded"), Rect::new(0.0, 0.0, 16.0, 16.0), gradient)
                .with_affine(Affine {
                    tx: 8.0,
                    ty: 8.0,
                    ..Affine::IDENTITY
                })
                .with_opacity(0.5)
                .with_clip(Rect::new(0.0, 0.0, 16.0, 32.0)),
        );

        let frame = CpuRenderer::render(&list).unwrap();
        // The top-left corner lies outside the 8 px rounded clip.
        assert_eq!(frame.pixel(9, 9).unwrap()[3], 0);
        // Inside the shape the layer opacity is applied once.
        let inside = frame.pixel(12, 16).unwrap();
        assert!(
            (120..=135).contains(&inside[3]),
            "inside alpha was {}",
            inside[3]
        );
        // The target-space clip ends at x = 16, though the affine places the
        // box from x = 8 to x = 24.
        assert_eq!(frame.pixel(20, 16).unwrap()[3], 0);
    }

    #[test]
    fn gradients_are_deterministic_across_repeats() {
        use crate::display::{GradientGeometry, RadialShape};

        let list = DisplayList::new(48, 48)
            .with_background(Color::from_srgba8(10, 20, 30, 255))
            .with_layer(
                gradient_layer(
                    "angled",
                    Rect::new(4.0, 4.0, 40.0, 40.0),
                    GradientGeometry::Linear { angle_deg: 27.0 },
                    gradient_stops(&[
                        (Color::from_srgba8(255, 120, 0, 255), None),
                        (Color::from_srgba8(0, 60, 255, 180), Some(0.7)),
                        (Color::TRANSPARENT, None),
                    ]),
                ),
            )
            .with_layer(gradient_layer(
                "radial",
                Rect::new(10.0, 10.0, 28.0, 28.0),
                GradientGeometry::Radial {
                    shape: RadialShape::Ellipse,
                    center: ninocut_core::Vec2::new(14.0, 14.0),
                },
                gradient_stops(&[
                    (Color::WHITE, Some(0.1)),
                    (Color::from_srgba8(0, 0, 0, 255), Some(0.9)),
                ]),
            ));
        let first = CpuRenderer::render(&list).unwrap();
        let second = CpuRenderer::render(&list).unwrap();
        assert_eq!(first.pixels(), second.pixels());
    }
    #[test]
    fn degenerate_inputs_are_ignored_without_panicking() {
        let nan = f32::NAN;
        let mut nan_affine = Layer::solid(
            id("nan-affine"),
            Rect::new(0.0, 0.0, 4.0, 4.0),
            Color::WHITE,
        );
        nan_affine.affine = Some(crate::display::Affine {
            m11: nan,
            ..crate::display::Affine::IDENTITY
        });
        let list = DisplayList::new(16, 16)
            .with_layer(Layer::ellipse(
                id("zero"),
                Rect::new(4.0, 4.0, 0.0, 8.0),
                Color::WHITE,
            ))
            .with_layer(Layer::stroke(
                id("bad-stroke"),
                Rect::new(4.0, 4.0, 8.0, 8.0),
                Color::WHITE,
                nan,
                crate::StrokeShape::Ellipse,
            ))
            .with_layer(nan_affine)
            .with_layer(Layer::solid(
                id("bad-opacity"),
                Rect::new(0.0, 0.0, 16.0, 16.0),
                Color::WHITE,
            )
            .with_opacity(nan))
            .with_layer(
                Layer::solid(id("huge-blur"), Rect::new(4.0, 4.0, 8.0, 8.0), Color::WHITE)
                    .with_effect(LayerEffect::Blur { radius: 1.0e30 }),
            )
            .with_layer(
                Layer::solid(id("bad-shadow"), Rect::new(4.0, 4.0, 8.0, 8.0), Color::WHITE)
                    .with_effect(LayerEffect::Shadow {
                        color: Color::BLACK,
                        offset: ninocut_core::Vec2::new(nan, f32::INFINITY),
                        blur: nan,
                    }),
            );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.width(), 16);
        // The unblurred "huge blur" shape still covers its area.
        assert!(frame.pixel(8, 8).unwrap()[3] > 0);
    }

    fn region_scene() -> DisplayList {
        use crate::display::{
            Affine, GradientGeometry, GradientStop, RadialShape,
        };

        let image = Arc::new(
            Frame::from_rgba8(
                4,
                3,
                vec![
                    255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 255, 255, 255, 0,
                    10, 20, 30, 255, 200, 100, 50, 200, 0, 0, 0, 0, 90, 180, 240, 255,
                    255, 255, 0, 255, 40, 80, 120, 255, 250, 240, 230, 120, 5, 5, 5, 255,
                ],
            )
            .unwrap(),
        );
        let stops = vec![
            GradientStop {
                color: Color::from_srgba8(255, 0, 0, 255),
                position: Some(0.0),
            },
            GradientStop {
                color: Color::from_srgba8(0, 0, 255, 160),
                position: None,
            },
        ];
        let mut canvas_rect = Layer::rounded(
            id("rounded"),
            Rect::new(-6.0, -4.0, 14.0, 10.0),
            Color::from_srgba8(220, 60, 40, 200),
            3.0,
        );
        canvas_rect.affine = Some(Affine::from_transform(
            canvas_rect.bounds,
            Transform {
                position: ninocut_core::Vec3::new(6.0, 5.0, 0.0),
                rotation: ninocut_core::Vec3::new(0.0, 0.0, 17.0),
                scale: ninocut_core::Vec3::new(2.2, 1.6, 1.0),
                ..Transform::identity()
            },
        ));
        let group = Layer::group(
            id("group"),
            vec![
                Layer::solid(
                    id("group-a"),
                    Rect::new(12.0, 12.0, 16.0, 12.0),
                    Color::from_srgba8(0, 200, 255, 255),
                )
                .with_blend(BlendMode::Multiply),
                Layer::ellipse(
                    id("group-b"),
                    Rect::new(18.0, 8.0, 14.0, 18.0),
                    Color::from_srgba8(255, 200, 0, 180),
                ),
                Layer::group(
                    id("group-c"),
                    vec![Layer::rounded(
                        id("group-c-fill"),
                        Rect::new(2.0, 30.0, 14.0, 9.0),
                        Color::from_srgba8(250, 60, 180, 160),
                        4.0,
                    )],
                )
                .with_opacity(0.55),
            ],
        )
        .with_opacity(0.65)
        .with_clip(Rect::new(10.0, 8.0, 28.0, 28.0));

        DisplayList::new(48, 40)
            .with_background(Color::from_srgba8(18, 22, 30, 255))
            .with_layer(Layer::rounded(
                id("card"),
                Rect::new(3.5, 4.25, 22.0, 16.0),
                Color::from_srgba8(120, 40, 220, 190),
                5.5,
            ))
            .with_layer(Layer::ellipse(
                id("blob"),
                Rect::new(26.0, 18.0, 17.0, 15.0),
                Color::from_srgba8(30, 230, 90, 210),
            ))
            .with_layer(Layer::image(
                id("image"),
                Rect::new(8.25, 22.5, 16.0, 11.0),
                image,
            ))
            .with_layer(
                Layer::gradient(
                    id("linear"),
                    Rect::new(20.0, 2.0, 26.0, 14.0),
                    crate::display::Gradient::new(
                        GradientGeometry::Linear { angle_deg: 33.0 },
                        stops.clone(),
                    )
                    .with_radius(4.0),
                )
                .with_opacity(0.8),
            )
            .with_layer(Layer::gradient(
                id("radial"),
                Rect::new(1.0, 25.0, 20.0, 13.0),
                crate::display::Gradient::new(
                    GradientGeometry::Radial {
                        shape: RadialShape::Ellipse,
                        center: ninocut_core::Vec2::new(7.0, 5.0),
                    },
                    stops,
                ),
            ))
            .with_layer(
                Layer::stroke(
                    id("clip-stroke"),
                    Rect::new(0.0, 0.0, 30.0, 30.0),
                    Color::WHITE,
                    2.5,
                    crate::StrokeShape::RoundedRect { radius: 6.0 },
                )
                .with_clip(Rect::new(4.0, 0.0, 18.0, 24.0)),
            )
            .with_layer(Layer::solid(
                id("strip"),
                Rect::new(30.0, 0.0, 12.0, 40.0),
                Color::from_srgba8(90, 20, 120, 120),
            ))
            .with_layer(canvas_rect)
            .with_layer(group)
    }

    #[test]
    fn region_render_matches_cropping_the_full_render() {
        let list = region_scene();
        let full = CpuRenderer::render(&list).unwrap();
        let regions = [
            Rect::new(0.0, 0.0, 48.0, 40.0),
            Rect::new(0.0, 0.0, 1.0, 1.0),
            Rect::new(47.0, 39.0, 1.0, 1.0),
            Rect::new(-7.5, -4.25, 12.0, 9.0),
            Rect::new(40.25, 30.75, 20.0, 20.0),
            Rect::new(9.0, 7.0, 17.0, 13.0),
            Rect::new(18.0, 0.0, 3.0, 40.0),
            Rect::new(0.0, 21.5, 48.0, 2.0),
        ];
        for region in regions {
            let pixels = crate::PixelRect::from_rect(region, 48, 40).unwrap();
            let cropped = full.crop(pixels).unwrap();
            let rendered = CpuRenderer::render_region(&list, pixels).unwrap();
            assert_eq!(
                rendered.pixels(),
                cropped.pixels(),
                "region {region:?} differed from the full render crop"
            );
        }
    }

    #[test]
    fn renderer_facade_region_matches_the_full_render_crop() {
        let list = region_scene();
        let renderer = crate::Renderer::new(crate::Backend::Cpu).unwrap();
        let full = renderer.render(&list).unwrap();
        let region_rect = Rect::new(11.5, 6.25, 15.0, 18.0);
        let pixels = crate::PixelRect::from_rect(region_rect, 48, 40).unwrap();
        let region = renderer.render_region(&list, region_rect).unwrap();
        assert_eq!(region.width(), pixels.width);
        assert_eq!(region.height(), pixels.height);
        assert_eq!(region.pixels(), full.crop(pixels).unwrap().pixels());
    }

    #[test]
    fn region_render_with_effects_matches_the_full_render_crop() {
        let list = DisplayList::new(48, 40)
            .with_background(Color::from_srgba8(12, 20, 30, 255))
            .with_layer(
                Layer::solid(id("card"), Rect::new(4.0, 4.0, 12.0, 12.0), Color::WHITE).with_effects(
                    vec![
                        LayerEffect::Blur { radius: 4.0 },
                        LayerEffect::Glow {
                            color: Color::from_srgba8(255, 60, 20, 255),
                            radius: 3.0,
                            intensity: 0.8,
                        },
                        LayerEffect::Shadow {
                            color: Color::new(0.0, 0.0, 0.0, 0.6),
                            offset: ninocut_core::Vec2::new(5.0, -3.0),
                            blur: 2.0,
                        },
                        LayerEffect::ColorAdjust {
                            brightness: 1.1,
                            contrast: 0.9,
                            saturation: 0.5,
                        },
                    ],
                ),
            )
            .with_layer(Layer::group(
                id("outer"),
                vec![Layer::ellipse(
                    id("inner"),
                    Rect::new(20.0, 12.0, 14.0, 14.0),
                    Color::from_srgba8(40, 180, 240, 230),
                )
                .with_effect(LayerEffect::Shadow {
                    color: Color::BLACK,
                    offset: ninocut_core::Vec2::new(2.0, 2.0),
                    blur: 2.0,
                })],
            )
            .with_effect(LayerEffect::Blur { radius: 2.0 }));
        let full = CpuRenderer::render(&list).unwrap();
        for region in [
            crate::PixelRect::new(0, 0, 16, 16),
            crate::PixelRect::new(8, 8, 24, 20),
            crate::PixelRect::new(30, 24, 18, 16),
            crate::PixelRect::new(47, 39, 1, 1),
        ] {
            let rendered = CpuRenderer::render_region(&list, region).unwrap();
            assert_eq!(
                rendered.pixels(),
                full.crop(region).unwrap().pixels(),
                "region {region:?} differed from the full render crop"
            );
        }
    }

    #[test]
    fn masks_clip_composed_content_and_support_feather_and_invert() {
        use crate::display::{Affine, LayerMask, MaskCombine, MaskShape};

        let mask = LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 16.0,
                height: 32.0,
                corner_radius: 0.0,
            },
            affine: Affine {
                tx: 16.0,
                ..Affine::IDENTITY
            },
            feather: 0.0,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Add,
        };
        let list = DisplayList::new(32, 32).with_layer(
            Layer::solid(id("masked"), Rect::new(0.0, 0.0, 32.0, 32.0), Color::WHITE)
                .with_mask(mask.clone()),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(8, 16).unwrap()[3], 0);
        assert_eq!(frame.pixel(24, 16).unwrap()[3], 255);

        let inverted = DisplayList::new(32, 32).with_layer(
            Layer::solid(id("inverted"), Rect::new(0.0, 0.0, 32.0, 32.0), Color::WHITE)
                .with_mask(LayerMask {
                    invert: true,
                    opacity: 0.5,
                    ..mask
                }),
        );
        let frame = CpuRenderer::render(&inverted).unwrap();
        assert!((120..=135).contains(&frame.pixel(8, 16).unwrap()[3]));
        assert_eq!(frame.pixel(24, 16).unwrap()[3], 0);

        // Masked region rendering stays byte-identical to a full-render crop.
        let region = crate::PixelRect::new(0, 0, 16, 32);
        let region_frame = CpuRenderer::render_region(&list, region).unwrap();
        assert_eq!(region_frame.pixels(), frame_crop(&list, region).pixels());
    }

    fn frame_crop(display: &DisplayList, region: crate::PixelRect) -> Frame {
        CpuRenderer::render(display).unwrap().crop(region).unwrap()
    }

    #[test]
    fn path_fill_and_round_stroke_render() {
        use crate::display::{FillRule, Paint, PathContour, PathShape};

        let shape = PathShape {
            contours: vec![PathContour {
                points: vec![
                    ninocut_core::Vec2::new(0.0, 0.0),
                    ninocut_core::Vec2::new(32.0, 0.0),
                    ninocut_core::Vec2::new(16.0, 32.0),
                ],
                closed: true,
            }],
            fill_rule: FillRule::NonZero,
        };
        let list = DisplayList::new(32, 32)
            .with_layer(Layer::path_fill(
                id("triangle"),
                Rect::new(0.0, 0.0, 32.0, 32.0),
                shape.clone(),
                Paint::Solid(Color::from_srgba8(255, 0, 0, 255)),
            ))
            .with_layer(
                Layer::path_stroke(
                    id("outline"),
                    Rect::new(0.0, 0.0, 32.0, 32.0),
                    shape,
                    2.0,
                    Paint::Solid(Color::from_srgba8(0, 255, 0, 255)),
                )
                .with_opacity(0.0),
            );
        let frame = CpuRenderer::render(&list).unwrap();
        let inside = frame.pixel(16, 8).unwrap();
        assert!(inside[0] > 240 && inside[3] > 240, "inside was {inside:?}");
        assert_eq!(frame.pixel(2, 30).unwrap()[3], 0);

        let stroke_shape = PathShape {
            contours: vec![PathContour {
                points: vec![
                    ninocut_core::Vec2::new(4.0, 16.0),
                    ninocut_core::Vec2::new(28.0, 16.0),
                ],
                closed: false,
            }],
            fill_rule: FillRule::NonZero,
        };
        let stroke = DisplayList::new(32, 32).with_layer(Layer::path_stroke(
            id("line"),
            Rect::new(4.0, 16.0, 24.0, 0.0),
            stroke_shape,
            4.0,
            Paint::Solid(Color::from_srgba8(0, 0, 255, 255)),
        ));
        let frame = CpuRenderer::render(&stroke).unwrap();
        assert!(frame.pixel(16, 16).unwrap()[2] > 240);
        assert_eq!(frame.pixel(16, 24).unwrap()[3], 0);
    }

    #[test]
    fn gradient_shape_ellipse_and_gradient_stroke_render() {
        use crate::display::{
            Gradient, GradientGeometry, GradientShape, GradientStop, Layer as DisplayLayer,
            RadialShape, StrokeShape,
        };

        let stops = |from: Color, to: Color| {
            vec![
                GradientStop {
                    color: from,
                    position: Some(0.0),
                },
                GradientStop {
                    color: to,
                    position: Some(1.0),
                },
            ]
        };
        let ellipse = DisplayLayer::gradient(
            id("ellipse-gradient"),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            Gradient::new(
                GradientGeometry::Linear { angle_deg: 90.0 },
                stops(Color::from_srgba8(255, 0, 0, 255), Color::from_srgba8(0, 0, 255, 255)),
            )
            .with_shape(GradientShape::Ellipse),
        );
        let frame = CpuRenderer::render(&DisplayList::new(32, 32).with_layer(ellipse)).unwrap();
        assert_eq!(frame.pixel(0, 0).unwrap()[3], 0);
        assert!(frame.pixel(16, 16).unwrap()[3] > 240);

        let radial = DisplayLayer::gradient(
            id("radial"),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            Gradient::new(
                GradientGeometry::Radial {
                    shape: RadialShape::Circle,
                    center: ninocut_core::Vec2::new(16.0, 16.0),
                },
                stops(Color::WHITE, Color::TRANSPARENT),
            ),
        );
        let frame = CpuRenderer::render(&DisplayList::new(32, 32).with_layer(radial)).unwrap();
        assert!(frame.pixel(16, 16).unwrap()[3] > 240);
        assert!(frame.pixel(31, 31).unwrap()[3] < 10);

        let stroke = DisplayLayer::gradient_stroke(
            id("gradient-stroke"),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            Gradient::new(
                GradientGeometry::Linear { angle_deg: 90.0 },
                stops(Color::from_srgba8(255, 0, 0, 255), Color::from_srgba8(0, 0, 255, 255)),
            ),
            4.0,
            StrokeShape::RoundedRect { radius: 0.0 },
        );
        let frame = CpuRenderer::render(&DisplayList::new(32, 32).with_layer(stroke)).unwrap();
        assert!(frame.pixel(1, 16).unwrap()[3] > 200);
        assert!(frame.pixel(16, 16).unwrap()[3] < 5);
    }

    #[test]
    fn color_adjust_and_glow_effects_are_deterministic() {
        use crate::display::{Layer as DisplayLayer, LayerEffect};

        let adjusted = DisplayList::new(8, 8).with_layer(
            DisplayLayer::solid(
                id("adjusted"),
                Rect::new(0.0, 0.0, 8.0, 8.0),
                Color::from_srgba8(200, 40, 40, 255),
            )
            .with_effects(vec![LayerEffect::ColorAdjust {
                brightness: 1.0,
                contrast: 1.0,
                saturation: 0.0,
            }]),
        );
        let frame = CpuRenderer::render(&adjusted).unwrap();
        let pixel = frame.pixel(4, 4).unwrap();
        assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2], "not grayscale: {pixel:?}");
        assert_eq!(pixel[3], 255);

        let glow_list = DisplayList::new(32, 32).with_layer(
            DisplayLayer::ellipse(
                id("dot"),
                Rect::new(12.0, 12.0, 8.0, 8.0),
                Color::WHITE,
            )
            .with_effect(LayerEffect::Glow {
                color: Color::from_srgba8(255, 0, 0, 255),
                radius: 6.0,
                intensity: 1.0,
            }),
        );
        let first = CpuRenderer::render(&glow_list).unwrap();
        let second = CpuRenderer::render(&glow_list).unwrap();
        assert_eq!(first.pixels(), second.pixels());
        assert_eq!(first.pixel(16, 16).unwrap(), [255, 255, 255, 255]);
        let halo = first.pixel(7, 16).unwrap();
        assert!(halo[0] > 40 && halo[3] > 10, "halo was {halo:?}");
    }

    fn full_target_reference(display: &DisplayList) -> Frame {
        let region = crate::PixelRect::full(display.target.width, display.target.height);
        super::render_pixels(display, region, true, false, None).unwrap()
    }

    fn assert_bounded_matches_reference(display: &DisplayList, label: &str) {
        let bounded = CpuRenderer::render(display).unwrap();
        let reference = full_target_reference(display);
        if bounded.pixels() == reference.pixels() {
            return;
        }
        let mut differing = 0usize;
        let mut first = None;
        for y in 0..bounded.height() {
            for x in 0..bounded.width() {
                let actual = bounded.pixel(x, y).unwrap();
                let expected = reference.pixel(x, y).unwrap();
                if actual != expected {
                    differing += 1;
                    if first.is_none() {
                        first = Some((x, y, actual, expected));
                    }
                }
            }
        }
        panic!(
            "{label}: bounded effect render differs from full-target reference in {differing} pixels; first (x, y, bounded, reference) = {first:?}"
        );
    }

    fn sample_transform(rotation_deg: f32, scale_x: f32, scale_y: f32) -> Transform {
        Transform {
            position: ninocut_core::Vec3::new(0.0, 0.0, 0.0),
            rotation: ninocut_core::Vec3::new(0.0, 0.0, rotation_deg),
            scale: ninocut_core::Vec3::new(scale_x, scale_y, 1.0),
            anchor: ninocut_core::Vec2::new(0.5, 0.5),
        }
    }

    #[test]
    fn bounded_effect_regions_match_full_target_on_representative_layers() {
        use crate::display::{
            Affine, FillRule, GradientGeometry, GradientStop, LayerMask, MaskCombine, MaskShape,
            Paint, PathContour, PathShape, StrokeShape,
        };

        let stops = vec![
            GradientStop {
                color: Color::from_srgba8(255, 120, 20, 255),
                position: Some(0.0),
            },
            GradientStop {
                color: Color::from_srgba8(20, 80, 255, 180),
                position: Some(1.0),
            },
        ];

        let solid_blur = DisplayList::new(96, 64).with_layer(
            Layer::solid(
                id("solid-blur"),
                Rect::new(20.0, 12.0, 24.0, 16.0),
                Color::from_srgba8(240, 200, 80, 220),
            )
            .with_effect(LayerEffect::Blur { radius: 5.0 }),
        );
        assert_bounded_matches_reference(&solid_blur, "solid_blur");

        let rotated_scaled_shadow = DisplayList::new(80, 80)
            .with_background(Color::from_srgba8(40, 80, 120, 255))
            .with_layer(
                Layer::rounded(
                    id("rounded-shadow"),
                    Rect::new(20.0, 20.0, 32.0, 20.0),
                    Color::from_srgba8(250, 90, 40, 230),
                    6.5,
                )
                .with_transform(sample_transform(27.0, 1.2, 0.8))
                .with_opacity(0.65)
                .with_blend(BlendMode::Overlay)
                .with_effect(LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.7),
                    offset: ninocut_core::Vec2::new(6.0, -5.0),
                    blur: 4.0,
                })
                .with_clip(Rect::new(4.0, 4.0, 72.0, 72.0)),
            );
        assert_bounded_matches_reference(&rotated_scaled_shadow, "rotated_scaled_shadow");

        let ellipse_glow_adjust = DisplayList::new(96, 72)
            .with_background(Color::from_srgba8(15, 15, 25, 255))
            .with_layer(
                Layer::ellipse(
                    id("ellipse-glow"),
                    Rect::new(30.0, 18.0, 20.0, 20.0),
                    Color::from_srgba8(255, 255, 255, 240),
                )
                .with_effects(vec![
                    LayerEffect::Glow {
                        color: Color::from_srgba8(255, 40, 90, 255),
                        radius: 7.0,
                        intensity: 1.2,
                    },
                    LayerEffect::ColorAdjust {
                        brightness: 1.15,
                        contrast: 1.2,
                        saturation: 0.3,
                    },
                ])
                .with_opacity(0.8),
            );
        assert_bounded_matches_reference(&ellipse_glow_adjust, "ellipse_glow_adjust");

        let transparent_glow = DisplayList::new(96, 64).with_layer(
            Layer::solid(
                id("transparent-glow"),
                Rect::new(40.0, 26.0, 8.0, 8.0),
                Color::WHITE,
            )
            .with_effect(LayerEffect::Glow {
                color: Color::from_srgba8(255, 0, 0, 255),
                radius: 6.0,
                intensity: 1.0,
            }),
        );
        assert_bounded_matches_reference(&transparent_glow, "transparent_glow");

        let gradient_chain = DisplayList::new(100, 80).with_layer(
            Layer::gradient(
                id("gradient-chain"),
                Rect::new(18.0, 14.0, 42.0, 34.0),
                crate::display::Gradient::new(GradientGeometry::Linear { angle_deg: 35.0 }, stops.clone())
                    .with_radius(8.0),
            )
            .with_effects(vec![
                LayerEffect::Blur { radius: 3.0 },
                LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.55),
                    offset: ninocut_core::Vec2::new(-7.0, 4.0),
                    blur: 5.0,
                },
                LayerEffect::ColorAdjust {
                    brightness: 0.95,
                    contrast: 1.1,
                    saturation: 1.4,
                },
            ])
            .with_clip(Rect::new(0.0, 0.0, 78.0, 80.0)),
        );
        assert_bounded_matches_reference(&gradient_chain, "gradient_chain");

        let mut image = Frame::filled(4, 4, Color::from_srgba8(220, 60, 40, 255)).unwrap();
        image.set_pixel(1, 1, [40, 220, 80, 180]);
        image.set_pixel(2, 2, [30, 60, 240, 120]);
        image.set_pixel(3, 0, [250, 250, 250, 255]);
        let image_scaled_blur = DisplayList::new(72, 72).with_layer(
            Layer::image(
                id("image-blur"),
                Rect::new(20.0, 22.0, 28.0, 22.0),
                Arc::new(image),
            )
            .with_transform(sample_transform(15.0, 1.1, 0.9))
            .with_effect(LayerEffect::Blur { radius: 4.0 }),
        );
        assert_bounded_matches_reference(&image_scaled_blur, "image_scaled_blur");

        let triangle = PathShape {
            contours: vec![PathContour {
                points: vec![
                    ninocut_core::Vec2::new(22.0, 20.0),
                    ninocut_core::Vec2::new(64.0, 26.0),
                    ninocut_core::Vec2::new(40.0, 62.0),
                ],
                closed: true,
            }],
            fill_rule: FillRule::NonZero,
        };
        let path_group = DisplayList::new(96, 96).with_layer(
            Layer::group(
                id("path-group"),
                vec![
                    Layer::path_fill(
                        id("path-fill"),
                        Rect::new(20.0, 18.0, 46.0, 46.0),
                        triangle.clone(),
                        Paint::Solid(Color::from_srgba8(60, 180, 250, 220)),
                    ),
                    Layer::path_stroke(
                        id("path-stroke"),
                        Rect::new(20.0, 18.0, 46.0, 46.0),
                        triangle,
                        3.0,
                        Paint::Gradient(
                            crate::display::Gradient::new(
                                GradientGeometry::Linear { angle_deg: 90.0 },
                                stops.clone(),
                            ),
                        ),
                    ),
                ],
            )
            .with_effects(vec![
                LayerEffect::Blur { radius: 4.0 },
                LayerEffect::Shadow {
                    color: Color::new(0.1, 0.0, 0.2, 0.5),
                    offset: ninocut_core::Vec2::new(5.0, 5.0),
                    blur: 3.0,
                },
            ]),
        );
        assert_bounded_matches_reference(&path_group, "path_group");

        let mask = LayerMask {
            shape: MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 26.0,
                corner_radius: 4.0,
            },
            affine: Affine {
                tx: 12.0,
                ty: 10.0,
                ..Affine::IDENTITY
            },
            feather: 3.0,
            invert: false,
            opacity: 0.75,
            mode: MaskCombine::Add,
        };
        let masked_effects = DisplayList::new(80, 64)
            .with_background(Color::from_srgba8(10, 20, 30, 255))
            .with_layer(
                Layer::solid(
                    id("masked-effects"),
                    Rect::new(8.0, 8.0, 56.0, 36.0),
                    Color::from_srgba8(255, 230, 120, 230),
                )
                .with_mask(mask)
                .with_effects(vec![
                    LayerEffect::Glow {
                        color: Color::from_srgba8(80, 200, 255, 255),
                        radius: 5.0,
                        intensity: 0.7,
                    },
                    LayerEffect::Blur { radius: 2.0 },
                ])
                .with_clip(Rect::new(0.0, 0.0, 70.0, 64.0)),
            );
        assert_bounded_matches_reference(&masked_effects, "masked_effects");

        let edge_clipping = DisplayList::new(48, 40)
            .with_layer(
                Layer::solid(id("edge-shadow"), Rect::new(2.0, 2.0, 8.0, 8.0), Color::WHITE)
                    .with_effect(LayerEffect::Shadow {
                        color: Color::new(0.0, 0.0, 0.0, 0.8),
                        offset: ninocut_core::Vec2::new(30.0, 20.0),
                        blur: 6.0,
                    }),
            )
            .with_layer(
                Layer::solid(
                    id("edge-blur"),
                    Rect::new(38.0, 28.0, 8.0, 8.0),
                    Color::from_srgba8(255, 100, 100, 255),
                )
                .with_effects(vec![
                    LayerEffect::Blur { radius: 10.0 },
                    LayerEffect::Shadow {
                        color: Color::BLACK.with_alpha(0.5),
                        offset: ninocut_core::Vec2::new(-64.0, 64.0),
                        blur: 4.0,
                    },
                ]),
            );
        assert_bounded_matches_reference(&edge_clipping, "edge_clipping");

        let ordered_chain = DisplayList::new(112, 96).with_layer(
            Layer::ellipse(
                id("ordered-chain"),
                Rect::new(38.0, 30.0, 30.0, 24.0),
                Color::from_srgba8(120, 220, 160, 210),
            )
            .with_effects(vec![
                LayerEffect::Shadow {
                    color: Color::new(0.0, 0.0, 0.0, 0.6),
                    offset: ninocut_core::Vec2::new(8.0, -6.0),
                    blur: 4.0,
                },
                LayerEffect::Glow {
                    color: Color::from_srgba8(255, 200, 0, 255),
                    radius: 5.0,
                    intensity: 0.5,
                },
                LayerEffect::Blur { radius: 3.0 },
                LayerEffect::ColorAdjust {
                    brightness: 1.05,
                    contrast: 0.9,
                    saturation: 1.6,
                },
            ])
            .with_clip(Rect::new(10.0, 8.0, 92.0, 80.0)),
        );
        assert_bounded_matches_reference(&ordered_chain, "ordered_chain");

        let nested = DisplayList::new(96, 80).with_layer(
            Layer::group(
                id("outer-group"),
                vec![Layer::group(
                    id("inner-group"),
                    vec![Layer::rounded(
                        id("inner-card"),
                        Rect::new(28.0, 22.0, 22.0, 16.0),
                        Color::from_srgba8(255, 255, 255, 255),
                        4.0,
                    )
                    .with_effect(LayerEffect::Shadow {
                        color: Color::new(0.0, 0.0, 0.0, 0.5),
                        offset: ninocut_core::Vec2::new(3.0, 4.0),
                        blur: 3.0,
                    })],
                )
                .with_effect(LayerEffect::Blur { radius: 2.0 })],
            )
            .with_effect(LayerEffect::Glow {
                color: Color::from_srgba8(0, 255, 200, 255),
                radius: 5.0,
                intensity: 0.6,
            })
            .with_clip(Rect::new(4.0, 4.0, 88.0, 72.0)),
        );
        assert_bounded_matches_reference(&nested, "nested");
    }

    #[test]
    fn bounded_effect_regions_are_used_for_small_layers() {
        let _ = super::take_effect_regions_for_test();

        let glow = DisplayList::new(256, 256).with_layer(
            Layer::solid(
                id("small-glow"),
                Rect::new(100.0, 100.0, 8.0, 8.0),
                Color::WHITE,
            )
            .with_effect(LayerEffect::Glow {
                color: Color::from_srgba8(255, 0, 0, 255),
                radius: 6.0,
                intensity: 1.0,
            }),
        );
        let glow_frame = CpuRenderer::render(&glow).unwrap();
        assert_eq!(glow_frame.width(), 256);
        let regions = super::take_effect_regions_for_test();
        assert_eq!(regions, vec![crate::PixelRect::new(91, 91, 27, 27)]);
        assert!(regions[0].width * regions[0].height < 256 * 256 / 8);

        let blur = DisplayList::new(256, 256).with_layer(
            Layer::solid(
                id("small-blur"),
                Rect::new(100.0, 100.0, 8.0, 8.0),
                Color::WHITE,
            )
            .with_effect(LayerEffect::Blur { radius: 4.0 }),
        );
        let _ = CpuRenderer::render(&blur).unwrap();
        let regions = super::take_effect_regions_for_test();
        assert_eq!(regions, vec![crate::PixelRect::new(94, 94, 21, 21)]);
        assert!(regions[0].width * regions[0].height < 256 * 256 / 8);
    }

    #[test]
    fn bounded_effects_handle_huge_and_nan_radii_safely() {
        let _ = super::take_effect_regions_for_test();
        let list = DisplayList::new(64, 64).with_layer(
            Layer::solid(
                id("extreme-effects"),
                Rect::new(60.0, 60.0, 4.0, 4.0),
                Color::WHITE,
            )
            .with_effects(vec![
                LayerEffect::Blur { radius: 1.0e30 },
                LayerEffect::Glow {
                    color: Color::BLACK,
                    radius: f32::NAN,
                    intensity: 1.0,
                },
                LayerEffect::Shadow {
                    color: Color::BLACK,
                    offset: ninocut_core::Vec2::new(f32::NAN, f32::INFINITY),
                    blur: f32::INFINITY,
                },
                LayerEffect::ColorAdjust {
                    brightness: f32::NAN,
                    contrast: f32::INFINITY,
                    saturation: -1.0,
                },
            ]),
        );
        assert_bounded_matches_reference(&list, "huge_nan_radii");
        let regions = super::take_effect_regions_for_test();
        assert_eq!(regions, vec![crate::PixelRect::new(0, 0, 64, 64)]);
    }

    struct RecordingHost {
        calls: RefCell<Vec<(NodeId, usize, u64, u32, u32)>>,
    }

    impl RecordingHost {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PluginEffectHost for RecordingHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((
                context.node.clone(),
                context.effect_index,
                context.frame_index,
                frame.width(),
                frame.height(),
            ));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                if pixel[3] > 0 {
                    pixel[0] = 0;
                }
            }
            Ok(output)
        }
    }

    struct FillHost {
        calls: RefCell<Vec<(u32, u32)>>,
    }

    impl FillHost {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PluginEffectHost for FillHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((frame.width(), frame.height()));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                pixel.copy_from_slice(&[255, 0, 255, 255]);
            }
            Ok(output)
        }
    }

    struct WrongSizeHost;

    impl PluginEffectHost for WrongSizeHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            _frame: &Frame,
        ) -> RenderResult<Frame> {
            Frame::new(1, 1)
        }
    }

    fn plugin_effect(plugin: &str, padding: f32) -> LayerPluginEffect {
        LayerPluginEffect {
            plugin: plugin.to_owned(),
            params: serde_json::json!({}),
            padding,
        }
    }

    #[test]
    fn plugin_effect_only_affects_its_own_layer_and_reports_context() {
        let host = RecordingHost::new();
        let layer = Layer::solid(
            id("left"),
            Rect::new(0.0, 0.0, 2.0, 2.0),
            opaque(255, 0, 0),
        )
        .with_plugin_effect(plugin_effect("com.example.tint", 0.0));
        let list = DisplayList::new(4, 4)
            .with_frame_index(7)
            .with_layer(layer)
            .with_layer(Layer::solid(
                id("right"),
                Rect::new(2.0, 0.0, 2.0, 2.0),
                opaque(0, 255, 0),
            ));
        let frame = Renderer::new(Backend::Cpu)
            .unwrap()
            .render_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(frame.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(frame.pixel(1, 1), Some([0, 0, 0, 255]));
        assert_eq!(frame.pixel(2, 0), Some([0, 255, 0, 255]));
        assert_eq!(frame.pixel(3, 3), Some([0, 0, 0, 0]));
        let calls = host.calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], (id("left"), 0, 7, 2, 2));
    }

    #[test]
    fn plugin_effect_padding_expands_the_bounded_region_without_repainting_outside() {
        let host = FillHost::new();
        let list = DisplayList::new(6, 6).with_layer(
            Layer::solid(id("box"), Rect::new(1.0, 1.0, 2.0, 2.0), opaque(255, 0, 0))
                .with_plugin_effect(plugin_effect("com.example.fill", 1.0)),
        );
        let frame = Renderer::new(Backend::Cpu)
            .unwrap()
            .render_with_plugins(&list, Some(&host))
            .unwrap();
        assert_eq!(frame.pixel(0, 0), Some([255, 0, 255, 255]));
        assert_eq!(frame.pixel(3, 3), Some([255, 0, 255, 255]));
        assert_eq!(frame.pixel(4, 4), Some([0, 0, 0, 0]));
        assert_eq!(frame.pixel(1, 1), Some([255, 0, 255, 255]));
        assert_eq!(host.calls.borrow().as_slice(), &[(4, 4)]);
    }

    #[test]
    fn plugin_effects_on_groups_and_nested_groups_apply_to_composed_content() {
        let host = RecordingHost::new();
        let red = Layer::solid(id("red"), Rect::new(0.0, 0.0, 2.0, 2.0), opaque(255, 0, 0));
        let green = Layer::solid(id("green"), Rect::new(2.0, 0.0, 2.0, 2.0), opaque(0, 255, 0));
        let inner = Layer::group(id("inner"), vec![red, green])
            .with_plugin_effect(plugin_effect("com.example.inner", 0.0));
        let outer = Layer::group(id("outer"), vec![inner])
            .with_plugin_effect(plugin_effect("com.example.outer", 0.0));
        let list = DisplayList::new(4, 4).with_layer(outer);
        let frame = CpuRenderer::render_with_plugins(&list, Some(&host)).unwrap();
        assert_eq!(frame.pixel(0, 0), Some([0, 0, 0, 255]));
        assert_eq!(frame.pixel(2, 0), Some([0, 255, 0, 255]));
        let calls = host.calls.borrow();
        assert_eq!(calls.len(), 2);
        // Inner group effect runs on the composed children bounds (4x2); the
        // outer group effect runs on the full target scratch (4x4).
        assert_eq!(calls[0], (id("inner"), 0, 0, 4, 2));
        assert_eq!(calls[1], (id("outer"), 0, 0, 4, 4));
    }

    #[test]
    fn plugin_effects_require_a_host_and_reject_wrong_dimensions() {
        let list = DisplayList::new(4, 4).with_layer(
            Layer::solid(id("box"), Rect::new(0.0, 0.0, 2.0, 2.0), Color::WHITE)
                .with_plugin_effect(plugin_effect("com.example.tint", 0.0)),
        );
        for error in [
            CpuRenderer::render(&list).unwrap_err(),
            Renderer::new(Backend::Cpu)
                .unwrap()
                .render(&list)
                .unwrap_err(),
        ] {
            match error {
                RenderError::Invalid(message) => assert!(message.contains("no plugin host"), "{message}"),
                other => panic!("expected RenderError::Invalid, got {other:?}"),
            }
        }
        let error = CpuRenderer::render_with_plugins(&list, Some(&WrongSizeHost)).unwrap_err();
        match error {
            RenderError::Invalid(message) => {
                assert!(message.contains("expected 2x2"), "{message}");
                assert!(message.contains("returned"), "{message}");
            }
            other => panic!("expected RenderError::Invalid, got {other:?}"),
        }
    }

    #[test]
    fn plugin_effect_region_render_is_byte_identical_to_full_crop() {
        let list = DisplayList::new(14, 12)
            .with_background(Color::BLACK)
            .with_layer(
                Layer::solid(id("box"), Rect::new(2.0, 2.0, 4.0, 4.0), opaque(255, 0, 0))
                    .with_plugin_effect(plugin_effect("com.example.fill", 2.0)),
            );
        let renderer = Renderer::new(Backend::Cpu).unwrap();
        let full = renderer
            .render_with_plugins(&list, Some(&FillHost::new()))
            .unwrap();
        assert_eq!(full.pixel(8, 8), Some([0, 0, 0, 255]));
        let region = renderer
            .render_region_with_plugins(&list, Rect::new(0.0, 0.0, 12.0, 10.0), Some(&FillHost::new()))
            .unwrap();
        assert_eq!(region.width(), 12);
        assert_eq!(region.height(), 10);
        for y in 0..10 {
            for x in 0..12 {
                assert_eq!(
                    region.pixel(x, y),
                    full.pixel(x, y),
                    "region mismatch at {x},{y}"
                );
            }
        }
        assert_eq!(region.pixel(0, 0), Some([255, 0, 255, 255]));
        assert_eq!(region.pixel(8, 0), Some([0, 0, 0, 255]));
    }

    #[test]
    fn track_matte_alpha_luma_inverted_and_opacity_modes() {
        use crate::display::{Affine, LayerMask, MaskCombine, MaskShape};

        let matte = Layer::group(
            id("matte"),
            vec![
                Layer::solid(id("white"), Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE),
                Layer::solid(
                    id("red"),
                    Rect::new(8.0, 0.0, 8.0, 8.0),
                    Color::from_srgba8(255, 0, 0, 255),
                ),
            ],
        );
        for mode in [
            MatteMode::Alpha,
            MatteMode::Luma,
            MatteMode::AlphaInverted,
            MatteMode::LumaInverted,
        ] {
            let list = DisplayList::new(24, 8).with_layer(
                Layer::solid(
                    id("target"),
                    Rect::new(0.0, 0.0, 24.0, 8.0),
                    opaque(255, 0, 0),
                )
                .with_matte(LayerMatte::new(mode, vec![matte.clone()])),
            );
            let frame = CpuRenderer::render(&list).unwrap();
            let left = frame.pixel(4, 4).unwrap();
            let middle = frame.pixel(12, 4).unwrap();
            let right = frame.pixel(20, 4).unwrap();
            match mode {
                MatteMode::Alpha => {
                    assert_eq!(left[3], 255);
                    assert_eq!(middle[3], 255);
                    assert_eq!(right[3], 0);
                }
                MatteMode::Luma => {
                    assert_eq!(left[3], 255);
                    assert!((52..=56).contains(&middle[3]), "red luma alpha {}", middle[3]);
                    assert_eq!(right[3], 0);
                }
                MatteMode::AlphaInverted => {
                    assert_eq!(left[3], 0);
                    assert_eq!(middle[3], 0);
                    assert_eq!(right[3], 255);
                }
                MatteMode::LumaInverted => {
                    assert_eq!(left[3], 0);
                    assert!(
                        (199..=203).contains(&middle[3]),
                        "red luma inverse {}",
                        middle[3]
                    );
                    assert_eq!(right[3], 255);
                }
            }
        }

        let half_matte = Layer::solid(id("half"), Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE)
            .with_opacity(0.5);
        let list = DisplayList::new(8, 8).with_layer(
            Layer::solid(
                id("target"),
                Rect::new(0.0, 0.0, 8.0, 8.0),
                opaque(255, 0, 0),
            )
            .with_matte(LayerMatte::new(MatteMode::Alpha, vec![half_matte])),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        let alpha = frame.pixel(4, 4).unwrap()[3];
        assert!((126..=128).contains(&alpha), "half opacity alpha {alpha}");

        let empty = LayerMatte::new(MatteMode::Alpha, vec![]);
        let list = DisplayList::new(4, 4).with_layer(
            Layer::solid(id("target"), Rect::new(0.0, 0.0, 4.0, 4.0), Color::WHITE)
                .with_matte(empty),
        );
        assert_eq!(CpuRenderer::render(&list).unwrap().pixel(1, 1).unwrap()[3], 0);
        let inverted = LayerMatte::new(MatteMode::LumaInverted, vec![]);
        let list = DisplayList::new(4, 4).with_layer(
            Layer::solid(id("target"), Rect::new(0.0, 0.0, 4.0, 4.0), Color::WHITE)
                .with_matte(inverted),
        );
        assert_eq!(CpuRenderer::render(&list).unwrap().pixel(1, 1).unwrap()[3], 255);

        let masked = LayerMask {
            shape: MaskShape::Rect {
                x: 8.0,
                y: 0.0,
                width: 4.0,
                height: 8.0,
                corner_radius: 0.0,
            },
            affine: Affine::IDENTITY,
            feather: 0.0,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Add,
        };
        let masked_matte = Layer::solid(id("masked"), Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE)
            .with_mask(masked)
            .with_transform(Transform {
                position: ninocut_core::Vec3::new(8.0, 0.0, 0.0),
                ..Transform::identity()
            });
        let list = DisplayList::new(16, 8).with_layer(
            Layer::solid(id("target"), Rect::new(0.0, 0.0, 16.0, 8.0), opaque(0, 255, 0))
                .with_matte(LayerMatte::new(MatteMode::Alpha, vec![masked_matte])),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert_eq!(frame.pixel(10, 4).unwrap()[3], 255);
        assert_eq!(frame.pixel(14, 4).unwrap()[3], 0);
        assert_eq!(frame.pixel(2, 4).unwrap()[3], 0);
    }

    #[test]
    fn track_matte_applies_before_target_effects_supports_matte_effects_and_region_parity() {
        let matte = Layer::solid(id("matte"), Rect::new(12.0, 0.0, 8.0, 32.0), Color::WHITE);
        let target = Layer::solid(
            id("target"),
            Rect::new(0.0, 0.0, 32.0, 32.0),
            opaque(255, 0, 0),
        );
        let list = DisplayList::new(32, 32).with_layer(
            target
                .clone()
                .with_matte(LayerMatte::new(MatteMode::Alpha, vec![matte.clone()])),
        );
        let full = CpuRenderer::render(&list).unwrap();
        let repeat = CpuRenderer::render(&list).unwrap();
        assert_eq!(full.pixels(), repeat.pixels());
        assert_eq!(full.pixel(16, 16).unwrap()[3], 255);
        assert_eq!(full.pixel(8, 16).unwrap()[3], 0);
        assert_eq!(full.pixel(24, 16).unwrap()[3], 0);
        let region = crate::PixelRect::new(4, 4, 20, 20);
        let region_frame = CpuRenderer::render_region(&list, region).unwrap();
        assert_eq!(region_frame.pixels(), full.crop(region).unwrap().pixels());

        let blurred = DisplayList::new(32, 32).with_layer(
            target
                .clone()
                .with_effect(LayerEffect::Blur { radius: 4.0 })
                .with_matte(LayerMatte::new(MatteMode::Alpha, vec![matte.clone()])),
        );
        let frame = CpuRenderer::render(&blurred).unwrap();
        assert!(frame.pixel(22, 16).unwrap()[3] > 0);
        assert_eq!(frame.pixel(31, 16).unwrap()[3], 0);
        let blurred_region = crate::PixelRect::new(8, 8, 16, 16);
        assert_eq!(
            CpuRenderer::render_region(&blurred, blurred_region)
                .unwrap()
                .pixels(),
            frame.crop(blurred_region).unwrap().pixels()
        );

        let blurred_matte = Layer::solid(id("matte"), Rect::new(12.0, 0.0, 8.0, 32.0), Color::WHITE)
            .with_effect(LayerEffect::Blur { radius: 3.0 });
        let list = DisplayList::new(32, 32).with_layer(
            target
                .clone()
                .with_matte(LayerMatte::new(MatteMode::Alpha, vec![blurred_matte])),
        );
        let frame = CpuRenderer::render(&list).unwrap();
        assert!(frame.pixel(10, 16).unwrap()[3] > 0);
        assert_eq!(frame.pixel(2, 16).unwrap()[3], 0);
        assert_eq!(frame.pixel(16, 16).unwrap()[3], 255);

        let group = Layer::group(id("group"), vec![target])
            .with_opacity(0.5)
            .with_matte(LayerMatte::new(MatteMode::Alpha, vec![matte]));
        let list = DisplayList::new(32, 32).with_layer(group);
        let frame = CpuRenderer::render(&list).unwrap();
        let alpha = frame.pixel(16, 16).unwrap()[3];
        assert!((126..=128).contains(&alpha), "group opacity alpha {alpha}");
    }
}

#[cfg(test)]
mod linear_tests {
    use ninocut_core::{Color, NodeId, Rect};

    use super::CpuRenderer;
    use crate::display::{DisplayList, Layer};

    fn red_node() -> NodeId {
        NodeId::new("red").unwrap()
    }

    #[test]
    fn linear_cpu_render_is_premultiplied_and_encodes_to_srgb() {
        let list = DisplayList::new(4, 4)
            .with_background(Color::BLACK)
            .with_layer(Layer::solid(
                red_node(),
                Rect::new(0.0, 0.0, 2.0, 4.0),
                Color::from_srgba8(255, 0, 0, 255),
            ));
        let linear = CpuRenderer::render_linear_with_plugins(&list, None).unwrap();
        assert_eq!(linear.pixels()[0], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(linear.pixels()[15], [0.0, 0.0, 0.0, 1.0]);
        let encoded = linear.to_srgb_frame().unwrap();
        assert_eq!(encoded.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(encoded.pixel(3, 3), Some([0, 0, 0, 255]));
        assert_eq!(encoded, CpuRenderer::render(&list).unwrap());
    }

    #[test]
    fn linear_cpu_render_premultiplies_transparent_pixels() {
        let list = DisplayList::new(2, 1)
            .with_background(Color::TRANSPARENT)
            .with_layer(
                Layer::solid(
                    red_node(),
                    Rect::new(0.0, 0.0, 1.0, 1.0),
                    Color::from_srgba8(255, 0, 0, 255),
                )
                .with_opacity(0.5),
            );
        let linear = CpuRenderer::render_linear_with_plugins(&list, None).unwrap();
        assert_eq!(linear.pixels()[0], [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(linear.pixels()[1], [0.0, 0.0, 0.0, 0.0]);
        let encoded = linear.to_srgb_frame().unwrap();
        assert_eq!(
            encoded.pixel(0, 0),
            Some(Color::new(1.0, 0.0, 0.0, 0.5).to_srgba8())
        );
        assert_eq!(encoded, CpuRenderer::render(&list).unwrap());
    }
}
