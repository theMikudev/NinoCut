//! Scene graph, stable IDs, materials, and serialization for NinoCut.
//!
//! The scene is the single addressable representation shared by HTML, 2D,
//! video, and 3D content. Nodes live in a flat map with explicit child
//! vectors, so lookup is stable and sibling order only controls z-order and
//! traversal, never identity.

mod asset;
mod error;
mod geometry;
mod gradient;
mod graph;
mod hash;
mod mask;
mod motion_blur;
mod node;
mod path;
mod precomp;
mod scene;
mod snapshot;
mod tags;
mod track_matte;
pub(crate) mod unique_map;
mod validate;

pub use asset::{AssetReference, AssetUsage};
pub use error::SceneError;
pub use geometry::Affine2;
pub use gradient::{
    Gradient, GradientKind, GradientStop, RadialShape, StrokeGradient, MAX_GRADIENT_STOPS,
};
pub use hash::{ContentHash, ContentHashError};
pub use mask::{
    Mask, MaskId, MaskMode, MaskShape, MAX_MASKS_PER_NODE, MAX_MASK_POLYGON_POINTS,
};
pub use motion_blur::{
    MotionBlurSettings, DEFAULT_MOTION_BLUR_SAMPLES, DEFAULT_SHUTTER_ANGLE_DEGREES,
    MAX_MOTION_BLUR_SAMPLES, MAX_SHUTTER_ANGLE_DEGREES, MIN_MOTION_BLUR_SAMPLES,
};
pub use node::{
    AnchorMode, CornerRadii, Effect, FontStyle, HTML_PARSE_EFFECT_SOURCE, ImageFit, Material, Node,
    NodeKind, PluginEffect, Stroke, TextAlign, TextStyle, TextBoxSize,
};
pub use path::{
    flatten_path, FlattenedPath, PathCommand, PathContour, PathFillRule, MAX_PATH_COMMANDS,
    PATH_CUBIC_SEGMENTS,
};
pub use precomp::{
    precomp_local_time, scope_node_id, PrecompDefinition, TimeRemap, TimeRemapKeyframe,
    MAX_PRECOMP_DEPTH, MAX_TIME_REMAP_KEYFRAMES,
};
pub use scene::{Metadata, Scene, SCENE_SCHEMA};
pub use snapshot::{SceneSnapshot, SNAPSHOT_SCHEMA};
pub use tags::{normalize_tag, validate_tag, MAX_TAGS_PER_NODE, MAX_TAG_LENGTH};
pub use track_matte::{TrackMatte, TrackMatteMode};