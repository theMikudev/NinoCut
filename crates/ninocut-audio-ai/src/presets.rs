//! Curated model presets for local TTS and STT runtimes.
//!
//! Presets only describe repository files that expose a verifiable SHA-256 on
//! HuggingFace. Installation still downloads through the explicit
//! `ai models install-preset` command, verifies every hash, and publishes
//! atomically into the local model directory. Inference runs through the
//! explicit local command provider bridge, never implicitly in the background.

use serde::{Deserialize, Serialize};

use crate::{AiError, ProviderKind};

/// One curated model preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPreset {
    /// Stable preset id used on the command line.
    pub id: String,
    /// Human-readable model name.
    pub name: String,
    /// Provider kind this model serves.
    pub kind: ProviderKind,
    /// HuggingFace repository (`OWNER/NAME`).
    pub repo: String,
    /// Repository files selected for the verified manifest.
    pub files: Vec<String>,
    /// How the local command bridge should invoke the installed model.
    pub runtime: String,
    /// Short description and size context.
    pub description: String,
}

const LOCAL_COMMAND_RUNTIME: &str = "local-command";

fn preset(
    id: &str,
    name: &str,
    kind: ProviderKind,
    repo: &str,
    files: &[&str],
    description: &str,
) -> ModelPreset {
    ModelPreset {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        repo: repo.to_string(),
        files: files.iter().map(|file| (*file).to_string()).collect(),
        runtime: LOCAL_COMMAND_RUNTIME.to_string(),
        description: description.to_string(),
    }
}

/// All curated presets shipped with NinoCut.
#[must_use]
pub fn curated_presets() -> Vec<ModelPreset> {
    vec![
        preset(
            "kokoro-82m",
            "Kokoro 82M TTS",
            ProviderKind::Tts,
            "hexgrad/Kokoro-82M",
            &["kokoro-v1_0.pth", "voices/af_heart.pt"],
            "Compact TTS model with selectable voices; ~313 MiB including one voice.",
        ),
        preset(
            "kitten-tts-nano-0.8",
            "Kitten TTS Nano 0.8",
            ProviderKind::Tts,
            "KittenML/kitten-tts-nano-0.8",
            &["kitten_tts_nano_v0_8.onnx", "voices.npz"],
            "ONNX nano TTS model; ~58 MiB.",
        ),
        preset(
            "whisper-tiny",
            "Whisper tiny",
            ProviderKind::Stt,
            "openai/whisper-tiny",
            &["model.safetensors"],
            "Fast multilingual transcription; ~151 MiB.",
        ),
        preset(
            "whisper-base",
            "Whisper base",
            ProviderKind::Stt,
            "openai/whisper-base",
            &["model.safetensors"],
            "Balanced multilingual transcription; ~151 MiB.",
        ),
        preset(
            "whisper-small",
            "Whisper small",
            ProviderKind::Stt,
            "openai/whisper-small",
            &["model.safetensors"],
            "Higher accuracy multilingual transcription; ~484 MiB.",
        ),
        preset(
            "whisper-medium",
            "Whisper medium",
            ProviderKind::Stt,
            "openai/whisper-medium",
            &["model.safetensors"],
            "Large multilingual transcription; ~1.53 GiB.",
        ),
        preset(
            "whisper-large-v3",
            "Whisper large-v3",
            ProviderKind::Stt,
            "openai/whisper-large-v3",
            &["model.safetensors"],
            "Most accurate Whisper multilingual transcription; ~3.09 GiB.",
        ),
        preset(
            "parakeet-tdt-0.6b-v2",
            "Parakeet TDT 0.6B v2",
            ProviderKind::Stt,
            "nvidia/parakeet-tdt-0.6b-v2",
            &["parakeet-tdt-0.6b-v2.nemo"],
            "English ASR NeMo model; ~2.48 GiB.",
        ),
    ]
}

/// Look up one curated preset by id.
pub fn find_preset(id: &str) -> Result<ModelPreset, AiError> {
    curated_presets()
        .into_iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| {
            let available = curated_presets()
                .into_iter()
                .map(|preset| preset.id)
                .collect::<Vec<_>>()
                .join(", ");
            AiError::NotFound(format!(
                "unknown model preset '{id}'; available presets: {available}"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::{curated_presets, find_preset};
    use crate::ProviderKind;

    #[test]
    fn presets_have_unique_ids_and_valid_repositories() {
        let presets = curated_presets();
        assert!(presets.len() >= 8);
        let mut ids = std::collections::BTreeSet::new();
        for preset in &presets {
            assert!(ids.insert(preset.id.clone()), "duplicate preset id {}", preset.id);
            assert!(preset.repo.contains('/'));
            assert!(!preset.files.is_empty());
            assert_eq!(preset.runtime, "local-command");
        }
        assert!(presets
            .iter()
            .any(|preset| preset.kind == ProviderKind::Tts));
        assert!(presets
            .iter()
            .any(|preset| preset.kind == ProviderKind::Stt));
    }

    #[test]
    fn finds_presets_and_rejects_unknown_ids() {
        let whisper = find_preset("whisper-tiny").unwrap();
        assert_eq!(whisper.kind, ProviderKind::Stt);
        assert_eq!(whisper.repo, "openai/whisper-tiny");
        let kokoro = find_preset("kokoro-82m").unwrap();
        assert_eq!(kokoro.kind, ProviderKind::Tts);
        let error = find_preset("missing-model").unwrap_err();
        assert_eq!(error.code(), "not_found");
    }
}