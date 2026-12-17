//! 2D affine transforms used for world-space bounds.
//!
//! Only the Z rotation and XY scale contribute to 2D bounds; X/Y rotations and
//! Z scale are preserved in the transform but do not affect the axis-aligned
//! rectangle.

use ninocut_core::{Rect, Transform, Vec2};

/// Column-vector affine matrix: `x' = m11*x + m21*y + tx`,
/// `y' = m12*x + m22*y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2 {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Affine2 {
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// Build the local-to-parent affine from position, Z rotation, and XY
    /// scale. Rotation and scale pivot around the local origin; pivot-mode
    /// node bounds are already expressed relative to that pivot.
    #[must_use]
    pub fn from_transform(transform: &Transform) -> Self {
        let radians = transform.rotation.z.to_radians();
        let cosine = radians.cos();
        let sine = radians.sin();
        let scale_x = transform.scale.x;
        let scale_y = transform.scale.y;
        Self {
            m11: cosine * scale_x,
            m12: sine * scale_x,
            m21: -sine * scale_y,
            m22: cosine * scale_y,
            tx: transform.position.x,
            ty: transform.position.y,
        }
    }

    /// Compose a parent transform with a child transform: apply `child`
    /// first, then `self`.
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

    /// Axis-aligned bounds of the transformed rectangle.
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
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Rect, Transform, Vec2};

    use super::Affine2;

    #[test]
    fn identity_keeps_rectangles() {
        let rect = Rect::new(1.0, 2.0, 10.0, 20.0);
        assert_eq!(Affine2::IDENTITY.transform_rect(rect), rect);
    }

    #[test]
    fn translation_and_scale_compose() {
        let translate = Affine2::from_transform(&Transform::translation(10.0, 5.0, 0.0));
        let mut scaled_transform = Transform::identity();
        scaled_transform.scale = ninocut_core::Vec3::new(2.0, 3.0, 1.0);
        let scaled = Affine2::from_transform(&scaled_transform);
        let world = translate.compose(scaled);
        let rect = world.transform_rect(Rect::new(0.0, 0.0, 4.0, 2.0));
        assert_eq!(rect, Rect::new(10.0, 5.0, 8.0, 6.0));
    }

    #[test]
    fn rotation_grows_axis_aligned_bounds() {
        let mut transform = Transform::identity();
        transform.rotation.z = 45.0;
        let rotated = Affine2::from_transform(&transform);
        let rect = rotated.transform_rect(Rect::new(-1.0, -1.0, 2.0, 2.0));
        // A 2x2 square rotated by 45 degrees spans 2*sqrt(2) on each axis.
        let diagonal = 2.0 * 2.0_f32.sqrt();
        assert!((rect.width - diagonal).abs() < 1.0e-5, "width {}", rect.width);
        assert!((rect.height - diagonal).abs() < 1.0e-5);
        assert!((rect.x + diagonal / 2.0).abs() < 1.0e-5);
    }

    #[test]
    fn pivot_local_bounds_rotate_and_scale_around_position() {
        let mut transform = Transform::identity();
        transform.position = ninocut_core::Vec3::new(200.0, 100.0, 0.0);
        transform.rotation.z = 90.0;
        transform.scale = ninocut_core::Vec3::new(2.0, 1.0, 1.0);
        transform.anchor = Vec2::new(0.5, 0.5);
        let pivot_local = Rect::new(-50.0, -25.0, 100.0, 50.0);
        let bounds = Affine2::from_transform(&transform).transform_rect(pivot_local);
        assert!((bounds.x - 175.0).abs() < 1.0e-4, "x {}", bounds.x);
        assert!((bounds.y - 0.0).abs() < 1.0e-4, "y {}", bounds.y);
        assert!((bounds.width - 50.0).abs() < 1.0e-4);
        assert!((bounds.height - 200.0).abs() < 1.0e-4);
    }

    #[test]
    fn points_transform_correctly() {
        let transform = Affine2::from_transform(&Transform::translation(2.0, 3.0, 0.0));
        assert_eq!(
            transform.transform_point(Vec2::new(-1.0, 1.0)),
            Vec2::new(1.0, 4.0)
        );
    }
}