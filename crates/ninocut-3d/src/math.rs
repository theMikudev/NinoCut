//! Minimal 3D math used by the imported model.
//!
//! Time and frame values stay in `ninocut-core`, and translations, scales, and
//! bounds use its `Vec3`. Its `Transform` is a 2D Euler/anchor transform, so 3D
//! nodes use the quaternion-based `Trs` and `LocalTransform` in this module.

use ninocut_core::Vec3;
use serde::Serialize;

/// Quaternion in glTF order `(x, y, z, w)`, where `w` is the scalar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    /// Identity rotation.
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    #[must_use]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }

    #[must_use]
    pub const fn from_array(value: [f32; 4]) -> Self {
        Self::new(value[0], value[1], value[2], value[3])
    }

    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }

    /// Return the normalized quaternion, or the identity when it has no length.
    #[must_use]
    pub fn normalized(self) -> Self {
        let length_squared = self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w;
        if !length_squared.is_finite() || length_squared <= f32::EPSILON {
            return Self::IDENTITY;
        }
        let inverse = length_squared.sqrt().recip();
        Self::new(
            self.x * inverse,
            self.y * inverse,
            self.z * inverse,
            self.w * inverse,
        )
    }

    /// Dot product, useful for choosing the shortest interpolation arc.
    #[must_use]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z + self.w * other.w
    }

    /// Negate every component; the same rotation but the opposite hemisphere.
    #[must_use]
    pub const fn negate(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, -self.w)
    }

    /// Component-wise linear interpolation without normalization.
    #[must_use]
    pub fn lerp(self, other: Self, factor: f32) -> Self {
        let factor = factor.clamp(0.0, 1.0);
        Self::new(
            self.x + (other.x - self.x) * factor,
            self.y + (other.y - self.y) * factor,
            self.z + (other.z - self.z) * factor,
            self.w + (other.w - self.w) * factor,
        )
    }

    /// Normalized linear interpolation along the shortest arc.
    ///
    /// Falls back to the start rotation when both inputs are degenerate.
    #[must_use]
    pub fn nlerp(self, other: Self, factor: f32) -> Self {
        let a = self.normalized();
        let b = if a.dot(other) < 0.0 {
            other.negate()
        } else {
            other
        };
        a.lerp(b.normalized(), factor).normalized()
    }

    /// Spherical linear interpolation along the shortest arc.
    ///
    /// Near-parallel inputs use normalized linear interpolation to avoid a
    /// division by a vanishing sine, and the result is always normalized so
    /// repeated sampling stays stable.
    #[must_use]
    pub fn slerp(self, other: Self, factor: f32) -> Self {
        let a = self.normalized();
        let mut b = other.normalized();
        let mut dot = a.dot(b);
        if dot < 0.0 {
            b = b.negate();
            dot = -dot;
        }
        let factor = factor.clamp(0.0, 1.0);
        if dot > 0.9995 {
            return a.lerp(b, factor).normalized();
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sine = theta.sin();
        if !sine.is_finite() || sine.abs() <= f32::EPSILON {
            return a;
        }
        let start = ((1.0 - factor) * theta).sin() / sine;
        let end = (factor * theta).sin() / sine;
        Self::new(
            a.x * start + b.x * end,
            a.y * start + b.y * end,
            a.z * start + b.z * end,
            a.w * start + b.w * end,
        )
        .normalized()
    }
}

