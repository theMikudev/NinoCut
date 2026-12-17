//! Audio synthesis, analysis, and timeline audio reporting commands.

use std::collections::BTreeSet;

use ninocut_anim::TrackKind;
use ninocut_codec::AudioBuffer;
use ninocut_core::{ErrorCode, ErrorInfo, Time};
use ninocut_engine::{
    analyze_audio, synthesize, SfxPreset, SynthSource, SynthSpec, Waveform,
};
use serde_json::json;

use crate::cli::{AudioCommand, AudioPresetArg, AudioWaveformArg};
use crate::editor::common::{engine_error, load_project, project_payload, ProjectArg};
use crate::output::Output;

fn waveform_from_arg(value: AudioWaveformArg) -> Waveform {
    match value {
        AudioWaveformArg::Sine => Waveform::Sine,
        AudioWaveformArg::Square => Waveform::Square,
        AudioWaveformArg::Saw => Waveform::Saw,
        AudioWaveformArg::Triangle => Waveform::Triangle,
        AudioWaveformArg::Noise => Waveform::Noise,
    }
}

fn preset_from_arg(value: AudioPresetArg) -> SfxPreset {
    match value {
        AudioPresetArg::Kick => SfxPreset::Kick,
        AudioPresetArg::Snare => SfxPreset::Snare,
        AudioPresetArg::HiHat => SfxPreset::HiHat,
        AudioPresetArg::Riser => SfxPreset::Riser,
        AudioPresetArg::Impact => SfxPreset::Impact,
    }
}

fn source_label(source: SynthSource) -> &'static str {
    match source {
        SynthSource::Waveform(Waveform::Sine) => "sine",
        SynthSource::Waveform(Waveform::Square) => "square",
        SynthSource::Waveform(Waveform::Saw) => "saw",
        SynthSource::Waveform(Waveform::Triangle) => "triangle",
        SynthSource::Waveform(Waveform::Noise) => "noise",
        SynthSource::Preset(SfxPreset::Kick) => "kick",
        SynthSource::Preset(SfxPreset::Snare) => "snare",
        SynthSource::Preset(SfxPreset::HiHat) => "hi_hat",
        SynthSource::Preset(SfxPreset::Riser) => "riser",
        SynthSource::Preset(SfxPreset::Impact) => "impact",
    }
}

fn pcm16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect()
}

pub fn dispatch(
    command: AudioCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AudioCommand::Synth {
            output: destination,
            waveform,
            preset,
            duration,
            frequency,
            end_frequency,
            amplitude,
            attack,
            decay,
            release,
            sustain,
            seed,
            pan,
            sample_rate,
        } => {
            let destination = crate::session_output_path(destination, session_id)?;
            let source = match (waveform, preset) {
                (Some(waveform), None) => SynthSource::Waveform(waveform_from_arg(waveform)),
                (None, Some(preset)) => SynthSource::Preset(preset_from_arg(preset)),
                (Some(_), Some(_)) => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--waveform conflicts with --preset",
                    ));
                }
                (None, None) => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "audio synth requires --waveform or --preset",
                    ));
                }
            };
            let spec = SynthSpec {
                source,
                duration_seconds: duration,
                frequency_hz: frequency,
                end_frequency_hz: end_frequency,
                amplitude,
                attack_seconds: attack,
                decay_seconds: decay,
                sustain_level: sustain,
                release_seconds: release,
                seed,
                pan,
                sample_rate,
            };
            let samples = synthesize(&spec).map_err(engine_error)?;
            let analysis = analyze_audio(&samples, spec.sample_rate, 2).map_err(engine_error)?;
            let buffer = ninocut_engine::to_timeline_buffer(&samples, spec.sample_rate);
            let audio = AudioBuffer::new(buffer.sample_rate, buffer.channels, buffer.samples)
                .map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("synthesized audio buffer: {error}"),
                    )
                })?;
            let wav = ninocut_codec::encode_wav_pcm16(&audio).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("encode synthesized WAV: {error}"),
                )
            })?;
            crate::write_output_atomically(&destination, &wav, "wav")?;
            let mut payload = json!({
                "output": destination.display().to_string(),
                "sample_rate": spec.sample_rate,
                "channels": 2,
                "frames": analysis.frames,
                "duration_seconds": analysis.duration_seconds,
                "source": source_label(spec.source),
                "spec": serde_json::to_value(&spec).map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize synth spec: {error}"))
                })?,
                "analysis": analysis,
            });
            crate::attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("audio.synth", &payload)
            } else {
                println!(
                    "synthesized {} ({} frame(s), {} Hz) to {}",
                    source_label(spec.source),
                    analysis.frames,
                    spec.sample_rate,
                    destination.display()
                );
                Ok(())
            }
        }
        AudioCommand::Analyze { input } => {
            let record = crate::active_session(session_id)?;
            let source = crate::session::ensure_within(&record.folder, &input)?;
            let metadata = std::fs::metadata(&source)
                .map_err(|error| ErrorInfo::io("inspect audio input", error))?;
            if !metadata.is_file() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("audio input is not a regular file: {}", source.display()),
                ));
            }
            if metadata.len() > crate::MAX_NATIVE_MEDIA_BYTES {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "audio input exceeds the 2 GiB native decode limit",
                ));
            }
            let bytes = std::fs::read(&source)
                .map_err(|error| ErrorInfo::io("read audio input", error))?;
            let format = ninocut_codec::probe_path(&source).map_err(crate::codec_error)?;
            let (audio, format_label) = decode_audio_for_analysis(format, &bytes)?;
            let channels = audio.channels();
            if channels == 0 || channels > 2 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio analyze supports mono or stereo audio, got {channels} channels"
                    ),
                ));
            }
            let samples = pcm16_to_f32(audio.samples());
            let analysis =
                analyze_audio(&samples, audio.sample_rate(), channels).map_err(engine_error)?;
            let mut payload = json!({
                "input": source.display().to_string(),
                "format": format_label,
                "sample_rate": audio.sample_rate(),
                "channels": channels,
                "analysis": analysis,
            });
            crate::attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("audio.analyze", &payload)
            } else {
                println!(
                    "analyzed {} ({}, {} Hz, {} channel(s)): peak {:.2} dBFS, RMS {:.2} dBFS, LUFS {}",
                    source.display(),
                    format_label,
                    audio.sample_rate(),
                    channels,
                    analysis.peak_dbfs,
                    analysis.rms_dbfs,
                    analysis
                        .integrated_lufs
                        .map_or_else(|| "n/a".to_string(), |value| format!("{value:.2}"))
                );
                Ok(())
            }
        }
    }
}

