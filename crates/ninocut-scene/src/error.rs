//! Typed scene-graph errors.

use std::fmt;

use ninocut_anim::{AnimError, ClipId};
use ninocut_core::{NodeId, PrecompId};

use crate::ContentHash;

/// Machine-readable failure from scene construction, editing, or validation.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneError {
    InvalidSchema {
        found: String,
        expected: &'static str,
    },
    InvalidDimension {
        context: &'static str,
        value: f32,
    },
    InvalidColor {
        context: &'static str,
        reason: &'static str,
    },
    InvalidMotionBlur {
        reason: String,
    },
    NodeIdMismatch {
        key: NodeId,
        node: NodeId,
    },
    InvalidNode {
        id: NodeId,
        reason: String,
    },
    MissingNode {
        id: NodeId,
    },
    MissingParent {
        id: NodeId,
        parent: NodeId,
    },
    RootHasParent {
        id: NodeId,
        parent: NodeId,
    },
    DuplicateRoot {
        id: NodeId,
    },
    DuplicateChild {
        parent: NodeId,
        id: NodeId,
    },
    ParentMismatch {
        id: NodeId,
        expected: Option<NodeId>,
        found: Option<NodeId>,
    },
    UnlistedChild {
        parent: NodeId,
        id: NodeId,
    },
    NodeNotRoot {
        id: NodeId,
    },
    Cycle {
        id: NodeId,
    },
    TrackMatteMissing {
        id: NodeId,
        layer: NodeId,
    },
    TrackMatteSelf {
        id: NodeId,
    },
    TrackMatteNotSibling {
        id: NodeId,
        layer: NodeId,
    },
    TrackMatteCycle {
        id: NodeId,
    },
    MissingPrecomp {
        id: PrecompId,
    },
    DuplicatePrecomp {
        id: PrecompId,
    },
    PrecompInUse {
        id: PrecompId,
    },
    PrecompCycle {
        id: PrecompId,
    },
    PrecompDepthExceeded {
        id: PrecompId,
        limit: usize,
    },
    InvalidPrecomp {
        id: PrecompId,
        reason: String,
    },
    NodeAlreadyExists {
        id: NodeId,
    },
    NodeHasChildren {
        id: NodeId,
    },
    InvalidIndex {
        index: usize,
        length: usize,
    },
    StructuralUpdate {
        id: NodeId,
    },
    DuplicateAnimation {
        node: NodeId,
        clip: ClipId,
    },
    UnknownAnimation {
        node: NodeId,
        clip: ClipId,
    },
    Animation(AnimError),
    SnapshotSchema {
        found: String,
    },
    SnapshotHashMismatch {
        expected: ContentHash,
        actual: ContentHash,
    },
    Serialization {
        message: String,
    },
}

impl SceneError {
    /// Stable machine-readable code for reports and JSON envelopes.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidSchema { .. } => "invalid_schema",
            Self::InvalidDimension { .. } => "invalid_dimension",
            Self::InvalidColor { .. } => "invalid_color",
            Self::InvalidMotionBlur { .. } => "invalid_motion_blur",
            Self::NodeIdMismatch { .. } => "node_id_mismatch",
            Self::InvalidNode { .. } => "invalid_node",
            Self::MissingNode { .. } => "missing_node",
            Self::MissingParent { .. } => "missing_parent",
            Self::RootHasParent { .. } => "root_has_parent",
            Self::DuplicateRoot { .. } => "duplicate_root",
            Self::DuplicateChild { .. } => "duplicate_child",
            Self::ParentMismatch { .. } => "parent_mismatch",
            Self::UnlistedChild { .. } => "unlisted_child",
            Self::NodeNotRoot { .. } => "node_not_root",
            Self::Cycle { .. } => "cycle",
            Self::TrackMatteMissing { .. } => "track_matte_missing",
            Self::TrackMatteSelf { .. } => "track_matte_self",
            Self::TrackMatteNotSibling { .. } => "track_matte_not_sibling",
            Self::TrackMatteCycle { .. } => "track_matte_cycle",
            Self::MissingPrecomp { .. } => "missing_precomp",
            Self::DuplicatePrecomp { .. } => "duplicate_precomp",
            Self::PrecompInUse { .. } => "precomp_in_use",
            Self::PrecompCycle { .. } => "precomp_cycle",
            Self::PrecompDepthExceeded { .. } => "precomp_depth_exceeded",
            Self::InvalidPrecomp { .. } => "invalid_precomp",
            Self::NodeAlreadyExists { .. } => "node_already_exists",
            Self::NodeHasChildren { .. } => "node_has_children",
            Self::InvalidIndex { .. } => "invalid_index",
            Self::StructuralUpdate { .. } => "structural_update",
            Self::DuplicateAnimation { .. } => "duplicate_animation",
            Self::UnknownAnimation { .. } => "unknown_animation",
            Self::Animation(_) => "animation",
            Self::SnapshotSchema { .. } => "snapshot_schema",
            Self::SnapshotHashMismatch { .. } => "snapshot_hash_mismatch",
            Self::Serialization { .. } => "serialization",
        }
    }
}