impl Default for Quat {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Translation, rotation, and scale in glTF order.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Trs {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Trs {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    #[must_use]
    pub fn to_matrix(self) -> Mat4 {
        Mat4::from_trs(self.translation, self.rotation, self.scale)
    }
}

impl Default for Trs {
    fn default() -> Self {
        Self::identity()
    }
}

/// Column-major 4x4 matrix, matching the glTF memory order.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Mat4 {
    #[must_use]
    pub const fn identity() -> Self {
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[must_use]
    pub const fn from_cols_array_2d(cols: [[f32; 4]; 4]) -> Self {
        Self { cols }
    }

    #[must_use]
    pub const fn to_cols_array_2d(self) -> [[f32; 4]; 4] {
        self.cols
    }

    #[must_use]
    pub const fn to_cols_array(self) -> [f32; 16] {
        [
            self.cols[0][0],
            self.cols[0][1],
            self.cols[0][2],
            self.cols[0][3],
            self.cols[1][0],
            self.cols[1][1],
            self.cols[1][2],
            self.cols[1][3],
            self.cols[2][0],
            self.cols[2][1],
            self.cols[2][2],
            self.cols[2][3],
            self.cols[3][0],
            self.cols[3][1],
            self.cols[3][2],
            self.cols[3][3],
        ]
    }

    /// Compose translation * rotation * scale, as glTF specifies for TRS nodes.
    #[must_use]
    pub fn from_trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        let q = rotation.normalized();
        let x2 = q.x + q.x;
        let y2 = q.y + q.y;
        let z2 = q.z + q.z;
        let xx = q.x * x2;
        let xy = q.x * y2;
        let xz = q.x * z2;
        let yy = q.y * y2;
        let yz = q.y * z2;
        let zz = q.z * z2;
        let wx = q.w * x2;
        let wy = q.w * y2;
        let wz = q.w * z2;

        Self {
            cols: [
                [
                    (1.0 - (yy + zz)) * scale.x,
                    (xy + wz) * scale.x,
                    (xz - wy) * scale.x,
                    0.0,
                ],
                [
                    (xy - wz) * scale.y,
                    (1.0 - (xx + zz)) * scale.y,
                    (yz + wx) * scale.y,
                    0.0,
                ],
                [
                    (xz + wy) * scale.z,
                    (yz - wx) * scale.z,
                    (1.0 - (xx + yy)) * scale.z,
                    0.0,
                ],
                [translation.x, translation.y, translation.z, 1.0],
            ],
        }
    }

    /// Build a matrix from a flat column-major array, matching glTF memory order.
    #[must_use]
    pub const fn from_cols_array(values: [f32; 16]) -> Self {
        Self {
            cols: [
                [values[0], values[1], values[2], values[3]],
                [values[4], values[5], values[6], values[7]],
                [values[8], values[9], values[10], values[11]],
                [values[12], values[13], values[14], values[15]],
            ],
        }
    }

