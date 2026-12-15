//! Locating and probing the bundled FFmpeg sidecar.

use std::path::{Path, PathBuf};
use std::process::Command;

use ninocut_core::FrameRate;
use serde::Deserialize;

use crate::{VideoError, VideoResult};

#[derive(Debug, Clone)]
pub struct Ffmpeg {
    program: PathBuf,
    ffprobe: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<FrameRate>,
    pub frame_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    width: u32,
    height: u32,
    r_frame_rate: String,
    #[serde(default)]
    nb_frames: Option<String>,
}

impl Ffmpeg {
    /// Locate FFmpeg through `NINOCUT_FFMPEG`, then the system PATH.
    pub fn find() -> VideoResult<Self> {
        if let Some(program) = std::env::var_os("NINOCUT_FFMPEG") {
            let ffmpeg = Self::from_program(program);
            if ffmpeg.version().is_ok() {
                return Ok(ffmpeg);
            }
            return Err(VideoError::ffmpeg(format!(
                "NINOCUT_FFMPEG does not point to a working FFmpeg: {}",
                ffmpeg.program.display()
            )));
        }

        if let Ok(executable) = std::env::current_exe() {
            if let Some(directory) = executable.parent() {
                for name in ["ffmpeg.exe", "ffmpeg"] {
                    let candidate = directory.join(name);
                    if candidate.is_file() {
                        let ffmpeg = Self::from_program(candidate);
                        if ffmpeg.version().is_ok() {
                            return Ok(ffmpeg);
                        }
                    }
                }
            }
        }

        let ffmpeg = Self::from_program("ffmpeg");
        if ffmpeg.version().is_ok() {
            Ok(ffmpeg)
        } else {
            Err(VideoError::ffmpeg(
                "FFmpeg was not found. Set NINOCUT_FFMPEG or bundle it next to the engine.",
            ))
        }
    }

