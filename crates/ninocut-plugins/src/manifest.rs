//! Effect-only plugin metadata (`ninocut.plugin/v2`) and parameter encoding.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use ninocut_core::NodeId;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{PluginError, PluginResult};

/// Schema identifier for effect-only plugin metadata.
pub const PLUGIN_SCHEMA: &str = "ninocut.plugin/v2";
/// The only supported plugin type.
pub const PLUGIN_TYPE_EFFECT: &str = "effect";
/// The only supported effect parameter type.
pub const EFFECT_PARAM_TYPE_FLOAT: &str = "float";
/// Maximum number of declared effect parameters.
pub const MAX_EFFECT_PARAMS: usize = 64;
/// Maximum accepted metadata document size.
pub const MAX_METADATA_BYTES: u64 = 256 * 1024;
/// Fixed WebAssembly entrypoint file name inside an installed plugin.
pub const PLUGIN_WASM_FILE: &str = "plugin.wasm";

/// Repository-root `marketplace.json` metadata for one effect plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    #[serde(default)]
    pub schema: String,
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub plugin_type: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    pub effect: EffectMetadata,
}

/// The single effect provided by a plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EffectMetadata {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<EffectParam>,
}

/// One declared float parameter in declaration order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EffectParam {
    pub name: String,
    #[serde(rename = "type")]
    pub param_type: String,
    pub default: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    #[serde(default)]
    pub description: String,
}

impl PluginManifest {
    /// Loads and validates metadata from disk with a size cap.
    pub fn from_path(path: &Path) -> PluginResult<Self> {
        let metadata = fs::metadata(path)?;
        if metadata.len() > MAX_METADATA_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin metadata is {} bytes, above the {MAX_METADATA_BYTES} byte limit",
                metadata.len()
            )));
        }
        let raw = fs::read_to_string(path)?;
        Self::from_json(&raw)
    }

    /// Parses and validates metadata JSON.
    pub fn from_json(raw: &str) -> PluginResult<Self> {
        if raw.len() as u64 > MAX_METADATA_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin metadata is {} bytes, above the {MAX_METADATA_BYTES} byte limit",
                raw.len()
            )));
        }
        let manifest: Self = serde_json::from_str(raw)
            .map_err(|error| PluginError::invalid(format!("invalid plugin metadata JSON: {error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates every field against the `ninocut.plugin/v2` contract.
    pub fn validate(&self) -> PluginResult<()> {
        if self.schema != PLUGIN_SCHEMA {
            return Err(PluginError::invalid(format!(
                "unsupported plugin metadata schema `{}`, expected `{PLUGIN_SCHEMA}`",
                self.schema
            )));
        }
        NodeId::new(&self.id).map_err(|error| {
            PluginError::invalid(format!("invalid plugin id `{}`: {error}", self.id))
        })?;
        if self.name.trim().is_empty() {
            return Err(PluginError::invalid("plugin name must not be empty"));
        }
        if self.plugin_type != PLUGIN_TYPE_EFFECT {
            return Err(PluginError::invalid(format!(
                "unsupported plugin type `{}`; plugins must be of type `{PLUGIN_TYPE_EFFECT}`",
                self.plugin_type
            )));
        }
        if self.effect.name.trim().is_empty() {
            return Err(PluginError::invalid("effect name must not be empty"));
        }
        if self.effect.params.len() > MAX_EFFECT_PARAMS {
            return Err(PluginError::invalid(format!(
                "effect declares {} parameters; the maximum is {MAX_EFFECT_PARAMS}",
                self.effect.params.len()
            )));
        }
        let mut names = BTreeSet::new();
        for param in &self.effect.params {
            validate_param_name(&param.name)?;
            if !names.insert(param.name.as_str()) {
                return Err(PluginError::invalid(format!(
                    "duplicate effect parameter `{}`",
                    param.name
                )));
            }
            if param.param_type != EFFECT_PARAM_TYPE_FLOAT {
                return Err(PluginError::invalid(format!(
                    "effect parameter `{}` has unsupported type `{}`; only `{EFFECT_PARAM_TYPE_FLOAT}` is supported",
                    param.name, param.param_type
                )));
            }
            if !param.default.is_finite() {
                return Err(PluginError::invalid(format!(
                    "effect parameter `{}` default must be finite",
                    param.name
                )));
            }
            if let Some(min) = param.min {
                if !min.is_finite() {
                    return Err(PluginError::invalid(format!(
                        "effect parameter `{}` min must be finite",
                        param.name
                    )));
                }
                if param.default < min {
                    return Err(PluginError::invalid(format!(
                        "effect parameter `{}` default {} is below min {min}",
                        param.name, param.default
                    )));
                }
            }
            if let Some(max) = param.max {
                if !max.is_finite() {
                    return Err(PluginError::invalid(format!(
                        "effect parameter `{}` max must be finite",
                        param.name
                    )));
                }
                if param.default > max {
                    return Err(PluginError::invalid(format!(
                        "effect parameter `{}` default {} is above max {max}",
                        param.name, param.default
                    )));
                }
            }
            if let (Some(min), Some(max)) = (param.min, param.max) {
                if min > max {
                    return Err(PluginError::invalid(format!(
                        "effect parameter `{}` has min {min} greater than max {max}",
                        param.name
                    )));
                }
            }
        }
        Ok(())
    }

    /// Packs the declared defaults as little-endian f32 values in declaration
    /// order.
    #[must_use]
    pub fn default_params_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.effect.params.len() * 4);
        for param in &self.effect.params {
            bytes.extend_from_slice(&param.default.to_le_bytes());
        }
        bytes
    }

    /// Parses a JSON object of parameter overrides and packs every declared
    /// parameter as little-endian f32 in declaration order, using defaults for
    /// omitted entries.
    pub fn encode_params_json(&self, raw: &str) -> PluginResult<Vec<u8>> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|error| PluginError::invalid(format!("invalid effect params JSON: {error}")))?;
        let object = value.as_object().ok_or_else(|| {
            PluginError::invalid("effect params JSON must be an object of parameter names to numbers")
        })?;
        for key in object.keys() {
            if !self.effect.params.iter().any(|param| &param.name == key) {
                return Err(PluginError::invalid(format!(
                    "unknown effect parameter `{key}`"
                )));
            }
        }
        let mut bytes = Vec::with_capacity(self.effect.params.len() * 4);
        for param in &self.effect.params {
            let value = match object.get(&param.name) {
                Some(value) => {
                    let number = value.as_f64().ok_or_else(|| {
                        PluginError::invalid(format!(
                            "effect parameter `{}` must be a number",
                            param.name
                        ))
                    })?;
                    if !number.is_finite() {
                        return Err(PluginError::invalid(format!(
                            "effect parameter `{}` must be finite",
                            param.name
                        )));
                    }
                    let converted = number as f32;
                    if !converted.is_finite() {
                        return Err(PluginError::invalid(format!(
                            "effect parameter `{}` is outside the f32 range",
                            param.name
                        )));
                    }
                    converted
                }
                None => param.default,
            };
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        Ok(bytes)
    }
}

