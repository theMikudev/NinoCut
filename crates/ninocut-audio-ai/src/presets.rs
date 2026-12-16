//! Curated model presets for the bundled local TTS and STT runtime.
//!
//! Presets carry immutable file URLs (repository + commit revision + path)
//! and SHA-256 hashes for every required model, tokenizer, voice, and
//! configuration file. Installing a preset is still an explicit user command;
//! inference itself is fully offline and uses only the bundled pure-Rust
//! runtime.

use serde::{Deserialize, Serialize};

use crate::models::{MODEL_SCHEMA, ModelFile, ModelManifest};
use crate::{AiError, ProviderKind};

const HUGGINGFACE_BASE: &str = "https://huggingface.co";

const KOKORO_ONNX_REPO: &str = "onnx-community/Kokoro-82M-v1.0-ONNX";
const KOKORO_ONNX_REVISION: &str = "1939ad2a8e416c0acfeecc08a694d14ef25f2231";
const KOKORO_CONFIG_REPO: &str = "hexgrad/Kokoro-82M";
const KOKORO_CONFIG_REVISION: &str = "f3ff3571791e39611d31c381e3a41a3af07b4987";
const KITTEN_REPO: &str = "KittenML/kitten-tts-nano-0.8-fp32";
const KITTEN_REVISION: &str = "e73cfb095bd949c786ccdcf3b8ab04eb36c47442";
const PARAKEET_REPO: &str = "istupakov/parakeet-tdt-0.6b-v2-onnx";
const PARAKEET_REVISION: &str = "109a6cdeeff6c99d6d0e487ae24cffdef58c3d84";

/// One pinned file in a curated preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetFile {
    /// HuggingFace repository (`OWNER/NAME`) hosting the file.
    pub repo: String,
    /// Immutable HuggingFace commit revision containing the pinned file.
    pub revision: String,
    /// Repository-relative path and installed layout path.
    pub path: String,
    /// Pinned SHA-256 of the downloaded file.
    pub sha256: String,
}

/// One curated model preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPreset {
    /// Stable preset id used on the command line and as installed model name.
    pub id: String,
    /// Human-readable model name.
    pub name: String,
    /// Provider kind this model serves.
    pub kind: ProviderKind,
    /// Primary HuggingFace repository for display/diagnostics.
    pub repo: String,
    /// Curated files selected for the verified manifest.
    pub files: Vec<PresetFile>,
    /// Bundled runtime engine id (`kokoro-onnx`, `kitten-onnx`,
    /// `whisper-candle`, `parakeet-onnx`).
    pub runtime: String,
    /// Model license identifier.
    pub license: Option<String>,
    /// Short description and size context.
    pub description: String,
}

fn file(repo: &str, revision: &str, path: &str, sha256: &str) -> PresetFile {
    PresetFile {
        repo: repo.to_string(),
        revision: revision.to_string(),
        path: path.to_string(),
        sha256: sha256.to_string(),
    }
}

fn preset(
    id: &str,
    name: &str,
    kind: ProviderKind,
    repo: &str,
    runtime: &str,
    license: &str,
    files: Vec<PresetFile>,
    description: &str,
) -> ModelPreset {
    ModelPreset {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        repo: repo.to_string(),
        files,
        runtime: runtime.to_string(),
        license: Some(license.to_string()),
        description: description.to_string(),
    }
}

fn whisper_preset(
    id: &str,
    name: &str,
    repo: &str,
    revision: &str,
    model_sha: &str,
    config_sha: &str,
    vocab_sha: &str,
    merges_sha: &str,
    added_sha: &str,
    description: &str,
) -> ModelPreset {
    preset(
        id,
        name,
        ProviderKind::Stt,
        repo,
        "whisper-candle",
        "MIT",
        vec![
            file(repo, revision, "model.safetensors", model_sha),
            file(repo, revision, "config.json", config_sha),
            file(repo, revision, "vocab.json", vocab_sha),
            file(repo, revision, "merges.txt", merges_sha),
            file(repo, revision, "added_tokens.json", added_sha),
        ],
        description,
    )
}