fn decode_audio_for_analysis(
    format: ninocut_codec::ContainerFormat,
    bytes: &[u8],
) -> Result<(AudioBuffer, &'static str), ErrorInfo> {
    use ninocut_codec::ContainerFormat;
    match format {
        ContainerFormat::Wav => ninocut_codec::decode_wav_pcm16(bytes)
            .map(|audio| (audio, "wav"))
            .map_err(crate::codec_error),
        ContainerFormat::Mp3 => ninocut_codec::decode_mp3(bytes)
            .map(|audio| (audio, "mp3"))
            .map_err(crate::codec_error),
        ContainerFormat::Flac => ninocut_codec::decode_flac(bytes)
            .map(|audio| (audio, "flac"))
            .map_err(crate::codec_error),
        ContainerFormat::Ogg => ninocut_codec::decode_ogg(bytes)
            .map(|audio| (audio, "ogg"))
            .map_err(crate::codec_error),
        ContainerFormat::Mp4 => {
            let (_, audio) = ninocut_codec::decode_native_mp4(bytes).map_err(crate::codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "MP4 file has no audio stream",
                )
            })?;
            Ok((audio, "mp4"))
        }
        ContainerFormat::Avi => {
            let audio = ninocut_codec::decode_mjpeg_avi_audio(bytes)
                .map_err(crate::codec_error)?
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "AVI file has no audio stream",
                    )
                })?;
            Ok((audio, "avi"))
        }
        ContainerFormat::Webm => {
            let (_, audio) =
                ninocut_codec::decode_native_webm(bytes).map_err(crate::codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "WebM file has no audio stream",
                )
            })?;
            Ok((audio, "webm"))
        }
        ContainerFormat::Matroska => {
            let (_, audio) =
                ninocut_codec::decode_native_webm(bytes).map_err(crate::codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "Matroska file has no audio stream",
                )
            })?;
            Ok((audio, "matroska"))
        }
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unsupported audio container {:?}; audio analyze supports WAV, MP3, FLAC, Ogg Opus/Vorbis, MP4, AVI, and WebM audio streams",
                other
            ),
        )),
    }
}

