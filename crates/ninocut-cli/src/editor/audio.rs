//! Audio synthesis, analysis, and timeline audio reporting commands.

use std::collections::BTreeSet;

use ninocut_anim::TrackKind;
use ninocut_codec::AudioBuffer;
use ninocut_core::{ErrorCode, ErrorInfo, Time};
use ninocut_engine::{
    analyze_audio, master_audio, music_instruments, render_music_score, synthesize, validate_score,
    AudioAnalysis, MasteringConfig, MusicScore, SfxPreset, SynthSource, SynthSpec, Waveform,
};
use serde_json::json;

use crate::cli::{AudioCommand, AudioPresetArg, AudioReactCurveArg, AudioWaveformArg};
use crate::editor::audio_react::ReactRequest;
use crate::editor::common::{
    engine_error, load_project, project_payload, read_session_text_file, ProjectArg,
};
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

fn analyze_pcm_f32(
    samples: &[f32],
    sample_rate: u32,
    channels: u16,
) -> Result<AudioAnalysis, ErrorInfo> {
    if channels == 0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "audio analyze received zero channels",
        ));
    }
    if channels <= 2 {
        return analyze_audio(samples, sample_rate, channels).map_err(engine_error);
    }
    // Engine loudness analysis is defined for mono/stereo. For multichannel
    // audio accepted by extended decode and audio plugins, compute exact
    // sample-level metrics across all channels and approximate gated loudness
    // from a deterministic alternating-channel stereo fold-down.
    let channel_count = usize::from(channels);
    let frames = samples.len() / channel_count;
    let mut folded = Vec::with_capacity(frames * 2);
    let pairs = (channels as f32 / 2.0).max(1.0);
    for frame in 0..frames {
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        for channel in 0..channel_count {
            let sample = samples[frame * channel_count + channel];
            if channel % 2 == 0 {
                left += sample;
            } else {
                right += sample;
            }
        }
        folded.push(left / pairs);
        folded.push(right / pairs);
    }
    let mut analysis = analyze_audio(&folded, sample_rate, 2).map_err(engine_error)?;
    let finite: Vec<f32> = samples
        .iter()
        .map(|sample| if sample.is_finite() { *sample } else { 0.0 })
        .collect();
    let peak = finite.iter().fold(0.0f32, |max, sample| max.max(sample.abs()));
    let floor = 10f32.powf(-120.0 / 20.0);
    let peak_dbfs = if peak <= floor {
        -120.0
    } else {
        20.0 * peak.log10()
    };
    let sum_squares: f64 = finite
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum();
    let rms = if finite.is_empty() {
        0.0
    } else {
        (sum_squares / finite.len() as f64).sqrt() as f32
    };
    let rms_dbfs = if rms <= floor {
        -120.0
    } else {
        20.0 * rms.log10()
    };
    let clipped_samples = finite
        .iter()
        .filter(|sample| sample.abs() >= 1.0)
        .count();
    analysis.sample_rate = sample_rate;
    analysis.channels = channels;
    analysis.frames = frames;
    analysis.duration_seconds = if sample_rate == 0 {
        0.0
    } else {
        frames as f64 / f64::from(sample_rate)
    };
    analysis.peak_dbfs = peak_dbfs;
    analysis.rms_dbfs = rms_dbfs;
    analysis.clipped_samples = clipped_samples;
    analysis.clipping = clipped_samples > 0;
    Ok(analysis)
}

