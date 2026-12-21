//! Effect-only plugin metadata (`ninocut.plugin/v2` and `ninocut.plugin/v3`) and
//! typed parameter encoding.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use ninocut_core::NodeId;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value};

use crate::{PluginError, PluginResult};

/// Schema identifier for legacy effect-only plugin metadata.
pub const PLUGIN_SCHEMA: &str = "ninocut.plugin/v2";
/// Schema identifier for rich effect plugin metadata (ABI `ninocut.effect/v2`).
pub const PLUGIN_SCHEMA_V3: &str = "ninocut.plugin/v3";
/// The only supported plugin type.
pub const PLUGIN_TYPE_EFFECT: &str = "effect";
/// The only supported legacy effect parameter type.
pub const EFFECT_PARAM_TYPE_FLOAT: &str = "float";
/// Maximum number of declared effect parameters in a v2 manifest.
pub const MAX_EFFECT_PARAMS: usize = 64;
/// Maximum number of declared effect parameters in a v3 manifest.
pub const MAX_EFFECT_PARAMS_V3: usize = 256;
/// Maximum accepted metadata document size (10 GiB; large suite manifests
/// such as the official MainFX suite can exceed the former 256 KiB cap).
pub const MAX_METADATA_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// Fixed WebAssembly entrypoint file name inside an installed plugin.
pub const PLUGIN_WASM_FILE: &str = "plugin.wasm";
/// Maximum number of plugin-shipped skill files.
pub const MAX_SKILLS: usize = 16;
/// Maximum size of one plugin-shipped skill file.
pub const MAX_SKILL_FILE_BYTES: u64 = 256 * 1024;
/// Maximum total size of all plugin-shipped skill files.
pub const MAX_SKILL_TOTAL_BYTES: u64 = 1024 * 1024;
/// Maximum size of a v3 parameter blob.
pub const MAX_PARAM_BLOB_BYTES: usize = 1024 * 1024;
/// Maximum size of a v3 persistent plugin state buffer.
pub const MAX_STATE_BYTES: u32 = 1_048_576;
/// Maximum number of declared extra effect inputs.
pub const MAX_EFFECT_INPUTS: usize = 16;
/// Minimum explicit per-call fuel limit for both manifests and CLI overrides.
pub const MIN_EFFECT_FUEL_LIMIT: u64 = 10_000;
/// Absolute ceiling for explicit per-call fuel limit overrides.
pub const MAX_EFFECT_FUEL_LIMIT: u64 = 16_000_000_000;

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_zero_state_bytes(value: &u32) -> bool {
    *value == 0
}

fn default_output_formats() -> Vec<OutputFormat> {
    vec![OutputFormat::Rgba8]
}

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
    /// Optional safe plugin-relative skill paths (`SKILL.md` or
    /// `skills/<slug>/SKILL.md`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    pub effect: EffectMetadata,
}

/// Media kind handled by an effect plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EffectMedia {
    #[default]
    Image,
    Audio,
}

impl EffectMedia {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
        }
    }

    #[must_use]
    pub const fn is_image(self) -> bool {
        matches!(self, Self::Image)
    }

    #[must_use]
    pub const fn is_audio(self) -> bool {
        matches!(self, Self::Audio)
    }
}

fn is_image_media(media: &EffectMedia) -> bool {
    media.is_image()
}

/// The single effect provided by a plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EffectMetadata {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Media kind for v3 manifests. Omitted/legacy manifests are image effects.
    #[serde(default, skip_serializing_if = "is_image_media")]
    pub media: EffectMedia,
    /// Persistent per-instance state buffer size in bytes (v3 only, default 0).
    #[serde(default, skip_serializing_if = "is_zero_state_bytes")]
    pub state_bytes: u32,
    /// Optional explicit per-call fuel ceiling override (v3 only, default none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_limit: Option<u64>,
    #[serde(default)]
    pub params: Vec<EffectParam>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<InputSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<OutputSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<PresetSpec>,
}

/// One declared parameter in declaration order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EffectParam {
    pub name: String,
    #[serde(rename = "type")]
    pub param_type: String,
    pub default: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub animatable: bool,
}

/// Role of an extra effect input declared in `effect.inputs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputRole {
    Image,
    Matte,
    Map,
    Background,
    PreviousFrame,
    NextFrame,
    Data,
}

impl InputRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Matte => "matte",
            Self::Map => "map",
            Self::Background => "background",
            Self::PreviousFrame => "previous_frame",
            Self::NextFrame => "next_frame",
            Self::Data => "data",
        }
    }

    #[must_use]
    pub const fn is_data(self) -> bool {
        matches!(self, Self::Data)
    }
}

/// One declared extra effect input (implicit input 0 is `source`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InputSpec {
    pub name: String,
    pub role: InputRole,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// Output pixel format declared in `effect.output.formats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Rgba8,
    Rgba32f,
}

impl OutputFormat {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rgba8 => "rgba8",
            Self::Rgba32f => "rgba32f",
        }
    }
}

/// Output dimension policy declared in `effect.output.dimensions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OutputDimensions {
    #[default]
    Same,
    Custom,
}

/// Declared effect output contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    #[serde(default = "default_output_formats")]
    pub formats: Vec<OutputFormat>,
    #[serde(default)]
    pub dimensions: OutputDimensions,
}

/// Declared static parameter preset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PresetSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub params: JsonMap<String, Value>,
}

impl PluginManifest {
    /// True when this manifest uses `ninocut.effect/v2` semantics.
    #[must_use]
    pub fn is_abi_v2(&self) -> bool {
        self.schema == PLUGIN_SCHEMA_V3
    }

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

