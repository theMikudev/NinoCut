//! Deterministic music sequencer and arranger (\`ninocut.music/v1\`).
//!
//! The score is a serializable JSON document. Rendering is pure Rust and
//! deterministic: note voices have independent phase accumulators, noise uses
//! an explicit per-note SplitMix64 seed derived from the instrument seed and
//! the note's index, and effects use fixed delay-line tunings.
//!
//! # Timing
//!
//! One beat is one quarter note, so \`seconds_per_beat = 60 / tempo_bpm\`.
//! A bar lasts \`numerator * 4 / denominator\` beats. All conversions use the
//! score's exact JSON values in \`f64\` without accumulated drift:
//!
//! - note start sample = \`round(start_beat * 60 * sample_rate / tempo_bpm)\`
//!   (round half away from zero)
//! - note length samples = \`max(1, round(duration_beats * 60 * sample_rate /
//!   tempo_bpm))\`
//! - score frames = \`max(1, round(duration_seconds * sample_rate))\`
//!
//! # Mixing
//!
//! Per-note pan, track pan and master pan use linear balance: pan \`0\` is
//! centered, \`-1\` is full left and \`+1\` is full right. A track is audible
//! when it is not muted and either no track is soloed or the track itself is
//! soloed. Output is clamped to \`[-1, 1]\`.

use std::collections::HashSet;
use std::f64::consts::TAU;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::{EngineError, EngineResult};

/// Music score schema identifier.
pub const MUSIC_SCHEMA: &str = "ninocut.music/v1";
/// Minimum supported tempo.
pub const MUSIC_MIN_TEMPO_BPM: f64 = 20.0;
/// Maximum supported tempo.
pub const MUSIC_MAX_TEMPO_BPM: f64 = 400.0;
/// Minimum supported sample rate.
pub const MUSIC_MIN_SAMPLE_RATE: u32 = 8_000;
/// Maximum supported sample rate.
pub const MUSIC_MAX_SAMPLE_RATE: u32 = 192_000;
/// Default sample rate (48 kHz).
pub const MUSIC_DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Maximum score duration in seconds.
pub const MUSIC_MAX_DURATION_SECONDS: f64 = 120.0;
/// Maximum number of tracks.
pub const MUSIC_MAX_TRACKS: usize = 64;
/// Maximum number of notes across all tracks.
pub const MUSIC_MAX_NOTES: usize = 100_000;

fn default_music_schema() -> String {
    MUSIC_SCHEMA.to_string()
}

fn default_music_sample_rate() -> u32 {
    MUSIC_DEFAULT_SAMPLE_RATE
}

fn default_master_gain() -> f32 {
    1.0
}

fn default_track_gain() -> f32 {
    1.0
}

fn default_velocity() -> f32 {
    0.8
}

fn default_fm_ratio() -> f32 {
    2.0
}

fn default_fm_index() -> f32 {
    2.0
}

/// Time signature. The denominator must be a power of two from 1 to 32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeSignature {
    pub numerator: u32,
    pub denominator: u32,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
        }
    }
}

/// ADSR envelope with per-instrument output level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdsrEnvelope {
    pub attack_seconds: f32,
    pub decay_seconds: f32,
    pub sustain_level: f32,
    pub release_seconds: f32,
    pub level: f32,
}

impl Default for AdsrEnvelope {
    fn default() -> Self {
        Self {
            attack_seconds: 0.01,
            decay_seconds: 0.1,
            sustain_level: 0.7,
            release_seconds: 0.1,
            level: 0.8,
        }
    }
}

/// Optional per-voice state-variable lowpass filter.
///
/// \`resonance\` is normalized to \`0..=1\` and maps to \`Q = 0.707 + 9.293 *
/// resonance\`. The effective cutoff is clamped to \`0.45 * sample_rate\` during
/// synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterConfig {
    pub cutoff_hz: f32,
    pub resonance: f32,
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            cutoff_hz: 8_000.0,
            resonance: 0.0,
        }
    }
}

/// Instrument kind. FM parameters are carried inline.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentKind {
    Sine,
    Triangle,
    Saw,
    Square,
    Noise,
    Fm {
        #[serde(default = "default_fm_ratio")]
        ratio: f32,
        #[serde(default = "default_fm_index")]
        index: f32,
    },
    Pluck,
    Kick,
    Snare,
    HiHat,
    Clap,
    Tom,
    Riser,
}

impl InstrumentKind {
    /// Canonical snake_case name matching the JSON representation.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Sine => "sine",
            Self::Triangle => "triangle",
            Self::Saw => "saw",
            Self::Square => "square",
            Self::Noise => "noise",
            Self::Fm { .. } => "fm",
            Self::Pluck => "pluck",
            Self::Kick => "kick",
            Self::Snare => "snare",
            Self::HiHat => "hi_hat",
            Self::Clap => "clap",
            Self::Tom => "tom",
            Self::Riser => "riser",
        }
    }
}

/// Instrument configuration for a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstrumentConfig {
    pub kind: InstrumentKind,
    #[serde(default)]
    pub adsr: AdsrEnvelope,
    #[serde(default)]
    pub filter: Option<FilterConfig>,
    #[serde(default)]
    pub noise_seed: u64,
}

impl InstrumentConfig {
    fn new(kind: InstrumentKind) -> Self {
        Self {
            kind,
            adsr: AdsrEnvelope::default(),
            filter: None,
            noise_seed: 0,
        }
    }
}

/// Deterministic feedback delay effect applied to a track.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DelayEffect {
    pub time_seconds: f32,
    pub feedback: f32,
    pub mix: f32,
}

impl Default for DelayEffect {
    fn default() -> Self {
        Self {
            time_seconds: 0.3,
            feedback: 0.35,
            mix: 0.25,
        }
    }
}

/// Deterministic four-comb, two-allpass Schroeder reverb applied to a track.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReverbEffect {
    pub room_size: f32,
    pub damping: f32,
    pub mix: f32,
}

impl Default for ReverbEffect {
    fn default() -> Self {
        Self {
            room_size: 0.6,
            damping: 0.4,
            mix: 0.25,
        }
    }
}

/// A single note. Exactly one of \`midi\` or \`frequency_hz\` must be set.
///
/// \`detune\` is expressed in cents (100 cents = one semitone).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicNote {
    #[serde(default)]
    pub midi: Option<f32>,
    #[serde(default)]
    pub frequency_hz: Option<f32>,
    pub start_beat: f64,
    pub duration_beats: f64,
    #[serde(default = "default_velocity")]
    pub velocity: f32,
    #[serde(default)]
    pub pan: Option<f32>,
    #[serde(default)]
    pub detune: Option<f32>,
}

/// A sequenced track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicTrack {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub instrument: InstrumentConfig,
    #[serde(default = "default_track_gain")]
    pub gain: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub notes: Vec<MusicNote>,
    #[serde(default)]
    pub delay: Option<DelayEffect>,
    #[serde(default)]
    pub reverb: Option<ReverbEffect>,
}

/// Serializable music score (\`ninocut.music/v1\`).
///
/// Exactly one of \`bars\` or \`duration_seconds\` must be set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicScore {
    #[serde(default = "default_music_schema")]
    pub schema: String,
    pub tempo_bpm: f64,
    #[serde(default)]
    pub time_signature: TimeSignature,
    #[serde(default)]
    pub bars: Option<u32>,
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    #[serde(default = "default_music_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_master_gain")]
    pub master_gain: f32,
    #[serde(default)]
    pub master_pan: f32,
    #[serde(default)]
    pub tracks: Vec<MusicTrack>,
}

/// Rendered stereo audio.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicRender {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples_f32: Vec<f32>,
    pub duration_seconds: f64,
    pub peak: f32,
    pub clipped_samples: usize,
    pub tracks_rendered: usize,
}

impl MusicRender {
    /// Convert to interleaved PCM16 using the timeline mixer's rounding.
    #[must_use]
    pub fn to_pcm16(&self) -> Vec<i16> {
        self.samples_f32
            .iter()
            .map(|sample| {
                if !sample.is_finite() {
                    return 0i16;
                }
                (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
            })
            .collect()
    }
}

/// Metadata for one built-in instrument (used by CLI listings).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstrumentInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub defaults: InstrumentConfig,
}

