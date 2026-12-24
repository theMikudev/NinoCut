//! Deterministic audio-reactive animation baking (`audio react`).
//!
//! This module analyzes a session-contained audio source frame by frame and
//! bakes ordinary, editable animation keyframes into a node channel. There is
//! no runtime audio modifier: playback, rendering, inspection, and evaluation
//! all use the existing baked channel.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, ClipId, Easing, Keyframe, PropertyPath,
};
use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, Time, Vec3};
use ninocut_engine::Project;
use ninocut_scene::{Effect, NodeKind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::editor::common::{
    anim_error, engine_error, finish, parse_frame_rate_arg, parse_node_id, project_payload,
    read_project_json_bytes, read_project_json_string, scene_error, ProjectArg,
};
use crate::output::Output;

/// Schema identifier of the `audio react` result payload.
pub const SCHEMA: &str = "ninocut.audio.react/v1";
/// Default deterministic clip id created/updated by `audio react`.
pub const DEFAULT_CLIP_ID: &str = "audio-react";
/// Maximum number of analyzed frames in one invocation.
pub const MAX_ANALYSIS_FRAMES: u64 = 100_000;
/// Maximum absolute frame index accepted in a frame range.
pub const MAX_FRAME_INDEX: u64 = 100_000_000;
/// Maximum FFT length for spectral features.
pub const MAX_FFT_SIZE: usize = 65_536;
/// Maximum spectral work estimate (`analyzed_frames * fft_len`).
pub const MAX_SPECTRAL_WORK: u64 = 536_870_912;
/// Maximum baked keyframe count (stepped keys plus closing key).
pub const MAX_KEYFRAMES: usize = 100_001;
/// Number of keyframes returned in the bounded preview.
pub const PREVIEW_LIMIT: usize = 5;
/// Raw feature maximum at or below which the feature is treated as silent.
pub const SILENCE_EPSILON: f64 = 1e-9;
/// Upper cutoff of the low band in Hz (exclusive).
pub const LOW_CUTOFF_HZ: f64 = 250.0;
/// Upper cutoff of the mid band in Hz (exclusive).
pub const MID_CUTOFF_HZ: f64 = 2_000.0;
/// Number of fixed log-spaced bands for `band:0..7`.
pub const BAND_COUNT: usize = 8;
/// Lower edge of `band:0` in Hz.
pub const BAND_MIN_HZ: f64 = 20.0;
/// Upper edge of `band:7` in Hz.
pub const BAND_MAX_HZ: f64 = 20_000.0;

const MIN_FONT_SIZE: f64 = 0.01;
const MAX_FONT_SIZE: f64 = 4_096.0;
const EXPONENTIAL_CURVE_K: f64 = 5.0;

/// Inputs for one `audio react` invocation.
pub struct ReactRequest {
    pub node: String,
    pub source: String,
    pub feature: String,
    pub target: String,
    pub from: f32,
    pub to: f32,
    pub smoothing: f32,
    pub threshold: f32,
    pub curve: String,
    pub frame_range: Option<String>,
    pub key_step: u64,
    pub fps: Option<String>,
    pub clip: Option<String>,
    pub replace: bool,
    pub dry_run: bool,
}

fn invalid_argument(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feature {
    Rms,
    Peak,
    Low,
    Mid,
    High,
    Band(usize),
    Onset,
}

impl Feature {
    fn parse(value: &str) -> Result<Self, ErrorInfo> {
        let text = value.trim().to_ascii_lowercase();
        let feature = match text.as_str() {
            "rms" => Self::Rms,
            "peak" => Self::Peak,
            "low" => Self::Low,
            "mid" => Self::Mid,
            "high" => Self::High,
            "onset" => Self::Onset,
            _ => {
                if let Some(index_text) = text.strip_prefix("band:") {
                    if index_text.is_empty()
                        || !index_text.bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(feature_error(value));
                    }
                    let index = index_text
                        .parse::<usize>()
                        .map_err(|_| feature_error(value))?;
                    if index >= BAND_COUNT {
                        return Err(invalid_argument(format!(
                            "audio react feature band index {index} is out of range; use band:0..=7"
                        ))
                        .with_context("feature", value.to_owned())
                        .with_context("field", "feature"));
                    }
                    Self::Band(index)
                } else {
                    return Err(feature_error(value));
                }
            }
        };
        Ok(feature)
    }

    fn name(self) -> String {
        match self {
            Self::Rms => "rms".to_owned(),
            Self::Peak => "peak".to_owned(),
            Self::Low => "low".to_owned(),
            Self::Mid => "mid".to_owned(),
            Self::High => "high".to_owned(),
            Self::Band(index) => format!("band:{index}"),
            Self::Onset => "onset".to_owned(),
        }
    }

    fn needs_spectrum(self) -> bool {
        !matches!(self, Self::Rms | Self::Peak)
    }
}

fn feature_error(value: &str) -> ErrorInfo {
    invalid_argument(format!(
        "unknown audio react feature `{value}`; use rms, peak, low, mid, high, band:0..=7, or onset"
    ))
    .with_context("feature", value.to_owned())
    .with_context("field", "feature")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Curve {
    Linear,
    EaseIn,
    EaseOut,
    Exponential,
}

impl Curve {
    fn parse(value: &str) -> Result<Self, ErrorInfo> {
        match value.trim().to_ascii_lowercase().as_str() {
            "linear" => Ok(Self::Linear),
            "ease-in" => Ok(Self::EaseIn),
            "ease-out" => Ok(Self::EaseOut),
            "exponential" => Ok(Self::Exponential),
            _ => Err(invalid_argument(format!(
                "unknown audio react curve `{value}`; use linear, ease-in, ease-out, or exponential"
            ))
            .with_context("curve", value.to_owned())
            .with_context("field", "curve")),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseIn => "ease-in",
            Self::EaseOut => "ease-out",
            Self::Exponential => "exponential",
        }
    }

    fn apply(self, g: f64) -> f64 {
        let g = g.clamp(0.0, 1.0);
        let value = match self {
            Self::Linear => g,
            Self::EaseIn => g * g,
            Self::EaseOut => 1.0 - (1.0 - g) * (1.0 - g),
            Self::Exponential => {
                if g <= 0.0 {
                    0.0
                } else {
                    ((EXPONENTIAL_CURVE_K * g).exp() - 1.0)
                        / (EXPONENTIAL_CURVE_K.exp() - 1.0)
                }
            }
        };
        value.clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VectorProperty {
    Position,
    Rotation,
    Scale,
}

#[derive(Debug, Clone, PartialEq)]
enum TargetKind {
    Opacity,
    Vector { property: VectorProperty, axis: Option<Axis> },
    FontSize,
    LetterSpacing,
    CornerRadius,
    StrokeWidth,
    EffectScalar {
        index: usize,
        field: &'static str,
        non_negative: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Target {
    canonical: String,
    path: PropertyPath,
    kind: TargetKind,
}

fn target_error(value: &str) -> ErrorInfo {
    invalid_argument(format!(
        "unknown audio react target `{value}`; use opacity, rotation[.x|.y|.z], scale|scale-uniform[.x|.y|.z], position[.x|.y|.z], style.font_size, style.letter_spacing, corner_radius, stroke.width, or effect.<index>.<radius|blur|intensity|offset_x|offset_y|brightness|contrast|saturation>"
    ))
    .with_context("target", value.to_owned())
    .with_context("field", "target")
}

fn parse_target(value: &str) -> Result<Target, ErrorInfo> {
    let text = value.trim();
    if text.is_empty() {
        return Err(target_error(value));
    }
    if let Some(rest) = text.strip_prefix("effect.") {
        let mut parts = rest.split('.');
        let index_text = parts.next().unwrap_or_default();
        let field_text = parts.next().unwrap_or_default();
        if parts.next().is_some()
            || index_text.is_empty()
            || field_text.is_empty()
            || !index_text.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(target_error(value));
        }
        let index = index_text.parse::<usize>().map_err(|_| target_error(value))?;
        let (field, non_negative) = match field_text {
            "radius" => ("radius", true),
            "blur" => ("blur", true),
            "intensity" => ("intensity", true),
            "offset_x" => ("offset_x", false),
            "offset_y" => ("offset_y", false),
            "brightness" => ("brightness", true),
            "contrast" => ("contrast", true),
            "saturation" => ("saturation", true),
            _ => return Err(target_error(value)),
        };
        let canonical = format!("effect.{index}.{field}");
        let path = PropertyPath::GenericScalar(canonical.clone());
        path.validate().map_err(anim_error)?;
        return Ok(Target {
            canonical,
            path,
            kind: TargetKind::EffectScalar {
                index,
                field,
                non_negative,
            },
        });
    }
    let normalized = match text.strip_prefix("transform.") {
        Some(rest)
            if rest == "position"
                || rest == "rotation"
                || rest == "scale"
                || rest == "scale-uniform"
                || rest.starts_with("position.")
                || rest.starts_with("rotation.")
                || rest.starts_with("scale.")
                || rest.starts_with("scale-uniform.") =>
        {
            rest
        }
        _ => text,
    };
    let vector = |property: VectorProperty, canonical: &str, axis: Option<Axis>| Target {
        canonical: canonical.to_owned(),
        path: match property {
            VectorProperty::Position => PropertyPath::Position,
            VectorProperty::Rotation => PropertyPath::Rotation,
            VectorProperty::Scale => PropertyPath::Scale,
        },
        kind: TargetKind::Vector { property, axis },
    };
    let target = match normalized {
        "opacity" => Target {
            canonical: "opacity".to_owned(),
            path: PropertyPath::Opacity,
            kind: TargetKind::Opacity,
        },
        "rotation" => vector(VectorProperty::Rotation, "rotation", None),
        "rotation.x" => vector(VectorProperty::Rotation, "rotation.x", Some(Axis::X)),
        "rotation.y" => vector(VectorProperty::Rotation, "rotation.y", Some(Axis::Y)),
        "rotation.z" => vector(VectorProperty::Rotation, "rotation.z", Some(Axis::Z)),
        "scale" | "scale-uniform" => vector(VectorProperty::Scale, "scale", None),
        "scale.x" | "scale-uniform.x" => {
            vector(VectorProperty::Scale, "scale.x", Some(Axis::X))
        }
        "scale.y" | "scale-uniform.y" => {
            vector(VectorProperty::Scale, "scale.y", Some(Axis::Y))
        }
        "scale.z" | "scale-uniform.z" => {
            vector(VectorProperty::Scale, "scale.z", Some(Axis::Z))
        }
        "position" => vector(VectorProperty::Position, "position", None),
        "position.x" => vector(VectorProperty::Position, "position.x", Some(Axis::X)),
        "position.y" => vector(VectorProperty::Position, "position.y", Some(Axis::Y)),
        "position.z" => vector(VectorProperty::Position, "position.z", Some(Axis::Z)),
        "style.font_size" | "font_size" | "font-size" => Target {
            canonical: "style.font_size".to_owned(),
            path: PropertyPath::FontSize,
            kind: TargetKind::FontSize,
        },
        "style.letter_spacing" | "letter_spacing" | "letter-spacing" => Target {
            canonical: "style.letter_spacing".to_owned(),
            path: PropertyPath::LetterSpacing,
            kind: TargetKind::LetterSpacing,
        },
        "corner_radius" | "corner-radius" => Target {
            canonical: "corner_radius".to_owned(),
            path: PropertyPath::CornerRadius,
            kind: TargetKind::CornerRadius,
        },
        "stroke.width" | "stroke_width" | "stroke-width" => Target {
            canonical: "stroke.width".to_owned(),
            path: PropertyPath::StrokeWidth,
            kind: TargetKind::StrokeWidth,
        },
        _ => return Err(target_error(value)),
    };
    Ok(target)
}

fn node_kind_name(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Group => "group",
        NodeKind::Rect { .. } => "rect",
        NodeKind::Ellipse { .. } => "ellipse",
        NodeKind::Image { .. } => "image",
        NodeKind::Text { .. } => "text",
        NodeKind::Video { .. } => "video",
        NodeKind::Html { .. } => "html",
        NodeKind::Mesh3D { .. } => "mesh3d",
        NodeKind::Path { .. } => "path",
        NodeKind::Precomp { .. } => "precomp",
    }
}

fn validate_target(target: &Target, node: &ninocut_scene::Node) -> Result<(), ErrorInfo> {
    let node_id = node.id.as_str();
    let kind_name = node_kind_name(&node.kind);
    match &target.kind {
        TargetKind::Opacity | TargetKind::Vector { .. } => Ok(()),
        TargetKind::FontSize | TargetKind::LetterSpacing => {
            if matches!(node.kind, NodeKind::Text { .. }) {
                Ok(())
            } else {
                Err(invalid_argument(format!(
                    "audio react target `{}` requires a text node, but node `{node_id}` is `{kind_name}`",
                    target.canonical
                ))
                .with_context("node", node_id)
                .with_context("target", target.canonical.clone())
                .with_context("field", "target"))
            }
        }
        TargetKind::CornerRadius => {
            if matches!(node.kind, NodeKind::Rect { .. } | NodeKind::Image { .. }) {
                Ok(())
            } else {
                Err(invalid_argument(format!(
                    "audio react target `corner_radius` requires a rect or image node, but node `{node_id}` is `{kind_name}`"
                ))
                .with_context("node", node_id)
                .with_context("target", target.canonical.clone())
                .with_context("field", "target"))
            }
        }
        TargetKind::StrokeWidth => {
            if node.material.stroke.is_some() || node.material.stroke_gradient.is_some() {
                Ok(())
            } else {
                Err(invalid_argument(format!(
                    "audio react target `stroke.width` requires node `{node_id}` to have a stroke"
                ))
                .with_context("node", node_id)
                .with_context("target", target.canonical.clone())
                .with_context("field", "target"))
            }
        }
        TargetKind::EffectScalar { index, field, .. } => {
            let Some(effect) = node.effects.get(*index) else {
                return Err(invalid_argument(format!(
                    "audio react target `{}` references effect index {index}, but node `{node_id}` has {} effect(s)",
                    target.canonical,
                    node.effects.len()
                ))
                .with_context("node", node_id)
                .with_context("target", target.canonical.clone())
                .with_context("field", "target"));
            };
            let (supported, expected) = match effect {
                Effect::Blur { .. } => (matches!(*field, "radius"), "blur supports radius"),
                Effect::Shadow { .. } => (
                    matches!(*field, "blur" | "offset_x" | "offset_y"),
                    "shadow supports blur, offset_x, offset_y",
                ),
                Effect::Glow { .. } => (
                    matches!(*field, "radius" | "intensity"),
                    "glow supports radius, intensity",
                ),
                Effect::ColorAdjust { .. } => (
                    matches!(*field, "brightness" | "contrast" | "saturation"),
                    "color_adjust supports brightness, contrast, saturation",
                ),
            };
            if supported {
                Ok(())
            } else {
                Err(invalid_argument(format!(
                    "audio react target `{}` is not supported by effect {index} on node `{node_id}` ({expected})",
                    target.canonical
                ))
                .with_context("node", node_id)
                .with_context("target", target.canonical.clone())
                .with_context("field", "target"))
            }
        }
    }
}

fn target_is_non_negative(kind: &TargetKind) -> bool {
    match kind {
        TargetKind::CornerRadius | TargetKind::StrokeWidth | TargetKind::FontSize => true,
        TargetKind::EffectScalar { non_negative, .. } => *non_negative,
        _ => false,
    }
}

fn validate_endpoints(target: &Target, from: f32, to: f32) -> Result<(), ErrorInfo> {
    for (name, value) in [("from", from), ("to", to)] {
        if !value.is_finite() {
            return Err(invalid_argument(format!(
                "audio react --{name} must be finite"
            ))
            .with_context("target", target.canonical.clone())
            .with_context("field", name));
        }
        let value64 = f64::from(value);
        if matches!(target.kind, TargetKind::FontSize) {
            if !(MIN_FONT_SIZE as f32..=MAX_FONT_SIZE as f32).contains(&value) {
                return Err(invalid_argument(format!(
                    "audio react --{name} {value} must be within {MIN_FONT_SIZE}..={MAX_FONT_SIZE} for target `{}`",
                    target.canonical
                ))
                .with_context("target", target.canonical.clone())
                .with_context("field", name));
            }
        } else if target_is_non_negative(&target.kind) && value64 < 0.0 {
            return Err(invalid_argument(format!(
                "audio react --{name} {value} must be non-negative for target `{}`",
                target.canonical
            ))
            .with_context("target", target.canonical.clone())
            .with_context("field", name));
        }
    }
    Ok(())
}

fn validate_unit_arg(value: f32, name: &str) -> Result<f64, ErrorInfo> {
    if value.is_finite() && (0.0..=1.0).contains(&value) {
        Ok(f64::from(value))
    } else {
        Err(invalid_argument(format!(
            "--{name} must be finite within 0..=1 (got {value})"
        ))
        .with_context("field", name))
    }
}

#[derive(Debug, Clone, Copy)]
struct BaseTransform {
    position: Vec3,
    rotation: Vec3,
    scale: Vec3,
}

fn vector_base(property: VectorProperty, base: &BaseTransform) -> Vec3 {
    match property {
        VectorProperty::Position => base.position,
        VectorProperty::Rotation => base.rotation,
        VectorProperty::Scale => base.scale,
    }
}

fn map_scalar_value(
    target: &Target,
    curved: f64,
    from: f32,
    to: f32,
) -> Result<f32, ErrorInfo> {
    let mapped = f64::from(from) + curved * (f64::from(to) - f64::from(from));
    let mut value = mapped as f32;
    if !value.is_finite() {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "audio react produced a non-finite value for target `{}`",
                target.canonical
            ),
        ));
    }
    if matches!(target.kind, TargetKind::Opacity) {
        value = value.clamp(0.0, 1.0);
    } else if matches!(target.kind, TargetKind::FontSize) {
        value = value.clamp(MIN_FONT_SIZE as f32, MAX_FONT_SIZE as f32);
    }
    Ok(value)
}

fn key_value(target: &Target, scalar: f32, base: &BaseTransform) -> AnimValue {
    match &target.kind {
        TargetKind::Vector { property, axis } => {
            let vector = match axis {
                None => Vec3::new(scalar, scalar, scalar),
                Some(Axis::X) => {
                    let mut value = vector_base(*property, base);
                    value.x = scalar;
                    value
                }
                Some(Axis::Y) => {
                    let mut value = vector_base(*property, base);
                    value.y = scalar;
                    value
                }
                Some(Axis::Z) => {
                    let mut value = vector_base(*property, base);
                    value.z = scalar;
                    value
                }
            };
            AnimValue::vec3(vector)
        }
        _ => AnimValue::scalar(scalar),
    }
}

// ---------------------------------------------------------------------------
// Audio source loading
// ---------------------------------------------------------------------------

struct ResolvedSource {
    kind: &'static str,
    asset: Option<String>,
    path: PathBuf,
}

struct DecodedAudio {
    format: &'static str,
    sample_rate: u32,
    channels: u16,
    sample_frames: u64,
    /// Sample-frame index of `mono[0]` in the full source. Zero unless an
    /// explicit frame range lets the mixdown skip samples outside the analyzed
    /// windows.
    mono_offset: usize,
    mono: Vec<f32>,
}

fn resolve_audio_source(
    source: &str,
    project: &Project,
    project_file: &Path,
    session_folder: &Path,
) -> Result<ResolvedSource, ErrorInfo> {
    let text = source.trim();
    if text.is_empty() {
        return Err(invalid_argument("--source must not be empty")
            .with_context("field", "source")
            .with_context("source", source));
    }
    let asset_entry = project
        .assets
        .iter()
        .find(|(asset_id, _)| asset_id.as_str() == text)
        .map(|(asset_id, relative)| (asset_id.clone(), relative.clone()));
    if let Some((asset_id, relative)) = asset_entry {
        let project_dir = project_file
            .parent()
            .unwrap_or_else(|| Path::new("."));
        let candidate = project_dir.join(&relative);
        let resolved = crate::session::ensure_within(project_dir, &candidate)
            .map_err(|error| error.with_context("source", text))?;
        let metadata = std::fs::metadata(&resolved).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!(
                        "audio asset `{asset_id}` file does not exist: {}",
                        resolved.display()
                    ),
                )
                .with_context("source", text)
                .with_context("asset", asset_id.as_str())
            } else {
                ErrorInfo::io("inspect audio asset", error)
            }
        })?;
        if !metadata.is_file() {
            return Err(invalid_argument(format!(
                "audio asset `{asset_id}` is not a regular file: {}",
                resolved.display()
            ))
            .with_context("source", text)
            .with_context("asset", asset_id.as_str()));
        }
        return Ok(ResolvedSource {
            kind: "asset",
            asset: Some(asset_id.as_str().to_owned()),
            path: resolved,
        });
    }
    let resolved = crate::session::ensure_within(session_folder, Path::new(text))
        .map_err(|error| error.with_context("source", text))?;
    let metadata = std::fs::metadata(&resolved).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "audio source `{text}` is neither a project asset id nor an existing session file: {}",
                    resolved.display()
                ),
            )
            .with_context("source", text)
        } else {
            ErrorInfo::io("inspect audio source", error)
        }
    })?;
    if !metadata.is_file() {
        return Err(invalid_argument(format!(
            "audio source is not a regular file: {}",
            resolved.display()
        ))
        .with_context("source", text));
    }
    Ok(ResolvedSource {
        kind: "file",
        asset: None,
        path: resolved,
    })
}

