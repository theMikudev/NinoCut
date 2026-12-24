//! Versioned JSON Schema documents for NinoCut plus a small, dependency-free
//! structural validator.
//!
//! The canonical schema files live in the top-level schemas/ directory and are
//! embedded with include_str!, so the crate cannot drift from the published
//! files. Every document currently emitted by ninocut-scene, ninocut-anim,
//! ninocut-engine, ninocut-plugins, and the CLI has a schema here.
//!
//! Validation is deliberately offline and dependency-light. The jsonschema
//! crate was not available in the local cargo registry without a network
//! fetch, so this crate implements the subset of JSON Schema draft 2020-12
//! that the published documents actually use:
//!
//! - boolean schemas, local $ref, $defs
//! - type, const, enum, required, properties, patternProperties,
//!   additionalProperties, propertyNames
//! - items, minItems, maxItems, uniqueItems
//! - minProperties, maxProperties
//! - minLength, maxLength, pattern
//! - minimum, maximum, exclusiveMinimum, exclusiveMaximum
//! - oneOf, anyOf, allOf, not, if/then/else
//!
//! Unsupported keywords are rejected while a schema is checked, so a schema
//! cannot silently rely on an unimplemented assertion. The pattern keyword
//! supports literals, ^ and $ anchors, character classes, the dot wildcard,
//! and the ?, *, +, {n}, {n,}, and {n,m} quantifiers. Groups, alternation,
//! lookaround, and backreferences are rejected. format is an annotation and is
//! not enforced.
//!
//! This is not a general-purpose JSON Schema implementation. It exists to keep
//! NinoCut document contracts executable without adding a runtime dependency.
//!
//! Fidelity notes:
//!
//! - The schemas describe serializer output. Rust structs are serialized
//!   closed, so fixed structs use additionalProperties: false. The matching
//!   serde deserializers ignore unknown fields (none of these types use
//!   deny_unknown_fields), so input that NinoCut itself would accept may still
//!   fail a schema.
//! - NodeKind::Mesh3D uses an explicit `mesh3d` serde rename so the document
//!   name always matches NodeKind::kind_name().
//! - The inspect schema covers the CLI stdout report. The ninocut-verify
//!   library publishes a different report shape under the same schema string.
//! - The CLI error context property is optional additive v1 context; the
//!   current ErrorInfo type emits it only for commands that attach details
//!   (for example project patch conflicts and stale_revision errors).

use std::fmt;

use serde_json::{Map, Value};

/// URI of the JSON Schema dialect these documents use.
pub const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

/// Raw JSON text of the ninocut.cli/v1 envelope schema.
pub const CLI_ENVELOPE_SCHEMA: &str =
    include_str!("../../../schemas/cli-envelope.schema.json");
/// Raw JSON text of the ninocut.scene/v1 schema.
pub const SCENE_SCHEMA: &str = include_str!("../../../schemas/scene.schema.json");
/// Raw JSON text of the ninocut.project/v1 schema.
pub const PROJECT_SCHEMA: &str = include_str!("../../../schemas/project.schema.json");
/// Raw JSON text of the ninocut.checkpoint/v1 schema.
pub const CHECKPOINT_SCHEMA: &str = include_str!("../../../schemas/checkpoint.schema.json");
/// Raw JSON text of the ninocut.plugin/v2 schema.
pub const PLUGIN_MANIFEST_SCHEMA: &str =
    include_str!("../../../schemas/plugin-manifest.schema.json");
/// Raw JSON text of the ninocut.plugin/v3 schema.
pub const PLUGIN_MANIFEST_V3_SCHEMA: &str =
    include_str!("../../../schemas/plugin-manifest-v3.schema.json");
/// Raw JSON text of the ninocut.plugin-suite/v1 schema.
pub const PLUGIN_SUITE_SCHEMA: &str =
    include_str!("../../../schemas/plugin-suite.schema.json");
/// Raw JSON text of the ninocut.plugin-package/v1 (.ncx wrapper) schema.
pub const PLUGIN_NCX_SCHEMA: &str =
    include_str!("../../../schemas/plugin-ncx.schema.json");
/// Raw JSON text of the ninocut.marketplace-index/v1 schema.
pub const PLUGIN_MARKETPLACE_INDEX_SCHEMA: &str =
    include_str!("../../../schemas/plugin-marketplace-index.schema.json");
/// Raw JSON text of the ninocut.inspect/v1 CLI report schema.
pub const INSPECTION_REPORT_SCHEMA: &str =
    include_str!("../../../schemas/inspection-report.schema.json");
/// Raw JSON text of the ninocut.inspect.feedback/v1 visual feedback schema.
pub const FEEDBACK_SCHEMA: &str =
    include_str!("../../../schemas/feedback.schema.json");
/// Raw JSON text of the ninocut.motion.qa/v1 motion QA schema.
pub const MOTION_QA_SCHEMA: &str =
    include_str!("../../../schemas/motion-qa.schema.json");
/// Raw JSON text of the ninocut.audio.react/v1 audio-reactive keyframe bake schema.
pub const AUDIO_REACT_SCHEMA: &str =
    include_str!("../../../schemas/audio-react.schema.json");
/// Raw JSON text of the ninocut.evidence/v1 schema.
pub const EVIDENCE_SCHEMA: &str = include_str!("../../../schemas/evidence.schema.json");
/// Raw JSON text of the ninocut.htmlframe/v1 export payload schema.
pub const HTML_FRAME_EXPORT_SCHEMA: &str =
    include_str!("../../../schemas/html-frame-export.schema.json");
