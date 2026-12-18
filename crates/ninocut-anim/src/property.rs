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
    StyleColor,
    FontSize,
    LetterSpacing,
    Size,
    CornerRadius,
    StrokeWidth,
    StrokeColor,
    GenericScalar(String),
    GenericColor(String),
    GenericTransform(String),
    GenericBool(String),
    GenericVec2(String),
    GenericVec3(String),
    GenericVec4(String),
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
            Self::StyleColor => ValueKind::Color,
            Self::FontSize => ValueKind::Scalar,
            Self::LetterSpacing => ValueKind::Scalar,
            Self::Size => ValueKind::Vec2,
            Self::CornerRadius => ValueKind::Scalar,
            Self::StrokeWidth => ValueKind::Scalar,
            Self::StrokeColor => ValueKind::Color,
            Self::GenericScalar(_) => ValueKind::Scalar,
            Self::GenericColor(_) => ValueKind::Color,
            Self::GenericTransform(_) => ValueKind::Transform,
            Self::GenericBool(_) => ValueKind::Bool,
            Self::GenericVec2(_) => ValueKind::Vec2,
            Self::GenericVec3(_) => ValueKind::Vec3,
            Self::GenericVec4(_) => ValueKind::Vec4,
        }
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        let name = match self {
            Self::GenericScalar(name)
            | Self::GenericColor(name)
            | Self::GenericTransform(name)
            | Self::GenericBool(name)
            | Self::GenericVec2(name)
            | Self::GenericVec3(name)
            | Self::GenericVec4(name) => name,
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
            Self::StyleColor => formatter.write_str("style.color"),
            Self::FontSize => formatter.write_str("style.font_size"),
            Self::LetterSpacing => formatter.write_str("style.letter_spacing"),
            Self::Size => formatter.write_str("size"),
            Self::CornerRadius => formatter.write_str("corner_radius"),
            Self::StrokeWidth => formatter.write_str("stroke.width"),
            Self::StrokeColor => formatter.write_str("stroke.color"),
            Self::GenericScalar(name) => write!(formatter, "generic.scalar:{name}"),
            Self::GenericColor(name) => write!(formatter, "generic.color:{name}"),
            Self::GenericTransform(name) => write!(formatter, "generic.transform:{name}"),
            Self::GenericBool(name) => write!(formatter, "generic.bool:{name}"),
            Self::GenericVec2(name) => write!(formatter, "generic.vec2:{name}"),
            Self::GenericVec3(name) => write!(formatter, "generic.vec3:{name}"),
            Self::GenericVec4(name) => write!(formatter, "generic.vec4:{name}"),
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
        assert_eq!(PropertyPath::StyleColor.expected_kind(), ValueKind::Color);
        assert_eq!(PropertyPath::FontSize.expected_kind(), ValueKind::Scalar);
        assert_eq!(PropertyPath::LetterSpacing.expected_kind(), ValueKind::Scalar);
        assert_eq!(PropertyPath::Size.expected_kind(), ValueKind::Vec2);
        assert_eq!(PropertyPath::CornerRadius.expected_kind(), ValueKind::Scalar);
        assert_eq!(PropertyPath::StrokeWidth.expected_kind(), ValueKind::Scalar);
        assert_eq!(PropertyPath::StrokeColor.expected_kind(), ValueKind::Color);
        assert_eq!(
            PropertyPath::GenericScalar("glow".to_owned()).expected_kind(),
            ValueKind::Scalar
        );
        assert_eq!(
            PropertyPath::GenericBool("mask.focus.enabled".to_owned()).expected_kind(),
            ValueKind::Bool
        );
        assert_eq!(
            PropertyPath::GenericVec2("plugin_effect.0.offset".to_owned()).expected_kind(),
            ValueKind::Vec2
        );
        assert_eq!(
            PropertyPath::GenericVec3("plugin_effect.0.bias".to_owned()).expected_kind(),
            ValueKind::Vec3
        );
        assert_eq!(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()).expected_kind(),
            ValueKind::Vec4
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
        assert!(PropertyPath::GenericVec2("plugin_effect.0.offset".to_owned())
            .validate()
            .is_ok());
        assert!(PropertyPath::GenericVec3("plugin_effect.0.bias".to_owned())
            .validate()
            .is_ok());
        assert!(PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned())
            .validate()
            .is_ok());
        assert!(PropertyPath::GenericVec2("bad vec".to_owned()).validate().is_err());
        assert!(PropertyPath::GenericVec3("../escape".to_owned()).validate().is_err());
        assert!(PropertyPath::GenericVec4("bad vec".to_owned()).validate().is_err());
        assert!(PropertyPath::GenericVec4("../escape".to_owned()).validate().is_err());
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

        for (path, channel, display) in [
            (
                PropertyPath::GenericVec2("plugin_effect.0.offset".to_owned()),
                "generic_vec2",
                "generic.vec2:plugin_effect.0.offset",
            ),
            (
                PropertyPath::GenericVec3("plugin_effect.0.bias".to_owned()),
                "generic_vec3",
                "generic.vec3:plugin_effect.0.bias",
            ),
            (
                PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
                "generic_vec4",
                "generic.vec4:plugin_effect.0.quad",
            ),
        ] {
            assert_eq!(path.to_string(), display);
            let json = serde_json::to_value(&path).unwrap();
            assert_eq!(
                json,
                serde_json::json!({
                    "channel": channel,
                    "name": path_name(&path),
                })
            );
            let back: PropertyPath = serde_json::from_value(json).unwrap();
            assert_eq!(back, path);
        }
    }

    fn path_name(path: &PropertyPath) -> &str {
        match path {
            PropertyPath::GenericVec2(name)
            | PropertyPath::GenericVec3(name)
            | PropertyPath::GenericVec4(name) => name,
            _ => unreachable!(),
        }
    }

    #[test]
    fn typed_extended_paths_round_trip_display_and_order() {
        let cases = [
            (PropertyPath::StyleColor, "style_color", "style.color"),
            (PropertyPath::FontSize, "font_size", "style.font_size"),
            (PropertyPath::LetterSpacing, "letter_spacing", "style.letter_spacing"),
            (PropertyPath::Size, "size", "size"),
            (PropertyPath::CornerRadius, "corner_radius", "corner_radius"),
            (PropertyPath::StrokeWidth, "stroke_width", "stroke.width"),
            (PropertyPath::StrokeColor, "stroke_color", "stroke.color"),
        ];
        for (path, channel, display) in cases {
            assert_eq!(path.to_string(), display);
            let json = serde_json::to_value(&path).unwrap();
            assert_eq!(json, serde_json::json!({ "channel": channel }));
            let back: PropertyPath = serde_json::from_value(json).unwrap();
            assert_eq!(back, path);
        }
        let mut ordered = vec![
            PropertyPath::StrokeColor,
            PropertyPath::Size,
            PropertyPath::Opacity,
            PropertyPath::StyleColor,
            PropertyPath::GenericScalar("z".to_owned()),
            PropertyPath::Position,
            PropertyPath::FontSize,
            PropertyPath::CornerRadius,
            PropertyPath::LetterSpacing,
            PropertyPath::StrokeWidth,
        ];
        ordered.sort();
        assert_eq!(
            ordered,
            vec![
                PropertyPath::Position,
                PropertyPath::Opacity,
                PropertyPath::StyleColor,
                PropertyPath::FontSize,
                PropertyPath::LetterSpacing,
                PropertyPath::Size,
                PropertyPath::CornerRadius,
                PropertyPath::StrokeWidth,
                PropertyPath::StrokeColor,
                PropertyPath::GenericScalar("z".to_owned()),
            ]
        );

        let mut generic_vectors = vec![
            PropertyPath::GenericVec4("c".to_owned()),
            PropertyPath::GenericVec3("b".to_owned()),
            PropertyPath::GenericScalar("z".to_owned()),
            PropertyPath::GenericVec2("a".to_owned()),
        ];
        generic_vectors.sort();
        assert_eq!(
            generic_vectors,
            vec![
                PropertyPath::GenericScalar("z".to_owned()),
                PropertyPath::GenericVec2("a".to_owned()),
                PropertyPath::GenericVec3("b".to_owned()),
                PropertyPath::GenericVec4("c".to_owned()),
            ]
        );
    }
}