    /// The zero matrix.
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            cols: [[0.0; 4]; 4],
        }
    }

    /// Matrix product `self * rhs`.
    #[must_use]
    pub fn mul(self, rhs: Self) -> Self {
        let mut output = [[0.0f32; 4]; 4];
        for (column, output_column) in output.iter_mut().enumerate() {
            for (row, value) in output_column.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for (index, source_column) in self.cols.iter().enumerate() {
                    sum += source_column[row] * rhs.cols[column][index];
                }
                *value = sum;
            }
        }
        Self { cols: output }
    }

    /// Transform a point with the implicit `w = 1`.
    #[must_use]
    pub fn transform_point(self, point: Vec3) -> Vec3 {
        let output = self.transform_homogeneous([point.x, point.y, point.z, 1.0]);
        Vec3::new(output[0], output[1], output[2])
    }

    /// Transform a direction with the implicit `w = 0`.
    #[must_use]
    pub fn transform_vector(self, vector: Vec3) -> Vec3 {
        let values = [vector.x, vector.y, vector.z, 0.0];
        let mut output = [0.0f32; 4];
        for (row, value) in output.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for (column, source) in self.cols.iter().enumerate() {
                sum += source[row] * values[column];
            }
            *value = sum;
        }
        Vec3::new(output[0], output[1], output[2])
    }

    /// Transform a homogeneous `(x, y, z, w)` vector.
    #[must_use]
    pub fn transform_homogeneous(self, values: [f32; 4]) -> [f32; 4] {
        let mut output = [0.0f32; 4];
        for (row, value) in output.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for (column, source) in self.cols.iter().enumerate() {
                sum += source[row] * values[column];
            }
            *value = sum;
        }
        output
    }

    /// Element-wise sum, used to blend skinning matrices.
    #[must_use]
    pub fn add(self, rhs: Self) -> Self {
        let mut output = [[0.0f32; 4]; 4];
        for (column, values) in output.iter_mut().enumerate() {
            for (row, value) in values.iter_mut().enumerate() {
                *value = self.cols[column][row] + rhs.cols[column][row];
            }
        }
        Self { cols: output }
    }

    /// Multiply every element by a scalar.
    #[must_use]
    pub fn scale(self, factor: f32) -> Self {
        let mut output = [[0.0f32; 4]; 4];
        for (column, values) in output.iter_mut().enumerate() {
            for (row, value) in values.iter_mut().enumerate() {
                *value = self.cols[column][row] * factor;
            }
        }
        Self { cols: output }
    }

    /// Transpose.
    #[must_use]
    pub fn transpose(self) -> Self {
        let mut output = [[0.0f32; 4]; 4];
        for (column, values) in output.iter_mut().enumerate() {
            for (row, value) in values.iter_mut().enumerate() {
                *value = self.cols[row][column];
            }
        }
        Self { cols: output }
    }

    /// Row-major copy of the upper-left 3x3 block.
    fn upper_left(self) -> [[f32; 3]; 3] {
        [
            [self.cols[0][0], self.cols[1][0], self.cols[2][0]],
            [self.cols[0][1], self.cols[1][1], self.cols[2][1]],
            [self.cols[0][2], self.cols[1][2], self.cols[2][2]],
        ]
    }

    /// General inverse, or `None` when the matrix is singular or non-finite.
    ///
    /// Uses the 3x3 block decomposition so affine matrices invert cheaply.
    #[must_use]
    pub fn inverse(self) -> Option<Self> {
        let values = [
            [self.cols[0][0], self.cols[1][0], self.cols[2][0], self.cols[3][0]],
            [self.cols[0][1], self.cols[1][1], self.cols[2][1], self.cols[3][1]],
            [self.cols[0][2], self.cols[1][2], self.cols[2][2], self.cols[3][2]],
            [self.cols[0][3], self.cols[1][3], self.cols[2][3], self.cols[3][3]],
        ];
        for row in values {
            if row.iter().any(|value| !value.is_finite()) {
                return None;
            }
        }

        let inverse = inverse_3x3(self.upper_left())?;
        let translation = [values[0][3], values[1][3], values[2][3]];
        let bottom = [values[3][0], values[3][1], values[3][2]];
        let far = values[3][3];
        let transformed_translation = [
            inverse[0][0] * translation[0]
                + inverse[0][1] * translation[1]
                + inverse[0][2] * translation[2],
            inverse[1][0] * translation[0]
                + inverse[1][1] * translation[1]
                + inverse[1][2] * translation[2],
            inverse[2][0] * translation[0]
                + inverse[2][1] * translation[1]
                + inverse[2][2] * translation[2],
        ];
        let transformed_bottom = [
            bottom[0] * inverse[0][0] + bottom[1] * inverse[1][0] + bottom[2] * inverse[2][0],
            bottom[0] * inverse[0][1] + bottom[1] * inverse[1][1] + bottom[2] * inverse[2][1],
            bottom[0] * inverse[0][2] + bottom[1] * inverse[1][2] + bottom[2] * inverse[2][2],
        ];
        let scale = far
            - (transformed_bottom[0] * translation[0]
                + transformed_bottom[1] * translation[1]
                + transformed_bottom[2] * translation[2]);
        if !scale.is_finite() || scale.abs() <= f32::EPSILON {
            return None;
        }
        let inverse_scale = scale.recip();

        let mut output = [[0.0f32; 4]; 4];
        for row in 0..3 {
            for column in 0..3 {
                output[column][row] = inverse[row][column]
                    + transformed_translation[row] * transformed_bottom[column] * inverse_scale;
            }
            output[3][row] = -transformed_translation[row] * inverse_scale;
        }
        for column in 0..3 {
            output[column][3] = -transformed_bottom[column] * inverse_scale;
        }
        output[3][3] = inverse_scale;
        Some(Self { cols: output })
    }

    /// Decompose an affine matrix into translation, rotation, and scale.
    ///
    /// This is the inverse of [`Mat4::from_trs`] for affine, non-reflecting
    /// matrices. Shear is folded into the rotation and reported as the nearest
    /// rotation. Returns `None` for non-finite values or a zero scale axis.
    #[must_use]
    pub fn to_trs(self) -> Option<Trs> {
        let translation = Vec3::new(self.cols[3][0], self.cols[3][1], self.cols[3][2]);
        let axis = |column: [f32; 4]| Vec3::new(column[0], column[1], column[2]);
        let x_axis = axis(self.cols[0]);
        let y_axis = axis(self.cols[1]);
        let z_axis = axis(self.cols[2]);
        let scale = Vec3::new(x_axis.length(), y_axis.length(), z_axis.length());
        if !translation.is_finite()
            || !scale.is_finite()
            || scale.x <= 1.0e-12
            || scale.y <= 1.0e-12
            || scale.z <= 1.0e-12
        {
            return None;
        }

        let m00 = self.cols[0][0] / scale.x;
        let m10 = self.cols[0][1] / scale.x;
        let m20 = self.cols[0][2] / scale.x;
        let m01 = self.cols[1][0] / scale.y;
        let m11 = self.cols[1][1] / scale.y;
        let m21 = self.cols[1][2] / scale.y;
        let m02 = self.cols[2][0] / scale.z;
        let m12 = self.cols[2][1] / scale.z;
        let m22 = self.cols[2][2] / scale.z;

        let determinant = m00 * (m11 * m22 - m12 * m21)
            - m01 * (m10 * m22 - m12 * m20)
            + m02 * (m10 * m21 - m11 * m20);
        if !determinant.is_finite() || determinant <= 1.0e-12 {
            return None;
        }

        let trace = m00 + m11 + m22;
        let rotation = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Quat::new(
                (m21 - m12) / s,
                (m02 - m20) / s,
                (m10 - m01) / s,
                0.25 * s,
            )
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            Quat::new(
                0.25 * s,
                (m01 + m10) / s,
                (m02 + m20) / s,
                (m21 - m12) / s,
            )
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            Quat::new(
                (m01 + m10) / s,
                0.25 * s,
                (m12 + m21) / s,
                (m02 - m20) / s,
            )
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            Quat::new(
                (m02 + m20) / s,
                (m12 + m21) / s,
                0.25 * s,
                (m10 - m01) / s,
            )
        };

        Some(Trs {
            translation,
            rotation: rotation.normalized(),
            scale,
        })
    }
    /// Inverse-transpose of the upper 3x3 block, for transforming normals.
    ///
    /// Returns `None` when the upper-left block is singular, so callers can
    /// report a degenerate transform instead of silently flipping normals.
    #[must_use]
    pub fn normal_matrix(self) -> Option<Self> {
        let upper = self.upper_left();
        let inverse = inverse_3x3(upper)?;
        let mut output = Self::identity();
        for row in 0..3 {
            for column in 0..3 {
                output.cols[column][row] = inverse[column][row];
            }
        }
        Some(output)
    }
}