/// Raw JSON text of the ninocut.patch/v1 atomic project patch schema.
pub const PATCH_SCHEMA: &str =
    include_str!("../../../schemas/patch.schema.json");
/// Raw JSON text of the ninocut.template/v1 slot-based project template schema.
pub const TEMPLATE_SCHEMA: &str =
    include_str!("../../../schemas/template.schema.json");
/// Raw JSON text of the ninocut.event/v1 live agent event record schema.
pub const EVENT_SCHEMA: &str =
    include_str!("../../../schemas/event.schema.json");
/// Raw JSON text of the ninocut.agent/v1 per-project agent memory schema.
pub const AGENT_MEMORY_SCHEMA: &str =
    include_str!("../../../schemas/agent-memory.schema.json");
/// Raw JSON text of the ninocut.workflow/v1 agent workflow definition schema.
pub const WORKFLOW_SCHEMA: &str =
    include_str!("../../../schemas/workflow.schema.json");
/// Raw JSON text of the ninocut.workflow.checkpoint/v1 run checkpoint schema.
pub const WORKFLOW_CHECKPOINT_SCHEMA: &str =
    include_str!("../../../schemas/workflow-checkpoint.schema.json");
/// Raw JSON text of the ninocut.project-package/v1 .ncpkg manifest schema.
pub const PROJECT_PACKAGE_SCHEMA: &str =
    include_str!("../../../schemas/project-package.schema.json");

/// One embedded schema document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaDocument {
    /// Stable short name, for example "scene".
    pub name: &'static str,
    /// File name inside the top-level schemas/ directory.
    pub file: &'static str,
    /// Value of the $id keyword, which equals the document schema string.
    pub id: &'static str,
    /// Human-readable title.
    pub title: &'static str,
    /// Raw JSON text.
    pub json: &'static str,
}

impl SchemaDocument {
    /// Parse the embedded JSON text.
    pub fn parse(&self) -> Result<Value, SchemaError> {
        serde_json::from_str(self.json).map_err(|error| SchemaError::InvalidSchema {
            path: self.file.to_owned(),
            message: format!("embedded JSON does not parse: {error}"),
        })
    }

    /// Validate one document against this schema.
    pub fn validate(&self, document: &Value) -> Result<(), SchemaError> {
        let schema = self.parse()?;
        validate_against(&schema, document)
    }
}

/// Every published schema, in stable order.
pub const ALL_SCHEMAS: &[SchemaDocument] = &[
    SchemaDocument {
        name: "cli-envelope",
        file: "cli-envelope.schema.json",
        id: "ninocut.cli/v1",
        title: "NinoCut CLI envelope",
        json: CLI_ENVELOPE_SCHEMA,
    },
    SchemaDocument {
        name: "scene",
        file: "scene.schema.json",
        id: "ninocut.scene/v1",
        title: "NinoCut scene",
        json: SCENE_SCHEMA,
    },
    SchemaDocument {
        name: "project",
        file: "project.schema.json",
        id: "ninocut.project/v1",
        title: "NinoCut project",
        json: PROJECT_SCHEMA,
    },
    SchemaDocument {
        name: "checkpoint",
        file: "checkpoint.schema.json",
        id: "ninocut.checkpoint/v1",
        title: "NinoCut checkpoint",
        json: CHECKPOINT_SCHEMA,
    },
    SchemaDocument {
        name: "plugin-manifest",
        file: "plugin-manifest.schema.json",
        id: "ninocut.plugin/v2",
        title: "NinoCut plugin manifest",
        json: PLUGIN_MANIFEST_SCHEMA,
    },
    SchemaDocument {
        name: "plugin-manifest-v3",
        file: "plugin-manifest-v3.schema.json",
        id: "ninocut.plugin/v3",
        title: "NinoCut plugin manifest v3",
        json: PLUGIN_MANIFEST_V3_SCHEMA,
    },
    SchemaDocument {
        name: "plugin-suite",
        file: "plugin-suite.schema.json",
        id: "ninocut.plugin-suite/v1",
        title: "NinoCut plugin suite manifest",
        json: PLUGIN_SUITE_SCHEMA,
    },
    SchemaDocument {
        name: "plugin-ncx",
        file: "plugin-ncx.schema.json",
        id: "ninocut.plugin-package/v1",
        title: "NinoCut .ncx plugin package manifest",
        json: PLUGIN_NCX_SCHEMA,
    },
    SchemaDocument {
        name: "plugin-marketplace-index",
        file: "plugin-marketplace-index.schema.json",
        id: "ninocut.marketplace-index/v1",
        title: "NinoCut plugin marketplace index",
        json: PLUGIN_MARKETPLACE_INDEX_SCHEMA,
    },
    SchemaDocument {
        name: "inspection-report",
        file: "inspection-report.schema.json",
        id: "ninocut.inspect/v1",
        title: "NinoCut CLI inspection report",
        json: INSPECTION_REPORT_SCHEMA,
    },
    SchemaDocument {
        name: "feedback",
        file: "feedback.schema.json",
        id: "ninocut.inspect.feedback/v1",
        title: "NinoCut inspect visual feedback payload",
        json: FEEDBACK_SCHEMA,
    },
    SchemaDocument {
        name: "motion-qa",
        file: "motion-qa.schema.json",
        id: "ninocut.motion.qa/v1",
        title: "NinoCut project motion QA payload",
        json: MOTION_QA_SCHEMA,
    },
    SchemaDocument {
        name: "audio-react",
        file: "audio-react.schema.json",
        id: "ninocut.audio.react/v1",
        title: "NinoCut audio-reactive keyframe bake payload",
        json: AUDIO_REACT_SCHEMA,
    },
    SchemaDocument {
        name: "evidence",
        file: "evidence.schema.json",
        id: "ninocut.evidence/v1",
        title: "NinoCut evidence pack manifest",
        json: EVIDENCE_SCHEMA,
    },
    SchemaDocument {
        name: "html-frame-export",
        file: "html-frame-export.schema.json",
        id: "ninocut.htmlframe/v1",
        title: "NinoCut HTML frame export payload",
        json: HTML_FRAME_EXPORT_SCHEMA,
    },
    SchemaDocument {
        name: "patch",
        file: "patch.schema.json",
        id: "ninocut.patch/v1",
        title: "NinoCut atomic project patch",
        json: PATCH_SCHEMA,
    },
    SchemaDocument {
        name: "template",
        file: "template.schema.json",
        id: "ninocut.template/v1",
        title: "NinoCut slot-based project template",
        json: TEMPLATE_SCHEMA,
    },
    SchemaDocument {
        name: "event",
        file: "event.schema.json",
        id: "ninocut.event/v1",
        title: "NinoCut live agent event record",
        json: EVENT_SCHEMA,
    },
    SchemaDocument {
        name: "agent-memory",
        file: "agent-memory.schema.json",
        id: "ninocut.agent/v1",
        title: "NinoCut per-project agent memory",
        json: AGENT_MEMORY_SCHEMA,
    },
    SchemaDocument {
        name: "workflow",
        file: "workflow.schema.json",
        id: "ninocut.workflow/v1",
        title: "NinoCut agent workflow definition",
        json: WORKFLOW_SCHEMA,
    },
    SchemaDocument {
        name: "workflow-checkpoint",
        file: "workflow-checkpoint.schema.json",
        id: "ninocut.workflow.checkpoint/v1",
        title: "NinoCut agent workflow checkpoint",
        json: WORKFLOW_CHECKPOINT_SCHEMA,
    },
    SchemaDocument {
        name: "project-package",
        file: "project-package.schema.json",
        id: "ninocut.project-package/v1",
        title: "NinoCut project package manifest (.ncpkg)",
        json: PROJECT_PACKAGE_SCHEMA,
    },
];

