//! Signed, static marketplace index.
//!
//! An index is a single JSON document (`ninocut.plugin-index/v1`) listing
//! plugin records. Every record carries a BLAKE3 checksum, a trusted key id,
//! and an Ed25519 signature. Records are verified before they are exposed:
//! anything unsigned, signed by an unknown key, tampered with, malformed, or
//! duplicated lands in the rejected list instead of the accepted records.
//!
//! ```json
//! {
//!   "schema": "ninocut.plugin-index/v1",
//!   "generated": "2026-12-15T00:00:00Z",
//!   "plugins": [
//!     {
//!       "id": "com.example.blur",
//!       "name": "Blur Pro",
//!       "version": "1.0.0",
//!       "description": "Gaussian blur",
//!       "author": "Example",
//!       "license": "MIT",
//!       "capabilities": ["effect"],
//!       "permissions": ["gpu"],
//!       "entrypoint": "blur.wasm",
//!       "checksum": "<64 hex characters>",
//!       "size": 1234,
//!       "key_id": "acme-2026",
//!       "signature": "<64 hex bytes>"
//!     }
//!   ]
//! }
//! ```
//!
//! The signature covers the canonical JSON of every record field except
//! `signature` itself, in the field order used by [`record_signing_payload`].
//! Key ids and signatures are carried in the index, never inferred from the
//! payload. Loading is local: [`VerifiedIndex::load_static`] reads a file and
//! performs no network access.
//!
//! Checksums are verified against payload bytes with
//! [`VerifiedRecord::verify_payload`] or
//! [`VerifiedRecord::verify_payload_file`]; an index alone cannot prove that a
//! file it does not contain matches its checksum.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use ninocut_core::NodeId;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::hex;
use crate::manifest::{
    validate_relative_entrypoint, Entrypoints, PluginCapability, PluginManifest, PluginPermission,
    PLUGIN_API_VERSION, PLUGIN_SCHEMA,
};

/// Schema identifier for a static marketplace index.
pub const INDEX_SCHEMA: &str = "ninocut.plugin-index/v1";

/// Marketplace index document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketplaceIndex {
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub generated: String,
    #[serde(default)]
    pub plugins: Vec<PluginRecord>,
}

/// One plugin record in a marketplace index.
///
/// Display fields are covered by the signature as well, so a record cannot be
/// renamed or re-described without invalidating it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginRecord {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub capabilities: Vec<PluginCapability>,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    /// Relative path of the plugin payload inside the plugin directory.
    pub entrypoint: String,
    /// BLAKE3 digest of the payload, 64 hexadecimal characters.
    pub checksum: String,
    /// Optional payload size in bytes, used for display and download limits.
    #[serde(default)]
    pub size: Option<u64>,
    /// Identifier of the trusted key that signed this record.
    #[serde(default)]
    pub key_id: String,
    /// Ed25519 signature over [`record_signing_payload`], 64 hex bytes.
    #[serde(default)]
    pub signature: Option<String>,
}

/// The exact field set covered by a record signature.
///
/// Serialized with `serde_json`, which emits struct fields in declaration
/// order; this makes the payload bytes reproducible for publishers and
/// verifiers. Do not reorder these fields without bumping [`INDEX_SCHEMA`].
#[derive(Debug, Serialize)]
struct SignedRecord<'a> {
    schema: &'static str,
    id: &'a str,
    name: &'a str,
    version: &'a str,
    description: &'a str,
    author: &'a str,
    license: &'a str,
    capabilities: Vec<&'static str>,
    permissions: Vec<&'static str>,
    entrypoint: &'a str,
    checksum: &'a str,
    size: Option<u64>,
}

