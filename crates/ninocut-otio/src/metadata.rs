//! Namespaced NinoCut metadata that survives OTIO round trips.
//!
//! Everything without an OTIO equivalent lives under the `ninocut` key in the
//! enclosing object's `metadata` map. Other tools preserve that map untouched.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::OtioError;

/// Metadata map used by every OTIO object.
pub type Metadata = BTreeMap<String, Value>;

/// Key reserved for NinoCut-only properties.
pub const NAMESPACE: &str = "ninocut";

/// Schema identifier stored inside the namespaced payload.
pub const NINOCUT_SCHEMA: &str = "ninocut.otio/v1";

/// NinoCut-specific properties attached to an OTIO object.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NinoCutMetadata {
    /// Stable scene object ID that produced this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_object_id: Option<String>,
    /// Stable ID of the source clip or track in the NinoCut project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_id: Option<String>,
    /// Source format or importer that created the object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    #[serde(default = "default_schema")]
    schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stable_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

fn default_schema() -> String {
    NINOCUT_SCHEMA.to_string()
}

/// Read NinoCut metadata from an OTIO metadata map.
///
/// Returns `Ok(None)` when the namespace key is absent and an error when the
/// key exists but is not a compatible object.
pub fn read(metadata: &Metadata) -> Result<Option<NinoCutMetadata>, OtioError> {
    let Some(value) = metadata.get(NAMESPACE) else {
        return Ok(None);
    };
    let payload: Payload = serde_json::from_value(value.clone()).map_err(|error| {
        OtioError::value(
            format!("metadata.{NAMESPACE}"),
            format!("invalid NinoCut metadata: {error}"),
        )
    })?;
    if payload.schema != NINOCUT_SCHEMA {
        return Err(OtioError::value(
            format!("metadata.{NAMESPACE}.schema"),
            format!(
                "unsupported NinoCut metadata schema `{}`; expected `{NINOCUT_SCHEMA}`",
                payload.schema
            ),
        ));
    }
    Ok(Some(NinoCutMetadata {
        scene_object_id: payload.scene_object_id,
        stable_id: payload.stable_id,
        source: payload.source,
    }))
}

/// Write NinoCut metadata into an OTIO metadata map, replacing any existing key.
pub fn write(metadata: &mut Metadata, value: &NinoCutMetadata) -> Result<(), OtioError> {
    let payload = Payload {
        schema: NINOCUT_SCHEMA.to_string(),
        scene_object_id: value.scene_object_id.clone(),
        stable_id: value.stable_id.clone(),
        source: value.source.clone(),
    };
    let value = serde_json::to_value(payload).map_err(OtioError::json)?;
    metadata.insert(NAMESPACE.to_string(), value);
    Ok(())
}

/// Remove NinoCut metadata, if present.
pub fn remove(metadata: &mut Metadata) {
    metadata.remove(NAMESPACE);
}

#[cfg(test)]
mod tests {
    use super::{read, remove, write, Metadata, NinoCutMetadata, NAMESPACE, NINOCUT_SCHEMA};

    #[test]
    fn missing_namespace_is_not_an_error() {
        let metadata = Metadata::new();
        assert_eq!(read(&metadata).unwrap(), None);
    }

    #[test]
    fn metadata_round_trips_under_the_namespace() {
        let mut metadata = Metadata::new();
        let value = NinoCutMetadata {
            scene_object_id: Some("scene:clip-1".to_string()),
            stable_id: Some("clip-1".to_string()),
            source: None,
        };
        write(&mut metadata, &value).unwrap();
        assert!(metadata.contains_key(NAMESPACE));
        assert_eq!(read(&metadata).unwrap(), Some(value));
        let json = serde_json::to_string(&metadata).unwrap();
        assert!(json.contains(NINOCUT_SCHEMA));
        remove(&mut metadata);
        assert_eq!(read(&metadata).unwrap(), None);
    }

    #[test]
    fn invalid_payloads_are_rejected() {
        let mut metadata = Metadata::new();
        metadata.insert(NAMESPACE.to_string(), serde_json::json!("nope"));
        assert!(read(&metadata).is_err());
        metadata.insert(
            NAMESPACE.to_string(),
            serde_json::json!({ "schema": "ninocut.otio/v2" }),
        );
        assert!(read(&metadata).is_err());
    }
}