/// Validates a parameter identifier against `[A-Za-z_][A-Za-z0-9_]*`.
pub fn validate_param_name(name: &str) -> PluginResult<()> {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return Err(PluginError::invalid(
            "effect parameter name must not be empty",
        ));
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return Err(PluginError::invalid(format!(
            "effect parameter name `{name}` must match [A-Za-z_][A-Za-z0-9_]*"
        )));
    }
    if !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        return Err(PluginError::invalid(format!(
            "effect parameter name `{name}` must match [A-Za-z_][A-Za-z0-9_]*"
        )));
    }
    Ok(())
}

/// Validates the fixed 8-byte WebAssembly magic and version-1 header.
pub fn validate_wasm_header(bytes: &[u8]) -> PluginResult<()> {
    if bytes.len() < 8 {
        return Err(PluginError::invalid(
            "plugin.wasm is too small to contain a WebAssembly header",
        ));
    }
    if &bytes[..4] != b"\0asm" {
        return Err(PluginError::invalid(
            "plugin.wasm does not start with the WebAssembly magic header",
        ));
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 1 {
        return Err(PluginError::invalid(format!(
            "plugin.wasm uses unsupported WebAssembly version {version}; expected version 1"
        )));
    }
    Ok(())
}

/// Computes the lowercase BLAKE3 digest of bytes.
#[must_use]
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Computes the lowercase BLAKE3 digest of a file.
pub fn file_checksum(path: &Path) -> PluginResult<String> {
    let bytes = fs::read(path)?;
    Ok(blake3_hex(&bytes))
}

/// Validates that a version string is valid semantic versioning.
pub fn validate_version(version: &str) -> PluginResult<()> {
    Version::parse(version).map_err(|error| {
        PluginError::invalid(format!("invalid plugin version `{version}`: {error}"))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        validate_wasm_header, EffectMetadata, EffectParam, PluginManifest, PLUGIN_SCHEMA,
    };

    fn float_param(name: &str, default: f32) -> EffectParam {
        EffectParam {
            name: name.to_string(),
            param_type: "float".to_string(),
            default,
            min: Some(-1.0),
            max: Some(1.0),
            description: String::new(),
        }
    }

    fn valid_manifest() -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: "com.example.brightness".to_string(),
            name: "Brightness".to_string(),
            plugin_type: "effect".to_string(),
            description: "Adjusts brightness.".to_string(),
            author: "Example".to_string(),
            license: "MIT".to_string(),
            effect: EffectMetadata {
                name: "Brightness".to_string(),
                description: String::new(),
                params: vec![float_param("brightness", 0.0)],
            },
        }
    }

    #[test]
    fn accepts_and_round_trips_valid_metadata() {
        let manifest = valid_manifest();
        manifest.validate().expect("valid metadata");
        let json = serde_json::to_string(&manifest).expect("serialize metadata");
        let parsed = PluginManifest::from_json(&json).expect("parse metadata");
        assert_eq!(manifest, parsed);
    }

    #[test]
    fn rejects_old_and_non_effect_shapes() {
        let old = r#"{
            "schema": "ninocut.plugin/v1",
            "id": "com.example.blur",
            "name": "Blur",
            "version": "1.0.0",
            "api_version": 1,
            "capabilities": ["effect"],
            "permissions": [],
            "entrypoints": { "wasm": "blur.wasm" }
        }"#;
        assert!(PluginManifest::from_json(old).is_err());

        let raw = serde_json::to_string(&valid_manifest()).expect("json");
        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("value");
        value["type"] = serde_json::json!("renderer");
        assert!(PluginManifest::from_json(&value.to_string()).is_err());

        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("value");
        value["capabilities"] = serde_json::json!(["effect"]);
        assert!(PluginManifest::from_json(&value.to_string()).is_err());
    }

    #[test]
    fn rejects_invalid_ids_names_effects_and_params() {
        let mut manifest = valid_manifest();
        manifest.id = "../escape".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.name = "   ".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.name = String::new();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params = (0..65).map(|index| float_param(&format!("p{index}"), 0.0)).collect();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].name = "1bad".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].param_type = "int".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].default = f32::NAN;
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].min = Some(2.0);
        manifest.effect.params[0].max = Some(1.0);
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params.push(float_param("brightness", 0.5));
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn packs_json_and_default_params_as_little_endian_f32() {
        let mut manifest = valid_manifest();
        manifest.effect.params = vec![
            float_param("brightness", 0.25),
            float_param("contrast", 1.0),
        ];
        let defaults = manifest.default_params_bytes();
        assert_eq!(defaults.len(), 8);
        assert_eq!(
            &defaults[..4],
            &0.25f32.to_le_bytes()
        );
        assert_eq!(&defaults[4..], &1.0f32.to_le_bytes());

        let packed = manifest
            .encode_params_json(r#"{"brightness":0.5}"#)
            .expect("pack params");
        assert_eq!(&packed[..4], &0.5f32.to_le_bytes());
        assert_eq!(&packed[4..], &1.0f32.to_le_bytes());

        assert!(manifest.encode_params_json(r#"{"missing":1}"#).is_err());
        assert!(manifest.encode_params_json(r#"{"brightness":"high"}"#).is_err());
        assert!(manifest.encode_params_json(r#"[1,2]"#).is_err());
        assert!(manifest.encode_params_json(r#"{not json"#).is_err());
    }

    #[test]
    fn validates_wasm_header() {
        assert!(validate_wasm_header(b"\0asm\x01\0\0\0").is_ok());
        assert!(validate_wasm_header(b"fake wasm").is_err());
        assert!(validate_wasm_header(b"\0asm\x02\0\0\0").is_err());
        assert!(validate_wasm_header(b"\0asm").is_err());
    }
}
