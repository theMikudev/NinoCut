//! Validation of root `marketplace.json` metadata (`ninocut.plugin/v2` and `ninocut.plugin/v3`).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::error::BuildError;

pub const PLUGIN_SCHEMA: &str = "ninocut.plugin/v2";
pub const PLUGIN_SCHEMA_V2: &str = "ninocut.plugin/v2";
pub const PLUGIN_SCHEMA_V3: &str = "ninocut.plugin/v3";
pub const MAX_PARAMS: usize = 64;
pub const MAX_PARAMS_V3: usize = 256;
pub const MAX_INPUTS: usize = 16;
pub const MAX_SKILLS: usize = 16;
pub const MAX_STATE_BYTES: u32 = 1_048_576;
pub const MIN_FUEL_LIMIT: u64 = 10_000;
pub const MAX_FUEL_LIMIT: u64 = 16_000_000_000;
const MAX_ID_BYTES: usize = 128;

/// Media kind compiled by the builder for a v3 effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectMedia {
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
    pub media: EffectMedia,
    pub state_bytes: u32,
    pub fuel_limit: Option<u64>,
    pub params: Vec<EffectParam>,
    pub schema: String,
    pub skills: Vec<String>,
    pub inputs: Vec<EffectInput>,
    pub output: EffectOutput,
    pub presets: Vec<EffectPreset>,
}

/// Supported typed effect parameter kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Float,
    Int,
    Bool,
    Enum,
    Color,
    Vec2,
    Vec3,
    Vec4,
    Curve,
    Gradient,
    Lut,
    Matrix,
    Path,
}

impl ParamKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Float => "float",
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Enum => "enum",
            Self::Color => "color",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
            Self::Curve => "curve",
            Self::Gradient => "gradient",
            Self::Lut => "lut",
            Self::Matrix => "matrix",
            Self::Path => "path",
        }
    }

    #[must_use]
    pub const fn encoded_size(self) -> usize {
        match self {
            Self::Float | Self::Int | Self::Bool | Self::Enum => 4,
            Self::Color | Self::Vec4 => 16,
            Self::Vec2 => 8,
            Self::Vec3 => 12,
            Self::Curve => 132,
            Self::Gradient => 164,
            Self::Lut => 1024,
            Self::Matrix => 64,
            Self::Path => 516,
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "float" => Self::Float,
            "int" => Self::Int,
            "bool" => Self::Bool,
            "enum" => Self::Enum,
            "color" => Self::Color,
            "vec2" => Self::Vec2,
            "vec3" => Self::Vec3,
            "vec4" => Self::Vec4,
            "curve" => Self::Curve,
            "gradient" => Self::Gradient,
            "lut" => Self::Lut,
            "matrix" => Self::Matrix,
            "path" => Self::Path,
            _ => return None,
        })
    }
}

/// One gradient color stop.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientStop {
    pub position: f32,
    pub color: [f32; 4],
}

/// Parsed typed default value for a parameter.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Enum(String),
    Color([f32; 4]),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Curve(Vec<[f32; 2]>),
    Gradient(Vec<GradientStop>),
    Lut(Vec<[f32; 4]>),
    Matrix([f32; 16]),
    Path(Vec<[f32; 2]>),
}

/// One declared effect parameter in declaration order.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectParam {
    pub name: String,
    pub default: f32,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub description: String,
    pub kind: ParamKind,
    pub default_value: ParamValue,
    pub label: String,
    pub group: String,
    pub unit: String,
    pub ui: String,
    pub animatable: bool,
    pub options: Vec<String>,
}

impl EffectParam {
    /// Encodes this parameter's default value into its fixed ABI v2 slot.
    #[must_use]
    pub fn default_encoded_bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.kind.encoded_size()];
        match &self.default_value {
            ParamValue::Float(value) => write_f32(&mut out, 0, *value),
            ParamValue::Int(value) => out[0..4].copy_from_slice(&value.to_le_bytes()),
            ParamValue::Bool(value) => {
                out[0..4].copy_from_slice(&u32::from(*value).to_le_bytes());
            }
            ParamValue::Enum(option) => {
                let index = self
                    .options
                    .iter()
                    .position(|candidate| candidate == option)
                    .unwrap_or(0) as u32;
                out[0..4].copy_from_slice(&index.to_le_bytes());
            }
            ParamValue::Color(components)
            | ParamValue::Vec4(components) => {
                for (index, component) in components.iter().enumerate() {
                    write_f32(&mut out, index * 4, *component);
                }
            }
            ParamValue::Vec2(components) => {
                for (index, component) in components.iter().enumerate() {
                    write_f32(&mut out, index * 4, *component);
                }
            }
            ParamValue::Vec3(components) => {
                for (index, component) in components.iter().enumerate() {
                    write_f32(&mut out, index * 4, *component);
                }
            }
            ParamValue::Curve(points) => {
                out[0..4].copy_from_slice(&(points.len() as u32).to_le_bytes());
                for (index, point) in points.iter().enumerate() {
                    write_f32(&mut out, 4 + index * 8, point[0]);
                    write_f32(&mut out, 4 + index * 8 + 4, point[1]);
                }
            }
            ParamValue::Gradient(stops) => {
                out[0..4].copy_from_slice(&(stops.len() as u32).to_le_bytes());
                for (index, stop) in stops.iter().enumerate() {
                    let base = 4 + index * 20;
                    write_f32(&mut out, base, stop.position);
                    for (channel, component) in stop.color.iter().enumerate() {
                        write_f32(&mut out, base + 4 + channel * 4, *component);
                    }
                }
            }
            ParamValue::Lut(entries) => {
                for (index, entry) in entries.iter().enumerate() {
                    for (channel, component) in entry.iter().enumerate() {
                        write_f32(&mut out, index * 16 + channel * 4, *component);
                    }
                }
            }
            ParamValue::Matrix(values) => {
                for (index, value) in values.iter().enumerate() {
                    write_f32(&mut out, index * 4, *value);
                }
            }
            ParamValue::Path(points) => {
                out[0..4].copy_from_slice(&(points.len() as u32).to_le_bytes());
                for (index, point) in points.iter().enumerate() {
                    write_f32(&mut out, 4 + index * 8, point[0]);
                    write_f32(&mut out, 4 + index * 8 + 4, point[1]);
                }
            }
        }
        out
    }
}

fn write_f32(out: &mut [u8], offset: usize, value: f32) {
    if let Some(slot) = out.get_mut(offset..offset + 4) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

/// Declared extra effect input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectInput {
    pub name: String,
    pub role: InputRole,
    pub required: bool,
    pub description: String,
}

