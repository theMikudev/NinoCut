//! Validation of root `marketplace.json` metadata (`ninocut.plugin/v2`).

use serde::Deserialize;

use crate::error::BuildError;

pub const PLUGIN_SCHEMA: &str = "ninocut.plugin/v2";
pub const MAX_PARAMS: usize = 64;
const MAX_ID_BYTES: usize = 128;

/// Validated plugin and effect metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectMetadata {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub effect_name: String,
    pub effect_description: String,
    pub params: Vec<EffectParam>,
}

/// One declared effect parameter in declaration order.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectParam {
    pub name: String,
    pub default: f32,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub description: String,
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    schema: String,
    id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    license: String,
    effect: RawEffect,
}

#[derive(Debug, Deserialize)]
struct RawEffect {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<RawParam>,
}

#[derive(Debug, Deserialize)]
struct RawParam {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    default: f64,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    description: String,
}

fn metadata_error(message: impl Into<String>) -> BuildError {
    BuildError::at(
        "invalid_metadata",
        "marketplace.json",
        None,
        None,
        message,
    )
}

/// Parses and validates `marketplace.json`.
pub fn parse_metadata(source: &str) -> Result<EffectMetadata, BuildError> {
    let raw: RawManifest = serde_json::from_str(source).map_err(|error| {
        BuildError::at(
            "invalid_metadata",
            "marketplace.json",
            Some(error.line()),
            Some(error.column()),
            format!("invalid marketplace.json: {error}"),
        )
    })?;
    validate_metadata(raw)
}

fn validate_metadata(raw: RawManifest) -> Result<EffectMetadata, BuildError> {
    if raw.schema != PLUGIN_SCHEMA {
        return Err(metadata_error(format!(
            "unsupported schema `{}`; expected `{PLUGIN_SCHEMA}`",
            raw.schema
        )));
    }
    validate_plugin_id(&raw.id)?;
    if raw.name.trim().is_empty() {
        return Err(metadata_error("plugin `name` must not be empty"));
    }
    if raw.kind != "effect" {
        return Err(metadata_error(format!(
            "`type` must be `effect`, found `{}`",
            raw.kind
        )));
    }
    if raw.effect.name.trim().is_empty() {
        return Err(metadata_error("effect `name` must not be empty"));
    }
    if raw.effect.params.len() > MAX_PARAMS {
        return Err(metadata_error(format!(
            "effect declares {} parameters; at most {MAX_PARAMS} are allowed",
            raw.effect.params.len()
        )));
    }

    let mut params: Vec<EffectParam> = Vec::with_capacity(raw.effect.params.len());
    for (index, raw_param) in raw.effect.params.into_iter().enumerate() {
        let label = format!("effect.params[{index}]");
        validate_param_name(&raw_param.name).map_err(|reason| {
            metadata_error(format!(
                "{label}.name `{}` is invalid: {reason}",
                raw_param.name
            ))
        })?;
        if params.iter().any(|existing| existing.name == raw_param.name) {
            return Err(metadata_error(format!(
                "{label} duplicates parameter name `{}`",
                raw_param.name
            )));
        }
        if raw_param.kind != "float" {
            return Err(metadata_error(format!(
                "{label}.type must be `float`, found `{}`",
                raw_param.kind
            )));
        }
        let default = finite_f32(raw_param.default, &format!("{label}.default"))?;
        let min = match raw_param.min {
            Some(value) => Some(finite_f32(value, &format!("{label}.min"))?),
            None => None,
        };
        let max = match raw_param.max {
            Some(value) => Some(finite_f32(value, &format!("{label}.max"))?),
            None => None,
        };
        if let (Some(min), Some(max)) = (min, max) {
            if min > max {
                return Err(metadata_error(format!(
                    "{label}.min ({min}) must not exceed {label}.max ({max})"
                )));
            }
        }
        if let Some(min) = min {
            if default < min {
                return Err(metadata_error(format!(
                    "{label}.default ({default}) is below {label}.min ({min})"
                )));
            }
        }
        if let Some(max) = max {
            if default > max {
                return Err(metadata_error(format!(
                    "{label}.default ({default}) is above {label}.max ({max})"
                )));
            }
        }
        params.push(EffectParam {
            name: raw_param.name,
            default,
            min,
            max,
            description: raw_param.description,
        });
    }

    Ok(EffectMetadata {
        id: raw.id,
        name: raw.name,
        description: raw.description,
        author: raw.author,
        license: raw.license,
        effect_name: raw.effect.name,
        effect_description: raw.effect.description,
        params,
    })
}

fn finite_f32(value: f64, label: &str) -> Result<f32, BuildError> {
    if !value.is_finite() {
        return Err(metadata_error(format!("{label} must be finite")));
    }
    let converted = value as f32;
    if !converted.is_finite() {
        return Err(metadata_error(format!(
            "{label} ({value}) is outside the finite f32 range"
        )));
    }
    Ok(converted)
}

fn validate_plugin_id(value: &str) -> Result<(), BuildError> {
    if value.is_empty() {
        return Err(metadata_error("plugin `id` must not be empty"));
    }
    if value.len() > MAX_ID_BYTES {
        return Err(metadata_error(format!(
            "plugin `id` is longer than {MAX_ID_BYTES} bytes"
        )));
    }
    if value.contains("..") {
        return Err(metadata_error("plugin `id` must not contain `..`"));
    }
    if !value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._:-".contains(character))
    {
        return Err(metadata_error(
            "plugin `id` may only contain ASCII letters, digits, `.`, `_`, `:`, and `-`",
        ));
    }
    Ok(())
}

