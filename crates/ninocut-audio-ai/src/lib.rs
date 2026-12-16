//! Capability-gated TTS/STT providers for NinoCut.
//!
//! Providers run through an explicit HTTP(S) endpoint, a user-configured local
//! command bridge, or the bundled offline pure-Rust inference runtime for
//! verified installed models (Kokoro/Kitten TTS, Whisper/Parakeet STT).
//! Commands are explicit, the API key is redacted from every report, and no
//! background network access exists.

mod config;
mod http;
mod huggingface;
pub mod local;
mod models;
mod presets;

pub use config::{
    default_config_path, load_config, save_config, AiConfig, Provider, ProviderKind,
    ProviderSummary,
};
pub use http::{synthesize, transcribe, TtsRequest};
pub use huggingface::resolve_huggingface_manifest;
pub use local::default_models_root;
pub use models::{install_model, list_models, ModelFile, ModelManifest, InstalledModel};
pub use presets::{curated_presets, find_preset, resolve_preset_manifest, ModelPreset, PresetFile};

use serde::{Deserialize, Serialize};

/// Typed failure from an AI audio provider operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiError {
    Config(String),
    NotFound(String),
    Http(String),
    Protocol(String),
    Io(String),
    Unsupported(String),
}

impl AiError {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "invalid_config",
            Self::NotFound(_) => "not_found",
            Self::Http(_) => "http",
            Self::Protocol(_) => "protocol",
            Self::Io(_) => "io",
            Self::Unsupported(_) => "unsupported",
        }
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(message) => write!(formatter, "invalid AI config: {message}"),
            Self::NotFound(message) => write!(formatter, "AI provider not found: {message}"),
            Self::Http(message) => write!(formatter, "AI provider HTTP failure: {message}"),
            Self::Protocol(message) => write!(formatter, "AI provider protocol failure: {message}"),
            Self::Io(message) => write!(formatter, "AI provider I/O failure: {message}"),
            Self::Unsupported(message) => write!(formatter, "unsupported AI provider feature: {message}"),
        }
    }
}

impl std::error::Error for AiError {}
