//! Media references and the offline path-resolution policy.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::OtioError;
use crate::metadata::Metadata;
use crate::schema::{expect_kind, SchemaKind, SchemaTag};
use crate::time::TimeRange;

/// An external file reference, for example an imported video or image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalReference {
    /// `ExternalReference.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// Object name.
    #[serde(default)]
    pub name: String,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Known media extent, if any.
    #[serde(default)]
    pub available_range: Option<TimeRange>,
    /// Target location. Relative paths are resolved by [`MediaPolicy`].
    #[serde(default)]
    pub target_url: String,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl ExternalReference {
    /// Create an external reference to `target_url`.
    #[must_use]
    pub fn new(target_url: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::ExternalReference),
            name: String::new(),
            metadata: Metadata::new(),
            available_range: None,
            target_url: target_url.into(),
            extra: Metadata::new(),
        }
    }
}

/// A reference that could not be resolved when the timeline was authored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissingReference {
    /// `MissingReference.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// Object name.
    #[serde(default)]
    pub name: String,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Known media extent, if any.
    #[serde(default)]
    pub available_range: Option<TimeRange>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl MissingReference {
    /// Create an empty missing reference.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::MissingReference),
            name: String::new(),
            metadata: Metadata::new(),
            available_range: None,
            extra: Metadata::new(),
        }
    }
}

impl Default for MissingReference {
    fn default() -> Self {
        Self::new()
    }
}

/// A procedurally generated source such as color bars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeneratorReference {
    /// `GeneratorReference.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// Object name.
    #[serde(default)]
    pub name: String,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Known media extent, if any.
    #[serde(default)]
    pub available_range: Option<TimeRange>,
    /// Generator identifier such as `SMPTEBars`.
    #[serde(default)]
    pub generator_kind: String,
    /// Generator parameters.
    #[serde(default)]
    pub parameters: BTreeMap<String, Value>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl GeneratorReference {
    /// Create a generator reference.
    #[must_use]
    pub fn new(generator_kind: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::GeneratorReference),
            name: String::new(),
            metadata: Metadata::new(),
            available_range: None,
            generator_kind: generator_kind.into(),
            parameters: BTreeMap::new(),
            extra: Metadata::new(),
        }
    }
}

/// A numbered image sequence such as an EXR or PNG render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageSequenceReference {
    /// `ImageSequenceReference.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// Object name.
    #[serde(default)]
    pub name: String,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Known media extent, if any.
    #[serde(default)]
    pub available_range: Option<TimeRange>,
    /// Directory plus file name prefix.
    #[serde(default)]
    pub target_url_base: String,
    /// File name prefix.
    #[serde(default)]
    pub name_prefix: String,
    /// File name suffix, including the extension.
    #[serde(default)]
    pub name_suffix: String,
    /// First frame number.
    #[serde(default)]
    pub start_frame: i64,
    /// Frame increment.
    #[serde(default = "default_frame_step")]
    pub frame_step: i64,
    /// Frame rate of the sequence.
    #[serde(default = "default_rate")]
    pub rate: f64,
    /// Zero padding for frame numbers.
    #[serde(default)]
    pub frame_zero_padding: u32,
    /// Policy for missing frames.
    #[serde(default)]
    pub missing_frame_policy: Option<String>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

fn default_frame_step() -> i64 {
    1
}

fn default_rate() -> f64 {
    1.0
}

impl ImageSequenceReference {
    /// Create an image-sequence reference.
    #[must_use]
    pub fn new(target_url_base: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::ImageSequenceReference),
            name: String::new(),
            metadata: Metadata::new(),
            available_range: None,
            target_url_base: target_url_base.into(),
            name_prefix: String::new(),
            name_suffix: String::new(),
            start_frame: 0,
            frame_step: 1,
            rate: 1.0,
            frame_zero_padding: 0,
            missing_frame_policy: None,
            extra: Metadata::new(),
        }
    }

    /// Resolve the file name of one frame.
    pub fn frame_path(&self, frame: i64, policy: &MediaPolicy) -> Result<PathBuf, OtioError> {
        if self.frame_step == 0 {
            return Err(OtioError::value(
                "ImageSequenceReference.frame_step",
                "frame step must not be zero",
            ));
        }
        if !self.rate.is_finite() || self.rate <= 0.0 {
            return Err(OtioError::value(
                "ImageSequenceReference.rate",
                "rate must be finite and positive",
            ));
        }
        let file = format!(
            "{}{:0width$}{}",
            self.name_prefix,
            frame,
            self.name_suffix,
            width = self.frame_zero_padding as usize
        );
        let base = policy.resolve(&self.target_url_base)?;
        Ok(base.join(file))
    }
}

