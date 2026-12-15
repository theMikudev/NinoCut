//! Deterministic primitive geometry builders.
//!
//! These helpers author small [`Scene3D`] values without any external asset:
//! a box with one quad per face, a subdivided XY plane, and a UV sphere. All
//! builders produce indexed triangle geometry with outward counter-clockwise
//! winding, per-vertex normals, a `TEXCOORD_0` set, and a single default
//! material. Vertex and triangle order is fixed, so the same arguments always
//! produce byte-identical arrays.
//!
//! Coordinates follow glTF: right-handed, `+Y` up, cameras look down `-Z`, and
//! UV `(0, 0)` is the top-left corner of a texture.

use std::f32::consts::PI;
use std::fmt;

use ninocut_core::Vec3;
use serde::Serialize;

use crate::math::{Aabb, LocalTransform};
use crate::model::{
    AssetInfo, Material, Mesh, Node, Primitive, PrimitiveMode, Scene, Scene3D,
};

/// Upper bound on subdivisions along one grid axis or around one sphere axis.
pub const MAX_GEOMETRY_SUBDIVISIONS: u32 = 1024;

/// Stable failure class for geometry builders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GeometryErrorCode {
    /// An extent, radius, or size component is zero, negative, or non-finite.
    InvalidSize,
    /// A subdivision, segment, or ring count is outside the supported range.
    InvalidSubdivision,
    /// The requested mesh would exceed the 32-bit index range.
    TooManyVertices,
}

impl GeometryErrorCode {
    /// Machine-readable name used in reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSize => "invalid_size",
            Self::InvalidSubdivision => "invalid_subdivision",
            Self::TooManyVertices => "too_many_vertices",
        }
    }
}

/// A typed, machine-readable geometry builder failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GeometryError {
    pub code: GeometryErrorCode,
    pub message: String,
}