/// All curated presets shipped with NinoCut.
#[must_use]
pub fn curated_presets() -> Vec<ModelPreset> {
    vec![
        preset(
            "kokoro-82m",
            "Kokoro 82M TTS",
            ProviderKind::Tts,
            KOKORO_ONNX_REPO,
            "kokoro-onnx",
            "Apache-2.0",
            vec![
                file(
                    KOKORO_ONNX_REPO,
                    KOKORO_ONNX_REVISION,
                    "onnx/model.onnx",
                    "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb",
                ),
                file(
                    KOKORO_ONNX_REPO,
                    KOKORO_ONNX_REVISION,
                    "voices/af.bin",
                    "a4f11d9d055a12bfa0db2668a3e4f0ef8fd1f1ccca69494479718e44dbf9e41a",
                ),
                file(
                    KOKORO_CONFIG_REPO,
                    KOKORO_CONFIG_REVISION,
                    "config.json",
                    "5abb01e2403b072bf03d04fde160443e209d7a0dad49a423be15196b9b43c17f",
                ),
            ],
            "Compact TTS model with the default English voice; ~311 MiB.",
        ),
        preset(
            "kitten-tts-nano-0.8",
            "Kitten TTS Nano 0.8",
            ProviderKind::Tts,
            KITTEN_REPO,
            "kitten-onnx",
            "Apache-2.0",
            vec![
                file(
                    KITTEN_REPO,
                    KITTEN_REVISION,
                    "kitten_tts_nano_v0_8.onnx",
                    "320564d2615f235de972ca27a7f39551c94185cfa24ca85b07a29084135f1e5e",
                ),
                file(
                    KITTEN_REPO,
                    KITTEN_REVISION,
                    "voices.npz",
                    "8aa7cee235abb0739cb51e6559685f65a4dacd95568833d05699b1633f519b3f",
                ),
                file(
                    KITTEN_REPO,
                    KITTEN_REVISION,
                    "config.json",
                    "b66006ccbeccd4de5fc3c9272059c47f5725df7215fd889785c03602652fab64",
                ),
            ],
            "ONNX nano TTS model with eight voices; ~57 MiB.",
        ),
        whisper_preset(
            "whisper-tiny",
            "Whisper tiny",
            "openai/whisper-tiny",
            "169d4a4341b33bc18d8881c4b69c2e104e1cc0af",
            "7ebd0e69e78190ffe1438491fa05cc1f5c1aa3a4c4db3bc1723adbb551ea2395",
            "ffdccec4f3211f4c63310f2b7098f309fe70f3952cedc5e4d11e43f5b2379b98",
            "8f680bba319e01a653d2e8a5dbc17a9157179e0576e6ce74ce0c06356c6e24f9",
            "2df2990a395e35e8dfbc7511e08c12d56018d8d04691e0133e5d63b21e154dc6",
            "9715fd2243b6f06a5858b5e32950d2853f73dd5bc201aafcf76f5082a2d8acd1",
            "Fast multilingual transcription; ~144 MiB.",
        ),
        whisper_preset(
            "whisper-base",
            "Whisper base",
            "openai/whisper-base",
            "e37978b90ca9030d5170a5c07aadb050351a65bb",
            "07cadb9f25677c8d50df603e66a98fbd842cce45047139baeb16e6219a1e807b",
            "a153c53883a6799b6f056b4a8d1a515c9926d03994682ba88a7616618d7da0c1",
            "8f680bba319e01a653d2e8a5dbc17a9157179e0576e6ce74ce0c06356c6e24f9",
            "2df2990a395e35e8dfbc7511e08c12d56018d8d04691e0133e5d63b21e154dc6",
            "9715fd2243b6f06a5858b5e32950d2853f73dd5bc201aafcf76f5082a2d8acd1",
            "Balanced multilingual transcription; ~277 MiB.",
        ),
        whisper_preset(
            "whisper-small",
            "Whisper small",
            "openai/whisper-small",
            "973afd24965f72e36ca33b3055d56a652f456b4d",
            "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b",
            "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4",
            "8f680bba319e01a653d2e8a5dbc17a9157179e0576e6ce74ce0c06356c6e24f9",
            "2df2990a395e35e8dfbc7511e08c12d56018d8d04691e0133e5d63b21e154dc6",
            "9715fd2243b6f06a5858b5e32950d2853f73dd5bc201aafcf76f5082a2d8acd1",
            "Higher accuracy multilingual transcription; ~922 MiB.",
        ),
        whisper_preset(
            "whisper-medium",
            "Whisper medium",
            "openai/whisper-medium",
            "abdf7c39ab9d0397620ccaea8974cc764cd0953e",
            "62f73550fa6db24b0c6f6c5962bd0dae80fa644e93cde9cd9c3792971b47fd28",
            "18706810eb740d1dc54d1db181358d5f8578600d0f449e51dfd4798c0223a1f5",
            "8f680bba319e01a653d2e8a5dbc17a9157179e0576e6ce74ce0c06356c6e24f9",
            "2df2990a395e35e8dfbc7511e08c12d56018d8d04691e0133e5d63b21e154dc6",
            "9715fd2243b6f06a5858b5e32950d2853f73dd5bc201aafcf76f5082a2d8acd1",
            "Large multilingual transcription; ~2.85 GiB.",
        ),
        whisper_preset(
            "whisper-large-v3",
            "Whisper large-v3",
            "openai/whisper-large-v3",
            "06f233fe06e710322aca913c1bc4249a0d71fce1",
            "a8e94b85976e5864ba3e9525c7e6c83b2a1eca42d4b797a0c7c24d778e40fd95",
            "ad0e8d1e46f4d01f7861a21509e5d0f977d6cc1f367a370603c92541d819807b",
            "e2aa043ef015641d363d8288e7c241c85e36a5c761fb303598e0710233344387",
            "2df2990a395e35e8dfbc7511e08c12d56018d8d04691e0133e5d63b21e154dc6",
            "3c51f66c4c21f9e126970078f11ae77a78c74aee8df606ee9daba86e467108e0",
            "Most accurate Whisper multilingual transcription; ~2.88 GiB.",
        ),
        preset(
            "parakeet-tdt-0.6b-v2",
            "Parakeet TDT 0.6B v2",
            ProviderKind::Stt,
            PARAKEET_REPO,
            "parakeet-onnx",
            "CC-BY-4.0",
            vec![
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "encoder-model.onnx",
                    "3987bcd28175d829d12888a996a84e8f62a0e374d9ffd640662c1515adc679d3",
                ),
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "encoder-model.onnx.data",
                    "4dab7362d4874d85965045b1e41b2d61dd2cc0fb25671a7f6b3dc47bf120cc41",
                ),
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "decoder_joint-model.onnx",
                    "cbb52a07bd70ab5b67f8439d4b3cd8704b18467b4430bcacb5adabe154b8d191",
                ),
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "nemo128.onnx",
                    "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
                ),
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "config.json",
                    "7bca5613d27a6afbd685bc7fed04a216e75370c5e62db1d14dbd97bbdc8b29cd",
                ),
                file(
                    PARAKEET_REPO,
                    PARAKEET_REVISION,
                    "vocab.txt",
                    "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
                ),
            ],
            "English Parakeet TDT ONNX model; ~2.31 GiB.",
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

