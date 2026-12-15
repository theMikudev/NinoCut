//! Linear-blend skinning on the CPU.
//!
//! Joint matrices follow the glTF skinning equation
//! `joint_world * inverse_bind_matrix`. A skinned vertex is evaluated in world
//! space directly, so the mesh node's own world transform is not applied a
//! second time. Vertices with no usable weights fall back to the node's world
//! transform in the renderer.

use crate::math::Mat4;
use crate::model::Scene3D;
use crate::render::error::{RenderError, RenderErrorCode};

/// Compute one matrix per skin joint, in `skin.joints` order.
pub fn joint_matrices(scene: &Scene3D, skin_index: usize) -> Result<Vec<Mat4>, RenderError> {
    let skin = scene.skins.get(skin_index).ok_or_else(|| {
        RenderError::new(
            RenderErrorCode::InvalidSkin,
            format!("skin {skin_index} is out of range"),
        )
    })?;
    if skin.joints.is_empty() {
        return Err(RenderError::new(
            RenderErrorCode::InvalidSkin,
            format!("skin {skin_index} has no joints"),
        ));
    }
    if skin.inverse_bind_matrices.len() != skin.joints.len() {
        return Err(RenderError::new(
            RenderErrorCode::InvalidSkin,
            format!(
                "skin {skin_index} has {} joints but {} inverse bind matrices",
                skin.joints.len(),
                skin.inverse_bind_matrices.len()
            ),
        ));
    }

    let mut matrices = Vec::with_capacity(skin.joints.len());
    for (position, joint) in skin.joints.iter().copied().enumerate() {
        let world = scene.node_world_transform(joint).map_err(|error| {
            RenderError::new(
                RenderErrorCode::InvalidSkin,
                format!("skin {skin_index} joint {joint} has no world transform: {error}"),
            )
        })?;
        matrices.push(world.mul(skin.inverse_bind_matrices[position]));
    }
    Ok(matrices)
}

/// Blend up to four joint matrices for one vertex.
///
/// Returns `None` when all weights are zero, so the caller can use the mesh
/// node transform instead. Joint indices index into `matrices`, matching glTF
/// `JOINTS_0`; out-of-range indices are a typed error.
pub fn blend_joint_matrix(
    joints: [u16; 4],
    weights: [f32; 4],
    matrices: &[Mat4],
) -> Result<Option<Mat4>, RenderError> {
    let mut sum = 0.0f32;
    let mut blended = Mat4::zero();
    let mut used = false;
    for (joint, weight) in joints.iter().copied().zip(weights) {
        if !weight.is_finite() || weight <= 0.0 {
            continue;
        }
        let index = usize::from(joint);
        let matrix = matrices.get(index).ok_or_else(|| {
            RenderError::new(
                RenderErrorCode::InvalidSkin,
                format!("vertex references skin joint {index} but the skin has {} joints", matrices.len()),
            )
        })?;
        blended = blended.add(matrix.scale(weight));
        sum += weight;
        used = true;
    }
    if !used || !sum.is_finite() || sum <= f32::EPSILON {
        return Ok(None);
    }
    Ok(Some(blended.scale(sum.recip())))
}

#[cfg(test)]
mod tests {
    use ninocut_core::Vec3;

    use super::blend_joint_matrix;
    use crate::math::{Mat4, Vec3Ext};

    #[test]
    fn blending_identity_matrices_keeps_identity() {
        let matrices = [Mat4::identity(), Mat4::identity()];
        let blended = blend_joint_matrix([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0], &matrices)
            .expect("valid joints")
            .expect("non-zero weights");
        let transformed = blended.transform_point(Vec3::new(1.0, 2.0, 3.0));
        assert!(transformed.sub(Vec3::new(1.0, 2.0, 3.0)).length() < 1.0e-6);
    }

    #[test]
    fn zero_weights_fall_back_and_bad_joints_fail() {
        let matrices = [Mat4::identity()];
        assert!(
            blend_joint_matrix([0, 0, 0, 0], [0.0; 4], &matrices)
                .expect("valid joints")
                .is_none()
        );
        assert!(blend_joint_matrix([4, 0, 0, 0], [1.0, 0.0, 0.0, 0.0], &matrices).is_err());
    }
}