impl fmt::Display for SceneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSchema { found, expected } => write!(
                formatter,
                "unsupported scene schema '{found}'; expected '{expected}'"
            ),
            Self::InvalidDimension { context, value } => {
                write!(formatter, "{context} must be finite and greater than zero, got {value}")
            }
            Self::InvalidColor { context, reason } => {
                write!(formatter, "invalid color for {context}: {reason}")
            }
            Self::InvalidMotionBlur { reason } => {
                write!(formatter, "invalid motion blur settings: {reason}")
            }
            Self::NodeIdMismatch { key, node } => write!(
                formatter,
                "node map key '{key}' does not match node id '{node}'"
            ),
            Self::InvalidNode { id, reason } => write!(formatter, "invalid node '{id}': {reason}"),
            Self::MissingNode { id } => write!(formatter, "node '{id}' does not exist"),
            Self::MissingParent { id, parent } => {
                write!(formatter, "node '{id}' references missing parent '{parent}'")
            }
            Self::RootHasParent { id, parent } => {
                write!(formatter, "root node '{id}' also has parent '{parent}'")
            }
            Self::DuplicateRoot { id } => write!(formatter, "root '{id}' is listed twice"),
            Self::DuplicateChild { parent, id } => write!(
                formatter,
                "node '{id}' appears more than once in the children of '{parent}'"
            ),
            Self::ParentMismatch {
                id,
                expected,
                found,
            } => write!(
                formatter,
                "node '{id}' parent mismatch: expected {expected:?}, found {found:?}"
            ),
            Self::UnlistedChild { parent, id } => write!(
                formatter,
                "node '{id}' names parent '{parent}' but is missing from its children"
            ),
            Self::NodeNotRoot { id } => {
                write!(formatter, "parentless node '{id}' is missing from the root list")
            }
            Self::Cycle { id } => write!(formatter, "node '{id}' is part of a hierarchy cycle"),
            Self::TrackMatteMissing { id, layer } => write!(
                formatter,
                "node '{id}' references missing track matte layer '{layer}'"
            ),
            Self::TrackMatteSelf { id } => {
                write!(formatter, "node '{id}' may not use itself as a track matte")
            }
            Self::TrackMatteNotSibling { id, layer } => write!(
                formatter,
                "node '{id}' track matte layer '{layer}' is not a sibling in the same scope"
            ),
            Self::TrackMatteCycle { id } => write!(
                formatter,
                "node '{id}' is part of a track matte cycle"
            ),
            Self::MissingPrecomp { id } => {
                write!(formatter, "precomposition '{id}' does not exist")
            }
            Self::DuplicatePrecomp { id } => {
                write!(formatter, "precomposition '{id}' already exists")
            }
            Self::PrecompInUse { id } => {
                write!(formatter, "precomposition '{id}' is still referenced by scene content")
            }
            Self::PrecompCycle { id } => {
                write!(formatter, "precomposition '{id}' is part of a nesting cycle")
            }
            Self::PrecompDepthExceeded { id, limit } => write!(
                formatter,
                "precomposition '{id}' exceeds the maximum nesting depth of {limit}"
            ),
            Self::InvalidPrecomp { id, reason } => {
                write!(formatter, "invalid precomposition '{id}': {reason}")
            }
            Self::NodeAlreadyExists { id } => write!(formatter, "node '{id}' already exists"),
            Self::NodeHasChildren { id } => write!(
                formatter,
                "node '{id}' has children; add subtrees one node at a time"
            ),
            Self::InvalidIndex { index, length } => {
                write!(formatter, "index {index} is out of range for length {length}")
            }
            Self::StructuralUpdate { id } => write!(
                formatter,
                "update of node '{id}' may not change id, parent, or children; use reparent"
            ),
            Self::DuplicateAnimation { node, clip } => write!(
                formatter,
                "node '{node}' already has animation clip '{clip}'"
            ),
            Self::UnknownAnimation { node, clip } => write!(
                formatter,
                "node '{node}' has no animation clip '{clip}'"
            ),
            Self::Animation(error) => write!(formatter, "animation error: {error}"),
            Self::SnapshotSchema { found } => {
                write!(formatter, "unsupported snapshot schema '{found}'")
            }
            Self::SnapshotHashMismatch { expected, actual } => write!(
                formatter,
                "snapshot hash mismatch: expected {expected}, computed {actual}"
            ),
            Self::Serialization { message } => {
                write!(formatter, "scene serialization failed: {message}")
            }
        }
    }
}

impl std::error::Error for SceneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Animation(error) => Some(error),
            _ => None,
        }
    }
}

impl From<AnimError> for SceneError {
    fn from(error: AnimError) -> Self {
        Self::Animation(error)
    }
}