/// Decode an audio source and mix it down to mono.
///
/// Limit: every underlying container/codec decoder currently requires the
/// complete encoded file and produces the complete PCM buffer in memory; no
/// streaming or sample-range decode API exists yet. When an explicit frame
/// range is supplied, the f32 conversion and mono mixdown only materialize
/// the sample window covering the analyzed frames (instead of an intermediate
/// full-length f32 buffer plus a full-length mono buffer).
fn decode_audio_source(
    source: &ResolvedSource,
    range: Option<(u64, u64, FrameRate)>,
) -> Result<DecodedAudio, ErrorInfo> {
    let metadata = std::fs::metadata(&source.path)
        .map_err(|error| ErrorInfo::io("inspect audio source", error))?;
    if metadata.len() > crate::MAX_NATIVE_MEDIA_BYTES {
        return Err(
            invalid_argument("audio source exceeds the 2 GiB native decode limit")
                .with_context("source", source.path.display().to_string()),
        );
    }
    let bytes = std::fs::read(&source.path)
        .map_err(|error| ErrorInfo::io("read audio source", error))?;
    let container = ninocut_codec::probe_path(&source.path).map_err(crate::codec_error)?;
    let (audio, format_label) = crate::decode_audio_supported(container, &bytes)?;
    if audio.channels == 0 {
        return Err(invalid_argument("audio source has zero channels")
            .with_context("source", source.path.display().to_string()));
    }
    if audio.sample_rate == 0 {
        return Err(invalid_argument("audio source has a zero sample rate")
            .with_context("source", source.path.display().to_string()));
    }
    let channel_count = usize::from(audio.channels);
    let sample_frames = audio.samples_interleaved_i32.len() / channel_count;
    if sample_frames == 0 {
        return Err(
            invalid_argument("audio source contains no sample frames")
                .with_context("source", source.path.display().to_string()),
        );
    }
    let (mono_offset, mono_end) = match range {
        Some((frame_start, frame_end, fps)) => {
            let (first_start, _) = frame_window(frame_start, audio.sample_rate, fps);
            let (last_start, last_length) =
                frame_window(frame_end.saturating_sub(1), audio.sample_rate, fps);
            let window_end = last_start.saturating_add(last_length);
            let total = sample_frames as u128;
            let offset = first_start.min(total);
            let end = window_end.min(total).max(offset);
            (offset as usize, end as usize)
        }
        None => (0, sample_frames),
    };
    let scale =
        crate::extended_audio_sample_scale(audio.bits_per_sample).map_err(crate::codec_error)?;
    let mut mono = Vec::with_capacity(mono_end - mono_offset);
    for sample_frame in mono_offset..mono_end {
        let base = sample_frame * channel_count;
        let mut sum = 0.0_f64;
        for channel in 0..channel_count {
            let sample = audio.samples_interleaved_i32[base + channel] as f32 / scale;
            sum += if sample.is_finite() {
                f64::from(sample)
            } else {
                0.0
            };
        }
        mono.push((sum / channel_count as f64) as f32);
    }
    Ok(DecodedAudio {
        format: format_label,
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        sample_frames: sample_frames as u64,
        mono_offset,
        mono,
    })
}

