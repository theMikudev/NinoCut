//! Marketplace client implementation: refresh, search, install, and publish.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::SigningKey;

use crate::index::{
    sign_record, IndexError, IndexTrust, MarketplaceIndex, PluginRecord, VerifiedIndex,
    VerifiedRecord, INDEX_SCHEMA,
};
use crate::manifest::{PluginCapability, PluginManifest};
use crate::registry::{InstalledPlugin, PluginRegistry};
use crate::PluginError;

use super::source::{IndexSource, PayloadSource};

/// File name of the cached verified index inside the cache directory.
pub const INDEX_FILE: &str = "index.json";
/// Maximum accepted index size in bytes.
pub const MAX_INDEX_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum accepted plugin payload size in bytes, matching the registry limit.
pub const MAX_PAYLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Errors returned by the marketplace client.
#[derive(Debug)]
pub enum MarketplaceError {
    Io(io::Error),
    Manifest(PluginError),
    Invalid(String),
    NotFound(String),
    Checksum(String),
    UnsafePath(String),
    ResourceLimit(String),
    Unsupported(String),
}

impl MarketplaceError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "plugin.marketplace.io",
            Self::Manifest(_) => "plugin.marketplace.manifest",
            Self::Invalid(_) => "plugin.marketplace.invalid",
            Self::NotFound(_) => "plugin.marketplace.not_found",
            Self::Checksum(_) => "plugin.marketplace.checksum",
            Self::UnsafePath(_) => "plugin.marketplace.unsafe_path",
            Self::ResourceLimit(_) => "plugin.marketplace.resource_limit",
            Self::Unsupported(_) => "plugin.marketplace.unsupported",
        }
    }
}

impl fmt::Display for MarketplaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "marketplace I/O error: {error}"),
            Self::Manifest(error) => write!(formatter, "invalid plugin manifest: {error}"),
            Self::Invalid(message) => formatter.write_str(message),
            Self::NotFound(message) => formatter.write_str(message),
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafePath(message) => write!(formatter, "unsafe path: {message}"),
            Self::ResourceLimit(message) => write!(formatter, "resource limit: {message}"),
            Self::Unsupported(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for MarketplaceError {}

impl From<io::Error> for MarketplaceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<IndexError> for MarketplaceError {
    fn from(error: IndexError) -> Self {
        match error {
            IndexError::Invalid(message) => Self::Invalid(message),
            IndexError::Checksum(message) => Self::Checksum(message),
            IndexError::Io(error) => Self::Io(error),
        }
    }
}

impl From<PluginError> for MarketplaceError {
    fn from(error: PluginError) -> Self {
        Self::Manifest(error)
    }
}

/// Result of refreshing the local cache from an index source.
#[derive(Debug, Clone)]
pub struct RefreshReport {
    /// Number of signature-verified records in the cached index.
    pub accepted: usize,
    /// Number of records that were rejected and not exposed.
    pub rejected: usize,
    /// Path of the cached index file.
    pub index: PathBuf,
}

/// A verified record plus the index file a publish wrote.
#[derive(Debug, Clone)]
pub struct PublishReport {
    pub record: PluginRecord,
    pub index: PathBuf,
}

/// Inputs for [`MarketplaceClient::publish`].
#[derive(Debug)]
pub struct PublishRequest<'a> {
    pub manifest: &'a PluginManifest,
    /// Payload file whose BLAKE3 digest becomes the record checksum.
    pub payload: &'a Path,
    pub key_id: &'a str,
    pub signing_key: &'a SigningKey,
    /// Caller-provided timestamp; the client never reads the wall clock.
    pub generated: &'a str,
}

/// Search filter for verified marketplace records.
#[derive(Debug, Clone, Default)]
pub struct MarketplaceQuery {
    /// Case-insensitive substring matched against id, name, description,
    /// author, and capability names. Empty matches everything.
    pub text: String,
    /// Require this capability.
    pub capability: Option<PluginCapability>,
    /// Require this entrypoint, matched exactly or as a path suffix.
    pub entrypoint: Option<String>,
}

