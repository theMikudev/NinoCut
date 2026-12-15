//! Serializable, hash-verified scene snapshots for checkpoints.

use serde::{Deserialize, Serialize};

use crate::{ContentHash, Scene, SceneError};

/// Schema identifier for checkpoint snapshots.
pub const SNAPSHOT_SCHEMA: &str = "ninocut.scene.snapshot/v1";

/// A frozen copy of a scene plus the content hash it had when captured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSnapshot {
    schema: String,
    hash: ContentHash,
    scene: Scene,
}

impl SceneSnapshot {
    pub(crate) fn new(scene: Scene, hash: ContentHash) -> Self {
        Self {
            schema: SNAPSHOT_SCHEMA.to_owned(),
            hash,
            scene,
        }
    }

    #[must_use]
    pub fn schema(&self) -> &str {
        &self.schema
    }

    #[must_use]
    pub fn hash(&self) -> &ContentHash {
        &self.hash
    }

    #[must_use]
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Validate the snapshot document and verify its hash before returning the
    /// captured scene.
    pub fn restore(&self) -> Result<Scene, SceneError> {
        if self.schema != SNAPSHOT_SCHEMA {
            return Err(SceneError::SnapshotSchema {
                found: self.schema.clone(),
            });
        }
        self.scene.validate()?;
        let actual = self.scene.content_hash()?;
        if actual != self.hash {
            return Err(SceneError::SnapshotHashMismatch {
                expected: self.hash,
                actual,
            });
        }
        Ok(self.scene.clone())
    }

    pub fn to_json(&self) -> Result<String, SceneError> {
        serde_json::to_string(self).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, SceneError> {
        serde_json::from_str(json).map_err(|error| SceneError::Serialization {
            message: error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Vec2};

    use super::SNAPSHOT_SCHEMA;
    use crate::{Node, Scene, SceneError, SceneSnapshot};

    fn scene() -> Scene {
        let mut scene = Scene::new(100.0, 100.0, Color::BLACK).unwrap();
        scene
            .add_node(Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0)))
            .unwrap();
        scene
    }

    #[test]
    fn snapshots_restore_and_round_trip_through_json() {
        let scene = scene();
        let snapshot = scene.snapshot().unwrap();
        assert_eq!(snapshot.schema(), SNAPSHOT_SCHEMA);
        assert_eq!(snapshot.restore().unwrap(), scene);

        let json = snapshot.to_json().unwrap();
        let back = SceneSnapshot::from_json(&json).unwrap();
        assert_eq!(back, snapshot);
    }

    #[test]
    fn tampered_snapshots_fail_hash_verification() {
        let snapshot = scene().snapshot().unwrap();
        let json = snapshot.to_json().unwrap();
        let tampered = json.replace("\"width\":100.0", "\"width\":200.0");
        let back = SceneSnapshot::from_json(&tampered).unwrap();
        assert!(matches!(
            back.restore(),
            Err(SceneError::SnapshotHashMismatch { .. })
        ));
    }

    #[test]
    fn wrong_snapshot_schema_is_rejected() {
        let snapshot = scene().snapshot().unwrap();
        let json = snapshot
            .to_json()
            .unwrap()
            .replace(SNAPSHOT_SCHEMA, "ninocut.scene.snapshot/v2");
        let back = SceneSnapshot::from_json(&json).unwrap();
        assert!(matches!(
            back.restore(),
            Err(SceneError::SnapshotSchema { .. })
        ));
    }
}