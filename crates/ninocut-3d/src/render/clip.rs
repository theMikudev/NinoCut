//! Deterministic clipping and projection shared by the CPU and GPU renderers.
//!
//! Both backends classify triangles with the same pure near/far clipping and
//! viewport projection logic. The CPU renderer rasterizes the resulting polygon;
//! the GPU renderer uses the classification to keep its clipping, projection
//! degeneracy, and culling counters aligned with the CPU reference.

use ninocut_core::{Vec2, Vec3};

use crate::math::Mat4;

use super::raster::RasterVertex;

pub(crate) const CLIP_CAPACITY: usize = 8;

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClipInputVertex {
    pub world: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
    pub uv_normal: Vec2,
}

#[derive(Debug, Clone, Copy)]
struct ClipVertex {
    clip: [f32; 4],
    world: Vec3,
    normal: Vec3,
    uv: Vec2,
    uv_normal: Vec2,
}

impl ClipVertex {
    const EMPTY: Self = Self {
        clip: [0.0; 4],
        world: Vec3::ZERO,
        normal: Vec3::ZERO,
        uv: Vec2::ZERO,
        uv_normal: Vec2::ZERO,
    };
}

const ZERO_RASTER_VERTEX: RasterVertex = RasterVertex {
    x: 0.0,
    y: 0.0,
    depth: 0.0,
    inv_w: 1.0,
    world: Vec3::ZERO,
    normal: Vec3::ZERO,
    uv: Vec2::ZERO,
    uv_normal: Vec2::ZERO,
};

/// A triangle that survived clipping and projection.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClippedTriangle {
    pub vertices: [RasterVertex; CLIP_CAPACITY],
    pub count: usize,
    /// True when the near or far plane cut the original triangle.
    pub clipped: bool,
}

