//! Bundled pure-Rust local inference runtime for curated TTS/STT models.
//!
//! Model files are explicit user-installed, SHA-256 verified artifacts under the
//! models directory. Inference runs locally without network access and returns
//! deterministic PCM16 WAV audio (TTS) or plain text (STT).

mod kitten_onnx;
mod kokoro_onnx;
mod stt;
mod tts;

use std::io::Read;
use std::path::{Path, PathBuf};

/// tract and candle recurse through model graphs; the 1 MiB default Windows
/// main-thread stack overflows on the curated ONNX/TTS graphs, so bundled
/// inference runs on a scoped worker thread with a larger stack.
const INFERENCE_STACK_BYTES: usize = 64 * 1024 * 1024;

use sha2::{Digest, Sha256};

use crate::http::TtsRequest;
use crate::models::{ModelManifest, safe_relative};
use crate::{AiError, Provider, ProviderKind};

/// A fully verified installed model ready for the bundled runtime.
pub(crate) struct VerifiedModel {
    pub(crate) dir: PathBuf,
    pub(crate) manifest: ModelManifest,
    pub(crate) runtime: String,
}

impl VerifiedModel {
    /// Safely resolve one manifest-relative file inside the model directory.
    pub(crate) fn path(&self, relative: &str) -> Result<PathBuf, AiError> {
        let relative_path = safe_relative(relative)?;
        Ok(self.dir.join(relative_path))
    }

    /// Read one manifest-relative file with a defensive size cap.
    pub(crate) fn read(&self, relative: &str) -> Result<Vec<u8>, AiError> {
        let path = self.path(relative)?;
        let metadata = std::fs::metadata(&path)
            .map_err(|error| AiError::Io(format!("inspect {}: {error}", path.display())))?;
        if metadata.len() > 4 * 1024 * 1024 * 1024 {
            return Err(AiError::Io(format!(
                "{} exceeds the 4 GiB model file limit",
                path.display()
            )));
        }
        std::fs::read(&path)
            .map_err(|error| AiError::Io(format!("read {}: {error}", path.display())))
    }

    /// Whether a manifest file exists.
    pub(crate) fn has_file(&self, relative: &str) -> bool {
        self.path(relative).is_ok_and(|path| path.is_file())
    }
}

/// Default model root (`NINOCUT_MODELS_DIR` or `<install root>/models`).
#[must_use]
pub fn default_models_root() -> PathBuf {
    std::env::var_os("NINOCUT_MODELS_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| ninocut_core::default_install_root().join("models"))
}

/// Load and fully verify an installed model for the bundled runtime.
pub(crate) fn load_model(
    models_root: &Path,
    model_name: &str,
    expected_kind: ProviderKind,
) -> Result<VerifiedModel, AiError> {
    if model_name.is_empty()
        || model_name.len() > 64
        || model_name == "."
        || model_name == ".."
        || !model_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(AiError::Config(format!(
            "invalid bundled model name '{model_name}'"
        )));
    }
    let dir = models_root.join(model_name);
    if !dir.is_dir() {
        return Err(AiError::NotFound(format!(
            "bundled model '{model_name}' is not installed in {}; run `ninocut ai models install-preset {model_name}`",
            models_root.display()
        )));
    }
    let manifest_path = dir.join("model.json");
    let raw = std::fs::read_to_string(&manifest_path).map_err(|error| {
        AiError::NotFound(format!(
            "model '{model_name}' has no readable model.json: {error}"
        ))
    })?;
    let manifest: ModelManifest = serde_json::from_str(&raw)
        .map_err(|error| AiError::Protocol(format!("invalid model.json for '{model_name}': {error}")))?;
    manifest.validate()?;
    if manifest.name != model_name {
        return Err(AiError::Config(format!(
            "model directory '{model_name}' contains manifest for '{}'",
            manifest.name
        )));
    }
    if manifest.kind != expected_kind {
        return Err(AiError::Config(format!(
            "model '{}' is {:?}, not {:?}",
            manifest.name, manifest.kind, expected_kind
        )));
    }
    let runtime = manifest.runtime.clone().ok_or_else(|| {
        AiError::Unsupported(format!(
            "model '{}' does not declare a bundled runtime engine",
            manifest.name
        ))
    })?;
    for file in &manifest.files {
        let relative = safe_relative(&file.path)?;
        let path = dir.join(relative);
        let metadata = std::fs::metadata(&path).map_err(|error| {
            AiError::NotFound(format!("model file {} is missing: {error}", path.display()))
        })?;
        if !metadata.is_file() {
            return Err(AiError::NotFound(format!(
                "model file {} is not a regular file",
                path.display()
            )));
        }
        let digest = hash_file(&path)?;
        if !digest.eq_ignore_ascii_case(&file.sha256) {
            return Err(AiError::Protocol(format!(
                "model file {} failed SHA-256 verification",
                path.display()
            )));
        }
    }
    Ok(VerifiedModel {
        dir,
        manifest,
        runtime,
    })
}

