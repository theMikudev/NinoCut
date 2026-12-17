//! Deterministic audio analysis, loudness normalization, and synthesis tools.
//!
//! All processing is pure Rust and deterministic: no wall-clock time, no
//! ambient randomness, and no external dependencies. Non-finite input samples
//! are treated as digital silence so malformed buffers cannot poison metrics,
//! gains, or synthesized output.

use std::collections::VecDeque;
use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};

use crate::timeline::TimelineAudioBuffer;
use crate::{EngineError, EngineResult};

/// Lower bound reported for peak and RMS dBFS values.
///
/// Silence is reported as exactly this value so JSON output never contains
/// non-finite numbers such as negative infinity.
pub const ANALYSIS_DBFS_FLOOR: f32 = -120.0;

/// Minimum supported synthesis sample rate.
pub const MIN_SYNTH_SAMPLE_RATE: u32 = 8_000;
/// Maximum supported synthesis sample rate.
pub const MAX_SYNTH_SAMPLE_RATE: u32 = 192_000;
/// Default synthesis sample rate (48 kHz).
pub const SYNTH_DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Hard cap on synthesized frames (30 seconds at 192 kHz).
pub const MAX_SYNTH_FRAMES: usize = 30 * MAX_SYNTH_SAMPLE_RATE as usize;

const MIN_SYNTH_DURATION_SECONDS: f32 = 0.01;
const MAX_SYNTH_DURATION_SECONDS: f32 = 30.0;

/// Summary of an audio buffer.
///
/// Definitions:
/// - `frames` is the number of whole interleaved frames.
/// - `peak_dbfs` and `rms_dbfs` use 20 * log10 of the linear peak/RMS with a
///   floor of -120 dBFS for silence; they never return NaN or infinity.
/// - `clipped_samples` counts individual interleaved output samples whose
///   finite value has an absolute value of at least 1.0 (abs >= 1.0).
///   Non-finite samples are treated as 0 and never counted as clipped.
/// - `integrated_lufs` is the ITU-R BS.1770-style gated loudness using
///   K-weighting, 400 ms blocks with 75% overlap, an absolute gate at
///   -70 LUFS, and a relative gate 10 LU below the absolute-gated mean.
///   Mono and stereo channels both use weight 1.0. It is None when the buffer
///   is shorter than one 400 ms block or all blocks fall below the absolute
///   gate (silence).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioAnalysis {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub duration_seconds: f64,
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    pub integrated_lufs: Option<f32>,
    pub clipped_samples: usize,
    pub clipping: bool,
}

/// Result of deterministic LUFS-targeted gain normalization.
///
/// `target_reached` is true when the post-normalization integrated loudness is
/// Some and within 0.1 LU of the requested target. `peak_limiting_applied` is
/// true when the target gain was capped to keep the peak at or below the peak
/// ceiling (or when the final ceiling clamp was needed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizeReport {
    pub integrated_lufs_before: Option<f32>,
    pub integrated_lufs_after: Option<f32>,
    pub applied_gain_db: f32,
    pub peak_dbfs_before: f32,
    pub peak_dbfs_after: f32,
    pub peak_limiting_applied: bool,
    pub target_reached: bool,
}

/// True-peak look-ahead limiter configuration for dynamic mastering.
///
/// \`ceiling_dbfs\` is the maximum allowed output peak (-20..=0 dBFS),
/// \`lookahead_ms\` the look-ahead window (0..=50 ms), \`release_ms\` the
/// exponential release time (0.1..=2000 ms), and \`oversample\` must be 4
/// (4x Catmull-Rom true-peak estimation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TruePeakLimiterConfig {
    pub ceiling_dbfs: f32,
    pub lookahead_ms: f32,
    pub release_ms: f32,
    pub oversample: u32,
}

impl Default for TruePeakLimiterConfig {
    fn default() -> Self {
        Self {
            ceiling_dbfs: -1.0,
            lookahead_ms: 5.0,
            release_ms: 80.0,
            oversample: 4,
        }
    }
}

/// Per-band compressor parameters (threshold/ratio, attack/release, makeup).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompressorBandConfig {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Default for CompressorBandConfig {
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 2.5,
            attack_ms: 10.0,
            release_ms: 150.0,
            makeup_db: 0.0,
        }
    }
}

/// Three-band compressor configuration.
///
/// \`bands\` are ordered low, mid, high. Crossovers are 2nd-order Butterworth
/// biquads (Q = 1/sqrt(2), RBJ coefficients) applied as a tree: low =
/// LP(low_crossover), mid = LP(high_crossover) of HP(low_crossover), high =
/// HP(high_crossover) of HP(low_crossover).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MultibandCompressorConfig {
    pub enabled: bool,
    pub low_crossover_hz: f32,
    pub high_crossover_hz: f32,
    pub bands: [CompressorBandConfig; 3],
}

impl Default for MultibandCompressorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            low_crossover_hz: 200.0,
            high_crossover_hz: 2000.0,
            bands: [CompressorBandConfig::default(); 3],
        }
    }
}

/// Dynamic mastering configuration.
///
/// Processing order is: sanitize non-finite input to 0, multiband compressor
/// (when enabled), \`output_gain_db\`, optional target-LUFS gain, then the
/// true-peak look-ahead limiter with final 4x true-peak trim and safety clamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MasteringConfig {
    pub true_peak_limiter: TruePeakLimiterConfig,
    pub multiband_compressor: MultibandCompressorConfig,
    pub target_lufs: Option<f32>,
    pub output_gain_db: f32,
}

impl Default for MasteringConfig {
    fn default() -> Self {
        Self {
            true_peak_limiter: TruePeakLimiterConfig::default(),
            multiband_compressor: MultibandCompressorConfig::default(),
            target_lufs: None,
            output_gain_db: 0.0,
        }
    }
}

/// Machine-readable report from dynamic mastering.
///
/// Gain-reduction values are positive decibels of reduction. \`clipped_samples\`
/// counts samples clamped by the final safety clamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MasteringReport {
    pub lufs_before: Option<f32>,
    pub lufs_after: Option<f32>,
    pub peak_dbfs_before: f32,
    pub peak_dbfs_after: f32,
    pub max_gain_reduction_db: f32,
    pub average_gain_reduction_db: f32,
    pub limiter_max_reduction_db: f32,
    pub target_reached: bool,
    pub clipped_samples: usize,
    pub config: Option<MasteringConfig>,
}

/// Periodic waveform for the deterministic synthesizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Waveform {
    Sine,
    Square,
    Saw,
    Triangle,
    Noise,
}

/// Built-in deterministic sound-effect presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SfxPreset {
    Kick,
    Snare,
    HiHat,
    Riser,
    Impact,
}

/// Sound source for `SynthSpec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SynthSource {
    Waveform(Waveform),
    Preset(SfxPreset),
}

/// Deterministic synthesizer specification.
///
/// Waveform sources use `frequency_hz` and optional `end_frequency_hz` (linear
/// frequency interpolation over the duration, phase-integrated), the ADSR
/// envelope, `seed` for Noise, and `pan`. `Noise` ignores frequency fields.
///
/// Preset sources define their own internal pitch curves and envelopes and use
/// `duration_seconds`, `amplitude`, `pan`, and `seed`; they ignore
/// `frequency_hz`, `end_frequency_hz`, and the ADSR fields.
///
/// Pan uses the timeline mixer's linear balance: pan 0 is centered, -1 is full
/// left, +1 is full right.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SynthSpec {
    pub source: SynthSource,
    pub duration_seconds: f32,
    pub frequency_hz: f32,
    pub end_frequency_hz: Option<f32>,
    pub amplitude: f32,
    pub attack_seconds: f32,
    pub decay_seconds: f32,
    pub sustain_level: f32,
    pub release_seconds: f32,
    pub seed: u64,
    pub pan: f32,
    pub sample_rate: u32,
}

impl Default for SynthSpec {
    fn default() -> Self {
        Self {
            source: SynthSource::Waveform(Waveform::Sine),
            duration_seconds: 1.0,
            frequency_hz: 440.0,
            end_frequency_hz: None,
            amplitude: 0.8,
            attack_seconds: 0.01,
            decay_seconds: 0.1,
            sustain_level: 0.7,
            release_seconds: 0.1,
            seed: 0,
            pan: 0.0,
            sample_rate: SYNTH_DEFAULT_SAMPLE_RATE,
        }
    }
}

fn validate_buffer(
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
    context: &str,
) -> EngineResult<usize> {
    if channels == 0 || channels > 2 {
        return Err(EngineError::invalid(format!(
            "{context}: channels must be 1 or 2, got {channels}"
        )));
    }
    if sample_rate == 0 {
        return Err(EngineError::invalid(format!(
            "{context}: sample_rate must be positive"
        )));
    }
    let channel_count = usize::from(channels);
    if samples.len() % channel_count != 0 {
        return Err(EngineError::invalid(format!(
            "{context}: sample count {} is not a whole number of {channel_count}-channel frames",
            samples.len()
        )));
    }
    Ok(samples.len() / channel_count)
}

fn finite_sample(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

fn linear_to_dbfs(value: f64) -> f32 {
    let floor = 10f64.powf(f64::from(ANALYSIS_DBFS_FLOOR) / 20.0);
    if !value.is_finite() || value <= floor {
        ANALYSIS_DBFS_FLOOR
    } else {
        (20.0 * value.log10()) as f32
    }
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    fn is_finite(self) -> bool {
        self.b0.is_finite()
            && self.b1.is_finite()
            && self.b2.is_finite()
            && self.a1.is_finite()
            && self.a2.is_finite()
    }

    // Transposed direct form II with a0 normalized to 1.
    fn process(self, input: f64, state: &mut (f64, f64)) -> f64 {
        let output = self.b0 * input + state.0;
        let next_z1 = self.b1 * input - self.a1 * output + state.1;
        let next_z2 = self.b2 * input - self.a2 * output;
        if output.is_finite() && next_z1.is_finite() && next_z2.is_finite() {
            state.0 = next_z1;
            state.1 = next_z2;
            output
        } else {
            *state = (0.0, 0.0);
            0.0
        }
    }
}

/// Derive BS.1770 K-weighting biquads (high-shelf pre-filter followed by the
/// RLB high-pass) for an arbitrary sample rate. At 48 kHz these match the
/// standard tabulated coefficients.
fn k_weighting_filters(sample_rate: u32) -> Option<[Biquad; 2]> {
    if sample_rate == 0 {
        return None;
    }
    let fs = f64::from(sample_rate);
    if !fs.is_finite() || fs <= 0.0 {
        return None;
    }

    // Stage 1: high-shelf pre-filter (analog prototype as in BS.1770/libebur128).
    let shelf_f0 = 1681.974450955533;
    let shelf_gain_db = 3.999843853973347;
    let shelf_q = 0.7071752369554196;
    let k = (std::f64::consts::PI * shelf_f0 / fs).tan();
    let vh = 10f64.powf(shelf_gain_db / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / shelf_q + k * k;
    if !a0.is_finite() || a0 <= 0.0 {
        return None;
    }
    let shelf = Biquad {
        b0: (vh + vb * k / shelf_q + k * k) / a0,
        b1: 2.0 * (k * k - vh) / a0,
        b2: (vh - vb * k / shelf_q + k * k) / a0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / shelf_q + k * k) / a0,
    };

    // Stage 2: RLB high-pass.
    let rlb_f0 = 38.13547087602444;
    let rlb_q = 0.5003270373238773;
    let k = (std::f64::consts::PI * rlb_f0 / fs).tan();
    let a0 = 1.0 + k / rlb_q + k * k;
    if !a0.is_finite() || a0 <= 0.0 {
        return None;
    }
    let high_pass = Biquad {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / rlb_q + k * k) / a0,
    };

    if shelf.is_finite() && high_pass.is_finite() {
        Some([shelf, high_pass])
    } else {
        None
    }
}