impl GeometryError {
    #[must_use]
    pub fn new(code: GeometryErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Stable error class.
    #[must_use]
    pub const fn code(&self) -> GeometryErrorCode {
        self.code
    }
}

impl fmt::Display for GeometryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for GeometryError {}

/// Build an axis-aligned box centered at the origin.
///
/// Every face has its own four vertices and a flat outward normal, producing
/// 24 vertices and 36 indices. `size` is the full extent on each axis.
pub fn cube(size: Vec3) -> Result<Scene3D, GeometryError> {
    validate_size(size.x, "x")?;
    validate_size(size.y, "y")?;
    validate_size(size.z, "z")?;
    let half = Vec3::new(size.x * 0.5, size.y * 0.5, size.z * 0.5);

    // Face basis: outward normal, in-plane U, in-plane V with `U x V = N`.
    let faces = [
        (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), Vec3::new(0.0, 1.0, 0.0)),
        (Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0)),
        (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0)),
        (Vec3::new(0.0, -1.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        (Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
        (Vec3::new(0.0, 0.0, -1.0), Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
    ];
    let corner_factors = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let corner_uvs = [
        (0.0f32, 0.0f32),
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
    ];

    let mut positions = Vec::with_capacity(24);
    let mut normals = Vec::with_capacity(24);
    let mut tex_coords = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);

    for (face, (normal, u_axis, v_axis)) in faces.iter().enumerate() {
        let center = Vec3::new(
            normal.x * half.x,
            normal.y * half.y,
            normal.z * half.z,
        );
        let u = Vec3::new(u_axis.x * half.x, u_axis.y * half.y, u_axis.z * half.z);
        let v = Vec3::new(v_axis.x * half.x, v_axis.y * half.y, v_axis.z * half.z);
        for (corner, (fu, fv)) in corner_factors.iter().enumerate() {
            positions.push(Vec3::new(
                center.x + u.x * fu + v.x * fv,
                center.y + u.y * fu + v.y * fv,
                center.z + u.z * fu + v.z * fv,
            ));
            normals.push(*normal);
            tex_coords.push(ninocut_core::Vec2::new(corner_uvs[corner].0, corner_uvs[corner].1));
        }
        let base = (face * 4) as u32;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    Ok(primitive_scene("Cube", positions, normals, tex_coords, indices))
}

/// Build a subdivided rectangle in the XY plane facing `+Z`.
///
/// `subdivisions` is the number of cells along each axis. The result has
/// `(subdivisions + 1)^2` vertices and `6 * subdivisions^2` indices, centered
/// on the origin. UVs span `[0, 1]` from top-left to bottom-right.
pub fn plane(width: f32, height: f32, subdivisions: u32) -> Result<Scene3D, GeometryError> {
    validate_size(width, "width")?;
    validate_size(height, "height")?;
    if subdivisions == 0 || subdivisions > MAX_GEOMETRY_SUBDIVISIONS {
        return Err(GeometryError::new(
            GeometryErrorCode::InvalidSubdivision,
            format!(
                "plane subdivisions {subdivisions} must be in 1..={MAX_GEOMETRY_SUBDIVISIONS}"
            ),
        ));
    }
    let cells = subdivisions as usize;
    let columns = cells + 1;
    let vertex_count = columns
        .checked_mul(columns)
        .ok_or_else(|| too_many("plane"))?;
    let index_count = cells
        .checked_mul(cells)
        .and_then(|count| count.checked_mul(6))
        .ok_or_else(|| too_many("plane"))?;
    ensure_u32(vertex_count, "plane")?;

    let half_width = width * 0.5;
    let half_height = height * 0.5;
    let step = 1.0 / subdivisions as f32;
    let mut positions = Vec::with_capacity(vertex_count);
    let mut normals = Vec::with_capacity(vertex_count);
    let mut tex_coords = Vec::with_capacity(vertex_count);
    for row in 0..columns {
        let v = row as f32 * step;
        let y = half_height - v * height;
        for column in 0..columns {
            let u = column as f32 * step;
            let x = -half_width + u * width;
            positions.push(Vec3::new(x, y, 0.0));
            normals.push(Vec3::new(0.0, 0.0, 1.0));
            tex_coords.push(ninocut_core::Vec2::new(u, v));
        }
    }

    let mut indices = Vec::with_capacity(index_count);
    for row in 0..cells {
        for column in 0..cells {
            let top_left = (row * columns + column) as u32;
            let bottom_left = ((row + 1) * columns + column) as u32;
            let bottom_right = ((row + 1) * columns + column + 1) as u32;
            let top_right = (row * columns + column + 1) as u32;
            indices.extend_from_slice(&[
                top_left,
                bottom_left,
                bottom_right,
                top_left,
                bottom_right,
                top_right,
            ]);
        }
    }

    Ok(primitive_scene("Plane", positions, normals, tex_coords, indices))
}

/// Build a UV sphere centered at the origin.
///
/// `segments` is the longitude division count (at least 3) and `rings` is the
/// latitude division count (at least 2). The poles are single vertices, so the
/// mesh has `segments * (rings - 1) + 2` vertices and `2 * segments * (rings -
/// 1)` triangles without degenerate pole quads. Normals equal the normalized
/// position and UVs run from the north pole (`v = 0`) to the south pole (`v =
/// 1`).
pub fn uv_sphere(radius: f32, segments: u32, rings: u32) -> Result<Scene3D, GeometryError> {
    validate_size(radius, "radius")?;
    if !(3..=MAX_GEOMETRY_SUBDIVISIONS).contains(&segments) {
        return Err(GeometryError::new(
            GeometryErrorCode::InvalidSubdivision,
            format!("sphere segments {segments} must be in 3..={MAX_GEOMETRY_SUBDIVISIONS}"),
        ));
    }
    if !(2..=MAX_GEOMETRY_SUBDIVISIONS).contains(&rings) {
        return Err(GeometryError::new(
            GeometryErrorCode::InvalidSubdivision,
            format!("sphere rings {rings} must be in 2..={MAX_GEOMETRY_SUBDIVISIONS}"),
        ));
    }

    let longitude = segments as usize;
    let latitudes = rings as usize;
    let vertex_count = longitude
        .checked_mul(latitudes - 1)
        .and_then(|count| count.checked_add(2))
        .ok_or_else(|| too_many("sphere"))?;
    let triangle_count = longitude
        .checked_mul(latitudes - 1)
        .and_then(|count| count.checked_mul(2))
        .ok_or_else(|| too_many("sphere"))?;
    let index_count = triangle_count.checked_mul(3).ok_or_else(|| too_many("sphere"))?;
    ensure_u32(vertex_count, "sphere")?;

    let mut positions = Vec::with_capacity(vertex_count);
    let mut normals = Vec::with_capacity(vertex_count);
    let mut tex_coords = Vec::with_capacity(vertex_count);

    positions.push(Vec3::new(0.0, radius, 0.0));
    normals.push(Vec3::new(0.0, 1.0, 0.0));
    tex_coords.push(ninocut_core::Vec2::new(0.5, 0.0));

    for ring in 1..latitudes {
        let theta = PI * ring as f32 / rings as f32;
        let (sin_theta, cos_theta) = theta.sin_cos();
        for segment in 0..longitude {
            let phi = 2.0 * PI * segment as f32 / segments as f32;
            let (sin_phi, cos_phi) = phi.sin_cos();
            let normal = Vec3::new(sin_theta * cos_phi, cos_theta, sin_theta * sin_phi);
            positions.push(Vec3::new(
                normal.x * radius,
                normal.y * radius,
                normal.z * radius,
            ));
            normals.push(normal);
            tex_coords.push(ninocut_core::Vec2::new(
                segment as f32 / segments as f32,
                ring as f32 / rings as f32,
            ));
        }
    }

    let bottom = (1 + longitude * (latitudes - 1)) as u32;
    positions.push(Vec3::new(0.0, -radius, 0.0));
    normals.push(Vec3::new(0.0, -1.0, 0.0));
    tex_coords.push(ninocut_core::Vec2::new(0.5, 1.0));

    let mut indices = Vec::with_capacity(index_count);
    let ring_start = |ring: usize| -> u32 { (1 + (ring - 1) * longitude) as u32 };
    let top = 0u32;
    for segment in 0..longitude {
        let next = (segment + 1) % longitude;
        indices.extend_from_slice(&[
            top,
            ring_start(1) + next as u32,
            ring_start(1) + segment as u32,
        ]);
    }
    for ring in 1..latitudes - 1 {
        let current = ring_start(ring);
        let below = ring_start(ring + 1);
        for segment in 0..longitude {
            let next = (segment + 1) % longitude;
            let a = current + segment as u32;
            let b = current + next as u32;
            let c = below + next as u32;
            let d = below + segment as u32;
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    let last_ring = ring_start(latitudes - 1);
    for segment in 0..longitude {
        let next = (segment + 1) % longitude;
        indices.extend_from_slice(&[
            bottom,
            last_ring + segment as u32,
            last_ring + next as u32,
        ]);
    }

    Ok(primitive_scene("Sphere", positions, normals, tex_coords, indices))
}

fn validate_size(value: f32, label: &str) -> Result<(), GeometryError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(GeometryError::new(
            GeometryErrorCode::InvalidSize,
            format!("{label} {value} must be a positive finite number"),
        ));
    }
    Ok(())
}

fn too_many(kind: &str) -> GeometryError {
    GeometryError::new(
        GeometryErrorCode::TooManyVertices,
        format!("{kind} geometry exceeds the 32-bit index range"),
    )
}

fn ensure_u32(count: usize, kind: &str) -> Result<(), GeometryError> {
    if count > u32::MAX as usize {
        return Err(too_many(kind));
    }
    Ok(())
}

fn primitive_scene(
    name: &str,
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    tex_coords: Vec<ninocut_core::Vec2>,
    indices: Vec<u32>,
) -> Scene3D {
    let bounds = Aabb::from_points(positions.iter().copied());
    let primitive = Primitive {
        positions,
        normals,
        tex_coords: vec![tex_coords],
        joints_0: None,
        weights_0: None,
        indices,
        indexed: true,
        mode: PrimitiveMode::Triangles,
        material: Some(0),
        bounds,
        morph_target_count: 0,
    };
    Scene3D {
        asset: AssetInfo {
            version: "2.0".to_string(),
            generator: Some("ninocut-3d geometry builder".to_string()),
            copyright: None,
        },
        scenes: vec![Scene {
            name: Some(name.to_string()),
            nodes: vec![0],
        }],
        default_scene: Some(0),
        nodes: vec![Node {
            name: Some(name.to_string()),
            parent: None,
            children: Vec::new(),
            local_transform: LocalTransform::default(),
            mesh: Some(0),
            skin: None,
            camera: None,
            light: None,
            weights: None,
        }],
        meshes: vec![Mesh {
            name: Some(name.to_string()),
            primitives: vec![primitive],
            weights: None,
        }],
        materials: vec![Material {
            name: Some("Geometry".to_string()),
            metallic_factor: 0.0,
            roughness_factor: 0.6,
            ..Material::default()
        }],
        ..Scene3D::default()
    }
}