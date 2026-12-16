//! Conformance evidence for NinoCut.
//!
//! This crate is intentionally a library plus integration tests, not a build
//! script or a CLI command. It provides:
//!
//! * [`golden`]: a deterministic golden-frame corpus rendered through the
//!   public engine API (`SceneRenderer`, CPU backend), with checked-in BLAKE3
//!   hashes and an explicit regeneration path.
//! * [`mutate`]: a tiny seeded mutation generator used by the importer fuzz
//!   tests. No external fuzzer, no randomness from the operating system.
//!
//! The soak and benchmark tests live in `tests/` because they are evidence,
//! not runtime behavior. See `README.md` for the measured CPU baseline and the
//! corpus update workflow.
//!
//! # Determinism
//!
//! Every scene is assembled from fixed constants. Rendering never reads the
//! wall clock. Golden hashes are canonical for this repository's reference
//! environment (CPU backend, bundled font, current renderer); they are expected
//! to change when a renderer change intentionally changes pixels.

use std::fmt;

pub mod golden;
pub mod mutate;
pub mod usage_benchmark;

pub use golden::{
    bundled_font_dir, case_map, case_specs, corpus_path, frame_rate, generate_corpus,
    glb_fixture_bytes, golden_font_book, golden_renderer, hash_frame, prepared_scenes,
    read_corpus_file, render_case, update_requested, write_corpus_file, CaseSpec, GoldenCorpus,
    GoldenFrameCase, PreparedScene, GOLDEN_CORPUS_SCHEMA, UPDATE_ENV,
};
pub use mutate::{mutate_ascii, mutate_bytes, DeterministicRng, FUZZ_MUTATIONS};

/// Failure from conformance helpers.
///
/// The enum keeps the source error type so a caller can distinguish an invalid
/// fixture from a renderer or importer regression. Tests may print the whole
/// chain with [`std::error::Error::source`].
#[derive(Debug)]
pub enum ConformanceError {
    /// A fixed conformance input or API precondition was invalid.
    Invalid(String),
    /// Scene construction or validation failed.
    Scene(ninocut_scene::SceneError),
    /// Engine rendering failed.
    Engine(ninocut_engine::EngineError),
    /// Renderer failed to produce a frame.
    Render(ninocut_render::RenderError),
    /// The GLB fixture failed to import.
    Import(ninocut_3d::ImportError),
    /// A bundled font could not be loaded.
    Font(ninocut_text::TextError),
    /// Animation preset construction failed.
    Animation(ninocut_anim::AnimError),
    /// Filesystem access failed.
    Io(std::io::Error),
    /// Corpus JSON could not be read or written.
    Json(serde_json::Error),
    /// A scene rendered with warnings, which would make the golden intent
    /// ambiguous (for example a missing asset or a failed HTML compile).
    RenderWarnings {
        case: String,
        warnings: Vec<String>,
    },
}

impl fmt::Display for ConformanceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => write!(formatter, "invalid conformance input: {message}"),
            Self::Scene(error) => write!(formatter, "scene failure: {error}"),
            Self::Engine(error) => write!(formatter, "engine failure: {error}"),
            Self::Render(error) => write!(formatter, "render failure: {error}"),
            Self::Import(error) => write!(formatter, "GLB import failure: {error}"),
            Self::Font(error) => write!(formatter, "font failure: {error}"),
            Self::Animation(error) => write!(formatter, "animation failure: {error}"),
            Self::Io(error) => write!(formatter, "I/O failure: {error}"),
            Self::Json(error) => write!(formatter, "corpus JSON failure: {error}"),
            Self::RenderWarnings { case, warnings } => {
                write!(formatter, "case `{case}` rendered with warnings: {warnings:?}")
            }
        }
    }
}

impl std::error::Error for ConformanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Scene(error) => Some(error),
            Self::Engine(error) => Some(error),
            Self::Render(error) => Some(error),
            Self::Import(error) => Some(error),
            Self::Font(error) => Some(error),
            Self::Animation(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Invalid(_) | Self::RenderWarnings { .. } => None,
        }
    }
}

impl From<ninocut_scene::SceneError> for ConformanceError {
    fn from(error: ninocut_scene::SceneError) -> Self {
        Self::Scene(error)
    }
}

impl From<ninocut_engine::EngineError> for ConformanceError {
    fn from(error: ninocut_engine::EngineError) -> Self {
        Self::Engine(error)
    }
}

impl From<ninocut_render::RenderError> for ConformanceError {
    fn from(error: ninocut_render::RenderError) -> Self {
        Self::Render(error)
    }
}

impl From<ninocut_3d::ImportError> for ConformanceError {
    fn from(error: ninocut_3d::ImportError) -> Self {
        Self::Import(error)
    }
}

impl From<ninocut_text::TextError> for ConformanceError {
    fn from(error: ninocut_text::TextError) -> Self {
        Self::Font(error)
    }
}

impl From<ninocut_anim::AnimError> for ConformanceError {
    fn from(error: ninocut_anim::AnimError) -> Self {
        Self::Animation(error)
    }
}

impl From<std::io::Error> for ConformanceError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ConformanceError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub type ConformanceResult<T> = Result<T, ConformanceError>;