fn block_loudness(energy: f64) -> f64 {
    if energy > 0.0 && energy.is_finite() {
        -0.691 + 10.0 * energy.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn integrated_loudness(samples: &[f32], sample_rate: u32, channels: u16) -> Option<f32> {
    let channel_count = usize::from(channels);
    if channel_count == 0 || channel_count > 2 || samples.len() % channel_count != 0 {
        return None;
    }
    let frame_count = samples.len() / channel_count;
    let filters = k_weighting_filters(sample_rate)?;
    let block_frames = ((f64::from(sample_rate) * 0.4).round() as usize).max(1);
    let hop_frames = ((f64::from(sample_rate) * 0.1).round() as usize).max(1);
    if frame_count < block_frames {
        return None;
    }

    let mut filtered = vec![vec![0.0f64; frame_count]; channel_count];
    for (channel, channel_samples) in filtered.iter_mut().enumerate() {
        let mut states = [(0.0f64, 0.0f64); 2];
        for (frame, output) in channel_samples.iter_mut().enumerate() {
            let input = f64::from(finite_sample(samples[frame * channel_count + channel]));
            let mut value = input;
            for (filter, state) in filters.iter().zip(states.iter_mut()) {
                value = filter.process(value, state);
            }
            *output = if value.is_finite() { value } else { 0.0 };
        }
    }

    let mut block_energies = Vec::new();
    let mut start = 0usize;
    while start + block_frames <= frame_count {
        let mut energy = 0.0f64;
        for channel in &filtered {
            let mut sum = 0.0f64;
            for value in &channel[start..start + block_frames] {
                sum += value * value;
            }
            // Mono and stereo channels both have weight 1.0.
            energy += sum / block_frames as f64;
        }
        block_energies.push(if energy.is_finite() && energy > 0.0 {
            energy
        } else {
            0.0
        });
        start += hop_frames;
    }
    if block_energies.is_empty() {
        return None;
    }

    // Absolute gate at -70 LUFS.
    let absolute_threshold = -70.0;
    let above_absolute: Vec<f64> = block_energies
        .iter()
        .copied()
        .filter(|energy| block_loudness(*energy) > absolute_threshold)
        .collect();
    if above_absolute.is_empty() {
        return None;
    }

    // Relative gate at 10 LU below the absolute-gated mean loudness.
    let mean_absolute = above_absolute.iter().sum::<f64>() / above_absolute.len() as f64;
    let relative_threshold = block_loudness(mean_absolute) - 10.0;
    let gated: Vec<f64> = above_absolute
        .iter()
        .copied()
        .filter(|energy| block_loudness(*energy) > relative_threshold)
        .collect();
    if gated.is_empty() {
        return None;
    }
    let mean_gated = gated.iter().sum::<f64>() / gated.len() as f64;
    let loudness = block_loudness(mean_gated);
    if loudness.is_finite() {
        Some(loudness as f32)
    } else {
        None
    }
}

/// Analyze interleaved mono or stereo f32 samples.
///
/// Non-finite samples are treated as 0.0 for every metric. Empty buffers are
/// valid and report zero frames, a 0 second duration, floor dBFS values, no
/// integrated loudness, and no clipping.
pub fn analyze_audio(
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
) -> EngineResult<AudioAnalysis> {
    let frames = validate_buffer(samples, sample_rate, channels, "audio analysis")?;
    let mut peak = 0.0f64;
    let mut sum_squares = 0.0f64;
    let mut clipped_samples = 0usize;
    for &raw in samples {
        if raw.is_finite() && raw.abs() >= 1.0 {
            clipped_samples += 1;
        }
        let sample = f64::from(finite_sample(raw));
        let absolute = sample.abs();
        peak = peak.max(absolute);
        sum_squares += sample * sample;
    }
    let rms = if samples.is_empty() {
        0.0
    } else {
        (sum_squares / samples.len() as f64).sqrt()
    };
    let integrated_lufs = integrated_loudness(samples, sample_rate, channels);
    Ok(AudioAnalysis {
        sample_rate,
        channels,
        frames,
        duration_seconds: frames as f64 / f64::from(sample_rate),
        peak_dbfs: linear_to_dbfs(peak),
        rms_dbfs: linear_to_dbfs(rms),
        integrated_lufs,
        clipped_samples,
        clipping: clipped_samples > 0,
    })
}

/// Normalize interleaved mono or stereo f32 samples toward `target_lufs`.
///
/// Validation: channels must be 1 or 2, sample_rate must be positive, buffers
/// must contain whole frames, target_lufs must be finite in -70..=-5 LUFS, and
/// peak_ceiling_dbfs must be finite in -20..=0 dBFS.
///
/// Non-finite input samples are replaced with 0.0. The gain needed to reach
/// `target_lufs` is capped so that the peak stays at or below the linear
/// ceiling 10^(peak_ceiling_dbfs/20), then every sample is multiplied by the
/// gain and clamped to that ceiling. Silent or too-short input (no integrated
/// loudness) is left unchanged with 0 dB gain and no NaN values.
pub fn normalize_to_lufs(
    samples: &mut [f32],
    sample_rate: u32,
    channels: u16,
    target_lufs: f32,
    peak_ceiling_dbfs: f32,
) -> EngineResult<NormalizeReport> {
    validate_buffer(samples, sample_rate, channels, "audio normalization")?;
    if !target_lufs.is_finite() || target_lufs < -70.0 || target_lufs > -5.0 {
        return Err(EngineError::invalid(
            "target_lufs must be finite and within -70..=-5 LUFS",
        ));
    }
    if !peak_ceiling_dbfs.is_finite() || peak_ceiling_dbfs < -20.0 || peak_ceiling_dbfs > 0.0 {
        return Err(EngineError::invalid(
            "peak_ceiling_dbfs must be finite and within -20..=0 dBFS",
        ));
    }

    for sample in samples.iter_mut() {
        *sample = finite_sample(*sample);
    }

    let before = analyze_audio(samples, sample_rate, channels)?;
    let ceiling_linear = 10f64.powf(f64::from(peak_ceiling_dbfs) / 20.0);
    let Some(before_lufs) = before.integrated_lufs else {
        return Ok(NormalizeReport {
            integrated_lufs_before: None,
            integrated_lufs_after: None,
            applied_gain_db: 0.0,
            peak_dbfs_before: before.peak_dbfs,
            peak_dbfs_after: before.peak_dbfs,
            peak_limiting_applied: false,
            target_reached: false,
        });
    };

    let peak_before_linear = samples
        .iter()
        .fold(0.0f64, |peak, sample| peak.max(f64::from(*sample).abs()));
    let desired_gain =
        10f64.powf((f64::from(target_lufs) - f64::from(before_lufs)) / 20.0);
    let max_gain = if peak_before_linear > 0.0 {
        ceiling_linear / peak_before_linear
    } else {
        desired_gain
    };
    let (gain, gain_capped) = if desired_gain > max_gain {
        (max_gain, true)
    } else {
        (desired_gain, false)
    };

    let mut clamp_applied = false;
    for sample in samples.iter_mut() {
        let scaled = f64::from(*sample) * gain;
        if scaled > ceiling_linear || scaled < -ceiling_linear {
            clamp_applied = true;
        }
        *sample = scaled.clamp(-ceiling_linear, ceiling_linear) as f32;
    }

    let after = analyze_audio(samples, sample_rate, channels)?;
    let applied_gain_db = if gain.is_finite() && gain > 0.0 {
        (20.0 * gain.log10()) as f32
    } else {
        0.0
    };
    let target_reached = after
        .integrated_lufs
        .is_some_and(|after_lufs| (after_lufs - target_lufs).abs() <= 0.1);
    Ok(NormalizeReport {
        integrated_lufs_before: Some(before_lufs),
        integrated_lufs_after: after.integrated_lufs,
        applied_gain_db,
        peak_dbfs_before: before.peak_dbfs,
        peak_dbfs_after: after.peak_dbfs,
        peak_limiting_applied: gain_capped || clamp_applied,
        target_reached,
    })
}

fn db_to_linear(db: f32) -> f64 {
    10f64.powf(f64::from(db) / 20.0)
}

fn validate_mastering_config(sample_rate: u32, config: &MasteringConfig) -> EngineResult<()> {
    let limiter = &config.true_peak_limiter;
    if !limiter.ceiling_dbfs.is_finite()
        || limiter.ceiling_dbfs < -20.0
        || limiter.ceiling_dbfs > 0.0
    {
        return Err(EngineError::invalid(
            "mastering: true_peak_limiter ceiling_dbfs must be finite and within -20..=0 dBFS",
        ));
    }
    if !limiter.lookahead_ms.is_finite()
        || limiter.lookahead_ms < 0.0
        || limiter.lookahead_ms > 50.0
    {
        return Err(EngineError::invalid(
            "mastering: true_peak_limiter lookahead_ms must be finite and within 0..=50",
        ));
    }
    if !limiter.release_ms.is_finite()
        || limiter.release_ms < 0.1
        || limiter.release_ms > 2_000.0
    {
        return Err(EngineError::invalid(
            "mastering: true_peak_limiter release_ms must be finite and within 0.1..=2000",
        ));
    }
    if limiter.oversample != 4 {
        return Err(EngineError::invalid(
            "mastering: true_peak_limiter oversample must be 4",
        ));
    }
    let multiband = &config.multiband_compressor;
    if !multiband.low_crossover_hz.is_finite()
        || multiband.low_crossover_hz < 20.0
        || multiband.low_crossover_hz > 2_000.0
    {
        return Err(EngineError::invalid(
            "mastering: low_crossover_hz must be finite and within 20..=2000",
        ));
    }
    if !multiband.high_crossover_hz.is_finite()
        || multiband.high_crossover_hz > 20_000.0
        || multiband.high_crossover_hz <= multiband.low_crossover_hz
    {
        return Err(EngineError::invalid(
            "mastering: high_crossover_hz must be finite, > low_crossover_hz and <= 20000",
        ));
    }
    let fs = f64::from(sample_rate);
    if f64::from(multiband.high_crossover_hz) >= fs * 0.5 {
        return Err(EngineError::invalid(
            "mastering: high_crossover_hz must be below Nyquist",
        ));
    }
    for (index, band) in multiband.bands.iter().enumerate() {
        if !band.threshold_db.is_finite() || band.threshold_db < -60.0 || band.threshold_db > 0.0 {
            return Err(EngineError::invalid(format!(
                "mastering: band {index} threshold_db must be finite and within -60..=0"
            )));
        }
        if !band.ratio.is_finite() || band.ratio < 1.0 || band.ratio > 20.0 {
            return Err(EngineError::invalid(format!(
                "mastering: band {index} ratio must be finite and within 1..=20"
            )));
        }
        if !band.attack_ms.is_finite() || band.attack_ms < 0.0 || band.attack_ms > 1_000.0 {
            return Err(EngineError::invalid(format!(
                "mastering: band {index} attack_ms must be finite and within 0..=1000"
            )));
        }
        if !band.release_ms.is_finite() || band.release_ms < 0.1 || band.release_ms > 5_000.0 {
            return Err(EngineError::invalid(format!(
                "mastering: band {index} release_ms must be finite and within 0.1..=5000"
            )));
        }
        if !band.makeup_db.is_finite() || band.makeup_db < -24.0 || band.makeup_db > 24.0 {
            return Err(EngineError::invalid(format!(
                "mastering: band {index} makeup_db must be finite and within -24..=24"
            )));
        }
    }
    if let Some(target) = config.target_lufs {
        if !target.is_finite() || target < -70.0 || target > -5.0 {
            return Err(EngineError::invalid(
                "mastering: target_lufs must be finite and within -70..=-5 LUFS",
            ));
        }
    }
    if !config.output_gain_db.is_finite()
        || config.output_gain_db < -60.0
        || config.output_gain_db > 24.0
    {
        return Err(EngineError::invalid(
            "mastering: output_gain_db must be finite and within -60..=24",
        ));
    }
    Ok(())
}

fn butterworth_lowpass(cutoff_hz: f64, sample_rate: f64) -> Biquad {
    let w0 = TAU * cutoff_hz / sample_rate;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() * std::f64::consts::FRAC_1_SQRT_2;
    let a0 = 1.0 + alpha;
    Biquad {
        b0: ((1.0 - cos_w0) * 0.5) / a0,
        b1: (1.0 - cos_w0) / a0,
        b2: ((1.0 - cos_w0) * 0.5) / a0,
        a1: (-2.0 * cos_w0) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

fn butterworth_highpass(cutoff_hz: f64, sample_rate: f64) -> Biquad {
    let w0 = TAU * cutoff_hz / sample_rate;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() * std::f64::consts::FRAC_1_SQRT_2;
    let a0 = 1.0 + alpha;
    Biquad {
        b0: ((1.0 + cos_w0) * 0.5) / a0,
        b1: (-(1.0 + cos_w0)) / a0,
        b2: ((1.0 + cos_w0) * 0.5) / a0,
        a1: (-2.0 * cos_w0) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

struct BandCompressor {
    env: f64,
    reduction_gain: f64,
    attack_coeff: f64,
    release_coeff: f64,
    smooth_coeff: f64,
    threshold_db: f64,
    ratio: f64,
    makeup_gain: f64,
    last_gr_db: f64,
}

impl BandCompressor {
    fn new(config: &CompressorBandConfig, sample_rate: f64) -> Self {
        let attack_coeff = if config.attack_ms <= 0.0 {
            1.0
        } else {
            1.0 - (-1.0 / (f64::from(config.attack_ms) * 0.001 * sample_rate)).exp()
        };
        let release_coeff =
            1.0 - (-1.0 / (f64::from(config.release_ms) * 0.001 * sample_rate)).exp();
        let smooth_coeff = 1.0 - (-1.0 / (0.001 * sample_rate)).exp();
        Self {
            env: 0.0,
            reduction_gain: 1.0,
            attack_coeff,
            release_coeff,
            smooth_coeff,
            threshold_db: f64::from(config.threshold_db),
            ratio: f64::from(config.ratio),
            makeup_gain: db_to_linear(config.makeup_db),
            last_gr_db: 0.0,
        }
    }

    fn process(&mut self, detector: f64) -> f64 {
        let detector = if detector.is_finite() && detector > 0.0 {
            detector
        } else {
            0.0
        };
        if detector > self.env {
            self.env += (detector - self.env) * self.attack_coeff;
        } else {
            self.env += (detector - self.env) * self.release_coeff;
        }
        if !self.env.is_finite() || self.env < 0.0 {
            self.env = 0.0;
        }
        let level_db = if self.env > 1e-12 {
            20.0 * self.env.log10()
        } else {
            -240.0
        };
        let gr_target_db = if level_db > self.threshold_db {
            ((level_db - self.threshold_db) * (1.0 - 1.0 / self.ratio)).clamp(0.0, 60.0)
        } else {
            0.0
        };
        let target_gain = 10f64.powf(-gr_target_db / 20.0);
        self.reduction_gain += (target_gain - self.reduction_gain) * self.smooth_coeff;
        if !self.reduction_gain.is_finite() {
            self.reduction_gain = 1.0;
        }
        self.reduction_gain = self.reduction_gain.clamp(0.0, 1.0);
        self.last_gr_db = if self.reduction_gain >= 1.0 {
            0.0
        } else {
            f64::from(-(20.0 * self.reduction_gain.max(1e-12).log10()) as f32)
        };
        self.reduction_gain * self.makeup_gain
    }
}

/// Streaming three-band Butterworth crossover compressor with stereo-linked
/// per-band envelope followers and 1 ms linear gain smoothing. Returns
/// (max_gain_reduction_db, average_gain_reduction_db) over all band-frames.
fn apply_multiband_compressor(
    samples: &mut [f32],
    sample_rate: u32,
    channels: u16,
    config: &MultibandCompressorConfig,
) -> (f32, f32) {
    let channel_count = usize::from(channels);
    let frames = samples.len() / channel_count;
    if frames == 0 {
        return (0.0, 0.0);
    }
    let fs = f64::from(sample_rate);
    let filters = [
        butterworth_lowpass(f64::from(config.low_crossover_hz), fs),
        butterworth_highpass(f64::from(config.low_crossover_hz), fs),
        butterworth_lowpass(f64::from(config.high_crossover_hz), fs),
        butterworth_highpass(f64::from(config.high_crossover_hz), fs),
    ];
    let mut states = [[(0.0f64, 0.0f64); 4]; 2];
    let mut compressors = [
        BandCompressor::new(&config.bands[0], fs),
        BandCompressor::new(&config.bands[1], fs),
        BandCompressor::new(&config.bands[2], fs),
    ];
    let mut max_gr = 0.0f64;
    let mut sum_gr = 0.0f64;
    let mut count = 0u64;
    for frame in 0..frames {
        let mut low = [0.0f64; 2];
        let mut mid = [0.0f64; 2];
        let mut high = [0.0f64; 2];
        for channel in 0..channel_count {
            let input = f64::from(finite_sample(samples[frame * channel_count + channel]));
            let state = &mut states[channel];
            let low_sample = filters[0].process(input, &mut state[0]);
            let highpass_low = filters[1].process(input, &mut state[1]);
            let mid_sample = filters[2].process(highpass_low, &mut state[2]);
            let high_sample = filters[3].process(highpass_low, &mut state[3]);
            low[channel] = low_sample;
            mid[channel] = mid_sample;
            high[channel] = high_sample;
        }
        let detector = |band: &[f64; 2]| {
            band[..channel_count]
                .iter()
                .fold(0.0f64, |peak, value| peak.max(value.abs()))
        };
        let gains = [
            compressors[0].process(detector(&low)),
            compressors[1].process(detector(&mid)),
            compressors[2].process(detector(&high)),
        ];
        for compressor in &compressors {
            let gr = compressor.last_gr_db;
            max_gr = max_gr.max(gr);
            sum_gr += gr;
            count += 1;
        }
        for channel in 0..channel_count {
            let output =
                low[channel] * gains[0] + mid[channel] * gains[1] + high[channel] * gains[2];
            samples[frame * channel_count + channel] = if output.is_finite() {
                output.clamp(-1_000_000.0, 1_000_000.0) as f32
            } else {
                0.0
            };
        }
    }
    let average = if count > 0 {
        sum_gr / count as f64
    } else {
        0.0
    };
    if max_gr.is_finite() && average.is_finite() {
        (max_gr as f32, average as f32)
    } else {
        (0.0, 0.0)
    }
}

fn catmull_rom(x0: f64, x1: f64, x2: f64, x3: f64, t: f64) -> f64 {
    let a = -0.5 * x0 + 1.5 * x1 - 1.5 * x2 + 0.5 * x3;
    let b = x0 - 2.5 * x1 + 2.0 * x2 - 0.5 * x3;
    let c = -0.5 * x0 + 0.5 * x2;
    a * t * t * t + b * t * t + c * t + x1
}

/// 4x oversampled per-frame peak estimate using Catmull-Rom interpolation
/// over each interval [frame, frame+1] across all channels.
fn oversampled_peak_per_frame(samples: &[f32], channels: usize, frames: usize) -> Vec<f64> {
    let mut peaks = vec![0.0f64; frames];
    if frames == 0 || channels == 0 {
        return peaks;
    }
    for channel in 0..channels {
        for frame in 0..frames {
            let x1 = f64::from(finite_sample(samples[frame * channels + channel]));
            if x1.abs() > peaks[frame] {
                peaks[frame] = x1.abs();
            }
            if frame + 1 < frames {
                let x0 = f64::from(finite_sample(
                    samples[frame.saturating_sub(1) * channels + channel],
                ));
                let x2 = f64::from(finite_sample(samples[(frame + 1) * channels + channel]));
                let x3 = f64::from(finite_sample(
                    samples[(frame + 2).min(frames - 1) * channels + channel],
                ));
                for step in 1..4 {
                    let t = step as f64 * 0.25;
                    let value = catmull_rom(x0, x1, x2, x3, t);
                    if value.is_finite() && value.abs() > peaks[frame] {
                        peaks[frame] = value.abs();
                    }
                }
            }
        }
    }
    peaks
}

/// Deterministic look-ahead true-peak limiter. Returns
/// (limiter_max_reduction_db, clipped_samples_by_final_safety_clamp).
fn apply_true_peak_limiter(
    samples: &mut [f32],
    sample_rate: u32,
    channels: u16,
    config: &TruePeakLimiterConfig,
) -> (f32, usize) {
    let channel_count = usize::from(channels);
    let frames = samples.len() / channel_count;
    if frames == 0 {
        return (0.0, 0);
    }
    let ceiling_f32 = db_to_linear(config.ceiling_dbfs).max(1e-9) as f32;
    let ceiling = f64::from(ceiling_f32);
    let peaks = oversampled_peak_per_frame(samples, channel_count, frames);
    let mut required = vec![1.0f64; frames];
    for frame in 0..frames {
        if peaks[frame] > ceiling && peaks[frame] > 0.0 {
            required[frame] = (ceiling / peaks[frame]).clamp(0.0, 1.0);
        }
    }
    let lookahead = ((f64::from(config.lookahead_ms) * 0.001 * f64::from(sample_rate)).round()
        as usize)
        .min(frames.saturating_sub(1));
    let mut target = vec![1.0f64; frames];
    let mut window: VecDeque<usize> = VecDeque::new();
    for frame in (0..frames).rev() {
        while let Some(&back) = window.back() {
            if required[back] >= required[frame] {
                window.pop_back();
            } else {
                break;
            }
        }
        window.push_back(frame);
        while let Some(&front) = window.front() {
            if front > frame + lookahead {
                window.pop_front();
            } else {
                break;
            }
        }
        if let Some(&minimum) = window.front() {
            target[frame] = required[minimum];
        }
    }
    let release_coeff = 1.0
        - (-1.0 / (f64::from(config.release_ms) * 0.001 * f64::from(sample_rate))).exp();
    let mut gains = vec![1.0f64; frames];
    let mut current = 1.0f64;
    for frame in 0..frames {
        let wanted = target[frame];
        if wanted < current {
            current = wanted;
        } else {
            current += (wanted - current) * release_coeff;
        }
        if !current.is_finite() {
            current = 1.0;
        }
        current = current.clamp(0.0, 1.0);
        gains[frame] = current;
    }
    let mut min_gain = 1.0f64;
    for frame in 0..frames {
        let gain = gains[frame];
        if gain < min_gain {
            min_gain = gain;
        }
        for channel in 0..channel_count {
            let index = frame * channel_count + channel;
            let scaled = f64::from(finite_sample(samples[index])) * gain;
            samples[index] = if scaled.is_finite() { scaled as f32 } else { 0.0 };
        }
    }
    let residual = oversampled_peak_per_frame(samples, channel_count, frames)
        .into_iter()
        .fold(0.0f64, |peak, value| peak.max(value));
    let mut trim = 1.0f64;
    if residual > ceiling && residual > 0.0 {
        trim = ceiling / residual;
        if trim.is_finite() {
            for sample in samples.iter_mut() {
                *sample = (f64::from(*sample) * trim) as f32;
            }
        } else {
            trim = 1.0;
        }
    }
    let mut clipped_samples = 0usize;
    for sample in samples.iter_mut() {
        let value = f64::from(*sample);
        if !value.is_finite() {
            *sample = 0.0;
            continue;
        }
        if value.abs() > ceiling {
            clipped_samples += 1;
            let clamped = value.clamp(-ceiling, ceiling) as f32;
            *sample = clamped.clamp(-ceiling_f32, ceiling_f32);
        } else {
            *sample = (value as f32).clamp(-ceiling_f32, ceiling_f32);
        }
    }
    let total_min_gain = min_gain * trim;
    let limiter_max_reduction_db = if total_min_gain.is_finite()
        && total_min_gain > 0.0
        && total_min_gain < 1.0
    {
        (-(20.0 * total_min_gain.log10())) as f32
    } else {
        0.0
    };
    (limiter_max_reduction_db, clipped_samples)
}

/// Apply deterministic dynamic mastering to interleaved mono or stereo f32
/// samples.
///
/// Validation: channels must be 1 or 2, sample_rate positive, buffers whole
/// frames, and all configuration fields finite and in range. Non-finite input
/// samples are replaced with 0.0. Processing order is multiband compressor
/// (when enabled), output gain, optional target-LUFS normalization gain, then
/// true-peak look-ahead limiter. The limiter estimates peaks with 4x
/// Catmull-Rom oversampling, applies a look-ahead sliding-minimum gain
/// envelope with exponential release, performs a final global 4x true-peak
/// trim, and clamps samples to the ceiling. Output peak never exceeds the
/// limiter ceiling.
pub fn master_audio(
    samples: &mut [f32],
    sample_rate: u32,
    channels: u16,
    config: &MasteringConfig,
) -> EngineResult<MasteringReport> {
    validate_buffer(samples, sample_rate, channels, "audio mastering")?;
    validate_mastering_config(sample_rate, config)?;
    for sample in samples.iter_mut() {
        *sample = finite_sample(*sample);
    }
    let before = analyze_audio(samples, sample_rate, channels)?;
    let mut max_gain_reduction_db = 0.0f32;
    let mut average_gain_reduction_db = 0.0f32;
    if config.multiband_compressor.enabled {
        let (max_gr, average_gr) = apply_multiband_compressor(
            samples,
            sample_rate,
            channels,
            &config.multiband_compressor,
        );
        max_gain_reduction_db = max_gr;
        average_gain_reduction_db = average_gr;
    }
    if config.output_gain_db != 0.0 {
        let gain = db_to_linear(config.output_gain_db);
        if gain.is_finite() {
            for sample in samples.iter_mut() {
                *sample = (f64::from(*sample) * gain) as f32;
            }
        }
    }
    if let Some(target) = config.target_lufs {
        if let Some(current) = integrated_loudness(samples, sample_rate, channels) {
            let difference = (f64::from(target) - f64::from(current)).clamp(-60.0, 60.0);
            let gain = 10f64.powf(difference / 20.0);
            if gain.is_finite() {
                for sample in samples.iter_mut() {
                    *sample = (f64::from(*sample) * gain) as f32;
                }
            }
        }
    }
    let (limiter_max_reduction_db, clipped_samples) = apply_true_peak_limiter(
        samples,
        sample_rate,
        channels,
        &config.true_peak_limiter,
    );
    let after = analyze_audio(samples, sample_rate, channels)?;
    let target_reached = match config.target_lufs {
        Some(target) => after
            .integrated_lufs
            .is_some_and(|lufs| (lufs - target).abs() <= 0.1),
        None => false,
    };
    Ok(MasteringReport {
        lufs_before: before.integrated_lufs,
        lufs_after: after.integrated_lufs,
        peak_dbfs_before: before.peak_dbfs,
        peak_dbfs_after: after.peak_dbfs,
        max_gain_reduction_db,
        average_gain_reduction_db,
        limiter_max_reduction_db,
        target_reached,
        clipped_samples,
        config: Some(config.clone()),
    })
}

/// LUFS normalization with optional multiband dynamics and true-peak limiting.
///
/// Mirrors \`normalize_to_lufs\` validation for \`target_lufs\` (-70..=-5) and
/// \`peak_ceiling_dbfs\` (-20..=0), clones \`config\`, sets
/// \`config.target_lufs = Some(target_lufs)\` and
/// \`config.true_peak_limiter.ceiling_dbfs = peak_ceiling_dbfs\`, then runs
/// \`master_audio\`. This preserves compatibility with the existing linear
/// \`normalize_to_lufs\` while enabling dynamic mastering.
pub fn normalize_to_lufs_mastering(
    samples: &mut [f32],
    sample_rate: u32,
    channels: u16,
    target_lufs: f32,
    peak_ceiling_dbfs: f32,
    config: &MasteringConfig,
) -> EngineResult<MasteringReport> {
    validate_buffer(samples, sample_rate, channels, "audio mastering")?;
    if !target_lufs.is_finite() || target_lufs < -70.0 || target_lufs > -5.0 {
        return Err(EngineError::invalid(
            "target_lufs must be finite and within -70..=-5 LUFS",
        ));
    }
    if !peak_ceiling_dbfs.is_finite() || peak_ceiling_dbfs < -20.0 || peak_ceiling_dbfs > 0.0 {
        return Err(EngineError::invalid(
            "peak_ceiling_dbfs must be finite and within -20..=0 dBFS",
        ));
    }
    let mut effective = config.clone();
    effective.target_lufs = Some(target_lufs);
    effective.true_peak_limiter.ceiling_dbfs = peak_ceiling_dbfs;
    master_audio(samples, sample_rate, channels, &effective)
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    fn next_bipolar(&mut self) -> f64 {
        let unit = (self.next_u64() >> 11) as f64 / 9_007_199_254_740_992.0;
        unit * 2.0 - 1.0
    }
}

fn validate_synth_spec(spec: &SynthSpec) -> EngineResult<usize> {
    if !spec.duration_seconds.is_finite()
        || spec.duration_seconds < MIN_SYNTH_DURATION_SECONDS
        || spec.duration_seconds > MAX_SYNTH_DURATION_SECONDS
    {
        return Err(EngineError::invalid(
            "synth duration_seconds must be finite and within 0.01..=30",
        ));
    }
    if !spec.frequency_hz.is_finite() || spec.frequency_hz < 1.0 || spec.frequency_hz > 20_000.0 {
        return Err(EngineError::invalid(
            "synth frequency_hz must be finite and within 1..=20000",
        ));
    }
    if let Some(end_frequency) = spec.end_frequency_hz {
        if !end_frequency.is_finite() || end_frequency < 1.0 || end_frequency > 20_000.0 {
            return Err(EngineError::invalid(
                "synth end_frequency_hz must be finite and within 1..=20000",
            ));
        }
    }
    if !spec.amplitude.is_finite() || spec.amplitude < 0.0 || spec.amplitude > 1.0 {
        return Err(EngineError::invalid(
            "synth amplitude must be finite and within 0..=1",
        ));
    }
    let envelope_stages = [
        ("attack_seconds", spec.attack_seconds),
        ("decay_seconds", spec.decay_seconds),
        ("release_seconds", spec.release_seconds),
    ];
    for (name, value) in envelope_stages {
        if !value.is_finite() || value < 0.0 || value > MAX_SYNTH_DURATION_SECONDS {
            return Err(EngineError::invalid(format!(
                "synth {name} must be finite and within 0..=30"
            )));
        }
    }
    if !spec.sustain_level.is_finite() || spec.sustain_level < 0.0 || spec.sustain_level > 1.0 {
        return Err(EngineError::invalid(
            "synth sustain_level must be finite and within 0..=1",
        ));
    }
    if !spec.pan.is_finite() || spec.pan < -1.0 || spec.pan > 1.0 {
        return Err(EngineError::invalid(
            "synth pan must be finite and within -1..=1",
        ));
    }
    if spec.sample_rate < MIN_SYNTH_SAMPLE_RATE || spec.sample_rate > MAX_SYNTH_SAMPLE_RATE {
        return Err(EngineError::invalid(format!(
            "synth sample_rate must be within {MIN_SYNTH_SAMPLE_RATE}..={MAX_SYNTH_SAMPLE_RATE}"
        )));
    }
    let frame_value =
        (f64::from(spec.duration_seconds) * f64::from(spec.sample_rate)).round();
    if !frame_value.is_finite() || frame_value < 1.0 || frame_value > MAX_SYNTH_FRAMES as f64 {
        return Err(EngineError::invalid(
            "synth output frame count is out of range",
        ));
    }
    Ok(frame_value as usize)
}

fn adsr_envelope(
    t: f64,
    duration: f64,
    attack: f64,
    decay: f64,
    sustain: f64,
    release: f64,
) -> f64 {
    let level = if attack > 0.0 && t < attack {
        t / attack
    } else if decay > 0.0 && t < attack + decay {
        1.0 - (1.0 - sustain) * ((t - attack) / decay)
    } else {
        sustain
    };
    let level = level.clamp(0.0, 1.0);
    let release_gain = if release > 0.0 {
        ((duration - t) / release).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (level * release_gain).clamp(0.0, 1.0)
}

fn push_panned(output: &mut Vec<f32>, mono: f64, left_pan: f32, right_pan: f32) {
    let left = (mono * f64::from(left_pan)).clamp(-1.0, 1.0) as f32;
    let right = (mono * f64::from(right_pan)).clamp(-1.0, 1.0) as f32;
    output.push(left);
    output.push(right);
}

fn periodic_wave(waveform: Waveform, phase: f64) -> f64 {
    match waveform {
        Waveform::Sine => (TAU * phase).sin(),
        Waveform::Square => {
            if phase < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        Waveform::Saw => 2.0 * phase - 1.0,
        Waveform::Triangle => 4.0 * (phase - 0.5).abs() - 1.0,
        Waveform::Noise => 0.0,
    }
}

/// Synthesize deterministic interleaved stereo f32 samples at
/// `spec.sample_rate`, bounded to [-1, 1].
///
/// Waveforms integrate phase with linear frequency interpolation between
/// `frequency_hz` and `end_frequency_hz` (when set). Noise uses a local
/// SplitMix64 generator seeded with `spec.seed`. The ADSR envelope applies
/// attack, decay to sustain, and a release fade over the final
/// `release_seconds`; stages are clipped to the total duration. Preset sound
/// effects use internal pitch curves and envelopes and ignore frequency and
/// ADSR fields. Pan uses the timeline mixer's linear balance and output is
/// clamped to [-1, 1]. Validation errors are returned for out-of-range or
/// non-finite specs.
pub fn synthesize(spec: &SynthSpec) -> EngineResult<Vec<f32>> {
    let frames = validate_synth_spec(spec)?;
    let sample_count = frames
        .checked_mul(2)
        .ok_or_else(|| EngineError::invalid("synth output is too large"))?;
    let mut output = Vec::with_capacity(sample_count);
    let fs = f64::from(spec.sample_rate);
    let duration = f64::from(spec.duration_seconds);
    let amplitude = f64::from(spec.amplitude);
    let pan = spec.pan;
    // Linear balance identical to the timeline mixer.
    let left_pan = if pan > 0.0 { 1.0 - pan } else { 1.0 };
    let right_pan = if pan < 0.0 { 1.0 + pan } else { 1.0 };
    let attack = f64::from(spec.attack_seconds);
    let decay = f64::from(spec.decay_seconds);
    let sustain = f64::from(spec.sustain_level);
    let release = f64::from(spec.release_seconds);
    let mut rng = SplitMix64::new(spec.seed);

    match spec.source {
        SynthSource::Waveform(Waveform::Noise) => {
            for frame in 0..frames {
                let t = frame as f64 / fs;
                let envelope = adsr_envelope(t, duration, attack, decay, sustain, release);
                let raw = rng.next_bipolar();
                push_panned(&mut output, raw * envelope * amplitude, left_pan, right_pan);
            }
        }
        SynthSource::Waveform(waveform) => {
            let start_frequency = f64::from(spec.frequency_hz);
            let end_frequency = spec
                .end_frequency_hz
                .map_or(start_frequency, f64::from);
            let mut phase = 0.0f64;
            for frame in 0..frames {
                let t = frame as f64 / fs;
                let progress = if duration > 0.0 {
                    (t / duration).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let frequency =
                    start_frequency + (end_frequency - start_frequency) * progress;
                let raw = periodic_wave(waveform, phase);
                phase += frequency / fs;
                if phase >= 1.0 {
                    phase -= phase.floor();
                }
                let envelope = adsr_envelope(t, duration, attack, decay, sustain, release);
                push_panned(&mut output, raw * envelope * amplitude, left_pan, right_pan);
            }
        }
        SynthSource::Preset(preset) => {
            let mut phase = 0.0f64;
            let mut previous_noise = 0.0f64;
            let mut high_pass_state = 0.0f64;
            for frame in 0..frames {
                let t = frame as f64 / fs;
                let remaining = (duration - t).max(0.0);
                let raw = match preset {
                    // Pitch-swept sine thump from 160 Hz to 45 Hz with fast decay.
                    SfxPreset::Kick => {
                        let frequency = 45.0 + 115.0 * (-t / 0.035).exp();
                        let sample = (TAU * phase).sin()
                            * (1.0 - (-t / 0.0008).exp())
                            * (-t / 0.12).exp()
                            * (remaining / 0.01).clamp(0.0, 1.0)
                            * 0.95;
                        phase += frequency / fs;
                        if phase >= 1.0 {
                            phase -= phase.floor();
                        }
                        sample
                    }
                    // Seeded noise burst plus 185 Hz and 330 Hz tone bursts.
                    SfxPreset::Snare => {
                        let noise = rng.next_bipolar();
                        let attack = 1.0 - (-t / 0.0005).exp();
                        let tail = (remaining / 0.01).clamp(0.0, 1.0);
                        let body = 0.55 * noise * (-t / 0.10).exp()
                            + 0.30 * (TAU * 185.0 * t).sin() * (-t / 0.045).exp()
                            + 0.12 * (TAU * 330.0 * t).sin() * (-t / 0.03).exp();
                        body * attack * tail
                    }
                    // Seeded noise through a one-pole high-pass with very short decay.
                    SfxPreset::HiHat => {
                        let noise = rng.next_bipolar();
                        // y[n] = x[n] - x[n-1] + 0.9 * y[n-1]
                        let high = noise - previous_noise + 0.9 * high_pass_state;
                        previous_noise = noise;
                        high_pass_state = high;
                        let attack = 1.0 - (-t / 0.0002).exp();
                        let tail = (remaining / 0.005).clamp(0.0, 1.0);
                        (high * 0.35).clamp(-1.0, 1.0)
                            * attack
                            * (-t / 0.035).exp()
                            * tail
                    }
                    // Rising sine/saw stack and seeded noise from 180 Hz to 6 kHz
                    // with a power-law crescendo.
                    SfxPreset::Riser => {
                        let progress = if duration > 0.0 {
                            (t / duration).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let frequency = 180.0 * (6000.0f64 / 180.0).powf(progress);
                        let sine = (TAU * phase).sin();
                        let saw = 2.0 * phase - 1.0;
                        phase += frequency / fs;
                        if phase >= 1.0 {
                            phase -= phase.floor();
                        }
                        let noise = rng.next_bipolar();
                        let crescendo = progress.powf(1.5);
                        let attack = (t / 0.005).clamp(0.0, 1.0);
                        let tail = (remaining / 0.005).clamp(0.0, 1.0);
                        (0.70 * sine + 0.20 * saw + 0.35 * noise)
                            * crescendo
                            * attack
                            * tail
                            * 0.8
                    }
                    // Low thump sweeping 60 Hz to 35 Hz plus a seeded noise tail.
                    SfxPreset::Impact => {
                        let frequency = 35.0 + 25.0 * (-t / 0.12).exp();
                        let thump =
                            (TAU * phase).sin() * 0.85 * (-t / 0.35).exp();
                        phase += frequency / fs;
                        if phase >= 1.0 {
                            phase -= phase.floor();
                        }
                        let noise = rng.next_bipolar() * 0.35 * (-t / 0.55).exp();
                        let attack = 1.0 - (-t / 0.001).exp();
                        let tail = (remaining / 0.02).clamp(0.0, 1.0);
                        (thump + noise) * attack * tail
                    }
                };
                push_panned(&mut output, raw * amplitude, left_pan, right_pan);
            }
        }
    }

    Ok(output)
}

/// Convert interleaved stereo f32 samples into a PCM16 timeline audio buffer.
///
/// Non-finite samples become 0; finite samples are clamped to -1..=1 and
/// rounded with the same formula as TimelineAudioMix::to_pcm16.
#[must_use]
pub fn to_timeline_buffer(samples: &[f32], sample_rate: u32) -> TimelineAudioBuffer {
    let pcm = samples
        .iter()
        .map(|sample| {
            if !sample.is_finite() {
                return 0i16;
            }
            (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
        })
        .collect();
    TimelineAudioBuffer::new(sample_rate, 2, pcm)
}

#[cfg(test)]
mod tests {
    use super::{
        analyze_audio, k_weighting_filters, normalize_to_lufs, synthesize, to_timeline_buffer,
        SfxPreset, SynthSource, SynthSpec, Waveform, ANALYSIS_DBFS_FLOOR,
    };

    fn sine_samples(
        frequency: f32,
        amplitude: f32,
        seconds: f32,
        sample_rate: u32,
        channels: u16,
    ) -> Vec<f32> {
        let frames = (f64::from(seconds) * f64::from(sample_rate)).round() as usize;
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for frame in 0..frames {
            let t = frame as f64 / f64::from(sample_rate);
            let value =
                (f64::from(amplitude) * (std::f64::consts::TAU * f64::from(frequency) * t).sin())
                    as f32;
            for _ in 0..channels {
                samples.push(value);
            }
        }
        samples
    }

    fn pure_spec(source: SynthSource, frequency: f32) -> SynthSpec {
        SynthSpec {
            source,
            duration_seconds: 1.0,
            frequency_hz: frequency,
            end_frequency_hz: None,
            amplitude: 1.0,
            attack_seconds: 0.0,
            decay_seconds: 0.0,
            sustain_level: 1.0,
            release_seconds: 0.0,
            seed: 0,
            pan: 0.0,
            sample_rate: 48_000,
        }
    }

    #[test]
    fn k_weighting_matches_48k_reference_coefficients() {
        let filters = k_weighting_filters(48_000).expect("48k coefficients");
        assert!((filters[0].b0 - 1.53512485958697).abs() < 1.0e-9);
        assert!((filters[0].b1 + 2.69169618940638).abs() < 1.0e-9);
        assert!((filters[0].b2 - 1.19839281085285).abs() < 1.0e-9);
        assert!((filters[0].a1 + 1.69065929318241).abs() < 1.0e-9);
        assert!((filters[0].a2 - 0.73248077421585).abs() < 1.0e-9);
        assert!((filters[1].b0 - 1.0).abs() < 1.0e-12);
        assert!((filters[1].b1 + 2.0).abs() < 1.0e-12);
        assert!((filters[1].b2 - 1.0).abs() < 1.0e-12);
        assert!((filters[1].a1 + 1.99004745483398).abs() < 1.0e-9);
        assert!((filters[1].a2 - 0.99007225036621).abs() < 1.0e-9);
    }

    #[test]
    fn analysis_matches_bs1770_reference_sine_levels() {
        // Peak amplitude -20 dBFS 1 kHz sine: RMS is -23.01 dBFS; K-weighting
        // adds +0.70 dB at 1 kHz, so mono reads about -23.0 LUFS and stereo
        // (both channels at weight 1.0) reads about -20.0 LUFS.
        let mono = sine_samples(1_000.0, 0.1, 3.0, 48_000, 1);
        let mono_analysis = analyze_audio(&mono, 48_000, 1).expect("mono analysis");
        assert_eq!(mono_analysis.sample_rate, 48_000);
        assert_eq!(mono_analysis.channels, 1);
        assert_eq!(mono_analysis.frames, 144_000);
        assert!((mono_analysis.duration_seconds - 3.0).abs() < 1.0e-9);
        assert!((mono_analysis.peak_dbfs + 20.0).abs() < 0.05);
        assert!((mono_analysis.rms_dbfs + 23.01).abs() < 0.05);
        let mono_lufs = mono_analysis.integrated_lufs.expect("mono lufs");
        assert!(
            (mono_lufs + 23.0).abs() < 0.2,
            "mono integrated loudness was {mono_lufs}"
        );
        assert_eq!(mono_analysis.clipped_samples, 0);
        assert!(!mono_analysis.clipping);

        let stereo = sine_samples(1_000.0, 0.1, 3.0, 48_000, 2);
        let stereo_analysis = analyze_audio(&stereo, 48_000, 2).expect("stereo analysis");
        assert_eq!(stereo_analysis.frames, 144_000);
        let stereo_lufs = stereo_analysis.integrated_lufs.expect("stereo lufs");
        assert!(
            (stereo_lufs + 20.0).abs() < 0.2,
            "stereo integrated loudness was {stereo_lufs}"
        );

        // Same calibration holds when coefficients are derived for 44.1 kHz.
        let other_rate = sine_samples(1_000.0, 0.1, 3.0, 44_100, 1);
        let other_analysis = analyze_audio(&other_rate, 44_100, 1).expect("44.1k analysis");
        let other_lufs = other_analysis.integrated_lufs.expect("44.1k lufs");
        assert!(
            (other_lufs + 23.0).abs() < 0.25,
            "44.1k integrated loudness was {other_lufs}"
        );
    }

    #[test]
    fn analysis_handles_silence_short_buffers_non_finite_and_clipping() {
        let silence = vec![0.0f32; 48_000];
        let analysis = analyze_audio(&silence, 48_000, 1).expect("silence analysis");
        assert_eq!(analysis.peak_dbfs, ANALYSIS_DBFS_FLOOR);
        assert_eq!(analysis.rms_dbfs, ANALYSIS_DBFS_FLOOR);
        assert!(analysis.integrated_lufs.is_none());
        assert_eq!(analysis.clipped_samples, 0);
        assert!(!analysis.clipping);

        let short = sine_samples(1_000.0, 0.5, 0.2, 48_000, 2);
        let short_analysis = analyze_audio(&short, 48_000, 2).expect("short analysis");
        assert!(short_analysis.integrated_lufs.is_none());
        assert!((short_analysis.peak_dbfs + 6.02).abs() < 0.1);
        assert_eq!(short_analysis.frames, 9_600);

        let empty = analyze_audio(&[], 48_000, 2).expect("empty analysis");
        assert_eq!(empty.frames, 0);
        assert_eq!(empty.duration_seconds, 0.0);
        assert_eq!(empty.peak_dbfs, ANALYSIS_DBFS_FLOOR);
        assert!(empty.integrated_lufs.is_none());

        let malformed = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1.0,
            -1.0,
            0.99997,
            -0.99997,
        ];
        let malformed_analysis =
            analyze_audio(&malformed, 48_000, 1).expect("malformed analysis");
        assert_eq!(malformed_analysis.frames, 7);
        assert_eq!(malformed_analysis.peak_dbfs, 0.0);
        assert_eq!(malformed_analysis.clipped_samples, 2);
        assert!(malformed_analysis.clipping);
        assert!(malformed_analysis.peak_dbfs.is_finite());
        assert!(malformed_analysis.rms_dbfs.is_finite());

        let unclipped = analyze_audio(&[0.99997, -0.99997], 48_000, 2)
            .expect("near-full-scale analysis");
        assert_eq!(unclipped.clipped_samples, 0);
        assert!(!unclipped.clipping);
    }

    #[test]
    fn analysis_rejects_invalid_layouts() {
        assert!(analyze_audio(&[0.0; 4], 48_000, 0).is_err());
        assert!(analyze_audio(&[0.0; 6], 48_000, 3).is_err());
        assert!(analyze_audio(&[0.0; 4], 0, 2).is_err());
        assert!(analyze_audio(&[0.0; 3], 48_000, 2).is_err());
    }

    #[test]
    fn normalization_reaches_target_lufs_and_respects_peak_ceiling() {
        let mut mono = sine_samples(1_000.0, 0.1, 2.0, 48_000, 1);
        let report = normalize_to_lufs(&mut mono, 48_000, 1, -16.0, 0.0)
            .expect("mono normalization");
        let before = report.integrated_lufs_before.expect("before lufs");
        let after = report.integrated_lufs_after.expect("after lufs");
        assert!((before + 23.0).abs() < 0.2);
        assert!((after + 16.0).abs() < 0.1);
        let expected_gain_db = -16.0 - before;
        assert!((report.applied_gain_db - expected_gain_db).abs() < 0.05);
        assert!((report.peak_dbfs_before + 20.0).abs() < 0.05);
        assert!((report.peak_dbfs_after - (report.peak_dbfs_before + report.applied_gain_db)).abs() < 0.1);
        assert!(!report.peak_limiting_applied);
        assert!(report.target_reached);
        let peak = mono.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak <= 1.0 + 1.0e-6);

        // Peak ceiling caps the gain before the target can be reached.
        let mut limited = sine_samples(1_000.0, 0.5, 2.0, 48_000, 1);
        let report =
            normalize_to_lufs(&mut limited, 48_000, 1, -5.0, -6.0).expect("limited normalization");
        assert!(report.peak_limiting_applied);
        assert!(!report.target_reached);
        assert!(report.applied_gain_db.abs() < 0.1);
        assert!(report.peak_dbfs_after <= -6.0 + 0.01);
        let ceiling_linear = 10f64.powf(-6.0 / 20.0);
        assert!(limited
            .iter()
            .all(|sample| f64::from(*sample).abs() <= ceiling_linear + 1.0e-6));

        // Normalizing down works and preserves stereo channel layout.
        let mut stereo = sine_samples(1_000.0, 0.5, 2.0, 48_000, 2);
        let report = normalize_to_lufs(&mut stereo, 48_000, 2, -14.0, -1.0)
            .expect("stereo normalization");
        assert_eq!(stereo.len(), 2 * 96_000);
        assert!(report.applied_gain_db < 0.0);
        assert!(report.target_reached);
        assert!((report.integrated_lufs_after.expect("after") + 14.0).abs() < 0.1);
        assert!(!report.peak_limiting_applied);
    }

    #[test]
    fn normalization_handles_silence_short_and_non_finite_input_safely() {
        let mut silence = vec![0.0f32; 48_000];
        let report = normalize_to_lufs(&mut silence, 48_000, 1, -14.0, -1.0)
            .expect("silence normalization");
        assert!(report.integrated_lufs_before.is_none());
        assert!(report.integrated_lufs_after.is_none());
        assert_eq!(report.applied_gain_db, 0.0);
        assert_eq!(report.peak_dbfs_before, ANALYSIS_DBFS_FLOOR);
        assert_eq!(report.peak_dbfs_after, ANALYSIS_DBFS_FLOOR);
        assert!(!report.peak_limiting_applied);
        assert!(!report.target_reached);
        assert!(silence.iter().all(|sample| *sample == 0.0));

        let mut short = sine_samples(1_000.0, 0.5, 0.1, 48_000, 1);
        let original = short.clone();
        let report = normalize_to_lufs(&mut short, 48_000, 1, -14.0, -1.0)
            .expect("short normalization");
        assert!(report.integrated_lufs_before.is_none());
        assert_eq!(report.applied_gain_db, 0.0);
        assert!(!report.target_reached);
        assert_eq!(short, original);

        let mut malformed = sine_samples(1_000.0, 0.1, 1.0, 48_000, 1);
        malformed[100] = f32::NAN;
        malformed[200] = f32::INFINITY;
        let report = normalize_to_lufs(&mut malformed, 48_000, 1, -23.0, -1.0)
            .expect("malformed normalization");
        assert!(malformed.iter().all(|sample| sample.is_finite()));
        assert!(report.applied_gain_db.is_finite());
        assert!(report.peak_dbfs_after.is_finite());
        assert!(report.integrated_lufs_after.is_some());
    }

    #[test]
    fn normalization_rejects_out_of_range_parameters() {
        let mut samples = sine_samples(1_000.0, 0.1, 1.0, 48_000, 1);
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, -70.1, -1.0).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, -4.9, -1.0).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, f32::NAN, -1.0).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, -14.0, -20.1).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, -14.0, 0.1).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 1, -14.0, f32::NAN).is_err());
        assert!(normalize_to_lufs(&mut samples, 0, 1, -14.0, -1.0).is_err());
        assert!(normalize_to_lufs(&mut samples, 48_000, 3, -14.0, -1.0).is_err());
        let mut partial = vec![0.0f32; 3];
        assert!(normalize_to_lufs(&mut partial, 48_000, 2, -14.0, -1.0).is_err());
    }

    #[test]
    fn synthesis_is_deterministic_and_seed_sensitive_for_noise() {
        let noise_spec = SynthSpec {
            source: SynthSource::Waveform(Waveform::Noise),
            duration_seconds: 0.25,
            seed: 42,
            ..SynthSpec::default()
        };
        let first = synthesize(&noise_spec).expect("noise synth");
        let second = synthesize(&noise_spec).expect("noise synth repeat");
        assert_eq!(first, second);
        assert_eq!(first.len(), 12_000 * 2);
        assert!(first.iter().all(|sample| sample.is_finite()));
        assert!(first.iter().any(|sample| sample.abs() > 0.01));

        let other_seed = SynthSpec {
            seed: 43,
            ..noise_spec.clone()
        };
        let different = synthesize(&other_seed).expect("other seed");
        assert_ne!(first, different);

        // Periodic waveforms are deterministic and bit-identical across runs.
        let sine_spec = SynthSpec {
            duration_seconds: 0.1,
            ..pure_spec(SynthSource::Waveform(Waveform::Sine), 440.0)
        };
        let a = synthesize(&sine_spec).expect("sine");
        let b = synthesize(&sine_spec).expect("sine repeat");
        assert_eq!(a, b);

        for waveform in [Waveform::Square, Waveform::Saw, Waveform::Triangle] {
            let spec = pure_spec(SynthSource::Waveform(waveform), 220.0);
            let output = synthesize(&spec).expect("waveform");
            assert_eq!(output.len(), 48_000 * 2);
            assert!(output.iter().all(|sample| sample.is_finite()));
            assert!(output.iter().all(|sample| sample.abs() <= 1.0));
            assert!(output.iter().any(|sample| sample.abs() > 0.1));
        }
    }

    #[test]
    fn synthesis_pan_matches_linear_balance() {
        let base = SynthSpec {
            duration_seconds: 0.1,
            amplitude: 0.5,
            ..pure_spec(SynthSource::Waveform(Waveform::Sine), 440.0)
        };
        let center = synthesize(&base).expect("center");
        for frame in 0..center.len() / 2 {
            assert!((center[frame * 2] - center[frame * 2 + 1]).abs() < 1.0e-6);
        }

        let left = synthesize(&SynthSpec {
            pan: -1.0,
            ..base.clone()
        })
        .expect("left");
        for frame in 0..left.len() / 2 {
            assert_eq!(left[frame * 2 + 1], 0.0);
        }
        assert!(left.iter().step_by(2).any(|sample| sample.abs() > 0.1));

        let right = synthesize(&SynthSpec {
            pan: 1.0,
            ..base.clone()
        })
        .expect("right");
        for frame in 0..right.len() / 2 {
            assert_eq!(right[frame * 2], 0.0);
        }
        assert!(right
            .iter()
            .skip(1)
            .step_by(2)
            .any(|sample| sample.abs() > 0.1));

        let half_right = synthesize(&SynthSpec {
            pan: 0.5,
            ..base
        })
        .expect("half right");
        for frame in 0..half_right.len() / 2 {
            let expected_left = half_right[frame * 2 + 1] * 0.5;
            assert!((half_right[frame * 2] - expected_left).abs() < 1.0e-5);
        }
    }

    #[test]
    fn synthesis_sine_frequency_sweep_and_envelope_behave_as_documented() {
        let sine = synthesize(&pure_spec(SynthSource::Waveform(Waveform::Sine), 440.0))
            .expect("sine");
        let mut crossings = 0usize;
        for frame in 1..sine.len() / 2 {
            let previous = sine[(frame - 1) * 2];
            let current = sine[frame * 2];
            if previous * current < 0.0 {
                crossings += 1;
            }
        }
        assert!(
            (876..=884).contains(&crossings),
            "expected about 880 zero crossings for 440 Hz in 1 s, got {crossings}"
        );

        let sweep_spec = SynthSpec {
            end_frequency_hz: Some(400.0),
            ..pure_spec(SynthSource::Waveform(Waveform::Sine), 100.0)
        };
        let sweep = synthesize(&sweep_spec).expect("sweep");
        let half = (sweep.len() / 2) / 2;
        let count_crossings = |start: usize, end: usize| {
            let mut count = 0usize;
            for frame in (start + 1)..end {
                let previous = sweep[(frame - 1) * 2];
                let current = sweep[frame * 2];
                if previous * current < 0.0 {
                    count += 1;
                }
            }
            count
        };
        let first_half = count_crossings(0, half);
        let second_half = count_crossings(half, sweep.len() / 2);
        assert!(
            second_half > first_half + 80,
            "linear sweep should rise in frequency: first {first_half}, second {second_half}"
        );

        let enveloped = SynthSpec {
            duration_seconds: 1.0,
            attack_seconds: 0.1,
            decay_seconds: 0.1,
            sustain_level: 0.5,
            release_seconds: 0.2,
            amplitude: 1.0,
            ..pure_spec(SynthSource::Waveform(Waveform::Sine), 100.0)
        };
        let output = synthesize(&enveloped).expect("enveloped");
        let window_peak = |start_seconds: f64, end_seconds: f64| {
            let start = (start_seconds * 48_000.0) as usize;
            let end = (end_seconds * 48_000.0) as usize;
            let mut peak = 0.0f32;
            for frame in start..end {
                peak = peak.max(output[frame * 2].abs());
            }
            peak
        };
        assert_eq!(output[0], 0.0);
        assert!(window_peak(0.04, 0.06) < 0.7);
        assert!(window_peak(0.095, 0.125) > 0.85);
        let sustain_peak = window_peak(0.5, 0.7);
        assert!(sustain_peak > 0.4 && sustain_peak < 0.55);
        let release_peak = window_peak(0.92, 0.96);
        assert!(release_peak < 0.25);
        let last = output[output.len() - 2].abs();
        assert!(last < 0.01, "last sample should be near zero, got {last}");
        assert!(output.iter().all(|sample| sample.abs() <= 1.0));
    }

    #[test]
    fn sfx_presets_are_nonzero_bounded_and_deterministic() {
        for preset in [
            SfxPreset::Kick,
            SfxPreset::Snare,
            SfxPreset::HiHat,
            SfxPreset::Riser,
            SfxPreset::Impact,
        ] {
            let spec = SynthSpec {
                source: SynthSource::Preset(preset),
                duration_seconds: 0.5,
                seed: 7,
                ..SynthSpec::default()
            };
            let first = synthesize(&spec).expect("preset synth");
            let second = synthesize(&spec).expect("preset repeat");
            assert_eq!(first, second, "preset {preset:?} must be deterministic");
            assert_eq!(first.len(), 24_000 * 2);
            assert!(first.iter().all(|sample| sample.is_finite()));
            let peak = first
                .iter()
                .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            assert!(peak > 0.02 && peak <= 1.0, "preset {preset:?} peak {peak}");
            let energy = first.iter().map(|sample| f64::from(*sample).powi(2)).sum::<f64>();
            assert!(energy > 0.01, "preset {preset:?} should carry energy");
            // Both channels carry signal when centered (except HiHat noise may
            // still be signed, so check absolute energy per channel).
            let left_energy = first
                .iter()
                .step_by(2)
                .map(|sample| f64::from(*sample).powi(2))
                .sum::<f64>();
            let right_energy = first
                .iter()
                .skip(1)
                .step_by(2)
                .map(|sample| f64::from(*sample).powi(2))
                .sum::<f64>();
            assert!(left_energy > 0.005 && right_energy > 0.005);
        }

        // Noise-based presets change with the seed.
        for preset in [SfxPreset::Snare, SfxPreset::HiHat, SfxPreset::Riser, SfxPreset::Impact] {
            let spec = SynthSpec {
                source: SynthSource::Preset(preset),
                duration_seconds: 0.3,
                seed: 11,
                ..SynthSpec::default()
            };
            let other = SynthSpec {
                seed: 12,
                ..spec.clone()
            };
            assert_ne!(
                synthesize(&spec).expect("seed 11"),
                synthesize(&other).expect("seed 12"),
                "preset {preset:?} should use the seed"
            );
        }
    }

    #[test]
    fn synthesis_validates_specs_and_bounds_output() {
        let base = pure_spec(SynthSource::Waveform(Waveform::Sine), 440.0);
        assert!(synthesize(&SynthSpec {
            duration_seconds: 0.005,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            duration_seconds: 31.0,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            duration_seconds: f32::NAN,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            frequency_hz: 0.5,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            frequency_hz: 20_001.0,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            end_frequency_hz: Some(0.5),
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            end_frequency_hz: Some(20_001.0),
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            amplitude: 1.1,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            attack_seconds: -0.1,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            decay_seconds: 31.0,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            release_seconds: f32::INFINITY,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            sustain_level: 1.5,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            pan: -1.1,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            sample_rate: 7_999,
            ..base.clone()
        })
        .is_err());
        assert!(synthesize(&SynthSpec {
            sample_rate: 192_001,
            ..base.clone()
        })
        .is_err());

        // Lower boundary is valid; amplitude zero yields digital silence.
        let tiny = synthesize(&SynthSpec {
            duration_seconds: 0.01,
            sample_rate: 8_000,
            ..base.clone()
        })
        .expect("minimum bounds");
        assert_eq!(tiny.len(), 80 * 2);
        let muted = synthesize(&SynthSpec {
            amplitude: 0.0,
            ..base
        })
        .expect("zero amplitude");
        assert!(muted.iter().all(|sample| *sample == 0.0));

        // Maximum duration at a high sample rate stays within the frame cap
        // and produces a bounded stereo buffer.
        let fast = SynthSpec {
            source: SynthSource::Preset(SfxPreset::Kick),
            duration_seconds: 0.25,
            sample_rate: 192_000,
            ..SynthSpec::default()
        };
        let output = synthesize(&fast).expect("high-rate preset");
        assert_eq!(output.len(), 48_000 * 2);
        assert!(output.iter().all(|sample| sample.abs() <= 1.0));
    }

    #[test]
    fn timeline_buffer_conversion_clamps_and_sanitizes() {
        let buffer = to_timeline_buffer(
            &[
                0.0,
                1.0,
                -1.0,
                2.0,
                -2.0,
                f32::NAN,
                0.5,
                f32::INFINITY,
            ],
            48_000,
        );
        assert_eq!(buffer.sample_rate, 48_000);
        assert_eq!(buffer.channels, 2);
        assert_eq!(
            buffer.samples,
            vec![0, i16::MAX, -i16::MAX, i16::MAX, -i16::MAX, 0, 16_384, 0]
        );
    }

    #[test]
    fn default_spec_and_serde_round_trip() {
        let spec = SynthSpec::default();
        assert_eq!(spec.sample_rate, 48_000);
        assert_eq!(spec.frequency_hz, 440.0);
        assert_eq!(spec.source, SynthSource::Waveform(Waveform::Sine));
        let output = synthesize(&spec).expect("default synth");
        assert_eq!(output.len(), 48_000 * 2);

        let silence = analyze_audio(&vec![0.0f32; 48_000], 48_000, 2).expect("silence");
        let json = serde_json::to_value(&silence).expect("serialize analysis");
        assert!(json["integrated_lufs"].is_null());
        assert_eq!(json["peak_dbfs"], serde_json::json!(-120.0));
        let round_trip: super::AudioAnalysis =
            serde_json::from_value(json).expect("deserialize analysis");
        assert_eq!(round_trip, silence);
    }
}
#[cfg(test)]
mod mastering_tests {
    use super::{
        master_audio, normalize_to_lufs_mastering, CompressorBandConfig, MasteringConfig,
        MultibandCompressorConfig, TruePeakLimiterConfig,
    };

    fn sine(frequency: f64, amplitude: f64, seconds: f64, sample_rate: u32, channels: u16) -> Vec<f32> {
        let frames = (seconds * f64::from(sample_rate)).round() as usize;
        let mut out = Vec::with_capacity(frames * usize::from(channels));
        for frame in 0..frames {
            let t = frame as f64 / f64::from(sample_rate);
            let value = (amplitude * (std::f64::consts::TAU * frequency * t).sin()) as f32;
            for _ in 0..channels {
                out.push(value);
            }
        }
        out
    }

    fn rms(samples: &[f32], channels: usize) -> f64 {
        let mut sum = 0.0f64;
        for sample in samples {
            let value = f64::from(*sample);
            sum += value * value;
        }
        if samples.is_empty() {
            0.0
        } else {
            (sum / samples.len() as f64).sqrt() * (channels as f64).sqrt()
        }
    }

    fn catmull(x0: f64, x1: f64, x2: f64, x3: f64, t: f64) -> f64 {
        let a = -0.5 * x0 + 1.5 * x1 - 1.5 * x2 + 0.5 * x3;
        let b = x0 - 2.5 * x1 + 2.0 * x2 - 0.5 * x3;
        let c = -0.5 * x0 + 0.5 * x2;
        a * t * t * t + b * t * t + c * t + x1
    }

    fn true_peak_4x(samples: &[f32], channels: usize) -> f64 {
        let frames = samples.len() / channels;
        let mut peak = 0.0f64;
        for channel in 0..channels {
            for frame in 0..frames {
                let x1 = f64::from(samples[frame * channels + channel]);
                peak = peak.max(x1.abs());
                if frame + 1 < frames {
                    let x0 = f64::from(samples[frame.saturating_sub(1) * channels + channel]);
                    let x2 = f64::from(samples[(frame + 1) * channels + channel]);
                    let x3 = f64::from(samples[(frame + 2).min(frames - 1) * channels + channel]);
                    for step in 1..4 {
                        let value = catmull(x0, x1, x2, x3, step as f64 * 0.25);
                        peak = peak.max(value.abs());
                    }
                }
            }
        }
        peak
    }

    #[test]
    fn true_peak_limiter_never_exceeds_ceiling_at_4x() {
        let sample_rate = 48_000u32;
        let frames = 48_000usize;
        let mut samples: Vec<f32> = (0..frames)
            .map(|n| {
                (2.0 * (std::f64::consts::TAU * 12_000.0 * n as f64 / 48_000.0
                    + std::f64::consts::FRAC_PI_4)
                    .sin()) as f32
            })
            .collect();
        let sample_peak_before = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(sample_peak_before > 1.4);
        let mut config = MasteringConfig::default();
        config.multiband_compressor.enabled = false;
        config.true_peak_limiter.ceiling_dbfs = -1.0;
        let report = master_audio(&mut samples, sample_rate, 1, &config).expect("limit");
        let ceiling = 10f64.powf(-1.0 / 20.0);
        let peak_4x = true_peak_4x(&samples, 1);
        assert!(
            peak_4x <= ceiling + 2e-4,
            "4x true peak {peak_4x} exceeds ceiling {ceiling}"
        );
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(f64::from(peak) <= ceiling + 1e-6, "sample peak {peak} exceeds {ceiling}");
        assert!(report.limiter_max_reduction_db > 0.5);
        assert!(report.peak_dbfs_after <= -0.99);
        assert!(samples.iter().all(|s| s.is_finite()));

        // Stereo extreme input is clamped to the ceiling without NaN.
        let mut extreme = vec![0.0f32; 4_000];
        for pair in extreme.chunks_exact_mut(2) {
            pair[0] = 10.0;
            pair[1] = -10.0;
        }
        extreme[10] = f32::NAN;
        extreme[11] = f32::INFINITY;
        let report = master_audio(&mut extreme, sample_rate, 2, &config).expect("extreme");
        let ceiling_f32 = ceiling as f32;
        assert!(extreme.iter().all(|s| s.is_finite()));
        assert!(extreme.iter().all(|s| s.abs() <= ceiling_f32));
        assert!(true_peak_4x(&extreme, 2) <= ceiling + 2e-4);
        assert!(report.peak_dbfs_after <= -0.99);
    }

    #[test]
    fn multiband_compressor_reduces_dynamics_and_lufs() {
        let sample_rate = 48_000u32;
        let segment = 48_000usize;
        let mut samples = sine(440.0, 0.9, 1.0, sample_rate, 1);
        samples.extend(sine(440.0, 0.15, 1.0, sample_rate, 1));
        let before_loud = rms(&samples[4_800..segment], 1);
        let before_quiet = rms(&samples[segment + 4_800..segment * 2], 1);
        let ratio_before = before_loud / before_quiet;
        assert!((ratio_before - 6.0).abs() < 0.1, "ratio before {ratio_before}");

        let band = CompressorBandConfig {
            threshold_db: -30.0,
            ratio: 8.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            makeup_db: 0.0,
        };
        let mut config = MasteringConfig::default();
        config.multiband_compressor = MultibandCompressorConfig {
            enabled: true,
            low_crossover_hz: 200.0,
            high_crossover_hz: 2_000.0,
            bands: [band; 3],
        };
        config.true_peak_limiter.ceiling_dbfs = -0.5;
        let report = master_audio(&mut samples, sample_rate, 1, &config).expect("compress");
        let after_loud = rms(&samples[4_800..segment], 1);
        let after_quiet = rms(&samples[segment + 4_800..segment * 2], 1);
        let ratio_after = after_loud / after_quiet;
        assert!(
            ratio_after < ratio_before * 0.7,
            "dynamics not compressed: before {ratio_before}, after {ratio_after}"
        );
        assert!(report.max_gain_reduction_db > 1.0);
        assert!(report.average_gain_reduction_db > 0.0);
        assert!(report.max_gain_reduction_db >= report.average_gain_reduction_db);
        let (before, after) = (
            report.lufs_before.expect("before lufs"),
            report.lufs_after.expect("after lufs"),
        );
        assert!(after < before - 1.0, "LUFS should drop without makeup: {before} -> {after}");
        assert!(samples.iter().all(|s| s.is_finite()));
        let ceiling = 10f64.powf(-0.5 / 20.0);
        assert!(true_peak_4x(&samples, 1) <= ceiling + 2e-4);

        // Makeup gain restores level while still reducing dynamics.
        let mut boosted = sine(440.0, 0.9, 1.0, sample_rate, 1);
        boosted.extend(sine(440.0, 0.15, 1.0, sample_rate, 1));
        let mut boosted_config = config.clone();
        for b in &mut boosted_config.multiband_compressor.bands {
            b.makeup_db = 12.0;
        }
        let report_boosted = master_audio(&mut boosted, sample_rate, 1, &boosted_config)
            .expect("compressed with makeup");
        assert!(report_boosted.lufs_after.expect("lufs") > report.lufs_after.expect("lufs"));
    }

    #[test]
    fn target_lufs_is_hit_when_limiter_not_blocking() {
        let sample_rate = 48_000u32;
        let mut samples = sine(440.0, 0.05, 2.0, sample_rate, 1);
        let mut config = MasteringConfig::default();
        config.multiband_compressor.enabled = false;
        config.target_lufs = Some(-20.0);
        let report = master_audio(&mut samples, sample_rate, 1, &config).expect("normalize");
        assert!(report.target_reached, "target not reached: {report:?}");
        let after = report.lufs_after.expect("lufs after");
        assert!((after - (-20.0)).abs() <= 0.1, "after lufs {after}");
        assert_eq!(report.limiter_max_reduction_db, 0.0);
        assert!(samples.iter().all(|s| s.is_finite()));

        let mut samples = sine(440.0, 0.05, 2.0, sample_rate, 2);
        config.target_lufs = Some(-18.0);
        let report = master_audio(&mut samples, sample_rate, 2, &config).expect("stereo");
        assert!(report.target_reached, "stereo target not reached: {report:?}");
        assert!((report.lufs_after.expect("stereo lufs") - (-18.0)).abs() <= 0.1);

        // normalize_to_lufs_mastering sets target and ceiling and validates.
        let mut samples = sine(440.0, 0.05, 2.0, sample_rate, 1);
        let mut base = MasteringConfig::default();
        base.multiband_compressor.enabled = false;
        let report = normalize_to_lufs_mastering(&mut samples, sample_rate, 1, -20.0, -1.0, &base)
            .expect("normalize mastering");
        assert!(report.target_reached);
        assert_eq!(report.config.as_ref().expect("config").target_lufs, Some(-20.0));
        assert_eq!(
            report.config.as_ref().expect("config").true_peak_limiter.ceiling_dbfs,
            -1.0
        );
        let mut invalid = sine(440.0, 0.05, 1.0, sample_rate, 1);
        assert!(normalize_to_lufs_mastering(&mut invalid, sample_rate, 1, -4.0, -1.0, &base).is_err());
        assert!(normalize_to_lufs_mastering(&mut invalid, sample_rate, 1, -14.0, 0.5, &base).is_err());
    }

    #[test]
    fn mastering_is_deterministic_and_sanitizes_non_finite_samples() {
        let sample_rate = 48_000u32;
        let build = || {
            let mut left = sine(220.0, 0.7, 1.0, sample_rate, 1);
            let right = sine(660.0, 0.25, 1.0, sample_rate, 1);
            let mut stereo = Vec::with_capacity(left.len() * 2);
            for (index, (l, r)) in left.drain(..).zip(right).enumerate() {
                if index == 100 {
                    stereo.push(f32::NAN);
                    stereo.push(f32::NEG_INFINITY);
                } else {
                    stereo.push(l);
                    stereo.push(r);
                }
            }
            stereo
        };
        let config = MasteringConfig {
            true_peak_limiter: TruePeakLimiterConfig {
                ceiling_dbfs: -1.5,
                lookahead_ms: 4.0,
                release_ms: 60.0,
                oversample: 4,
            },
            multiband_compressor: MultibandCompressorConfig {
                enabled: true,
                low_crossover_hz: 180.0,
                high_crossover_hz: 1_800.0,
                bands: [CompressorBandConfig {
                    threshold_db: -20.0,
                    ratio: 3.0,
                    attack_ms: 8.0,
                    release_ms: 120.0,
                    makeup_db: 2.0,
                }; 3],
            },
            target_lufs: Some(-16.0),
            output_gain_db: 1.5,
        };
        let mut first = build();
        let mut second = build();
        let report_first = master_audio(&mut first, sample_rate, 2, &config).expect("first");
        let report_second = master_audio(&mut second, sample_rate, 2, &config).expect("second");
        assert_eq!(first, second);
        assert_eq!(report_first, report_second);
        assert!(first.iter().all(|s| s.is_finite()));
        assert!(first.iter().all(|s| s.abs() <= 10f32.powf(-1.5 / 20.0) + 1e-6));
        assert!(report_first.lufs_before.is_some());
        assert!(report_first.lufs_after.is_some());
        assert!(report_first.peak_dbfs_before.is_finite());
        assert!(report_first.peak_dbfs_after.is_finite());
        assert!(report_first.max_gain_reduction_db.is_finite());
        assert!(report_first.average_gain_reduction_db.is_finite());
        assert!(report_first.limiter_max_reduction_db.is_finite());
        assert_eq!(report_first.config, Some(config));
        assert!(true_peak_4x(&first, 2) <= 10f64.powf(-1.5 / 20.0) + 2e-4);

        // NaN-only and empty buffers stay finite/correct.
        let mut nan_buffer = vec![f32::NAN, f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        let report = master_audio(&mut nan_buffer, sample_rate, 2, &MasteringConfig::default())
            .expect("nan buffer");
        assert!(nan_buffer.iter().all(|s| *s == 0.0));
        assert_eq!(report.lufs_before, None);
        assert_eq!(report.lufs_after, None);
        assert!(!report.target_reached);
        let mut empty: Vec<f32> = Vec::new();
        let report = master_audio(&mut empty, sample_rate, 1, &MasteringConfig::default())
            .expect("empty");
        assert_eq!(report.peak_dbfs_before, super::ANALYSIS_DBFS_FLOOR);
        assert!(!report.target_reached);
    }

    #[test]
    fn mastering_validation_and_output_gain() {
        let base = MasteringConfig::default();
        let parsed: MasteringConfig = serde_json::from_str("{}").expect("default config");
        assert_eq!(parsed, base);
        let json = serde_json::to_value(&base).expect("serialize config");
        assert_eq!(json["true_peak_limiter"]["ceiling_dbfs"], -1.0);
        assert_eq!(json["true_peak_limiter"]["lookahead_ms"], 5.0);
        assert_eq!(json["true_peak_limiter"]["release_ms"], 80.0);
        assert_eq!(json["true_peak_limiter"]["oversample"], 4);
        assert_eq!(json["multiband_compressor"]["low_crossover_hz"], 200.0);
        assert_eq!(json["multiband_compressor"]["high_crossover_hz"], 2000.0);
        assert_eq!(json["multiband_compressor"]["bands"].as_array().map(Vec::len), Some(3));

        let mut samples = sine(440.0, 0.1, 0.5, 48_000, 1);
        let mut config = base.clone();
        config.multiband_compressor.enabled = false;
        config.output_gain_db = 6.0;
        let peak_before = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let report = master_audio(&mut samples, 48_000, 1, &config).expect("gain");
        let peak_after = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let expected = f64::from(peak_before) * 10f64.powf(6.0 / 20.0);
        assert!((f64::from(peak_after) - expected).abs() < 1e-4);
        assert_eq!(report.limiter_max_reduction_db, 0.0);

        let mut bad = sine(440.0, 0.1, 0.1, 48_000, 1);
        assert!(master_audio(&mut bad, 0, 1, &base).is_err());
        assert!(master_audio(&mut bad, 48_000, 0, &base).is_err());
        assert!(master_audio(&mut bad, 48_000, 3, &base).is_err());
        assert!(master_audio(&mut [0.0; 3], 48_000, 2, &base).is_err());

        let check = |mutate: &dyn Fn(&mut MasteringConfig), sample_rate: u32| {
            let mut cfg = base.clone();
            mutate(&mut cfg);
            let mut buffer = sine(440.0, 0.1, 0.1, sample_rate, 1);
            assert!(master_audio(&mut buffer, sample_rate, 1, &cfg).is_err());
        };
        check(&|c| c.true_peak_limiter.ceiling_dbfs = f32::NAN, 48_000);
        check(&|c| c.true_peak_limiter.ceiling_dbfs = -25.0, 48_000);
        check(&|c| c.true_peak_limiter.lookahead_ms = -1.0, 48_000);
        check(&|c| c.true_peak_limiter.release_ms = 0.0, 48_000);
        check(&|c| c.true_peak_limiter.oversample = 2, 48_000);
        check(&|c| c.multiband_compressor.low_crossover_hz = 10.0, 48_000);
        check(&|c| c.multiband_compressor.high_crossover_hz = 200.0, 48_000);
        check(&|c| c.multiband_compressor.high_crossover_hz = 5_000.0, 8_000);
        check(&|c| c.multiband_compressor.bands[1].threshold_db = -70.0, 48_000);
        check(&|c| c.multiband_compressor.bands[0].ratio = 0.5, 48_000);
        check(&|c| c.multiband_compressor.bands[2].attack_ms = -1.0, 48_000);
        check(&|c| c.multiband_compressor.bands[0].release_ms = 0.0, 48_000);
        check(&|c| c.multiband_compressor.bands[1].makeup_db = 30.0, 48_000);
        check(&|c| c.target_lufs = Some(-80.0), 48_000);
        check(&|c| c.output_gain_db = 100.0, 48_000);
    }
}

