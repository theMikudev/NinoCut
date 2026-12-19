//! Track mattes: sibling-layer alpha/luma coverage applied to a target layer.

use ninocut_core::NodeId;
use serde::{Deserialize, Serialize};

use crate::SceneError;

/// Coverage source for a track matte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackMatteMode {
    /// Matte layer alpha.
    #[default]
    Alpha,
    /// Deterministic Rec.709 luminance of straight RGB multiplied by matte alpha.
    Luma,
    /// Inverted alpha coverage: 1 - alpha.
    AlphaInverted,
    /// Inverted luma coverage: 1 - (luma * alpha).
    LumaInverted,
}

impl TrackMatteMode {
    /// Canonical snake_case name used in JSON and schema documents.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alpha => "alpha",
            Self::Luma => "luma",
            Self::AlphaInverted => "alpha_inverted",
            Self::LumaInverted => "luma_inverted",
        }
    }
}

/// Optional track matte attached to a node.
///
/// The layer id must name a sibling node (same parent, including roots sharing
/// a None parent) in the same scene. Validation rejects unknown, self,
/// non-sibling, and cyclic references. The matte layer remains a normal
/// sibling layer in paint order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMatte {
    /// Sibling node whose rendered RGBA provides matte coverage.
    pub layer: NodeId,
    /// Coverage extraction mode.
    #[serde(default)]
    pub mode: TrackMatteMode,
}

impl TrackMatte {
    /// Create an alpha track matte referencing the given layer.
    #[must_use]
    pub fn new(layer: NodeId) -> Self {
        Self {
            layer,
            mode: TrackMatteMode::Alpha,
        }
    }

    /// Create a track matte with an explicit mode.
    #[must_use]
    pub fn with_mode(layer: NodeId, mode: TrackMatteMode) -> Self {
        Self { layer, mode }
    }

    pub(crate) fn validate(&self, owner: &NodeId) -> Result<(), SceneError> {
        NodeId::new(self.layer.as_str()).map_err(|error| SceneError::InvalidNode {
            id: owner.clone(),
            reason: format!("invalid track matte layer id '{}': {error}", self.layer),
        })?;
        if &self.layer == owner {
            return Err(SceneError::TrackMatteSelf { id: owner.clone() });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::NodeId;
    use serde_json::json;

    use super::{TrackMatte, TrackMatteMode};

    #[test]
    fn track_matte_defaults_to_alpha_and_round_trips() {
        let layer = NodeId::new("matte").unwrap();
        let matte = TrackMatte::new(layer.clone());
        assert_eq!(matte.mode, TrackMatteMode::Alpha);
        let value = serde_json::to_value(&matte).unwrap();
        assert_eq!(value, json!({ "layer": "matte", "mode": "alpha" }));
        let inferred: TrackMatte = serde_json::from_value(json!({ "layer": "matte" })).unwrap();
        assert_eq!(inferred, matte);
        for mode in [
            TrackMatteMode::Alpha,
            TrackMatteMode::Luma,
            TrackMatteMode::AlphaInverted,
            TrackMatteMode::LumaInverted,
        ] {
            let matte = TrackMatte::with_mode(layer.clone(), mode);
            let value = serde_json::to_value(&matte).unwrap();
            assert_eq!(value["mode"], json!(mode.as_str()));
            let back: TrackMatte = serde_json::from_value(value).unwrap();
            assert_eq!(back, matte);
        }
    }

    #[test]
    fn track_matte_rejects_self() {
        let owner = NodeId::new("layer").unwrap();
        assert!(TrackMatte::new(owner.clone()).validate(&owner).is_err());
        let valid = TrackMatte {
            layer: NodeId::new("matte").unwrap(),
            mode: TrackMatteMode::Luma,
        };
        assert!(valid.validate(&owner).is_ok());
    }
}
