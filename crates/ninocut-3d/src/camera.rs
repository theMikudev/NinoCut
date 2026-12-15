//! Scene cameras for the CPU 3D renderer.
//!
//! Projection follows the glTF / wgpu convention: the camera looks down its
//! local `-Z` axis in a right-handed coordinate system, clip-space `z` runs
//! from `0` at the near plane to `1` at the far plane, and `w` is positive in
//! front of the camera.
//!
//! glTF orthographic cameras store `xmag` and `ymag`; this crate interprets
//! them as the half-width and half-height of the view volume, as common glTF
//! viewers do.

use std::f32::consts::PI;

use ninocut_core::Vec3;

use crate::math::{Mat4, Vec3Ext};
use crate::model::{CameraProjection, Scene3D};
use crate::render::error::{RenderError, RenderErrorCode};

/// Far plane used when a glTF perspective camera omits `zfar`.
pub const DEFAULT_ZFAR: f32 = 1000.0;

/// Perspective or orthographic projection parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection {
    /// Vertical field of view in radians. `aspect` overrides the frame aspect
    /// ratio when it is `Some`, matching the optional glTF `aspectRatio`.
    Perspective {
        y_fov: f32,
        znear: f32,
        zfar: f32,
        aspect: Option<f32>,
    },
    /// `half_width` and `half_height` are the half-extents of the view volume.
    Orthographic {
        half_width: f32,
        half_height: f32,
        znear: f32,
        zfar: f32,
    },
}

impl Projection {
    /// Validate a perspective projection.
    pub fn perspective(
        y_fov: f32,
        znear: f32,
        zfar: f32,
        aspect: Option<f32>,
    ) -> Result<Self, RenderError> {
        let projection = Self::Perspective {
            y_fov,
            znear,
            zfar,
            aspect,
        };
        projection.validate()?;
        Ok(projection)
    }

    /// Validate an orthographic projection.
    pub fn orthographic(
        half_width: f32,
        half_height: f32,
        znear: f32,
        zfar: f32,
    ) -> Result<Self, RenderError> {
        let projection = Self::Orthographic {
            half_width,
            half_height,
            znear,
            zfar,
        };
        projection.validate()?;
        Ok(projection)
    }

    /// Near plane distance.
    #[must_use]
    pub const fn znear(self) -> f32 {
        match self {
            Self::Perspective { znear, .. } | Self::Orthographic { znear, .. } => znear,
        }
    }

    /// Far plane distance.
    #[must_use]
    pub const fn zfar(self) -> f32 {
        match self {
            Self::Perspective { zfar, .. } | Self::Orthographic { zfar, .. } => zfar,
        }
    }

    /// Reject values that would produce NaNs or a degenerate depth range.
    pub fn validate(self) -> Result<(), RenderError> {
        match self {
            Self::Perspective {
                y_fov,
                znear,
                zfar,
                aspect,
            } => {
                if !y_fov.is_finite() || y_fov <= 0.0 || y_fov >= PI {
                    return Err(RenderError::new(
                        RenderErrorCode::InvalidCamera,
                        format!("perspective vertical field of view {y_fov} must be in (0, pi)"),
                    ));
                }
                validate_depth_range(znear, zfar)?;
                if let Some(aspect) = aspect {
                    if !aspect.is_finite() || aspect <= 0.0 {
                        return Err(RenderError::new(
                            RenderErrorCode::InvalidCamera,
                            format!("camera aspect ratio {aspect} must be positive"),
                        ));
                    }
                }
                Ok(())
            }
            Self::Orthographic {
                half_width,
                half_height,
                znear,
                zfar,
            } => {
                if !half_width.is_finite() || half_width <= 0.0 {
                    return Err(RenderError::new(
                        RenderErrorCode::InvalidCamera,
                        format!("orthographic half width {half_width} must be positive"),
                    ));
                }
                if !half_height.is_finite() || half_height <= 0.0 {
                    return Err(RenderError::new(
                        RenderErrorCode::InvalidCamera,
                        format!("orthographic half height {half_height} must be positive"),
                    ));
                }
                validate_depth_range(znear, zfar)
            }
        }
    }