static INSTRUMENTS: LazyLock<Vec<InstrumentInfo>> = LazyLock::new(|| {
    vec![
        InstrumentInfo {
            name: "sine",
            description: "Sine oscillator with ADSR and optional SVF lowpass.",
            defaults: InstrumentConfig::new(InstrumentKind::Sine),
        },
        InstrumentInfo {
            name: "triangle",
            description: "Triangle oscillator with ADSR and optional SVF lowpass.",
            defaults: InstrumentConfig::new(InstrumentKind::Triangle),
        },
        InstrumentInfo {
            name: "saw",
            description: "Sawtooth oscillator with ADSR and optional SVF lowpass.",
            defaults: InstrumentConfig::new(InstrumentKind::Saw),
        },
        InstrumentInfo {
            name: "square",
            description: "Square oscillator with ADSR and optional SVF lowpass.",
            defaults: InstrumentConfig::new(InstrumentKind::Square),
        },
        InstrumentInfo {
            name: "noise",
            description: "Seeded white noise with ADSR and optional SVF lowpass.",
            defaults: InstrumentConfig::new(InstrumentKind::Noise),
        },
        InstrumentInfo {
            name: "fm",
            description: "Two-operator FM: carrier phase modulated by ratio and index.",
            defaults: InstrumentConfig::new(InstrumentKind::Fm {
                ratio: 2.0,
                index: 2.0,
            }),
        },
        InstrumentInfo {
            name: "pluck",
            description: "Karplus-Strong plucked string with seeded excitation.",
            defaults: InstrumentConfig::new(InstrumentKind::Pluck),
        },
        InstrumentInfo {
            name: "kick",
            description: "Pitch-swept sine kick drum preset.",
            defaults: InstrumentConfig::new(InstrumentKind::Kick),
        },
        InstrumentInfo {
            name: "snare",
            description: "Seeded noise and tone snare drum preset.",
            defaults: InstrumentConfig::new(InstrumentKind::Snare),
        },
        InstrumentInfo {
            name: "hi_hat",
            description: "High-passed seeded noise hi-hat preset.",
            defaults: InstrumentConfig::new(InstrumentKind::HiHat),
        },
        InstrumentInfo {
            name: "clap",
            description: "Multi-burst seeded noise clap preset.",
            defaults: InstrumentConfig::new(InstrumentKind::Clap),
        },
        InstrumentInfo {
            name: "tom",
            description: "Pitch-swept tom preset tuned by the note pitch.",
            defaults: InstrumentConfig::new(InstrumentKind::Tom),
        },
        InstrumentInfo {
            name: "riser",
            description: "Rising sine/saw/noise riser preset spanning the note.",
            defaults: InstrumentConfig::new(InstrumentKind::Riser),
        },
    ]
});

/// List built-in instruments with descriptions and default configurations.
#[must_use]
pub fn music_instruments() -> &'static [InstrumentInfo] {
    INSTRUMENTS.as_slice()
}

struct ScorePlan {
    frames: usize,
    duration_seconds: f64,
}

fn validate_positive_finite(
    value: f64,
    min: f64,
    max: f64,
    name: &str,
) -> EngineResult<()> {
    if !value.is_finite() || value < min || value > max {
        return Err(EngineError::invalid(format!(
            "music score: {name} must be finite and within {min}..={max}"
        )));
    }
    Ok(())
}

fn validate_f32_range(value: f32, min: f32, max: f32, name: &str) -> EngineResult<()> {
    if !value.is_finite() || value < min || value > max {
        return Err(EngineError::invalid(format!(
            "music score: {name} must be finite and within {min}..={max}"
        )));
    }
    Ok(())
}

fn validate_instrument(instrument: &InstrumentConfig, context: &str) -> EngineResult<()> {
    let adsr = &instrument.adsr;
    for (name, value, max) in [
        ("attack_seconds", adsr.attack_seconds, 10.0),
        ("decay_seconds", adsr.decay_seconds, 10.0),
        ("release_seconds", adsr.release_seconds, 10.0),
    ] {
        validate_f32_range(value, 0.0, max, &format!("{context}: adsr {name}"))?;
    }
    validate_f32_range(adsr.sustain_level, 0.0, 1.0, &format!("{context}: adsr sustain_level"))?;
    validate_f32_range(adsr.level, 0.0, 1.0, &format!("{context}: adsr level"))?;
    if let Some(filter) = instrument.filter {
        validate_f32_range(filter.cutoff_hz, 20.0, 20_000.0, &format!("{context}: filter cutoff_hz"))?;
        validate_f32_range(filter.resonance, 0.0, 1.0, &format!("{context}: filter resonance"))?;
    }
    if let InstrumentKind::Fm { ratio, index } = instrument.kind {
        validate_f32_range(ratio, 0.01, 32.0, &format!("{context}: fm ratio"))?;
        validate_f32_range(index, 0.0, 20.0, &format!("{context}: fm index"))?;
    }
    Ok(())
}