/// Allowed extra input roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "image" => Self::Image,
            "matte" => Self::Matte,
            "map" => Self::Map,
            "background" => Self::Background,
            "previous_frame" => Self::PreviousFrame,
            "next_frame" => Self::NextFrame,
            "data" => Self::Data,
            _ => return None,
        })
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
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
    pub const fn is_image(self) -> bool {
        matches!(self, Self::Image | Self::Matte | Self::Map | Self::Background)
    }
}

/// Supported final output pixel formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Rgba8,
    Rgba32f,
}

/// Output dimension declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputDimensions {
    Same,
    Custom,
}

/// Declared output capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectOutput {
    pub formats: Vec<OutputFormat>,
    pub dimensions: OutputDimensions,
}

impl Default for EffectOutput {
    fn default() -> Self {
        Self {
            formats: vec![OutputFormat::Rgba8],
            dimensions: OutputDimensions::Same,
        }
    }
}

/// One declared effect preset with validated parameter overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectPreset {
    pub name: String,
    pub description: String,
    pub params: BTreeMap<String, ParamValue>,
}

impl EffectMetadata {
    /// Schema string declared by the manifest.
    #[must_use]
    pub fn is_v3(&self) -> bool {
        self.schema == PLUGIN_SCHEMA_V3
    }

    /// Concatenated default parameter values in ABI v2 declaration-order layout.
    #[must_use]
    pub fn default_params_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for param in &self.params {
            out.extend_from_slice(&param.default_encoded_bytes());
        }
        out
    }
}

#[derive(Debug, Deserialize)]
struct RawManifestV2 {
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
    #[serde(default)]
    skills: Option<Vec<String>>,
    effect: RawEffectV2,
}

#[derive(Debug, Deserialize)]
struct RawEffectV2 {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    media: Option<serde_json::Value>,
    #[serde(default)]
    state_bytes: Option<serde_json::Value>,
    #[serde(default)]
    fuel_limit: Option<serde_json::Value>,
    #[serde(default)]
    params: Vec<RawParamV2>,
}

