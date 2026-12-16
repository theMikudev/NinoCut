//! Addressable animatable properties.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::valid_identifier;
use crate::{AnimError, ValueKind};

/// A property that an animation channel drives.
///
/// The typed variants have a fixed value kind. The `Generic*` variants carry
/// an opaque channel name that later milestones (effects, shaders, plugins) can
/// use without changing the schema.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "channel", content = "name", rename_all = "snake_case")]
pub enum PropertyPath {
    Position,
    Rotation,
    Scale,
    Opacity,
    Visible,
    FillColor,
    Transform,
    GenericScalar(String),
    GenericColor(String),
    GenericTransform(String),
    GenericBool(String),
}

impl PropertyPath {
    #[must_use]
    pub const fn expected_kind(&self) -> ValueKind {
        match self {
            Self::Position | Self::Rotation | Self::Scale => ValueKind::Vec3,
            Self::Opacity => ValueKind::Scalar,
            Self::Visible => ValueKind::Bool,
            Self::FillColor => ValueKind::Color,
            Self::Transform => ValueKind::Transform,
            Self::GenericScalar(_) => ValueKind::Scalar,
            Self::GenericColor(_) => ValueKind::Color,
            Self::GenericTransform(_) => ValueKind::Transform,
            Self::GenericBool(_) => ValueKind::Bool,
        }
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        let name = match self {
            Self::GenericScalar(name)
            | Self::GenericColor(name)
            | Self::GenericTransform(name)
            | Self::GenericBool(name) => name,
            _ => return Ok(()),
        };
        valid_identifier(name).map_err(|reason| AnimError::InvalidChannelName {
            name: name.clone(),
            reason,
        })
    }
}

impl fmt::Display for PropertyPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Position => formatter.write_str("transform.position"),
            Self::Rotation => formatter.write_str("transform.rotation"),
            Self::Scale => formatter.write_str("transform.scale"),
            Self::Opacity => formatter.write_str("opacity"),
            Self::Visible => formatter.write_str("visible"),
            Self::FillColor => formatter.write_str("fill_color"),
            Self::Transform => formatter.write_str("transform"),
            Self::GenericScalar(name) => write!(formatter, "generic.scalar:{name}"),
            Self::GenericColor(name) => write!(formatter, "generic.color:{name}"),
            Self::GenericTransform(name) => write!(formatter, "generic.transform:{name}"),
            Self::GenericBool(name) => write!(formatter, "generic.bool:{name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PropertyPath;
    use crate::ValueKind;

    #[test]
    fn expected_kinds_are_typed() {
        assert_eq!(PropertyPath::Position.expected_kind(), ValueKind::Vec3);
        assert_eq!(PropertyPath::Rotation.expected_kind(), ValueKind::Vec3);
        assert_eq!(PropertyPath::Scale.expected_kind(), ValueKind::Vec3);
        assert_eq!(PropertyPath::Opacity.expected_kind(), ValueKind::Scalar);
        assert_eq!(PropertyPath::Visible.expected_kind(), ValueKind::Bool);
        assert_eq!(PropertyPath::FillColor.expected_kind(), ValueKind::Color);
        assert_eq!(PropertyPath::Transform.expected_kind(), ValueKind::Transform);
        assert_eq!(
            PropertyPath::GenericScalar("glow".to_owned()).expected_kind(),
            ValueKind::Scalar
        );
        assert_eq!(
            PropertyPath::GenericBool("mask.focus.enabled".to_owned()).expected_kind(),
            ValueKind::Bool
        );
    }

    #[test]
    fn generic_channel_names_are_validated() {
        assert!(PropertyPath::GenericScalar("effect.glow_intensity".to_owned())
            .validate()
            .is_ok());
        assert!(PropertyPath::GenericScalar(String::new()).validate().is_err());
        assert!(PropertyPath::GenericColor("bad name".to_owned())
            .validate()
            .is_err());
        assert!(PropertyPath::GenericBool("mask.focus.enabled".to_owned())
            .validate()
            .is_ok());
    }

    #[test]
    fn paths_round_trip_and_display() {
        let path = PropertyPath::GenericColor("stroke".to_owned());
        let json = serde_json::to_string(&path).unwrap();
        assert!(json.contains("generic_color"));
        let back: PropertyPath = serde_json::from_str(&json).unwrap();
        assert_eq!(back, path);
        assert_eq!(path.to_string(), "generic.color:stroke");
        assert_eq!(PropertyPath::Position.to_string(), "transform.position");
    }
}