/// Any media reference NinoCut understands.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaReference {
    /// External file.
    External(ExternalReference),
    /// Unresolved reference.
    Missing(MissingReference),
    /// Procedural source.
    Generator(GeneratorReference),
    /// Numbered image sequence.
    ImageSequence(ImageSequenceReference),
}

impl MediaReference {
    /// Schema tag of the concrete reference.
    #[must_use]
    pub fn schema(&self) -> SchemaTag {
        match self {
            Self::External(reference) => reference.schema,
            Self::Missing(reference) => reference.schema,
            Self::Generator(reference) => reference.schema,
            Self::ImageSequence(reference) => reference.schema,
        }
    }

    /// Known media extent.
    #[must_use]
    pub fn available_range(&self) -> Option<TimeRange> {
        match self {
            Self::External(reference) => reference.available_range,
            Self::Missing(reference) => reference.available_range,
            Self::Generator(reference) => reference.available_range,
            Self::ImageSequence(reference) => reference.available_range,
        }
    }

    /// External target URL, when this is an external reference.
    #[must_use]
    pub fn target_url(&self) -> Option<&str> {
        match self {
            Self::External(reference) => Some(reference.target_url.as_str()),
            Self::ImageSequence(reference) => Some(reference.target_url_base.as_str()),
            Self::Missing(_) | Self::Generator(_) => None,
        }
    }

    /// Resolve a local path under `policy`.
    ///
    /// Missing and generator references have no path and return `Ok(None)`.
    pub fn resolve(&self, policy: &MediaPolicy) -> Result<Option<PathBuf>, OtioError> {
        match self {
            Self::External(reference) => policy.resolve(&reference.target_url).map(Some),
            Self::ImageSequence(reference) => policy.resolve(&reference.target_url_base).map(Some),
            Self::Missing(_) | Self::Generator(_) => Ok(None),
        }
    }
}

impl Serialize for MediaReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::External(reference) => reference.serialize(serializer),
            Self::Missing(reference) => reference.serialize(serializer),
            Self::Generator(reference) => reference.serialize(serializer),
            Self::ImageSequence(reference) => reference.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MediaReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let text = value
            .get("OTIO_SCHEMA")
            .and_then(Value::as_str)
            .ok_or_else(|| serde::de::Error::custom("media reference is missing OTIO_SCHEMA"))?;
        let tag = SchemaTag::parse(text).map_err(serde::de::Error::custom)?;
        match tag.kind {
            SchemaKind::ExternalReference => serde_json::from_value(value)
                .map(Self::External)
                .map_err(serde::de::Error::custom),
            SchemaKind::MissingReference => serde_json::from_value(value)
                .map(Self::Missing)
                .map_err(serde::de::Error::custom),
            SchemaKind::GeneratorReference => serde_json::from_value(value)
                .map(Self::Generator)
                .map_err(serde::de::Error::custom),
            SchemaKind::ImageSequenceReference => serde_json::from_value(value)
                .map(Self::ImageSequence)
                .map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom(OtioError::unsupported(
                "media_reference",
                text,
            ))),
        }
    }
}

/// Offline-first policy for turning media reference targets into local paths.
///
/// Remote URLs are always rejected: NinoCut never downloads media. Absolute
/// paths are allowed only when `allow_absolute` is set, and escape from `root`
/// through `..` components is rejected unless `allow_parent_escape` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPolicy {
    /// Base directory for relative targets.
    pub root: Option<PathBuf>,
    /// Whether absolute paths may be used directly.
    pub allow_absolute: bool,
    /// Whether `..` path components may escape the root.
    pub allow_parent_escape: bool,
}

impl Default for MediaPolicy {
    fn default() -> Self {
        Self {
            root: None,
            allow_absolute: true,
            allow_parent_escape: false,
        }
    }
}

impl MediaPolicy {
    /// Policy rooted at a project directory.
    #[must_use]
    pub fn rooted(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
            allow_absolute: false,
            allow_parent_escape: false,
        }
    }

    /// Resolve `target` into a local path.
    pub fn resolve(&self, target: &str) -> Result<PathBuf, OtioError> {
        let target = target.trim();
        if target.is_empty() {
            return Err(OtioError::media("media_reference", "target URL is empty"));
        }
        let local = if let Some(rest) = target.strip_prefix("file://") {
            let rest = rest.strip_prefix('/').unwrap_or(rest);
            rest.to_string()
        } else if target.contains("://") {
            return Err(OtioError::media(
                "media_reference",
                format!("remote media references are not supported offline: `{target}`"),
            ));
        } else {
            target.to_string()
        };
        if local.is_empty() {
            return Err(OtioError::media(
                "media_reference",
                "file URL does not name a path",
            ));
        }
        let path = Path::new(&local);
        if !self.allow_parent_escape
            && path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(OtioError::media(
                "media_reference",
                format!("target `{target}` contains a `..` component"),
            ));
        }
        if path.is_absolute() {
            if !self.allow_absolute {
                return Err(OtioError::media(
                    "media_reference",
                    format!("absolute target `{target}` is not allowed by policy"),
                ));
            }
            if let Some(root) = &self.root {
                if !path.starts_with(root) {
                    return Err(OtioError::media(
                        "media_reference",
                        format!("target `{target}` escapes the project root"),
                    ));
                }
            }
            return Ok(path.to_path_buf());
        }
        let Some(root) = &self.root else {
            return Err(OtioError::media(
                "media_reference",
                format!("relative target `{target}` needs a project root"),
            ));
        };
        Ok(root.join(path))
    }
}

