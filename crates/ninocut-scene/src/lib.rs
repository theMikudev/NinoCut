//! Scene graph, stable IDs, materials, and serialization for NinoCut.
//!
//! The scene is the single addressable representation shared by HTML, 2D,
//! video, and 3D content. Nodes live in a flat map with explicit child
//! vectors, so lookup is stable and sibling order only controls z-order and
//! traversal, never identity.

mod asset;
mod error;
mod geometry;
mod hash;
mod node;
mod scene;
mod snapshot;
pub(crate) mod unique_map;
mod validate;

pub use asset::{AssetReference, AssetUsage};
pub use error::SceneError;
pub use geometry::Affine2;
pub use hash::{ContentHash, ContentHashError};
pub use node::{
    CornerRadii, Effect, ImageFit, Material, Node, NodeKind, Stroke, TextAlign, TextStyle,
};
pub use scene::{Metadata, Scene, SCENE_SCHEMA};
pub use snapshot::{SceneSnapshot, SNAPSHOT_SCHEMA};