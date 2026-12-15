//! Deterministic evaluation of imported glTF animation channels.
//!
//! The importer stores keyframe times and output values verbatim. This module
//! samples translation, rotation, scale, and morph-weight channels at an exact
//! rational time, or at a frame index through a rational frame rate, and writes
//! the sampled local transforms into a new [`Scene3D`].
//!
//! # Evaluation rules
//!
//! - `STEP` holds the value of the preceding keyframe.
//! - `LINEAR` interpolates translation and scale component-wise. Rotations use
//!   shortest-arc spherical interpolation, falling back to normalized linear
//!   interpolation for nearly identical keys.
//! - `CUBICSPLINE` evaluates the glTF Hermite form with the stored
//!   `in-tangent, value, out-tangent` triplets. Quaternion results are
//!   normalized after component-wise evaluation.
//! - Times before the first keyframe and after the last keyframe hold the first
//!   or last value. Looping is an explicit property of [`AnimationPlayback`],
//!   never implicit.
//!
//! Sampling never reads the wall clock. Transforms are updated on a clone, so
//! the input scene is never mutated.

use std::fmt;

use ninocut_core::{FrameIndex, FrameRate, Time, Vec3};
use serde::Serialize;

use crate::math::{LocalTransform, Quat, Trs};
use crate::model::{
    Animation, AnimationInterpolation, AnimationOutput, AnimationProperty, AnimationSampler,
    Scene3D,
};

/// Stable failure class for animation evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationErrorCode {
    /// The animation index is outside the scene's animation table.
    AnimationOutOfRange,
    /// A channel targets a node that does not exist.
    NodeOutOfRange,
    /// A channel references a sampler that does not exist.
    SamplerOutOfRange,
    /// A channel property and its sampler output type disagree.
    InvalidOutput,
    /// Keyframe times or output counts are unusable.
    InvalidSampler,
    /// An animated node cannot be expressed as translation/rotation/scale.
    InvalidTarget,
    /// The requested time is not a finite number of seconds.
    InvalidTime,
}

impl AnimationErrorCode {
    /// Machine-readable name used in reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AnimationOutOfRange => "animation_out_of_range",
            Self::NodeOutOfRange => "node_out_of_range",
            Self::SamplerOutOfRange => "sampler_out_of_range",
            Self::InvalidOutput => "invalid_output",
            Self::InvalidSampler => "invalid_sampler",
            Self::InvalidTarget => "invalid_target",
            Self::InvalidTime => "invalid_time",
        }
    }
}

/// A typed, machine-readable animation failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnimationError {
    pub code: AnimationErrorCode,
    pub message: String,
}

impl AnimationError {
    #[must_use]
    pub fn new(code: AnimationErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Stable error class.
    #[must_use]
    pub const fn code(&self) -> AnimationErrorCode {
        self.code
    }
}

impl fmt::Display for AnimationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for AnimationError {}

/// One animation evaluation request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationPlayback {
    /// Index into [`Scene3D::animations`].
    pub animation: usize,
    /// Exact rational time on the animation timeline.
    pub time: Time,
    /// Wrap the time into the animation duration. Disabled by default.
    pub looping: bool,
}

impl AnimationPlayback {
    /// Sample `animation` at an exact rational time without looping.
    #[must_use]
    pub const fn new(animation: usize, time: Time) -> Self {
        Self {
            animation,
            time,
            looping: false,
        }
    }

    /// Sample `animation` at a frame index of `rate`.
    #[must_use]
    pub fn from_frame(animation: usize, frame: FrameIndex, rate: FrameRate) -> Self {
        Self::new(animation, Time::from_frames(frame, rate))
    }

    /// Enable or disable timeline looping.
    #[must_use]
    pub const fn with_looping(mut self, looping: bool) -> Self {
        self.looping = looping;
        self
    }
}

/// Latest keyframe time of an animation, in seconds.
///
/// Returns an error when a sampler has no keyframes, non-increasing keyframe
/// times, or an output count that does not match its interpolation.
pub fn animation_duration(animation: &Animation) -> Result<f64, AnimationError> {
    validate_animation(animation)?;
    let mut duration = 0.0f64;
    for sampler in &animation.samplers {
        if let Some(last) = sampler.input.last() {
            duration = duration.max(*last);
        }
    }
    Ok(duration)
}

/// Apply one animation to a copy of the scene at an exact rational time.
pub fn apply_animation(
    scene: &Scene3D,
    animation: usize,
    time: Time,
) -> Result<Scene3D, AnimationError> {
    apply_playback(scene, &AnimationPlayback::new(animation, time))
}

