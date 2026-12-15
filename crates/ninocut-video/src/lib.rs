//! Codec I/O and export profiles for NinoCut.
//!
//! FFmpeg is treated as a bundled sidecar. This crate never links against
//! libav*; it talks to the executable through pipes, which keeps the engine
//! pure Rust and the codec build replaceable.

use std::fmt;
use std::io;

pub mod audio;
pub mod encoder;
pub mod ffmpeg;
pub mod profile;

pub use audio::AudioBuffer;
pub use encoder::VideoEncoder;
pub use ffmpeg::{Ffmpeg, VideoInfo};
pub use profile::ExportProfile;

pub type VideoResult<T> = Result<T, VideoError>;

#[derive(Debug)]
pub enum VideoError {
    Invalid(String),
    Io(io::Error),
    Ffmpeg(String),
}

impl VideoError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    #[must_use]
    pub fn ffmpeg(message: impl Into<String>) -> Self {
        Self::Ffmpeg(message.into())
    }
}

impl fmt::Display for VideoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Ffmpeg(message) => write!(formatter, "FFmpeg error: {message}"),
        }
    }
}

impl std::error::Error for VideoError {}

impl From<io::Error> for VideoError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}