fn hash_file(path: &Path) -> Result<String, AiError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| AiError::Io(format!("open {}: {error}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| AiError::Io(format!("read {}: {error}", path.display())))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Run bundled TTS for a `runtime = "bundled"` provider.
fn run_in_inference_worker<T: Send>(
    task: impl FnOnce() -> Result<T, AiError> + Send,
) -> Result<T, AiError> {
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name("ninocut-local-inference".to_string())
            .stack_size(INFERENCE_STACK_BYTES)
            .spawn_scoped(scope, task)
            .map_err(|error| AiError::Io(format!("spawn local inference worker: {error}")))?;
        handle
            .join()
            .map_err(|_| AiError::Protocol("bundled local inference worker panicked".to_string()))?
    })
}

/// Run bundled TTS for a `runtime = "bundled"` provider.
pub(crate) fn synthesize_local(
    provider: &Provider,
    request: &TtsRequest<'_>,
) -> Result<Vec<u8>, AiError> {
    run_in_inference_worker(|| {
        let root = default_models_root();
        let model = load_model(&root, &provider.model, ProviderKind::Tts)?;
        match model.runtime.as_str() {
            "kokoro-onnx" | "kitten-onnx" => tts::synthesize(&model, request),
            other => Err(AiError::Unsupported(format!(
                "model '{}' uses unsupported bundled TTS runtime '{other}'",
                model.manifest.name
            ))),
        }
    })
}

/// Run bundled STT for a `runtime = "bundled"` provider.
pub(crate) fn transcribe_local(provider: &Provider, audio: &[u8]) -> Result<String, AiError> {
    run_in_inference_worker(|| {
        let root = default_models_root();
        let model = load_model(&root, &provider.model, ProviderKind::Stt)?;
        match model.runtime.as_str() {
            "whisper-candle" | "parakeet-onnx" => stt::transcribe(&model, audio),
            other => Err(AiError::Unsupported(format!(
                "model '{}' uses unsupported bundled STT runtime '{other}'",
                model.manifest.name
            ))),
        }
    })
}

/// Decode a PCM16 WAV input and downmix it to mono f32 samples in [-1, 1].
pub(crate) fn decode_wav_mono_f32(audio: &[u8]) -> Result<(u32, Vec<f32>), AiError> {
    let buffer = ninocut_codec::decode_wav_pcm16(audio)
        .map_err(|error| AiError::Protocol(format!("decode WAV input: {error}")))?;
    let sample_rate = buffer.sample_rate();
    let channels = usize::from(buffer.channels());
    if sample_rate == 0 || channels == 0 {
        return Err(AiError::Protocol(
            "WAV input has zero sample rate or channels".to_string(),
        ));
    }
    let mut mono = Vec::new();
    for frame in buffer.samples().chunks_exact(channels) {
        let sum: i32 = frame.iter().map(|sample| i32::from(*sample)).sum();
        mono.push((sum as f32 / channels as f32) / 32768.0);
    }
    Ok((sample_rate, mono))
}

/// Deterministic linear-interpolation resampler for mono f32 audio.
pub(crate) fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if input.is_empty() || from == 0 || to == 0 {
        return Vec::new();
    }
    if from == to {
        return input.to_vec();
    }
    let source_len = input.len();
    let output_len = ((source_len as u64 * u64::from(to) + u64::from(from) / 2) / u64::from(from))
        .max(1) as usize;
    let step = f64::from(from) / f64::from(to);
    let mut output = Vec::with_capacity(output_len);
    for index in 0..output_len {
        let position = index as f64 * step;
        let floor = position.floor() as usize;
        let fraction = (position - floor as f64) as f32;
        if floor >= source_len {
            output.push(0.0);
            continue;
        }
        let left = input[floor];
        let right = if floor + 1 < source_len {
            input[floor + 1]
        } else {
            left
        };
        output.push(left + (right - left) * fraction);
    }
    output
}

