//! Keyframe animation and timeline data model for NinoCut.
//!
//! The crate is deliberately pure data plus deterministic evaluation. Every
//! sample is derived from an exact rational time and the stored keyframes;
//! nothing reads the wall clock and nothing accumulates floating-point deltas
//! between frames.

mod channel;
mod clip;
mod easing;
mod error;
mod id;
mod presets;
mod property;
mod range;
mod timeline;
mod time_util;
mod value;

pub use channel::{AnimationChannel, ChannelModifier, ChannelModifierKind, Keyframe};
pub use clip::{AnimationClip, AnimationSample};
pub use easing::{parse_easing, Easing};
pub use error::AnimError;
pub use id::{ClipId, TrackId};
pub use presets::{fade_in, fade_out, pop_in, slide_in};
pub use property::PropertyPath;
pub use range::TimeRange;
pub use timeline::{
    ClipKind, Marker, Timeline, TimelineClip, Track, TrackKind, Transition, TransitionKind,
};
pub use value::{AnimValue, ValueKind};