impl<'a> From<&'a PluginRecord> for SignedRecord<'a> {
    fn from(record: &'a PluginRecord) -> Self {
        Self {
            schema: INDEX_SCHEMA,
            id: &record.id,
            name: &record.name,
            version: &record.version,
            description: &record.description,
            author: &record.author,
            license: &record.license,
            capabilities: record
                .capabilities
                .iter()
                .map(|capability| capability.as_str())
                .collect(),
            permissions: record
                .permissions
                .iter()
                .map(|permission| permission.as_str())
                .collect(),
            entrypoint: &record.entrypoint,
            checksum: &record.checksum,
            size: record.size,
        }
    }
}

/// Returns the canonical bytes a record signature is computed over.
pub fn record_signing_payload(record: &PluginRecord) -> Result<Vec<u8>, IndexError> {
    serde_json::to_vec(&SignedRecord::from(record))
        .map_err(|error| IndexError::Invalid(format!("cannot build signing payload: {error}")))
}

/// Signs a record with an Ed25519 key and stores the key id and signature.
///
/// Publishing tooling uses this before writing an index; the registry only
/// ever verifies.
pub fn sign_record(
    record: &mut PluginRecord,
    key_id: &str,
    signing_key: &SigningKey,
) -> Result<(), IndexError> {
    validate_key_id(key_id)?;
    let payload = record_signing_payload(record)?;
    let signature = signing_key.sign(&payload);
    record.key_id = key_id.to_string();
    record.signature = Some(hex::encode(&signature.to_bytes()));
    Ok(())
}

/// A trust store mapping key ids to Ed25519 public keys.
///
/// Trust is configured locally; nothing is fetched. Keys can be loaded from
/// this JSON shape:
///
/// ```json
/// { "keys": [ { "key_id": "acme-2026", "public_key": "<64 hex characters>" } ] }
/// ```
#[derive(Debug, Clone, Default)]
pub struct IndexTrust {
    keys: BTreeMap<String, VerifyingKey>,
}

#[derive(Debug, Deserialize)]
struct TrustFile {
    #[serde(default)]
    keys: Vec<TrustEntry>,
}

#[derive(Debug, Deserialize)]
struct TrustEntry {
    key_id: String,
    public_key: String,
}

impl IndexTrust {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses a trust document. Duplicate key ids are rejected instead of
    /// silently replacing a key.
    pub fn from_json(raw: &str) -> Result<Self, IndexError> {
        let parsed: TrustFile = serde_json::from_str(raw)
            .map_err(|error| IndexError::Invalid(format!("invalid trust JSON: {error}")))?;
        let mut trust = Self::new();
        for entry in parsed.keys {
            trust.add_key_hex(&entry.key_id, &entry.public_key)?;
        }
        Ok(trust)
    }

    pub fn add_key_hex(&mut self, key_id: &str, public_key: &str) -> Result<(), IndexError> {
        let bytes = hex::decode_public_key(public_key).ok_or_else(|| {
            IndexError::Invalid(format!(
                "public key for `{key_id}` must be 32 bytes of hexadecimal"
            ))
        })?;
        self.add_public_key(key_id, &bytes)
    }

    pub fn add_public_key(
        &mut self,
        key_id: &str,
        public_key: &[u8; 32],
    ) -> Result<(), IndexError> {
        validate_key_id(key_id)?;
        if self.keys.contains_key(key_id) {
            return Err(IndexError::Invalid(format!(
                "duplicate trust key id `{key_id}`"
            )));
        }
        let key = VerifyingKey::from_bytes(public_key)
            .map_err(|error| IndexError::Invalid(format!("invalid public key: {error}")))?;
        self.keys.insert(key_id.to_string(), key);
        Ok(())
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    #[must_use]
    pub fn contains(&self, key_id: &str) -> bool {
        self.keys.contains_key(key_id)
    }

    pub fn key_ids(&self) -> impl Iterator<Item = &str> {
        self.keys.keys().map(String::as_str)
    }

    fn get(&self, key_id: &str) -> Option<&VerifyingKey> {
        self.keys.get(key_id)
    }
}

impl MarketplaceIndex {
    pub fn from_json(raw: &str) -> Result<Self, IndexError> {
        let index: Self = serde_json::from_str(raw)
            .map_err(|error| IndexError::Invalid(format!("invalid index JSON: {error}")))?;
        if index.schema != INDEX_SCHEMA {
            return Err(IndexError::Invalid(format!(
                "unsupported index schema `{}`, expected `{INDEX_SCHEMA}`",
                index.schema
            )));
        }
        Ok(index)
    }

