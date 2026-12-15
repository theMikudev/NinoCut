//! Typed import and hierarchy errors.

use std::fmt;
use std::path::Path;

use serde::Serialize;

/// Stable error class for every failure raised by the glTF importer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportErrorCode {
    /// The asset file could not be read.
    Io,
    /// A referenced asset file does not exist.
    NotFound,
    /// The GLB container is malformed, truncated, or has an unsupported version.
    MalformedGlb,
    /// The JSON text is not valid glTF 2.0 JSON.
    MalformedDocument,
    /// The document is syntactically valid but violates a glTF invariant.
    InvalidDocument,
    /// A required extension is not supported by this importer.
    UnsupportedExtension,
    /// A glTF buffer could not be loaded.
    MissingBuffer,
    /// An external image or resource could not be loaded.
    MissingResource,
    /// A buffer is shorter than its declared byte length.
    InvalidBuffer,
    /// An accessor or its buffer view is out of range or has an unusable layout.
    InvalidAccessor,
    /// Image metadata or image bytes are unusable.
    InvalidImage,
    /// Camera data is unusable.
    InvalidCamera,
    /// Skin data is unusable.
    InvalidSkin,
    /// Animation data is unusable.
    InvalidAnimation,
    /// The node hierarchy contains multiple parents or a cycle.
    InvalidHierarchy,
    /// The scene table is inconsistent.
    InvalidScene,
    /// A glTF feature that the importer does not implement was encountered.
    UnsupportedFeature,
}

impl ImportErrorCode {
    /// Machine-readable name used in JSON reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Io => "io",
            Self::NotFound => "not_found",
            Self::MalformedGlb => "malformed_glb",
            Self::MalformedDocument => "malformed_document",
            Self::InvalidDocument => "invalid_document",
            Self::UnsupportedExtension => "unsupported_extension",
            Self::MissingBuffer => "missing_buffer",
            Self::MissingResource => "missing_resource",
            Self::InvalidBuffer => "invalid_buffer",
            Self::InvalidAccessor => "invalid_accessor",
            Self::InvalidImage => "invalid_image",
            Self::InvalidCamera => "invalid_camera",
            Self::InvalidSkin => "invalid_skin",
            Self::InvalidAnimation => "invalid_animation",
            Self::InvalidHierarchy => "invalid_hierarchy",
            Self::InvalidScene => "invalid_scene",
            Self::UnsupportedFeature => "unsupported_feature",
        }
    }
}

/// Structured location of the glTF object that caused an import error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportContext {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primitive: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessor: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer_view: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skin: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampler: Option<usize>,
}

impl ImportContext {
    /// An empty context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            node: None,
            scene: None,
            mesh: None,
            primitive: None,
            accessor: None,
            buffer: None,
            buffer_view: None,
            image: None,
            texture: None,
            material: None,
            camera: None,
            skin: None,
            animation: None,
            channel: None,
            sampler: None,
        }
    }

    #[must_use]
    pub const fn node(mut self, index: usize) -> Self {
        self.node = Some(index);
        self
    }

    #[must_use]
    pub const fn scene(mut self, index: usize) -> Self {
        self.scene = Some(index);
        self
    }

    #[must_use]
    pub const fn mesh(mut self, index: usize) -> Self {
        self.mesh = Some(index);
        self
    }

    #[must_use]
    pub const fn primitive(mut self, index: usize) -> Self {
        self.primitive = Some(index);
        self
    }

    #[must_use]
    pub const fn accessor(mut self, index: usize) -> Self {
        self.accessor = Some(index);
        self
    }

    #[must_use]
    pub const fn buffer(mut self, index: usize) -> Self {
        self.buffer = Some(index);
        self
    }

    #[must_use]
    pub const fn buffer_view(mut self, index: usize) -> Self {
        self.buffer_view = Some(index);
        self
    }

    #[must_use]
    pub const fn image(mut self, index: usize) -> Self {
        self.image = Some(index);
        self
    }

    #[must_use]
    pub const fn texture(mut self, index: usize) -> Self {
        self.texture = Some(index);
        self
    }

    #[must_use]
    pub const fn material(mut self, index: usize) -> Self {
        self.material = Some(index);
        self
    }

    #[must_use]
    pub const fn camera(mut self, index: usize) -> Self {
        self.camera = Some(index);
        self
    }

    #[must_use]
    pub const fn skin(mut self, index: usize) -> Self {
        self.skin = Some(index);
        self
    }

    #[must_use]
    pub const fn animation(mut self, index: usize) -> Self {
        self.animation = Some(index);
        self
    }

    #[must_use]
    pub const fn channel(mut self, index: usize) -> Self {
        self.channel = Some(index);
        self
    }

    #[must_use]
    pub const fn sampler(mut self, index: usize) -> Self {
        self.sampler = Some(index);
        self
    }
}

/// A typed, machine-readable import failure.
#[derive(Debug, Clone, Serialize)]
pub struct ImportError {
    /// Stable failure class.
    pub code: ImportErrorCode,
    /// Human-readable explanation with the affected values.
    pub message: String,
    /// Optional glTF object location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<ImportContext>>,
}

impl ImportError {
    /// Create an error without a structured context.
    #[must_use]
    pub fn new(code: ImportErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            context: None,
        }
    }

    /// Attach the glTF object that caused the failure.
    #[must_use]
    pub fn with_context(mut self, context: ImportContext) -> Self {
        self.context = Some(Box::new(context));
        self
    }

    /// Create an I/O error for an asset path.
    #[must_use]
    pub fn io(path: &Path, error: &std::io::Error) -> Self {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            ImportErrorCode::NotFound
        } else {
            ImportErrorCode::Io
        };
        Self::new(code, format!("cannot read {}: {error}", path.display()))
    }

    /// Stable error class.
    #[must_use]
    pub const fn code(&self) -> ImportErrorCode {
        self.code
    }
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)?;
        if let Some(context) = &self.context {
            write!(formatter, " ({context:?})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ImportError {}

/// Failure while resolving a node's world transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformError {
    /// The node index is outside the node table.
    NodeOutOfRange(usize),
    /// The parent chain does not terminate.
    HierarchyCycle(usize),
}

impl fmt::Display for TransformError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeOutOfRange(index) => write!(formatter, "node {index} is out of range"),
            Self::HierarchyCycle(index) => {
                write!(formatter, "node {index} is part of a hierarchy cycle")
            }
        }
    }
}

impl std::error::Error for TransformError {}