/// Encode mono f32 samples in [-1, 1] as canonical PCM16 WAV.
pub(crate) fn encode_mono_wav_f32(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, AiError> {
    if sample_rate == 0 {
        return Err(AiError::Protocol("WAV sample rate must be positive".to_string()));
    }
    if samples.is_empty() {
        return Err(AiError::Protocol(
            "inference produced no audio samples".to_string(),
        ));
    }
    let pcm: Vec<i16> = samples
        .iter()
        .map(|sample| {
            if sample.is_finite() {
                (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
            } else {
                0
            }
        })
        .collect();
    let buffer = ninocut_codec::AudioBuffer::new(sample_rate, 1, pcm)
        .map_err(|error| AiError::Protocol(format!("build WAV buffer: {error}")))?;
    ninocut_codec::encode_wav_pcm16(&buffer)
        .map_err(|error| AiError::Protocol(format!("encode WAV output: {error}")))
}

#[cfg(test)]
mod tests {
    use super::{
        decode_wav_mono_f32, encode_mono_wav_f32, load_model, resample_linear,
        run_in_inference_worker,
    };
    use crate::models::{MODEL_SCHEMA, ModelFile, ModelManifest};
    use crate::{AiError, ProviderKind};
    use sha2::{Digest, Sha256};

    fn temp_root(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "ninocut-local-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn write_installed_model(
        root: &std::path::Path,
        dir_name: &str,
        manifest: &ModelManifest,
        files: &[(&str, &[u8])],
    ) {
        let dir = root.join(dir_name);
        std::fs::create_dir_all(&dir).unwrap();
        for (relative, bytes) in files {
            let path = dir.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::write(
            dir.join("model.json"),
            serde_json::to_vec_pretty(manifest).unwrap(),
        )
        .unwrap();
    }

    fn manifest(name: &str, runtime: Option<&str>, bytes: &[u8]) -> ModelManifest {
        ModelManifest {
            schema: MODEL_SCHEMA.to_string(),
            name: name.to_string(),
            kind: ProviderKind::Tts,
            license: None,
            runtime: runtime.map(str::to_string),
            files: vec![ModelFile {
                path: "weights.bin".to_string(),
                url: "https://example.invalid/weights.bin".to_string(),
                sha256: sha256_hex(bytes),
            }],
        }
    }

    #[test]
    fn bundled_model_loading_verifies_manifest_kind_runtime_and_hashes() {
        let root = temp_root("verify");
        let bytes = b"verified-weights";
        let good = manifest("demo", Some("kokoro-onnx"), bytes);
        write_installed_model(&root, "demo", &good, &[("weights.bin", bytes)]);
        let loaded = load_model(&root, "demo", ProviderKind::Tts).unwrap();
        assert_eq!(loaded.runtime, "kokoro-onnx");

        assert!(matches!(
            load_model(&root, "demo", ProviderKind::Stt),
            Err(AiError::Config(_))
        ));
        assert!(matches!(
            load_model(&root, "../demo", ProviderKind::Tts),
            Err(AiError::Config(_))
        ));
        assert!(matches!(
            load_model(&root, "missing", ProviderKind::Tts),
            Err(AiError::NotFound(_))
        ));

        std::fs::write(root.join("demo/weights.bin"), b"tampered").unwrap();
        assert!(matches!(
            load_model(&root, "demo", ProviderKind::Tts),
            Err(AiError::Protocol(_))
        ));

        let other = manifest("different-name", Some("kokoro-onnx"), bytes);
        write_installed_model(&root, "mismatch", &other, &[("weights.bin", bytes)]);
        assert!(matches!(
            load_model(&root, "mismatch", ProviderKind::Tts),
            Err(AiError::Config(_))
        ));

        let no_runtime = manifest("legacy", None, bytes);
        write_installed_model(&root, "legacy", &no_runtime, &[("weights.bin", bytes)]);
        assert!(matches!(
            load_model(&root, "legacy", ProviderKind::Tts),
            Err(AiError::Unsupported(_))
        ));

        let mut wrong_hash = manifest("badhash", Some("kokoro-onnx"), bytes);
        wrong_hash.files[0].sha256 = "0".repeat(64);
        write_installed_model(&root, "badhash", &wrong_hash, &[("weights.bin", bytes)]);
        assert!(matches!(
            load_model(&root, "badhash", ProviderKind::Tts),
            Err(AiError::Protocol(_))
        ));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn wav_f32_round_trip_and_mono_downmix() {
        let samples = vec![0.0f32, 0.5, -0.5, 0.25];
        let wav = encode_mono_wav_f32(&samples, 24_000).unwrap();
        assert!(wav.starts_with(b"RIFF"));
        let (rate, decoded) = decode_wav_mono_f32(&wav).unwrap();
        assert_eq!(rate, 24_000);
        assert_eq!(decoded.len(), samples.len());
        assert!((decoded[1] - 0.5).abs() < 0.001);
        assert!((decoded[2] + 0.5).abs() < 0.001);
    }

    #[test]
    fn inference_worker_propagates_results_errors_and_panics() {
        assert_eq!(
            run_in_inference_worker(|| Ok::<u32, AiError>(7)).unwrap(),
            7
        );
        let error = run_in_inference_worker::<()>(|| {
            Err(AiError::Config("bad input".to_string()))
        })
        .unwrap_err();
        assert_eq!(error.code(), "invalid_config");
        let panic = run_in_inference_worker::<()>(|| panic!("test panic")).unwrap_err();
        assert!(matches!(panic, AiError::Protocol(_)));
    }

    #[test]
    fn linear_resampling_is_deterministic() {
        let input: Vec<f32> = (0..160).map(|index| index as f32 / 160.0).collect();
        let first = resample_linear(&input, 16_000, 8_000);
        let second = resample_linear(&input, 16_000, 8_000);
        assert_eq!(first, second);
        assert_eq!(first.len(), 80);
        assert!((first[0] - 0.0).abs() < 0.001);
    }
}