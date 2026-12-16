use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::AiError;

pub const AI_CONFIG_SCHEMA: &str = "ninocut.ai/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Tts,
    Stt,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub kind: ProviderKind,
    pub model: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// Local command bridge: program and args with {text}/{input}/{output} placeholders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Set to `bundled` to run an installed model with the bundled local
    /// pure-Rust inference runtime instead of HTTP or a command bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
}

fn default_timeout_ms() -> u64 {
    60_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    pub schema: String,
    #[serde(default)]
    pub providers: Vec<Provider>,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            schema: AI_CONFIG_SCHEMA.to_string(),
            providers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderSummary {
    pub id: String,
    pub kind: ProviderKind,
    pub model: String,
    pub endpoint: String,
    pub mode: &'static str,
    pub language: Option<String>,
    pub voice: Option<String>,
    pub has_api_key: bool,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Provider")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("model", &self.model)
            .field("endpoint", &self.endpoint)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("language", &self.language)
            .field("voice", &self.voice)
            .field("timeout_ms", &self.timeout_ms)
            .field("command", &self.command)
            .field("runtime", &self.runtime)
            .finish()
    }
}

impl Provider {
    #[must_use]
    pub fn summary(&self) -> ProviderSummary {
        ProviderSummary {
            id: self.id.clone(),
            kind: self.kind,
            model: self.model.clone(),
            endpoint: self.endpoint.clone(),
            mode: if self.runtime.as_deref() == Some("bundled") {
                "bundled"
            } else if self.command.is_empty() {
                "http"
            } else {
                "command"
            },
            language: self.language.clone(),
            voice: self.voice.clone(),
            has_api_key: self.api_key.as_ref().is_some_and(|key| !key.is_empty()),
        }
    }

    pub fn validate(&self) -> Result<(), AiError> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(AiError::Config(format!(
                "provider id '{}' must be 1-64 characters of A-Z, a-z, 0-9, dot, underscore, hyphen",
                self.id
            )));
        }
        if self.model.trim().is_empty() {
            return Err(AiError::Config(format!(
                "provider '{}' has an empty model",
                self.id
            )));
        }
        if let Some(runtime) = self.runtime.as_deref() {
            if runtime != "bundled" {
                return Err(AiError::Config(format!(
                    "provider '{}' has unknown runtime '{runtime}'; expected 'bundled'",
                    self.id
                )));
            }
            if !self.command.is_empty() {
                return Err(AiError::Config(format!(
                    "provider '{}' bundled runtime must not also define a command",
                    self.id
                )));
            }
            if self
                .api_key
                .as_deref()
                .is_some_and(|key| !key.is_empty())
            {
                return Err(AiError::Config(format!(
                    "provider '{}' bundled runtime must not carry an api_key",
                    self.id
                )));
            }
            if self.timeout_ms == 0 || self.timeout_ms > 600_000 {
                return Err(AiError::Config(format!(
                    "provider '{}' timeout_ms must be 1..=600000",
                    self.id
                )));
            }
            return Ok(());
        }
        if !self.command.is_empty() {
            if self.command[0].trim().is_empty() {
                return Err(AiError::Config(format!(
                    "provider '{}' command program must not be empty",
                    self.id
                )));
            }
            if self
                .api_key
                .as_deref()
                .is_some_and(|key| !key.is_empty())
            {
                return Err(AiError::Config(format!(
                    "provider '{}' command mode must not carry an api_key",
                    self.id
                )));
            }
            return Ok(());
        }
        if !(self.endpoint.starts_with("http://") || self.endpoint.starts_with("https://")) {
            return Err(AiError::Config(format!(
                "provider '{}' endpoint must start with http:// or https://",
                self.id
            )));
        }
        if self.endpoint.chars().any(char::is_whitespace) {
            return Err(AiError::Config(format!(
                "provider '{}' endpoint must not contain whitespace",
                self.id
            )));
        }
        if self
            .api_key
            .as_deref()
            .is_some_and(|key| !key.is_empty())
            && self.endpoint.starts_with("http://")
        {
            let authority = self
                .endpoint
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or_default();
            let host = authority
                .strip_prefix('[')
                .and_then(|value| value.split(']').next())
                .unwrap_or_else(|| authority.split(':').next().unwrap_or_default());
            if !matches!(host, "localhost" | "127.0.0.1" | "::1") {
                return Err(AiError::Config(format!(
                    "provider '{}' must use https when sending a bearer key to a non-loopback host",
                    self.id
                )));
            }
        }
        if self.timeout_ms == 0 || self.timeout_ms > 600_000 {
            return Err(AiError::Config(format!(
                "provider '{}' timeout_ms must be 1..=600000",
                self.id
            )));
        }
        Ok(())
    }
}

impl AiConfig {
    pub fn validate(&self) -> Result<(), AiError> {
        if self.schema != AI_CONFIG_SCHEMA {
            return Err(AiError::Config(format!(
                "unsupported schema '{}'; expected '{AI_CONFIG_SCHEMA}'",
                self.schema
            )));
        }
        let mut ids = std::collections::BTreeSet::new();
        for provider in &self.providers {
            provider.validate()?;
            if !ids.insert(provider.id.clone()) {
                return Err(AiError::Config(format!(
                    "duplicate provider id '{}'",
                    provider.id
                )));
            }
        }
        Ok(())
    }