fn analyze_extended_audio(
    audio: &ninocut_codec::FlacAudio,
) -> Result<(Vec<f32>, AudioAnalysis), ErrorInfo> {
    if audio.channels == 0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "audio analyze received zero channels",
        ));
    }
    let samples = crate::extended_audio_to_f32(audio).map_err(crate::codec_error)?;
    let analysis = analyze_pcm_f32(&samples, audio.sample_rate, audio.channels)?;
    Ok((samples, analysis))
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
            let (audio, format_label) = crate::decode_audio_supported(format, &bytes)?;
            let channels = audio.channels;
            let (_samples, analysis) = analyze_extended_audio(&audio)?;
            let mut payload = json!({
                "input": source.display().to_string(),
                "format": format_label,
                "sample_rate": audio.sample_rate,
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
                    audio.sample_rate,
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
        AudioCommand::Compose {
            score,
            output: destination,
        } => {
            let record = crate::active_session(session_id)?;
            let score_path = crate::session::ensure_within(&record.folder, &score)?;
            let destination = crate::session::ensure_within(&record.folder, &destination)?;
            if crate::path_extension_lower(&destination) != "wav" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio compose output {} must use the .wav extension",
                        destination.display()
                    ),
                ));
            }
            let raw = read_session_text_file(
                &score_path,
                session_id,
                "music score",
                32 * 1024 * 1024,
            )?;
            let score: MusicScore = serde_json::from_str(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid music score JSON: {error}"),
                )
            })?;
            validate_score(&score).map_err(engine_error)?;
            let render = render_music_score(&score).map_err(engine_error)?;
            let pcm = render.to_pcm16();
            let audio = AudioBuffer::new(render.sample_rate, render.channels, pcm).map_err(
                |error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("rendered music buffer: {error}"),
                    )
                },
            )?;
            let wav = ninocut_codec::encode_wav_pcm16(&audio).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("encode rendered WAV: {error}"))
            })?;
            let analysis =
                analyze_audio(&render.samples_f32, render.sample_rate, render.channels)
                    .map_err(engine_error)?;
            crate::write_output_atomically(&destination, &wav, "wav")?;
            let channels = usize::from(render.channels).max(1);
            let frames = render.samples_f32.len() / channels;
            let mut payload = json!({
                "output": destination.display().to_string(),
                "sample_rate": render.sample_rate,
                "channels": render.channels,
                "frames": frames,
                "duration_seconds": render.duration_seconds,
                "peak": render.peak,
                "clipped_samples": render.clipped_samples,
                "tracks_rendered": render.tracks_rendered,
                "analysis": analysis,
            });
            crate::attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("audio.compose", &payload)
            } else {
                println!(
                    "composed {} track(s) ({} frame(s), {} Hz, {:.3} s) to {}",
                    render.tracks_rendered,
                    frames,
                    render.sample_rate,
                    render.duration_seconds,
                    destination.display()
                );
                Ok(())
            }
        }
        AudioCommand::Instruments => {
            let instruments = music_instruments();
            if output.is_json() {
                output.success("audio.instruments", &instruments)
            } else {
                for instrument in instruments {
                    println!("{}: {}", instrument.name, instrument.description);
                }
                Ok(())
            }
        }
        AudioCommand::Master {
            input,
            output: destination,
            config,
            target_lufs,
            ceiling_dbfs,
            no_multiband,
            output_gain_db,
        } => {
            let record = crate::active_session(session_id)?;
            let source = crate::session::ensure_within(&record.folder, &input)?;
            let destination = crate::session::ensure_within(&record.folder, &destination)?;
            if crate::path_extension_lower(&destination) != "wav" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio master output {} must use the .wav extension",
                        destination.display()
                    ),
                ));
            }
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
            let (audio, _) = crate::decode_audio_supported(format, &bytes)?;
            if audio.channels == 0 || audio.channels > 2 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio master supports mono or stereo audio, got {} channels",
                        audio.channels
                    ),
                ));
            }
            let mut mastering_config = MasteringConfig::default();
            if let Some(config_path) = config {
                let raw = read_session_text_file(
                    &config_path,
                    session_id,
                    "mastering config",
                    1024 * 1024,
                )?;
                mastering_config =
                    serde_json::from_str::<MasteringConfig>(&raw).map_err(|error| {
                        ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!("invalid mastering config JSON: {error}"),
                        )
                    })?;
            }
            if let Some(target) = target_lufs {
                mastering_config.target_lufs = Some(target);
            }
            if let Some(ceiling) = ceiling_dbfs {
                mastering_config.true_peak_limiter.ceiling_dbfs = ceiling;
            }
            if no_multiband {
                mastering_config.multiband_compressor.enabled = false;
            }
            if let Some(gain) = output_gain_db {
                mastering_config.output_gain_db = gain;
            }
            let mut samples =
                crate::extended_audio_to_f32(&audio).map_err(crate::codec_error)?;
            let report = master_audio(
                &mut samples,
                audio.sample_rate,
                audio.channels,
                &mastering_config,
            )
            .map_err(engine_error)?;
            let pcm = crate::f32_to_pcm16(&samples);
            let buffer = AudioBuffer::new(audio.sample_rate, audio.channels, pcm).map_err(
                |error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("mastered audio buffer: {error}"),
                    )
                },
            )?;
            let wav = ninocut_codec::encode_wav_pcm16(&buffer).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("encode mastered WAV: {error}"))
            })?;
            crate::write_output_atomically(&destination, &wav, "wav")?;
            let frames = samples.len() / usize::from(audio.channels).max(1);
            let mut payload = json!({
                "input": source.display().to_string(),
                "output": destination.display().to_string(),
                "sample_rate": audio.sample_rate,
                "channels": audio.channels,
                "frames": frames,
                "bytes": wav.len(),
            });
            let report_value = serde_json::to_value(&report).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize mastering report: {error}"),
                )
            })?;
            if let (Some(payload_map), Some(report_map)) =
                (payload.as_object_mut(), report_value.as_object())
            {
                for (key, value) in report_map {
                    payload_map.insert(key.clone(), value.clone());
                }
            }
            crate::attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("audio.master", &payload)
            } else {
                println!(
                    "mastered {} -> {} ({} Hz, {} ch, {} frames, peak {:.2} dBFS)",
                    source.display(),
                    destination.display(),
                    audio.sample_rate,
                    audio.channels,
                    frames,
                    report.peak_dbfs_after
                );
                Ok(())
            }
        }
        AudioCommand::Effect {
            input,
            output: destination,
            plugin,
            effect_params,
            effect_preset,
            effect_fuel_limit,
        } => {
            if let Some(limit) = effect_fuel_limit {
                crate::plugin_host::validate_effect_fuel_limit_arg(limit)?;
            }
            let record = crate::active_session(session_id)?;
            let source = crate::session::ensure_within(&record.folder, &input)?;
            let destination = crate::session::ensure_within(&record.folder, &destination)?;
            if crate::path_extension_lower(&destination) != "wav" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio effect output {} must use the .wav extension",
                        destination.display()
                    ),
                ));
            }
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
            let (audio, format_label) = crate::decode_audio_supported(format, &bytes)?;
            if audio.channels == 0 || audio.channels > 8 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio effect supports 1..=8 channels, got {} channels",
                        audio.channels
                    ),
                ));
            }
            let samples = crate::extended_audio_to_f32(&audio).map_err(crate::codec_error)?;
            let mut effect = crate::AudioEffect::load(
                &plugin,
                &effect_params,
                &effect_preset,
                effect_fuel_limit,
            )?;
            let max_audio_samples = effect.limits().max_audio_samples;
            if samples.len() > max_audio_samples {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio input has {} samples, above the {max_audio_samples} sample limit",
                        samples.len()
                    ),
                ));
            }
            let plugin_id = effect.plugin_id().to_string();
            let rendered = effect.apply(audio.sample_rate, u32::from(audio.channels), &samples)?;
            let pcm = crate::f32_to_pcm16(&rendered.interleaved);
            let buffer = AudioBuffer::new(audio.sample_rate, audio.channels, pcm).map_err(
                |error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("audio effect buffer: {error}"),
                    )
                },
            )?;
            let analysis = analyze_pcm_f32(
                &crate::pcm16_to_f32(buffer.samples()),
                audio.sample_rate,
                audio.channels,
            )?;
            let wav = ninocut_codec::encode_wav_pcm16(&buffer).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("encode audio effect WAV: {error}"))
            })?;
            crate::write_output_atomically(&destination, &wav, "wav")?;
            let frames = rendered.frames;
            let duration_seconds = if audio.sample_rate == 0 {
                0.0
            } else {
                f64::from(frames) / f64::from(audio.sample_rate)
            };
            let mut payload = json!({
                "input": source.display().to_string(),
                "output": destination.display().to_string(),
                "plugin": plugin_id,
                "plugin_id": plugin_id,
                "media": "audio",
                "format": format_label,
                "sample_rate": audio.sample_rate,
                "channels": audio.channels,
                "frames": frames,
                "duration_seconds": duration_seconds,
                "fuel_used": rendered.fuel_used,
                "analysis": analysis,
            });
            crate::attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("audio.effect", &payload)
            } else {
                println!(
                    "applied audio plugin {} to {} -> {} ({} Hz, {} ch, {} frames, {:.3} s, fuel {})",
                    plugin_id,
                    source.display(),
                    destination.display(),
                    audio.sample_rate,
                    audio.channels,
                    frames,
                    duration_seconds,
                    rendered.fuel_used
                );
                Ok(())
            }
        }
        AudioCommand::React {
            node,
            source,
            feature,
            target,
            from,
            to,
            smoothing,
            threshold,
            curve,
            frame_range,
            key_step,
            fps,
            clip,
            replace,
            dry_run,
            project,
        } => {
            let curve = match curve {
                AudioReactCurveArg::Linear => "linear",
                AudioReactCurveArg::EaseIn => "ease-in",
                AudioReactCurveArg::EaseOut => "ease-out",
                AudioReactCurveArg::Exponential => "exponential",
            };
            crate::editor::audio_react::react(
                ReactRequest {
                    node,
                    source,
                    feature,
                    target,
                    from,
                    to,
                    smoothing,
                    threshold,
                    curve: curve.to_owned(),
                    frame_range,
                    key_step,
                    fps,
                    clip,
                    replace,
                    dry_run,
                },
                project,
                session_id,
                output,
            )
        }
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
    warnings.retain(|warning| !warning.is_blank());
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
