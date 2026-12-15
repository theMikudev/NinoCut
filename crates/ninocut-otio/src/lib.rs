//! OpenTimelineIO interchange for NinoCut.
//!
//! This crate owns a pure-Rust serde model of the OTIO JSON schema. It has no
//! C++ runtime dependency and performs no network access. Unknown fields are
//! preserved verbatim, and constructs that cannot be mapped are reported as
//! typed warnings instead of being dropped silently.

pub mod error;
pub mod io;
pub mod items;
pub mod media;
pub mod metadata;
pub mod schema;
pub mod time;
pub mod timeline;

pub use error::OtioError;
pub use io::{
    export_timeline, export_timeline_compact, import_timeline, timeline_from_json,
    timeline_to_json, validate_timeline, ExportResult, ImportResult, OtioWarning, WarningCode,
};
pub use items::{
    Clip, FramePlacement, Gap, Marker, Placement, PlacementKind, Stack, StackChild, Timeline, Track,
    TrackChild, Transition, UnsupportedChild,
};
pub use media::{
    ExternalReference, GeneratorReference, ImageSequenceReference, MediaPolicy, MediaReference,
    MissingReference,
};
pub use metadata::{Metadata, NinoCutMetadata, NAMESPACE, NINOCUT_SCHEMA};
pub use schema::{expect_kind, SchemaKind, SchemaTag};
pub use time::{RationalTime, TimeRange};
pub use timeline::{from_timeline, to_timeline, TimelineExport, TimelineImport};