/// Apply a playback request to a copy of the scene.
///
/// Node local transforms become TRS values, and morph-weight channels update
/// [`crate::model::Node::weights`]. Morph target geometry is not imported, so
/// the sampled weights are data for later evaluation only.
pub fn apply_playback(
    scene: &Scene3D,
    playback: &AnimationPlayback,
) -> Result<Scene3D, AnimationError> {
    let animation = scene.animations.get(playback.animation).ok_or_else(|| {
        AnimationError::new(
            AnimationErrorCode::AnimationOutOfRange,
            format!(
                "animation {} is out of range; the scene has {} animations",
                playback.animation,
                scene.animations.len()
            ),
        )
    })?;
    let duration = animation_duration(animation)?;
    let mut seconds = playback.time.as_seconds();
    if !seconds.is_finite() {
        return Err(AnimationError::new(
            AnimationErrorCode::InvalidTime,
            format!(
                "animation time {} is not a finite number of seconds",
                playback.time
            ),
        ));
    }
    if playback.looping && duration > 0.0 {
        seconds = seconds.rem_euclid(duration);
    }

    let mut transforms: Vec<Option<Trs>> = vec![None; scene.nodes.len()];
    let mut weights: Vec<Option<Vec<f32>>> = vec![None; scene.nodes.len()];

    for (channel_index, channel) in animation.channels.iter().enumerate() {
        let node = scene.nodes.get(channel.node).ok_or_else(|| {
            AnimationError::new(
                AnimationErrorCode::NodeOutOfRange,
                format!(
                    "animation channel {channel_index} targets node {} but the scene has {} nodes",
                    channel.node,
                    scene.nodes.len()
                ),
            )
        })?;
        let sampler = animation.samplers.get(channel.sampler).ok_or_else(|| {
            AnimationError::new(
                AnimationErrorCode::SamplerOutOfRange,
                format!(
                    "animation channel {channel_index} references sampler {} but the animation has {} samplers",
                    channel.sampler,
                    animation.samplers.len()
                ),
            )
        })?;

        let transform = if matches!(
            channel.property,
            AnimationProperty::Translation | AnimationProperty::Rotation | AnimationProperty::Scale
        ) {
            if transforms[channel.node].is_none() {
                let base = node.local_transform.to_trs().ok_or_else(|| {
                    AnimationError::new(
                        AnimationErrorCode::InvalidTarget,
                        format!(
                            "node {} has a matrix transform that cannot be decomposed into translation/rotation/scale",
                            channel.node
                        ),
                    )
                })?;
                transforms[channel.node] = Some(base);
            }
            transforms[channel.node].as_mut()
        } else {
            None
        };

        match (channel.property, &sampler.output) {
            (AnimationProperty::Translation, AnimationOutput::Translations { values }) => {
                let sampled = sample_vec3(sampler, values, seconds, channel_index)?;
                if let Some(transform) = transform {
                    transform.translation = sampled;
                }
            }
            (AnimationProperty::Rotation, AnimationOutput::Rotations { values }) => {
                let sampled = sample_quat(sampler, values, seconds, channel_index)?;
                if let Some(transform) = transform {
                    transform.rotation = sampled;
                }
            }
            (AnimationProperty::Scale, AnimationOutput::Scales { values }) => {
                let sampled = sample_vec3(sampler, values, seconds, channel_index)?;
                if let Some(transform) = transform {
                    transform.scale = sampled;
                }
            }
            (
                AnimationProperty::Weights,
                AnimationOutput::Weights {
                    values,
                    values_per_keyframe,
                },
            ) => {
                weights[channel.node] = Some(sample_weights(
                    sampler,
                    values,
                    *values_per_keyframe,
                    seconds,
                    channel_index,
                )?);
            }
            _ => {
                return Err(AnimationError::new(
                    AnimationErrorCode::InvalidOutput,
                    format!(
                        "animation channel {channel_index} animates {:?} but its sampler output is {}",
                        channel.property,
                        output_kind(&sampler.output)
                    ),
                ));
            }
        }
    }

    let mut animated = scene.clone();
    for (index, transform) in transforms.into_iter().enumerate() {
        if let Some(transform) = transform {
            animated.nodes[index].local_transform = LocalTransform::Trs(transform);
        }
    }
    for (index, sampled) in weights.into_iter().enumerate() {
        if let Some(sampled) = sampled {
            animated.nodes[index].weights = Some(sampled);
        }
    }
    Ok(animated)
}

fn output_kind(output: &AnimationOutput) -> &'static str {
    match output {
        AnimationOutput::Translations { .. } => "translations",
        AnimationOutput::Rotations { .. } => "rotations",
        AnimationOutput::Scales { .. } => "scales",
        AnimationOutput::Weights { .. } => "weights",
    }
}