// ---------------------------------------------------------------------------
// Deterministic DSP: fixed-window FFT, band energy, normalization, smoothing
// ---------------------------------------------------------------------------

struct FftPlan {
    n: usize,
    bit_reversed: Vec<usize>,
    cos: Vec<f64>,
    sin: Vec<f64>,
}

impl FftPlan {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros() as usize;
        let mut bit_reversed = Vec::with_capacity(n);
        for index in 0..n {
            let mut reversed = 0usize;
            for bit in 0..bits {
                if index & (1 << bit) != 0 {
                    reversed |= 1 << (bits - 1 - bit);
                }
            }
            bit_reversed.push(reversed);
        }
        let mut cos = Vec::with_capacity(n / 2);
        let mut sin = Vec::with_capacity(n / 2);
        for k in 0..n / 2 {
            let angle = -std::f64::consts::TAU * (k as f64) / (n as f64);
            cos.push(angle.cos());
            sin.push(angle.sin());
        }
        Self {
            n,
            bit_reversed,
            cos,
            sin,
        }
    }

    fn transform(&self, re: &mut [f64], im: &mut [f64]) {
        let n = self.n;
        for i in 0..n {
            let j = self.bit_reversed[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2usize;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            let mut start = 0usize;
            while start < n {
                for j in 0..half {
                    let twiddle = j * step;
                    let wr = self.cos[twiddle];
                    let wi = self.sin[twiddle];
                    let a = start + j;
                    let b = a + half;
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                start += len;
            }
            len <<= 1;
        }
    }
}

fn hann_window(length: usize) -> Vec<f64> {
    if length <= 2 {
        return vec![1.0; length];
    }
    let denominator = (length - 1) as f64;
    (0..length)
        .map(|index| {
            0.5 - 0.5 * (std::f64::consts::TAU * index as f64 / denominator).cos()
        })
        .collect()
}

fn band_edges() -> [f64; BAND_COUNT + 1] {
    let mut edges = [0.0_f64; BAND_COUNT + 1];
    for (index, edge) in edges.iter_mut().enumerate() {
        *edge = BAND_MIN_HZ
            * (BAND_MAX_HZ / BAND_MIN_HZ).powf(index as f64 / BAND_COUNT as f64);
    }
    edges
}

fn frame_window(frame: u64, sample_rate: u32, fps: FrameRate) -> (u128, u128) {
    let scale = u128::from(sample_rate) * u128::from(fps.denominator);
    let numerator = u128::from(fps.numerator);
    let start = (u128::from(frame) * scale) / numerator;
    let end = (u128::from(frame + 1) * scale) / numerator;
    let length = end.saturating_sub(start).max(1);
    (start, length)
}

fn available_samples(
    start_sample: u128,
    window_len: u128,
    mono_offset: usize,
    mono_len: usize,
    total_samples: usize,
) -> (usize, usize) {
    if window_len == 0 || start_sample >= total_samples as u128 {
        return (0, 0);
    }
    let Ok(global_start) = usize::try_from(start_sample) else {
        return (0, 0);
    };
    let Some(start) = global_start.checked_sub(mono_offset) else {
        return (0, 0);
    };
    if start >= mono_len {
        return (0, 0);
    }
    let remaining = mono_len - start;
    let available = usize::try_from(window_len.min(remaining as u128)).unwrap_or(remaining);
    (start, available)
}

fn sample_as_f64(sample: f32) -> f64 {
    if sample.is_finite() {
        f64::from(sample)
    } else {
        0.0
    }
}

fn sanitize_raw(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    }
}