fn validate_score_plan(score: &MusicScore) -> EngineResult<ScorePlan> {
    if score.schema != MUSIC_SCHEMA {
        return Err(EngineError::invalid(format!(
            "music score: schema must be {MUSIC_SCHEMA}, got {}",
            score.schema
        )));
    }
    validate_positive_finite(
        score.tempo_bpm,
        MUSIC_MIN_TEMPO_BPM,
        MUSIC_MAX_TEMPO_BPM,
        "tempo_bpm",
    )?;
    let time_signature = score.time_signature;
    if time_signature.numerator == 0 || time_signature.numerator > 16 {
        return Err(EngineError::invalid(
            "music score: time_signature numerator must be within 1..=16",
        ));
    }
    if !matches!(time_signature.denominator, 1 | 2 | 4 | 8 | 16 | 32) {
        return Err(EngineError::invalid(
            "music score: time_signature denominator must be one of 1, 2, 4, 8, 16, 32",
        ));
    }
    if score.sample_rate < MUSIC_MIN_SAMPLE_RATE || score.sample_rate > MUSIC_MAX_SAMPLE_RATE {
        return Err(EngineError::invalid(format!(
            "music score: sample_rate must be within {MUSIC_MIN_SAMPLE_RATE}..={MUSIC_MAX_SAMPLE_RATE}"
        )));
    }
    validate_f32_range(score.master_gain, 0.0, 4.0, "master_gain")?;
    validate_f32_range(score.master_pan, -1.0, 1.0, "master_pan")?;

    let duration_seconds = match (score.bars, score.duration_seconds) {
        (Some(_), Some(_)) => {
            return Err(EngineError::invalid(
                "music score: specify exactly one of bars or duration_seconds",
            ));
        }
        (None, None) => {
            return Err(EngineError::invalid(
                "music score: specify exactly one of bars or duration_seconds",
            ));
        }
        (Some(bars), None) => {
            if bars == 0 {
                return Err(EngineError::invalid(
                    "music score: bars must be at least 1",
                ));
            }
            let beats_per_bar = f64::from(time_signature.numerator) * 4.0
                / f64::from(time_signature.denominator);
            f64::from(bars) * beats_per_bar * 60.0 / score.tempo_bpm
        }
        (None, Some(duration)) => {
            if !duration.is_finite() || duration <= 0.0 {
                return Err(EngineError::invalid(
                    "music score: duration_seconds must be finite and positive",
                ));
            }
            duration
        }
    };
    if !duration_seconds.is_finite()
        || duration_seconds <= 0.0
        || duration_seconds > MUSIC_MAX_DURATION_SECONDS
    {
        return Err(EngineError::invalid(format!(
            "music score: duration_seconds must be finite and within >0..={MUSIC_MAX_DURATION_SECONDS}"
        )));
    }
    let frame_value = (duration_seconds * f64::from(score.sample_rate)).round();
    if !frame_value.is_finite() || frame_value < 1.0 {
        return Err(EngineError::invalid(
            "music score: score duration produces no sample frames",
        ));
    }
    let frames = frame_value as usize;
    if frames == 0 {
        return Err(EngineError::invalid(
            "music score: score duration produces no sample frames",
        ));
    }

    if score.tracks.len() > MUSIC_MAX_TRACKS {
        return Err(EngineError::invalid(format!(
            "music score: at most {MUSIC_MAX_TRACKS} tracks are supported"
        )));
    }
    let mut seen_ids = HashSet::new();
    let mut note_count = 0usize;
    for (track_index, track) in score.tracks.iter().enumerate() {
        let context = format!("track {track_index} ({})", track.id);
        if track.id.trim().is_empty() {
            return Err(EngineError::invalid(format!(
                "music score: track {track_index} id must not be empty"
            )));
        }
        if !seen_ids.insert(track.id.as_str()) {
            return Err(EngineError::invalid(format!(
                "music score: duplicate track id {}",
                track.id
            )));
        }
        validate_f32_range(track.gain, 0.0, 4.0, &format!("{context}: gain"))?;
        validate_f32_range(track.pan, -1.0, 1.0, &format!("{context}: pan"))?;
        validate_instrument(&track.instrument, &context)?;
        if let Some(delay) = track.delay {
            validate_f32_range(
                delay.time_seconds,
                0.001,
                5.0,
                &format!("{context}: delay time_seconds"),
            )?;
            validate_f32_range(
                delay.feedback,
                0.0,
                0.95,
                &format!("{context}: delay feedback"),
            )?;
            validate_f32_range(delay.mix, 0.0, 1.0, &format!("{context}: delay mix"))?;
        }
        if let Some(reverb) = track.reverb {
            validate_f32_range(
                reverb.room_size,
                0.0,
                1.0,
                &format!("{context}: reverb room_size"),
            )?;
            validate_f32_range(
                reverb.damping,
                0.0,
                1.0,
                &format!("{context}: reverb damping"),
            )?;
            validate_f32_range(reverb.mix, 0.0, 1.0, &format!("{context}: reverb mix"))?;
        }
        note_count = note_count.checked_add(track.notes.len()).ok_or_else(|| {
            EngineError::invalid("music score: note count overflow")
        })?;
        if note_count > MUSIC_MAX_NOTES {
            return Err(EngineError::invalid(format!(
                "music score: at most {MUSIC_MAX_NOTES} notes are supported"
            )));
        }
        for (note_index, note) in track.notes.iter().enumerate() {
            let note_context = format!("{context}: note {note_index}");
            match (note.midi, note.frequency_hz) {
                (Some(_), Some(_)) => {
                    return Err(EngineError::invalid(format!(
                        "{note_context}: specify exactly one of midi or frequency_hz"
                    )));
                }
                (None, None) => {
                    return Err(EngineError::invalid(format!(
                        "{note_context}: specify exactly one of midi or frequency_hz"
                    )));
                }
                (Some(midi), None) => {
                    validate_f32_range(midi, 0.0, 127.0, &format!("{note_context}: midi"))?;
                }
                (None, Some(frequency)) => {
                    validate_f32_range(
                        frequency,
                        1.0,
                        20_000.0,
                        &format!("{note_context}: frequency_hz"),
                    )?;
                }
            }
            if !note.start_beat.is_finite() || note.start_beat < 0.0 {
                return Err(EngineError::invalid(format!(
                    "{note_context}: start_beat must be finite and >= 0"
                )));
            }
            if !note.duration_beats.is_finite() || note.duration_beats <= 0.0 {
                return Err(EngineError::invalid(format!(
                    "{note_context}: duration_beats must be finite and > 0"
                )));
            }
            validate_f32_range(note.velocity, 0.0, 1.0, &format!("{note_context}: velocity"))?;
            if let Some(pan) = note.pan {
                validate_f32_range(pan, -1.0, 1.0, &format!("{note_context}: pan"))?;
            }
            if let Some(detune) = note.detune {
                validate_f32_range(
                    detune,
                    -1_200.0,
                    1_200.0,
                    &format!("{note_context}: detune"),
                )?;
            }
        }
    }
    Ok(ScorePlan {
        frames,
        duration_seconds: frames as f64 / f64::from(score.sample_rate),
    })
}