impl MarketplaceQuery {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            capability: None,
            entrypoint: None,
        }
    }

    #[must_use]
    pub fn with_capability(mut self, capability: PluginCapability) -> Self {
        self.capability = Some(capability);
        self
    }

    #[must_use]
    pub fn with_entrypoint(mut self, entrypoint: impl Into<String>) -> Self {
        self.entrypoint = Some(entrypoint.into());
        self
    }

    fn matches(&self, record: &PluginRecord) -> bool {
        if let Some(capability) = self.capability {
            if !record.capabilities.contains(&capability) {
                return false;
            }
        }
        if let Some(filter) = &self.entrypoint {
            let filter = filter.trim();
            if record.entrypoint != filter && !record.entrypoint.ends_with(&format!("/{filter}")) {
                return false;
            }
        }
        let text = self.text.trim().to_lowercase();
        if text.is_empty() {
            return true;
        }
        record.id.to_lowercase().contains(&text)
            || record.name.to_lowercase().contains(&text)
            || record.description.to_lowercase().contains(&text)
            || record.author.to_lowercase().contains(&text)
            || record
                .capabilities
                .iter()
                .any(|capability| capability.as_str().contains(&text))
    }
}

/// Local marketplace client: a signed index cache plus file/in-memory install
/// and publish flows.
///
/// The client is deterministic: it never reads the wall clock or performs
/// network access, and every write is atomic.
#[derive(Debug, Clone)]
pub struct MarketplaceClient {
    trust: IndexTrust,
    cache_dir: PathBuf,
}