fn band_energy(
    magnitudes: &[f64],
    sample_rate: u32,
    fft_len: usize,
    low_hz: f64,
    high_hz: f64,
) -> f64 {
    let mut sum = 0.0_f64;
    let bin_hz = f64::from(sample_rate) / fft_len as f64;
    for (bin, magnitude) in magnitudes.iter().enumerate() {
        let frequency = bin as f64 * bin_hz;
        if frequency >= low_hz && frequency < high_hz {
            sum += magnitude * magnitude;
        }
    }
    sum.sqrt()
}

struct FeatureAnalysis {
    raw: Vec<f64>,
    window_samples_max: Option<usize>,
    fft_len: Option<usize>,
    band_edges_hz: [f64; BAND_COUNT + 1],
}

#[cfg(test)]
fn extract_features(
    mono: &[f32],
    sample_rate: u32,
    fps: FrameRate,
    frame_start: u64,
    frame_end: u64,
    feature: Feature,
) -> Result<FeatureAnalysis, ErrorInfo> {
    extract_features_windowed(
        mono,
        0,
        mono.len(),
        sample_rate,
        fps,
        frame_start,
        frame_end,
        feature,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_features_windowed(
    mono: &[f32],
    mono_offset: usize,
    total_samples: usize,
    sample_rate: u32,
    fps: FrameRate,
    frame_start: u64,
    frame_end: u64,
    feature: Feature,
) -> Result<FeatureAnalysis, ErrorInfo> {
    if frame_end <= frame_start {
        return Err(invalid_argument(
            "frame range end must be greater than start",
        ));
    }
    let frame_count = frame_end - frame_start;
    let capacity = usize::try_from(frame_count)
        .map_err(|_| invalid_argument("frame range is too large for this platform"))?;
    let band_edges_hz = band_edges();
    let mut raw = Vec::with_capacity(capacity);
    if feature.needs_spectrum() {
        let window_max_u128 = (u128::from(sample_rate) * u128::from(fps.denominator)
            + u128::from(fps.numerator)
            - 1)
            / u128::from(fps.numerator);
        let window_max = usize::try_from(window_max_u128).map_err(|_| {
            invalid_argument(format!(
                "audio react analysis window of {window_max_u128} samples exceeds platform limits"
            ))
            .with_context("feature", feature.name())
        })?;
        let fft_len = window_max
            .max(2)
            .checked_next_power_of_two()
            .ok_or_else(|| {
                invalid_argument("audio react FFT size overflows")
                    .with_context("feature", feature.name())
            })?;
        if fft_len > MAX_FFT_SIZE {
            return Err(invalid_argument(format!(
                "audio react spectral feature `{}` needs FFT size {fft_len} above the limit {MAX_FFT_SIZE} for sample rate {sample_rate} Hz and fps {}/{}; raise fps, lower the sample rate, or use rms/peak",
                feature.name(),
                fps.numerator,
                fps.denominator
            ))
            .with_context("feature", feature.name())
            .with_context("limit", "max_fft_size"));
        }
        let work = frame_count.checked_mul(fft_len as u64).ok_or_else(|| {
            invalid_argument("audio react spectral work estimate overflows")
                .with_context("feature", feature.name())
        })?;
        if work > MAX_SPECTRAL_WORK {
            return Err(invalid_argument(format!(
                "audio react spectral analysis work ({frame_count} frame(s) x FFT {fft_len} = {work}) exceeds the limit {MAX_SPECTRAL_WORK}; narrow --frame-range or use rms/peak"
            ))
            .with_context("feature", feature.name())
            .with_context("limit", "max_spectral_work"));
        }
        let plan = FftPlan::new(fft_len);
        let bins = fft_len / 2 + 1;
        let mut re = vec![0.0_f64; fft_len];
        let mut im = vec![0.0_f64; fft_len];
        let mut mags = vec![0.0_f64; bins];
        let mut previous_mags = vec![0.0_f64; bins];
        let mut hann_cache: BTreeMap<usize, (Vec<f64>, f64)> = BTreeMap::new();
        for index in 0..frame_count {
            let frame = frame_start + index;
            let (start_sample, window_len) = frame_window(frame, sample_rate, fps);
            let window_usize = usize::try_from(window_len).map_err(|_| {
                invalid_argument("audio react analysis window exceeds platform limits")
                    .with_context("feature", feature.name())
            })?;
            let (start, available) = available_samples(
                start_sample,
                window_len,
                mono_offset,
                mono.len(),
                total_samples,
            );
            re.fill(0.0);
            im.fill(0.0);
            let inv_sum = {
                let entry = hann_cache.entry(window_usize).or_insert_with(|| {
                    let hann = hann_window(window_usize);
                    let sum = hann.iter().sum::<f64>();
                    (hann, sum)
                });
                for offset in 0..available {
                    if offset < entry.0.len() {
                        re[offset] = sample_as_f64(mono[start + offset]) * entry.0[offset];
                    }
                }
                if entry.1 > 0.0 {
                    1.0 / entry.1
                } else {
                    0.0
                }
            };
            plan.transform(&mut re, &mut im);
            for (bin, magnitude) in mags.iter_mut().enumerate() {
                let raw = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
                *magnitude = raw * inv_sum;
            }
            let value = match feature {
                Feature::Low => {
                    band_energy(&mags, sample_rate, fft_len, 0.0, LOW_CUTOFF_HZ)
                }
                Feature::Mid => {
                    band_energy(&mags, sample_rate, fft_len, LOW_CUTOFF_HZ, MID_CUTOFF_HZ)
                }
                Feature::High => band_energy(
                    &mags,
                    sample_rate,
                    fft_len,
                    MID_CUTOFF_HZ,
                    f64::INFINITY,
                ),
                Feature::Band(band) => band_energy(
                    &mags,
                    sample_rate,
                    fft_len,
                    band_edges_hz[band],
                    band_edges_hz[band + 1],
                ),
                Feature::Onset => {
                    let mut flux = 0.0_f64;
                    for bin in 1..bins {
                        let difference = mags[bin] - previous_mags[bin];
                        if difference > 0.0 {
                            flux += difference;
                        }
                    }
                    flux
                }
                Feature::Rms | Feature::Peak => 0.0,
            };
            if matches!(feature, Feature::Onset) {
                previous_mags.copy_from_slice(&mags);
            }
            raw.push(sanitize_raw(value));
        }
        Ok(FeatureAnalysis {
            raw,
            window_samples_max: Some(window_max),
            fft_len: Some(fft_len),
            band_edges_hz,
        })
    } else {
        for index in 0..frame_count {
            let frame = frame_start + index;
            let (start_sample, window_len) = frame_window(frame, sample_rate, fps);
            let (start, available) = available_samples(
                start_sample,
                window_len,
                mono_offset,
                mono.len(),
                total_samples,
            );
            let value = match feature {
                Feature::Peak => {
                    let mut peak = 0.0_f64;
                    for &sample in &mono[start..start + available] {
                        let magnitude = sample_as_f64(sample).abs();
                        if magnitude > peak {
                            peak = magnitude;
                        }
                    }
                    peak
                }
                Feature::Rms => {
                    let mut sum_squares = 0.0_f64;
                    for &sample in &mono[start..start + available] {
                        let value = sample_as_f64(sample);
                        sum_squares += value * value;
                    }
                    if window_len == 0 {
                        0.0
                    } else {
                        (sum_squares / (window_len as f64)).sqrt()
                    }
                }
                _ => 0.0,
            };
            raw.push(sanitize_raw(value));
        }
        Ok(FeatureAnalysis {
            raw,
            window_samples_max: None,
            fft_len: None,
            band_edges_hz,
        })
    }
}

fn normalize_feature(raw: &[f64]) -> (Vec<f64>, bool, f64) {
    let raw_max = raw.iter().copied().fold(0.0_f64, f64::max);
    if !raw_max.is_finite() || raw_max <= SILENCE_EPSILON {
        (vec![0.0_f64; raw.len()], true, 0.0)
    } else {
        (
            raw.iter()
                .map(|value| (value / raw_max).clamp(0.0, 1.0))
                .collect(),
            false,
            raw_max,
        )
    }
}

fn smooth_feature(values: &[f64], smoothing: f64) -> Vec<f64> {
    let mut output = Vec::with_capacity(values.len());
    let mut previous = 0.0_f64;
    for (index, &value) in values.iter().enumerate() {
        let smoothed = if index == 0 {
            value
        } else {
            smoothing * previous + (1.0 - smoothing) * value
        };
        let smoothed = smoothed.clamp(0.0, 1.0);
        output.push(smoothed);
        previous = smoothed;
    }
    output
}

fn threshold_gate(value: f64, threshold: f64) -> f64 {
    let value = value.clamp(0.0, 1.0);
    if threshold <= 0.0 {
        value
    } else if threshold >= 1.0 || value <= threshold {
        0.0
    } else {
        ((value - threshold) / (1.0 - threshold)).clamp(0.0, 1.0)
    }
}

fn series_stats(values: &[f64]) -> (f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut minimum = f64::INFINITY;
    let mut maximum = 0.0_f64;
    let mut sum = 0.0_f64;
    for &value in values {
        if value < minimum {
            minimum = value;
        }
        if value > maximum {
            maximum = value;
        }
        sum += value;
    }
    (minimum, maximum, sum / values.len() as f64)
}

// ---------------------------------------------------------------------------
// Time, keyframes, payload, atomic save
// ---------------------------------------------------------------------------

fn time_cmp(left: Time, right: Time) -> Ordering {
    (i128::from(left.numerator) * i128::from(right.denominator))
        .cmp(&(i128::from(right.numerator) * i128::from(left.denominator)))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn parse_frame_range_arg(value: &str) -> Result<(u64, u64), ErrorInfo> {
    let text = value.trim();
    let Some((start_text, end_text)) = text.split_once(':') else {
        return Err(invalid_argument("--frame-range must use START:END")
            .with_context("field", "frame-range"));
    };
    let start = start_text.parse::<u64>().map_err(|_| {
        invalid_argument("--frame-range start must be a non-negative integer")
            .with_context("field", "frame-range")
    })?;
    let end = end_text.parse::<u64>().map_err(|_| {
        invalid_argument("--frame-range end must be a non-negative integer")
            .with_context("field", "frame-range")
    })?;
    validate_frame_range(start, end)
}

fn validate_frame_range(start: u64, end: u64) -> Result<(u64, u64), ErrorInfo> {
    if end <= start {
        return Err(invalid_argument(format!(
            "frame range {start}:{end} must have end greater than start (end exclusive)"
        ))
        .with_context("field", "frame-range")
        .with_context("frame_range", format!("{start}:{end}")));
    }
    let frames = end - start;
    if frames > MAX_ANALYSIS_FRAMES {
        return Err(invalid_argument(format!(
            "frame range {start}:{end} analyzes {frames} frames, above the limit {MAX_ANALYSIS_FRAMES}; narrow --frame-range"
        ))
        .with_context("field", "frame-range")
        .with_context("frame_range", format!("{start}:{end}")));
    }
    if end > MAX_FRAME_INDEX {
        return Err(invalid_argument(format!(
            "frame range end {end} exceeds the maximum frame index {MAX_FRAME_INDEX}"
        ))
        .with_context("field", "frame-range")
        .with_context("frame_range", format!("{start}:{end}")));
    }
    Ok((start, end))
}

fn key_local_time(
    frame: u64,
    fps: FrameRate,
    clip_start: Time,
    clip_duration: Time,
    clip_end: Time,
) -> Result<Time, ErrorInfo> {
    let timeline_time = Time::from_frames(frame, fps);
    if time_cmp(timeline_time, clip_start) == Ordering::Less
        || time_cmp(timeline_time, clip_end) == Ordering::Greater
    {
        return Err(invalid_argument(format!(
            "baked keyframe at timeline frame {frame} ({timeline_time}) lies outside target clip span {clip_start}..={clip_end}; use a matching --frame-range, a different --clip id, or update the clip with `ninocut animation clip update`"
        ))
        .with_context("field", "frame-range")
        .with_context("clip_start", clip_start.to_string())
        .with_context("clip_duration", clip_duration.to_string()));
    }
    timeline_time.checked_sub(clip_start).ok_or_else(|| {
        invalid_argument("keyframe local time overflows rational time")
            .with_context("field", "frame-range")
    })
}

fn keyframe_preview_json(frame: u64, keyframe: &Keyframe) -> Result<Value, ErrorInfo> {
    let value = serde_json::to_value(&keyframe.value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize keyframe value: {error}"),
        )
    })?;
    Ok(json!({
        "frame": frame,
        "local_time": keyframe.time,
        "value": value,
    }))
}

enum WriteRollback {
    NothingToDo,
    Restored { notify_error: Option<ErrorInfo> },
    Skipped(String),
    RestoreFailed(std::io::Error),
}

fn rollback_written(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
) -> WriteRollback {
    let current = match read_project_json_bytes(project_file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return WriteRollback::Skipped(format!(
                "current project bytes could not be read safely: {}",
                error.message
            ))
        }
    };
    if current == original_bytes {
        return WriteRollback::NothingToDo;
    }
    if current != written_bytes {
        return WriteRollback::Skipped(format!(
            "project file was modified externally after save (current sha256 {}, written sha256 {}); external changes preserved",
            sha256_hex(&current),
            sha256_hex(written_bytes)
        ));
    }
    if let Err(error) = crate::session::write_atomic_exact(project_file, original_bytes) {
        return WriteRollback::RestoreFailed(error);
    }
    let notify_error = crate::session::notify_project_changed(session_id).err();
    WriteRollback::Restored { notify_error }
}