    /// Build the projection matrix for the given frame aspect ratio.
    ///
    /// A glTF-authored aspect ratio wins over the frame aspect ratio so the
    /// authored framing is preserved even if the output size differs.
    #[must_use]
    pub fn matrix(self, frame_aspect: f32) -> Mat4 {
        let frame_aspect = frame_aspect.max(1.0e-6);
        match self {
            Self::Perspective {
                y_fov,
                znear,
                zfar,
                aspect,
            } => {
                let aspect = aspect.unwrap_or(frame_aspect).max(1.0e-6);
                let near = znear.max(1.0e-4);
                let far = zfar.max(near + 1.0e-4);
                let fov = y_fov.clamp(1.0e-6, PI - 1.0e-6);
                let f = (fov * 0.5).tan().recip();
                Mat4::from_cols_array([
                    f / aspect,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    f,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    far / (near - far),
                    -1.0,
                    0.0,
                    0.0,
                    near * far / (near - far),
                    0.0,
                ])
            }
            Self::Orthographic {
                half_width,
                half_height,
                znear,
                zfar,
            } => {
                let half_width = half_width.max(1.0e-6);
                let half_height = half_height.max(1.0e-6);
                let near = znear.max(1.0e-4);
                let far = zfar.max(near + 1.0e-4);
                let depth = far - near;
                Mat4::from_cols_array([
                    half_width.recip(),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    half_height.recip(),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    -depth.recip(),
                    0.0,
                    0.0,
                    0.0,
                    -near / depth,
                    1.0,
                ])
            }
        }
    }
}

fn validate_depth_range(znear: f32, zfar: f32) -> Result<(), RenderError> {
    if !znear.is_finite() || znear <= 0.0 {
        return Err(RenderError::new(
            RenderErrorCode::InvalidCamera,
            format!("near plane {znear} must be positive"),
        ));
    }
    if !zfar.is_finite() || zfar <= znear {
        return Err(RenderError::new(
            RenderErrorCode::InvalidCamera,
            format!("far plane {zfar} must be greater than the near plane {znear}"),
        ));
    }
    Ok(())
}

/// A screen-space projection result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedPoint {
    /// Pixel coordinate, origin at the top-left corner.
    pub x: f32,
    /// Pixel coordinate, origin at the top-left corner.
    pub y: f32,
    /// Clip-space depth in `[0, 1]`; smaller is nearer.
    pub depth: f32,
}

/// A viewing camera in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCamera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub projection: Projection,
}

impl ViewCamera {
    /// Build a camera from an eye position, a look-at target, and an up vector.
    pub fn look_at(
        eye: Vec3,
        target: Vec3,
        up: Vec3,
        projection: Projection,
    ) -> Result<Self, RenderError> {
        let camera = Self {
            eye,
            target,
            up,
            projection,
        };
        camera.validate()?;
        Ok(camera)
    }

    /// Build a perspective camera.
    pub fn perspective(
        eye: Vec3,
        target: Vec3,
        up: Vec3,
        y_fov: f32,
        znear: f32,
        zfar: f32,
    ) -> Result<Self, RenderError> {
        Self::look_at(
            eye,
            target,
            up,
            Projection::perspective(y_fov, znear, zfar, None)?,
        )
    }

    /// Build an orthographic camera with the given half-extents.
    pub fn orthographic(
        eye: Vec3,
        target: Vec3,
        up: Vec3,
        half_width: f32,
        half_height: f32,
        znear: f32,
        zfar: f32,
    ) -> Result<Self, RenderError> {
        Self::look_at(
            eye,
            target,
            up,
            Projection::orthographic(half_width, half_height, znear, zfar)?,
        )
    }