fn inverse_3x3(m: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let a = m[0][0];
    let b = m[0][1];
    let c = m[0][2];
    let d = m[1][0];
    let e = m[1][1];
    let f = m[1][2];
    let g = m[2][0];
    let h = m[2][1];
    let i = m[2][2];

    let determinant = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if !determinant.is_finite() || determinant.abs() <= 1.0e-12 {
        return None;
    }
    let inverse_determinant = determinant.recip();
    Some([
        [
            (e * i - f * h) * inverse_determinant,
            (c * h - b * i) * inverse_determinant,
            (b * f - c * e) * inverse_determinant,
        ],
        [
            (f * g - d * i) * inverse_determinant,
            (a * i - c * g) * inverse_determinant,
            (c * d - a * f) * inverse_determinant,
        ],
        [
            (d * h - e * g) * inverse_determinant,
            (b * g - a * h) * inverse_determinant,
            (a * e - b * d) * inverse_determinant,
        ],
    ])
}

/// Small vector helpers for the embedded 3D math.
///
/// `ninocut_core::Vec3` is the shared type; this trait adds the operations the
/// renderer needs without introducing a second vector type.
pub(crate) trait Vec3Ext: Sized {
    fn dot(self, other: Vec3) -> f32;
    fn cross(self, other: Vec3) -> Vec3;
    fn length(self) -> f32;
    fn sub(self, other: Vec3) -> Vec3;
    fn add(self, other: Vec3) -> Vec3;
    fn scale(self, factor: f32) -> Vec3;
    fn is_finite(self) -> bool;
    /// Normalize, or return `fallback` when the vector has no usable length.
    fn normalize_or(self, fallback: Vec3) -> Vec3;
}