    pub fn provider(&self, id: &str, kind: ProviderKind) -> Result<&Provider, AiError> {
        let provider = self
            .providers
            .iter()
            .find(|provider| provider.id == id)
            .ok_or_else(|| AiError::NotFound(format!("'{id}' is not configured")))?;
        if provider.kind != kind {
            return Err(AiError::Config(format!(
                "provider '{id}' is {:?}, not {:?}",
                provider.kind, kind
            )));
        }
        Ok(provider)
    }
}

#[must_use]
pub fn default_config_path() -> PathBuf {
    std::env::var_os("NINOCUT_AI_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| ninocut_core::default_install_root().join("ai-providers.json"))
}

pub fn load_config(path: &Path) -> Result<AiConfig, AiError> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| AiError::Io(format!("read {}: {error}", path.display())))?;
    let config: AiConfig = serde_json::from_str(&raw)
        .map_err(|error| AiError::Config(format!("parse {}: {error}", path.display())))?;
    config.validate()?;
    Ok(config)
}

pub fn save_config(path: &Path, config: &AiConfig) -> Result<(), AiError> {
    config.validate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| AiError::Io(format!("create {}: {error}", parent.display())))?;
    }
    let raw = serde_json::to_string_pretty(config)
        .map_err(|error| AiError::Config(error.to_string()))?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let temporary = path.with_extension(format!("json.{unique}.tmp"));
    std::fs::write(&temporary, raw)
        .map_err(|error| AiError::Io(format!("write {}: {error}", temporary.display())))?;
    std::fs::rename(&temporary, path)
        .map_err(|error| AiError::Io(format!("rename {}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::{AiConfig, Provider, ProviderKind};

    fn provider(id: &str, kind: ProviderKind) -> Provider {
        Provider {
            id: id.to_string(),
            kind,
            model: "test-model".to_string(),
            endpoint: "http://127.0.0.1:8080/infer".to_string(),
            api_key: Some("secret".to_string()),
            language: Some("en".to_string()),
            voice: None,
            timeout_ms: 1000,
            command: Vec::new(),
            runtime: None,
        }
    }

    #[test]
    fn config_validates_ids_kinds_and_redacts_keys() {
        let config = AiConfig {
            schema: "ninocut.ai/v1".to_string(),
            providers: vec![
                provider("tts-a", ProviderKind::Tts),
                provider("stt-a", ProviderKind::Stt),
            ],
        };
        config.validate().unwrap();
        assert!(config.provider("tts-a", ProviderKind::Tts).is_ok());
        assert!(config.provider("tts-a", ProviderKind::Stt).is_err());
        let summary = config.provider("tts-a", ProviderKind::Tts).unwrap().summary();
        assert!(summary.has_api_key);
        let json = serde_json::to_string(&summary).unwrap();
        assert!(!json.contains("secret"));
        let debug = format!("{:?}", config.provider("tts-a", ProviderKind::Tts).unwrap());
        assert!(debug.contains("redacted"));
        assert!(!debug.contains("secret"));
    }

    #[test]
    fn duplicate_or_bad_providers_are_rejected() {
        let duplicate = AiConfig {
            schema: "ninocut.ai/v1".to_string(),
            providers: vec![
                provider("same", ProviderKind::Tts),
                provider("same", ProviderKind::Stt),
            ],
        };
        assert!(duplicate.validate().is_err());

        let mut bad = provider("bad", ProviderKind::Tts);
        bad.endpoint = "ftp://example.com".to_string();
        assert!(bad.validate().is_err());
        bad.endpoint = "http://example.com".to_string();
        bad.timeout_ms = 0;
        assert!(bad.validate().is_err());
        bad.timeout_ms = 1000;
        assert!(bad.validate().is_err(), "bearer key over plaintext remote HTTP must fail");
        bad.endpoint = "https://example.com/infer".to_string();
        assert!(bad.validate().is_ok());
        bad.endpoint = "http://127.0.0.1:8080/infer".to_string();
        assert!(bad.validate().is_ok());
        let mut local = provider("cmd", ProviderKind::Tts);
        local.command = vec!["echo".to_string()];
        local.endpoint = String::new();
        local.api_key = None;
        assert!(local.validate().is_ok());
        local.api_key = Some("secret".to_string());
        assert!(local.validate().is_err());
        let mut bundled = provider("local", ProviderKind::Tts);
        bundled.endpoint = String::new();
        bundled.api_key = None;
        bundled.runtime = Some("bundled".to_string());
        assert_eq!(bundled.summary().mode, "bundled");
        assert!(bundled.validate().is_ok());
        bundled.api_key = Some("secret".to_string());
        assert!(bundled.validate().is_err());
        bundled.api_key = None;
        bundled.runtime = Some("magic".to_string());
        assert!(bundled.validate().is_err());
        bundled.runtime = Some("bundled".to_string());
        bundled.command = vec!["echo".to_string()];
        assert!(bundled.validate().is_err());
    }
}
