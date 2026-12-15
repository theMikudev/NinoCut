//! Deterministic audio buffers and WAV writing.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::{VideoError, VideoResult};

#[derive(Debug, Clone, PartialEq)]
pub struct AudioBuffer {
    sample_rate: u32,
    channels: u16,
    samples: Vec<f32>,
}

impl AudioBuffer {
    pub fn new(sample_rate: u32, channels: u16) -> VideoResult<Self> {
        if sample_rate == 0 || channels == 0 {
            return Err(VideoError::invalid(
                "audio sample rate and channel count must be positive",
            ));
        }
        Ok(Self {
            sample_rate,
            channels,
            samples: Vec::new(),
        })
    }

    pub fn silence(sample_rate: u32, channels: u16, seconds: f32) -> VideoResult<Self> {
        let mut buffer = Self::new(sample_rate, channels)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(VideoError::invalid("audio duration must be finite and non-negative"));
        }
        let frames = (seconds * sample_rate as f32).round() as usize;
        buffer.samples = vec![0.0; frames.saturating_mul(channels as usize)];
        Ok(buffer)
    }

    pub fn tone(
        sample_rate: u32,
        channels: u16,
        seconds: f32,
        frequency: f32,
        amplitude: f32,
    ) -> VideoResult<Self> {
        let mut buffer = Self::silence(sample_rate, channels, seconds)?;
        if !frequency.is_finite() || !amplitude.is_finite() {
            return Err(VideoError::invalid("tone frequency and amplitude must be finite"));
        }
        for frame in 0..buffer.frame_count() {
            let time = frame as f32 / sample_rate as f32;
            let sample = (std::f32::consts::TAU * frequency * time).sin() * amplitude;
            for channel in 0..channels as usize {
                buffer.samples[frame * channels as usize + channel] = sample;
            }
        }
        Ok(buffer)
    }

    /// Wrap interleaved f32 samples produced by a decoder.
    pub fn from_samples(sample_rate: u32, channels: u16, samples: Vec<f32>) -> VideoResult<Self> {
        if sample_rate == 0 || channels == 0 {
            return Err(VideoError::invalid(
                "audio sample rate and channel count must be positive",
            ));
        }
        if samples.len() % channels as usize != 0 {
            return Err(VideoError::invalid(
                "interleaved audio length must be a multiple of the channel count",
            ));
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(VideoError::invalid("decoded audio contains non-finite samples"));
        }
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    /// Apply a linear gain, clamping to the valid sample range.
    pub fn apply_gain(&mut self, gain: f32) -> VideoResult<()> {
        if !gain.is_finite() || gain < 0.0 {
            return Err(VideoError::invalid("audio gain must be finite and non-negative"));
        }
        for sample in &mut self.samples {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
        Ok(())
    }

    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[must_use]
    pub const fn channels(&self) -> u16 {
        self.channels
    }

    #[must_use]
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    #[must_use]
    pub fn frame_count(&self) -> usize {
        self.samples.len() / self.channels as usize
    }

    #[must_use]
    pub fn duration_seconds(&self) -> f32 {
        self.frame_count() as f32 / self.sample_rate as f32
    }

    /// Mix `other` into this buffer at a frame offset. Sample-rate mismatch is
    /// rejected; timeline resampling belongs to the audio pipeline.
    pub fn mix_at(&mut self, other: &Self, offset_frames: usize) -> VideoResult<()> {
        if self.sample_rate != other.sample_rate || self.channels != other.channels {
            return Err(VideoError::invalid(
                "audio buffers must share sample rate and channel count",
            ));
        }
        let channels = self.channels as usize;
        let required = (offset_frames + other.frame_count()).saturating_mul(channels);
        if self.samples.len() < required {
            self.samples.resize(required, 0.0);
        }
        for (index, sample) in other.samples.iter().enumerate() {
            let target = offset_frames * channels + index;
            if target < self.samples.len() {
                self.samples[target] = (self.samples[target] + sample).clamp(-1.0, 1.0);
            }
        }
        Ok(())
    }

    pub fn write_wav(&self, path: &Path) -> VideoResult<()> {
        let channels = self.channels;
        let sample_rate = self.sample_rate;
        let bits = 16u16;
        let data_bytes = self.samples.len().saturating_mul(2);
        let block_align = channels.saturating_mul(bits / 8);
        let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(b"RIFF")?;
        writer.write_all(&(36u32 + data_bytes as u32).to_le_bytes())?;
        writer.write_all(b"WAVEfmt ")?;
        writer.write_all(&16u32.to_le_bytes())?;
        writer.write_all(&1u16.to_le_bytes())?;
        writer.write_all(&channels.to_le_bytes())?;
        writer.write_all(&sample_rate.to_le_bytes())?;
        writer.write_all(&byte_rate.to_le_bytes())?;
        writer.write_all(&block_align.to_le_bytes())?;
        writer.write_all(&bits.to_le_bytes())?;
        writer.write_all(b"data")?;
        writer.write_all(&(data_bytes as u32).to_le_bytes())?;
        for sample in &self.samples {
            let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
            writer.write_all(&value.to_le_bytes())?;
        }
        writer.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::AudioBuffer;

    #[test]
    fn tones_have_the_requested_duration() {
        let buffer = AudioBuffer::tone(48_000, 2, 0.25, 440.0, 0.5).unwrap();
        assert_eq!(buffer.frame_count(), 12_000);
        assert!((buffer.duration_seconds() - 0.25).abs() < 0.001);
        assert!(buffer.samples().iter().any(|sample| sample.abs() > 0.1));
    }

    #[test]
    fn mixes_at_frame_offsets() {
        let mut left = AudioBuffer::silence(48_000, 1, 0.1).unwrap();
        let right = AudioBuffer::tone(48_000, 1, 0.1, 220.0, 0.2).unwrap();
        left.mix_at(&right, 100).unwrap();
        assert!(left.samples()[99].abs() < 1.0e-6);
        assert!(left.samples()[100..].iter().any(|sample| sample.abs() > 0.01));
    }

    #[test]
    fn writes_a_pcm16_wav() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ninocut-audio-{}-{unique}.wav",
            std::process::id()
        ));
        let buffer = AudioBuffer::tone(48_000, 2, 0.05, 440.0, 0.5).unwrap();
        buffer.write_wav(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert!(bytes.len() > 44);
        let _ = std::fs::remove_file(path);
    }
}