impl Vec3Ext for Vec3 {
    fn dot(self, other: Vec3) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    fn cross(self, other: Vec3) -> Vec3 {
        Vec3::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    fn sub(self, other: Vec3) -> Vec3 {
        Vec3::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }

    fn add(self, other: Vec3) -> Vec3 {
        Vec3::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }

    fn scale(self, factor: f32) -> Vec3 {
        Vec3::new(self.x * factor, self.y * factor, self.z * factor)
    }

    fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    fn normalize_or(self, fallback: Vec3) -> Vec3 {
        let length = self.length();
        if length.is_finite() && length > f32::EPSILON {
            self.scale(length.recip())
        } else {
            fallback
        }
    }
}

impl Default for Mat4 {
    fn default() -> Self {
        Self::identity()
    }
}

/// A node's locally authored transform, preserving whether it came from a matrix
/// or from translation/rotation/scale properties.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalTransform {
    Matrix { cols: [[f32; 4]; 4] },
    Trs(Trs),
}

impl LocalTransform {
    #[must_use]
    pub fn to_matrix(self) -> Mat4 {
        match self {
            Self::Matrix { cols } => Mat4::from_cols_array_2d(cols),
            Self::Trs(trs) => trs.to_matrix(),
        }
    }

    #[must_use]
    pub const fn is_matrix(self) -> bool {
        matches!(self, Self::Matrix { .. })
    }

    /// Express this transform as translation/rotation/scale.
    ///
    /// Matrix transforms decompose through `Mat4::to_trs`; TRS transforms are
    /// returned unchanged. Returns `None` when a matrix has an unusable scale
    /// axis.
    #[must_use]
    pub fn to_trs(self) -> Option<Trs> {
        match self {
            Self::Matrix { cols } => Mat4::from_cols_array_2d(cols).to_trs(),
            Self::Trs(trs) => Some(trs),
        }
    }}

impl Default for LocalTransform {
    fn default() -> Self {
        Self::Trs(Trs::identity())
    }
}

/// Axis-aligned bounding box in the coordinate space of the values it contains.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// An empty box that receives every point.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            min: Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY),
            max: Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY),
        }
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z
    }

    /// Expand the box to contain one point.
    pub fn include_point(&mut self, point: Vec3) {
        self.min.x = self.min.x.min(point.x);
        self.min.y = self.min.y.min(point.y);
        self.min.z = self.min.z.min(point.z);
        self.max.x = self.max.x.max(point.x);
        self.max.y = self.max.y.max(point.y);
        self.max.z = self.max.z.max(point.z);
    }

    /// Compute the bounds of a point sequence.
    #[must_use]
    pub fn from_points<I>(points: I) -> Self
    where
        I: IntoIterator<Item = Vec3>,
    {
        let mut bounds = Self::empty();
        for point in points {
            bounds.include_point(point);
        }
        bounds
    }

    /// Smallest box containing both inputs. Empty boxes are ignored.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            min: Vec3::new(
                self.min.x.min(other.min.x),
                self.min.y.min(other.min.y),
                self.min.z.min(other.min.z),
            ),
            max: Vec3::new(
                self.max.x.max(other.max.x),
                self.max.y.max(other.max.y),
                self.max.z.max(other.max.z),
            ),
        }
    }

    /// Transform the eight corners and return their enclosing axis-aligned box.
    #[must_use]
    pub fn transform(self, matrix: Mat4) -> Self {
        if self.is_empty() {
            return self;
        }
        let mut bounds = Self::empty();
        for x in [self.min.x, self.max.x] {
            for y in [self.min.y, self.max.y] {
                for z in [self.min.z, self.max.z] {
                    bounds.include_point(matrix.transform_point(Vec3::new(x, y, z)));
                }
            }
        }
        bounds
    }
}