fn append_error_detail(mut error: ErrorInfo, detail: String) -> ErrorInfo {
    error.message = format!("{}; {detail}", error.message);
    error
}

fn save_failure(cause: ErrorInfo, outcome: WriteRollback) -> ErrorInfo {
    match outcome {
        WriteRollback::NothingToDo => cause,
        WriteRollback::Restored { notify_error: None } => append_error_detail(
            cause,
            "rollback restored the exact original project bytes".to_owned(),
        ),
        WriteRollback::Restored {
            notify_error: Some(notify),
        } => append_error_detail(
            cause,
            format!(
                "rollback restored the exact original project bytes, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        WriteRollback::Skipped(reason) => {
            append_error_detail(cause, format!("rollback was not applied: {reason}"))
        }
        WriteRollback::RestoreFailed(restore) => append_error_detail(
            cause,
            format!("additionally failed to restore exact original project bytes: {restore}"),
        ),
    }
}

fn verification_failure(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
    reason: String,
) -> ErrorInfo {
    match rollback_written(project_file, session_id, original_bytes, written_bytes) {
        WriteRollback::NothingToDo => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); project file currently matches the original bytes"
            ),
        ),
        WriteRollback::Restored { notify_error: None } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored"
            ),
        ),
        WriteRollback::Restored {
            notify_error: Some(notify),
        } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        WriteRollback::Skipped(skip) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); rollback was not applied: {skip}"
            ),
        ),
        WriteRollback::RestoreFailed(restore) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); additionally failed to restore exact original project bytes: {restore}"
            ),
        ),
    }
}