pub fn timeline_audio(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let (project_file, project) = load_project(project_arg.project, session_id)?;
    let timeline = project.timeline.clone().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            "project has no timeline; run 'ninocut timeline create --duration <TIME>' first",
        )
    })?;
    let input = crate::load_input(&project_file)?;
    let mut media = crate::MediaContext::from_input(&input);
    let any_solo = timeline
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Audio && track.solo && !track.muted);
    let mut tracks_json = Vec::new();
    let mut clips_json = Vec::new();
    let mut missing_assets = BTreeSet::new();
    for track in &timeline.tracks {
        if track.kind != TrackKind::Audio {
            continue;
        }
        let audible = !track.muted && (!any_solo || track.solo);
        let clip_ids: Vec<String> = track.clips.iter().map(|clip| clip.id.to_string()).collect();
        tracks_json.push(json!({
            "id": track.id.to_string(),
            "name": track.name,
            "kind": track.kind,
            "gain": track.gain,
            "pan": track.pan,
            "muted": track.muted,
            "solo": track.solo,
            "audible": audible,
            "clips": clip_ids,
            "clip_count": track.clips.len(),
        }));
        for clip in &track.clips {
            let asset_available = match &clip.asset {
                Some(asset) => input
                    .asset_paths
                    .get(asset)
                    .is_some_and(|path| path.is_file()),
                None => false,
            };
            if let Some(asset) = &clip.asset {
                if !asset_available {
                    missing_assets.insert(asset.to_string());
                }
            }
            let speed_supported = (clip.speed - 1.0).abs() <= f32::EPSILON;
            let warning = if speed_supported {
                None
            } else {
                Some(format!(
                    "speed {} is unsupported; only speed 1.0 is mixed",
                    clip.speed
                ))
            };
            let mut clip_payload = json!({
                "id": clip.id.to_string(),
                "name": clip.name,
                "track": track.id.to_string(),
                "kind": clip.kind,
                "asset": clip.asset.as_ref().map(ToString::to_string),
                "asset_available": asset_available,
                "start": clip.start,
                "duration": clip.duration,
                "source_in": clip.source_in,
                "source_out": clip.source_out,
                "speed": clip.speed,
                "speed_supported": speed_supported,
                "gain": clip.gain,
                "pan": track.pan,
                "fade_in": clip.fade_in,
                "fade_out": clip.fade_out,
            });
            if let Some(message) = warning {
                clip_payload["warning"] = json!(message);
            }
            clips_json.push(clip_payload);
        }
    }
    let mut warnings: Vec<ninocut_engine::RenderWarning> = Vec::new();
    let mix = if timeline.duration.as_seconds() > 0.0 {
        let mut source_warnings: Vec<ninocut_engine::RenderWarning> = Vec::new();
        let mix = {
            let asset_paths = &input.asset_paths;
            ninocut_engine::mix_timeline_audio(&timeline, Time::ZERO, timeline.duration, |asset| {
                let Some(path) = asset_paths.get(asset) else {
                    return None;
                };
                let (probe, _) = media.probe_asset(asset, path);
                let info = match probe {
                    Ok(info) => info,
                    Err(message) => {
                        source_warnings.push(ninocut_engine::RenderWarning {
                            node: None,
                            code: "timeline_audio_decode".to_string(),
                            message: format!("audio asset '{asset}': {message}"),
                        });
                        return None;
                    }
                };
                if !info.has_audio {
                    source_warnings.push(ninocut_engine::RenderWarning {
                        node: None,
                        code: "timeline_audio_stream".to_string(),
                        message: format!("audio asset '{asset}' has no audio stream"),
                    });
                    return None;
                }
                match media.audio_for(asset, path) {
                    Ok(Some(audio)) => Some(ninocut_engine::TimelineAudioBuffer::new(
                        audio.sample_rate(),
                        audio.channels(),
                        audio.samples().to_vec(),
                    )),
                    Ok(None) => {
                        source_warnings.push(ninocut_engine::RenderWarning {
                            node: None,
                            code: "timeline_audio_stream".to_string(),
                            message: format!("audio asset '{asset}' has no audio stream"),
                        });
                        None
                    }
                    Err(message) => {
                        source_warnings.push(ninocut_engine::RenderWarning {
                            node: None,
                            code: "timeline_audio_decode".to_string(),
                            message: format!("audio asset '{asset}': {message}"),
                        });
                        None
                    }
                }
            })
            .map_err(engine_error)?
        };
        warnings.extend(source_warnings);
        mix
    } else {
        None
    };
    let mix_json = match mix {
        Some(mix) => {
            warnings.extend(mix.warnings.clone());
            if mix.mixed_clips == 0 {
                serde_json::Value::Null
            } else {
                let analysis =
                    analyze_audio(&mix.samples, mix.sample_rate, mix.channels).map_err(engine_error)?;
                json!({
                    "analysis": analysis,
                    "pre_clamp_peak": mix.pre_clamp_peak,
                    "clipped_samples": mix.clipped_samples,
                    "mixed_clips": mix.mixed_clips,
                    "sample_rate": mix.sample_rate,
                    "channels": mix.channels,
                })
            }
        }
        None => serde_json::Value::Null,
    };
    let track_count = tracks_json.len();
    let clip_count = clips_json.len();
    let mut payload = project_payload(&project_file, session_id);
    payload["timeline"] = json!({
        "frame_rate": timeline.frame_rate,
        "duration": timeline.duration,
        "duration_frames": timeline.duration_frames(),
    });
    payload["tracks"] = json!(tracks_json);
    payload["clips"] = json!(clips_json);
    payload["track_count"] = json!(track_count);
    payload["clip_count"] = json!(clip_count);
    payload["missing_assets"] = json!(missing_assets.into_iter().collect::<Vec<_>>());
    payload["mix"] = mix_json;
    payload["warnings"] = json!(warnings);
    if output.is_json() {
        output.success("timeline.audio", &payload)
    } else {
        println!(
            "timeline audio: {track_count} audio track(s), {clip_count} clip(s), {} warning(s); mix={}",
            warnings.len(),
            if payload["mix"].is_null() { "none" } else { "present" }
        );
        Ok(())
    }
}