/// Returns every embedded schema document.
#[must_use]
pub const fn all_schemas() -> &'static [SchemaDocument] {
    ALL_SCHEMAS
}

/// Looks a schema up by short name ("scene"), schema id ("ninocut.scene/v1"),
/// or file name ("scene.schema.json").
#[must_use]
pub fn schema_for(name: &str) -> Option<&'static SchemaDocument> {
    all_schemas()
        .iter()
        .find(|document| document.name == name || document.id == name || document.file == name)
}

/// Validates a document against a named embedded schema.
pub fn validate_document(name: &str, document: &Value) -> Result<(), SchemaError> {
    let schema = schema_for(name).ok_or_else(|| SchemaError::UnknownSchema(name.to_owned()))?;
    schema.validate(document)
}

/// Validates a document against an arbitrary parsed JSON Schema.
pub fn validate_against(schema: &Value, document: &Value) -> Result<(), SchemaError> {
    check_schema(schema, "#")?;
    let validator = Validator { root: schema };
    validator.validate(schema, document, "$", "#")
}

/// A schema lookup, schema-format, or document-validation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// No embedded schema matched the requested name.
    UnknownSchema(String),
    /// The schema itself is malformed or uses a keyword this validator does
    /// not implement.
    InvalidSchema {
        /// JSON pointer into the schema.
        path: String,
        /// Explanation.
        message: String,
    },
    /// The document does not satisfy the schema.
    InvalidDocument {
        /// JSON pointer into the document.
        instance_path: String,
        /// JSON pointer into the schema.
        schema_path: String,
        /// Explanation.
        message: String,
    },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSchema(name) => write!(formatter, "unknown schema '{name}'"),
            Self::InvalidSchema { path, message } => {
                write!(formatter, "invalid schema at {path}: {message}")
            }
            Self::InvalidDocument {
                instance_path,
                schema_path,
                message,
            } => write!(
                formatter,
                "document at {instance_path} does not match schema at {schema_path}: {message}"
            ),
        }
    }
}

impl std::error::Error for SchemaError {}

fn invalid_schema(path: &str, message: impl Into<String>) -> SchemaError {
    SchemaError::InvalidSchema {
        path: path.to_owned(),
        message: message.into(),
    }
}

fn invalid_document(
    instance_path: &str,
    schema_path: &str,
    message: impl Into<String>,
) -> SchemaError {
    SchemaError::InvalidDocument {
        instance_path: instance_path.to_owned(),
        schema_path: schema_path.to_owned(),
        message: message.into(),
    }
}

fn join_path(base: &str, token: &str) -> String {
    let escaped = token.replace('~', "~0").replace('/', "~1");
    format!("{base}/{escaped}")
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_matches(value: &Value, name: &str) -> bool {
    match name {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value.as_f64().is_some_and(|number| number.fract() == 0.0)
        }
        "string" => value.is_string(),
        _ => false,
    }
}

fn is_known_type(name: &str) -> bool {
    matches!(
        name,
        "null" | "boolean" | "object" | "array" | "number" | "integer" | "string"
    )
}

