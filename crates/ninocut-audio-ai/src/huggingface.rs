use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::models::{safe_relative, validate_sha256, MODEL_SCHEMA};
use crate::{AiError, ModelFile, ModelManifest, ProviderKind};

const MAX_API_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct HfModel {
    #[serde(default)]
    siblings: Vec<HfSibling>,
}

#[derive(Debug, Deserialize)]
struct HfSibling {
    rfilename: String,
    #[serde(default)]
    lfs: Option<HfLfs>,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HfLfs {
    #[serde(default)]
    oid: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
}

fn validate_repo(repo: &str) -> Result<(), AiError> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| AiError::Config("HuggingFace repo must be OWNER/NAME".to_string()))?;
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 96
            && !part.contains("..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    if !valid(owner) || !valid(name) || repo.matches('/').count() != 1 {
        return Err(AiError::Config(format!(
            "invalid HuggingFace repo '{repo}'"
        )));
    }
    Ok(())
}

/// Resolve selected files of a HuggingFace model repo into a model manifest.
///
/// The HuggingFace API must expose a SHA-256 (LFS oid or sha256) for every
/// selected file; otherwise the manifest cannot be safely installed and the
/// function returns an error instead of guessing.
pub fn resolve_huggingface_manifest(
    repo: &str,
    files: &[String],
    kind: ProviderKind,
    endpoint: Option<&str>,
) -> Result<ModelManifest, AiError> {
    validate_repo(repo)?;
    if files.is_empty() {
        return Err(AiError::Config(
            "select at least one model file with --file".to_string(),
        ));
    }
    let base = endpoint
        .unwrap_or("https://huggingface.co")
        .trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err(AiError::Config(
            "HuggingFace endpoint must start with http:// or https://".to_string(),
        ));
    }
    let token = std::env::var("HF_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty());
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build();
    let mut request = agent
        .get(&format!("{base}/api/models/{repo}?blobs=true"))
        .set("Accept", "application/json")
        .set("User-Agent", "NinoCut");
    if let Some(token) = token.as_deref() {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let response = request.call().map_err(|error| match error {
        ureq::Error::Status(code, response) => AiError::Http(format!(
            "status {code}: {}",
            response.into_string().unwrap_or_default()
        )),
        ureq::Error::Transport(error) => AiError::Http(error.to_string()),
    })?;
    if let Some(length) = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok())
    {
        if length > MAX_API_BYTES {
            return Err(AiError::Http(
                "HuggingFace API response exceeds 16 MiB".to_string(),
            ));
        }
    }
    let mut raw = Vec::new();
    response
        .into_reader()
        .take(MAX_API_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|error| AiError::Http(error.to_string()))?;
    if raw.len() as u64 > MAX_API_BYTES {
        return Err(AiError::Http(
            "HuggingFace API response exceeds 16 MiB".to_string(),
        ));
    }
    let model: HfModel = serde_json::from_slice(&raw)
        .map_err(|error| AiError::Protocol(format!("HuggingFace model JSON: {error}")))?;
    let available: std::collections::BTreeMap<&str, Option<&str>> = model
        .siblings
        .iter()
        .map(|sibling| {
            let sha = sibling
                .lfs
                .as_ref()
                .and_then(|lfs| lfs.sha256.as_deref().or(lfs.oid.as_deref()))
                .or(sibling.sha256.as_deref());
            (sibling.rfilename.as_str(), sha)
        })
        .collect();

    let mut manifest_files = Vec::with_capacity(files.len());
    for path in files {
        safe_relative(path)?;
        let Some(sha) = available.get(path.as_str()) else {
            return Err(AiError::Config(format!(
                "HuggingFace repo '{repo}' has no file '{path}'"
            )));
        };
        let sha = sha.ok_or_else(|| {
            AiError::Protocol(format!(
                "HuggingFace did not expose a SHA-256 for '{path}'; refusing an unverifiable manifest"
            ))
        })?;
        validate_sha256(sha)?;
        manifest_files.push(ModelFile {
            path: path.clone(),
            url: format!("{base}/{repo}/resolve/main/{path}"),
            sha256: sha.to_string(),
        });
    }
    let name = repo
        .rsplit('/')
        .next()
        .ok_or_else(|| AiError::Config("HuggingFace repo has no name".to_string()))?
        .to_string();
    let manifest = ModelManifest {
        schema: MODEL_SCHEMA.to_string(),
        name,
        kind,
        license: None,
        runtime: None,
        files: manifest_files,
    };
    manifest.validate()?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::resolve_huggingface_manifest;
    use crate::ProviderKind;

    fn serve(body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]);
            assert!(
                request.contains("?blobs=true"),
                "resolver must request HuggingFace blob metadata: {request}"
            );
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        });
        (format!("http://{address}"), handle)
    }

    fn sha() -> String {
        "a".repeat(64)
    }

    #[test]
    fn resolves_selected_files_with_lfs_hashes() {
        let body = serde_json::json!({
            "siblings": [
                {"rfilename": "config.json", "lfs": {"oid": sha()}},
                {"rfilename": "weights.bin", "lfs": {"oid": sha()}},
                {"rfilename": "README.md"}
            ]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let manifest = resolve_huggingface_manifest(
            "acme/tiny-tts",
            &[
                "weights.bin".to_string(),
                "config.json".to_string(),
            ],
            ProviderKind::Tts,
            Some(&endpoint),
        )
        .unwrap();
        assert_eq!(manifest.name, "tiny-tts");
        assert_eq!(manifest.files.len(), 2);
        assert_eq!(manifest.files[0].path, "weights.bin");
        assert!(manifest.files[0]
            .url
            .ends_with("acme/tiny-tts/resolve/main/weights.bin"));
        assert_eq!(manifest.files[0].sha256, sha());
        handle.join().unwrap();
    }

    #[test]
    fn resolves_live_api_lfs_sha256_shape() {
        let body = serde_json::json!({
            "siblings": [
                {
                    "rfilename": "model.safetensors",
                    "lfs": { "sha256": sha(), "size": 1234 }
                },
                { "rfilename": "config.json", "blobId": "0123456789abcdef0123456789abcdef01234567" }
            ]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let manifest = resolve_huggingface_manifest(
            "openai/whisper-tiny",
            &["model.safetensors".to_string()],
            ProviderKind::Stt,
            Some(&endpoint),
        )
        .unwrap();
        assert_eq!(manifest.kind, ProviderKind::Stt);
        assert_eq!(manifest.files[0].sha256, sha());
        handle.join().unwrap();
    }

    #[test]
    fn refuses_files_without_hashes_or_bad_repos() {
        let body = serde_json::json!({
            "siblings": [{"rfilename": "README.md"}]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let error = resolve_huggingface_manifest(
            "acme/tiny-tts",
            &["README.md".to_string()],
            ProviderKind::Tts,
            Some(&endpoint),
        )
        .unwrap_err();
        assert_eq!(error.code(), "protocol");
        handle.join().unwrap();
        assert!(resolve_huggingface_manifest(
            "../escape",
            &["README.md".to_string()],
            ProviderKind::Tts,
            None
        )
        .is_err());
    }
}
