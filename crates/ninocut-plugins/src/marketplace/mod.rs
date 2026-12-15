//! Signed marketplace index client: refresh, search, download, install, publish.
//!
//! The client models a local index file plus optional feeds. It never performs
//! network access: callers provide index and payload bytes through the
//! [`IndexSource`] and [`PayloadSource`] traits, so a future HTTP transport can
//! live in the CLI without changing this crate.
//!
//! Trust rules are shared with [`crate::index`]: records must be signed by a
//! key in the local [`IndexTrust`], and unsigned, unknown-key, tampered, or
//! structurally invalid records are reported as rejected and never exposed.
//! Index and payload writes are atomic: bytes go to a sibling `.tmp` file that
//! is renamed over the target, so a crash never leaves a half-written index or
//! payload in place.

mod client;
mod source;

pub use client::{
    build_record, MarketplaceClient, MarketplaceError, MarketplaceQuery, PublishReport,
    PublishRequest, RefreshReport, INDEX_FILE, MAX_INDEX_BYTES, MAX_PAYLOAD_BYTES,
};
pub use source::{IndexSource, LocalFile, MemoryIndex, MemoryPayloads, PayloadSource};