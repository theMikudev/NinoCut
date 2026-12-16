use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{AiError, ProviderKind};

pub const MODEL_SCHEMA: &str = "ninocut.model/v1";
const MAX_MODEL_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    pub path: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub schema: String,
    pub name: String,
    pub kind: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Bundled runtime engine identifier for local inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    pub files: Vec<ModelFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledModel {
    pub name: String,
    pub kind: ProviderKind,
    /// Bundled runtime engine declared by the model manifest.
    pub runtime: Option<String>,
    pub dir: String,
    pub files: usize,
    pub license: Option<String>,
}

impl ModelManifest {
    pub fn validate(&self) -> Result<(), AiError> {
        if self.schema != MODEL_SCHEMA {
            return Err(AiError::Config(format!(
                "unsupported model schema '{}'; expected '{MODEL_SCHEMA}'",
                self.schema
            )));
        }
        let reserved = matches!(
            self.name.to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL"
        ) || {
            let upper = self.name.to_ascii_uppercase();
            (upper.starts_with("COM") || upper.starts_with("LPT"))
                && upper.len() == 4
                && upper.as_bytes()[3].is_ascii_digit()
        };
        if self.name.is_empty()
            || self.name.len() > 64
            || self.name == "."
            || self.name == ".."
            || self.name.ends_with('.')
            || self.name.ends_with(' ')
            || reserved
            || !self
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(AiError::Config(format!(
                "model name '{}' must be a safe 1-64 character file name",
                self.name
            )));
        }
        if let Some(runtime) = &self.runtime {
            if runtime.is_empty()
                || runtime.len() > 64
                || !runtime
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
            {
                return Err(AiError::Config(format!(
                    "model runtime '{}' must be 1-64 characters of A-Z, a-z, 0-9, dot, underscore, hyphen",
                    runtime
                )));
            }
        }
        if self.files.is_empty() {
            return Err(AiError::Config("model manifest has no files".to_string()));
        }
        let mut paths = std::collections::BTreeSet::new();
        for file in &self.files {
            safe_relative(&file.path)?;
            if !paths.insert(file.path.clone()) {
                return Err(AiError::Config(format!(
                    "duplicate model file path '{}'",
                    file.path
                )));
            }
            if !(file.url.starts_with("http://") || file.url.starts_with("https://")) {
                return Err(AiError::Config(format!(
                    "model file '{}' URL must start with http:// or https://",
                    file.path
                )));
            }
            validate_sha256(&file.sha256)?;
        }
        Ok(())
    }
}

pub(crate) fn safe_relative(value: &str) -> Result<PathBuf, AiError> {
    if value.is_empty() || value.contains('\\') {
        return Err(AiError::Config(format!(
            "model file path '{value}' is not a safe relative path"
        )));
    }
    let path = Path::new(value);
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => safe.push(part),
            _ => {
                return Err(AiError::Config(format!(
                    "model file path '{value}' must contain only normal relative components"
                )));
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err(AiError::Config("model file path is empty".to_string()));
    }
    Ok(safe)
}

pub(crate) fn validate_sha256(value: &str) -> Result<(), AiError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AiError::Config(format!(
            "sha256 '{value}' must be 64 hexadecimal characters"
        )));
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn download_to_file(
    url: &str,
    destination: &Path,
    expected_sha256: &str,
) -> Result<(), AiError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(300))
        .build();
    let response = agent.get(url).call().map_err(|error| match error {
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
        if length > MAX_MODEL_FILE_BYTES {
            return Err(AiError::Http(format!(
                "model file is {length} bytes, above the 4 GiB limit"
            )));
        }
    }
    let mut reader = response
        .into_reader()
        .take(MAX_MODEL_FILE_BYTES + 1);
    let mut file = std::fs::File::create(destination).map_err(|error| {
        AiError::Io(format!("create {}: {error}", destination.display()))
    })?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| AiError::Http(error.to_string()))?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_MODEL_FILE_BYTES {
            return Err(AiError::Http("model file exceeds 4 GiB".to_string()));
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read]).map_err(|error| {
            AiError::Io(format!("write {}: {error}", destination.display()))
        })?;
    }
    file.flush().map_err(|error| {
        AiError::Io(format!("flush {}: {error}", destination.display()))
    })?;
    let digest = hasher.finalize();
    let hex = hex_encode(&digest[..]);
    if !hex.eq_ignore_ascii_case(expected_sha256) {
        return Err(AiError::Protocol(format!(
            "model file '{}' SHA-256 is {hex}, expected {expected_sha256}",
            destination.display()
        )));
    }
    Ok(())
}