fn schema_keyword_limit(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// Walks a schema and rejects unsupported keywords and malformed keyword
/// values. This runs before document validation so a typo in a schema cannot
/// silently become a no-op.
fn check_schema(schema: &Value, path: &str) -> Result<(), SchemaError> {
    let keywords = match schema {
        Value::Bool(_) => return Ok(()),
        Value::Object(keywords) => keywords,
        _ => {
            return Err(invalid_schema(
                path,
                "a schema must be an object or a boolean",
            ));
        }
    };
    for (keyword, value) in keywords {
        let child = join_path(path, keyword);
        match keyword.as_str() {
            "$schema" | "$id" | "$comment" | "title" | "description" | "default"
            | "examples" | "deprecated" | "readOnly" | "writeOnly" => {}
            "$ref" => {
                let reference = value.as_str().ok_or_else(|| {
                    invalid_schema(&child, "$ref must be a string")
                })?;
                if !reference.starts_with('#') {
                    return Err(invalid_schema(
                        &child,
                        "only local JSON pointer references are supported",
                    ));
                }
            }
            "$defs" | "properties" | "patternProperties" => {
                let entries = value.as_object().ok_or_else(|| {
                    invalid_schema(&child, format!("{keyword} must be an object"))
                })?;
                for (name, subschema) in entries {
                    check_schema(subschema, &join_path(&child, name))?;
                }
            }
            "type" => match value {
                Value::String(name) => {
                    if !is_known_type(name) {
                        return Err(invalid_schema(
                            &child,
                            format!("unknown type '{name}'"),
                        ));
                    }
                }
                Value::Array(names) => {
                    for name in names {
                        let name = name.as_str().ok_or_else(|| {
                            invalid_schema(&child, "type entries must be strings")
                        })?;
                        if !is_known_type(name) {
                            return Err(invalid_schema(
                                &child,
                                format!("unknown type '{name}'"),
                            ));
                        }
                    }
                }
                _ => {
                    return Err(invalid_schema(
                        &child,
                        "type must be a string or an array of strings",
                    ));
                }
            },
            "const" => {}
            "enum" => {
                let options = value
                    .as_array()
                    .ok_or_else(|| invalid_schema(&child, "enum must be an array"))?;
                if options.is_empty() {
                    return Err(invalid_schema(&child, "enum must not be empty"));
                }
            }
            "required" => {
                let names = value.as_array().ok_or_else(|| {
                    invalid_schema(&child, "required must be an array")
                })?;
                if names.iter().any(|name| !name.is_string()) {
                    return Err(invalid_schema(
                        &child,
                        "required entries must be strings",
                    ));
                }
            }
            "additionalProperties" | "items" | "propertyNames" | "not" | "if"
            | "then" | "else" => {
                check_schema(value, &child)?;
            }
            "oneOf" | "anyOf" | "allOf" => {
                let branches = value.as_array().ok_or_else(|| {
                    invalid_schema(&child, format!("{keyword} must be an array"))
                })?;
                if branches.is_empty() {
                    return Err(invalid_schema(
                        &child,
                        format!("{keyword} must not be empty"),
                    ));
                }
                for (index, branch) in branches.iter().enumerate() {
                    check_schema(branch, &join_path(&child, &index.to_string()))?;
                }
            }
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                if !value.is_number() {
                    return Err(invalid_schema(
                        &child,
                        format!("{keyword} must be a number"),
                    ));
                }
            }
            "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties"
            | "maxProperties" => {
                if schema_keyword_limit(value).is_none() {
                    return Err(invalid_schema(
                        &child,
                        format!("{keyword} must be a non-negative integer"),
                    ));
                }
            }
            "uniqueItems" => {
                if !value.is_boolean() {
                    return Err(invalid_schema(
                        &child,
                        "uniqueItems must be a boolean",
                    ));
                }
            }
            "pattern" => {
                let source = value.as_str().ok_or_else(|| {
                    invalid_schema(&child, "pattern must be a string")
                })?;
                Pattern::parse(source)
                    .map_err(|message| invalid_schema(&child, message))?;
            }
            "format" => {
                if !value.is_string() {
                    return Err(invalid_schema(
                        &child,
                        "format must be a string",
                    ));
                }
            }
            other => {
                return Err(invalid_schema(
                    &child,
                    format!("unsupported keyword '{other}'"),
                ));
            }
        }
    }
    Ok(())
}

struct Validator<'a> {
    root: &'a Value,
}

impl<'a> Validator<'a> {
    fn validate(
        &self,
        schema: &'a Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let keywords = match schema {
            Value::Bool(true) => return Ok(()),
            Value::Bool(false) => {
                return Err(invalid_document(
                    instance_path,
                    schema_path,
                    "no value is allowed here",
                ));
            }
            Value::Object(keywords) => keywords,
            _ => {
                return Err(invalid_schema(
                    schema_path,
                    "a schema must be an object or a boolean",
                ));
            }
        };