/// Bake deterministic audio-reactive keyframes and emit JSON or human output.
pub fn react(
    request: ReactRequest,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let session = crate::session_required(session_id)?;
    let record = crate::active_session(session_id)?;
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw_before = read_project_json_string(&project_file)?;
    let project = Project::from_json(&raw_before).map_err(engine_error)?;

    let node_id = parse_node_id(&request.node)?;
    if project.scene.node(&node_id).is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{node_id}` does not exist"),
        )
        .with_context("node", node_id.to_string()));
    }
    let feature = Feature::parse(&request.feature)?;
    let target = parse_target(&request.target)?;
    let base = {
        let node = project.scene.node(&node_id).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("scene node `{node_id}` does not exist"),
            )
            .with_context("node", node_id.to_string())
        })?;
        validate_target(&target, node)?;
        BaseTransform {
            position: node.transform.position,
            rotation: node.transform.rotation,
            scale: node.transform.scale,
        }
    };
    validate_endpoints(&target, request.from, request.to)?;
    let smoothing = validate_unit_arg(request.smoothing, "smoothing")?;
    let threshold = validate_unit_arg(request.threshold, "threshold")?;
    let curve = Curve::parse(&request.curve)?;
    if request.key_step == 0 {
        return Err(invalid_argument("--key-step must be at least 1")
            .with_context("field", "key-step"));
    }
    let fps = match request.fps.as_deref() {
        Some(value) => {
            let parsed = parse_frame_rate_arg(value, "--fps")?;
            if parsed != project.fps {
                return Err(invalid_argument(format!(
                    "--fps {}/{} does not match project frame rate {}/{}; audio-reactive keyframes use the project frame rate so playback and rendering stay in sync",
                    parsed.numerator, parsed.denominator, project.fps.numerator, project.fps.denominator
                ))
                .with_context("field", "fps"));
            }
            parsed
        }
        None => project.fps,
    };
    let clip_text = request
        .clip
        .clone()
        .unwrap_or_else(|| DEFAULT_CLIP_ID.to_owned());
    let clip_id = ClipId::new(clip_text.clone()).map_err(|error| {
        invalid_argument(format!("invalid clip id `{clip_text}`: {error}"))
            .with_context("field", "clip")
            .with_context("clip", clip_text.clone())
    })?;
    let explicit_range = match request.frame_range.as_deref() {
        Some(value) => Some(parse_frame_range_arg(value)?),
        None => None,
    };

    let source_text = request.source.trim();
    let resolved = resolve_audio_source(source_text, &project, &project_file, &record.folder)?;
    let decoded = decode_audio_source(
        &resolved,
        explicit_range.map(|(start, end)| (start, end, fps)),
    )?;
    let (frame_start, frame_end) = match explicit_range {
        Some(range) => range,
        None => {
            let denominator =
                u128::from(decoded.sample_rate) * u128::from(fps.denominator);
            let numerator = u128::from(decoded.sample_frames) * u128::from(fps.numerator);
            let needed_u128 = (numerator + denominator - 1) / denominator;
            let needed = u64::try_from(needed_u128).unwrap_or(u64::MAX).max(1);
            validate_frame_range(0, needed).map_err(|error| {
                error
                    .with_context("hint", "pass --frame-range START:END explicitly")
                    .with_context("field", "frame-range")
            })?
        }
    };
    let frame_count_u64 = frame_end - frame_start;

    let total_samples = usize::try_from(decoded.sample_frames).unwrap_or(usize::MAX);
    let analysis = extract_features_windowed(
        &decoded.mono,
        decoded.mono_offset,
        total_samples,
        decoded.sample_rate,
        fps,
        frame_start,
        frame_end,
        feature,
    )?;
    let raw = &analysis.raw;
    let (raw_min, raw_max, raw_mean) = series_stats(raw);
    let (normalized, silent, scale_used) = normalize_feature(raw);
    let (normalized_min, normalized_max, normalized_mean) = series_stats(&normalized);
    let smoothed = smooth_feature(&normalized, smoothing);
    let mut curved_values = Vec::with_capacity(smoothed.len());
    let mut scalars = Vec::with_capacity(smoothed.len());
    for &value in &smoothed {
        let gated = threshold_gate(value, threshold);
        let curved = curve.apply(gated);
        curved_values.push(curved);
        scalars.push(map_scalar_value(
            &target,
            curved,
            request.from,
            request.to,
        )?);
    }
    let (processed_min, processed_max, processed_mean) = series_stats(&curved_values);

    let mut warnings: Vec<String> = Vec::new();
    if silent {
        warnings.push(
            "feature raw maximum is at or below the silence epsilon 1e-9; normalized feature values are all 0"
                .to_owned(),
        );
    }
    let (last_start, last_length) = frame_window(frame_end - 1, decoded.sample_rate, fps);
    let last_window_end = last_start.saturating_add(last_length);
    if last_window_end > decoded.sample_frames as u128 {
        warnings.push(format!(
            "audio source is shorter than the analyzed frame range; samples from sample {} onward are zero-padded (source has {} sample frame(s))",
            decoded.sample_frames, decoded.sample_frames
        ));
    }
    if threshold >= 1.0 {
        warnings.push("threshold 1.0 gates all feature values to 0".to_owned());
    }
    if matches!(target.kind, TargetKind::Opacity)
        && (request.from < 0.0
            || request.from > 1.0
            || request.to < 0.0
            || request.to > 1.0)
    {
        warnings.push("opacity target clamps mapped values to 0..=1".to_owned());
    }

    let existing_clip = project
        .scene
        .animations_for(&node_id)
        .iter()
        .find(|candidate| candidate.id == clip_id)
        .cloned();
    let (clip_start, clip_duration, clip_end) = match &existing_clip {
        Some(clip) => {
            let end = clip.end().map_err(anim_error)?;
            (clip.start, clip.duration, end)
        }
        None => {
            let start_time = Time::from_frames(frame_start, fps);
            let duration = Time::from_frames(frame_end - frame_start, fps);
            let end_time = start_time.checked_add(duration).ok_or_else(|| {
                invalid_argument("clip end time overflows rational time")
                    .with_context("field", "frame-range")
            })?;
            (start_time, duration, end_time)
        }
    };

    let mut baked: Vec<(u64, Keyframe)> = Vec::new();
    let mut next_frame = frame_start;
    loop {
        if next_frame >= frame_end {
            break;
        }
        let offset = usize::try_from(next_frame - frame_start)
            .map_err(|_| invalid_argument("frame offset out of range"))?;
        let value = key_value(&target, scalars[offset], &base);
        let local =
            key_local_time(next_frame, fps, clip_start, clip_duration, clip_end)?;
        baked.push((
            next_frame,
            Keyframe::with_easing(local, value, Easing::Linear),
        ));
        match next_frame.checked_add(request.key_step) {
            Some(following) if following < frame_end => next_frame = following,
            _ => break,
        }
    }
    let closing_offset = scalars.len() - 1;
    let closing_value = key_value(&target, scalars[closing_offset], &base);
    let closing_local = key_local_time(frame_end, fps, clip_start, clip_duration, clip_end)?;
    baked.push((
        frame_end,
        Keyframe::with_easing(closing_local, closing_value, Easing::Linear),
    ));
    let stepped_count = baked.len() - 1;
    let first_key_frame = baked.first().map_or(frame_start, |(frame, _)| *frame);
    let keyframes: Vec<Keyframe> = baked.iter().map(|(_, keyframe)| keyframe.clone()).collect();
    let mut preview_entries = Vec::new();
    for (frame, keyframe) in baked.iter().take(PREVIEW_LIMIT) {
        preview_entries.push(keyframe_preview_json(*frame, keyframe)?);
    }
    let last_keyframe_json = match baked.last() {
        Some((frame, keyframe)) => keyframe_preview_json(*frame, keyframe)?,
        None => Value::Null,
    };

    let mut candidate = project.clone();
    let mut updated_clip = match &existing_clip {
        Some(clip) => clip.clone(),
        None => {
            let mut clip = AnimationClip::new(clip_id.clone(), clip_id.to_string(), clip_duration)
                .map_err(anim_error)?;
            clip.start = clip_start;
            clip
        }
    };
    let mut created_channel = false;
    let mut replaced = false;
    if let Some(position) = updated_clip
        .channels
        .iter()
        .position(|channel| channel.path == target.path)
    {
        if !request.replace {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "node `{node_id}` clip `{clip_id}` already has channel `{}`; pass --replace to overwrite it",
                    target.path
                ),
            )
            .with_context("node", node_id.to_string())
            .with_context("clip", clip_id.to_string())
            .with_context("path", target.path.to_string()));
        }
        let modifiers = updated_clip.channels[position].modifiers.clone();
        let mut channel = AnimationChannel::new(target.path.clone(), keyframes).map_err(anim_error)?;
        channel.modifiers = modifiers;
        channel.validate().map_err(anim_error)?;
        updated_clip.channels[position] = channel;
        replaced = true;
    } else {
        let channel = AnimationChannel::new(target.path.clone(), keyframes).map_err(anim_error)?;
        updated_clip.add_channel(channel).map_err(anim_error)?;
        created_channel = true;
    }
    updated_clip.validate().map_err(anim_error)?;
    let created_clip = existing_clip.is_none();
    if created_clip {
        candidate
            .scene
            .attach_animation(&node_id, updated_clip)
            .map_err(scene_error)?;
    } else {
        candidate
            .scene
            .detach_animation(&node_id, &clip_id)
            .map_err(scene_error)?;
        if let Err(error) = candidate.scene.attach_animation(&node_id, updated_clip) {
            if let Some(original) = existing_clip {
                let _ = candidate.scene.attach_animation(&node_id, original);
            }
            return Err(scene_error(error));
        }
    }
    candidate.validate().map_err(engine_error)?;

    let before_revision = sha256_hex(raw_before.as_bytes());
    let before_scene_hash = project.scene.content_hash_hex().map_err(scene_error)?;
    let before_pretty = project.to_json_pretty().map_err(engine_error)?;
    let after_pretty = candidate.to_json_pretty().map_err(engine_error)?;
    let changed = before_pretty != after_pretty;
    let after_scene_hash = if changed {
        candidate.scene.content_hash_hex().map_err(scene_error)?
    } else {
        before_scene_hash.clone()
    };
    let projected_raw = format!("{after_pretty}\n");
    let mut after_revision = if changed {
        sha256_hex(projected_raw.as_bytes())
    } else {
        before_revision.clone()
    };
    if changed && !request.dry_run {
        let current = read_project_json_bytes(&project_file)?;
        if current != raw_before.as_bytes() {
            let actual = sha256_hex(&current);
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "project changed on disk after it was read (expected revision {before_revision}, actual {actual}); retry the command"
                ),
            )
            .with_context("kind", "stale_revision")
            .with_context("expected", before_revision.clone())
            .with_context("actual", actual));
        }
        candidate.save(&project_file).map_err(engine_error)?;
        let saved = match read_project_json_bytes(&project_file) {
            Ok(bytes) => bytes,
            Err(error) => {
                return Err(verification_failure(
                    &project_file,
                    session,
                    raw_before.as_bytes(),
                    projected_raw.as_bytes(),
                    format!("read saved project failed: {}", error.message),
                ))
            }
        };
        if saved != projected_raw.as_bytes() {
            return Err(verification_failure(
                &project_file,
                session,
                raw_before.as_bytes(),
                projected_raw.as_bytes(),
                format!(
                    "saved bytes do not match expected canonical output (expected sha256 {}, actual sha256 {})",
                    sha256_hex(projected_raw.as_bytes()),
                    sha256_hex(&saved)
                ),
            ));
        }
        if let Err(error) = crate::session::notify_project_changed(session) {
            let outcome = rollback_written(
                &project_file,
                session,
                raw_before.as_bytes(),
                projected_raw.as_bytes(),
            );
            return Err(save_failure(error, outcome));
        }
        after_revision = sha256_hex(&saved);
    }

    let feature_name = feature.name();
    let fps_text = format!("{}/{}", fps.numerator, fps.denominator);
    let warning_count = warnings.len();
    let mut payload = project_payload(&project_file, session_id);
    payload["schema"] = json!(SCHEMA);
    payload["node"] = json!(node_id.to_string());
    payload["clip"] = json!(clip_id.to_string());
    payload["target"] = json!(target.canonical);
    payload["path"] = json!(target.path.to_string());
    payload["value_kind"] = json!(if matches!(target.kind, TargetKind::Vector { .. }) {
        "vec3"
    } else {
        "scalar"
    });
    payload["source"] = json!({
        "kind": resolved.kind,
        "value": source_text,
        "asset": resolved.asset.clone(),
        "path": resolved.path.display().to_string(),
        "format": decoded.format,
        "sample_rate": decoded.sample_rate,
        "channels": decoded.channels,
        "sample_frames": decoded.sample_frames,
        "duration_seconds": decoded.sample_frames as f64 / f64::from(decoded.sample_rate),
    });
    payload["feature"] = json!(feature_name);
    payload["feature_parameters"] = json!({
        "mono_mixdown": "arithmetic mean of all channels",
        "frame_window": "per frame f in [start,end): samples [floor(f*sample_rate*den/num), floor((f+1)*sample_rate*den/num)), zero-padded beyond the audio end; FFT zero-padded to fft_len",
        "hann_window": "h[i]=0.5-0.5*cos(2*pi*i/(w-1)) for w>2, 1 for w<=2",
        "window_samples_max": analysis.window_samples_max,
        "fft_len": analysis.fft_len,
        "low_cutoff_hz": LOW_CUTOFF_HZ,
        "mid_cutoff_hz": MID_CUTOFF_HZ,
        "band_edges_hz": analysis.band_edges_hz.to_vec(),
        "magnitude": "M[k]=|FFT(hann_windowed_frame)[k]|/sum(hann)",
        "band_energy": "sqrt(sum_{bins in frequency range} M[k]^2); low includes DC; bin frequency k*sample_rate/fft_len",
        "band_edges": "band:b covers [20*1000^(b/8), 20*1000^((b+1)/8)) Hz for b=0..7",
        "onset": "sum_{k=1..=fft_len/2} max(0, M_t[k]-M_{t-1}[k]); previous spectrum is zero for the first analyzed frame",
    });
    payload["fps"] = json!(fps_text);
    payload["frame_rate"] = json!({"numerator": fps.numerator, "denominator": fps.denominator});
    payload["frame_range"] = json!({"start": frame_start, "end": frame_end});
    payload["analysis_frame_count"] = json!(frame_count_u64);
    payload["key_step"] = json!(request.key_step);
    payload["feature_stats"] = json!({
        "raw_min": raw_min,
        "raw_max": raw_max,
        "raw_mean": raw_mean,
        "normalized_min": normalized_min,
        "normalized_max": normalized_max,
        "normalized_mean": normalized_mean,
        "scale": scale_used,
        "silent": silent,
        "normalization": "raw / raw_max when raw_max > 1e-9, otherwise all 0 with silent=true",
    });
    payload["response"] = json!({
        "smoothing": request.smoothing,
        "threshold": request.threshold,
        "curve": curve.name(),
        "from": request.from,
        "to": request.to,
        "smoothing_formula": "smoothed[0]=normalized[0]; smoothed[i]=smoothing*smoothed[i-1]+(1-smoothing)*normalized[i]",
        "threshold_formula": "v<=threshold or threshold>=1 => 0; else (v-threshold)/(1-threshold)",
        "curve_formula": "linear: g; ease-in: g^2; ease-out: 1-(1-g)^2; exponential: (exp(5g)-1)/(exp(5)-1)",
        "map": "value = from + curved*(to-from)",
        "processed_min": processed_min,
        "processed_max": processed_max,
        "processed_mean": processed_mean,
    });
    payload["keyframes"] = json!({
        "count": baked.len(),
        "stepped_count": stepped_count,
        "first_frame": first_key_frame,
        "last_frame": frame_end,
        "key_step": request.key_step,
        "easing": "linear",
        "closing_frame": frame_end,
        "closing_semantics": "keys at start + k*key_step while < end, plus closing key at frame end holding the last analyzed value",
        "preview_limit": PREVIEW_LIMIT,
        "preview": preview_entries,
        "last_keyframe": last_keyframe_json,
    });
    payload["clip_start"] = json!(clip_start);
    payload["clip_duration"] = json!(clip_duration);
    payload["created_clip"] = json!(created_clip);
    payload["created_channel"] = json!(created_channel);
    payload["replaced"] = json!(replaced);
    payload["dry_run"] = json!(request.dry_run);
    payload["applied"] = json!(!request.dry_run);
    payload["changed"] = json!(changed);
    payload["before"] = json!({
        "revision": before_revision,
        "scene_hash": before_scene_hash,
    });
    payload["after"] = json!({
        "revision": after_revision,
        "scene_hash": after_scene_hash,
    });
    payload["warnings"] = json!(warnings);
    payload["limits"] = json!({
        "max_frames": MAX_ANALYSIS_FRAMES,
        "max_frame_index": MAX_FRAME_INDEX,
        "max_keyframes": MAX_KEYFRAMES,
        "max_fft_size": MAX_FFT_SIZE,
        "max_spectral_work": MAX_SPECTRAL_WORK,
        "preview_limit": PREVIEW_LIMIT,
        "silence_epsilon": SILENCE_EPSILON,
    });

    let human = if !changed {
        format!(
            "audio react: no changes for `{feature_name}` -> `{}` on node `{node_id}` in clip `{clip_id}` (already up to date)",
            target.canonical
        )
    } else if request.dry_run {
        format!(
            "dry-run: would bake {} audio-reactive keyframe(s) for `{feature_name}` -> `{}` on node `{node_id}` in clip `{clip_id}` (frames {frame_start}:{frame_end}, {} analyzed, {warning_count} warning(s))",
            baked.len(),
            target.canonical,
            frame_count_u64
        )
    } else {
        format!(
            "baked {} audio-reactive keyframe(s) for `{feature_name}` -> `{}` on node `{node_id}` in clip `{clip_id}` (frames {frame_start}:{frame_end}, {} analyzed, {warning_count} warning(s))",
            baked.len(),
            target.canonical,
            frame_count_u64
        )
    };
    finish(output, "audio.react", payload, human)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_tone(sample_rate: u32, frames: usize, frequency: f64, amplitude: f64) -> Vec<f32> {
        (0..frames)
            .map(|index| {
                let time = index as f64 / f64::from(sample_rate);
                (amplitude * (std::f64::consts::TAU * frequency * time).sin()) as f32
            })
            .collect()
    }

    fn analysis(
        mono: &[f32],
        sample_rate: u32,
        fps: FrameRate,
        range: (u64, u64),
        feature: Feature,
    ) -> FeatureAnalysis {
        extract_features(mono, sample_rate, fps, range.0, range.1, feature)
            .expect("feature extraction")
    }

    #[test]
    fn fft_plan_matches_impulse_and_exact_bin_tone() {
        let plan = FftPlan::new(8);
        let mut re = vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut im = vec![0.0; 8];
        plan.transform(&mut re, &mut im);
        for bin in 0..8 {
            assert!((re[bin] - 1.0).abs() < 1e-12, "bin {bin}: {re:?}");
            assert!(im[bin].abs() < 1e-12, "bin {bin}: {im:?}");
        }
        let mut re: Vec<f64> = (0..8)
            .map(|index| (std::f64::consts::TAU * 2.0 * index as f64 / 8.0).sin())
            .collect();
        let mut im = vec![0.0; 8];
        plan.transform(&mut re, &mut im);
        for bin in 0..8 {
            let magnitude = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
            if bin == 2 || bin == 6 {
                assert!((magnitude - 4.0).abs() < 1e-9, "bin {bin}: {magnitude}");
            } else {
                assert!(magnitude < 1e-9, "bin {bin}: {magnitude}");
            }
        }
    }

    #[test]
    fn features_follow_sine_frequency_bands_onset_and_short_audio() {
        let sample_rate = 8192;
        let fps = FrameRate::new(16, 1).expect("fps");
        let frames = 8usize;
        let samples = frames * 512;

        let low_tone = sine_tone(sample_rate, samples, 64.0, 0.8);
        let low = analysis(&low_tone, sample_rate, fps, (0, frames as u64), Feature::Low);
        let mid_on_low = analysis(&low_tone, sample_rate, fps, (0, frames as u64), Feature::Mid);
        let high_on_low = analysis(&low_tone, sample_rate, fps, (0, frames as u64), Feature::High);
        let low_max = low.raw.iter().copied().fold(0.0, f64::max);
        let mid_max = mid_on_low.raw.iter().copied().fold(0.0, f64::max);
        let high_max = high_on_low.raw.iter().copied().fold(0.0, f64::max);
        assert!(low_max > 0.1, "low_max {low_max}");
        assert!(mid_max < low_max * 0.05, "mid {mid_max} vs low {low_max}");
        assert!(high_max < low_max * 0.05, "high {high_max} vs low {low_max}");
        let band0 = analysis(&low_tone, sample_rate, fps, (0, frames as u64), Feature::Band(0));
        let band1 = analysis(&low_tone, sample_rate, fps, (0, frames as u64), Feature::Band(1));
        assert!(band1.raw[0] > 0.1, "band1 {:?}", band1.raw[0]);
        assert!(band0.raw[0] < band1.raw[0] * 0.05);

        let mid_tone = sine_tone(sample_rate, samples, 512.0, 0.8);
        let mid = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Mid);
        let low_on_mid = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Low);
        let high_on_mid = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::High);
        let mid_max = mid.raw.iter().copied().fold(0.0, f64::max);
        assert!(mid_max > 0.1);
        assert!(low_on_mid.raw.iter().copied().fold(0.0, f64::max) < mid_max * 0.05);
        assert!(high_on_mid.raw.iter().copied().fold(0.0, f64::max) < mid_max * 0.05);
        let band3 = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Band(3));
        assert!(band3.raw[0] > 0.1);
        let band0_on_mid = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Band(0));
        assert!(band0_on_mid.raw[0] < band3.raw[0] * 0.05);

        let high_tone = sine_tone(sample_rate, samples, 3072.0, 0.8);
        let high = analysis(&high_tone, sample_rate, fps, (0, frames as u64), Feature::High);
        let mid_on_high = analysis(&high_tone, sample_rate, fps, (0, frames as u64), Feature::Mid);
        let high_max = high.raw.iter().copied().fold(0.0, f64::max);
        assert!(high_max > 0.1);
        assert!(mid_on_high.raw.iter().copied().fold(0.0, f64::max) < high_max * 0.05);
        let band5 = analysis(&high_tone, sample_rate, fps, (0, frames as u64), Feature::Band(5));
        assert!(band5.raw[0] > 0.1);
        let band0_on_high = analysis(&high_tone, sample_rate, fps, (0, frames as u64), Feature::Band(0));
        assert!(band0_on_high.raw[0] < band5.raw[0] * 0.05);

        let rms = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Rms);
        let peak = analysis(&mid_tone, sample_rate, fps, (0, frames as u64), Feature::Peak);
        let expected_rms = 0.8 / 2.0_f64.sqrt();
        for &value in &rms.raw {
            assert!((value - expected_rms).abs() < 0.01, "rms {value}");
        }
        for &value in &peak.raw {
            assert!((value - 0.8).abs() < 0.01, "peak {value}");
        }

        let mut step = vec![0.0_f32; samples];
        step[4 * 512..].copy_from_slice(&mid_tone[4 * 512..]);
        let onset = analysis(&step, sample_rate, fps, (0, frames as u64), Feature::Onset);
        for &value in &onset.raw[0..4] {
            assert_eq!(value, 0.0);
        }
        assert!(onset.raw[4] > 0.1, "onset transition {}", onset.raw[4]);
        assert!(onset.raw[4] > onset.raw[5] * 1000.0, "onset tail {:?}", onset.raw);
        let (normalized, silent, scale) = normalize_feature(&onset.raw);
        assert!(!silent);
        assert!(scale > 0.0);
        assert_eq!(normalized[4], 1.0);

        let silence = vec![0.0_f32; samples];
        for feature in [
            Feature::Rms,
            Feature::Peak,
            Feature::Low,
            Feature::Mid,
            Feature::High,
            Feature::Band(0),
            Feature::Band(7),
            Feature::Onset,
        ] {
            let result = analysis(&silence, sample_rate, fps, (0, frames as u64), feature);
            assert!(result.raw.iter().all(|value| *value == 0.0), "{feature:?}");
            let (normalized, silent, scale) = normalize_feature(&result.raw);
            assert!(silent);
            assert_eq!(scale, 0.0);
            assert!(normalized.iter().all(|value| *value == 0.0));
        }

        let short = sine_tone(sample_rate, 100, 512.0, 0.8);
        let short_rms = analysis(&short, sample_rate, fps, (0, 4), Feature::Rms);
        assert!(short_rms.raw[0] > 0.0);
        assert_eq!(short_rms.raw[1], 0.0);
        assert_eq!(short_rms.raw[2], 0.0);
        assert_eq!(short_rms.raw[3], 0.0);
        let short_high = analysis(&short, sample_rate, fps, (0, 4), Feature::High);
        assert!(short_high.raw.iter().all(|value| value.is_finite()));
        assert_eq!(short_high.raw[2], 0.0);

        let noisy = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, 0.25, 0.1];
        for feature in [Feature::Rms, Feature::Peak, Feature::High, Feature::Onset] {
            let result = analysis(&noisy, sample_rate, fps, (0, 2), feature);
            assert!(result.raw.iter().all(|value| value.is_finite() && *value >= 0.0));
        }
    }

    #[test]
    fn windowed_feature_extraction_matches_full_buffer_for_trimmed_mono() {
        let sample_rate = 8192;
        let fps = FrameRate::new(16, 1).expect("fps");
        let frames = 16u64;
        let samples = frames as usize * 512;
        let tone = sine_tone(sample_rate, samples, 512.0, 0.8);
        let full = analysis(&tone, sample_rate, fps, (4, 12), Feature::Rms);
        let (offset, _) = frame_window(4, sample_rate, fps);
        let (last_start, last_len) = frame_window(11, sample_rate, fps);
        let offset = usize::try_from(offset).expect("offset");
        let end = usize::try_from(last_start + last_len).expect("end");
        let sliced = &tone[offset..end];
        for feature in [
            Feature::Rms,
            Feature::Peak,
            Feature::Low,
            Feature::Mid,
            Feature::High,
            Feature::Band(3),
            Feature::Onset,
        ] {
            let expected = analysis(&tone, sample_rate, fps, (4, 12), feature);
            let actual = extract_features_windowed(
                sliced,
                offset,
                tone.len(),
                sample_rate,
                fps,
                4,
                12,
                feature,
            )
            .expect("feature extraction");
            assert_eq!(actual.raw, expected.raw, "{feature:?}");
        }
        assert_eq!(full.raw.len(), 8);
    }

    #[test]
    fn normalization_smoothing_threshold_curves_and_mapping_are_exact() {
        let (normalized, silent, scale) = normalize_feature(&[0.0, 0.5, 1.0, 2.0]);
        assert!(!silent);
        assert_eq!(scale, 2.0);
        assert_eq!(normalized, vec![0.0, 0.25, 0.5, 1.0]);
        let (normalized, silent, scale) = normalize_feature(&[0.0, 1e-12]);
        assert!(silent);
        assert_eq!(scale, 0.0);
        assert_eq!(normalized, vec![0.0, 0.0]);

        assert_eq!(smooth_feature(&[0.0, 1.0, 1.0, 0.0], 0.0), vec![0.0, 1.0, 1.0, 0.0]);
        assert_eq!(
            smooth_feature(&[0.0, 1.0, 1.0, 0.0], 0.5),
            vec![0.0, 0.5, 0.75, 0.375]
        );
        assert_eq!(smooth_feature(&[0.5, 0.0, 0.0], 1.0), vec![0.5, 0.5, 0.5]);

        assert_eq!(threshold_gate(0.25, 0.0), 0.25);
        assert_eq!(threshold_gate(0.2, 0.25), 0.0);
        assert_eq!(threshold_gate(0.25, 0.25), 0.0);
        assert!((threshold_gate(0.5, 0.25) - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(threshold_gate(1.0, 0.25), 1.0);
        assert_eq!(threshold_gate(1.0, 1.0), 0.0);

        assert_eq!(Curve::Linear.apply(0.25), 0.25);
        assert_eq!(Curve::EaseIn.apply(0.5), 0.25);
        assert_eq!(Curve::EaseOut.apply(0.5), 0.75);
        let exponential = Curve::Exponential.apply(0.5);
        let expected = (2.5_f64.exp() - 1.0) / (5.0_f64.exp() - 1.0);
        assert!((exponential - expected).abs() < 1e-12);
        assert_eq!(Curve::Exponential.apply(0.0), 0.0);
        assert_eq!(Curve::Exponential.apply(1.0), 1.0);
        for curve in [Curve::Linear, Curve::EaseIn, Curve::EaseOut, Curve::Exponential] {
            assert_eq!(curve.apply(-1.0), 0.0);
            assert_eq!(curve.apply(2.0), 1.0);
            assert_eq!(curve.name(), Curve::parse(curve.name()).expect("curve parse").name());
        }

        let opacity = parse_target("opacity").expect("opacity");
        assert_eq!(map_scalar_value(&opacity, 0.5, 5.0, 5.0).expect("map"), 1.0);
        assert_eq!(map_scalar_value(&opacity, 0.5, -2.0, -2.0).expect("map"), 0.0);
        let scale = parse_target("scale-uniform").expect("scale");
        assert_eq!(scale.canonical, "scale");
        assert_eq!(map_scalar_value(&scale, 0.5, 1.0, 3.0).expect("map"), 2.0);

        let position_x = parse_target("transform.position.y").expect("position y");
        assert_eq!(position_x.canonical, "position.y");
        assert_eq!(position_x.path, PropertyPath::Position);
        let base = BaseTransform {
            position: Vec3::new(10.0, 20.0, 30.0),
            rotation: Vec3::new(1.0, 2.0, 3.0),
            scale: Vec3::new(4.0, 5.0, 6.0),
        };
        assert_eq!(
            key_value(&position_x, 7.0, &base),
            AnimValue::vec3(Vec3::new(10.0, 7.0, 30.0))
        );
        let rotation = parse_target("rotation").expect("rotation");
        assert_eq!(
            key_value(&rotation, 7.0, &base),
            AnimValue::vec3(Vec3::new(7.0, 7.0, 7.0))
        );
        let effect = parse_target("effect.2.radius").expect("effect");
        assert_eq!(effect.canonical, "effect.2.radius");
        assert_eq!(
            effect.path,
            PropertyPath::GenericScalar("effect.2.radius".to_owned())
        );
        assert!(parse_target("effect.x.radius").is_err());
        assert!(parse_target("bogus").is_err());
        assert_eq!(Feature::parse("band:0").expect("band").name(), "band:0");
        assert!(Feature::parse("band:8").is_err());
        assert_eq!(Feature::parse("RMS").expect("rms").name(), "rms");
        assert!(Feature::parse("tempo").is_err());

        let corner = parse_target("corner_radius").expect("corner");
        assert!(validate_endpoints(&corner, -1.0, 2.0).is_err());
        assert!(validate_endpoints(&corner, 0.0, 2.0).is_ok());
        let font = parse_target("style.font_size").expect("font");
        assert!(validate_endpoints(&font, 0.001, 20.0).is_err());
        assert!(validate_endpoints(&font, 0.01, 4096.0).is_ok());
    }

    #[test]
    fn frame_range_parser_and_bounds_are_typed() {
        assert_eq!(parse_frame_range_arg("0:10").expect("range"), (0, 10));
        assert_eq!(parse_frame_range_arg(" 5:12 ").expect("range"), (5, 12));
        for invalid in ["5:5", "10:5", "a:b", "0", "0:100001", "99999999:100000001"] {
            let error = parse_frame_range_arg(invalid).expect_err(invalid);
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{invalid}");
        }
        assert!(validate_frame_range(0, MAX_ANALYSIS_FRAMES).is_ok());
        assert!(validate_frame_range(0, MAX_ANALYSIS_FRAMES + 1).is_err());
    }
}