    #[must_use]
    pub fn from_program(program: impl Into<PathBuf>) -> Self {
        let program = program.into();
        let ffprobe = match program
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            Some(parent) => Some(parent.join(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            })),
            None => Some(PathBuf::from(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            })),
        };
        Self { program, ffprobe }
    }

    #[must_use]
    pub fn with_ffprobe(mut self, ffprobe: impl Into<PathBuf>) -> Self {
        self.ffprobe = Some(ffprobe.into());
        self
    }

    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        hide_console(&mut command);
        command
    }

    pub fn version(&self) -> VideoResult<String> {
        let output = self.command().arg("-version").output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "ffmpeg -version exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or("ffmpeg")
            .to_string())
    }

    pub fn probe(&self, input: &Path) -> VideoResult<VideoInfo> {
        let Some(ffprobe) = &self.ffprobe else {
            return Err(VideoError::ffmpeg(
                "ffprobe is not available next to the configured FFmpeg",
            ));
        };
        let mut command = Command::new(ffprobe);
        hide_console(&mut command);
        let output = command
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height,r_frame_rate,nb_frames",
                "-of",
                "json",
            ])
            .arg(input)
            .output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "ffprobe exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }

        let probe: ProbeOutput = serde_json::from_slice(&output.stdout)
            .map_err(|error| VideoError::ffmpeg(format!("invalid ffprobe JSON: {error}")))?;
        let stream = probe
            .streams
            .into_iter()
            .next()
            .ok_or_else(|| VideoError::ffmpeg("ffprobe found no video stream"))?;
        Ok(VideoInfo {
            width: stream.width,
            height: stream.height,
            frame_rate: parse_frame_rate(&stream.r_frame_rate),
            frame_count: stream
                .nb_frames
                .and_then(|frames| frames.parse::<u64>().ok()),
        })
    }
    /// Decode one video frame at a time offset (seconds) into RGBA8.
    pub fn decode_frame(
        &self,
        input: &Path,
        seconds: f64,
        width: u32,
        height: u32,
    ) -> VideoResult<ninocut_render::Frame> {
        if width == 0 || height == 0 {
            return Err(VideoError::invalid("decode dimensions must be positive"));
        }
        let time = if seconds.is_finite() && seconds >= 0.0 {
            format!("{seconds:.6}")
        } else {
            return Err(VideoError::invalid("decode time must be finite and non-negative"));
        };
        let mut command = self.command();
        let output = command
            .args(["-v", "error", "-ss", &time, "-i"])
            .arg(input)
            .args([
                "-frames:v",
                "1",
                "-an",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "ffmpeg decode exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        let expected = width as usize * height as usize * 4;
        if output.stdout.len() < expected {
            return Err(VideoError::ffmpeg(format!(
                "decoder returned {} bytes, expected at least {expected}",
                output.stdout.len()
            )));
        }
        let mut pixels = output.stdout;
        pixels.truncate(expected);
        ninocut_render::Frame::from_rgba8(width, height, pixels)
            .map_err(|error| VideoError::invalid(format!("decoded frame: {error}")))
    }

    /// Decode one frame by frame index at the given rate.
    pub fn decode_frame_at(
        &self,
        input: &Path,
        frame: u64,
        rate: FrameRate,
        width: u32,
        height: u32,
    ) -> VideoResult<ninocut_render::Frame> {
        let seconds = rate.duration_for_frames(frame).as_seconds();
        self.decode_frame(input, seconds, width, height)
    }
    /// Codec name of the first audio stream, if any.
    /// Decode an entire audio stream to interleaved f32 samples.
    pub fn decode_audio(
        &self,
        input: &Path,
        sample_rate: u32,
        channels: u16,
    ) -> VideoResult<crate::AudioBuffer> {
        self.decode_audio_internal(input, None, sample_rate, channels)
    }

    /// Decode an audio segment starting at `start_seconds`.
    pub fn decode_audio_segment(
        &self,
        input: &Path,
        start_seconds: f64,
        duration_seconds: f64,
        sample_rate: u32,
        channels: u16,
    ) -> VideoResult<crate::AudioBuffer> {
        if !start_seconds.is_finite() || start_seconds < 0.0 {
            return Err(VideoError::invalid("audio start must be finite and non-negative"));
        }
        if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
            return Err(VideoError::invalid("audio duration must be finite and positive"));
        }
        self.decode_audio_internal(
            input,
            Some((start_seconds, duration_seconds)),
            sample_rate,
            channels,
        )
    }

    fn decode_audio_internal(
        &self,
        input: &Path,
        segment: Option<(f64, f64)>,
        sample_rate: u32,
        channels: u16,
    ) -> VideoResult<crate::AudioBuffer> {
        if sample_rate == 0 || channels == 0 {
            return Err(VideoError::invalid(
                "audio sample rate and channel count must be positive",
            ));
        }
        let mut command = self.command();
        command.arg("-v").arg("error");
        if let Some((start, _)) = segment {
            command.arg("-ss").arg(format!("{start:.6}"));
        }
        command
            .arg("-i")
            .arg(input)
            .arg("-vn")
            .arg("-ac")
            .arg(channels.to_string())
            .arg("-ar")
            .arg(sample_rate.to_string());
        if let Some((_, duration)) = segment {
            command.arg("-t").arg(format!("{duration:.6}"));
        }
        command.arg("-f").arg("f32le").arg("pipe:1");
        hide_console(&mut command);
        let output = command.output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "audio decode failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let usable = output.stdout.len() / 4 * 4;
        let mut samples = Vec::with_capacity(usable / 4);
        for chunk in output.stdout[..usable].chunks_exact(4) {
            samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        if samples.is_empty() {
            return Err(VideoError::invalid("the input has no decodable audio stream"));
        }
        let frame_samples = samples.len() / channels as usize * channels as usize;
        samples.truncate(frame_samples);
        crate::AudioBuffer::from_samples(sample_rate, channels, samples)
    }
    /// Whether this FFmpeg build exposes an encoder with this name.
    pub fn supports_encoder(&self, name: &str) -> VideoResult<bool> {
        let mut command = self.command();
        command.args(["-hide_banner", "-encoders"]);
        hide_console(&mut command);
        let output = command.output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "ffmpeg -encoders failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.lines().any(|line| {
            line.split_whitespace().nth(1) == Some(name)
        }))
    }

    pub fn audio_codec(&self, input: &Path) -> VideoResult<Option<String>> {
        let Some(ffprobe) = &self.ffprobe else {
            return Err(VideoError::ffmpeg(
                "ffprobe is not available next to the configured FFmpeg",
            ));
        };
        let mut command = Command::new(ffprobe);
        hide_console(&mut command);
        let output = command
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=codec_name",
                "-of",
                "json",
            ])
            .arg(input)
            .output()?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "ffprobe audio exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        #[derive(Deserialize)]
        struct AudioProbe {
            #[serde(default)]
            streams: Vec<AudioStream>,
        }
        #[derive(Deserialize)]
        struct AudioStream {
            #[serde(default)]
            codec_name: Option<String>,
        }
        let probe: AudioProbe = serde_json::from_slice(&output.stdout)
            .map_err(|error| VideoError::ffmpeg(format!("invalid audio probe JSON: {error}")))?;
        Ok(probe.streams.into_iter().next().and_then(|stream| stream.codec_name))
    }

}

fn parse_frame_rate(value: &str) -> Option<FrameRate> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.parse::<u32>().ok()?;
    let denominator = denominator.parse::<u32>().ok()?;
    FrameRate::new(numerator, denominator).ok()
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::{parse_frame_rate, Ffmpeg};

    #[test]
    fn parses_ffprobe_frame_rates() {
        let rate = parse_frame_rate("30000/1001").unwrap();
        assert_eq!(rate.numerator, 30000);
        assert_eq!(rate.denominator, 1001);
        assert!(parse_frame_rate("not-a-rate").is_none());
    }

    #[test]
    fn finds_ffmpeg_when_it_is_installed() {
        match Ffmpeg::find() {
            Ok(ffmpeg) => {
                let version = ffmpeg.version().unwrap();
                assert!(version.to_lowercase().contains("ffmpeg"));
            }
            Err(error) => eprintln!("FFmpeg not installed, skipping: {error}"),
        }
    }
}