fn validate_animation(animation: &Animation) -> Result<(), AnimationError> {
    for (index, sampler) in animation.samplers.iter().enumerate() {
        if sampler.input.is_empty() {
            return Err(AnimationError::new(
                AnimationErrorCode::InvalidSampler,
                format!("animation sampler {index} has no keyframe times"),
            ));
        }
        let mut previous = f64::NEG_INFINITY;
        for time in &sampler.input {
            if !time.is_finite() || *time <= previous {
                return Err(AnimationError::new(
                    AnimationErrorCode::InvalidSampler,
                    format!(
                        "animation sampler {index} keyframe times must be finite and strictly increasing"
                    ),
                ));
            }
            previous = *time;
        }

        let expected = match &sampler.output {
            AnimationOutput::Weights {
                values_per_keyframe,
                ..
            } => {
                let per_keyframe = *values_per_keyframe;
                if per_keyframe == 0 {
                    return Err(AnimationError::new(
                        AnimationErrorCode::InvalidSampler,
                        format!("animation sampler {index} has zero weight values per keyframe"),
                    ));
                }
                if sampler.interpolation == AnimationInterpolation::CubicSpline
                    && per_keyframe % 3 != 0
                {
                    return Err(AnimationError::new(
                        AnimationErrorCode::InvalidSampler,
                        format!(
                            "animation sampler {index} has {per_keyframe} cubic weight values per keyframe, which is not a multiple of 3"
                        ),
                    ));
                }
                sampler.input.len().saturating_mul(per_keyframe)
            }
            _ => {
                let per_keyframe = if sampler.interpolation == AnimationInterpolation::CubicSpline {
                    3
                } else {
                    1
                };
                sampler.input.len().saturating_mul(per_keyframe)
            }
        };
        if sampler.output.value_count() != expected {
            return Err(AnimationError::new(
                AnimationErrorCode::InvalidSampler,
                format!(
                    "animation sampler {index} has {} output values but {expected} are required for {:?} interpolation",
                    sampler.output.value_count(),
                    sampler.interpolation
                ),
            ));
        }
    }
    Ok(())
}