/// Validate a score against the \`ninocut.music/v1\` schema and engine bounds.
pub fn validate_score(score: &MusicScore) -> EngineResult<()> {
    validate_score_plan(score).map(|_| ())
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

fn linear_pan(pan: f32) -> (f64, f64) {
    let pan = f64::from(pan);
    if pan > 0.0 {
        ((1.0 - pan).max(0.0), 1.0)
    } else if pan < 0.0 {
        (1.0, (1.0 + pan).max(0.0))
    } else {
        (1.0, 1.0)
    }
}

fn beat_to_samples(beats: f64, tempo_bpm: f64, sample_rate: u32) -> f64 {
    beats * 60.0 * f64::from(sample_rate) / tempo_bpm
}

fn midi_to_frequency(midi: f32) -> f64 {
    440.0 * 2f64.powf((f64::from(midi) - 69.0) / 12.0)
}

fn note_frequency(note: &MusicNote) -> f64 {
    let base = match (note.midi, note.frequency_hz) {
        (Some(midi), _) => midi_to_frequency(midi),
        (None, Some(frequency)) => f64::from(frequency),
        _ => 440.0,
    };
    let detune = note.detune.map_or(0.0, f64::from);
    base * 2f64.powf(detune / 1_200.0)
}

fn adsr_value(t: f64, total: f64, adsr: &AdsrEnvelope) -> f64 {
    let attack = f64::from(adsr.attack_seconds);
    let decay = f64::from(adsr.decay_seconds);
    let sustain = f64::from(adsr.sustain_level);
    let release = f64::from(adsr.release_seconds);
    let level = if attack > 0.0 && t < attack {
        t / attack
    } else if decay > 0.0 && t < attack + decay {
        1.0 - (1.0 - sustain) * ((t - attack) / decay)
    } else {
        sustain
    };
    let level = level.clamp(0.0, 1.0);
    let release_gain = if release > 0.0 {
        ((total - t) / release).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (level * release_gain * f64::from(adsr.level)).clamp(0.0, 1.0)
}

struct KarplusState {
    buf: Vec<f64>,
    idx: usize,
}

impl KarplusState {
    fn new(frequency: f64, fs: f64, rng: &mut SplitMix64) -> Self {
        let length = (fs / frequency.max(1.0)).round().clamp(2.0, 96_000.0) as usize;
        let mut buf = Vec::with_capacity(length);
        for _ in 0..length {
            buf.push(rng.next_bipolar());
        }
        Self { buf, idx: 0 }
    }

    fn next(&mut self) -> f64 {
        let current = self.buf[self.idx];
        let next_index = if self.idx + 1 >= self.buf.len() {
            0
        } else {
            self.idx + 1
        };
        let filtered = 0.5 * (current + self.buf[next_index]) * 0.996;
        self.buf[self.idx] = if filtered.is_finite() {
            filtered.clamp(-4.0, 4.0)
        } else {
            0.0
        };
        self.idx = next_index;
        current
    }
}

struct Voice {
    kind: InstrumentKind,
    frequency: f64,
    phase: f64,
    rng: SplitMix64,
    karplus: Option<KarplusState>,
    previous_noise: f64,
    high_pass_state: f64,
    filter: Option<(f64, f64, f64, f64, f64)>, // g, k, a1, a2, a3
    svf_ic1: f64,
    svf_ic2: f64,
}

impl Voice {
    fn new(
        kind: InstrumentKind,
        frequency: f64,
        seed: u64,
        fs: f64,
        filter: Option<FilterConfig>,
    ) -> Self {
        let mut rng = SplitMix64::new(seed);
        let karplus = if matches!(kind, InstrumentKind::Pluck) {
            Some(KarplusState::new(frequency, fs, &mut rng))
        } else {
            None
        };
        let filter_params = filter.map(|config| {
            let cutoff = f64::from(config.cutoff_hz).clamp(10.0, fs * 0.45);
            let q = 0.707 + f64::from(config.resonance) * 9.293;
            let g = (std::f64::consts::PI * cutoff / fs).tan();
            let k = 1.0 / q;
            let a1 = 1.0 / (1.0 + g * (g + k));
            let a2 = g * a1;
            let a3 = g * a2;
            (g, k, a1, a2, a3)
        });
        Self {
            kind,
            frequency,
            phase: 0.0,
            rng,
            karplus,
            previous_noise: 0.0,
            high_pass_state: 0.0,
            filter: filter_params,
            svf_ic1: 0.0,
            svf_ic2: 0.0,
        }
    }

    fn advance_phase(&mut self, frequency: f64, fs: f64) {
        self.phase += frequency / fs;
        if self.phase >= 1.0 || self.phase < 0.0 {
            self.phase -= self.phase.floor();
        }
    }

    fn next_sample(&mut self, t: f64, duration: f64, fs: f64) -> f64 {
        let phase = self.phase;
        let raw = match self.kind {
            InstrumentKind::Sine => {
                self.advance_phase(self.frequency, fs);
                (TAU * phase).sin()
            }
            InstrumentKind::Triangle => {
                self.advance_phase(self.frequency, fs);
                4.0 * (phase - 0.5).abs() - 1.0
            }
            InstrumentKind::Saw => {
                self.advance_phase(self.frequency, fs);
                2.0 * phase - 1.0
            }
            InstrumentKind::Square => {
                self.advance_phase(self.frequency, fs);
                if phase < 0.5 { 1.0 } else { -1.0 }
            }
            InstrumentKind::Noise => {
                self.advance_phase(self.frequency, fs);
                self.rng.next_bipolar()
            }
            InstrumentKind::Fm { ratio, index } => {
                self.advance_phase(self.frequency, fs);
                let modulator = (TAU * f64::from(ratio) * phase).sin();
                (TAU * phase + f64::from(index) * modulator).sin()
            }
            InstrumentKind::Pluck => {
                self.advance_phase(self.frequency, fs);
                match &mut self.karplus {
                    Some(state) => state.next(),
                    None => 0.0,
                }
            }
            InstrumentKind::Kick => {
                let frequency = 45.0 + 115.0 * (-t / 0.035).exp();
                self.advance_phase(frequency, fs);
                (TAU * phase).sin()
                    * (1.0 - (-t / 0.0008).exp())
                    * (-t / 0.12).exp()
                    * 0.95
            }
            InstrumentKind::Snare => {
                self.advance_phase(self.frequency, fs);
                let noise = self.rng.next_bipolar();
                let attack = 1.0 - (-t / 0.0005).exp();
                (0.55 * noise * (-t / 0.10).exp()
                    + 0.30 * (TAU * 185.0 * t).sin() * (-t / 0.045).exp()
                    + 0.12 * (TAU * 330.0 * t).sin() * (-t / 0.03).exp())
                    * attack
            }
            InstrumentKind::HiHat => {
                self.advance_phase(self.frequency, fs);
                let noise = self.rng.next_bipolar();
                let high = noise - self.previous_noise + 0.9 * self.high_pass_state;
                self.previous_noise = noise;
                self.high_pass_state = if high.is_finite() { high.clamp(-8.0, 8.0) } else { 0.0 };
                (high * 0.35).clamp(-1.0, 1.0)
                    * (1.0 - (-t / 0.0002).exp())
                    * (-t / 0.035).exp()
            }
            InstrumentKind::Clap => {
                self.advance_phase(self.frequency, fs);
                let noise = self.rng.next_bipolar();
                let high = noise - self.previous_noise + 0.85 * self.high_pass_state;
                self.previous_noise = noise;
                self.high_pass_state = if high.is_finite() { high.clamp(-8.0, 8.0) } else { 0.0 };
                let mut bursts = 0.0;
                for offset in [0.0, 0.011, 0.022, 0.033] {
                    if t >= offset {
                        bursts += (-(t - offset) / 0.015).exp();
                    }
                }
                let envelope = 0.5 * bursts.min(1.5) + 0.5 * (-t / 0.16).exp();
                (high * 0.5).clamp(-1.0, 1.0)
                    * envelope
                    * (1.0 - (-t / 0.0003).exp())
            }
            InstrumentKind::Tom => {
                let base = self.frequency.clamp(40.0, 500.0);
                let frequency = base * (1.0 + 0.7 * (-t / 0.05).exp());
                self.advance_phase(frequency, fs);
                (TAU * phase).sin() * (1.0 - (-t / 0.001).exp()) * (-t / 0.22).exp()
            }
            InstrumentKind::Riser => {
                let progress = if duration > 0.0 {
                    (t / duration).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let frequency = 180.0 * (6_000.0f64 / 180.0).powf(progress);
                self.advance_phase(frequency, fs);
                let sine = (TAU * phase).sin();
                let saw = 2.0 * phase - 1.0;
                let noise = self.rng.next_bipolar();
                (0.70 * sine + 0.20 * saw + 0.35 * noise)
                    * progress.powf(1.5)
                    * (t / 0.005).clamp(0.0, 1.0)
                    * 0.8
            }
        };
        let filtered = if let Some((_g, _k, a1, a2, a3)) = self.filter {
            let v3 = raw - self.svf_ic2;
            let v1 = a1 * self.svf_ic1 + a2 * v3;
            let v2 = self.svf_ic2 + a2 * self.svf_ic1 + a3 * v3;
            let next_ic1 = 2.0 * v1 - self.svf_ic1;
            let next_ic2 = 2.0 * v2 - self.svf_ic2;
            if v2.is_finite() && next_ic1.is_finite() && next_ic2.is_finite() {
                self.svf_ic1 = next_ic1.clamp(-16.0, 16.0);
                self.svf_ic2 = next_ic2.clamp(-16.0, 16.0);
                v2
            } else {
                self.svf_ic1 = 0.0;
                self.svf_ic2 = 0.0;
                0.0
            }
        } else {
            raw
        };
        if filtered.is_finite() { filtered } else { 0.0 }
    }
}

struct Comb {
    buf: Vec<f64>,
    index: usize,
    store: f64,
}

impl Comb {
    fn new(length: usize) -> Self {
        Self {
            buf: vec![0.0; length.max(1)],
            index: 0,
            store: 0.0,
        }
    }

    fn process(&mut self, input: f64, feedback: f64, damping: f64) -> f64 {
        let output = self.buf[self.index];
        self.store = output * (1.0 - damping) + self.store * damping;
        if !self.store.is_finite() {
            self.store = 0.0;
        }
        let written = (input + self.store * feedback).clamp(-16.0, 16.0);
        self.buf[self.index] = if written.is_finite() { written } else { 0.0 };
        self.index += 1;
        if self.index >= self.buf.len() {
            self.index = 0;
        }
        output
    }
}

struct Allpass {
    buf: Vec<f64>,
    index: usize,
}

impl Allpass {
    fn new(length: usize) -> Self {
        Self {
            buf: vec![0.0; length.max(1)],
            index: 0,
        }
    }

    fn process(&mut self, input: f64) -> f64 {
        let delayed = self.buf[self.index];
        let output = delayed - input;
        let written = (input + delayed * 0.5).clamp(-16.0, 16.0);
        self.buf[self.index] = if written.is_finite() { written } else { 0.0 };
        self.index += 1;
        if self.index >= self.buf.len() {
            self.index = 0;
        }
        if output.is_finite() { output } else { 0.0 }
    }
}

struct ReverbChannel {
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

impl ReverbChannel {
    fn new(sample_rate: u32, channel: usize) -> Self {
        let scale = f64::from(sample_rate) / 44_100.0;
        let offset = channel * 23;
        let comb_lengths = [1_116usize, 1_188, 1_277, 1_356];
        let allpass_lengths = [556usize, 441];
        let combs = comb_lengths
            .iter()
            .map(|base| Comb::new(((base + offset) as f64 * scale).round().max(1.0) as usize))
            .collect();
        let allpasses = allpass_lengths
            .iter()
            .map(|base| Allpass::new(((base + offset) as f64 * scale).round().max(1.0) as usize))
            .collect();
        Self { combs, allpasses }
    }

    fn process(&mut self, input: f64, feedback: f64, damping: f64) -> f64 {
        let mut sum = 0.0f64;
        for comb in &mut self.combs {
            sum += comb.process(input, feedback, damping);
        }
        let mut output = sum * 0.25;
        for allpass in &mut self.allpasses {
            output = allpass.process(output);
        }
        if output.is_finite() { output } else { 0.0 }
    }
}

fn apply_delay(buffer: &mut [f32], frames: usize, sample_rate: u32, effect: &DelayEffect) {
    let delay_frames = ((f64::from(effect.time_seconds) * f64::from(sample_rate)).round() as usize)
        .max(1);
    let feedback = f64::from(effect.feedback);
    let mix = f64::from(effect.mix);
    let mut line_left = vec![0.0f64; delay_frames];
    let mut line_right = vec![0.0f64; delay_frames];
    let mut position = 0usize;
    for frame in 0..frames {
        let index = frame * 2;
        let dry_left = f64::from(buffer[index]);
        let dry_right = f64::from(buffer[index + 1]);
        let delayed_left = line_left[position];
        let delayed_right = line_right[position];
        let write_left = (dry_left + delayed_left * feedback).clamp(-16.0, 16.0);
        let write_right = (dry_right + delayed_right * feedback).clamp(-16.0, 16.0);
        line_left[position] = if write_left.is_finite() { write_left } else { 0.0 };
        line_right[position] = if write_right.is_finite() { write_right } else { 0.0 };
        position += 1;
        if position >= delay_frames {
            position = 0;
        }
        let out_left = dry_left * (1.0 - mix) + delayed_left * mix;
        let out_right = dry_right * (1.0 - mix) + delayed_right * mix;
        buffer[index] = out_left as f32;
        buffer[index + 1] = out_right as f32;
    }
}

fn apply_reverb(buffer: &mut [f32], frames: usize, sample_rate: u32, effect: &ReverbEffect) {
    let feedback = 0.70 + 0.27 * f64::from(effect.room_size);
    let damping = 0.8 * f64::from(effect.damping);
    let mix = f64::from(effect.mix);
    let mut left = ReverbChannel::new(sample_rate, 0);
    let mut right = ReverbChannel::new(sample_rate, 1);
    for frame in 0..frames {
        let index = frame * 2;
        let dry_left = f64::from(buffer[index]);
        let dry_right = f64::from(buffer[index + 1]);
        let wet_left = left.process(dry_left, feedback, damping);
        let wet_right = right.process(dry_right, feedback, damping);
        let out_left = dry_left * (1.0 - mix) + wet_left * mix;
        let out_right = dry_right * (1.0 - mix) + wet_right * mix;
        buffer[index] = if out_left.is_finite() { out_left as f32 } else { 0.0 };
        buffer[index + 1] = if out_right.is_finite() { out_right as f32 } else { 0.0 };
    }
}

fn render_track(
    track: &MusicTrack,
    frames: usize,
    tempo_bpm: f64,
    sample_rate: u32,
    buffer: &mut [f32],
) {
    for sample in buffer.iter_mut() {
        *sample = 0.0;
    }
    let fs = f64::from(sample_rate);
    let instrument = &track.instrument;
    for (note_index, note) in track.notes.iter().enumerate() {
        let start_value = beat_to_samples(note.start_beat, tempo_bpm, sample_rate);
        if !start_value.is_finite() || start_value >= frames as f64 {
            continue;
        }
        let start = start_value.round() as usize;
        if start >= frames {
            continue;
        }
        let length_value = beat_to_samples(note.duration_beats, tempo_bpm, sample_rate)
            .round()
            .max(1.0);
        let remaining = (frames - start) as f64;
        let length = length_value.min(remaining) as usize;
        if length == 0 {
            continue;
        }
        let duration_seconds = note.duration_beats * 60.0 / tempo_bpm;
        let frequency = note_frequency(note);
        if !frequency.is_finite() || frequency <= 0.0 {
            continue;
        }
        let seed = instrument
            .noise_seed
            .wrapping_add((note_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut voice = Voice::new(instrument.kind, frequency, seed, fs, instrument.filter);
        let (left_pan, right_pan) = linear_pan(note.pan.unwrap_or(0.0));
        let velocity = f64::from(note.velocity);
        for local in 0..length {
            let t = local as f64 / fs;
            let raw = voice.next_sample(t, duration_seconds, fs);
            let envelope = adsr_value(t, duration_seconds, &instrument.adsr);
            let amplitude = raw * envelope * velocity;
            if !amplitude.is_finite() {
                continue;
            }
            let index = (start + local) * 2;
            buffer[index] = (f64::from(buffer[index]) + amplitude * left_pan) as f32;
            buffer[index + 1] = (f64::from(buffer[index + 1]) + amplitude * right_pan) as f32;
        }
    }
    if let Some(delay) = track.delay {
        apply_delay(buffer, frames, sample_rate, &delay);
    }
    if let Some(reverb) = track.reverb {
        apply_reverb(buffer, frames, sample_rate, &reverb);
    }
}

/// Render a validated music score to interleaved stereo f32 samples clamped
/// to \`[-1, 1]\`.
///
/// \`clipped_samples\` counts post-master samples whose pre-clamp absolute
/// value exceeded \`1.0\`. \`peak\` is the maximum absolute output sample after
/// clamping. \`tracks_rendered\` counts audible tracks after mute/solo logic.
pub fn render_music_score(score: &MusicScore) -> EngineResult<MusicRender> {
    let plan = validate_score_plan(score)?;
    let frames = plan.frames;
    let sample_count = frames
        .checked_mul(2)
        .ok_or_else(|| EngineError::invalid("music score: render buffer is too large"))?;
    let any_solo = score.tracks.iter().any(|track| track.solo);
    let audible: Vec<&MusicTrack> = score
        .tracks
        .iter()
        .filter(|track| {
            if any_solo {
                track.solo && !track.muted
            } else {
                !track.muted
            }
        })
        .collect();
    let mut master = vec![0.0f32; sample_count];
    let mut track_buffer = vec![0.0f32; sample_count];
    for track in &audible {
        render_track(track, frames, score.tempo_bpm, score.sample_rate, &mut track_buffer);
        let gain = f64::from(track.gain);
        let (left_pan, right_pan) = linear_pan(track.pan);
        let left_gain = gain * left_pan;
        let right_gain = gain * right_pan;
        for frame in 0..frames {
            let index = frame * 2;
            let left = f64::from(master[index]) + f64::from(track_buffer[index]) * left_gain;
            let right =
                f64::from(master[index + 1]) + f64::from(track_buffer[index + 1]) * right_gain;
            master[index] = left as f32;
            master[index + 1] = right as f32;
        }
    }

    let master_gain = f64::from(score.master_gain);
    let (master_left, master_right) = linear_pan(score.master_pan);
    let left_gain = master_gain * master_left;
    let right_gain = master_gain * master_right;
    let mut clipped_samples = 0usize;
    let mut peak = 0.0f32;
    for frame in 0..frames {
        let index = frame * 2;
        for (channel, gain) in [(0usize, left_gain), (1usize, right_gain)] {
            let value = f64::from(master[index + channel]) * gain;
            let value = if value.is_finite() { value } else { 0.0 };
            if value.abs() > 1.0 {
                clipped_samples += 1;
            }
            let clamped = value.clamp(-1.0, 1.0) as f32;
            master[index + channel] = clamped;
            peak = peak.max(clamped.abs());
        }
    }

    Ok(MusicRender {
        sample_rate: score.sample_rate,
        channels: 2,
        samples_f32: master,
        duration_seconds: plan.duration_seconds,
        peak,
        clipped_samples,
        tracks_rendered: audible.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(frequency_hz: f32, start_beat: f64, duration_beats: f64) -> MusicNote {
        MusicNote {
            midi: None,
            frequency_hz: Some(frequency_hz),
            start_beat,
            duration_beats,
            velocity: 0.9,
            pan: None,
            detune: None,
        }
    }

    fn sine_track(id: &str, frequency_hz: f32) -> MusicTrack {
        MusicTrack {
            id: id.to_string(),
            name: id.to_string(),
            instrument: InstrumentConfig::new(InstrumentKind::Sine),
            gain: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            notes: vec![note(frequency_hz, 0.0, 1.0)],
            delay: None,
            reverb: None,
        }
    }

    fn base_score(track: MusicTrack) -> MusicScore {
        MusicScore {
            schema: MUSIC_SCHEMA.to_string(),
            tempo_bpm: 120.0,
            time_signature: TimeSignature::default(),
            bars: Some(1),
            duration_seconds: None,
            sample_rate: 48_000,
            master_gain: 1.0,
            master_pan: 0.0,
            tracks: vec![track],
        }
    }

    fn assert_invalid(score: &MusicScore, label: &str) {
        assert!(validate_score(score).is_err(), "expected invalid: {label}");
        assert!(render_music_score(score).is_err(), "expected render error: {label}");
    }

    #[test]
    fn score_json_round_trip_and_schema() {
        let mut track = sine_track("lead", 440.0);
        track.instrument.filter = Some(FilterConfig::default());
        track.instrument.noise_seed = 42;
        track.delay = Some(DelayEffect::default());
        track.reverb = Some(ReverbEffect::default());
        track.notes[0].midi = None;
        track.notes[0].pan = Some(-0.25);
        track.notes[0].detune = Some(12.0);
        let score = base_score(track);
        validate_score(&score).expect("valid score");
        let json = serde_json::to_string(&score).expect("serialize score");
        assert!(json.contains("\"schema\":\"ninocut.music/v1\""));
        let restored: MusicScore = serde_json::from_str(&json).expect("deserialize score");
        assert_eq!(restored, score);
        validate_score(&restored).expect("restored score valid");

        let minimal: MusicScore = serde_json::from_str(
            r#"{
                "tempo_bpm": 100,
                "duration_seconds": 0.5,
                "tracks": [{
                    "id": "t",
                    "instrument": {"kind": {"fm": {}}},
                    "notes": [{"midi": 60, "start_beat": 0, "duration_beats": 1}]
                }]
            }"#,
        )
        .expect("minimal score parses with defaults");
        assert_eq!(minimal.schema, MUSIC_SCHEMA);
        assert_eq!(minimal.sample_rate, MUSIC_DEFAULT_SAMPLE_RATE);
        assert_eq!(minimal.time_signature, TimeSignature::default());
        assert_eq!(minimal.master_gain, 1.0);
        assert_eq!(minimal.tracks[0].gain, 1.0);
        assert_eq!(minimal.tracks[0].notes[0].velocity, 0.8);
        assert_eq!(
            minimal.tracks[0].instrument.kind,
            InstrumentKind::Fm {
                ratio: 2.0,
                index: 2.0
            }
        );
        validate_score(&minimal).expect("defaults validate");
    }

    #[test]
    fn validation_rejects_out_of_range_and_malformed_scores() {
        let score = base_score(sine_track("lead", 440.0));
        validate_score(&score).expect("baseline valid");

        let mut bad = score.clone();
        bad.schema = "ninocut.music/v2".to_string();
        assert_invalid(&bad, "schema");

        let mut bad = score.clone();
        bad.tempo_bpm = 19.9;
        assert_invalid(&bad, "tempo low");
        bad.tempo_bpm = 400.1;
        assert_invalid(&bad, "tempo high");
        bad.tempo_bpm = f64::NAN;
        assert_invalid(&bad, "tempo nan");

        let mut bad = score.clone();
        bad.time_signature = TimeSignature { numerator: 0, denominator: 4 };
        assert_invalid(&bad, "meter numerator");
        bad.time_signature = TimeSignature { numerator: 4, denominator: 3 };
        assert_invalid(&bad, "meter denominator");

        let mut bad = score.clone();
        bad.bars = None;
        bad.duration_seconds = None;
        assert_invalid(&bad, "no duration");
        bad.bars = Some(1);
        bad.duration_seconds = Some(1.0);
        assert_invalid(&bad, "both durations");
        bad.bars = Some(0);
        bad.duration_seconds = None;
        assert_invalid(&bad, "zero bars");
        bad.bars = None;
        bad.duration_seconds = Some(0.0);
        assert_invalid(&bad, "zero duration");
        bad.duration_seconds = Some(120.01);
        assert_invalid(&bad, "duration max");
        bad.duration_seconds = Some(f64::INFINITY);
        assert_invalid(&bad, "duration inf");

        let mut bad = score.clone();
        bad.sample_rate = 7_999;
        assert_invalid(&bad, "sample rate low");
        bad.sample_rate = 192_001;
        assert_invalid(&bad, "sample rate high");

        let mut bad = score.clone();
        bad.master_gain = -0.1;
        assert_invalid(&bad, "master gain");
        bad.master_gain = 1.0;
        bad.master_pan = 1.2;
        assert_invalid(&bad, "master pan");

        let mut bad = score.clone();
        bad.tracks = (0..=MUSIC_MAX_TRACKS)
            .map(|index| MusicTrack {
                id: format!("t{index}"),
                name: String::new(),
                instrument: InstrumentConfig::new(InstrumentKind::Sine),
                gain: 1.0,
                pan: 0.0,
                muted: false,
                solo: false,
                notes: Vec::new(),
                delay: None,
                reverb: None,
            })
            .collect();
        assert_invalid(&bad, "track count");

        let mut bad = score.clone();
        bad.tracks[0].id = "   ".to_string();
        assert_invalid(&bad, "empty id");
        let mut bad = score.clone();
        bad.tracks.push(sine_track("lead", 220.0));
        assert_invalid(&bad, "duplicate id");

        let mut bad = score.clone();
        bad.tracks[0].notes = vec![note(440.0, 0.0, 1.0); MUSIC_MAX_NOTES + 1];
        assert_invalid(&bad, "note count");
        bad.tracks[0].notes.truncate(2);

        let mut bad = score.clone();
        bad.tracks[0].notes[0].midi = Some(60.0);
        assert_invalid(&bad, "midi and frequency");
        bad.tracks[0].notes[0].frequency_hz = None;
        validate_score(&bad).expect("midi-only note valid");
        bad.tracks[0].notes[0].midi = Some(128.0);
        assert_invalid(&bad, "midi high");
        bad.tracks[0].notes[0].midi = None;
        assert_invalid(&bad, "no pitch");

        let mut bad = score.clone();
        bad.tracks[0].notes[0].frequency_hz = Some(0.0);
        assert_invalid(&bad, "frequency low");
        bad.tracks[0].notes[0].frequency_hz = Some(440.0);
        bad.tracks[0].notes[0].start_beat = -0.1;
        assert_invalid(&bad, "start beat");
        bad.tracks[0].notes[0].start_beat = f64::INFINITY;
        assert_invalid(&bad, "start beat inf");
        bad.tracks[0].notes[0].start_beat = 0.0;
        bad.tracks[0].notes[0].duration_beats = 0.0;
        assert_invalid(&bad, "duration beats");
        bad.tracks[0].notes[0].duration_beats = 1.0;
        bad.tracks[0].notes[0].velocity = 1.1;
        assert_invalid(&bad, "velocity");
        bad.tracks[0].notes[0].velocity = 0.8;
        bad.tracks[0].notes[0].pan = Some(-1.5);
        assert_invalid(&bad, "note pan");
        bad.tracks[0].notes[0].pan = None;
        bad.tracks[0].notes[0].detune = Some(1_201.0);
        assert_invalid(&bad, "detune");

        let mut bad = score.clone();
        bad.tracks[0].gain = f32::NAN;
        assert_invalid(&bad, "track gain nan");
        bad.tracks[0].gain = 1.0;
        bad.tracks[0].pan = -1.1;
        assert_invalid(&bad, "track pan");
        bad.tracks[0].pan = 0.0;
        bad.tracks[0].instrument.adsr.attack_seconds = -0.1;
        assert_invalid(&bad, "adsr attack");
        bad.tracks[0].instrument.adsr.attack_seconds = 0.01;
        bad.tracks[0].instrument.adsr.sustain_level = 1.5;
        assert_invalid(&bad, "adsr sustain");
        bad.tracks[0].instrument.adsr.sustain_level = 0.7;
        bad.tracks[0].instrument.filter = Some(FilterConfig { cutoff_hz: 10.0, resonance: 0.0 });
        assert_invalid(&bad, "filter cutoff");
        bad.tracks[0].instrument.filter = Some(FilterConfig { cutoff_hz: 1_000.0, resonance: 1.5 });
        assert_invalid(&bad, "filter resonance");
        bad.tracks[0].instrument.filter = None;
        bad.tracks[0].instrument.kind = InstrumentKind::Fm { ratio: 0.0, index: 1.0 };
        assert_invalid(&bad, "fm ratio");
        bad.tracks[0].instrument.kind = InstrumentKind::Fm { ratio: 2.0, index: 25.0 };
        assert_invalid(&bad, "fm index");
        bad.tracks[0].instrument.kind = InstrumentKind::Sine;
        bad.tracks[0].delay = Some(DelayEffect { time_seconds: 0.0, feedback: 0.0, mix: 0.5 });
        assert_invalid(&bad, "delay time");
        bad.tracks[0].delay = Some(DelayEffect { time_seconds: 0.2, feedback: 1.0, mix: 0.5 });
        assert_invalid(&bad, "delay feedback");
        bad.tracks[0].delay = Some(DelayEffect { time_seconds: 0.2, feedback: 0.2, mix: 1.5 });
        assert_invalid(&bad, "delay mix");
        bad.tracks[0].delay = None;
        bad.tracks[0].reverb = Some(ReverbEffect { room_size: 1.5, damping: 0.4, mix: 0.3 });
        assert_invalid(&bad, "reverb room");
        bad.tracks[0].reverb = Some(ReverbEffect { room_size: 0.5, damping: -0.1, mix: 0.3 });
        assert_invalid(&bad, "reverb damping");
        bad.tracks[0].reverb = Some(ReverbEffect { room_size: 0.5, damping: 0.3, mix: -0.1 });
        assert_invalid(&bad, "reverb mix");

        assert!(serde_json::from_str::<MusicScore>("{").is_err());
        assert!(serde_json::from_str::<MusicScore>("{}").is_err());
        let no_duration: MusicScore =
            serde_json::from_str(r#"{"tempo_bpm": 120}"#).expect("parses with defaults");
        assert_invalid(&no_duration, "missing bars and duration");
        assert!(serde_json::from_str::<MusicScore>(
            r#"{"tempo_bpm":120,"duration_seconds":1,"tracks":[{"id":"a","instrument":{"kind":"theremin"},"notes":[]}]}"#
        )
        .is_err());
    }

    #[test]
    fn exact_beat_timing_and_duration() {
        let mut track = sine_track("lead", 440.0);
        track.notes = vec![MusicNote {
            midi: Some(69.0),
            frequency_hz: None,
            start_beat: 1.0,
            duration_beats: 1.0,
            velocity: 0.9,
            pan: None,
            detune: None,
        }];
        let score = base_score(track);
        let render = render_music_score(&score).expect("render");
        assert_eq!(render.sample_rate, 48_000);
        assert_eq!(render.channels, 2);
        assert_eq!(render.samples_f32.len(), 96_000 * 2);
        assert_eq!(render.duration_seconds, 2.0);
        assert_eq!(render.tracks_rendered, 1);
        // Beat 1 at 120 BPM = 0.5 s = frame 24000; one beat = 24000 frames.
        assert!(render.samples_f32[..24_000 * 2].iter().all(|s| *s == 0.0));
        let note_peak = render.samples_f32[24_000 * 2..48_000 * 2]
            .iter()
            .fold(0.0f32, |peak, s| peak.max(s.abs()));
        assert!(note_peak > 0.05, "note should be audible, peak={note_peak}");
        assert!(render.samples_f32[48_000 * 2..].iter().all(|s| *s == 0.0));
        assert!(render.peak <= 1.0 && render.peak >= note_peak);

        let mut triple = score.clone();
        triple.time_signature = TimeSignature { numerator: 3, denominator: 4 };
        let render = render_music_score(&triple).expect("3/4 render");
        assert_eq!(render.duration_seconds, 1.5);
        assert_eq!(render.samples_f32.len(), 72_000 * 2);

        // Fractional tempo: 0.1 beat at 90 BPM, 48 kHz -> 3200 frames exactly.
        let mut precise_track = sine_track("precise", 440.0);
        precise_track.instrument.adsr = AdsrEnvelope {
            attack_seconds: 0.0,
            decay_seconds: 0.0,
            sustain_level: 1.0,
            release_seconds: 0.0,
            level: 1.0,
        };
        precise_track.notes = vec![MusicNote {
            midi: None,
            frequency_hz: Some(440.0),
            start_beat: 0.1,
            duration_beats: 0.2,
            velocity: 1.0,
            pan: None,
            detune: None,
        }];
        let mut precise = base_score(precise_track);
        precise.tempo_bpm = 90.0;
        precise.duration_seconds = Some(0.5);
        precise.bars = None;
        let render = render_music_score(&precise).expect("precise render");
        let expected_start = 3_200usize;
        let expected_len = 6_400usize;
        assert!(render.samples_f32[..expected_start * 2].iter().all(|s| *s == 0.0));
        assert_ne!(render.samples_f32[(expected_start + 1) * 2], 0.0);
        assert!(render.samples_f32[(expected_start + expected_len) * 2..].iter().all(|s| *s == 0.0));
        let active = span_frames(&render, expected_start, expected_len);
        assert!(
            active >= expected_len * 9 / 10 && active <= expected_len,
            "active frames {active} outside expected {expected_len}"
        );
    }

    fn span_frames(render: &MusicRender, start: usize, length: usize) -> usize {
        let end = (start + length).min(render.samples_f32.len() / 2);
        (start..end).filter(|frame| render.samples_f32[frame * 2] != 0.0 || render.samples_f32[frame * 2 + 1] != 0.0).count()
    }

    #[test]
    fn every_instrument_and_preset_renders_non_silent_within_bounds() {
        let kinds = [
            InstrumentKind::Sine,
            InstrumentKind::Triangle,
            InstrumentKind::Saw,
            InstrumentKind::Square,
            InstrumentKind::Noise,
            InstrumentKind::Fm { ratio: 2.0, index: 3.0 },
            InstrumentKind::Pluck,
            InstrumentKind::Kick,
            InstrumentKind::Snare,
            InstrumentKind::HiHat,
            InstrumentKind::Clap,
            InstrumentKind::Tom,
            InstrumentKind::Riser,
        ];
        for kind in kinds {
            let mut track = sine_track(kind.name(), 440.0);
            track.instrument.kind = kind;
            track.instrument.noise_seed = 7;
            track.instrument.filter = Some(FilterConfig { cutoff_hz: 4_000.0, resonance: 0.3 });
            track.notes = vec![MusicNote {
                midi: Some(60.0),
                frequency_hz: None,
                start_beat: 0.0,
                duration_beats: 2.0,
                velocity: 0.95,
                pan: None,
                detune: None,
            }];
            let score = base_score(track);
            let render = render_music_score(&score).expect(kind.name());
            assert_eq!(render.samples_f32.len(), 96_000 * 2);
            assert!(render.samples_f32.iter().all(|s| s.is_finite()), "{} finite", kind.name());
            assert!(render.samples_f32.iter().all(|s| s.abs() <= 1.0), "{} clamped", kind.name());
            assert!(render.peak > 0.002, "{} peak {} too quiet", kind.name(), render.peak);
            let pcm = render.to_pcm16();
            assert_eq!(pcm.len(), render.samples_f32.len());
            assert!(pcm.iter().any(|s| *s != 0), "{} pcm non-silent", kind.name());
            assert!(render.clipped_samples <= render.samples_f32.len(), "{} clipped count", kind.name());
        }
    }

    #[test]
    fn rendering_is_bitwise_deterministic() {
        let mut track = sine_track("noisy", 220.0);
        track.instrument.kind = InstrumentKind::Noise;
        track.instrument.noise_seed = 123456789;
        track.instrument.filter = Some(FilterConfig { cutoff_hz: 1_500.0, resonance: 0.5 });
        track.delay = Some(DelayEffect { time_seconds: 0.12, feedback: 0.45, mix: 0.4 });
        track.reverb = Some(ReverbEffect { room_size: 0.8, damping: 0.3, mix: 0.35 });
        track.notes = vec![
            note(330.0, 0.0, 0.5),
            MusicNote {
                midi: Some(64.0),
                frequency_hz: None,
                start_beat: 0.5,
                duration_beats: 0.75,
                velocity: 0.7,
                pan: Some(0.3),
                detune: Some(15.0),
            },
        ];
        let score = base_score(track);
        let first = render_music_score(&score).expect("first render");
        let second = render_music_score(&score).expect("second render");
        assert_eq!(first.samples_f32, second.samples_f32);
        assert_eq!(first.peak, second.peak);
        assert_eq!(first.clipped_samples, second.clipped_samples);
    }

    #[test]
    fn mute_solo_gain_and_pan_behavior() {
        let track_a = sine_track("a", 440.0);
        let track_b = sine_track("b", 660.0);
        let both = MusicScore { tracks: vec![track_a.clone(), track_b.clone()], ..base_score(track_a.clone()) };
        let render_both = render_music_score(&both).expect("both");
        assert_eq!(render_both.tracks_rendered, 2);

        let only_b = base_score(track_b.clone());
        let render_b = render_music_score(&only_b).expect("only b");

        let mut muted_a = track_a.clone();
        muted_a.muted = true;
        let render_muted = render_music_score(&MusicScore { tracks: vec![muted_a, track_b.clone()], ..base_score(track_a.clone()) })
            .expect("muted");
        assert_eq!(render_muted.tracks_rendered, 1);
        assert_eq!(render_muted.samples_f32, render_b.samples_f32);

        let mut solo_b = track_b.clone();
        solo_b.solo = true;
        let render_solo = render_music_score(&MusicScore { tracks: vec![track_a.clone(), solo_b], ..base_score(track_a.clone()) })
            .expect("solo");
        assert_eq!(render_solo.tracks_rendered, 1);
        assert_eq!(render_solo.samples_f32, render_b.samples_f32);

        let mut solo_muted = track_b.clone();
        solo_muted.solo = true;
        solo_muted.muted = true;
        let render_silent = render_music_score(&MusicScore { tracks: vec![track_a.clone(), solo_muted], ..base_score(track_a.clone()) })
            .expect("solo muted");
        assert_eq!(render_silent.tracks_rendered, 0);
        assert_eq!(render_silent.peak, 0.0);
        assert!(render_silent.samples_f32.iter().all(|s| *s == 0.0));

        // Hard track pan left silences the right channel.
        let mut panned = track_a.clone();
        panned.pan = -1.0;
        let render_left = render_music_score(&base_score(panned)).expect("left pan");
        assert!(render_left.samples_f32.iter().skip(1).step_by(2).all(|s| *s == 0.0));
        assert!(render_left.samples_f32.iter().step_by(2).any(|s| s.abs() > 0.01));

        // Master pan right silences the left channel.
        let mut master_right = base_score(track_a.clone());
        master_right.master_pan = 1.0;
        let render_right = render_music_score(&master_right).expect("master right");
        assert!(render_right.samples_f32.iter().step_by(2).all(|s| *s == 0.0));
        assert!(render_right.samples_f32.iter().skip(1).step_by(2).any(|s| s.abs() > 0.01));

        // Note pan left silences the right channel.
        let mut note_pan = track_a.clone();
        note_pan.notes[0].pan = Some(-1.0);
        let render_note_pan = render_music_score(&base_score(note_pan)).expect("note pan");
        assert!(render_note_pan.samples_f32.iter().skip(1).step_by(2).all(|s| *s == 0.0));

        // Gain scales linearly when no clipping occurs.
        let quiet = render_music_score(&base_score(sine_track("q", 440.0))).expect("unity");
        let mut halved_track = sine_track("q", 440.0);
        halved_track.gain = 0.5;
        let halved = render_music_score(&base_score(halved_track)).expect("half gain");
        assert!((halved.peak - quiet.peak * 0.5).abs() < 1e-4);
        let mut muted_master = base_score(sine_track("q", 440.0));
        muted_master.master_gain = 0.0;
        let silent = render_music_score(&muted_master).expect("zero master gain");
        assert_eq!(silent.peak, 0.0);
    }

    #[test]
    fn delay_and_reverb_add_deterministic_tails() {
        let dry_track = MusicTrack {
            notes: vec![note(440.0, 0.0, 0.5)],
            ..sine_track("fx", 440.0)
        };
        let dry = render_music_score(&base_score(dry_track.clone())).expect("dry");
        // Note ends after 0.5 beat at 120 BPM = 0.25 s = 12000 frames.
        assert!(dry.samples_f32[12_000 * 2..].iter().all(|s| *s == 0.0));

        let mut delay_track = dry_track.clone();
        delay_track.delay = Some(DelayEffect { time_seconds: 0.1, feedback: 0.5, mix: 0.5 });
        let delayed = render_music_score(&base_score(delay_track)).expect("delayed");
        let tail_energy: f32 = delayed.samples_f32[13_000 * 2..40_000 * 2]
            .iter()
            .map(|s| s.abs())
            .sum();
        assert!(tail_energy > 0.1, "delay tail too quiet: {tail_energy}");
        let delayed_again = render_music_score(&base_score({
            let mut t = dry_track.clone();
            t.delay = Some(DelayEffect { time_seconds: 0.1, feedback: 0.5, mix: 0.5 });
            t
        }))
        .expect("delayed again");
        assert_eq!(delayed.samples_f32, delayed_again.samples_f32);

        let mut reverb_track = dry_track.clone();
        reverb_track.reverb = Some(ReverbEffect { room_size: 0.8, damping: 0.3, mix: 0.5 });
        let reverbed = render_music_score(&base_score(reverb_track)).expect("reverbed");
        let tail_energy: f32 = reverbed.samples_f32[13_000 * 2..40_000 * 2]
            .iter()
            .map(|s| s.abs())
            .sum();
        assert!(tail_energy > 0.01, "reverb tail too quiet: {tail_energy}");
        assert!(reverbed.samples_f32.iter().all(|s| s.is_finite()));

        let mut filtered_track = sine_track("filtered", 440.0);
        filtered_track.instrument.kind = InstrumentKind::Saw;
        filtered_track.instrument.filter = Some(FilterConfig { cutoff_hz: 400.0, resonance: 0.9 });
        let filtered = render_music_score(&base_score(filtered_track)).expect("filtered");
        assert!(filtered.peak > 0.01);
        assert!(filtered.samples_f32.iter().all(|s| s.is_finite()));
        assert_ne!(filtered.samples_f32, {
            let mut raw_track = sine_track("filtered", 440.0);
            raw_track.instrument.kind = InstrumentKind::Saw;
            render_music_score(&base_score(raw_track)).expect("raw").samples_f32
        });
    }

    #[test]
    fn clipping_counter_and_instrument_metadata() {
        let mut loud = MusicScore {
            tracks: vec![
                sine_track("a", 440.0),
                sine_track("b", 440.0),
                sine_track("c", 440.0),
            ],
            ..base_score(sine_track("a", 440.0))
        };
        loud.master_gain = 4.0;
        let render = render_music_score(&loud).expect("loud render");
        assert!(render.peak <= 1.0);
        assert!(render.clipped_samples > 0);
        assert!(render.samples_f32.iter().all(|s| s.abs() <= 1.0));

        let instruments = music_instruments();
        assert_eq!(instruments.len(), 13);
        let mut seen = HashSet::new();
        for info in instruments {
            assert!(seen.insert(info.name));
            assert!(!info.description.is_empty());
            assert_eq!(info.name, info.defaults.kind.name());
            assert!(serde_json::to_value(info).is_ok());
        }
        let names: Vec<&str> = instruments.iter().map(|info| info.name).collect();
        for expected in [
            "sine", "triangle", "saw", "square", "noise", "fm", "pluck", "kick", "snare",
            "hi_hat", "clap", "tom", "riser",
        ] {
            assert!(names.contains(&expected), "missing instrument {expected}");
        }
    }

    #[test]
    fn sample_rate_change_and_duration_seconds_render_expected_shape() {
        let mut score = base_score(sine_track("t", 440.0));
        score.sample_rate = 8_000;
        score.duration_seconds = Some(0.25);
        score.bars = None;
        let render = render_music_score(&score).expect("8k render");
        assert_eq!(render.sample_rate, 8_000);
        assert_eq!(render.samples_f32.len(), 2_000 * 2);
        assert_eq!(render.duration_seconds, 0.25);
        assert!(render.peak > 0.01);

        score.sample_rate = 7_000;
        assert_invalid(&score, "sample rate 7000");
    }
}