/// Result of the shared deterministic clip/projection classification.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TriangleClipResult {
    /// The triangle can be rasterized (possibly after clipping).
    Projected(ClippedTriangle),
    /// The clipped polygon has fewer than three vertices and is culled.
    Culled,
    /// The triangle has non-finite clip coordinates or fails projection.
    /// `clipped` is true when a surviving clipped polygon failed projection;
    /// the CPU reference counts those as both clipped and degenerate.
    Degenerate { clipped: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipPlane {
    Near,
    Far,
}

fn clip_distance(vertex: &ClipVertex, plane: ClipPlane) -> f32 {
    match plane {
        ClipPlane::Near => vertex.clip[2],
        ClipPlane::Far => vertex.clip[3] - vertex.clip[2],
    }
}

fn clip_polygon(input: &[ClipVertex], plane: ClipPlane, output: &mut [ClipVertex]) -> usize {
    if input.is_empty() || output.is_empty() {
        return 0;
    }
    let mut count = 0;
    for index in 0..input.len() {
        let current = input[index];
        let next = input[(index + 1) % input.len()];
        let current_distance = clip_distance(&current, plane);
        let next_distance = clip_distance(&next, plane);
        let current_inside = current_distance >= 0.0;
        let next_inside = next_distance >= 0.0;

        if current_inside {
            if count >= output.len() {
                return count;
            }
            output[count] = current;
            count += 1;
        }
        if current_inside != next_inside {
            let denominator = current_distance - next_distance;
            if denominator.abs() > 1.0e-12 {
                let factor = current_distance / denominator;
                if count >= output.len() {
                    return count;
                }
                output[count] = interpolate_vertex(current, next, factor);
                count += 1;
            }
        }
    }
    count
}

fn interpolate_vertex(a: ClipVertex, b: ClipVertex, factor: f32) -> ClipVertex {
    let lerp = |start: f32, end: f32| start + (end - start) * factor;
    ClipVertex {
        clip: [
            lerp(a.clip[0], b.clip[0]),
            lerp(a.clip[1], b.clip[1]),
            lerp(a.clip[2], b.clip[2]),
            lerp(a.clip[3], b.clip[3]),
        ],
        world: Vec3::new(
            lerp(a.world.x, b.world.x),
            lerp(a.world.y, b.world.y),
            lerp(a.world.z, b.world.z),
        ),
        normal: Vec3::new(
            lerp(a.normal.x, b.normal.x),
            lerp(a.normal.y, b.normal.y),
            lerp(a.normal.z, b.normal.z),
        ),
        uv: Vec2::new(lerp(a.uv.x, b.uv.x), lerp(a.uv.y, b.uv.y)),
        uv_normal: Vec2::new(
            lerp(a.uv_normal.x, b.uv_normal.x),
            lerp(a.uv_normal.y, b.uv_normal.y),
        ),
    }
}

fn project_vertex(vertex: &ClipVertex, width: u32, height: u32) -> Option<RasterVertex> {
    let w = vertex.clip[3];
    if !w.is_finite() || w <= 1.0e-6 {
        return None;
    }
    let inverse_w = w.recip();
    let ndc_x = vertex.clip[0] * inverse_w;
    let ndc_y = vertex.clip[1] * inverse_w;
    let depth = vertex.clip[2] * inverse_w;
    if !ndc_x.is_finite() || !ndc_y.is_finite() || !depth.is_finite() {
        return None;
    }
    Some(RasterVertex {
        x: (ndc_x * 0.5 + 0.5) * width as f32,
        y: (0.5 - ndc_y * 0.5) * height as f32,
        depth,
        inv_w: inverse_w,
        world: vertex.world,
        normal: vertex.normal,
        uv: vertex.uv,
        uv_normal: vertex.uv_normal,
    })
}

pub(crate) fn clip_and_project_triangle(
    view_projection: Mat4,
    corners: [ClipInputVertex; 3],
    width: u32,
    height: u32,
) -> TriangleClipResult {
    let mut polygon = [ClipVertex::EMPTY; 3];
    for (slot, corner) in polygon.iter_mut().zip(corners) {
        let clip = view_projection.transform_homogeneous([
            corner.world.x,
            corner.world.y,
            corner.world.z,
            1.0,
        ]);
        if !clip.iter().all(|value| value.is_finite()) {
            return TriangleClipResult::Degenerate { clipped: false };
        }
        *slot = ClipVertex {
            clip,
            world: corner.world,
            normal: corner.normal,
            uv: corner.uv,
            uv_normal: corner.uv_normal,
        };
    }

    let needs_near = polygon.iter().any(|vertex| vertex.clip[2] < 0.0);
    let needs_far = polygon
        .iter()
        .any(|vertex| vertex.clip[3] - vertex.clip[2] < 0.0);

    let mut near_buffer = [ClipVertex::EMPTY; CLIP_CAPACITY];
    let mut far_buffer = [ClipVertex::EMPTY; CLIP_CAPACITY];
    let mut clipped = &polygon[..];
    let mut count = 3usize;
    if needs_near {
        count = clip_polygon(clipped, ClipPlane::Near, &mut near_buffer);
        clipped = &near_buffer[..count];
    }
    if needs_far {
        let input = clipped;
        count = clip_polygon(input, ClipPlane::Far, &mut far_buffer);
        clipped = &far_buffer[..count];
    }
    if count < 3 {
        return TriangleClipResult::Culled;
    }

    let clipped_flag = needs_near || needs_far;
    let mut projected = [ZERO_RASTER_VERTEX; CLIP_CAPACITY];
    for (slot, vertex) in projected.iter_mut().zip(clipped.iter()) {
        match project_vertex(vertex, width, height) {
            Some(projected_vertex) => *slot = projected_vertex,
            None => return TriangleClipResult::Degenerate { clipped: clipped_flag },
        }
    }
    TriangleClipResult::Projected(ClippedTriangle {
        vertices: projected,
        count,
        clipped: clipped_flag,
    })
}
