//! Shared validation helpers for scene fields.

use ninocut_core::{AssetId, Color, NodeId, Time};

use crate::SceneError;

pub(crate) fn dimension(value: f32, context: &'static str) -> Result<(), SceneError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(SceneError::InvalidDimension { context, value });
    }
    Ok(())
}

pub(crate) fn color(color: Color, context: &'static str) -> Result<(), SceneError> {
    if !color.r.is_finite()
        || !color.g.is_finite()
        || !color.b.is_finite()
        || !color.a.is_finite()
    {
        return Err(SceneError::InvalidColor {
            context,
            reason: "components must be finite",
        });
    }
    if !(0.0..=1.0).contains(&color.a) {
        return Err(SceneError::InvalidColor {
            context,
            reason: "alpha must be within 0..=1",
        });
    }
    Ok(())
}

pub(crate) fn non_negative(
    value: f32,
    id: &NodeId,
    field: &'static str,
) -> Result<(), SceneError> {
    if !value.is_finite() || value < 0.0 {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("{field} must be finite and non-negative, got {value}"),
        });
    }
    Ok(())
}

pub(crate) fn positive(value: f32, id: &NodeId, field: &'static str) -> Result<(), SceneError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("{field} must be finite and greater than zero, got {value}"),
        });
    }
    Ok(())
}

pub(crate) fn time_non_negative(
    time: Time,
    id: &NodeId,
    field: &'static str,
) -> Result<(), SceneError> {
    if time.denominator <= 0 {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("{field} must have a positive denominator"),
        });
    }
    if time.numerator < 0 {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("{field} must not be negative"),
        });
    }
    Ok(())
}

pub(crate) fn time(time: Time, id: &NodeId, field: &'static str) -> Result<(), SceneError> {
    if time.denominator <= 0 {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("{field} must have a positive denominator"),
        });
    }
    Ok(())
}

pub(crate) fn asset(asset: &AssetId, id: &NodeId) -> Result<(), SceneError> {
    AssetId::new(asset.as_str()).map_err(|error| SceneError::InvalidNode {
        id: id.clone(),
        reason: format!("invalid asset id '{asset}': {error}"),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ninocut_core::{AssetId, Color, NodeId, Time};

    use super::{asset, color, dimension, non_negative, time_non_negative};

    fn node_id() -> NodeId {
        NodeId::new("node").unwrap()
    }

    #[test]
    fn dimensions_must_be_positive_and_finite() {
        assert!(dimension(1920.0, "width").is_ok());
        assert!(dimension(0.0, "width").is_err());
        assert!(dimension(-1.0, "width").is_err());
        assert!(dimension(f32::NAN, "width").is_err());
    }

    #[test]
    fn alpha_must_be_normalized() {
        assert!(color(Color::BLACK, "fill").is_ok());
        assert!(color(Color::new(0.0, 0.0, 0.0, 2.0), "fill").is_err());
        assert!(color(Color::new(f32::NAN, 0.0, 0.0, 1.0), "fill").is_err());
    }

    #[test]
    fn node_numbers_and_times_are_validated() {
        assert!(non_negative(0.0, &node_id(), "size").is_ok());
        assert!(non_negative(-1.0, &node_id(), "size").is_err());
        assert!(time_non_negative(Time::ZERO, &node_id(), "source_in").is_ok());
        assert!(time_non_negative(Time::new(-1, 2).unwrap(), &node_id(), "source_in").is_err());
    }

    #[test]
    fn asset_ids_are_revalidated() {
        assert!(asset(&AssetId::new("video.mp4").unwrap(), &node_id()).is_ok());
        let malformed = AssetId::new("ok").unwrap();
        assert!(asset(&malformed, &node_id()).is_ok());
    }
}