impl MarketplaceClient {
    /// Creates a client. The cache directory is created lazily on the first
    /// refresh, so constructing a client performs no I/O.
    #[must_use]
    pub fn new(trust: IndexTrust, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            trust,
            cache_dir: cache_dir.into(),
        }
    }

    #[must_use]
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    #[must_use]
    pub fn index_path(&self) -> PathBuf {
        self.cache_dir.join(INDEX_FILE)
    }

    /// Reads, verifies, and caches an index from a source.
    ///
    /// The verified bytes - not a re-serialized copy - are written so publisher
    /// signatures stay intact. A failed parse or verification leaves the
    /// previous cache untouched.
    pub fn refresh(&self, source: &dyn IndexSource) -> Result<RefreshReport, MarketplaceError> {
        let bytes = source.load()?;
        if bytes.len() as u64 > MAX_INDEX_BYTES {
            return Err(MarketplaceError::ResourceLimit(format!(
                "index of {} bytes exceeds the {MAX_INDEX_BYTES} byte limit",
                bytes.len()
            )));
        }
        let raw = std::str::from_utf8(&bytes)
            .map_err(|error| MarketplaceError::Invalid(format!("index is not UTF-8: {error}")))?;
        let verified = VerifiedIndex::from_json(raw, &self.trust)?;
        fs::create_dir_all(&self.cache_dir)?;
        let path = self.index_path();
        write_atomic(&path, &bytes)?;
        Ok(RefreshReport {
            accepted: verified.records().len(),
            rejected: verified.rejected().len(),
            index: path,
        })
    }

    /// Loads and verifies the cached index. No network access is performed.
    pub fn cached(&self) -> Result<VerifiedIndex, MarketplaceError> {
        let path = self.index_path();
        if !path.is_file() {
            return Err(MarketplaceError::NotFound(format!(
                "no cached marketplace index at `{}`",
                path.display()
            )));
        }
        Ok(VerifiedIndex::load_static(&path, &self.trust)?)
    }

    /// Searches verified records in the cached index.
    pub fn search(
        &self,
        query: &MarketplaceQuery,
    ) -> Result<Vec<VerifiedRecord>, MarketplaceError> {
        let index = self.cached()?;
        Ok(index
            .records()
            .iter()
            .filter(|record| query.matches(record.record()))
            .cloned()
            .collect())
    }

    /// Installs a verified record through the registry at
    /// `cache_dir/install/plugins`, which serves as a scratch install root.
    ///
    /// The registry copies the staged plugin directory, verifies the payload
    /// checksum again, and enables the plugin. Use
    /// [`install_into`](Self::install_into) to install into a registry the
    /// caller owns.
    pub fn install(
        &self,
        record: &VerifiedRecord,
        source: &dyn PayloadSource,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        let registry = PluginRegistry::new(self.cache_dir.join("install"))?;
        self.install_into(record, source, &registry)
    }

    /// Downloads and verifies one payload, then writes it atomically to
    /// `cache_dir/downloads/<checksum>.bin` and returns that path.
    ///
    /// The file name is derived from the verified BLAKE3 checksum, never from
    /// plugin-controlled strings, so a record cannot steer the write outside
    /// the download directory.
    pub fn download(
        &self,
        record: &VerifiedRecord,
        source: &dyn PayloadSource,
    ) -> Result<PathBuf, MarketplaceError> {
        let payload = fetch_verified_payload(record, source)?;
        let directory = self.cache_dir.join("downloads");
        fs::create_dir_all(&directory)?;
        let path = directory.join(format!("{}.bin", record.record().checksum));
        write_atomic(&path, &payload)?;
        Ok(path)
    }

    /// Downloads, verifies, stages, and installs a record into `registry`.
    ///
    /// The payload is written to a `.tmp` file inside a private staging
    /// directory and renamed into place; the staging directory is removed on
    /// success and on failure, so no partial plugin remains.
    pub fn install_into(
        &self,
        record: &VerifiedRecord,
        source: &dyn PayloadSource,
        registry: &PluginRegistry,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        let data = record.record();
        let manifest = record.to_manifest()?;
        let payload = fetch_verified_payload(record, source)?;

        let staging = self.staging_dir();
        fs::create_dir_all(&staging)?;
        let staged = (|| -> Result<InstalledPlugin, MarketplaceError> {
            let manifest_json = serde_json::to_vec_pretty(&manifest)
                .map_err(|error| MarketplaceError::Invalid(format!("cannot encode manifest: {error}")))?;
            write_atomic(&staging.join("manifest.json"), &manifest_json)?;
            let destination = safe_join(&staging, &data.entrypoint)?;
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            write_atomic(&destination, &payload)?;
            let staged_manifest = PluginManifest::from_path(&staging.join("manifest.json"))?;
            staged_manifest.verify_checksum(&staging)?;
            Ok(registry.install_from_dir(&staging, true)?)
        })();
        let _ = fs::remove_dir_all(&staging);
        staged
    }

    /// Builds, signs, and atomically writes a single-record index file.
    ///
    /// Publishing supports plugins with a wasm entrypoint; index schema v1
    /// records carry exactly one entrypoint and cannot describe a native-only
    /// plugin without a schema change.
    pub fn publish(
        &self,
        request: &PublishRequest<'_>,
        index_path: &Path,
    ) -> Result<PublishReport, MarketplaceError> {
        let mut record = build_record(request.manifest, request.payload)?;
        sign_record(&mut record, request.key_id, request.signing_key)?;
        let index = MarketplaceIndex {
            schema: INDEX_SCHEMA.to_string(),
            generated: request.generated.to_string(),
            plugins: vec![record.clone()],
        };
        let bytes = serde_json::to_vec_pretty(&index)
            .map_err(|error| MarketplaceError::Invalid(format!("cannot encode index: {error}")))?;
        if let Some(parent) = index_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        write_atomic(index_path, &bytes)?;
        Ok(PublishReport {
            record,
            index: index_path.to_path_buf(),
        })
    }

    fn staging_dir(&self) -> PathBuf {
        static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        self.cache_dir.join("staging").join(format!(
            "stage-{}-{unique}",
            std::process::id()
        ))
    }
}

/// Fetches a payload, enforces the size limit, and verifies its checksum.
fn fetch_verified_payload(
    record: &VerifiedRecord,
    source: &dyn PayloadSource,
) -> Result<Vec<u8>, MarketplaceError> {
    let payload = source.load(record)?;
    if payload.len() as u64 > MAX_PAYLOAD_BYTES {
        return Err(MarketplaceError::ResourceLimit(format!(
            "payload of {} bytes exceeds the {MAX_PAYLOAD_BYTES} byte limit",
            payload.len()
        )));
    }
    record.verify_payload(&payload)?;
    Ok(payload)
}