/// Build the verified manifest for a curated preset. No network request is
/// needed because every URL and SHA-256 is pinned in the preset table.
pub fn resolve_preset_manifest(
    preset: &ModelPreset,
    endpoint: Option<&str>,
) -> Result<ModelManifest, AiError> {
    let base = endpoint.unwrap_or(HUGGINGFACE_BASE).trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err(AiError::Config(
            "HuggingFace endpoint must start with http:// or https://".to_string(),
        ));
    }
    let files = preset
        .files
        .iter()
        .map(|file| ModelFile {
            path: file.path.clone(),
            url: format!(
            "{base}/{}/resolve/{}/{}",
            file.repo, file.revision, file.path
        ),
            sha256: file.sha256.clone(),
        })
        .collect();
    let manifest = ModelManifest {
        schema: MODEL_SCHEMA.to_string(),
        name: preset.id.clone(),
        kind: preset.kind,
        license: preset.license.clone(),
        runtime: Some(preset.runtime.clone()),
        files,
    };
    manifest.validate()?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::{curated_presets, find_preset, resolve_preset_manifest};
    use crate::ProviderKind;

    #[test]
    fn presets_have_unique_ids_valid_repositories_and_supported_runtimes() {
        let presets = curated_presets();
        assert!(presets.len() >= 8);
        let mut ids = std::collections::BTreeSet::new();
        for preset in &presets {
            assert!(ids.insert(preset.id.clone()), "duplicate preset id {}", preset.id);
            assert!(preset.repo.contains('/'));
            assert!(!preset.files.is_empty());
            assert!(
                matches!(
                    preset.runtime.as_str(),
                    "kokoro-onnx" | "kitten-onnx" | "whisper-candle" | "parakeet-onnx"
                ),
                "unexpected runtime {}",
                preset.runtime
            );
            for file in &preset.files {
                assert!(file.sha256.len() == 64);
                assert!(file.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()));
                assert!(file.revision.len() == 40);
                assert!(file.revision.bytes().all(|byte| byte.is_ascii_hexdigit()));
                assert!(!file.path.contains(".."));
            }
            let manifest = resolve_preset_manifest(preset, None).unwrap();
            assert_eq!(manifest.name, preset.id);
            assert_eq!(manifest.runtime.as_deref(), Some(preset.runtime.as_str()));
            assert_eq!(manifest.files.len(), preset.files.len());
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
        assert_eq!(kokoro.runtime, "kokoro-onnx");
        let error = find_preset("missing-model").unwrap_err();
        assert_eq!(error.code(), "not_found");
    }

    #[test]
    fn pinned_manifest_urls_use_each_file_repository_and_endpoint_override() {
        let kokoro = find_preset("kokoro-82m").unwrap();
        let manifest =
            resolve_preset_manifest(&kokoro, Some("http://127.0.0.1:8080/")).unwrap();
        assert_eq!(manifest.runtime.as_deref(), Some("kokoro-onnx"));
        assert_eq!(manifest.files.len(), 3);
        assert_eq!(
            manifest.files[0].url,
            "http://127.0.0.1:8080/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model.onnx"
        );
        assert_eq!(
            manifest.files[2].url,
            "http://127.0.0.1:8080/hexgrad/Kokoro-82M/resolve/f3ff3571791e39611d31c381e3a41a3af07b4987/config.json"
        );
        let kitten = find_preset("kitten-tts-nano-0.8").unwrap();
        assert_eq!(kitten.repo, "KittenML/kitten-tts-nano-0.8-fp32");
        let error = resolve_preset_manifest(&kokoro, Some("ftp://example.invalid")).unwrap_err();
        assert_eq!(error.code(), "invalid_config");
    }
}