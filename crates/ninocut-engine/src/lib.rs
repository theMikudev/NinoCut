//! Scene rendering orchestration for NinoCut.
//!
//! This crate turns a validated scene, its evaluated animations, and resolved
//! assets into a backend-independent display list, then renders it with the CPU
//! or GPU renderer. Unsupported node kinds are reported as machine-readable
//! warnings instead of disappearing silently.

use std::fmt;
use std::io;

pub mod assets;
pub mod audio_tools;
mod cache;
mod html_bridge;
pub mod html_export;
pub mod html_frame_export;
mod html_frame_semantic;
pub mod html_frame_timeline;
pub mod music;
pub mod project;
pub mod render;
pub mod timeline;

pub use assets::{AnimatedImage, AssetMap};
pub use audio_tools::{
    analyze_audio, master_audio, normalize_to_lufs, normalize_to_lufs_mastering, synthesize,
    to_timeline_buffer, AudioAnalysis, CompressorBandConfig, MasteringConfig, MasteringReport,
    MultibandCompressorConfig, NormalizeReport, SfxPreset, SynthSource, SynthSpec,
    TruePeakLimiterConfig, Waveform,
};
pub use music::{
    music_instruments, render_music_score, validate_score, AdsrEnvelope, DelayEffect, FilterConfig,
    InstrumentConfig, InstrumentInfo, InstrumentKind, MusicNote, MusicRender, MusicScore,
    MusicTrack, ReverbEffect, TimeSignature, MUSIC_DEFAULT_SAMPLE_RATE, MUSIC_MAX_DURATION_SECONDS,
    MUSIC_MAX_NOTES, MUSIC_MAX_SAMPLE_RATE, MUSIC_MAX_TEMPO_BPM, MUSIC_MAX_TRACKS,
    MUSIC_MIN_SAMPLE_RATE, MUSIC_MIN_TEMPO_BPM, MUSIC_SCHEMA,
};
pub use html_bridge::{
    html_node_has_element, materialize_html, materialize_html_report, materialize_html_system,
    HtmlStates,
};
pub use html_export::scene_to_html;
pub use html_frame_export::{
    HtmlFeatureParity, HtmlFrameExport, HtmlFrameExportOptions, HtmlFrameExportReport,
    HtmlNodeParity, HtmlParity, HtmlParityCounts, HTML_FRAME_SCHEMA, HTML_NODE_SCHEMA,
};
pub use html_frame_timeline::{
    HtmlClipMetadata, HtmlTimelineMetadata, HtmlTrackMetadata, HtmlTransitionMetadata,
    SOLO_RULE as HTML_TIMELINE_SOLO_RULE,
};
pub use timeline::{
    mix_timeline_audio, sample_timeline, sample_timeline_audio, TimelineAudioBuffer,
    TimelineAudioMix, TimelineClipSample, TimelineOverlay, TimelineOverlayTransition,
    TIMELINE_AUDIO_CHANNELS, TIMELINE_AUDIO_SAMPLE_RATE,
};
pub use ninocut_html::{ForcedStates, InteractionState, StateSet};
pub use project::{
    asset_path_is_contained, Project, ProjectAssetWarning, MAX_PROJECT_JSON_BYTES, PROJECT_SCHEMA,
};
pub use render::{
    apply_animation_sample, dirty_rect_for_nodes, node_world_bounds, resolve_motion_blur,
    scene_has_enabled_plugin_effects, EvaluatedNode, MotionBlurOverride, PrecompEvaluation,
    RenderOptions, RenderWarning, RenderedFrame, SceneEvaluationCache, SceneRenderer,
    TextNodeMetrics,
};

pub type EngineResult<T> = Result<T, EngineError>;

#[derive(Debug)]
pub enum EngineError {
    Invalid(String),
    Scene(ninocut_scene::SceneError),
    Anim(ninocut_anim::AnimError),
    Render(ninocut_render::RenderError),
    Time(ninocut_core::TimeError),
    Io(io::Error),
}

impl EngineError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Scene(error) => write!(formatter, "scene error: {error}"),
            Self::Anim(error) => write!(formatter, "animation error: {error}"),
            Self::Render(error) => write!(formatter, "render error: {error}"),
            Self::Time(error) => write!(formatter, "time error: {error}"),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
        }
    }
}

impl std::error::Error for EngineError {}

impl From<ninocut_scene::SceneError> for EngineError {
    fn from(error: ninocut_scene::SceneError) -> Self {
        Self::Scene(error)
    }
}

impl From<ninocut_anim::AnimError> for EngineError {
    fn from(error: ninocut_anim::AnimError) -> Self {
        Self::Anim(error)
    }
}

impl From<ninocut_render::RenderError> for EngineError {
    fn from(error: ninocut_render::RenderError) -> Self {
        Self::Render(error)
    }
}

impl From<ninocut_core::TimeError> for EngineError {
    fn from(error: ninocut_core::TimeError) -> Self {
        Self::Time(error)
    }
}

impl From<io::Error> for EngineError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}