/// Builds an unsigned [`PluginRecord`] from a manifest and a payload file.
///
/// The checksum always covers the bytes that are published. If the manifest
/// already declares a checksum it must match, so a stale manifest cannot be
/// re-signed silently.
pub fn build_record(
    manifest: &PluginManifest,
    payload: &Path,
) -> Result<PluginRecord, MarketplaceError> {
    manifest.validate()?;
    let Some(entrypoint) = manifest.entrypoints.wasm.as_deref() else {
        return Err(MarketplaceError::Unsupported(
            "index schema v1 records carry a wasm entrypoint; native-only plugins cannot be published yet"
                .to_string(),
        ));
    };
    let metadata = fs::metadata(payload)?;
    if !metadata.is_file() {
        return Err(MarketplaceError::Invalid(format!(
            "payload `{}` is not a regular file",
            payload.display()
        )));
    }
    if metadata.len() > MAX_PAYLOAD_BYTES {
        return Err(MarketplaceError::ResourceLimit(format!(
            "payload of {} bytes exceeds the {MAX_PAYLOAD_BYTES} byte limit",
            metadata.len()
        )));
    }
    let bytes = fs::read(payload)?;
    let checksum = blake3::hash(&bytes).to_hex().to_string();
    if let Some(expected) = &manifest.checksum {
        if !expected.eq_ignore_ascii_case(&checksum) {
            return Err(MarketplaceError::Checksum(format!(
                "manifest declares checksum {expected}, payload is {checksum}"
            )));
        }
    }
    Ok(PluginRecord {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        author: manifest.author.clone(),
        license: manifest.license.clone(),
        capabilities: manifest.capabilities.clone(),
        permissions: manifest.permissions.clone(),
        entrypoint: entrypoint.to_string(),
        checksum,
        size: Some(bytes.len() as u64),
        key_id: String::new(),
        signature: None,
    })
}

/// Joins a validated plugin-relative path to `root`, rejecting escapes.
fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, MarketplaceError> {
    let path = Path::new(relative);
    if relative.trim().is_empty()
        || relative.contains('\\')
        || relative.contains(':')
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(MarketplaceError::UnsafePath(format!(
            "`{relative}` must be a relative path inside the plugin directory"
        )));
    }
    Ok(root.join(path))
}

/// Writes bytes to `path` through a sibling `.tmp` file and a rename.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), MarketplaceError> {
    let file_name = path.file_name().ok_or_else(|| {
        MarketplaceError::Invalid(format!("`{}` is not a file path", path.display()))
    })?;
    let mut temporary = OsString::from(".");
    temporary.push(file_name);
    temporary.push(".tmp");
    let temporary = path.with_file_name(temporary);

    let write = (|| -> io::Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write {
        let _ = fs::remove_file(&temporary);
        return Err(MarketplaceError::Io(error));
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        MarketplaceError::Io(error)
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{safe_join, write_atomic, MarketplaceError};

    fn temp_root(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-marketplace-unit-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    #[test]
    fn rejects_escaping_relative_paths() {
        let root = temp_root("safe-join");
        for relative in ["../escape", "nested/../../escape", "C:\\escape", "/escape"] {
            let error = safe_join(&root, relative).expect_err("escape must be rejected");
            assert_eq!(error.code(), "plugin.marketplace.unsafe_path");
        }
        assert_eq!(
            safe_join(&root, "effects/blur.wasm").expect("inside path"),
            root.join("effects").join("blur.wasm")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn atomic_writes_replace_content_and_leave_no_temporary_file() {
        let root = temp_root("atomic");
        let path = root.join("index.json");
        write_atomic(&path, b"first").expect("first write");
        write_atomic(&path, b"second").expect("second write");
        assert_eq!(fs::read(&path).expect("read"), b"second");
        let leftovers: Vec<_> = fs::read_dir(&root)
            .expect("read temp root")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files left behind");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(
            MarketplaceError::Invalid("x".to_string()).code(),
            "plugin.marketplace.invalid"
        );
        assert_eq!(
            MarketplaceError::UnsafePath("x".to_string()).code(),
            "plugin.marketplace.unsafe_path"
        );
        assert_eq!(
            MarketplaceError::Unsupported("x".to_string()).code(),
            "plugin.marketplace.unsupported"
        );
    }
}