    /// Build a camera from the glTF camera attached to a scene node.
    ///
    /// The node's world transform supplies the eye position, the view
    /// direction (local `-Z`), and the up vector (local `+Y`). A perspective
    /// camera without `zfar` uses [`DEFAULT_ZFAR`].
    pub fn from_scene(scene: &Scene3D, node: usize) -> Result<Self, RenderError> {
        let scene_node = scene.nodes.get(node).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidCamera,
                format!("camera node {node} is out of range"),
            )
        })?;
        let camera_index = scene_node.camera.ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidCamera,
                format!("node {node} has no camera"),
            )
        })?;
        let camera = scene.cameras.get(camera_index).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidCamera,
                format!("node {node} references missing camera {camera_index}"),
            )
        })?;
        let world = scene.node_world_transform(node).map_err(|error| {
            RenderError::new(
                RenderErrorCode::InvalidCamera,
                format!("camera node {node} has no usable world transform: {error}"),
            )
        })?;

        let eye = world.transform_point(Vec3::ZERO);
        let forward = world
            .transform_vector(Vec3::new(0.0, 0.0, -1.0))
            .normalize_or(Vec3::new(0.0, 0.0, -1.0));
        let up = world
            .transform_vector(Vec3::new(0.0, 1.0, 0.0))
            .normalize_or(Vec3::new(0.0, 1.0, 0.0));
        let target = eye.add(forward);

        let projection = match camera.projection {
            CameraProjection::Perspective {
                aspect_ratio,
                yfov,
                zfar,
                znear,
            } => Projection::perspective(
                yfov,
                znear,
                zfar.unwrap_or(DEFAULT_ZFAR),
                aspect_ratio.filter(|aspect| *aspect > 0.0),
            )?,
            CameraProjection::Orthographic {
                xmag,
                ymag,
                zfar,
                znear,
            } => Projection::orthographic(xmag, ymag, znear, zfar)?,
        };

        Self::look_at(eye, target, up, projection)
    }

    /// Reject a camera that cannot produce a stable view or projection.
    pub fn validate(&self) -> Result<(), RenderError> {
        if !self.eye.is_finite() || !self.target.is_finite() || !self.up.is_finite() {
            return Err(RenderError::new(
                RenderErrorCode::InvalidCamera,
                "camera position, target, and up vector must be finite",
            ));
        }
        let forward = self.target.sub(self.eye);
        if forward.length() <= f32::EPSILON {
            return Err(RenderError::new(
                RenderErrorCode::InvalidCamera,
                "camera position and target must differ",
            ));
        }
        if forward.cross(self.up).length() <= f32::EPSILON {
            return Err(RenderError::new(
                RenderErrorCode::InvalidCamera,
                "camera up vector must not be parallel to the view direction",
            ));
        }
        self.projection.validate()
    }

    /// World-to-view matrix.
    #[must_use]
    pub fn view_matrix(&self) -> Mat4 {
        let forward = self
            .target
            .sub(self.eye)
            .normalize_or(Vec3::new(0.0, 0.0, -1.0));
        let right = forward.cross(self.up).normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = right.cross(forward);
        Mat4::from_cols_array([
            right.x,
            up.x,
            -forward.x,
            0.0,
            right.y,
            up.y,
            -forward.y,
            0.0,
            right.z,
            up.z,
            -forward.z,
            0.0,
            -right.dot(self.eye),
            -up.dot(self.eye),
            forward.dot(self.eye),
            1.0,
        ])
    }

    /// Projection matrix for the given frame aspect ratio.
    #[must_use]
    pub fn projection_matrix(&self, aspect: f32) -> Mat4 {
        self.projection.matrix(aspect)
    }

    /// Combined world-to-clip matrix.
    #[must_use]
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection_matrix(aspect).mul(self.view_matrix())
    }

    /// World-to-screen projection with the frame aspect ratio derived from the
    /// pixel dimensions. Returns `None` outside the clip volume.
    #[must_use]
    pub fn project_to_screen(&self, width: u32, height: u32, point: Vec3) -> Option<ProjectedPoint> {
        if width == 0 || height == 0 {
            return None;
        }
        let aspect = width as f32 / height as f32;
        let clip = self
            .view_projection(aspect)
            .transform_homogeneous([point.x, point.y, point.z, 1.0]);
        if !clip.iter().all(|value| value.is_finite()) || clip[3] <= 1.0e-6 {
            return None;
        }
        if clip[2] < 0.0 || clip[2] > clip[3] {
            return None;
        }
        let inverse_w = clip[3].recip();
        let ndc_x = clip[0] * inverse_w;
        let ndc_y = clip[1] * inverse_w;
        let depth = clip[2] * inverse_w;
        Some(ProjectedPoint {
            x: (ndc_x * 0.5 + 0.5) * width as f32,
            y: (0.5 - ndc_y * 0.5) * height as f32,
            depth,
        })
    }

    /// Place the camera on an orbit around `target`.
    ///
    /// `yaw` and `pitch` are in radians; pitch is clamped just short of the
    /// poles so the up vector never becomes parallel to the view direction.
    pub fn orbit(
        target: Vec3,
        distance: f32,
        yaw: f32,
        pitch: f32,
        projection: Projection,
    ) -> Result<Self, RenderError> {
        if !target.is_finite() || !distance.is_finite() || distance <= 0.0 {
            return Err(RenderError::new(
                RenderErrorCode::InvalidCamera,
                "orbit target must be finite and distance must be positive",
            ));
        }
        if !yaw.is_finite() || !pitch.is_finite() {
            return Err(RenderError::new(
                RenderErrorCode::InvalidCamera,
                "orbit angles must be finite",
            ));
        }
        let limit = PI * 0.5 - 0.01;
        let pitch = pitch.clamp(-limit, limit);
        let horizontal = pitch.cos();
        let offset =
            Vec3::new(horizontal * yaw.sin(), pitch.sin(), horizontal * yaw.cos()).scale(distance);
        Self::look_at(
            target.add(offset),
            target,
            Vec3::new(0.0, 1.0, 0.0),
            projection,
        )
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::Vec3;

    use super::{Projection, ViewCamera};

    fn perspective() -> ViewCamera {
        ViewCamera::perspective(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
            std::f32::consts::FRAC_PI_3,
            0.1,
            100.0,
        )
        .expect("valid camera")
    }

    #[test]
    fn perspective_depth_runs_from_zero_to_one() {
        let camera = perspective();
        let matrix = camera.projection_matrix(1.0);
        let near = camera
            .view_matrix()
            .transform_point(Vec3::new(0.0, 0.0, 2.9));
        let far = camera
            .view_matrix()
            .transform_point(Vec3::new(0.0, 0.0, -97.0));
        let near_clip = matrix.transform_homogeneous([near.x, near.y, near.z, 1.0]);
        let far_clip = matrix.transform_homogeneous([far.x, far.y, far.z, 1.0]);
        assert!((near_clip[2] / near_clip[3]).abs() < 1.0e-4);
        assert!((far_clip[2] / far_clip[3] - 1.0).abs() < 1.0e-4);
    }

    #[test]
    fn orthographic_keeps_scale_with_depth() {
        let camera = ViewCamera::orthographic(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
            2.0,
            2.0,
            0.1,
            100.0,
        )
        .expect("valid camera");
        let near = camera
            .project_to_screen(100, 100, Vec3::new(0.5, 0.0, 1.0))
            .expect("near point visible");
        let far = camera
            .project_to_screen(100, 100, Vec3::new(0.5, 0.0, -1.0))
            .expect("far point visible");
        assert!((near.x - far.x).abs() < 1.0e-4);
        assert!((near.y - far.y).abs() < 1.0e-4);
        assert!(near.depth < far.depth);
    }

    #[test]
    fn perspective_shrinks_with_distance() {
        let camera = perspective();
        let near = camera
            .project_to_screen(100, 100, Vec3::new(1.0, 0.0, 1.0))
            .expect("near point visible");
        let far = camera
            .project_to_screen(100, 100, Vec3::new(1.0, 0.0, -1.0))
            .expect("far point visible");
        assert!((near.x - 50.0) > (far.x - 50.0) * 1.5);
    }

    #[test]
    fn points_behind_the_camera_are_not_projected() {
        let camera = perspective();
        assert!(
            camera
                .project_to_screen(100, 100, Vec3::new(0.0, 0.0, 10.0))
                .is_none()
        );
        assert!(
            camera
                .project_to_screen(100, 100, Vec3::new(0.0, 0.0, -200.0))
                .is_none()
        );
    }

    #[test]
    fn builds_a_camera_from_a_scene_node() {
        use crate::math::{LocalTransform, Trs};
        use crate::model::{Camera, CameraProjection, Node, Scene, Scene3D};

        let mut scene = Scene3D::default();
        scene.cameras = vec![Camera {
            name: Some("Shot".to_string()),
            projection: CameraProjection::Perspective {
                aspect_ratio: None,
                yfov: std::f32::consts::FRAC_PI_3,
                zfar: Some(200.0),
                znear: 0.25,
            },
        }];
        scene.nodes = vec![Node {
            name: None,
            parent: None,
            children: Vec::new(),
            local_transform: LocalTransform::Trs(Trs {
                translation: Vec3::new(0.0, 0.0, 5.0),
                ..Trs::identity()
            }),
            mesh: None,
            skin: None,
            camera: Some(0),
            light: None,
            weights: None,
        }];
        scene.scenes = vec![Scene {
            name: None,
            nodes: vec![0],
        }];
        scene.default_scene = Some(0);

        let camera = ViewCamera::from_scene(&scene, 0).expect("scene camera");
        assert_eq!(camera.eye, Vec3::new(0.0, 0.0, 5.0));
        assert!((camera.target.z - 4.0).abs() < 1.0e-6);
        assert_eq!(camera.projection.zfar(), 200.0);
        assert_eq!(camera.projection.znear(), 0.25);
    }

    #[test]
    fn rejects_degenerate_cameras() {
        assert!(
            ViewCamera::perspective(
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                1.0,
                0.1,
                10.0
            )
            .is_err()
        );
        assert!(Projection::perspective(1.0, 1.0, 0.5, None).is_err());
        assert!(Projection::orthographic(0.0, 1.0, 0.1, 10.0).is_err());
    }
}