    /// Reads a local index file. No network access is performed.
    pub fn load_static(path: &Path) -> Result<Self, IndexError> {
        let raw = fs::read_to_string(path)?;
        Self::from_json(&raw)
    }
}

/// A record whose signature and structure have been verified.
#[derive(Debug, Clone)]
pub struct VerifiedRecord {
    record: PluginRecord,
    key_id: String,
}

impl VerifiedRecord {
    #[must_use]
    pub fn record(&self) -> &PluginRecord {
        &self.record
    }

    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    /// Verifies the BLAKE3 checksum against payload bytes.
    pub fn verify_payload(&self, payload: &[u8]) -> Result<(), IndexError> {
        let actual = blake3::hash(payload).to_hex().to_string();
        if actual.eq_ignore_ascii_case(&self.record.checksum) {
            Ok(())
        } else {
            Err(IndexError::Checksum(format!(
                "plugin `{}` expected {}, got {actual}",
                self.record.id, self.record.checksum
            )))
        }
    }

    /// Verifies the BLAKE3 checksum against a local payload file.
    pub fn verify_payload_file(&self, path: &Path) -> Result<(), IndexError> {
        let payload = fs::read(path)?;
        self.verify_payload(&payload)
    }

    /// Builds an install manifest for this record.
    ///
    /// The manifest is validated with the same rules the local registry uses,
    /// so an accepted record always yields an installable manifest.
    pub fn to_manifest(&self) -> Result<PluginManifest, IndexError> {
        let manifest = PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: self.record.id.clone(),
            name: self.record.name.clone(),
            version: self.record.version.clone(),
            api_version: PLUGIN_API_VERSION,
            description: self.record.description.clone(),
            author: self.record.author.clone(),
            license: self.record.license.clone(),
            capabilities: self.record.capabilities.clone(),
            permissions: self.record.permissions.clone(),
            entrypoints: Entrypoints {
                native: None,
                wasm: Some(self.record.entrypoint.clone()),
            },
            checksum: Some(self.record.checksum.clone()),
            signature: self.record.signature.clone(),
        };
        manifest
            .validate()
            .map_err(|error| IndexError::Invalid(format!("invalid plugin record: {error}")))?;
        Ok(manifest)
    }
}

/// Why an index record was not exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexRejection {
    Unsigned,
    UnknownKey,
    MalformedSignature,
    BadSignature,
    DuplicateRecord,
    InvalidRecord,
}

impl IndexRejection {
    /// Stable machine-readable reason code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unsigned => "plugin.index.unsigned",
            Self::UnknownKey => "plugin.index.unknown_key",
            Self::MalformedSignature => "plugin.index.malformed_signature",
            Self::BadSignature => "plugin.index.bad_signature",
            Self::DuplicateRecord => "plugin.index.duplicate_record",
            Self::InvalidRecord => "plugin.index.invalid_record",
        }
    }
}

impl fmt::Display for IndexRejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code())
    }
}

/// A record that failed verification, with its position in the index.
#[derive(Debug, Clone)]
pub struct RejectedRecord {
    pub index: usize,
    pub id: Option<String>,
    pub reason: IndexRejection,
    pub detail: String,
}

/// A verified index: only signature-verified, structurally valid records are
/// exposed in `records`. Rejections are reported, never silently dropped.
#[derive(Debug, Clone)]
pub struct VerifiedIndex {
    pub schema: String,
    pub generated: String,
    records: Vec<VerifiedRecord>,
    rejected: Vec<RejectedRecord>,
}