/// Keyframe segment start, end, and interpolation factor.
fn segment(times: &[f64], seconds: f64) -> (usize, usize, f32) {
    let last = times.len().saturating_sub(1);
    if last == 0 || seconds <= times[0] {
        return (0, 0, 0.0);
    }
    if seconds >= times[last] {
        return (last, last, 0.0);
    }
    let end = times.partition_point(|time| *time <= seconds);
    let start = end.saturating_sub(1);
    let span = times[end] - times[start];
    let factor = if span.is_finite() && span > 0.0 {
        ((seconds - times[start]) / span).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    (start, end, factor)
}

fn cubic(
    value_start: f32,
    tangent_start: f32,
    value_end: f32,
    tangent_end: f32,
    factor: f32,
    span: f32,
) -> f32 {
    let t = factor.clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    h00 * value_start + h10 * span * tangent_start + h01 * value_end + h11 * span * tangent_end
}

fn span_seconds(sampler: &AnimationSampler, start: usize, end: usize) -> f32 {
    let span = sampler.input[end] - sampler.input[start];
    if span.is_finite() && span > 0.0 {
        span as f32
    } else {
        0.0
    }
}

fn lerp_vec3(a: Vec3, b: Vec3, factor: f32) -> Vec3 {
    Vec3::new(
        a.x + (b.x - a.x) * factor,
        a.y + (b.y - a.y) * factor,
        a.z + (b.z - a.z) * factor,
    )
}

fn sample_vec3(
    sampler: &AnimationSampler,
    values: &[Vec3],
    seconds: f64,
    channel: usize,
) -> Result<Vec3, AnimationError> {
    let (start, end, factor) = segment(&sampler.input, seconds);
    match sampler.interpolation {
        AnimationInterpolation::Step => get_vec3(values, start, channel),
        AnimationInterpolation::Linear => {
            let a = get_vec3(values, start, channel)?;
            let b = get_vec3(values, end, channel)?;
            Ok(lerp_vec3(a, b, factor))
        }
        AnimationInterpolation::CubicSpline => {
            let i0 = start.saturating_mul(3);
            let i1 = end.saturating_mul(3);
            let v0 = get_vec3(values, i0 + 1, channel)?;
            let out0 = get_vec3(values, i0 + 2, channel)?;
            let in1 = get_vec3(values, i1, channel)?;
            let v1 = get_vec3(values, i1 + 1, channel)?;
            let span = span_seconds(sampler, start, end);
            Ok(Vec3::new(
                cubic(v0.x, out0.x, v1.x, in1.x, factor, span),
                cubic(v0.y, out0.y, v1.y, in1.y, factor, span),
                cubic(v0.z, out0.z, v1.z, in1.z, factor, span),
            ))
        }
    }
}

fn sample_quat(
    sampler: &AnimationSampler,
    values: &[Quat],
    seconds: f64,
    channel: usize,
) -> Result<Quat, AnimationError> {
    let (start, end, factor) = segment(&sampler.input, seconds);
    match sampler.interpolation {
        AnimationInterpolation::Step => get_quat(values, start, channel).map(Quat::normalized),
        AnimationInterpolation::Linear => {
            let a = get_quat(values, start, channel)?;
            let b = get_quat(values, end, channel)?;
            Ok(a.slerp(b, factor))
        }
        AnimationInterpolation::CubicSpline => {
            let i0 = start.saturating_mul(3);
            let i1 = end.saturating_mul(3);
            let v0 = get_quat(values, i0 + 1, channel)?;
            let out0 = get_quat(values, i0 + 2, channel)?;
            let in1 = get_quat(values, i1, channel)?;
            let v1 = get_quat(values, i1 + 1, channel)?;
            let span = span_seconds(sampler, start, end);
            Ok(Quat::new(
                cubic(v0.x, out0.x, v1.x, in1.x, factor, span),
                cubic(v0.y, out0.y, v1.y, in1.y, factor, span),
                cubic(v0.z, out0.z, v1.z, in1.z, factor, span),
                cubic(v0.w, out0.w, v1.w, in1.w, factor, span),
            )
            .normalized())
        }
    }
}

fn sample_weights(
    sampler: &AnimationSampler,
    values: &[f32],
    values_per_keyframe: usize,
    seconds: f64,
    channel: usize,
) -> Result<Vec<f32>, AnimationError> {
    let (start, end, factor) = segment(&sampler.input, seconds);
    match sampler.interpolation {
        AnimationInterpolation::Step => {
            read_weights(values, start, values_per_keyframe, 0, values_per_keyframe, channel)
        }
        AnimationInterpolation::Linear => {
            let a = read_weights(values, start, values_per_keyframe, 0, values_per_keyframe, channel)?;
            let b = read_weights(values, end, values_per_keyframe, 0, values_per_keyframe, channel)?;
            Ok(a.iter()
                .copied()
                .zip(b.iter().copied())
                .map(|(start, end)| start + (end - start) * factor)
                .collect())
        }
        AnimationInterpolation::CubicSpline => {
            if values_per_keyframe % 3 != 0 {
                return Err(AnimationError::new(
                    AnimationErrorCode::InvalidSampler,
                    format!(
                        "animation channel {channel} has cubic weights that are not a multiple of 3"
                    ),
                ));
            }
            let morphs = values_per_keyframe / 3;
            let mut output = Vec::with_capacity(morphs);
            let span = span_seconds(sampler, start, end);
            for morph in 0..morphs {
                // Triplet layout per keyframe: in-tangent, value, out-tangent.
                let v0 = weight_at(values, start, values_per_keyframe, morphs + morph, channel)?;
                let out0 = weight_at(
                    values,
                    start,
                    values_per_keyframe,
                    2 * morphs + morph,
                    channel,
                )?;
                let in1 = weight_at(values, end, values_per_keyframe, morph, channel)?;
                let v1 = weight_at(values, end, values_per_keyframe, morphs + morph, channel)?;
                output.push(cubic(v0, out0, v1, in1, factor, span));
            }
            Ok(output)
        }
    }
}

fn read_weights(
    values: &[f32],
    keyframe: usize,
    values_per_keyframe: usize,
    triplet_offset: usize,
    morphs: usize,
    channel: usize,
) -> Result<Vec<f32>, AnimationError> {
    let mut output = Vec::with_capacity(morphs);
    for morph in 0..morphs {
        output.push(weight_at(
            values,
            keyframe,
            values_per_keyframe,
            triplet_offset + morph,
            channel,
        )?);
    }
    Ok(output)
}

fn weight_at(
    values: &[f32],
    keyframe: usize,
    values_per_keyframe: usize,
    offset: usize,
    channel: usize,
) -> Result<f32, AnimationError> {
    let index = keyframe
        .saturating_mul(values_per_keyframe)
        .saturating_add(offset);
    values.get(index).copied().ok_or_else(|| {
        AnimationError::new(
            AnimationErrorCode::InvalidSampler,
            format!(
                "animation channel {channel} reads weight value {index} but the sampler has {}",
                values.len()
            ),
        )
    })
}

fn get_vec3(values: &[Vec3], index: usize, channel: usize) -> Result<Vec3, AnimationError> {
    values.get(index).copied().ok_or_else(|| {
        AnimationError::new(
            AnimationErrorCode::InvalidSampler,
            format!(
                "animation channel {channel} reads keyframe {index} but the sampler has {}",
                values.len()
            ),
        )
    })
}

fn get_quat(values: &[Quat], index: usize, channel: usize) -> Result<Quat, AnimationError> {
    values.get(index).copied().ok_or_else(|| {
        AnimationError::new(
            AnimationErrorCode::InvalidSampler,
            format!(
                "animation channel {channel} reads keyframe {index} but the sampler has {}",
                values.len()
            ),
        )
    })
}