fn validate_param_name(value: &str) -> Result<(), &'static str> {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err("name must not be empty");
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err("name must match [A-Za-z_][A-Za-z0-9_]*");
    }
    if !chars.all(|character| character.is_ascii_alphanumeric() || character == '_') {
        return Err("name must match [A-Za-z_][A-Za-z0-9_]*");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_metadata;

    const VALID: &str = r#"{
        "schema": "ninocut.plugin/v2",
        "id": "com.example.brightness",
        "name": "Brightness",
        "type": "effect",
        "description": "Adjusts pixel brightness and contrast.",
        "author": "Example",
        "license": "MIT",
        "effect": {
            "name": "Brightness",
            "description": "Adjusts normalized RGB channels.",
            "params": [
                {
                    "name": "brightness",
                    "type": "float",
                    "default": 0.0,
                    "min": -1.0,
                    "max": 1.0,
                    "description": "Additive brightness offset."
                }
            ]
        }
    }"#;

    #[test]
    fn accepts_valid_metadata_and_optional_fields() {
        let metadata = parse_metadata(VALID).unwrap();
        assert_eq!(metadata.id, "com.example.brightness");
        assert_eq!(metadata.effect_name, "Brightness");
        assert_eq!(metadata.params.len(), 1);
        assert_eq!(metadata.params[0].name, "brightness");
        assert_eq!(metadata.params[0].default, 0.0);
        assert_eq!(metadata.params[0].min, Some(-1.0));
        assert_eq!(metadata.params[0].max, Some(1.0));

        let minimal = r#"{
            "schema": "ninocut.plugin/v2",
            "id": "com.example.minimal",
            "name": "Minimal",
            "type": "effect",
            "effect": { "name": "Minimal" }
        }"#;
        let metadata = parse_metadata(minimal).unwrap();
        assert_eq!(metadata.description, "");
        assert_eq!(metadata.author, "");
        assert_eq!(metadata.license, "");
        assert_eq!(metadata.effect_description, "");
        assert!(metadata.params.is_empty());
    }

    #[test]
    fn rejects_schema_type_and_name_errors() {
        let wrong_schema = VALID.replace("ninocut.plugin/v2", "ninocut.plugin/v1");
        assert_eq!(parse_metadata(&wrong_schema).unwrap_err().code, "invalid_metadata");
        assert!(parse_metadata(&wrong_schema).unwrap_err().message.contains("schema"));

        let wrong_type = VALID.replace(r#""type": "effect""#, r#""type": "renderer""#);
        assert!(parse_metadata(&wrong_type).unwrap_err().message.contains("effect"));

        let empty_name = VALID.replace(r#""name": "Brightness","#, r#""name": "  ","#);
        assert!(parse_metadata(&empty_name).unwrap_err().message.contains("name"));

        let empty_effect = VALID.replace(r#""effect": {
            "name": "Brightness","#, r#""effect": {
            "name": " ","#);
        assert!(parse_metadata(&empty_effect).unwrap_err().message.contains("effect"));
    }

    #[test]
    fn rejects_invalid_plugin_ids() {
        let long = "a".repeat(129);
        for bad in ["", "../escape", "with space", "a/b", long.as_str()] {
            let source = VALID.replace("com.example.brightness", bad);
            let error = parse_metadata(&source).unwrap_err();
            assert!(error.message.contains("id"), "unexpected error: {}", error.message);
        }
    }

    #[test]
    fn rejects_invalid_params() {
        let bad_name = VALID.replace(r#""name": "brightness","#, r#""name": "1brightness","#);
        assert!(parse_metadata(&bad_name).unwrap_err().message.contains("name"));

        let bad_type = VALID.replace(r#""type": "float","#, r#""type": "int","#);
        assert!(parse_metadata(&bad_type).unwrap_err().message.contains("float"));

        let bad_bounds = VALID.replace(r#""min": -1.0,"#, r#""min": 2.0,"#);
        assert!(parse_metadata(&bad_bounds).unwrap_err().message.contains("min"));

        let outside = VALID.replace(r#""max": 1.0,"#, r#""max": 0.5,"#).replace(r#""default": 0.0,"#, r#""default": 0.9,"#);
        assert!(parse_metadata(&outside).unwrap_err().message.contains("default"));

        let duplicate = VALID.replace(
            r#""description": "Additive brightness offset."
                }"#,
            r#""description": "Second."
                },
                { "name": "brightness", "type": "float", "default": 0.0 }"#,
        );
        assert!(parse_metadata(&duplicate).unwrap_err().message.contains("duplicates"));
    }

    #[test]
    fn rejects_too_many_params_and_bad_json() {
        let mut params = String::new();
        for index in 0..65 {
            if index > 0 {
                params.push(',');
            }
            params.push_str(&format!(r#"{{"name":"p{index}","type":"float","default":0.0}}"#));
        }
        let source = format!(
            r#"{{"schema":"ninocut.plugin/v2","id":"com.example.many","name":"Many","type":"effect","effect":{{"name":"Many","params":[{params}]}}}}"#
        );
        assert!(parse_metadata(&source).unwrap_err().message.contains("64"));

        let error = parse_metadata(r#"{
  "schema": "ninocut.plugin/v2",
  oops
}"#).unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert_eq!(error.file.as_deref(), Some("marketplace.json"));
        assert!(error.line.is_some());
        assert!(error.column.is_some());
    }

    #[test]
    fn rejects_non_finite_numbers() {
        let huge = VALID.replace(r#""default": 0.0,"#, r#""default": 1e400,"#);
        assert!(parse_metadata(&huge).is_err());
        let huge_range = VALID.replace(r#""max": 1.0,"#, r#""max": 1e300,"#);
        let error = parse_metadata(&huge_range).unwrap_err();
        assert!(error.message.contains("f32") || error.message.contains("invalid marketplace.json"));
    }
}