impl VerifiedIndex {
    /// Verifies every record and separates accepted from rejected entries.
    pub fn from_json(raw: &str, trust: &IndexTrust) -> Result<Self, IndexError> {
        let index = MarketplaceIndex::from_json(raw)?;
        Ok(Self::verify(index, trust))
    }

    /// Reads and verifies a local index file. No network access is performed.
    pub fn load_static(path: &Path, trust: &IndexTrust) -> Result<Self, IndexError> {
        let index = MarketplaceIndex::load_static(path)?;
        Ok(Self::verify(index, trust))
    }

    fn verify(index: MarketplaceIndex, trust: &IndexTrust) -> Self {
        let mut records = Vec::new();
        let mut rejected = Vec::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        for (position, record) in index.plugins.iter().enumerate() {
            match verify_record(record, trust) {
                Ok(key_id) => {
                    let key = (record.id.clone(), record.version.clone());
                    if seen.insert(key) {
                        records.push(VerifiedRecord {
                            record: record.clone(),
                            key_id,
                        });
                    } else {
                        rejected.push(RejectedRecord {
                            index: position,
                            id: Some(record.id.clone()),
                            reason: IndexRejection::DuplicateRecord,
                            detail: format!(
                                "duplicate record for `{}` version `{}`",
                                record.id, record.version
                            ),
                        });
                    }
                }
                Err((reason, detail)) => rejected.push(RejectedRecord {
                    index: position,
                    id: Some(record.id.clone()),
                    reason,
                    detail,
                }),
            }
        }
        records.sort_by(|left, right| {
            left.record
                .id
                .cmp(&right.record.id)
                .then_with(|| left.record.version.cmp(&right.record.version))
        });
        Self {
            schema: index.schema,
            generated: index.generated,
            records,
            rejected,
        }
    }

    #[must_use]
    pub fn records(&self) -> &[VerifiedRecord] {
        &self.records
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedRecord] {
        &self.rejected
    }

    /// Finds a verified record by plugin id.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&VerifiedRecord> {
        self.records
            .iter()
            .find(|record| record.record.id == id)
    }

    /// Returns verified records that declare a capability, sorted by id and
    /// version. This is the agent-facing capability discovery path.
    #[must_use]
    pub fn by_capability(&self, capability: PluginCapability) -> Vec<&VerifiedRecord> {
        self.records
            .iter()
            .filter(|record| record.record.capabilities.contains(&capability))
            .collect()
    }
}

fn verify_record(
    record: &PluginRecord,
    trust: &IndexTrust,
) -> Result<String, (IndexRejection, String)> {
    let Some(signature_hex) = record.signature.as_deref() else {
        return Err((
            IndexRejection::Unsigned,
            "record has no signature".to_string(),
        ));
    };
    if record.key_id.trim().is_empty() {
        return Err((
            IndexRejection::UnknownKey,
            "record has no key id".to_string(),
        ));
    }
    let Some(key) = trust.get(record.key_id.as_str()) else {
        return Err((
            IndexRejection::UnknownKey,
            format!("key `{}` is not trusted", record.key_id),
        ));
    };
    let Some(signature_bytes) = hex::decode_signature(signature_hex.trim()) else {
        return Err((
            IndexRejection::MalformedSignature,
            "signature must be 64 bytes of hexadecimal".to_string(),
        ));
    };
    let payload = record_signing_payload(record)
        .map_err(|error| (IndexRejection::InvalidRecord, error.to_string()))?;
    let signature = Signature::from_bytes(&signature_bytes);
    if key.verify_strict(&payload, &signature).is_err() {
        return Err((
            IndexRejection::BadSignature,
            "Ed25519 signature does not verify".to_string(),
        ));
    }
    validate_record(record).map_err(|error| (IndexRejection::InvalidRecord, error))?;
    Ok(record.key_id.clone())
}