    /// Validates every field against the v2 or v3 contract.
    pub fn validate(&self) -> PluginResult<()> {
        let v3 = match self.schema.as_str() {
            PLUGIN_SCHEMA => false,
            PLUGIN_SCHEMA_V3 => true,
            other => {
                return Err(PluginError::invalid(format!(
                    "unsupported plugin metadata schema `{other}`, expected `{PLUGIN_SCHEMA}` or `{PLUGIN_SCHEMA_V3}`"
                )));
            }
        };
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
        if !v3 {
            if self.effect.media != EffectMedia::Image {
                return Err(PluginError::invalid(
                    "plugin metadata schema `ninocut.plugin/v2` does not support audio effects",
                ));
            }
            if self.effect.state_bytes != 0 {
                return Err(PluginError::invalid(
                    "plugin metadata schema `ninocut.plugin/v2` does not support `effect.state_bytes`",
                ));
            }
            if self.effect.fuel_limit.is_some() {
                return Err(PluginError::invalid(
                    "plugin metadata schema `ninocut.plugin/v2` does not support `effect.fuel_limit`",
                ));
            }
            if !self.skills.is_empty() {
                return Err(PluginError::invalid(
                    "plugin metadata schema `ninocut.plugin/v2` does not support `skills`",
                ));
            }
            if !self.effect.inputs.is_empty()
                || self.effect.output.is_some()
                || !self.effect.presets.is_empty()
            {
                return Err(PluginError::invalid(
                    "plugin metadata schema `ninocut.plugin/v2` does not support `inputs`, `output`, or `presets`",
                ));
            }
            return self.validate_v2_params();
        }
        if self.effect.state_bytes > MAX_STATE_BYTES {
            return Err(PluginError::invalid(format!(
                "effect.state_bytes ({}) exceeds the maximum of {MAX_STATE_BYTES} bytes (1 MiB)",
                self.effect.state_bytes
            )));
        }
        if let Some(fuel_limit) = self.effect.fuel_limit {
            if !(MIN_EFFECT_FUEL_LIMIT..=MAX_EFFECT_FUEL_LIMIT).contains(&fuel_limit) {
                return Err(PluginError::invalid(format!(
                    "effect.fuel_limit must be in {MIN_EFFECT_FUEL_LIMIT}..={MAX_EFFECT_FUEL_LIMIT}, got {fuel_limit}"
                )));
            }
        }
        self.validate_skills()?;
        if self.effect.params.len() > MAX_EFFECT_PARAMS_V3 {
            return Err(PluginError::invalid(format!(
                "effect declares {} parameters; the maximum is {MAX_EFFECT_PARAMS_V3}",
                self.effect.params.len()
            )));
        }
        let mut names = BTreeSet::new();
        let mut blob_bytes = 0usize;
        for param in &self.effect.params {
            validate_param_name(&param.name)?;
            if !names.insert(param.name.as_str()) {
                return Err(PluginError::invalid(format!(
                    "duplicate effect parameter `{}`",
                    param.name
                )));
            }
            let size = validate_v3_param(param)?;
            blob_bytes = blob_bytes
                .checked_add(size)
                .ok_or_else(|| PluginError::invalid("effect parameter blob size overflow"))?;
        }
        if blob_bytes > MAX_PARAM_BLOB_BYTES {
            return Err(PluginError::invalid(format!(
                "effect parameter blob is {blob_bytes} bytes, above the {MAX_PARAM_BLOB_BYTES} byte limit"
            )));
        }
        if self.effect.media.is_audio() {
            if !self.effect.inputs.is_empty() {
                return Err(PluginError::invalid(
                    "audio effects do not support `effect.inputs`; inputs must be empty",
                ));
            }
            // `effect.output` is ignored for audio manifests.
            self.validate_presets(&names)?;
            return Ok(());
        }
        self.validate_inputs()?;
        self.validate_output()?;
        self.validate_presets(&names)?;
        Ok(())
    }
    fn validate_v2_params(&self) -> PluginResult<()> {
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
            if param.label.is_some()
                || param.group.is_some()
                || param.unit.is_some()
                || param.ui.is_some()
                || !param.options.is_empty()
                || !param.animatable
            {
                return Err(PluginError::invalid(format!(
                    "effect parameter `{}` uses v3-only metadata fields",
                    param.name
                )));
            }
            let default = v2_default_f32(param)?;
            validate_bounds(param, default)?;
        }
        Ok(())
    }

    fn validate_skills(&self) -> PluginResult<()> {
        if self.skills.len() > MAX_SKILLS {
            return Err(PluginError::invalid(format!(
                "plugin declares {} skill files; the maximum is {MAX_SKILLS}",
                self.skills.len()
            )));
        }
        for path in &self.skills {
            validate_skill_path(path)?;
        }
        Ok(())
    }

    fn validate_inputs(&self) -> PluginResult<()> {
        if self.effect.inputs.len() > MAX_EFFECT_INPUTS {
            return Err(PluginError::invalid(format!(
                "effect declares {} inputs; the maximum is {MAX_EFFECT_INPUTS}",
                self.effect.inputs.len()
            )));
        }
        let mut names = BTreeSet::new();
        let mut previous = false;
        let mut next = false;
        for input in &self.effect.inputs {
            validate_param_name(&input.name).map_err(|_| {
                PluginError::invalid(format!(
                    "effect input name `{}` must match [A-Za-z_][A-Za-z0-9_]*",
                    input.name
                ))
            })?;
            if input.name == "source" {
                return Err(PluginError::invalid(
                    "effect input name `source` is reserved for the implicit source input",
                ));
            }
            if !names.insert(input.name.as_str()) {
                return Err(PluginError::invalid(format!(
                    "duplicate effect input `{}`",
                    input.name
                )));
            }
            match input.role {
                InputRole::PreviousFrame => {
                    if previous {
                        return Err(PluginError::invalid(
                            "effect may declare at most one `previous_frame` input",
                        ));
                    }
                    previous = true;
                }
                InputRole::NextFrame => {
                    if next {
                        return Err(PluginError::invalid(
                            "effect may declare at most one `next_frame` input",
                        ));
                    }
                    next = true;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn validate_output(&self) -> PluginResult<()> {
        let Some(output) = &self.effect.output else {
            return Ok(());
        };
        if output.formats.is_empty() {
            return Err(PluginError::invalid(
                "effect output must declare at least one format",
            ));
        }
        let mut seen = BTreeSet::new();
        for format in &output.formats {
            if !seen.insert(format.as_str()) {
                return Err(PluginError::invalid(format!(
                    "effect output declares duplicate format `{}`",
                    format.as_str()
                )));
            }
        }
        Ok(())
    }

    fn validate_presets(&self, param_names: &BTreeSet<&str>) -> PluginResult<()> {
        let mut names = BTreeSet::new();
        for preset in &self.effect.presets {
            if preset.name.trim().is_empty() {
                return Err(PluginError::invalid("effect preset name must not be empty"));
            }
            if !names.insert(preset.name.as_str()) {
                return Err(PluginError::invalid(format!(
                    "duplicate effect preset `{}`",
                    preset.name
                )));
            }
            for (key, value) in &preset.params {
                if !param_names.contains(key.as_str()) {
                    return Err(PluginError::invalid(format!(
                        "effect preset `{}` references unknown parameter `{key}`",
                        preset.name
                    )));
                }
                let Some(param) = self.effect.params.iter().find(|param| &param.name == key) else {
                    return Err(PluginError::invalid(format!(
                        "effect preset `{}` references unknown parameter `{key}`",
                        preset.name
                    )));
                };
                compile_override_plan(param, value)?;
            }
        }
        Ok(())
    }

    /// Packs the declared defaults. For v2 this is little-endian f32 values in
    /// declaration order; for v3 it is the full typed parameter blob at frame 0.
    #[must_use]
    pub fn default_params_bytes(&self) -> Vec<u8> {
        if self.is_abi_v2() {
            return self
                .compile_params("", None)
                .map(|params| params.bytes_at(0))
                .unwrap_or_default();
        }
        let mut bytes = Vec::with_capacity(self.effect.params.len() * 4);
        for param in &self.effect.params {
            let value = param.default.as_f64().unwrap_or(0.0) as f32;
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    /// Parses a JSON object of parameter overrides and packs every declared
    /// parameter in declaration order, using defaults for omitted entries.
    pub fn encode_params_json(&self, raw: &str) -> PluginResult<Vec<u8>> {
        if self.is_abi_v2() {
            return self
                .compile_params(raw, None)
                .map(|params| params.bytes_at(0));
        }
        let value: Value = serde_json::from_str(raw)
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
                None => v2_default_f32(param)?,
            };
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        Ok(bytes)
    }

    /// Compiles typed parameter overrides (and an optional declared preset)
    /// into a frame-addressable parameter blob.
    pub fn compile_params(
        &self,
        raw_json: &str,
        preset: Option<&str>,
    ) -> PluginResult<EffectParams> {
        self.validate()?;
        if !self.is_abi_v2() {
            if let Some(name) = preset {
                return Err(PluginError::invalid(format!(
                    "unknown effect preset `{name}`"
                )));
            }
            let bytes = self.encode_v2_compiled(raw_json)?;
            return Ok(EffectParams::from_encoded(bytes));
        }
        let mut overrides = JsonMap::new();
        if let Some(name) = preset {
            let selected = self
                .effect
                .presets
                .iter()
                .find(|entry| entry.name == name)
                .ok_or_else(|| PluginError::invalid(format!("unknown effect preset `{name}`")))?;
            for (key, value) in &selected.params {
                overrides.insert(key.clone(), value.clone());
            }
        }
        let trimmed = raw_json.trim();
        if !trimmed.is_empty() {
            let value: Value = serde_json::from_str(trimmed).map_err(|error| {
                PluginError::invalid(format!("invalid effect params JSON: {error}"))
            })?;
            let object = value.as_object().ok_or_else(|| {
                PluginError::invalid(
                    "effect params JSON must be an object of parameter names to typed values",
                )
            })?;
            for (key, item) in object {
                if !self.effect.params.iter().any(|param| &param.name == key) {
                    return Err(PluginError::invalid(format!(
                        "unknown effect parameter `{key}`"
                    )));
                }
                overrides.insert(key.clone(), item.clone());
            }
        }
        let mut plans = Vec::with_capacity(self.effect.params.len());
        let mut animated = false;
        let mut total_bytes = 0usize;
        for param in &self.effect.params {
            let plan = match overrides.get(&param.name) {
                Some(value) => {
                    let plan = compile_override_plan(param, value)?;
                    if matches!(plan, ParamPlan::Animated { .. }) {
                        animated = true;
                    }
                    plan
                }
                None => {
                    let parsed = parse_param_value(param, &param.default, false)?;
                    validate_parsed_bounds(param, &parsed)?;
                    ParamPlan::Static(parsed)
                }
            };
            total_bytes = total_bytes.saturating_add(plan_layout_size(&plan));
            plans.push(plan);
        }
        if total_bytes > MAX_PARAM_BLOB_BYTES {
            return Err(PluginError::invalid(format!(
                "effect parameter blob is {total_bytes} bytes, above the {MAX_PARAM_BLOB_BYTES} byte limit"
            )));
        }
        Ok(EffectParams { plans, animated })
    }

    fn encode_v2_compiled(&self, raw: &str) -> PluginResult<Vec<u8>> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            let mut bytes = Vec::with_capacity(self.effect.params.len() * 4);
            for param in &self.effect.params {
                bytes.extend_from_slice(&v2_default_f32(param)?.to_le_bytes());
            }
            return Ok(bytes);
        }
        let value: Value = serde_json::from_str(trimmed)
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
                None => v2_default_f32(param)?,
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

/// Validates a plugin-shipped skill path (`SKILL.md` or
/// `skills/<slug>/SKILL.md`).
pub fn validate_skill_path(path: &str) -> PluginResult<()> {
    let invalid = || {
        PluginError::invalid(format!(
            "skill path `{path}` must be exactly `SKILL.md` or `skills/<slug>/SKILL.md` where <slug> matches [a-z0-9][a-z0-9-]*"
        ))
    };
    if path.is_empty()
        || path.len() > 256
        || path.contains('\\')
        || path.contains('\0')
        || path.starts_with('/')
    {
        return Err(invalid());
    }
    if path == "SKILL.md" {
        return Ok(());
    }
    let Some(rest) = path.strip_prefix("skills/") else {
        return Err(invalid());
    };
    let Some(slug) = rest.strip_suffix("/SKILL.md") else {
        return Err(invalid());
    };
    if slug.is_empty() || slug.contains('/') {
        return Err(invalid());
    }
    let mut chars = slug.chars();
    let Some(first) = chars.next() else {
        return Err(invalid());
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(invalid());
    }
    if !chars.all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-') {
        return Err(invalid());
    }
    Ok(())
}

/// Validates the content of one plugin-shipped skill file.
pub fn validate_skill_bytes(path: &str, bytes: &[u8]) -> PluginResult<()> {
    validate_skill_path(path)?;
    if bytes.is_empty() {
        return Err(PluginError::invalid(format!(
            "skill file `{path}` must not be empty"
        )));
    }
    if bytes.len() as u64 > MAX_SKILL_FILE_BYTES {
        return Err(PluginError::invalid(format!(
            "skill file `{path}` is {} bytes, above the {MAX_SKILL_FILE_BYTES} byte limit",
            bytes.len()
        )));
    }
    if std::str::from_utf8(bytes).is_err() {
        return Err(PluginError::invalid(format!(
            "skill file `{path}` must be valid UTF-8"
        )));
    }
    Ok(())
}

fn layout_size(param_type: &str) -> Option<usize> {
    match param_type {
        "float" | "int" | "bool" | "enum" => Some(4),
        "color" | "vec4" => Some(16),
        "vec2" => Some(8),
        "vec3" => Some(12),
        "curve" => Some(4 + 16 * 8),
        "gradient" => Some(4 + 8 * 20),
        "lut" => Some(64 * 16),
        "matrix" => Some(16 * 4),
        "path" => Some(4 + 64 * 8),
        _ => None,
    }
}

fn v2_default_f32(param: &EffectParam) -> PluginResult<f32> {
    let default = param.default.as_f64().ok_or_else(|| {
        PluginError::invalid(format!(
            "effect parameter `{}` default must be a number",
            param.name
        ))
    })?;
    if !default.is_finite() {
        return Err(PluginError::invalid(format!(
            "effect parameter `{}` default must be finite",
            param.name
        )));
    }
    let default = default as f32;
    if !default.is_finite() {
        return Err(PluginError::invalid(format!(
            "effect parameter `{}` default is outside the f32 range",
            param.name
        )));
    }
    Ok(default)
}

fn validate_bounds(param: &EffectParam, default: f32) -> PluginResult<()> {
    if let Some(min) = param.min {
        if !min.is_finite() {
            return Err(PluginError::invalid(format!(
                "effect parameter `{}` min must be finite",
                param.name
            )));
        }
        if default < min {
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
        if default > max {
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
    Ok(())
}

fn validate_v3_param(param: &EffectParam) -> PluginResult<usize> {
    let size = layout_size(&param.param_type).ok_or_else(|| {
        PluginError::invalid(format!(
            "effect parameter `{}` has unsupported type `{}`",
            param.name, param.param_type
        ))
    })?;
    if param.param_type == "enum" {
        if param.options.is_empty() || param.options.len() > 64 {
            return Err(PluginError::invalid(format!(
                "enum effect parameter `{}` must declare 1..=64 options",
                param.name
            )));
        }
        let mut options = BTreeSet::new();
        for option in &param.options {
            if option.is_empty() {
                return Err(PluginError::invalid(format!(
                    "enum effect parameter `{}` options must not be empty",
                    param.name
                )));
            }
            if !options.insert(option.as_str()) {
                return Err(PluginError::invalid(format!(
                    "enum effect parameter `{}` declares duplicate option `{option}`",
                    param.name
                )));
            }
        }
    } else if !param.options.is_empty() {
        return Err(PluginError::invalid(format!(
            "effect parameter `{}` declares `options`, which is only valid for enum parameters",
            param.name
        )));
    }
    if (param.min.is_some() || param.max.is_some())
        && !matches!(param.param_type.as_str(), "float" | "int")
    {
        return Err(PluginError::invalid(format!(
            "effect parameter `{}` declares min/max, which is only valid for float and int parameters",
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
    }
    if let Some(max) = param.max {
        if !max.is_finite() {
            return Err(PluginError::invalid(format!(
                "effect parameter `{}` max must be finite",
                param.name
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
    let parsed = parse_param_value(param, &param.default, false)?;
    validate_parsed_bounds(param, &parsed)?;
    Ok(size)
}

fn validate_parsed_bounds(param: &EffectParam, parsed: &ParsedParam) -> PluginResult<()> {
    match parsed {
        ParsedParam::Float(value) => check_range(param, *value),
        ParsedParam::Int(value) => check_range(param, *value as f32),
        _ => Ok(()),
    }
}

fn check_range(param: &EffectParam, value: f32) -> PluginResult<()> {
    if let Some(min) = param.min {
        if value < min {
            return Err(PluginError::invalid(format!(
                "effect parameter `{}` value {value} is below min {min}",
                param.name
            )));
        }
    }
    if let Some(max) = param.max {
        if value > max {
            return Err(PluginError::invalid(format!(
                "effect parameter `{}` value {value} is above max {max}",
                param.name
            )));
        }
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq)]
enum ParsedParam {
    Float(f32),
    Int(i32),
    Bool(bool),
    Enum(u32),
    Color([f32; 4]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Curve(Vec<(f32, f32)>),
    Gradient(Vec<(f32, [f32; 4])>),
    Lut([[f32; 4]; 64]),
    Matrix([f32; 16]),
    Path(Vec<(f32, f32)>),
}

impl ParsedParam {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        match self {
            Self::Float(value) => bytes.extend_from_slice(&value.to_le_bytes()),
            Self::Int(value) => bytes.extend_from_slice(&value.to_le_bytes()),
            Self::Bool(value) => {
                bytes.extend_from_slice(&u32::from(*value).to_le_bytes());
            }
            Self::Enum(value) => bytes.extend_from_slice(&value.to_le_bytes()),
            Self::Color(values) => {
                for value in values {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Self::Vec2(values) => {
                for value in values {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Self::Vec3(values) => {
                for value in values {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Self::Vec4(values) => {
                for value in values {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Self::Curve(pairs) => {
                bytes.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
                for index in 0..16 {
                    let (x, y) = pairs.get(index).copied().unwrap_or((0.0, 0.0));
                    bytes.extend_from_slice(&x.to_le_bytes());
                    bytes.extend_from_slice(&y.to_le_bytes());
                }
            }
            Self::Gradient(stops) => {
                bytes.extend_from_slice(&(stops.len() as u32).to_le_bytes());
                for index in 0..8 {
                    let (position, color) = stops
                        .get(index)
                        .map(|(position, color)| (*position, *color))
                        .unwrap_or((0.0, [0.0; 4]));
                    bytes.extend_from_slice(&position.to_le_bytes());
                    for component in color {
                        bytes.extend_from_slice(&component.to_le_bytes());
                    }
                }
            }
            Self::Lut(entries) => {
                for entry in entries {
                    for component in entry {
                        bytes.extend_from_slice(&component.to_le_bytes());
                    }
                }
            }
            Self::Matrix(values) => {
                for value in values {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
            Self::Path(pairs) => {
                bytes.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
                for index in 0..64 {
                    let (x, y) = pairs.get(index).copied().unwrap_or((0.0, 0.0));
                    bytes.extend_from_slice(&x.to_le_bytes());
                    bytes.extend_from_slice(&y.to_le_bytes());
                }
            }
        }
        bytes
    }
}

fn json_f32(value: &Value, context: &str) -> PluginResult<f32> {
    let number = value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| PluginError::invalid(format!("{context} must be a finite number")))?;
    let converted = number as f32;
    if !converted.is_finite() {
        return Err(PluginError::invalid(format!(
            "{context} is outside the f32 range"
        )));
    }
    Ok(converted)
}

fn json_i32(value: &Value, context: &str) -> PluginResult<i32> {
    if let Some(number) = value.as_i64() {
        return i32::try_from(number)
            .map_err(|_| PluginError::invalid(format!("{context} is outside the i32 range")));
    }
    if let Some(number) = value.as_u64() {
        return i32::try_from(number)
            .map_err(|_| PluginError::invalid(format!("{context} is outside the i32 range")));
    }
    Err(PluginError::invalid(format!(
        "{context} must be an integer"
    )))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_color(value: &Value, allow_object: bool, context: &str) -> PluginResult<[f32; 4]> {
    if let Some(text) = value.as_str() {
        let Some(hex) = text.strip_prefix('#') else {
            return Err(PluginError::invalid(format!(
                "{context} color string must use `#rrggbb` or `#rrggbbaa`"
            )));
        };
        if hex.len() != 6 && hex.len() != 8 {
            return Err(PluginError::invalid(format!(
                "{context} color string must use `#rrggbb` or `#rrggbbaa`"
            )));
        }
        let mut channels = [0f32; 4];
        let mut parsed = 0usize;
        for pair in hex.as_bytes().chunks_exact(2) {
            let high = hex_nibble(pair[0]).ok_or_else(|| {
                PluginError::invalid(format!("{context} color string contains non-hex digits"))
            })?;
            let low = hex_nibble(pair[1]).ok_or_else(|| {
                PluginError::invalid(format!("{context} color string contains non-hex digits"))
            })?;
            channels[parsed] = f32::from((high << 4) | low) / 255.0;
            parsed += 1;
        }
        if hex.len() == 6 {
            channels[3] = 1.0;
        }
        return Ok(channels);
    }
    if let Some(items) = value.as_array() {
        if items.len() != 3 && items.len() != 4 {
            return Err(PluginError::invalid(format!(
                "{context} color array must contain 3 or 4 numbers"
            )));
        }
        let mut channels = [0f32; 4];
        for (index, item) in items.iter().enumerate() {
            channels[index] = json_f32(item, context)?;
        }
        if items.len() == 3 {
            channels[3] = 1.0;
        }
        return Ok(channels);
    }
    if allow_object {
        if let Some(object) = value.as_object() {
            for key in object.keys() {
                if !matches!(key.as_str(), "x" | "y" | "z" | "w") {
                    return Err(PluginError::invalid(format!(
                        "{context} color object has unknown component `{key}`"
                    )));
                }
            }
            let x = object
                .get("x")
                .ok_or_else(|| PluginError::invalid(format!("{context} color object needs x, y, z")))?;
            let y = object
                .get("y")
                .ok_or_else(|| PluginError::invalid(format!("{context} color object needs x, y, z")))?;
            let z = object
                .get("z")
                .ok_or_else(|| PluginError::invalid(format!("{context} color object needs x, y, z")))?;
            let w = object.get("w");
            return Ok([
                json_f32(x, context)?,
                json_f32(y, context)?,
                json_f32(z, context)?,
                match w {
                    Some(w) => json_f32(w, context)?,
                    None => 1.0,
                },
            ]);
        }
    }
    Err(PluginError::invalid(format!(
        "{context} must be a color string or array of 3 or 4 finite numbers"
    )))
}

fn parse_vector(
    value: &Value,
    dimensions: usize,
    allow_object: bool,
    context: &str,
) -> PluginResult<Vec<f32>> {
    if let Some(items) = value.as_array() {
        if items.len() != dimensions {
            return Err(PluginError::invalid(format!(
                "{context} must be an array of {dimensions} finite numbers"
            )));
        }
        let mut values = Vec::with_capacity(dimensions);
        for item in items {
            values.push(json_f32(item, context)?);
        }
        return Ok(values);
    }
    if allow_object {
        if let Some(object) = value.as_object() {
            let names = ["x", "y", "z", "w"];
            for key in object.keys() {
                if !names.contains(&key.as_str()) {
                    return Err(PluginError::invalid(format!(
                        "{context} object has unknown component `{key}`"
                    )));
                }
            }
            let mut values = Vec::with_capacity(dimensions);
            for name in names.iter().take(dimensions) {
                let item = object.get(*name).ok_or_else(|| {
                    PluginError::invalid(format!(
                        "{context} object must declare components x,y,z,w as required"
                    ))
                })?;
                values.push(json_f32(item, context)?);
            }
            return Ok(values);
        }
    }
    Err(PluginError::invalid(format!(
        "{context} must be an array of {dimensions} finite numbers"
    )))
}

fn parse_pairs(
    value: &Value,
    minimum: usize,
    maximum: usize,
    nondecreasing_x: bool,
    context: &str,
) -> PluginResult<Vec<(f32, f32)>> {
    let items = value.as_array().ok_or_else(|| {
        PluginError::invalid(format!("{context} must be an array of [x, y] pairs"))
    })?;
    if items.len() < minimum || items.len() > maximum {
        return Err(PluginError::invalid(format!(
            "{context} must declare {minimum}..={maximum} pairs"
        )));
    }
    let mut pairs = Vec::with_capacity(items.len());
    let mut previous_x: Option<f32> = None;
    for item in items {
        let pair = item.as_array().filter(|pair| pair.len() == 2).ok_or_else(|| {
            PluginError::invalid(format!("{context} entries must be [x, y] pairs"))
        })?;
        let x = json_f32(&pair[0], context)?;
        let y = json_f32(&pair[1], context)?;
        if nondecreasing_x {
            if let Some(previous) = previous_x {
                if x < previous {
                    return Err(PluginError::invalid(format!(
                        "{context} x values must be non-decreasing"
                    )));
                }
            }
            previous_x = Some(x);
        }
        pairs.push((x, y));
    }
    Ok(pairs)
}

fn parse_gradient(
    value: &Value,
    allow_compact: bool,
    context: &str,
) -> PluginResult<Vec<(f32, [f32; 4])>> {
    let items = value.as_array().ok_or_else(|| {
        PluginError::invalid(format!("{context} gradient must be an array of stops"))
    })?;
    if items.len() < 2 || items.len() > 8 {
        return Err(PluginError::invalid(format!(
            "{context} gradient must declare 2..=8 stops"
        )));
    }
    let mut stops = Vec::with_capacity(items.len());
    let mut previous: Option<f32> = None;
    for item in items {
        let (position_value, color_value) = if let Some(object) = item.as_object() {
            for key in object.keys() {
                if key != "position" && key != "color" {
                    return Err(PluginError::invalid(format!(
                        "{context} gradient stop has unknown key `{key}`"
                    )));
                }
            }
            let position = object.get("position").ok_or_else(|| {
                PluginError::invalid(format!("{context} gradient stop needs `position`"))
            })?;
            let color = object.get("color").ok_or_else(|| {
                PluginError::invalid(format!("{context} gradient stop needs `color`"))
            })?;
            (position, color)
        } else if allow_compact {
            let pair = item.as_array().filter(|pair| pair.len() == 2).ok_or_else(|| {
                PluginError::invalid(format!(
                    "{context} gradient stop must be `{{position, color}}` or `[position, color]`"
                ))
            })?;
            (&pair[0], &pair[1])
        } else {
            return Err(PluginError::invalid(format!(
                "{context} gradient stop must be an object with `position` and `color`"
            )));
        };
        let position = json_f32(position_value, context)?;
        if !(0.0..=1.0).contains(&position) {
            return Err(PluginError::invalid(format!(
                "{context} gradient stop position must be between 0 and 1"
            )));
        }
        if let Some(previous) = previous {
            if position < previous {
                return Err(PluginError::invalid(format!(
                    "{context} gradient stop positions must be non-decreasing"
                )));
            }
        }
        previous = Some(position);
        let color = parse_color(color_value, allow_compact, context)?;
        stops.push((position, color));
    }
    Ok(stops)
}

fn parse_lut(value: &Value, allow_object_colors: bool, context: &str) -> PluginResult<[[f32; 4]; 64]> {
    if value.as_str() == Some("identity") {
        let mut entries = [[0f32; 4]; 64];
        for (index, entry) in entries.iter_mut().enumerate() {
            let level = index as f32 / 63.0;
            *entry = [level, level, level, 1.0];
        }
        return Ok(entries);
    }
    let items = value.as_array().ok_or_else(|| {
        PluginError::invalid(format!(
            "{context} lut must be `identity` or an array of 2..=64 colors"
        ))
    })?;
    if items.len() < 2 || items.len() > 64 {
        return Err(PluginError::invalid(format!(
            "{context} lut must declare 2..=64 colors"
        )));
    }
    let mut stops = Vec::with_capacity(items.len());
    for item in items {
        stops.push(parse_color(item, allow_object_colors, context)?);
    }
    let mut entries = [[0f32; 4]; 64];
    let last = (stops.len() - 1) as f64;
    for (index, entry) in entries.iter_mut().enumerate() {
        let t = index as f64 / 63.0;
        let position = t * last;
        let low = position.floor() as usize;
        let high = (low + 1).min(stops.len() - 1);
        let fraction = (position - low as f64) as f32;
        for component in 0..4 {
            let start = stops[low][component];
            let end = stops[high][component];
            entry[component] = start + (end - start) * fraction;
        }
    }
    Ok(entries)
}

fn parse_matrix(value: &Value, context: &str) -> PluginResult<[f32; 16]> {
    let items = value.as_array().ok_or_else(|| {
        PluginError::invalid(format!(
            "{context} matrix must be 16 numbers or 4x4 nested arrays"
        ))
    })?;
    let mut values = [0f32; 16];
    if items.len() == 16 && items.iter().all(|item| !item.is_array()) {
        for (index, item) in items.iter().enumerate() {
            values[index] = json_f32(item, context)?;
        }
        return Ok(values);
    }
    if items.len() == 4 {
        for (row_index, row) in items.iter().enumerate() {
            let row = row.as_array().filter(|row| row.len() == 4).ok_or_else(|| {
                PluginError::invalid(format!(
                    "{context} matrix rows must each contain 4 numbers"
                ))
            })?;
            for (column_index, item) in row.iter().enumerate() {
                values[row_index * 4 + column_index] = json_f32(item, context)?;
            }
        }
        return Ok(values);
    }
    Err(PluginError::invalid(format!(
        "{context} matrix must be 16 numbers or 4x4 nested arrays"
    )))
}

fn parse_param_value(
    param: &EffectParam,
    value: &Value,
    allow_overrides: bool,
) -> PluginResult<ParsedParam> {
    let context = format!("effect parameter `{}`", param.name);
    match param.param_type.as_str() {
        "float" => Ok(ParsedParam::Float(json_f32(value, &context)?)),
        "int" => Ok(ParsedParam::Int(json_i32(value, &context)?)),
        "bool" => value.as_bool().map(ParsedParam::Bool).ok_or_else(|| {
            PluginError::invalid(format!("{context} must be a boolean"))
        }),
        "enum" => {
            let index = if let Some(option) = value.as_str() {
                param
                    .options
                    .iter()
                    .position(|candidate| candidate == option)
                    .ok_or_else(|| {
                        PluginError::invalid(format!(
                            "{context} value `{option}` is not a declared enum option"
                        ))
                    })?
            } else if allow_overrides {
                let raw = if let Some(number) = value.as_u64() {
                    number
                } else if let Some(number) = value.as_i64() {
                    if number < 0 {
                        return Err(PluginError::invalid(format!(
                            "{context} enum index must not be negative"
                        )));
                    }
                    number as u64
                } else {
                    return Err(PluginError::invalid(format!(
                        "{context} must be an enum option string or index"
                    )));
                };
                let index = usize::try_from(raw).map_err(|_| {
                    PluginError::invalid(format!("{context} enum index is out of range"))
                })?;
                if index >= param.options.len() {
                    return Err(PluginError::invalid(format!(
                        "{context} enum index {index} is out of range"
                    )));
                }
                index
            } else {
                return Err(PluginError::invalid(format!(
                    "{context} must be an enum option string"
                )));
            };
            let index = u32::try_from(index)
                .map_err(|_| PluginError::invalid(format!("{context} enum index is out of range")))?;
            Ok(ParsedParam::Enum(index))
        }
        "color" => Ok(ParsedParam::Color(parse_color(
            value,
            allow_overrides,
            &context,
        )?)),
        "vec2" => {
            let values = parse_vector(value, 2, allow_overrides, &context)?;
            let array: [f32; 2] = values.try_into().map_err(|_| {
                PluginError::invalid(format!("{context} must be a vec2"))
            })?;
            Ok(ParsedParam::Vec2(array))
        }
        "vec3" => {
            let values = parse_vector(value, 3, allow_overrides, &context)?;
            let array: [f32; 3] = values.try_into().map_err(|_| {
                PluginError::invalid(format!("{context} must be a vec3"))
            })?;
            Ok(ParsedParam::Vec3(array))
        }
        "vec4" => {
            let values = parse_vector(value, 4, allow_overrides, &context)?;
            let array: [f32; 4] = values.try_into().map_err(|_| {
                PluginError::invalid(format!("{context} must be a vec4"))
            })?;
            Ok(ParsedParam::Vec4(array))
        }
        "curve" => Ok(ParsedParam::Curve(parse_pairs(
            value, 2, 16, true, &context,
        )?)),
        "gradient" => Ok(ParsedParam::Gradient(parse_gradient(
            value,
            allow_overrides,
            &context,
        )?)),
        "lut" => Ok(ParsedParam::Lut(parse_lut(
            value,
            allow_overrides,
            &context,
        )?)),
        "matrix" => Ok(ParsedParam::Matrix(parse_matrix(value, &context)?)),
        "path" => Ok(ParsedParam::Path(parse_pairs(
            value, 0, 64, false, &context,
        )?)),
        other => Err(PluginError::invalid(format!(
            "{context} has unsupported type `{other}`"
        ))),
    }
}
#[derive(Debug, Clone, PartialEq)]
enum AnimValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Enum(u32),
    Color([f32; 4]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
}

impl AnimValue {
    fn to_parsed(&self) -> ParsedParam {
        match self {
            Self::Float(value) => ParsedParam::Float(*value),
            Self::Int(value) => ParsedParam::Int(*value),
            Self::Bool(value) => ParsedParam::Bool(*value),
            Self::Enum(value) => ParsedParam::Enum(*value),
            Self::Color(value) => ParsedParam::Color(*value),
            Self::Vec2(value) => ParsedParam::Vec2(*value),
            Self::Vec3(value) => ParsedParam::Vec3(*value),
            Self::Vec4(value) => ParsedParam::Vec4(*value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interpolation {
    Linear,
    Step,
    Ease,
}

#[derive(Debug, Clone, PartialEq)]
enum ParamPlan {
    Encoded(Vec<u8>),
    Static(ParsedParam),
    Animated {
        keyframes: Vec<(u64, AnimValue)>,
        interpolation: Interpolation,
    },
}

impl ParamPlan {
    fn encode_at(&self, frame: u64) -> Vec<u8> {
        match self {
            Self::Encoded(bytes) => bytes.clone(),
            Self::Static(value) => value.encode(),
            Self::Animated {
                keyframes,
                interpolation,
            } => sample_animation(keyframes, *interpolation, frame)
                .to_parsed()
                .encode(),
        }
    }
}

fn plan_layout_size(plan: &ParamPlan) -> usize {
    match plan {
        ParamPlan::Encoded(bytes) => bytes.len(),
        ParamPlan::Static(value) => value.encode().len(),
        ParamPlan::Animated { keyframes, .. } => keyframes
            .first()
            .map(|(_, value)| value.to_parsed().encode().len())
            .unwrap_or(0),
    }
}

/// Compiled frame-addressable effect parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectParams {
    plans: Vec<ParamPlan>,
    animated: bool,
}

impl EffectParams {
    fn from_encoded(bytes: Vec<u8>) -> Self {
        Self {
            plans: vec![ParamPlan::Encoded(bytes)],
            animated: false,
        }
    }

    /// Encodes the full parameter blob for `frame`.
    #[must_use]
    pub fn bytes_at(&self, frame: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        for plan in &self.plans {
            bytes.extend_from_slice(&plan.encode_at(frame));
        }
        bytes
    }

    /// True when any parameter uses keyframe animation.
    #[must_use]
    pub fn is_animated(&self) -> bool {
        self.animated
    }
}

fn compile_override_plan(param: &EffectParam, value: &Value) -> PluginResult<ParamPlan> {
    if let Some(object) = value.as_object() {
        if object.contains_key("keyframes") {
            return compile_animation_plan(param, object);
        }
    }
    let parsed = parse_param_value(param, value, true)?;
    validate_parsed_bounds(param, &parsed)?;
    Ok(ParamPlan::Static(parsed))
}

fn compile_animation_plan(
    param: &EffectParam,
    object: &JsonMap<String, Value>,
) -> PluginResult<ParamPlan> {
    let context = format!("effect parameter `{}`", param.name);
    if !param.animatable {
        return Err(PluginError::invalid(format!(
            "{context} is not animatable"
        )));
    }
    if !matches!(
        param.param_type.as_str(),
        "float" | "int" | "bool" | "enum" | "color" | "vec2" | "vec3" | "vec4"
    ) {
        return Err(PluginError::invalid(format!(
            "{context} has complex type `{}` and does not support keyframes",
            param.param_type
        )));
    }
    for key in object.keys() {
        if key != "keyframes" && key != "interpolation" {
            return Err(PluginError::invalid(format!(
                "{context} animation has unknown key `{key}`"
            )));
        }
    }
    let interpolation = match object.get("interpolation") {
        None => Interpolation::Linear,
        Some(value) => match value.as_str() {
            Some("linear") => Interpolation::Linear,
            Some("step") => Interpolation::Step,
            Some("ease") => Interpolation::Ease,
            _ => {
                return Err(PluginError::invalid(format!(
                    "{context} interpolation must be `linear`, `step`, or `ease`"
                )));
            }
        },
    };
    let items = object
        .get("keyframes")
        .and_then(Value::as_array)
        .ok_or_else(|| PluginError::invalid(format!("{context} keyframes must be an array")))?;
    if items.is_empty() {
        return Err(PluginError::invalid(format!(
            "{context} keyframes must not be empty"
        )));
    }
    let mut keyframes = Vec::with_capacity(items.len());
    let mut previous_frame: Option<u64> = None;
    for item in items {
        let entry = item.as_object().ok_or_else(|| {
            PluginError::invalid(format!(
                "{context} keyframes must be objects with `frame` and `value`"
            ))
        })?;
        for key in entry.keys() {
            if key != "frame" && key != "value" {
                return Err(PluginError::invalid(format!(
                    "{context} keyframe has unknown key `{key}`"
                )));
            }
        }
        let frame = entry
            .get("frame")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                PluginError::invalid(format!(
                    "{context} keyframe `frame` must be a non-negative integer"
                ))
            })?;
        if let Some(previous) = previous_frame {
            if frame <= previous {
                return Err(PluginError::invalid(format!(
                    "{context} keyframe frames must be strictly increasing"
                )));
            }
        }
        previous_frame = Some(frame);
        let value = entry.get("value").ok_or_else(|| {
            PluginError::invalid(format!("{context} keyframe needs `value`"))
        })?;
        let parsed = parse_param_value(param, value, true)?;
        validate_parsed_bounds(param, &parsed)?;
        let anim = match parsed {
            ParsedParam::Float(value) => AnimValue::Float(value),
            ParsedParam::Int(value) => AnimValue::Int(value),
            ParsedParam::Bool(value) => AnimValue::Bool(value),
            ParsedParam::Enum(value) => AnimValue::Enum(value),
            ParsedParam::Color(value) => AnimValue::Color(value),
            ParsedParam::Vec2(value) => AnimValue::Vec2(value),
            ParsedParam::Vec3(value) => AnimValue::Vec3(value),
            ParsedParam::Vec4(value) => AnimValue::Vec4(value),
            _ => {
                return Err(PluginError::invalid(format!(
                    "{context} does not support keyframes"
                )));
            }
        };
        keyframes.push((frame, anim));
    }
    Ok(ParamPlan::Animated {
        keyframes,
        interpolation,
    })
}

fn sample_animation(keyframes: &[(u64, AnimValue)], interpolation: Interpolation, frame: u64) -> AnimValue {
    let Some(first) = keyframes.first() else {
        return AnimValue::Float(0.0);
    };
    let Some(last) = keyframes.last() else {
        return first.1.clone();
    };
    if frame <= first.0 {
        return first.1.clone();
    }
    if frame >= last.0 {
        return last.1.clone();
    }
    for index in 0..keyframes.len() - 1 {
        let (start_frame, start_value) = &keyframes[index];
        let (end_frame, end_value) = &keyframes[index + 1];
        if frame >= *start_frame && frame <= *end_frame {
            if matches!(start_value, AnimValue::Bool(_) | AnimValue::Enum(_))
                || interpolation == Interpolation::Step
            {
                return start_value.clone();
            }
            let span = (*end_frame - *start_frame) as f64;
            let mut t = (frame - *start_frame) as f64 / span;
            if interpolation == Interpolation::Ease {
                t = t * t * (3.0 - 2.0 * t);
            }
            return interpolate_anim(start_value, end_value, t);
        }
    }
    last.1.clone()
}

fn lerp_f32(start: f32, end: f32, t: f64) -> f32 {
    (f64::from(start) + (f64::from(end) - f64::from(start)) * t) as f32
}

fn interpolate_anim(start: &AnimValue, end: &AnimValue, t: f64) -> AnimValue {
    match (start, end) {
        (AnimValue::Float(a), AnimValue::Float(b)) => AnimValue::Float(lerp_f32(*a, *b, t)),
        (AnimValue::Int(a), AnimValue::Int(b)) => {
            let value = f64::from(*a) + (f64::from(*b) - f64::from(*a)) * t;
            let rounded = value.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX));
            AnimValue::Int(rounded as i32)
        }
        (AnimValue::Color(a), AnimValue::Color(b)) => AnimValue::Color([
            lerp_f32(a[0], b[0], t),
            lerp_f32(a[1], b[1], t),
            lerp_f32(a[2], b[2], t),
            lerp_f32(a[3], b[3], t),
        ]),
        (AnimValue::Vec2(a), AnimValue::Vec2(b)) => {
            AnimValue::Vec2([lerp_f32(a[0], b[0], t), lerp_f32(a[1], b[1], t)])
        }
        (AnimValue::Vec3(a), AnimValue::Vec3(b)) => AnimValue::Vec3([
            lerp_f32(a[0], b[0], t),
            lerp_f32(a[1], b[1], t),
            lerp_f32(a[2], b[2], t),
        ]),
        (AnimValue::Vec4(a), AnimValue::Vec4(b)) => AnimValue::Vec4([
            lerp_f32(a[0], b[0], t),
            lerp_f32(a[1], b[1], t),
            lerp_f32(a[2], b[2], t),
            lerp_f32(a[3], b[3], t),
        ]),
        (AnimValue::Bool(value), _) => AnimValue::Bool(*value),
        (AnimValue::Enum(value), _) => AnimValue::Enum(*value),
        (AnimValue::Float(value), _) => AnimValue::Float(*value),
        (AnimValue::Int(value), _) => AnimValue::Int(*value),
        (AnimValue::Color(value), _) => AnimValue::Color(*value),
        (AnimValue::Vec2(value), _) => AnimValue::Vec2(*value),
        (AnimValue::Vec3(value), _) => AnimValue::Vec3(*value),
        (AnimValue::Vec4(value), _) => AnimValue::Vec4(*value),
    }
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

/// Computes the lowercase SHA-256 digest of bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    crate::hex::encode(&digest)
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
    use serde_json::json;

    use super::{
        validate_skill_path, validate_wasm_header, EffectMedia, EffectMetadata, EffectParam,
        InputRole, InputSpec, OutputDimensions, OutputFormat, OutputSpec, PluginManifest,
        PresetSpec, MAX_EFFECT_FUEL_LIMIT, MAX_STATE_BYTES, MIN_EFFECT_FUEL_LIMIT, PLUGIN_SCHEMA,
        PLUGIN_SCHEMA_V3,
    };

    fn float_param(name: &str, default: &str) -> EffectParam {
        EffectParam {
            name: name.to_string(),
            param_type: "float".to_string(),
            default: serde_json::from_str(default).expect("float default"),
            min: Some(-1.0),
            max: Some(1.0),
            description: String::new(),
            label: None,
            group: None,
            unit: None,
            ui: None,
            options: Vec::new(),
            animatable: true,
        }
    }

    fn v3_param(param_type: &str, name: &str, default: serde_json::Value) -> EffectParam {
        EffectParam {
            name: name.to_string(),
            param_type: param_type.to_string(),
            default,
            min: None,
            max: None,
            description: String::new(),
            label: None,
            group: None,
            unit: None,
            ui: None,
            options: Vec::new(),
            animatable: true,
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
            skills: Vec::new(),
            effect: EffectMetadata {
                name: "Brightness".to_string(),
                description: String::new(),
                media: EffectMedia::Image,
                state_bytes: 0,
                fuel_limit: None,
                params: vec![float_param("brightness", "0.0")],
                inputs: Vec::new(),
                output: None,
                presets: Vec::new(),
            },
        }
    }

    fn valid_v3_manifest() -> PluginManifest {
        let mut manifest = valid_manifest();
        manifest.schema = PLUGIN_SCHEMA_V3.to_string();
        manifest.skills = vec!["SKILL.md".to_string(), "skills/glow/SKILL.md".to_string()];
        manifest.effect.params = vec![
            float_param("intensity", "1.0"),
            {
                let mut param = v3_param("enum", "mode", json!("soft"));
                param.options = vec!["soft".to_string(), "hard".to_string()];
                param
            },
            v3_param("color", "tint", json!("#ff8000")),
            v3_param("vec3", "offset", json!([0.0, 0.5, 1.0])),
        ];
        manifest.effect.inputs = vec![InputSpec {
            name: "blurred".to_string(),
            role: InputRole::Image,
            required: true,
            description: "Blurred frame".to_string(),
        }];
        manifest.effect.output = Some(OutputSpec {
            formats: vec![OutputFormat::Rgba8, OutputFormat::Rgba32f],
            dimensions: OutputDimensions::Same,
        });
        manifest.effect.presets = vec![PresetSpec {
            name: "soft".to_string(),
            description: String::new(),
            params: serde_json::from_value(json!({ "intensity": 0.5, "mode": 0 }))
                .expect("preset params"),
        }];
        manifest
    }

    #[test]
    fn accepts_and_round_trips_valid_metadata() {
        let manifest = valid_manifest();
        manifest.validate().expect("valid metadata");
        let json = serde_json::to_string(&manifest).expect("serialize metadata");
        let parsed = PluginManifest::from_json(&json).expect("parse metadata");
        assert_eq!(manifest, parsed);

        let v3 = valid_v3_manifest();
        v3.validate().expect("valid v3 metadata");
        assert!(v3.is_abi_v2());
        assert!(!manifest.is_abi_v2());
        let json = serde_json::to_string(&v3).expect("serialize v3 metadata");
        let parsed = PluginManifest::from_json(&json).expect("parse v3 metadata");
        assert_eq!(v3, parsed);
    }

    #[test]
    fn validates_v3_audio_media_and_legacy_defaults() {
        let default = valid_v3_manifest();
        assert_eq!(default.effect.media, EffectMedia::Image);
        let json = serde_json::to_string(&default).expect("serialize image metadata");
        assert!(!json.contains("\"media\""));

        let mut audio = valid_v3_manifest();
        audio.effect.media = EffectMedia::Audio;
        audio.effect.inputs.clear();
        // Output is ignored for audio manifests, even when invalid for image.
        audio.effect.output = Some(OutputSpec {
            formats: Vec::new(),
            dimensions: OutputDimensions::Same,
        });
        audio.validate().expect("valid audio metadata");
        let json = serde_json::to_string(&audio).expect("serialize audio metadata");
        assert!(json.contains("\"media\":\"audio\""));
        let parsed = PluginManifest::from_json(&json).expect("parse audio metadata");
        assert_eq!(parsed.effect.media, EffectMedia::Audio);
        assert_eq!(parsed.effect.output, audio.effect.output);

        let mut with_inputs = valid_v3_manifest();
        with_inputs.effect.media = EffectMedia::Audio;
        let error = with_inputs.validate().expect_err("audio inputs rejected");
        assert!(error.to_string().contains("input"));

        let mut legacy_audio = valid_manifest();
        legacy_audio.effect.media = EffectMedia::Audio;
        let error = legacy_audio.validate().expect_err("v2 audio rejected");
        assert!(error.to_string().contains("audio"));

        let raw = serde_json::to_string(&default).expect("metadata json");
        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("value");
        value["effect"]["media"] = json!("video");
        assert!(PluginManifest::from_json(&value.to_string()).is_err());
        value["effect"]["media"] = json!(3);
        assert!(PluginManifest::from_json(&value.to_string()).is_err());
        value["effect"].as_object_mut().expect("effect object").remove("media");
        let image = PluginManifest::from_json(&value.to_string()).expect("default image media");
        assert_eq!(image.effect.media, EffectMedia::Image);

        let mut legacy_value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&valid_manifest()).expect("legacy json"))
                .expect("legacy value");
        legacy_value["effect"]["media"] = json!("audio");
        let error = PluginManifest::from_json(&legacy_value.to_string())
            .expect_err("v2 audio json rejected");
        assert!(error.to_string().contains("audio"));
    }

    #[test]
    fn validates_v3_fuel_limit_defaults_bounds_and_v2_rejection() {
        let default = valid_v3_manifest();
        assert_eq!(default.effect.fuel_limit, None);
        let json = serde_json::to_string(&default).expect("serialize default fuel_limit");
        assert!(!json.contains("fuel_limit"));

        let mut with_limit = valid_v3_manifest();
        with_limit.effect.fuel_limit = Some(MAX_EFFECT_FUEL_LIMIT);
        with_limit.validate().expect("max v3 fuel_limit accepted");
        let json = serde_json::to_string(&with_limit).expect("serialize fuel_limit");
        assert!(json.contains("\"fuel_limit\":16000000000"));
        let parsed = PluginManifest::from_json(&json).expect("parse fuel_limit");
        assert_eq!(parsed.effect.fuel_limit, Some(MAX_EFFECT_FUEL_LIMIT));

        let mut minimum = valid_v3_manifest();
        minimum.effect.fuel_limit = Some(MIN_EFFECT_FUEL_LIMIT);
        minimum.validate().expect("minimum v3 fuel_limit accepted");

        for invalid in [0, 1, MIN_EFFECT_FUEL_LIMIT - 1, MAX_EFFECT_FUEL_LIMIT + 1] {
            let mut manifest = valid_v3_manifest();
            manifest.effect.fuel_limit = Some(invalid);
            let error = manifest
                .validate()
                .expect_err("invalid v3 fuel_limit rejected");
            assert_eq!(error.code(), "plugin.invalid");
            assert!(error.to_string().contains("effect.fuel_limit"));
        }

        let raw = serde_json::to_string(&valid_v3_manifest()).expect("v3 json");
        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("v3 value");
        value["effect"]["fuel_limit"] = json!(0);
        let error = PluginManifest::from_json(&value.to_string())
            .expect_err("zero fuel_limit json rejected");
        assert_eq!(error.code(), "plugin.invalid");
        assert!(error.to_string().contains("effect.fuel_limit"));
        value["effect"]["fuel_limit"] = json!(-1);
        assert!(PluginManifest::from_json(&value.to_string()).is_err());
        value["effect"].as_object_mut().expect("effect object").remove("fuel_limit");

        let mut legacy = valid_manifest();
        legacy.effect.fuel_limit = Some(1_000_000);
        let error = legacy.validate().expect_err("v2 fuel_limit rejected");
        assert_eq!(error.code(), "plugin.invalid");
        assert!(error
            .to_string()
            .contains("ninocut.plugin/v2") && error.to_string().contains("fuel_limit"));

        let legacy_raw = serde_json::to_string(&valid_manifest()).expect("v2 json");
        let mut legacy_value: serde_json::Value =
            serde_json::from_str(&legacy_raw).expect("v2 value");
        legacy_value["effect"]["fuel_limit"] = json!(1_000_000);
        let error = PluginManifest::from_json(&legacy_value.to_string())
            .expect_err("v2 manifest json with fuel_limit rejected");
        assert_eq!(error.code(), "plugin.invalid");
        assert!(error.to_string().contains("fuel_limit"));
    }

    #[test]
    fn validates_v3_state_bytes_defaults_limits_and_v2_rejection() {
        let default = valid_v3_manifest();
        assert_eq!(default.effect.state_bytes, 0);
        let json = serde_json::to_string(&default).expect("serialize default state");
        assert!(!json.contains("state_bytes"));

        let mut image = valid_v3_manifest();
        image.effect.state_bytes = MAX_STATE_BYTES;
        image.validate().expect("max v3 image state accepted");
        let json = serde_json::to_string(&image).expect("serialize state bytes");
        assert!(json.contains("\"state_bytes\":1048576"));
        let parsed = PluginManifest::from_json(&json).expect("parse state bytes");
        assert_eq!(parsed.effect.state_bytes, MAX_STATE_BYTES);

        let mut audio = valid_v3_manifest();
        audio.effect.media = EffectMedia::Audio;
        audio.effect.inputs.clear();
        audio.effect.state_bytes = 64;
        audio.validate().expect("v3 audio state accepted");

        let raw = serde_json::to_string(&valid_manifest()).expect("legacy json");
        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("legacy value");
        value["effect"]["state_bytes"] = json!(MAX_STATE_BYTES + 1);
        let error = PluginManifest::from_json(&value.to_string())
            .expect_err("state_bytes above limit rejected");
        assert!(error.to_string().contains("state_bytes"));

        value["effect"]["state_bytes"] = json!(4);
        let error = PluginManifest::from_json(&value.to_string())
            .expect_err("v2 nonzero state_bytes rejected");
        assert!(error.to_string().contains("v2") && error.to_string().contains("state_bytes"));

        value["effect"]["state_bytes"] = json!(-1);
        assert!(PluginManifest::from_json(&value.to_string()).is_err());

        value["effect"]["state_bytes"] = json!(0);
        let legacy = PluginManifest::from_json(&value.to_string())
            .expect("v2 default state_bytes accepted");
        assert_eq!(legacy.effect.state_bytes, 0);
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
        value["type"] = json!("renderer");
        assert!(PluginManifest::from_json(&value.to_string()).is_err());

        let mut value: serde_json::Value = serde_json::from_str(&raw).expect("value");
        value["capabilities"] = json!(["effect"]);
        assert!(PluginManifest::from_json(&value.to_string()).is_err());

        let mut legacy = valid_manifest();
        legacy.effect.inputs.push(InputSpec {
            name: "mask".to_string(),
            role: InputRole::Matte,
            required: false,
            description: String::new(),
        });
        assert!(legacy.validate().is_err());

        let mut legacy = valid_manifest();
        legacy.skills.push("SKILL.md".to_string());
        assert!(legacy.validate().is_err());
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
        manifest.effect.params = (0..65).map(|index| float_param(&format!("p{index}"), "0.0")).collect();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].name = "1bad".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].param_type = "int".to_string();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].default = json!("bad");
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params[0].min = Some(2.0);
        manifest.effect.params[0].max = Some(1.0);
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.effect.params.push(float_param("brightness", "0.5"));
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn packs_json_and_default_params_as_little_endian_f32() {
        let mut manifest = valid_manifest();
        manifest.effect.params = vec![
            float_param("brightness", "0.25"),
            float_param("contrast", "1.0"),
        ];
        let defaults = manifest.default_params_bytes();
        assert_eq!(defaults.len(), 8);
        assert_eq!(&defaults[..4], &0.25f32.to_le_bytes());
        assert_eq!(&defaults[4..], &1.0f32.to_le_bytes());

        let packed = manifest
            .encode_params_json(r#"{"brightness":0.5}"#)
            .expect("pack params");
        assert_eq!(&packed[..4], &0.5f32.to_le_bytes());
        assert_eq!(&packed[4..], &1.0f32.to_le_bytes());

        let params = manifest.compile_params("", None).expect("compile defaults");
        assert!(!params.is_animated());
        assert_eq!(params.bytes_at(10), defaults);

        assert!(manifest.encode_params_json(r#"{"missing":1}"#).is_err());
        assert!(manifest.encode_params_json(r#"{"brightness":"high"}"#).is_err());
        assert!(manifest.encode_params_json(r#"[1,2]"#).is_err());
        assert!(manifest.encode_params_json(r#"{not json"#).is_err());
    }

    #[test]
    fn validates_v3_skills_inputs_outputs_and_defaults() {
        valid_v3_manifest().validate().expect("valid v3");
        for path in [
            "SKILL.md",
            "skills/glow/SKILL.md",
            "skills/a-1/SKILL.md",
        ] {
            assert!(validate_skill_path(path).is_ok(), "{path}");
        }
        for path in [
            "../SKILL.md",
            "skills/../SKILL.md",
            "skills/Bad/SKILL.md",
            "skills/glow/other.md",
            "skills\\glow\\SKILL.md",
            "/SKILL.md",
            "skills/-bad/SKILL.md",
        ] {
            assert!(validate_skill_path(path).is_err(), "{path}");
        }
        let mut manifest = valid_v3_manifest();
        manifest.skills = (0..17).map(|_| "SKILL.md".to_string()).collect();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.inputs[0].name = "source".to_string();
        assert!(manifest.validate().is_err());
        let mut manifest = valid_v3_manifest();
        manifest.effect.inputs.push(InputSpec {
            name: "prev2".to_string(),
            role: InputRole::PreviousFrame,
            required: false,
            description: String::new(),
        });
        manifest.effect.inputs.push(InputSpec {
            name: "prev3".to_string(),
            role: InputRole::PreviousFrame,
            required: false,
            description: String::new(),
        });
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.output = Some(OutputSpec {
            formats: Vec::new(),
            dimensions: OutputDimensions::Custom,
        });
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("float", "bad", json!(1.5)));
        manifest.effect.params.last_mut().expect("param").min = Some(2.0);
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("int", "count", json!(1.5)));
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("enum", "broken", json!("soft")));
        manifest.effect.params.last_mut().expect("param").options = Vec::new();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("bool", "flag", json!(true)));
        manifest.effect.params.last_mut().expect("param").min = Some(0.0);
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("curve", "c", json!([[0.0, 0.0], [1.0, 1.0]])));
        manifest.effect.params.last_mut().expect("param").default = json!([[1.0, 0.0], [0.0, 1.0]]);
        assert!(manifest.validate().is_err());

        let mut manifest = valid_v3_manifest();
        manifest.effect.params.push(v3_param("path", "p", json!([[0.0, 0.0]])));
        manifest.validate().expect("valid path param");

        let mut complex = valid_v3_manifest();
        complex.effect.params.push(v3_param(
            "curve",
            "cv",
            json!([[0.0, 0.0], [1.0, 1.0]]),
        ));
        complex.validate().expect("valid complex param");
        assert!(complex
            .compile_params(
                r#"{"cv": {"keyframes": [{"frame": 0, "value": [[0.0, 0.0], [1.0, 1.0]]}]}}"#,
                None,
            )
            .is_err());
    }

    #[test]
    fn encodes_v3_typed_param_layouts() {
        let mut manifest = valid_v3_manifest();
        manifest.effect.params = vec![
            v3_param("float", "f", json!(1.5)),
            v3_param("int", "i", json!(-3)),
            v3_param("bool", "b", json!(true)),
            {
                let mut p = v3_param("enum", "e", json!("b"));
                p.options = vec!["a".to_string(), "b".to_string()];
                p
            },
            v3_param("color", "c", json!("#ff0000")),
            v3_param("vec2", "v2", json!([1.0, 2.0])),
            v3_param("vec3", "v3", json!([1.0, 2.0, 3.0])),
            v3_param("vec4", "v4", json!([1.0, 2.0, 3.0, 4.0])),
            v3_param("curve", "cv", json!([[0.0, 0.0], [1.0, 2.0]])),
            v3_param("gradient", "gr", json!([
                {"position": 0.0, "color": "#000000"},
                {"position": 1.0, "color": "#ffffff"}
            ])),
            v3_param("lut", "lu", json!("identity")),
            v3_param("matrix", "mx", json!([
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0]
            ])),
            v3_param("path", "pa", json!([[0.25, 0.5]])),
        ];
        manifest.effect.presets.clear();
        manifest.validate().expect("valid typed manifest");
        let bytes = manifest.default_params_bytes();
        assert_eq!(bytes.len(), 1968);
        assert_eq!(&bytes[0..4], &1.5f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &(-3i32).to_le_bytes());
        assert_eq!(&bytes[8..12], &1u32.to_le_bytes());
        assert_eq!(&bytes[12..16], &1u32.to_le_bytes());
        assert_eq!(&bytes[16..20], &1.0f32.to_le_bytes());
        assert_eq!(&bytes[20..24], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[24..28], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[28..32], &1.0f32.to_le_bytes());
        let curve_offset = 4 + 4 + 4 + 4 + 16 + 8 + 12 + 16;
        assert_eq!(&bytes[curve_offset..curve_offset + 4], &2u32.to_le_bytes());
        let path_offset = curve_offset + 132 + 164 + 1024 + 64;
        assert_eq!(&bytes[path_offset..path_offset + 4], &1u32.to_le_bytes());
        assert_eq!(&bytes[path_offset + 4..path_offset + 8], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[path_offset + 8..path_offset + 12], &0.5f32.to_le_bytes());
        assert_eq!(bytes.len(), path_offset + 4 + 64 * 8);
    }

    #[test]
    fn compiles_typed_overrides_presets_and_animation() {
        let mut manifest = valid_v3_manifest();
        manifest.effect.params = vec![
            {
                let mut p = float_param("amount", "0.0");
                p.min = Some(0.0);
                p.max = Some(2.0);
                p
            },
            {
                let mut p = v3_param("enum", "mode", json!("soft"));
                p.options = vec!["soft".to_string(), "hard".to_string()];
                p
            },
            v3_param("color", "tint", json!([0.0, 0.0, 0.0, 1.0])),
            {
                let mut p = v3_param("int", "count", json!(0));
                p.min = Some(0.0);
                p.max = Some(10.0);
                p
            },
            {
                let mut p = v3_param("bool", "flag", json!(false));
                p.animatable = false;
                p
            },
            v3_param("vec2", "offset", json!([0.0, 0.0])),
        ];
        manifest.effect.presets = vec![PresetSpec {
            name: "warm".to_string(),
            description: String::new(),
            params: serde_json::from_value(json!({
                "amount": 0.5,
                "mode": "hard",
                "tint": {"x": 1.0, "y": 0.5, "z": 0.25},
                "offset": [1.0, 2.0]
            }))
            .expect("preset"),
        }];
        manifest.validate().expect("valid manifest");

        let preset = manifest
            .compile_params("", Some("warm"))
            .expect("compile preset");
        assert!(!preset.is_animated());
        let bytes = preset.bytes_at(0);
        assert_eq!(&bytes[0..4], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &1u32.to_le_bytes());
        assert_eq!(&bytes[8..12], &1.0f32.to_le_bytes());
        assert_eq!(&bytes[12..16], &0.5f32.to_le_bytes());
        assert_eq!(&bytes[16..20], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[20..24], &1.0f32.to_le_bytes());

        let overridden = manifest
            .compile_params(r#"{"mode":0,"offset":{"x":3.0,"y":4.0}}"#, Some("warm"))
            .expect("compile overrides");
        let bytes = overridden.bytes_at(0);
        assert_eq!(&bytes[4..8], &0u32.to_le_bytes());
        assert_eq!(&bytes[32..36], &3.0f32.to_le_bytes());
        assert_eq!(&bytes[36..40], &4.0f32.to_le_bytes());

        let animated = manifest
            .compile_params(
                r##"{
                    "amount": {"keyframes": [{"frame": 0, "value": 0.0}, {"frame": 10, "value": 2.0}], "interpolation": "linear"},
                    "count": {"keyframes": [{"frame": 0, "value": 0}, {"frame": 4, "value": 9}]},
                    "mode": {"keyframes": [{"frame": 0, "value": 0}, {"frame": 1, "value": 1}]},
                    "tint": {"keyframes": [{"frame": 0, "value": "#000000"}, {"frame": 2, "value": "#ffffff"}], "interpolation": "step"}
                }"##,
                None,
            )
            .expect("compile animation");
        assert!(animated.is_animated());
        assert_eq!(&animated.bytes_at(5)[0..4], &1.0f32.to_le_bytes());
        let frame3 = animated.bytes_at(3);
        assert_eq!(&frame3[4..8], &1u32.to_le_bytes());
        assert_eq!(&frame3[8..12], &1.0f32.to_le_bytes());
        let frame1 = animated.bytes_at(1);
        assert_eq!(&frame1[4..8], &1u32.to_le_bytes());
        assert_eq!(&frame1[8..12], &0.0f32.to_le_bytes());
        assert_eq!(&frame1[24..28], &2i32.to_le_bytes());
        let frame4 = animated.bytes_at(4);
        assert_eq!(&frame4[24..28], &9i32.to_le_bytes());
        // count at frame 3 of 0 -> 9 (frames 0..4): 6.75 rounds to 7.
        assert_eq!(&frame3[24..28], &7i32.to_le_bytes());

        let eased = manifest
            .compile_params(
                r#"{"amount": {"keyframes": [{"frame": 0, "value": 0.0}, {"frame": 10, "value": 2.0}], "interpolation": "ease"}}"#,
                None,
            )
            .expect("ease");
        assert_eq!(&eased.bytes_at(5)[0..4], &1.0f32.to_le_bytes());
        let eased_bytes = eased.bytes_at(2);
        let eased_value =
            f32::from_le_bytes(eased_bytes[0..4].try_into().expect("4 bytes"));
        assert!((eased_value - 0.208).abs() < 1e-5);

        let static_default = manifest.compile_params("", None).expect("defaults");
        assert_eq!(&static_default.bytes_at(99)[0..4], &0.0f32.to_le_bytes());
        assert!(!static_default.is_animated());

        assert!(manifest.compile_params(r#"{"amount": 3.0}"#, None).is_err());
        assert!(manifest.compile_params(r#"{"mode": 9}"#, None).is_err());
        assert!(manifest.compile_params(r#"{"flag": {"keyframes": [{"frame": 0, "value": true}]}}"#, None).is_err());
        assert!(manifest.compile_params(r#"{"amount": {"keyframes": [{"frame": 1, "value": 0}, {"frame": 1, "value": 1}]}}"#, None).is_err());
        assert!(manifest.compile_params(r#"{"amount": {"keyframes": [{"frame": 0, "value": 0}], "interpolation": "cubic"}}"#, None).is_err());
        assert!(manifest.compile_params("{}", Some("missing")).is_err());
        assert!(manifest.compile_params(r#"{"missing": 1}"#, None).is_err());
    }

    #[test]
    fn validates_wasm_header() {
        assert!(validate_wasm_header(b"\0asm\x01\0\0\0").is_ok());
        assert!(validate_wasm_header(b"fake wasm").is_err());
        assert!(validate_wasm_header(b"\0asm\x02\0\0\0").is_err());
        assert!(validate_wasm_header(b"\0asm").is_err());
    }
}