impl Default for Aabb {
    fn default() -> Self {
        Self::empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{Aabb, LocalTransform, Mat4, Quat, Trs, Vec3Ext};
    use ninocut_core::Vec3;

    #[test]
    fn trs_translation_is_in_the_last_column() {
        let matrix = Mat4::from_trs(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::IDENTITY,
            Vec3::ONE,
        );
        assert_eq!(matrix.cols[3], [1.0, 2.0, 3.0, 1.0]);
        assert_eq!(
            matrix.transform_point(Vec3::ZERO),
            Vec3::new(1.0, 2.0, 3.0)
        );
    }

    #[test]
    fn parent_matrices_apply_to_children() {
        let parent = LocalTransform::Trs(Trs {
            translation: Vec3::new(10.0, 0.0, 0.0),
            ..Trs::identity()
        })
        .to_matrix();
        let child = LocalTransform::Trs(Trs {
            translation: Vec3::new(1.0, 2.0, 3.0),
            ..Trs::identity()
        })
        .to_matrix();
        let world = parent.mul(child);
        assert_eq!(
            world.transform_point(Vec3::ZERO),
            Vec3::new(11.0, 2.0, 3.0)
        );
    }

    #[test]
    fn inverse_round_trips_an_affine_transform() {
        let half_angle = std::f32::consts::FRAC_PI_6;
        let matrix = Mat4::from_trs(
            Vec3::new(2.0, -3.0, 4.0),
            Quat::new(0.0, half_angle.sin(), 0.0, half_angle.cos()),
            Vec3::new(2.0, 0.5, 3.0),
        );
        let inverse = matrix.inverse().expect("affine matrix is invertible");
        let point = Vec3::new(1.0, 2.0, 3.0);
        let transformed = matrix.transform_point(point);
        let round_trip = inverse.transform_point(transformed);
        assert!((round_trip.x - point.x).abs() < 1.0e-4);
        assert!((round_trip.y - point.y).abs() < 1.0e-4);
        assert!((round_trip.z - point.z).abs() < 1.0e-4);
        assert!(Mat4::zero().inverse().is_none());
    }

    #[test]
    fn normal_matrix_handles_non_uniform_scale() {
        let matrix = Mat4::from_trs(
            Vec3::new(1.0, 0.0, 0.0),
            Quat::IDENTITY,
            Vec3::new(2.0, 1.0, 1.0),
        );
        let normal_matrix = matrix.normal_matrix().expect("invertible scale");
        let transformed = normal_matrix
            .transform_vector(Vec3::new(1.0, 1.0, 0.0))
            .normalize_or(Vec3::ZERO);
        assert!((transformed.x - 0.447_213_6).abs() < 1.0e-4);
        assert!((transformed.y - 0.894_427_2).abs() < 1.0e-4);
    }

    #[test]
    fn matrix_decomposes_back_to_translation_rotation_scale() {
        let rotation = Quat::new(0.0, 0.3, 0.0, 0.953_939_36);
        let matrix = Mat4::from_trs(
            Vec3::new(4.0, -2.0, 7.0),
            rotation,
            Vec3::new(2.0, 3.0, 4.0),
        );
        let decomposed = matrix.to_trs().expect("affine matrix");
        assert!((decomposed.translation.x - 4.0).abs() < 1.0e-5);
        assert!((decomposed.translation.y + 2.0).abs() < 1.0e-5);
        assert!((decomposed.translation.z - 7.0).abs() < 1.0e-5);
        assert!((decomposed.scale.x - 2.0).abs() < 1.0e-5);
        assert!((decomposed.scale.y - 3.0).abs() < 1.0e-5);
        assert!((decomposed.scale.z - 4.0).abs() < 1.0e-5);
        assert!(decomposed.rotation.dot(rotation.normalized()) > 0.9999);

        let reflected = Mat4::from_cols_array([
            -1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ]);
        assert!(reflected.to_trs().is_none());
    }

    #[test]
    fn aabb_transform_covers_rotated_corners() {
        let bounds = Aabb {
            min: Vec3::ZERO,
            max: Vec3::new(1.0, 2.0, 0.0),
        };
        let half_angle = std::f32::consts::FRAC_PI_8;
        let rotation = Quat::new(0.0, 0.0, half_angle.sin(), half_angle.cos());
        let transformed = bounds.transform(Mat4::from_trs(Vec3::ZERO, rotation, Vec3::ONE));
        assert!(transformed.min.x < 0.0);
        assert!(transformed.max.y > 2.0);
    }
}