fn validate_record(record: &PluginRecord) -> Result<(), String> {
    if record.name.trim().is_empty() {
        return Err("record name must not be empty".to_string());
    }
    NodeId::new(&record.id)
        .map_err(|error| format!("invalid plugin id `{}`: {error}", record.id))?;
    Version::parse(&record.version)
        .map_err(|error| format!("invalid plugin version `{}`: {error}", record.version))?;
    if !hex::is_blake3_hex(&record.checksum) {
        return Err("checksum must be a 64-character hexadecimal BLAKE3 digest".to_string());
    }
    validate_relative_entrypoint("wasm", &record.entrypoint)
        .map_err(|error| format!("invalid entrypoint `{}`: {error}", record.entrypoint))?;
    if record.capabilities.is_empty() {
        return Err("record must declare at least one capability".to_string());
    }
    Ok(())
}

fn validate_key_id(key_id: &str) -> Result<(), IndexError> {
    if key_id.is_empty() || key_id.len() > 64 {
        return Err(IndexError::Invalid(
            "key id must be 1 to 64 characters".to_string(),
        ));
    }
    if !key_id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
    {
        return Err(IndexError::Invalid(format!(
            "key id `{key_id}` contains unsupported characters"
        )));
    }
    Ok(())
}

/// Errors returned by marketplace index loading and verification.
#[derive(Debug)]
pub enum IndexError {
    Io(io::Error),
    Invalid(String),
    Checksum(String),
}

impl IndexError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "plugin.index.io",
            Self::Invalid(_) => "plugin.index.invalid",
            Self::Checksum(_) => "plugin.index.checksum",
        }
    }
}

impl fmt::Display for IndexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "index I/O error: {error}"),
            Self::Invalid(message) => formatter.write_str(message),
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
        }
    }
}

impl std::error::Error for IndexError {}

impl From<io::Error> for IndexError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::{record_signing_payload, IndexTrust, MarketplaceIndex, PluginRecord};
    use crate::manifest::{PluginCapability, PluginPermission};

    fn unsigned_record() -> PluginRecord {
        PluginRecord {
            id: "com.example.blur".to_string(),
            name: "Blur Pro".to_string(),
            version: "1.0.0".to_string(),
            description: "Gaussian blur".to_string(),
            author: "Example".to_string(),
            license: "MIT".to_string(),
            capabilities: vec![PluginCapability::Effect],
            permissions: vec![PluginPermission::Gpu],
            entrypoint: "blur.wasm".to_string(),
            checksum: "0".repeat(64),
            size: Some(1024),
            key_id: String::new(),
            signature: None,
        }
    }

    #[test]
    fn signing_payload_is_stable_and_excludes_signature_fields() {
        let record = unsigned_record();
        let first = record_signing_payload(&record).unwrap();
        let second = record_signing_payload(&record).unwrap();
        assert_eq!(first, second);

        let mut changed = record.clone();
        changed.key_id = "other-key".to_string();
        changed.signature = Some("ff".repeat(64));
        assert_eq!(record_signing_payload(&changed).unwrap(), first);

        let mut renamed = record.clone();
        renamed.name = "Blur Lite".to_string();
        assert_ne!(record_signing_payload(&renamed).unwrap(), first);
    }

    #[test]
    fn rejects_duplicate_trust_keys_and_bad_public_keys() {
        let mut trust = IndexTrust::new();
        let key = "11".repeat(32);
        trust.add_key_hex("acme-2026", &key).unwrap();
        assert!(trust.add_key_hex("acme-2026", &key).is_err());
        assert!(trust.add_key_hex("acme-2027", "not-hex").is_err());
        assert!(trust.contains("acme-2026"));
    }

    #[test]
    fn rejects_wrong_index_schema() {
        let raw = r#"{ "schema": "ninocut.plugin-index/v9", "plugins": [] }"#;
        assert!(MarketplaceIndex::from_json(raw).is_err());
    }
}