/// Validate a media reference tag.
pub(crate) fn check_reference_schema(
    reference: &MediaReference,
    path: &str,
) -> Result<SchemaTag, OtioError> {
    let tag = reference.schema();
    let expected = match reference {
        MediaReference::External(_) => SchemaKind::ExternalReference,
        MediaReference::Missing(_) => SchemaKind::MissingReference,
        MediaReference::Generator(_) => SchemaKind::GeneratorReference,
        MediaReference::ImageSequence(_) => SchemaKind::ImageSequenceReference,
    };
    expect_kind(tag, expected, path)?;
    Ok(tag)
}

#[cfg(test)]
mod tests {
    use super::{
        ExternalReference, GeneratorReference, ImageSequenceReference, MediaPolicy,
        MediaReference, MissingReference,
    };
    use std::path::PathBuf;

    #[test]
    fn relative_targets_join_the_project_root() {
        let policy = MediaPolicy::rooted("project");
        let path = policy.resolve("media/intro.mov").unwrap();
        assert_eq!(path, PathBuf::from("project").join("media/intro.mov"));
    }

    #[test]
    fn parent_escape_and_remote_urls_are_rejected() {
        let policy = MediaPolicy::rooted("project");
        assert!(policy.resolve("../outside.mov").is_err());
        assert!(policy.resolve("https://example.com/clip.mov").is_err());
        assert!(policy.resolve("").is_err());
        let relaxed = MediaPolicy {
            allow_parent_escape: true,
            ..policy
        };
        assert!(relaxed.resolve("../outside.mov").is_ok());
    }

    #[test]
    fn absolute_paths_follow_policy() {
        let absolute = if cfg!(windows) {
            "C:\\media\\clip.mov"
        } else {
            "/media/clip.mov"
        };
        let default = MediaPolicy::default();
        assert!(default.resolve(absolute).is_ok());
        let rooted = MediaPolicy::rooted("project");
        assert!(rooted.resolve(absolute).is_err());
    }

    #[test]
    fn file_urls_are_local_paths() {
        let policy = MediaPolicy::rooted("project");
        let path = policy.resolve("file://media/plate.exr").unwrap();
        assert_eq!(path, PathBuf::from("project").join("media/plate.exr"));
    }

    #[test]
    fn media_references_round_trip_through_json() {
        let reference = MediaReference::External(ExternalReference::new("media/a.mov"));
        let json = serde_json::to_string(&reference).unwrap();
        assert!(json.contains("ExternalReference.1"));
        assert_eq!(serde_json::from_str::<MediaReference>(&json).unwrap(), reference);

        let missing = MediaReference::Missing(MissingReference::new());
        let json = serde_json::to_string(&missing).unwrap();
        assert_eq!(serde_json::from_str::<MediaReference>(&json).unwrap(), missing);

        let generator = MediaReference::Generator(GeneratorReference::new("SMPTEBars"));
        let json = serde_json::to_string(&generator).unwrap();
        assert_eq!(serde_json::from_str::<MediaReference>(&json).unwrap(), generator);

        let sequence = MediaReference::ImageSequence(ImageSequenceReference {
            frame_zero_padding: 4,
            name_prefix: "plate.".to_string(),
            name_suffix: ".exr".to_string(),
            ..ImageSequenceReference::new("frames")
        });
        let json = serde_json::to_string(&sequence).unwrap();
        assert_eq!(serde_json::from_str::<MediaReference>(&json).unwrap(), sequence);
        assert_eq!(
            sequence
                .resolve(&MediaPolicy::rooted("project"))
                .unwrap()
                .unwrap(),
            PathBuf::from("project").join("frames")
        );
        if let MediaReference::ImageSequence(sequence) = &sequence {
            let path = sequence
                .frame_path(12, &MediaPolicy::rooted("project"))
                .unwrap();
            assert_eq!(path, PathBuf::from("project").join("frames").join("plate.0012.exr"));
        }
    }

    #[test]
    fn unknown_media_references_are_rejected() {
        let json = r#"{"OTIO_SCHEMA":"HologramReference.1","target_url":"x"}"#;
        let error = serde_json::from_str::<MediaReference>(json).unwrap_err();
        assert!(error.to_string().contains("unsupported OTIO schema"));
    }
}