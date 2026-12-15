//! Explicit OTIO schema tags and supported versions.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::OtioError;

/// OTIO object kinds that NinoCut understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SchemaKind {
    /// `Timeline.1`
    Timeline,
    /// `Stack.1`
    Stack,
    /// `Track.1`
    Track,
    /// `Clip.2`
    Clip,
    /// `Gap.1`
    Gap,
    /// `Transition.1`
    Transition,
    /// `Marker.2`
    Marker,
    /// `RationalTime.1`
    RationalTime,
    /// `TimeRange.1`
    TimeRange,
    /// `ExternalReference.1`
    ExternalReference,
    /// `MissingReference.1`
    MissingReference,
    /// `GeneratorReference.1`
    GeneratorReference,
    /// `ImageSequenceReference.1`
    ImageSequenceReference,
}

impl SchemaKind {
    /// Schema name without the version suffix.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Timeline => "Timeline",
            Self::Stack => "Stack",
            Self::Track => "Track",
            Self::Clip => "Clip",
            Self::Gap => "Gap",
            Self::Transition => "Transition",
            Self::Marker => "Marker",
            Self::RationalTime => "RationalTime",
            Self::TimeRange => "TimeRange",
            Self::ExternalReference => "ExternalReference",
            Self::MissingReference => "MissingReference",
            Self::GeneratorReference => "GeneratorReference",
            Self::ImageSequenceReference => "ImageSequenceReference",
        }
    }

    /// Latest schema version this crate writes and fully understands.
    ///
    /// OTIO versions are additive, so older versions are accepted and newer
    /// versions are imported with a warning instead of being rejected.
    #[must_use]
    pub const fn supported_version(self) -> u32 {
        match self {
            Self::Clip | Self::Marker => 2,
            Self::Timeline
            | Self::Stack
            | Self::Track
            | Self::Gap
            | Self::Transition
            | Self::RationalTime
            | Self::TimeRange
            | Self::ExternalReference
            | Self::MissingReference
            | Self::GeneratorReference
            | Self::ImageSequenceReference => 1,
        }
    }

    /// Resolve a schema name such as `Clip`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Timeline" => Self::Timeline,
            "Stack" => Self::Stack,
            "Track" => Self::Track,
            "Clip" => Self::Clip,
            "Gap" => Self::Gap,
            "Transition" => Self::Transition,
            "Marker" => Self::Marker,
            "RationalTime" => Self::RationalTime,
            "TimeRange" => Self::TimeRange,
            "ExternalReference" => Self::ExternalReference,
            "MissingReference" => Self::MissingReference,
            "GeneratorReference" => Self::GeneratorReference,
            "ImageSequenceReference" => Self::ImageSequenceReference,
            _ => return None,
        })
    }
}

/// A parsed `OTIO_SCHEMA` value such as `Clip.2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SchemaTag {
    /// Object kind.
    pub kind: SchemaKind,
    /// Schema version.
    pub version: u32,
}

impl SchemaTag {
    /// Tag for the newest supported version of `kind`.
    #[must_use]
    pub const fn new(kind: SchemaKind) -> Self {
        Self {
            kind,
            version: kind.supported_version(),
        }
    }

    /// Parse `Name.Version`.
    pub fn parse(text: &str) -> Result<Self, OtioError> {
        let (name, version) = text
            .rsplit_once('.')
            .ok_or_else(|| OtioError::schema("OTIO_SCHEMA", format!("`{text}` is not Name.Version")))?;
        let kind = SchemaKind::from_name(name).ok_or_else(|| {
            OtioError::unsupported("OTIO_SCHEMA", text)
        })?;
        let version = version.parse::<u32>().map_err(|_| {
            OtioError::schema(
                "OTIO_SCHEMA",
                format!("`{text}` has a non-numeric version"),
            )
        })?;
        if version == 0 {
            return Err(OtioError::schema(
                "OTIO_SCHEMA",
                format!("`{text}` has version zero"),
            ));
        }
        Ok(Self { kind, version })
    }

    /// True when the tag names `kind`, regardless of version.
    #[must_use]
    pub fn is_kind(self, kind: SchemaKind) -> bool {
        self.kind == kind
    }

    /// True when the version is newer than this crate fully understands.
    #[must_use]
    pub fn is_newer_than_supported(self) -> bool {
        self.version > self.kind.supported_version()
    }

    /// Canonical `Name.Version` form.
    #[must_use]
    pub fn as_string(self) -> String {
        format!("{}.{}", self.kind.name(), self.version)
    }
}

impl fmt::Display for SchemaTag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.kind.name(), self.version)
    }
}

impl Serialize for SchemaTag {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.as_string())
    }
}

impl<'de> Deserialize<'de> for SchemaTag {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Validate that `tag` names the expected kind at `path`.
pub fn expect_kind(tag: SchemaTag, kind: SchemaKind, path: &str) -> Result<(), OtioError> {
    if tag.is_kind(kind) {
        Ok(())
    } else {
        Err(OtioError::schema(
            path,
            format!("expected `{}`, found `{tag}`", SchemaTag::new(kind)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{expect_kind, SchemaKind, SchemaTag};

    #[test]
    fn tags_parse_and_render() {
        let tag = SchemaTag::parse("Clip.2").unwrap();
        assert_eq!(tag.kind, SchemaKind::Clip);
        assert_eq!(tag.version, 2);
        assert_eq!(tag.as_string(), "Clip.2");
        assert_eq!(SchemaTag::new(SchemaKind::Timeline).as_string(), "Timeline.1");
    }

    #[test]
    fn unknown_or_malformed_tags_are_rejected() {
        assert!(SchemaTag::parse("Timeline").is_err());
        assert!(SchemaTag::parse("Timeline.x").is_err());
        assert!(SchemaTag::parse("Timeline.0").is_err());
        assert!(SchemaTag::parse("Sandwich.1").is_err());
    }

    #[test]
    fn newer_versions_are_detected() {
        assert!(SchemaTag::parse("Clip.3").unwrap().is_newer_than_supported());
        assert!(!SchemaTag::parse("Clip.2").unwrap().is_newer_than_supported());
        assert!(SchemaTag::parse("Timeline.2").unwrap().is_newer_than_supported());
    }

    #[test]
    fn kind_mismatches_are_reported() {
        let tag = SchemaTag::parse("Track.1").unwrap();
        let error = expect_kind(tag, SchemaKind::Stack, "tracks").unwrap_err();
        assert!(error.to_string().contains("expected `Stack.1`"));
    }
}