        for (keyword, value) in keywords {
            let child = join_path(schema_path, keyword);
            match keyword.as_str() {
                "$ref" => {
                    let reference = value.as_str().ok_or_else(|| {
                        invalid_schema(&child, "$ref must be a string")
                    })?;
                    let target = self.resolve(reference).ok_or_else(|| {
                        invalid_schema(
                            &child,
                            format!("cannot resolve reference '{reference}'"),
                        )
                    })?;
                    self.validate(target, instance, instance_path, &child)?;
                }
                "$schema" | "$id" | "$defs" | "$comment" | "title" | "description"
                | "default" | "examples" | "deprecated" | "readOnly" | "writeOnly"
                | "format" => {}
                "type" => {
                    self.validate_type(value, instance, instance_path, &child)?;
                }
                "const" => {
                    if instance != value {
                        return Err(invalid_document(
                            instance_path,
                            &child,
                            format!("must equal {}", value),
                        ));
                    }
                }
                "enum" => {
                    let options = value.as_array().ok_or_else(|| {
                        invalid_schema(&child, "enum must be an array")
                    })?;
                    if !options.iter().any(|option| option == instance) {
                        return Err(invalid_document(
                            instance_path,
                            &child,
                            format!("must be one of {value}"),
                        ));
                    }
                }
                "required" => {
                    self.validate_required(value, instance, instance_path, &child)?;
                }
                "properties" => {
                    self.validate_properties(value, instance, instance_path, &child)?;
                }
                "patternProperties" => {
                    self.validate_pattern_properties(
                        value,
                        instance,
                        instance_path,
                        &child,
                    )?;
                }
                "additionalProperties" => {
                    self.validate_additional_properties(
                        keywords,
                        value,
                        instance,
                        instance_path,
                        &child,
                    )?;
                }
                "propertyNames" => {
                    self.validate_property_names(
                        value,
                        instance,
                        instance_path,
                        &child,
                    )?;
                }
                "items" => {
                    if let Some(array) = instance.as_array() {
                        for (index, item) in array.iter().enumerate() {
                            self.validate(
                                value,
                                item,
                                &join_path(instance_path, &index.to_string()),
                                &child,
                            )?;
                        }
                    }
                }
                "minItems" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "minItems must be an integer")
                    })?;
                    if let Some(array) = instance.as_array() {
                        if (array.len() as u64) < limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at least {limit} items"),
                            ));
                        }
                    }
                }
                "maxItems" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "maxItems must be an integer")
                    })?;
                    if let Some(array) = instance.as_array() {
                        if (array.len() as u64) > limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at most {limit} items"),
                            ));
                        }
                    }
                }
                "uniqueItems" => {
                    let unique = value.as_bool().ok_or_else(|| {
                        invalid_schema(&child, "uniqueItems must be a boolean")
                    })?;
                    if unique {
                        if let Some(array) = instance.as_array() {
                            for left in 0..array.len() {
                                for right in (left + 1)..array.len() {
                                    if array[left] == array[right] {
                                        return Err(invalid_document(
                                            instance_path,
                                            &child,
                                            "items must be unique",
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                "minProperties" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "minProperties must be an integer")
                    })?;
                    if let Some(object) = instance.as_object() {
                        if (object.len() as u64) < limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at least {limit} properties"),
                            ));
                        }
                    }
                }
                "maxProperties" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "maxProperties must be an integer")
                    })?;
                    if let Some(object) = instance.as_object() {
                        if (object.len() as u64) > limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at most {limit} properties"),
                            ));
                        }
                    }
                }
                "minLength" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "minLength must be an integer")
                    })?;
                    if let Some(text) = instance.as_str() {
                        if (text.chars().count() as u64) < limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at least {limit} characters"),
                            ));
                        }
                    }
                }
                "maxLength" => {
                    let limit = schema_keyword_limit(value).ok_or_else(|| {
                        invalid_schema(&child, "maxLength must be an integer")
                    })?;
                    if let Some(text) = instance.as_str() {
                        if (text.chars().count() as u64) > limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must contain at most {limit} characters"),
                            ));
                        }
                    }
                }
                "pattern" => {
                    let source = value.as_str().ok_or_else(|| {
                        invalid_schema(&child, "pattern must be a string")
                    })?;
                    let pattern = Pattern::parse(source)
                        .map_err(|message| invalid_schema(&child, message))?;
                    if let Some(text) = instance.as_str() {
                        if !pattern.is_match(text) {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must match pattern '{source}'"),
                            ));
                        }
                    }
                }
                "minimum" => {
                    if let (Some(number), Some(limit)) =
                        (instance.as_f64(), value.as_f64())
                    {
                        if number < limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must be at least {limit}"),
                            ));
                        }
                    }
                }
                "maximum" => {
                    if let (Some(number), Some(limit)) =
                        (instance.as_f64(), value.as_f64())
                    {
                        if number > limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must be at most {limit}"),
                            ));
                        }
                    }
                }
                "exclusiveMinimum" => {
                    if let (Some(number), Some(limit)) =
                        (instance.as_f64(), value.as_f64())
                    {
                        if number <= limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must be greater than {limit}"),
                            ));
                        }
                    }
                }
                "exclusiveMaximum" => {
                    if let (Some(number), Some(limit)) =
                        (instance.as_f64(), value.as_f64())
                    {
                        if number >= limit {
                            return Err(invalid_document(
                                instance_path,
                                &child,
                                format!("must be less than {limit}"),
                            ));
                        }
                    }
                }
                "oneOf" => {
                    let branches = value.as_array().ok_or_else(|| {
                        invalid_schema(&child, "oneOf must be an array")
                    })?;
                    let mut matches = 0_usize;
                    for (index, branch) in branches.iter().enumerate() {
                        if self
                            .validate(
                                branch,
                                instance,
                                instance_path,
                                &join_path(&child, &index.to_string()),
                            )
                            .is_ok()
                        {
                            matches += 1;
                        }
                    }
                    if matches != 1 {
                        return Err(invalid_document(
                            instance_path,
                            &child,
                            format!("must match exactly one oneOf branch, matched {matches}"),
                        ));
                    }
                }
                "anyOf" => {
                    let branches = value.as_array().ok_or_else(|| {
                        invalid_schema(&child, "anyOf must be an array")
                    })?;
                    let mut matched = false;
                    for (index, branch) in branches.iter().enumerate() {
                        if self
                            .validate(
                                branch,
                                instance,
                                instance_path,
                                &join_path(&child, &index.to_string()),
                            )
                            .is_ok()
                        {
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        return Err(invalid_document(
                            instance_path,
                            &child,
                            "must match at least one anyOf branch",
                        ));
                    }
                }
                "allOf" => {
                    let branches = value.as_array().ok_or_else(|| {
                        invalid_schema(&child, "allOf must be an array")
                    })?;
                    for (index, branch) in branches.iter().enumerate() {
                        self.validate(
                            branch,
                            instance,
                            instance_path,
                            &join_path(&child, &index.to_string()),
                        )?;
                    }
                }
                "not" => {
                    if self
                        .validate(value, instance, instance_path, &child)
                        .is_ok()
                    {
                        return Err(invalid_document(
                            instance_path,
                            &child,
                            "must not match the negated schema",
                        ));
                    }
                }
                "if" => {
                    let condition = self
                        .validate(value, instance, instance_path, &child)
                        .is_ok();
                    if condition {
                        if let Some(then_schema) = keywords.get("then") {
                            self.validate(
                                then_schema,
                                instance,
                                instance_path,
                                &join_path(schema_path, "then"),
                            )?;
                        }
                    } else if let Some(else_schema) = keywords.get("else") {
                        self.validate(
                            else_schema,
                            instance,
                            instance_path,
                            &join_path(schema_path, "else"),
                        )?;
                    }
                }
                "then" | "else" => {}
                other => {
                    return Err(invalid_schema(
                        &child,
                        format!("unsupported keyword '{other}'"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn resolve(&self, reference: &str) -> Option<&'a Value> {
        let pointer = reference.strip_prefix('#')?;
        if pointer.is_empty() {
            return Some(self.root);
        }
        let pointer = pointer.strip_prefix('/')?;
        let mut current = self.root;
        for raw in pointer.split('/') {
            let token = raw.replace("~1", "/").replace("~0", "~");
            current = match current {
                Value::Object(map) => map.get(&token)?,
                Value::Array(items) => items.get(token.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(current)
    }

    fn validate_type(
        &self,
        expected: &Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let names: Vec<&str> = match expected {
            Value::String(name) => vec![name.as_str()],
            Value::Array(items) => {
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    names.push(item.as_str().ok_or_else(|| {
                        invalid_schema(schema_path, "type entries must be strings")
                    })?);
                }
                names
            }
            _ => {
                return Err(invalid_schema(
                    schema_path,
                    "type must be a string or an array of strings",
                ));
            }
        };
        if names
            .iter()
            .any(|name| type_matches(instance, name))
        {
            Ok(())
        } else {
            Err(invalid_document(
                instance_path,
                schema_path,
                format!(
                    "expected type {}, found {}",
                    names.join(" or "),
                    json_type_name(instance)
                ),
            ))
        }
    }

    fn validate_required(
        &self,
        required: &Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let names = required
            .as_array()
            .ok_or_else(|| invalid_schema(schema_path, "required must be an array"))?;
        if let Some(object) = instance.as_object() {
            for name in names {
                let name = name.as_str().ok_or_else(|| {
                    invalid_schema(schema_path, "required entries must be strings")
                })?;
                if !object.contains_key(name) {
                    return Err(invalid_document(
                        instance_path,
                        schema_path,
                        format!("missing required property '{name}'"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_properties(
        &self,
        properties: &'a Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let properties = properties
            .as_object()
            .ok_or_else(|| invalid_schema(schema_path, "properties must be an object"))?;
        if let Some(object) = instance.as_object() {
            for (name, subschema) in properties {
                if let Some(value) = object.get(name) {
                    self.validate(
                        subschema,
                        value,
                        &join_path(instance_path, name),
                        &join_path(schema_path, name),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn validate_pattern_properties(
        &self,
        patterns: &'a Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let patterns = patterns.as_object().ok_or_else(|| {
            invalid_schema(schema_path, "patternProperties must be an object")
        })?;
        if let Some(object) = instance.as_object() {
            for (source, subschema) in patterns {
                let pattern = Pattern::parse(source)
                    .map_err(|message| invalid_schema(schema_path, message))?;
                for (name, value) in object {
                    if pattern.is_match(name) {
                        self.validate(
                            subschema,
                            value,
                            &join_path(instance_path, name),
                            &join_path(schema_path, source),
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_additional_properties(
        &self,
        keywords: &'a Map<String, Value>,
        additional: &'a Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        let object = match instance.as_object() {
            Some(object) => object,
            None => return Ok(()),
        };
        let properties = keywords.get("properties").and_then(Value::as_object);
        let patterns = keywords.get("patternProperties").and_then(Value::as_object);
        for (name, value) in object {
            let declared = properties.is_some_and(|map| map.contains_key(name));
            let matched = patterns.is_some_and(|map| {
                map.keys().any(|source| {
                    Pattern::parse(source)
                        .map(|pattern| pattern.is_match(name))
                        .unwrap_or(false)
                })
            });
            if declared || matched {
                continue;
            }
            match additional {
                Value::Bool(true) => {}
                Value::Bool(false) => {
                    return Err(invalid_document(
                        instance_path,
                        schema_path,
                        format!("property '{name}' is not allowed"),
                    ));
                }
                schema => {
                    self.validate(
                        schema,
                        value,
                        &join_path(instance_path, name),
                        schema_path,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn validate_property_names(
        &self,
        name_schema: &'a Value,
        instance: &Value,
        instance_path: &str,
        schema_path: &str,
    ) -> Result<(), SchemaError> {
        if let Some(object) = instance.as_object() {
            for name in object.keys() {
                let name_value = Value::String(name.clone());
                self.validate(
                    name_schema,
                    &name_value,
                    &join_path(instance_path, name),
                    schema_path,
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
enum Token {
    Literal(char),
    Any,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Token {
    fn matches(&self, character: char) -> bool {
        match self {
            Self::Literal(expected) => character == *expected,
            Self::Any => character != '\n',
            Self::Class { negated, ranges } => {
                let inside = ranges
                    .iter()
                    .any(|(low, high)| *low <= character && character <= *high);
                inside != *negated
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Atom {
    token: Token,
    min: usize,
    max: Option<usize>,
}

#[derive(Debug, Clone)]
struct Pattern {
    anchored_start: bool,
    anchored_end: bool,
    atoms: Vec<Atom>,
}

impl Pattern {
    fn parse(source: &str) -> Result<Self, String> {
        let characters: Vec<char> = source.chars().collect();
        let mut index = 0_usize;
        let anchored_start = characters.first() == Some(&'^');
        if anchored_start {
            index += 1;
        }
        let mut atoms = Vec::new();
        let mut anchored_end = false;
        while index < characters.len() {
            let character = characters[index];
            if character == '$' && index + 1 == characters.len() {
                anchored_end = true;
                break;
            }
            let token = match character {
                '\\' => {
                    index += 1;
                    let literal = characters
                        .get(index)
                        .copied()
                        .ok_or_else(|| "pattern ends with a backslash".to_owned())?;
                    Token::Literal(literal)
                }
                '.' => Token::Any,
                '[' => parse_class(&characters, &mut index)?,
                '(' | ')' | '|' | '{' | '}' | '*' | '+' | '?' => {
                    return Err(format!(
                        "unsupported pattern construct '{character}'"
                    ));
                }
                other => Token::Literal(other),
            };
            index += 1;
            let (min, max) = match characters.get(index) {
                Some('*') => {
                    index += 1;
                    (0, None)
                }
                Some('+') => {
                    index += 1;
                    (1, None)
                }
                Some('?') => {
                    index += 1;
                    (0, Some(1))
                }
                Some('{') => {
                    let end = characters[index + 1..]
                        .iter()
                        .position(|candidate| *candidate == '}')
                        .map(|offset| index + 1 + offset)
                        .ok_or_else(|| "unterminated quantifier".to_owned())?;
                    let body: String =
                        characters[index + 1..end].iter().collect();
                    let (min, max) = if let Some((low, high)) = body.split_once(',') {
                        let low = low
                            .parse::<usize>()
                            .map_err(|_| format!("invalid quantifier '{body}'"))?;
                        let high = if high.is_empty() {
                            None
                        } else {
                            Some(
                                high.parse::<usize>()
                                    .map_err(|_| format!("invalid quantifier '{body}'"))?,
                            )
                        };
                        (low, high)
                    } else {
                        let count = body
                            .parse::<usize>()
                            .map_err(|_| format!("invalid quantifier '{body}'"))?;
                        (count, Some(count))
                    };
                    if max.is_some_and(|maximum| maximum < min) {
                        return Err(format!("invalid quantifier '{body}'"));
                    }
                    index = end + 1;
                    (min, max)
                }
                _ => (1, Some(1)),
            };
            atoms.push(Atom { token, min, max });
        }
        Ok(Self {
            anchored_start,
            anchored_end,
            atoms,
        })
    }

    fn is_match(&self, input: &str) -> bool {
        let characters: Vec<char> = input.chars().collect();
        if self.anchored_start {
            return self.match_at(&characters, 0, 0);
        }
        for start in 0..=characters.len() {
            if self.match_at(&characters, start, 0) {
                return true;
            }
        }
        false
    }

    fn match_at(&self, input: &[char], position: usize, atom_index: usize) -> bool {
        if atom_index == self.atoms.len() {
            return !self.anchored_end || position == input.len();
        }
        let atom = &self.atoms[atom_index];
        let mut count = 0_usize;
        let mut cursor = position;
        while cursor < input.len()
            && atom.max.is_none_or(|maximum| count < maximum)
            && atom.token.matches(input[cursor])
        {
            count += 1;
            cursor += 1;
        }
        if count < atom.min {
            return false;
        }
        let mut take = count;
        loop {
            if self.match_at(input, position + take, atom_index + 1) {
                return true;
            }
            if take == atom.min {
                break;
            }
            take -= 1;
        }
        false
    }
}

fn parse_class(characters: &[char], index: &mut usize) -> Result<Token, String> {
    *index += 1;
    let negated = characters.get(*index) == Some(&'^');
    if negated {
        *index += 1;
    }
    let mut ranges = Vec::new();
    while *index < characters.len() {
        let character = characters[*index];
        if character == ']' {
            if ranges.is_empty() {
                return Err("empty character class".to_owned());
            }
            return Ok(Token::Class { negated, ranges });
        }
        let low = if character == '\\' {
            *index += 1;
            *characters
                .get(*index)
                .ok_or_else(|| "character class ends with a backslash".to_owned())?
        } else {
            character
        };
        *index += 1;
        if characters.get(*index) == Some(&'-')
            && characters.get(*index + 1).is_some()
            && characters.get(*index + 1) != Some(&']')
        {
            *index += 1;
            let high_character = characters[*index];
            let high = if high_character == '\\' {
                *index += 1;
                *characters
                    .get(*index)
                    .ok_or_else(|| "character class ends with a backslash".to_owned())?
            } else {
                high_character
            };
            *index += 1;
            if high < low {
                return Err("character class range is inverted".to_owned());
            }
            ranges.push((low, high));
        } else {
            ranges.push((low, low));
        }
    }
    Err("unterminated character class".to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        all_schemas, check_schema, schema_for, validate_against, validate_document, Pattern,
        SchemaError, DRAFT_2020_12,
    };

    #[test]
    fn every_schema_has_a_unique_id_and_title() {
        let mut ids = BTreeSet::new();
        let mut titles = BTreeSet::new();
        let mut files = BTreeSet::new();
        for document in all_schemas() {
            let value = document.parse().expect("schema JSON parses");
            assert_eq!(value["$schema"], DRAFT_2020_12, "{}", document.file);
            assert_eq!(value["$id"], document.id, "{}", document.file);
            assert_eq!(value["title"], document.title, "{}", document.file);
            assert!(ids.insert(document.id), "duplicate id {}", document.id);
            assert!(
                titles.insert(document.title),
                "duplicate title {}",
                document.title
            );
            assert!(files.insert(document.file), "duplicate file");
            check_schema(&value, "#").expect("schema uses supported keywords");
        }
        assert_eq!(ids.len(), all_schemas().len());
    }

    #[test]
    fn lookup_accepts_name_id_and_file_name() {
        assert_eq!(schema_for("scene").map(|schema| schema.id), Some("ninocut.scene/v1"));
        assert_eq!(
            schema_for("ninocut.scene/v1").map(|schema| schema.name),
            Some("scene")
        );
        assert_eq!(
            schema_for("scene.schema.json").map(|schema| schema.name),
            Some("scene")
        );
        assert!(schema_for("missing").is_none());
    }

    #[test]
    fn unknown_schema_is_a_lookup_error() {
        let error = validate_document("missing", &serde_json::json!({})).unwrap_err();
        assert!(matches!(error, SchemaError::UnknownSchema(_)));
    }

    #[test]
    fn unsupported_keywords_are_rejected() {
        let schema = serde_json::json!({ "typo": true });
        let error = validate_against(&schema, &serde_json::json!({})).unwrap_err();
        assert!(matches!(error, SchemaError::InvalidSchema { .. }));
        assert!(error.to_string().contains("unsupported keyword"));
    }

    #[test]
    fn boolean_and_local_reference_schemas_work() {
        assert!(validate_against(&serde_json::json!(true), &serde_json::json!(1)).is_ok());
        assert!(
            validate_against(&serde_json::json!(false), &serde_json::json!(1)).is_err()
        );
        let schema = serde_json::json!({
            "$defs": { "name": { "type": "string" } },
            "type": "object",
            "required": ["name"],
            "properties": { "name": { "$ref": "#/$defs/name" } }
        });
        assert!(
            validate_against(&schema, &serde_json::json!({"name": "ok"})).is_ok()
        );
        assert!(
            validate_against(&schema, &serde_json::json!({"name": 1})).is_err()
        );
    }

    #[test]
    fn identifier_pattern_rejects_parent_directory() {
        let pattern = Pattern::parse("^[A-Za-z0-9._:-]+$").expect("pattern");
        assert!(pattern.is_match("hero-title"));
        assert!(!pattern.is_match("with space"));
        let parent = Pattern::parse(r"\.\.").expect("pattern");
        assert!(parent.is_match("../escape"));
        assert!(!parent.is_match("safe.name"));
    }

    #[test]
    fn pattern_quantifiers_and_classes_work() {
        let checksum = Pattern::parse("^[0-9a-fA-F]{64}$").expect("pattern");
        assert!(checksum.is_match(&"a".repeat(64)));
        assert!(!checksum.is_match(&"a".repeat(63)));
        let suffix = Pattern::parse("^[0-9]+\\.[0-9]+\\.[0-9]+[-+][0-9A-Za-z.+-]+$")
            .expect("pattern");
        assert!(suffix.is_match("1.2.3-alpha.1"));
        assert!(!suffix.is_match("1.2.3"));
    }

    #[test]
    fn plugin_v3_audio_media_is_allowed_and_v2_stays_image_only() {
        let v3_audio = serde_json::json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.audiogain",
            "name": "Audio Gain",
            "type": "effect",
            "effect": {
                "name": "Audio Gain",
                "media": "audio",
                "params": [
                    { "name": "gain", "type": "float", "default": 1.0 }
                ],
                "presets": [
                    { "name": "loud", "params": { "gain": 2.0 } }
                ]
            }
        });
        assert!(validate_document("plugin-manifest-v3", &v3_audio).is_ok());
        let mut v3_invalid = v3_audio.clone();
        v3_invalid["effect"]["media"] = serde_json::json!("video");
        assert!(validate_document("plugin-manifest-v3", &v3_invalid).is_err());
        let suite = serde_json::json!({
            "schema": "ninocut.plugin-suite/v1",
            "name": "Suite",
            "plugins": [
                { "manifest": v3_audio }
            ]
        });
        assert!(validate_document("plugin-suite", &suite).is_ok());
        let v2_with_media = serde_json::json!({
            "schema": "ninocut.plugin/v2",
            "id": "com.example.legacy",
            "name": "Legacy",
            "type": "effect",
            "effect": {
                "name": "Legacy",
                "media": "audio"
            }
        });
        assert!(validate_document("plugin-manifest", &v2_with_media).is_err());
    }
}
