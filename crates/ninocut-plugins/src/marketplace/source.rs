//! Local and in-memory sources for marketplace indexes and plugin payloads.
//!
//! There is deliberately no HTTP client here. An embedder that learns a remote
//! URL later implements [`IndexSource`] or [`PayloadSource`] in its own crate
//! and passes it to [`MarketplaceClient`](super::MarketplaceClient); the
//! marketplace crate itself only reads files and memory.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::index::VerifiedRecord;

use super::MarketplaceError;

/// A source of marketplace index bytes.
///
/// The bytes are parsed and signature-verified by the client; a source does not
/// have to be trusted.
pub trait IndexSource {
    fn load(&self) -> Result<Vec<u8>, MarketplaceError>;
}

/// A single index file on the local filesystem.
#[derive(Debug, Clone)]
pub struct LocalFile {
    path: PathBuf,
}

impl LocalFile {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    #[must_use]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl IndexSource for LocalFile {
    fn load(&self) -> Result<Vec<u8>, MarketplaceError> {
        Ok(fs::read(&self.path)?)
    }
}

/// An index held in memory. Used by tests and by embedders that already fetched
/// bytes through their own transport.
#[derive(Debug, Clone)]
pub struct MemoryIndex {
    bytes: Vec<u8>,
}

impl MemoryIndex {
    #[must_use]
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
        }
    }
}

impl IndexSource for MemoryIndex {
    fn load(&self) -> Result<Vec<u8>, MarketplaceError> {
        Ok(self.bytes.clone())
    }
}

/// A source of plugin payload bytes for one verified record.
pub trait PayloadSource {
    /// Returns the payload bytes for `record`.
    fn load(&self, record: &VerifiedRecord) -> Result<Vec<u8>, MarketplaceError>;
}

/// Payloads held in memory, keyed by plugin id. Used by tests and by embedders
/// that fetched payloads themselves.
#[derive(Debug, Clone, Default)]
pub struct MemoryPayloads {
    payloads: BTreeMap<String, Vec<u8>>,
}

impl MemoryPayloads {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces the payload for `plugin_id`.
    pub fn insert(&mut self, plugin_id: &str, bytes: impl Into<Vec<u8>>) {
        self.payloads.insert(plugin_id.to_string(), bytes.into());
    }

    #[must_use]
    pub fn contains(&self, plugin_id: &str) -> bool {
        self.payloads.contains_key(plugin_id)
    }
}

impl PayloadSource for MemoryPayloads {
    fn load(&self, record: &VerifiedRecord) -> Result<Vec<u8>, MarketplaceError> {
        let id = &record.record().id;
        self.payloads
            .get(id)
            .cloned()
            .ok_or_else(|| MarketplaceError::NotFound(format!("no payload for plugin `{id}`")))
    }
}