#[derive(Debug, Deserialize)]
struct RawParamV2 {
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

#[derive(Debug, Deserialize)]
struct SchemaProbe {
    schema: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifestV3 {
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
    #[serde(default)]
    skills: Option<Vec<String>>,
    effect: RawEffectV3,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEffectV3 {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    media: Option<serde_json::Value>,
    #[serde(default)]
    state_bytes: Option<serde_json::Value>,
    #[serde(default)]
    fuel_limit: Option<serde_json::Value>,
    #[serde(default)]
    params: Vec<RawParamV3>,
    #[serde(default)]
    inputs: Option<Vec<RawInputV3>>,
    #[serde(default)]
    output: Option<RawOutputV3>,
    #[serde(default)]
    presets: Option<Vec<RawPresetV3>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParamV3 {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    default: serde_json::Value,
    #[serde(default)]
    min: Option<serde_json::Value>,
    #[serde(default)]
    max: Option<serde_json::Value>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    ui: String,
    #[serde(default)]
    animatable: Option<bool>,
    #[serde(default)]
    options: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInputV3 {
    name: String,
    role: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOutputV3 {
    #[serde(default)]
    formats: Option<Vec<String>>,
    #[serde(default)]
    dimensions: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPresetV3 {
    name: String,
    #[serde(default)]
    description: String,
    params: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGradientStop {
    position: serde_json::Value,
    color: serde_json::Value,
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

fn parse_media(
    value: Option<&serde_json::Value>,
    schema: &str,
) -> Result<EffectMedia, BuildError> {
    let Some(value) = value else {
        return Ok(EffectMedia::Image);
    };
    let serde_json::Value::String(text) = value else {
        return Err(metadata_error(
            "effect.media must be a string (`image` or `audio`)",
        ));
    };
    match text.as_str() {
        "image" => Ok(EffectMedia::Image),
        "audio" if schema == PLUGIN_SCHEMA_V3 => Ok(EffectMedia::Audio),
        "audio" => Err(metadata_error(
            "plugin schema `ninocut.plugin/v2` only supports image effects; use `ninocut.plugin/v3` for audio",
        )),
        other => Err(metadata_error(format!(
            "effect.media `{other}` is not supported; expected `image` or `audio`"
        ))),
    }
}

fn parse_state_bytes(
    value: Option<&serde_json::Value>,
    schema: &str,
) -> Result<u32, BuildError> {
    let Some(value) = value else {
        return Ok(0);
    };
    let Some(number) = value.as_u64() else {
        return Err(metadata_error(
            "effect.state_bytes must be an unsigned integer",
        ));
    };
    if number > u64::from(MAX_STATE_BYTES) {
        return Err(metadata_error(format!(
            "effect.state_bytes ({number}) exceeds the maximum of {MAX_STATE_BYTES} bytes (1 MiB)"
        )));
    }
    let bytes = number as u32;
    if schema != PLUGIN_SCHEMA_V3 && bytes != 0 {
        return Err(metadata_error(
            "plugin schema `ninocut.plugin/v2` does not support `effect.state_bytes`",
        ));
    }
    Ok(bytes)
}

fn parse_fuel_limit(
    value: Option<&serde_json::Value>,
    schema: &str,
) -> Result<Option<u64>, BuildError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if schema != PLUGIN_SCHEMA_V3 {
        return Err(metadata_error(
            "plugin schema `ninocut.plugin/v2` does not support `effect.fuel_limit`",
        ));
    }
    let Some(number) = value.as_u64() else {
        return Err(metadata_error(
            "effect.fuel_limit must be an unsigned integer",
        ));
    };
    if !(MIN_FUEL_LIMIT..=MAX_FUEL_LIMIT).contains(&number) {
        return Err(metadata_error(format!(
            "effect.fuel_limit ({number}) must be in {MIN_FUEL_LIMIT}..={MAX_FUEL_LIMIT}"
        )));
    }
    Ok(Some(number))
}

/// Parses and validates `marketplace.json` for schema v2 or v3.
pub fn parse_metadata(source: &str) -> Result<EffectMetadata, BuildError> {
    let probe: SchemaProbe = serde_json::from_str(source).map_err(json_error)?;
    match probe.schema.as_str() {
        PLUGIN_SCHEMA_V2 => parse_metadata_v2(source),
        PLUGIN_SCHEMA_V3 => parse_metadata_v3(source),
        other => Err(metadata_error(format!(
            "unsupported schema `{other}`; expected `{PLUGIN_SCHEMA_V2}` or `{PLUGIN_SCHEMA_V3}`"
        ))),
    }
}

fn json_error(error: serde_json::Error) -> BuildError {
    BuildError::at(
        "invalid_metadata",
        "marketplace.json",
        Some(error.line()),
        Some(error.column()),
        format!("invalid marketplace.json: {error}"),
    )
}

fn parse_metadata_v2(source: &str) -> Result<EffectMetadata, BuildError> {
    let raw: RawManifestV2 = serde_json::from_str(source).map_err(json_error)?;
    if raw.schema != PLUGIN_SCHEMA_V2 {
        return Err(metadata_error(format!(
            "unsupported schema `{}`; expected `{PLUGIN_SCHEMA_V2}`",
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
    let _media = parse_media(raw.effect.media.as_ref(), PLUGIN_SCHEMA_V2)?;
    let state_bytes = parse_state_bytes(raw.effect.state_bytes.as_ref(), PLUGIN_SCHEMA_V2)?;
    let fuel_limit = parse_fuel_limit(raw.effect.fuel_limit.as_ref(), PLUGIN_SCHEMA_V2)?;
    if raw.effect.params.len() > MAX_PARAMS {
        return Err(metadata_error(format!(
            "effect declares {} parameters; at most {MAX_PARAMS} are allowed",
            raw.effect.params.len()
        )));
    }
    let skills = match raw.skills {
        Some(skills) => validate_skills(&skills)?,
        None => Vec::new(),
    };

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
            kind: ParamKind::Float,
            default_value: ParamValue::Float(default),
            label: String::new(),
            group: String::new(),
            unit: String::new(),
            ui: String::new(),
            animatable: true,
            options: Vec::new(),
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
        media: EffectMedia::Image,
        state_bytes,
        fuel_limit,
        params,
        schema: raw.schema,
        skills,
        inputs: Vec::new(),
        output: EffectOutput::default(),
        presets: Vec::new(),
    })
}

fn parse_metadata_v3(source: &str) -> Result<EffectMetadata, BuildError> {
    let raw: RawManifestV3 = serde_json::from_str(source).map_err(json_error)?;
    if raw.schema != PLUGIN_SCHEMA_V3 {
        return Err(metadata_error(format!(
            "unsupported schema `{}`; expected `{PLUGIN_SCHEMA_V3}`",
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
    let media = parse_media(raw.effect.media.as_ref(), PLUGIN_SCHEMA_V3)?;
    let state_bytes = parse_state_bytes(raw.effect.state_bytes.as_ref(), PLUGIN_SCHEMA_V3)?;
    let fuel_limit = parse_fuel_limit(raw.effect.fuel_limit.as_ref(), PLUGIN_SCHEMA_V3)?;
    if raw.effect.params.len() > MAX_PARAMS_V3 {
        return Err(metadata_error(format!(
            "effect declares {} parameters; at most {MAX_PARAMS_V3} are allowed",
            raw.effect.params.len()
        )));
    }
    let skills = match raw.skills {
        Some(skills) => validate_skills(&skills)?,
        None => Vec::new(),
    };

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
        let kind = ParamKind::parse(&raw_param.kind).ok_or_else(|| {
            metadata_error(format!(
                "{label}.type `{}` is not a supported parameter type",
                raw_param.kind
            ))
        })?;
        let options = if kind == ParamKind::Enum {
            let raw_options = raw_param.options.as_ref().ok_or_else(|| {
                metadata_error(format!("{label}.options is required for enum parameters"))
            })?;
            if raw_options.is_empty() || raw_options.len() > 64 {
                return Err(metadata_error(format!(
                    "{label}.options must contain between 1 and 64 entries"
                )));
            }
            let mut seen: Vec<String> = Vec::new();
            for option in raw_options {
                if option.is_empty() {
                    return Err(metadata_error(format!(
                        "{label}.options entries must not be empty"
                    )));
                }
                if seen.iter().any(|existing| existing == option) {
                    return Err(metadata_error(format!(
                        "{label}.options contains duplicate `{option}`"
                    )));
                }
                seen.push(option.clone());
            }
            raw_options.clone()
        } else {
            if raw_param.options.is_some() {
                return Err(metadata_error(format!(
                    "{label}.options is only allowed for enum parameters"
                )));
            }
            Vec::new()
        };
        let default_value =
            parse_param_value(kind, &raw_param.default, &format!("{label}.default"), &options)?;
        let min = match raw_param.min {
            Some(value) => {
                if !matches!(kind, ParamKind::Float | ParamKind::Int) {
                    return Err(metadata_error(format!(
                        "{label}.min is only allowed for float and int parameters"
                    )));
                }
                Some(parse_number_f32(&value, &format!("{label}.min"))?)
            }
            None => None,
        };
        let max = match raw_param.max {
            Some(value) => {
                if !matches!(kind, ParamKind::Float | ParamKind::Int) {
                    return Err(metadata_error(format!(
                        "{label}.max is only allowed for float and int parameters"
                    )));
                }
                Some(parse_number_f32(&value, &format!("{label}.max"))?)
            }
            None => None,
        };
        let default_scalar = match &default_value {
            ParamValue::Float(value) => *value,
            ParamValue::Int(value) => *value as f32,
            ParamValue::Bool(value) => {
                if *value {
                    1.0
                } else {
                    0.0
                }
            }
            ParamValue::Enum(option) => options
                .iter()
                .position(|candidate| candidate == option)
                .unwrap_or(0) as f32,
            _ => 0.0,
        };
        if let (Some(min), Some(max)) = (min, max) {
            if min > max {
                return Err(metadata_error(format!(
                    "{label}.min ({min}) must not exceed {label}.max ({max})"
                )));
            }
        }
        if let Some(min) = min {
            if default_scalar < min {
                return Err(metadata_error(format!(
                    "{label}.default ({default_scalar}) is below {label}.min ({min})"
                )));
            }
        }
        if let Some(max) = max {
            if default_scalar > max {
                return Err(metadata_error(format!(
                    "{label}.default ({default_scalar}) is above {label}.max ({max})"
                )));
            }
        }
        params.push(EffectParam {
            name: raw_param.name,
            default: default_scalar,
            min,
            max,
            description: raw_param.description,
            kind,
            default_value,
            label: raw_param.label,
            group: raw_param.group,
            unit: raw_param.unit,
            ui: raw_param.ui,
            animatable: raw_param.animatable.unwrap_or(true),
            options,
        });
    }

    let inputs = if media.is_audio() {
        if raw
            .effect
            .inputs
            .as_ref()
            .is_some_and(|inputs| !inputs.is_empty())
        {
            return Err(metadata_error(
                "audio effects must not declare effect.inputs; inputs must be empty or omitted",
            ));
        }
        Vec::new()
    } else {
        parse_inputs(raw.effect.inputs)?
    };
    let output = if media.is_audio() {
        // `effect.output` is ignored for audio manifests.
        EffectOutput::default()
    } else {
        parse_output(raw.effect.output)?
    };
    let presets = parse_presets(raw.effect.presets, &params)?;

    Ok(EffectMetadata {
        id: raw.id,
        name: raw.name,
        description: raw.description,
        author: raw.author,
        license: raw.license,
        effect_name: raw.effect.name,
        effect_description: raw.effect.description,
        media,
        state_bytes,
        fuel_limit,
        params,
        schema: raw.schema,
        skills,
        inputs,
        output,
        presets,
    })
}

fn parse_inputs(raw: Option<Vec<RawInputV3>>) -> Result<Vec<EffectInput>, BuildError> {
    let raw = raw.unwrap_or_default();
    if raw.len() > MAX_INPUTS {
        return Err(metadata_error(format!(
            "effect declares {} inputs; at most {MAX_INPUTS} are allowed",
            raw.len()
        )));
    }
    let mut inputs: Vec<EffectInput> = Vec::with_capacity(raw.len());
    for (index, raw_input) in raw.into_iter().enumerate() {
        let label = format!("effect.inputs[{index}]");
        validate_param_name(&raw_input.name).map_err(|reason| {
            metadata_error(format!(
                "{label}.name `{}` is invalid: {reason}",
                raw_input.name
            ))
        })?;
        if raw_input.name == "source" {
            return Err(metadata_error(format!(
                "{label}.name must not be `source`; source is implicit input 0"
            )));
        }
        if inputs.iter().any(|existing| existing.name == raw_input.name) {
            return Err(metadata_error(format!(
                "{label} duplicates input name `{}`",
                raw_input.name
            )));
        }
        let role = InputRole::parse(&raw_input.role).ok_or_else(|| {
            metadata_error(format!(
                "{label}.role `{}` is not a supported input role",
                raw_input.role
            ))
        })?;
        if role == InputRole::PreviousFrame
            && inputs
                .iter()
                .any(|existing| existing.role == InputRole::PreviousFrame)
        {
            return Err(metadata_error(format!(
                "{label} declares a second previous_frame input"
            )));
        }
        if role == InputRole::NextFrame
            && inputs
                .iter()
                .any(|existing| existing.role == InputRole::NextFrame)
        {
            return Err(metadata_error(format!(
                "{label} declares a second next_frame input"
            )));
        }
        inputs.push(EffectInput {
            name: raw_input.name,
            role,
            required: raw_input.required,
            description: raw_input.description,
        });
    }
    Ok(inputs)
}

fn parse_output(raw: Option<RawOutputV3>) -> Result<EffectOutput, BuildError> {
    let Some(raw) = raw else {
        return Ok(EffectOutput::default());
    };
    let formats = match raw.formats {
        Some(raw_formats) => {
            if raw_formats.is_empty() {
                return Err(metadata_error("effect.output.formats must not be empty"));
            }
            let mut formats: Vec<OutputFormat> = Vec::new();
            for name in raw_formats {
                let format = match name.as_str() {
                    "rgba8" => OutputFormat::Rgba8,
                    "rgba32f" => OutputFormat::Rgba32f,
                    other => {
                        return Err(metadata_error(format!(
                            "effect.output.formats contains unsupported format `{other}`"
                        )));
                    }
                };
                if formats.contains(&format) {
                    return Err(metadata_error(format!(
                        "effect.output.formats contains duplicate `{name}`"
                    )));
                }
                formats.push(format);
            }
            formats
        }
        None => vec![OutputFormat::Rgba8],
    };
    let dimensions = match raw.dimensions.as_deref() {
        None | Some("same") => OutputDimensions::Same,
        Some("custom") => OutputDimensions::Custom,
        Some(other) => {
            return Err(metadata_error(format!(
                "effect.output.dimensions must be `same` or `custom`, found `{other}`"
            )));
        }
    };
    Ok(EffectOutput {
        formats,
        dimensions,
    })
}

fn parse_presets(
    raw: Option<Vec<RawPresetV3>>,
    params: &[EffectParam],
) -> Result<Vec<EffectPreset>, BuildError> {
    let raw = raw.unwrap_or_default();
    let mut presets: Vec<EffectPreset> = Vec::with_capacity(raw.len());
    for (index, raw_preset) in raw.into_iter().enumerate() {
        let label = format!("effect.presets[{index}]");
        if raw_preset.name.trim().is_empty() {
            return Err(metadata_error(format!("{label}.name must not be empty")));
        }
        if presets
            .iter()
            .any(|existing| existing.name == raw_preset.name)
        {
            return Err(metadata_error(format!(
                "{label} duplicates preset name `{}`",
                raw_preset.name
            )));
        }
        let mut values = BTreeMap::new();
        for (param_name, value) in raw_preset.params {
            let Some(param) = params.iter().find(|param| param.name == param_name) else {
                return Err(metadata_error(format!(
                    "{label}.params references unknown parameter `{param_name}`"
                )));
            };
            let parsed = parse_preset_value(
                param.kind,
                &value,
                &format!("{label}.params.{param_name}"),
                &param.options,
            )?;
            check_scalar_bounds(param, &parsed, &format!("{label}.params.{param_name}"))?;
            values.insert(param_name, parsed);
        }
        presets.push(EffectPreset {
            name: raw_preset.name,
            description: raw_preset.description,
            params: values,
        });
    }
    Ok(presets)
}

fn check_scalar_bounds(
    param: &EffectParam,
    value: &ParamValue,
    label: &str,
) -> Result<(), BuildError> {
    let scalar = match value {
        ParamValue::Float(value) => Some(*value),
        ParamValue::Int(value) => Some(*value as f32),
        _ => None,
    };
    if let Some(scalar) = scalar {
        if let Some(min) = param.min {
            if scalar < min {
                return Err(metadata_error(format!(
                    "{label} ({scalar}) is below minimum ({min})"
                )));
            }
        }
        if let Some(max) = param.max {
            if scalar > max {
                return Err(metadata_error(format!(
                    "{label} ({scalar}) is above maximum ({max})"
                )));
            }
        }
    }
    Ok(())
}

fn validate_skills(raw: &[String]) -> Result<Vec<String>, BuildError> {
    if raw.len() > MAX_SKILLS {
        return Err(metadata_error(format!(
            "skills declares {} entries; at most {MAX_SKILLS} are allowed",
            raw.len()
        )));
    }
    let mut skills = Vec::with_capacity(raw.len());
    for path in raw {
        validate_skill_path(path)?;
        if skills.iter().any(|existing: &String| existing == path) {
            return Err(metadata_error(format!(
                "skills contains duplicate path `{path}`"
            )));
        }
        skills.push(path.clone());
    }
    Ok(skills)
}

fn validate_skill_path(path: &str) -> Result<(), BuildError> {
    if path.is_empty() {
        return Err(metadata_error("skill path must not be empty"));
    }
    if path.contains('\0') || path.contains('\\') || path.contains(':') {
        return Err(metadata_error(format!(
            "skill path `{path}` must be a safe relative path without backslashes or prefixes"
        )));
    }
    if path.starts_with('/') || path.contains("..") {
        return Err(metadata_error(format!(
            "skill path `{path}` must be relative and must not contain `..`"
        )));
    }
    let valid = if path == "SKILL.md" {
        true
    } else if let Some(rest) = path.strip_prefix("skills/") {
        if let Some(slug) = rest.strip_suffix("/SKILL.md") {
            let mut chars = slug.chars();
            match chars.next() {
                Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => chars.all(
                    |character| {
                        character.is_ascii_lowercase()
                            || character.is_ascii_digit()
                            || character == '-'
                    },
                ),
                _ => false,
            }
        } else {
            false
        }
    } else {
        false
    };
    if !valid {
        return Err(metadata_error(format!(
            "skill path `{path}` must be `SKILL.md` or `skills/<slug>/SKILL.md`"
        )));
    }
    Ok(())
}

fn parse_param_value(
    kind: ParamKind,
    value: &serde_json::Value,
    label: &str,
    options: &[String],
) -> Result<ParamValue, BuildError> {
    match kind {
        ParamKind::Float => Ok(ParamValue::Float(parse_number_f32(value, label)?)),
        ParamKind::Int => {
            let integer = match value {
                serde_json::Value::Number(number) => number
                    .as_i64()
                    .ok_or_else(|| metadata_error(format!("{label} must be an integer")))?,
                _ => return Err(metadata_error(format!("{label} must be an integer"))),
            };
            let integer = i32::try_from(integer)
                .map_err(|_| metadata_error(format!("{label} is outside the i32 range")))?;
            Ok(ParamValue::Int(integer))
        }
        ParamKind::Bool => {
            let value = value
                .as_bool()
                .ok_or_else(|| metadata_error(format!("{label} must be a boolean")))?;
            Ok(ParamValue::Bool(value))
        }
        ParamKind::Enum => {
            let option = value
                .as_str()
                .ok_or_else(|| metadata_error(format!("{label} must be a string option")))?;
            if !options.iter().any(|candidate| candidate == option) {
                return Err(metadata_error(format!(
                    "{label} `{option}` is not one of the declared options"
                )));
            }
            Ok(ParamValue::Enum(option.to_string()))
        }
        ParamKind::Color => Ok(ParamValue::Color(parse_color(value, label)?)),
        ParamKind::Vec2 => {
            let values = parse_number_array::<2>(value, label)?;
            Ok(ParamValue::Vec2(values))
        }
        ParamKind::Vec3 => {
            let values = parse_number_array::<3>(value, label)?;
            Ok(ParamValue::Vec3(values))
        }
        ParamKind::Vec4 => {
            let values = parse_number_array::<4>(value, label)?;
            Ok(ParamValue::Vec4(values))
        }
        ParamKind::Curve => {
            let points = parse_pairs(value, label)?;
            if !(2..=16).contains(&points.len()) {
                return Err(metadata_error(format!(
                    "{label} must contain between 2 and 16 points"
                )));
            }
            check_non_decreasing(points.iter().map(|point| point[0]), label, "x")?;
            Ok(ParamValue::Curve(points))
        }
        ParamKind::Gradient => {
            let Some(array) = value.as_array() else {
                return Err(metadata_error(format!(
                    "{label} must be an array of gradient stops"
                )));
            };
            if !(2..=8).contains(&array.len()) {
                return Err(metadata_error(format!(
                    "{label} must contain between 2 and 8 stops"
                )));
            }
            let mut stops = Vec::with_capacity(array.len());
            for (index, stop_value) in array.iter().enumerate() {
                let stop_label = format!("{label}[{index}]");
                let raw_stop: RawGradientStop =
                    serde_json::from_value(stop_value.clone()).map_err(|error| {
                        metadata_error(format!("{stop_label} is invalid: {error}"))
                    })?;
                let position =
                    parse_number_f32(&raw_stop.position, &format!("{stop_label}.position"))?;
                if !(0.0..=1.0).contains(&position) {
                    return Err(metadata_error(format!(
                        "{stop_label}.position must be within 0..=1"
                    )));
                }
                let color = parse_color(&raw_stop.color, &format!("{stop_label}.color"))?;
                stops.push(GradientStop { position, color });
            }
            check_non_decreasing(stops.iter().map(|stop| stop.position), label, "position")?;
            Ok(ParamValue::Gradient(stops))
        }
        ParamKind::Lut => {
            if let Some(text) = value.as_str() {
                if text == "identity" {
                    let entries = (0..64)
                        .map(|index| {
                            let value = index as f32 / 63.0;
                            [value, value, value, 1.0]
                        })
                        .collect();
                    return Ok(ParamValue::Lut(entries));
                }
                return Err(metadata_error(format!(
                    "{label} must be `identity` or an array of 2..=64 colors"
                )));
            }
            let Some(array) = value.as_array() else {
                return Err(metadata_error(format!(
                    "{label} must be `identity` or an array of 2..=64 colors"
                )));
            };
            if !(2..=64).contains(&array.len()) {
                return Err(metadata_error(format!(
                    "{label} must contain between 2 and 64 colors"
                )));
            }
            let mut stops = Vec::with_capacity(array.len());
            for (index, entry) in array.iter().enumerate() {
                stops.push(parse_color(entry, &format!("{label}[{index}]"))?);
            }
            let entries = expand_lut(&stops);
            Ok(ParamValue::Lut(entries))
        }
        ParamKind::Matrix => {
            let Some(array) = value.as_array() else {
                return Err(metadata_error(format!(
                    "{label} must be an array of 16 numbers or a 4x4 matrix"
                )));
            };
            let mut values = [0.0f32; 16];
            if array.len() == 16 {
                for (index, entry) in array.iter().enumerate() {
                    values[index] = parse_number_f32(entry, &format!("{label}[{index}]"))?;
                }
            } else if array.len() == 4 {
                for (row, row_value) in array.iter().enumerate() {
                    let Some(row_array) = row_value.as_array() else {
                        return Err(metadata_error(format!(
                            "{label} must contain 4 rows of 4 numbers"
                        )));
                    };
                    if row_array.len() != 4 {
                        return Err(metadata_error(format!(
                            "{label}[{row}] must contain 4 numbers"
                        )));
                    }
                    for (column, entry) in row_array.iter().enumerate() {
                        values[row * 4 + column] =
                            parse_number_f32(entry, &format!("{label}[{row}][{column}]"))?;
                    }
                }
            } else {
                return Err(metadata_error(format!(
                    "{label} must be an array of 16 numbers or a 4x4 matrix"
                )));
            }
            Ok(ParamValue::Matrix(values))
        }
        ParamKind::Path => {
            let points = parse_pairs(value, label)?;
            if points.len() > 64 {
                return Err(metadata_error(format!(
                    "{label} must contain at most 64 points"
                )));
            }
            Ok(ParamValue::Path(points))
        }
    }
}

fn parse_preset_value(
    kind: ParamKind,
    value: &serde_json::Value,
    label: &str,
    options: &[String],
) -> Result<ParamValue, BuildError> {
    match kind {
        ParamKind::Enum => {
            if let Some(index) = value.as_u64() {
                let index = usize::try_from(index)
                    .map_err(|_| metadata_error(format!("{label} enum index is out of range")))?;
                let Some(option) = options.get(index) else {
                    return Err(metadata_error(format!(
                        "{label} enum index {index} is out of range"
                    )));
                };
                return Ok(ParamValue::Enum(option.clone()));
            }
            parse_param_value(kind, value, label, options)
        }
        ParamKind::Color => {
            if let Some(object) = value.as_object() {
                let components = parse_component_object(object, label, 3)?;
                let mut color = [0.0f32; 4];
                color[..3].copy_from_slice(&components[..3]);
                color[3] = if components.len() > 3 { components[3] } else { 1.0 };
                return Ok(ParamValue::Color(color));
            }
            parse_param_value(kind, value, label, options)
        }
        ParamKind::Vec2 => {
            if let Some(object) = value.as_object() {
                let components = parse_component_object(object, label, 2)?;
                return Ok(ParamValue::Vec2([components[0], components[1]]));
            }
            parse_param_value(kind, value, label, options)
        }
        ParamKind::Vec3 => {
            if let Some(object) = value.as_object() {
                let components = parse_component_object(object, label, 3)?;
                return Ok(ParamValue::Vec3([
                    components[0],
                    components[1],
                    components[2],
                ]));
            }
            parse_param_value(kind, value, label, options)
        }
        ParamKind::Vec4 => {
            if let Some(object) = value.as_object() {
                let components = parse_component_object(object, label, 4)?;
                return Ok(ParamValue::Vec4([
                    components[0],
                    components[1],
                    components[2],
                    components[3],
                ]));
            }
            parse_param_value(kind, value, label, options)
        }
        ParamKind::Gradient => {
            if let Some(array) = value.as_array() {
                let mut stops = Vec::with_capacity(array.len());
                let mut pair_form = false;
                for (index, entry) in array.iter().enumerate() {
                    let stop_label = format!("{label}[{index}]");
                    if let Some(pair) = entry.as_array() {
                        if pair.len() == 2 {
                            pair_form = true;
                            let position = parse_number_f32(&pair[0], &format!("{stop_label}.position"))?;
                            if !(0.0..=1.0).contains(&position) {
                                return Err(metadata_error(format!(
                                    "{stop_label}.position must be within 0..=1"
                                )));
                            }
                            let color = parse_color(&pair[1], &format!("{stop_label}.color"))?;
                            stops.push(GradientStop { position, color });
                            continue;
                        }
                    }
                    let raw_stop: RawGradientStop =
                        serde_json::from_value(entry.clone()).map_err(|error| {
                            metadata_error(format!("{stop_label} is invalid: {error}"))
                        })?;
                    let position =
                        parse_number_f32(&raw_stop.position, &format!("{stop_label}.position"))?;
                    if !(0.0..=1.0).contains(&position) {
                        return Err(metadata_error(format!(
                            "{stop_label}.position must be within 0..=1"
                        )));
                    }
                    let color = parse_color(&raw_stop.color, &format!("{stop_label}.color"))?;
                    stops.push(GradientStop { position, color });
                }
                if pair_form {
                    if !(2..=8).contains(&stops.len()) {
                        return Err(metadata_error(format!(
                            "{label} must contain between 2 and 8 stops"
                        )));
                    }
                    check_non_decreasing(stops.iter().map(|stop| stop.position), label, "position")?;
                    return Ok(ParamValue::Gradient(stops));
                }
            }
            parse_param_value(kind, value, label, options)
        }
        _ => parse_param_value(kind, value, label, options),
    }
}

fn parse_component_object(
    object: &serde_json::Map<String, serde_json::Value>,
    label: &str,
    minimum: usize,
) -> Result<Vec<f32>, BuildError> {
    let names = ["x", "y", "z", "w"];
    for key in object.keys() {
        if !names.contains(&key.as_str()) {
            return Err(metadata_error(format!(
                "{label} contains unknown component `{key}`"
            )));
        }
    }
    let mut components = Vec::with_capacity(4);
    for (index, name) in names.iter().enumerate() {
        if let Some(value) = object.get(*name) {
            components.push(parse_number_f32(value, &format!("{label}.{name}"))?);
        } else if index < minimum {
            return Err(metadata_error(format!(
                "{label}.{name} component is required"
            )));
        } else {
            break;
        }
    }
    Ok(components)
}

fn parse_number_f32(value: &serde_json::Value, label: &str) -> Result<f32, BuildError> {
    let Some(number) = value.as_f64() else {
        return Err(metadata_error(format!("{label} must be a number")));
    };
    finite_f32(number, label)
}

fn parse_number_array<const N: usize>(
    value: &serde_json::Value,
    label: &str,
) -> Result<[f32; N], BuildError> {
    let Some(array) = value.as_array() else {
        return Err(metadata_error(format!(
            "{label} must be an array of {N} numbers"
        )));
    };
    if array.len() != N {
        return Err(metadata_error(format!(
            "{label} must contain exactly {N} numbers"
        )));
    }
    let mut values = [0.0f32; N];
    for (index, entry) in array.iter().enumerate() {
        values[index] = parse_number_f32(entry, &format!("{label}[{index}]"))?;
    }
    Ok(values)
}

fn parse_color(value: &serde_json::Value, label: &str) -> Result<[f32; 4], BuildError> {
    if let Some(text) = value.as_str() {
        let Some(hex) = text.strip_prefix('#') else {
            return Err(metadata_error(format!(
                "{label} must be `#rrggbb`, `#rrggbbaa`, or an array of 3 or 4 numbers"
            )));
        };
        if hex.len() != 6 && hex.len() != 8 {
            return Err(metadata_error(format!(
                "{label} must be `#rrggbb` or `#rrggbbaa`"
            )));
        }
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(metadata_error(format!(
                "{label} contains non-hexadecimal characters"
            )));
        }
        let component = |start: usize| -> Result<f32, BuildError> {
            let part = hex.get(start..start + 2).ok_or_else(|| {
                metadata_error(format!("{label} has an invalid hexadecimal color"))
            })?;
            let parsed = u8::from_str_radix(part, 16).map_err(|_| {
                metadata_error(format!("{label} has an invalid hexadecimal color"))
            })?;
            Ok(f32::from(parsed) / 255.0)
        };
        let alpha = if hex.len() == 8 {
            component(6)?
        } else {
            1.0
        };
        return Ok([component(0)?, component(2)?, component(4)?, alpha]);
    }
    let Some(array) = value.as_array() else {
        return Err(metadata_error(format!(
            "{label} must be a hexadecimal color string or an array of 3 or 4 numbers"
        )));
    };
    if array.len() != 3 && array.len() != 4 {
        return Err(metadata_error(format!(
            "{label} must contain 3 or 4 numbers"
        )));
    }
    let mut color = [0.0f32; 4];
    for (index, entry) in array.iter().enumerate() {
        color[index] = parse_number_f32(entry, &format!("{label}[{index}]"))?;
    }
    if array.len() == 3 {
        color[3] = 1.0;
    }
    Ok(color)
}

fn parse_pairs(value: &serde_json::Value, label: &str) -> Result<Vec<[f32; 2]>, BuildError> {
    let Some(array) = value.as_array() else {
        return Err(metadata_error(format!(
            "{label} must be an array of [x, y] pairs"
        )));
    };
    let mut points = Vec::with_capacity(array.len());
    for (index, entry) in array.iter().enumerate() {
        points.push(parse_number_array::<2>(entry, &format!("{label}[{index}]"))?);
    }
    Ok(points)
}

fn check_non_decreasing(
    values: impl Iterator<Item = f32>,
    label: &str,
    field: &str,
) -> Result<(), BuildError> {
    let mut previous: Option<f32> = None;
    for value in values {
        if let Some(previous) = previous {
            if value < previous {
                return Err(metadata_error(format!(
                    "{label} {field} values must be non-decreasing"
                )));
            }
        }
        previous = Some(value);
    }
    Ok(())
}

fn expand_lut(stops: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let mut entries = Vec::with_capacity(64);
    let last = stops.len().saturating_sub(1);
    for index in 0..64 {
        let t = index as f32 / 63.0;
        if stops.is_empty() {
            entries.push([0.0, 0.0, 0.0, 1.0]);
            continue;
        }
        if last == 0 {
            entries.push(stops[0]);
            continue;
        }
        let scaled = t * last as f32;
        let lower = (scaled.floor() as usize).min(last.saturating_sub(1));
        let fraction = scaled - lower as f32;
        let a = stops[lower];
        let b = stops[lower + 1];
        let mut color = [0.0f32; 4];
        for channel in 0..4 {
            color[channel] = a[channel] + (b[channel] - a[channel]) * fraction;
        }
        entries.push(color);
    }
    entries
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
    use super::{parse_metadata, EffectMedia, ParamKind, ParamValue};

    const V2: &str = r#"{
        "schema": "ninocut.plugin/v2",
        "id": "com.example.brightness",
        "name": "Brightness",
        "type": "effect",
        "description": "Adjusts pixel brightness and contrast.",
        "author": "Example",
        "license": "MIT",
        "effect": {
            "name": "Brightness",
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

    const V3: &str = r##"{
        "schema": "ninocut.plugin/v3",
        "id": "com.example.glow",
        "name": "Glow",
        "type": "effect",
        "skills": ["SKILL.md", "skills/guide/SKILL.md"],
        "effect": {
            "name": "Glow",
            "media": "image",
            "params": [
                {"name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0, "label": "Intensity", "group": "Main", "unit": "x", "ui": "slider", "animatable": true},
                {"name": "steps", "type": "int", "default": 4, "min": 1, "max": 8},
                {"name": "enabled", "type": "bool", "default": true},
                {"name": "mode", "type": "enum", "default": "soft", "options": ["soft", "hard"]},
                {"name": "tint", "type": "color", "default": "#ff800080"},
                {"name": "offset", "type": "vec2", "default": [1.0, 2.0]},
                {"name": "scale", "type": "vec3", "default": [1.0, 2.0, 3.0]},
                {"name": "rect", "type": "vec4", "default": [0.0, 0.0, 1.0, 1.0]},
                {"name": "curve", "type": "curve", "default": [[0.0, 0.0], [1.0, 1.0]]},
                {"name": "gradient", "type": "gradient", "default": [{"position": 0.0, "color": "#000000"}, {"position": 1.0, "color": [1.0, 1.0, 1.0, 1.0]}]},
                {"name": "lut", "type": "lut", "default": "identity"},
                {"name": "matrix", "type": "matrix", "default": [[1,0,0,0],[0,1,0,0],[0,0,1,0],[0,0,0,1]]},
                {"name": "path", "type": "path", "default": [[0.0, 0.0]]}
            ],
            "inputs": [
                {"name": "blurred", "role": "image", "required": true, "description": "Blurred input."},
                {"name": "prev", "role": "previous_frame"}
            ],
            "output": {"formats": ["rgba8", "rgba32f"], "dimensions": "same"},
            "presets": [{"name": "soft", "params": {"intensity": 0.5, "mode": "hard"}}]
        }
    }"##;

    #[test]
    fn v2_metadata_remains_compatible() {
        let metadata = parse_metadata(V2).unwrap();
        assert_eq!(metadata.id, "com.example.brightness");
        assert_eq!(metadata.schema, "ninocut.plugin/v2");
        assert_eq!(metadata.params.len(), 1);
        assert_eq!(metadata.params[0].name, "brightness");
        assert_eq!(metadata.params[0].default, 0.0);
        assert_eq!(metadata.params[0].min, Some(-1.0));
        assert_eq!(metadata.params[0].max, Some(1.0));
        assert!(!metadata.is_v3());

        let minimal = r#"{
            "schema": "ninocut.plugin/v2",
            "id": "com.example.minimal",
            "name": "Minimal",
            "type": "effect",
            "effect": { "name": "Minimal" }
        }"#;
        let metadata = parse_metadata(minimal).unwrap();
        assert_eq!(metadata.description, "");
        assert!(metadata.params.is_empty());
    }

    #[test]
    fn v2_rejects_legacy_errors() {
        let wrong_schema = V2.replace("ninocut.plugin/v2", "ninocut.plugin/v1");
        assert_eq!(parse_metadata(&wrong_schema).unwrap_err().code, "invalid_metadata");
        assert!(parse_metadata(&wrong_schema).unwrap_err().message.contains("schema"));
        let wrong_type = V2.replace(r#""type": "effect""#, r#""type": "renderer""#);
        assert!(parse_metadata(&wrong_type).unwrap_err().message.contains("effect"));
        let bad_type = V2.replace(r#""type": "float""#, r#""type": "int""#);
        assert!(parse_metadata(&bad_type).unwrap_err().message.contains("float"));
        let bad_bounds = V2.replace(r#""min": -1.0"#, r#""min": 2.0"#);
        assert!(parse_metadata(&bad_bounds).unwrap_err().message.contains("min"));
        let outside = V2
            .replace(r#""max": 1.0"#, r#""max": 0.5"#)
            .replace(r#""default": 0.0"#, r#""default": 0.9"#);
        assert!(parse_metadata(&outside).unwrap_err().message.contains("default"));
        let error = parse_metadata("{\n  \"schema\": \"ninocut.plugin/v2\",\n  oops\n}").unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert!(error.line.is_some());
        assert!(error.column.is_some());
        let huge = V2.replace(r#""default": 0.0"#, r#""default": 1e400"#);
        assert!(parse_metadata(&huge).is_err());
    }

    #[test]
    fn v3_parses_all_typed_params_and_metadata() {
        let metadata = parse_metadata(V3).unwrap();
        assert!(metadata.is_v3());
        assert_eq!(metadata.media, EffectMedia::Image);
        assert_eq!(metadata.skills, vec!["SKILL.md", "skills/guide/SKILL.md"]);
        assert_eq!(metadata.params.len(), 13);
        assert_eq!(metadata.params[0].label, "Intensity");
        assert_eq!(metadata.params[0].group, "Main");
        assert_eq!(metadata.params[0].unit, "x");
        assert_eq!(metadata.params[0].ui, "slider");
        assert!(metadata.params[0].animatable);
        assert_eq!(metadata.params[1].kind, ParamKind::Int);
        assert_eq!(metadata.params[1].default_value, ParamValue::Int(4));
        assert_eq!(metadata.params[2].default_value, ParamValue::Bool(true));
        assert_eq!(metadata.params[3].default_value, ParamValue::Enum("soft".to_string()));
        assert_eq!(
            metadata.params[4].default_value,
            ParamValue::Color([1.0, 128.0 / 255.0, 0.0, 128.0 / 255.0])
        );
        assert_eq!(metadata.params[5].default_value, ParamValue::Vec2([1.0, 2.0]));
        assert_eq!(metadata.params[6].default_value, ParamValue::Vec3([1.0, 2.0, 3.0]));
        assert_eq!(metadata.params[7].default_value, ParamValue::Vec4([0.0, 0.0, 1.0, 1.0]));
        match &metadata.params[8].default_value {
            ParamValue::Curve(points) => assert_eq!(points.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
        match &metadata.params[9].default_value {
            ParamValue::Gradient(stops) => assert_eq!(stops.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
        match &metadata.params[10].default_value {
            ParamValue::Lut(entries) => {
                assert_eq!(entries.len(), 64);
                assert!((entries[63][0] - 1.0).abs() < 1e-6);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(metadata.params[11].kind, ParamKind::Matrix);
        assert_eq!(metadata.params[12].kind, ParamKind::Path);
        assert_eq!(metadata.inputs.len(), 2);
        assert_eq!(metadata.output.formats.len(), 2);
        assert_eq!(metadata.presets.len(), 1);
        assert_eq!(metadata.presets[0].params["intensity"], ParamValue::Float(0.5));
        let blob = metadata.default_params_bytes();
        let expected: usize = metadata
            .params
            .iter()
            .map(|param| param.kind.encoded_size())
            .sum();
        assert_eq!(blob.len(), expected);
    }

    #[test]
    fn v3_audio_media_parses_and_rejects_invalid_manifests() {
        let audio = r##"{
            "schema": "ninocut.plugin/v3",
            "id": "com.example.gain",
            "name": "Gain",
            "type": "effect",
            "effect": {
                "name": "Gain",
                "media": "audio",
                "params": [{"name": "gain", "type": "float", "default": 1.0}],
                "output": {"formats": []},
                "presets": [{"name": "loud", "params": {"gain": 2.0}}]
            }
        }"##;
        let metadata = parse_metadata(audio).unwrap();
        assert_eq!(metadata.media, EffectMedia::Audio);
        assert!(metadata.is_v3());
        assert!(metadata.inputs.is_empty());
        assert_eq!(metadata.output.formats.len(), 1);
        assert_eq!(metadata.presets[0].params["gain"], ParamValue::Float(2.0));

        let without_media = audio
            .replace(r#""media": "audio","#, "")
            .replace(r#""output": {"formats": []},"#, "");
        assert_eq!(parse_metadata(&without_media).unwrap().media, EffectMedia::Image);

        let wrong_type = audio.replace(r#""media": "audio""#, r#""media": 3"#);
        let error = parse_metadata(&wrong_type).unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert!(error.message.contains("media"));

        let unknown = audio.replace(r#""media": "audio""#, r#""media": "video""#);
        let error = parse_metadata(&unknown).unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert!(error.message.contains("media"));

        let with_inputs = audio.replace(
            r#""output": {"formats": []},"#,
            r#""inputs": [{"name": "extra", "role": "data"}],"#,
        );
        let error = parse_metadata(&with_inputs).unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert!(error.message.contains("input"));

        let legacy = V2.replace(r#""effect": {"#, r#""media": "audio","#);
        assert!(parse_metadata(&legacy).is_err());
        let legacy_media = V2.replace(
            r#""name": "Brightness","#,
            r#""name": "Brightness", "media": "audio","#,
        );
        let error = parse_metadata(&legacy_media).unwrap_err();
        assert_eq!(error.code, "invalid_metadata");
        assert!(error.message.contains("audio"));
    }

    #[test]
    fn v3_rejects_invalid_metadata() {
        let rejected = |source: &str, needle: &str| {
            let error = parse_metadata(source).unwrap_err();
            assert_eq!(error.code, "invalid_metadata");
            assert!(
                error.message.contains(needle),
                "message {} lacks {needle}",
                error.message
            );
        };
        rejected(&V3.replace("ninocut.plugin/v3", "ninocut.plugin/v9"), "schema");
        rejected(&V3.replace(r#""type": "effect""#, r#""type": "other""#), "effect");
        rejected(&V3.replace(r#""type": "int""#, r#""type": "nope""#), "type");
        rejected(&V3.replace(r#""default": "soft""#, r#""default": "missing""#), "options");
        rejected(
            &V3.replace(r#""options": ["soft", "hard"]"#, r#""options": ["soft", "soft"]"#),
            "duplicate",
        );
        rejected(&V3.replace(r#""min": 1"#, r#""min": 9"#), "min");
        rejected(&V3.replace(r#""skills": ["SKILL.md", "skills/guide/SKILL.md"]"#, r#""skills": ["../SKILL.md"]"#), "skill path");
        rejected(&V3.replace(r#""role": "image""#, r#""role": "audio""#), "role");
        rejected(&V3.replace(r#""formats": ["rgba8", "rgba32f"]"#, r#""formats": []"#), "formats");
        rejected(&V3.replace(r#""extra": 1"#, "").replace(r#""type": "effect","#, r#""type": "effect", "extra": 1,"#), "extra");
        rejected(&V3.replace(r#""presets": [{"name": "soft", "params": {"intensity": 0.5, "mode": "hard"}}]"#, r#""presets": [{"name": "soft", "params": {"missing": 1.0}}]"#), "unknown parameter");
    }
}