/// Install a model manifest into a model root.
///
/// Every file is downloaded, SHA-256 verified, and written into a staging
/// directory before a single rename publishes the model. A failure removes the
/// staging directory and never leaves a partial model.
pub fn install_model(base_dir: &Path, manifest: &ModelManifest) -> Result<InstalledModel, AiError> {
    manifest.validate()?;
    std::fs::create_dir_all(base_dir)
        .map_err(|error| AiError::Io(format!("create {}: {error}", base_dir.display())))?;
    let target = base_dir.join(&manifest.name);
    if target.exists() {
        return Err(AiError::Config(format!(
            "model '{}' is already installed at {}",
            manifest.name,
            target.display()
        )));
    }
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let staging = base_dir.join(format!(
        ".tmp-{}-{}-{unique}",
        manifest.name,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|error| AiError::Io(format!("create {}: {error}", staging.display())))?;

    let result = (|| -> Result<InstalledModel, AiError> {
        for file in &manifest.files {
            let relative = safe_relative(&file.path)?;
            let destination = staging.join(&relative);
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    AiError::Io(format!("create {}: {error}", parent.display()))
                })?;
            }
            download_to_file(&file.url, &destination, &file.sha256)?;
        }
        let manifest_bytes = serde_json::to_vec_pretty(manifest)
            .map_err(|error| AiError::Config(error.to_string()))?;
        std::fs::write(staging.join("model.json"), manifest_bytes).map_err(|error| {
            AiError::Io(format!("write model.json: {error}"))
        })?;
        std::fs::rename(&staging, &target).map_err(|error| {
            AiError::Io(format!("publish {}: {error}", target.display()))
        })?;
        Ok(InstalledModel {
            name: manifest.name.clone(),
            kind: manifest.kind,
            runtime: manifest.runtime.clone(),
            dir: target.display().to_string(),
            files: manifest.files.len(),
            license: manifest.license.clone(),
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// List installed models by reading model.json in each model directory.
pub fn list_models(base_dir: &Path) -> Result<Vec<InstalledModel>, AiError> {
    let entries = match std::fs::read_dir(base_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(AiError::Io(format!(
                "read {}: {error}",
                base_dir.display()
            )));
        }
    };
    let mut models = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| AiError::Io(format!("read model entry: {error}")))?;
        let path = entry.path();
        if !path.is_dir() || path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with('.')) {
            continue;
        }
        let manifest_path = path.join("model.json");
        if !manifest_path.is_file() {
            continue;
        }
        let raw = std::fs::read_to_string(&manifest_path)
            .map_err(|error| AiError::Io(format!("read {}: {error}", manifest_path.display())))?;
        let manifest: ModelManifest = serde_json::from_str(&raw)
            .map_err(|error| AiError::Config(format!("parse {}: {error}", manifest_path.display())))?;
        manifest.validate()?;
        models.push(InstalledModel {
            name: manifest.name,
            kind: manifest.kind,
            runtime: manifest.runtime,
            dir: path.display().to_string(),
            files: manifest.files.len(),
            license: manifest.license,
        });
    }
    models.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(models)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::{install_model, list_models, ModelFile, ModelManifest};
    use crate::ProviderKind;

    fn serve(files: Vec<(String, Vec<u8>)>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for (path, body) in files {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).unwrap();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                let _ = path;
            }
        });
        (format!("http://{address}"), handle)
    }

    fn sha(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        super::hex_encode(&Sha256::digest(bytes)[..])
    }

    #[test]
    fn installs_verifies_and_lists_a_model() {
        let root = std::env::temp_dir().join(format!(
            "ninocut-model-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let weights = b"weights".to_vec();
        let config = b"config".to_vec();
        let (base, handle) = serve(vec![
            ("/weights.bin".to_string(), weights.clone()),
            ("/config.json".to_string(), config.clone()),
        ]);
        let manifest = ModelManifest {
            schema: "ninocut.model/v1".to_string(),
            name: "tiny-model".to_string(),
            kind: ProviderKind::Tts,
            license: Some("test".to_string()),
            runtime: None,
            files: vec![
                ModelFile {
                    path: "weights.bin".to_string(),
                    url: format!("{base}/weights.bin"),
                    sha256: sha(&weights),
                },
                ModelFile {
                    path: "nested/config.json".to_string(),
                    url: format!("{base}/config.json"),
                    sha256: sha(&config),
                },
            ],
        };
        let installed = install_model(&root, &manifest).unwrap();
        assert_eq!(installed.files, 2);
        assert_eq!(std::fs::read(root.join("tiny-model/weights.bin")).unwrap(), weights);
        assert_eq!(std::fs::read(root.join("tiny-model/nested/config.json")).unwrap(), config);
        let listed = list_models(&root).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "tiny-model");
        assert!(install_model(&root, &manifest).is_err());
        handle.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_traversal_and_bad_hashes_without_partial_install() {
        let root = std::env::temp_dir().join(format!(
            "ninocut-model-bad-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut manifest = ModelManifest {
            schema: "ninocut.model/v1".to_string(),
            name: "bad".to_string(),
            kind: ProviderKind::Stt,
            license: None,
            runtime: None,
            files: vec![ModelFile {
                path: "../escape".to_string(),
                url: "http://example.invalid/a".to_string(),
                sha256: "0".repeat(64),
            }],
        };
        assert!(install_model(&root, &manifest).is_err());
        assert!(!root.join("bad").exists());

        manifest.files[0].path = "file.bin".to_string();
        manifest.files[0].url = "http://127.0.0.1:1/file".to_string();
        assert!(install_model(&root, &manifest).is_err());
        assert!(!root.join("bad").exists());

        for name in [".", "..", "CON", "trailing."] {
            let mut invalid = manifest.clone();
            invalid.name = name.to_string();
            assert!(invalid.validate().is_err(), "{name} must be rejected");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
