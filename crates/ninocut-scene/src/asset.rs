//! Asset references discovered inside the scene graph.

use ninocut_core::{AssetId, NodeId, PrecompId};
use serde::{Deserialize, Serialize};

/// How a node uses an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetUsage {
    Image,
    Video,
    Mesh,
}

/// One asset reference in deterministic pre-order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetReference {
    pub node: NodeId,
    pub asset: AssetId,
    pub usage: AssetUsage,
    /// Precomposition definition owning `node`; omitted for outer scene nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precomp: Option<PrecompId>,
}