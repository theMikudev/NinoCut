//! Raw RGBA frame ingestion into an FFmpeg encoder process.

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};

use ninocut_render::Frame;

use crate::ffmpeg::Ffmpeg;
use crate::profile::ExportProfile;
use crate::{VideoError, VideoResult};

pub struct VideoEncoder {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    width: u32,
    height: u32,
    finished: bool,
}

impl VideoEncoder {
    pub fn start(ffmpeg: &Ffmpeg, profile: &ExportProfile, output: &Path) -> VideoResult<Self> {
        Self::start_internal(ffmpeg, profile, output, None)
    }

    /// Encode video frames and mux a WAV soundtrack into the output.
    pub fn start_with_audio(
        ffmpeg: &Ffmpeg,
        profile: &ExportProfile,
        output: &Path,
        audio: &Path,
    ) -> VideoResult<Self> {
        Self::start_internal(ffmpeg, profile, output, Some(audio))
    }

    fn start_internal(
        ffmpeg: &Ffmpeg,
        profile: &ExportProfile,
        output: &Path,
        audio: Option<&Path>,
    ) -> VideoResult<Self> {
        profile.validate()?;
        let mut profile = profile.clone();
        if profile.codec == "libx264" && !ffmpeg.supports_encoder("libx264")? {
            let fallback = ["libopenh264", "mpeg4"]
                .into_iter()
                .find(|codec| ffmpeg.supports_encoder(codec).unwrap_or(false));
            match fallback {
                Some(codec) => profile.codec = codec.to_string(),
                None => {
                    return Err(VideoError::ffmpeg(
                        "no usable H.264/MPEG-4 encoder is available in this FFmpeg build",
                    ));
                }
            }
        }
        let fps = format!(
            "{}/{}",
            profile.frame_rate.numerator, profile.frame_rate.denominator
        );

        let mut command = ffmpeg.command();
        command.args(["-y", "-hide_banner", "-loglevel", "error"]);
        command.args(["-f", "rawvideo", "-pixel_format", "rgba"]);
        command
            .arg("-video_size")
            .arg(format!("{}x{}", profile.width, profile.height));
        command.args(["-framerate", &fps, "-i", "-"]);
        if let Some(audio) = audio {
            command.arg("-i").arg(audio);
        }
        command.arg("-c:v");
        command.arg(&profile.codec);

        match profile.codec.as_str() {
            "libx264" | "libx265" => {
                command.args(["-preset", &profile.preset, "-crf"]).arg(profile.crf.to_string());
            }
            "libvpx-vp9" => {
                command
                    .args(["-crf", &profile.crf.to_string(), "-b:v", "0"]);
            }
            "prores_ks" => {
                command.args(["-profile:v", "4444"]);
            }
            _ => {}
        }

        command.args(["-pix_fmt", &profile.pixel_format, "-r", &fps]);
        if audio.is_some() {
            command.args([
                "-map", "0:v:0", "-map", "1:a:0", "-c:a", "aac", "-b:a", "192k",
                "-shortest",
            ]);
        } else {
            command.arg("-an");
        }
        if output
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
        {
            command.args(["-movflags", "+faststart"]);
        }
        command.arg(output);
        command.stdin(Stdio::piped());
        command.stdout(Stdio::null());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            VideoError::ffmpeg(format!("could not start FFmpeg encoder: {error}"))
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            VideoError::ffmpeg("FFmpeg encoder did not expose an input pipe")
        })?;

        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
            width: profile.width,
            height: profile.height,
            finished: false,
        })
    }

    pub fn write_frame(&mut self, frame: &Frame) -> VideoResult<()> {
        if frame.width() != self.width || frame.height() != self.height {
            return Err(VideoError::invalid(format!(
                "frame is {}x{}, expected {}x{}",
                frame.width(),
                frame.height(),
                self.width,
                self.height
            )));
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| VideoError::invalid("encoder is already closed"))?;
        stdin
            .write_all(frame.pixels())
            .map_err(|error| VideoError::ffmpeg(format!("could not write frame: {error}")))
    }

    pub fn finish(mut self) -> VideoResult<()> {
        self.stdin.take();
        let child = self
            .child
            .take()
            .ok_or_else(|| VideoError::invalid("encoder is already finished"))?;
        self.finished = true;
        let output = child
            .wait_with_output()
            .map_err(|error| VideoError::ffmpeg(format!("could not wait for FFmpeg: {error}")))?;
        if !output.status.success() {
            return Err(VideoError::ffmpeg(format!(
                "FFmpeg encoder exited with {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(())
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, FrameRate};
    use ninocut_render::Frame;

    use super::VideoEncoder;
    use crate::ffmpeg::Ffmpeg;
    use crate::profile::ExportProfile;

    #[test]
    fn decodes_frames_from_mp4() {
        let ffmpeg = match Ffmpeg::find() {
            Ok(ffmpeg) => ffmpeg,
            Err(error) => {
                eprintln!("FFmpeg unavailable, skipping decoder test: {error}");
                return;
            }
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!(
            "ninocut-video-decode-{}-{unique}.mp4",
            std::process::id()
        ));
        let rate = FrameRate::new(30, 1).unwrap();
        let profile = ExportProfile::new(16, 16, rate);
        let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &output).unwrap();
        for index in 0..3u32 {
            let frame = Frame::filled(
                16,
                16,
                Color::from_srgba8((index * 70) as u8, 40, 60, 255),
            )
            .unwrap();
            encoder.write_frame(&frame).unwrap();
        }
        encoder.finish().unwrap();

        let decoded = ffmpeg.decode_frame_at(&output, 1, rate, 16, 16).unwrap();
        assert_eq!(decoded.width(), 16);
        assert_eq!(decoded.height(), 16);
        let center = decoded.pixel(8, 8).unwrap();
        assert_eq!(center[3], 255);
        assert!(center[0] > center[1], "expected reddish frame, got {center:?}");

        let _ = std::fs::remove_file(output);
    }
    #[test]
    fn muxes_a_wav_soundtrack_into_mp4() {
        let ffmpeg = match Ffmpeg::find() {
            Ok(ffmpeg) => ffmpeg,
            Err(error) => {
                eprintln!("FFmpeg unavailable, skipping audio mux test: {error}");
                return;
            }
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-video-audio-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let audio_path = root.join("tone.wav");
        let output = root.join("out.mp4");
        crate::audio::AudioBuffer::tone(48_000, 2, 0.2, 440.0, 0.2)
            .unwrap()
            .write_wav(&audio_path)
            .unwrap();

        let profile = ExportProfile::new(16, 16, FrameRate::new(30, 1).unwrap());
        let mut encoder = VideoEncoder::start_with_audio(&ffmpeg, &profile, &output, &audio_path)
            .unwrap();
        for _ in 0..6 {
            let frame = Frame::filled(16, 16, Color::from_srgba8(20, 80, 40, 255)).unwrap();
            encoder.write_frame(&frame).unwrap();
        }
        encoder.finish().unwrap();
        assert!(output.metadata().unwrap().len() > 0);
        assert_eq!(ffmpeg.audio_codec(&output).unwrap().as_deref(), Some("aac"));
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn decodes_audio_segments_from_a_muxed_mp4() {
        let ffmpeg = match Ffmpeg::find() {
            Ok(ffmpeg) => ffmpeg,
            Err(error) => {
                eprintln!("FFmpeg unavailable, skipping audio decode test: {error}");
                return;
            }
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-video-decode-audio-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let audio_path = root.join("tone.wav");
        let output = root.join("out.mp4");
        crate::audio::AudioBuffer::tone(48_000, 2, 0.4, 440.0, 0.4)
            .unwrap()
            .write_wav(&audio_path)
            .unwrap();
        let profile = ExportProfile::new(16, 16, FrameRate::new(30, 1).unwrap());
        let mut encoder =
            VideoEncoder::start_with_audio(&ffmpeg, &profile, &output, &audio_path).unwrap();
        for _ in 0..12 {
            let frame = Frame::filled(16, 16, Color::from_srgba8(20, 80, 40, 255)).unwrap();
            encoder.write_frame(&frame).unwrap();
        }
        encoder.finish().unwrap();

        let decoded = ffmpeg.decode_audio(&output, 48_000, 2).unwrap();
        assert!(decoded.frame_count() > 0);
        assert_eq!(decoded.channels(), 2);
        assert!(decoded.samples().iter().any(|sample| sample.abs() > 0.01));
        let segment = ffmpeg
            .decode_audio_segment(&output, 0.0, 0.1, 48_000, 2)
            .unwrap();
        assert!(segment.frame_count() <= 4_900, "segment had {} frames", segment.frame_count());
        assert!(segment.frame_count() > 3_000);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn encodes_three_frames_to_mp4() {
        let ffmpeg = match Ffmpeg::find() {
            Ok(ffmpeg) => ffmpeg,
            Err(error) => {
                eprintln!("FFmpeg unavailable, skipping encoder test: {error}");
                return;
            }
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!(
            "ninocut-video-test-{}-{unique}.mp4",
            std::process::id()
        ));

        let profile = ExportProfile::new(16, 16, FrameRate::new(30, 1).unwrap());
        let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &output).unwrap();
        for frame_index in 0..3 {
            let level = (frame_index * 60) as u8;
            let frame = Frame::filled(16, 16, Color::from_srgba8(level, 20, 30, 255)).unwrap();
            encoder.write_frame(&frame).unwrap();
        }
        encoder.finish().unwrap();

        assert!(output.metadata().unwrap().len() > 0);
        if let Ok(info) = ffmpeg.probe(&output) {
            assert_eq!(info.width, 16);
            assert_eq!(info.height, 16);
            assert_eq!(info.frame_count, Some(3));
        }

        let _ = std::fs::remove_file(output);
    }
}