//! HTTP GitHub marketplace client: refresh, local search, plugin info,
//! release versions, install, and update.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fsutil;
use crate::hex;
use crate::manifest::{
    blake3_hex, validate_wasm_header, PluginManifest, MAX_METADATA_BYTES, PLUGIN_WASM_FILE,
};
use crate::registry::{InstalledPlugin, PluginRegistry, MAX_PLUGIN_WASM_BYTES};
use crate::PluginError;

use super::error::MarketplaceError;
use super::index::{
    MarketplaceEntry, MarketplaceIndex, RepositoryRef, ResolvedEntry, DEFAULT_MARKETPLACE_REF,
    DEFAULT_MARKETPLACE_REPOSITORY,
};
use super::release::{
    build_releases, select_release, GitHubRelease, PluginRelease, MAX_RELEASES,
    MAX_RELEASE_API_BYTES, MAX_RELEASE_PAGES, RELEASES_PER_PAGE,
};

/// Default GitHub API base.
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
/// Default GitHub raw content base.
pub const DEFAULT_RAW_BASE: &str = "https://raw.githubusercontent.com";
/// Cached main index file name.
pub const CACHE_INDEX_FILE: &str = "marketplace.json";
/// Cached main index metadata file name.
pub const CACHE_META_FILE: &str = "meta.json";
/// Maximum accepted marketplace index file size.
pub const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum accepted contents API response size.
pub const MAX_CONTENTS_RESPONSE_BYTES: u64 = 256 * 1024;
/// Maximum accepted cached metadata file size.
pub const MAX_META_BYTES: u64 = 64 * 1024;
const USER_AGENT: &str = "NinoCut-Plugin-Client";

/// Configuration for the GitHub marketplace client.
#[derive(Debug, Clone)]
pub struct MarketplaceConfig {
    pub api_base: String,
    pub raw_base: String,
    pub repository: String,
    pub git_ref: String,
    pub cache_dir: PathBuf,
}

impl MarketplaceConfig {
    /// Creates a configuration with GitHub defaults and the given cache
    /// directory. Environment overrides are applied by [`from_env`](Self::from_env).
    #[must_use]
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            api_base: DEFAULT_API_BASE.to_string(),
            raw_base: DEFAULT_RAW_BASE.to_string(),
            repository: DEFAULT_MARKETPLACE_REPOSITORY.to_string(),
            git_ref: DEFAULT_MARKETPLACE_REF.to_string(),
            cache_dir: cache_dir.into(),
        }
    }

    /// Creates a configuration reading `NINOCUT_GITHUB_API_BASE` and
    /// `NINOCUT_GITHUB_RAW_BASE` when set and non-empty.
    #[must_use]
    pub fn from_env(cache_dir: impl Into<PathBuf>) -> Self {
        let mut config = Self::new(cache_dir);
        if let Some(value) = env_non_empty("NINOCUT_GITHUB_API_BASE") {
            config.api_base = trim_base(&value);
        }
        if let Some(value) = env_non_empty("NINOCUT_GITHUB_RAW_BASE") {
            config.raw_base = trim_base(&value);
        }
        config
    }

    #[must_use]
    pub fn with_api_base(mut self, base: impl Into<String>) -> Self {
        self.api_base = trim_base(&base.into());
        self
    }

    #[must_use]
    pub fn with_raw_base(mut self, base: impl Into<String>) -> Self {
        self.raw_base = trim_base(&base.into());
        self
    }

    /// Validates and sets the index repository as `OWNER/REPO`.
    pub fn with_repository(mut self, repository: impl Into<String>) -> Result<Self, MarketplaceError> {
        let parsed = RepositoryRef::parse_slug(&repository.into())?;
        self.repository = parsed.full_name();
        Ok(self)
    }

    #[must_use]
    pub fn with_ref(mut self, git_ref: impl Into<String>) -> Self {
        self.git_ref = git_ref.into();
        self
    }
}

/// Cached main index metadata written beside `marketplace.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CacheMeta {
    pub sha: String,
    pub repository: String,
    #[serde(rename = "ref")]
    pub reference: String,
}

/// Result of a marketplace refresh.
#[derive(Debug, Clone, Serialize)]
pub struct RefreshReport {
    pub changed: bool,
    pub unchanged: bool,
    pub sha: String,
    pub repository: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub plugins: usize,
    pub index: PathBuf,
    pub meta: PathBuf,
}

/// Validate metadata plus repository information for one marketplace plugin.
#[derive(Debug, Clone, Serialize)]
pub struct PluginInfo {
    pub name: String,
    pub repository: String,
    pub owner: String,
    pub repo: String,
    pub manifest: PluginManifest,
}

/// Release list for one marketplace plugin repository.
#[derive(Debug, Clone, Serialize)]
pub struct VersionsReport {
    pub name: String,
    pub repository: String,
    pub owner: String,
    pub repo: String,
    pub versions: Vec<PluginRelease>,
}

#[derive(Debug, Deserialize)]
struct ContentsResponse {
    #[serde(default)]
    sha: String,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// HTTP client for the GitHub-hosted effect-plugin marketplace.
#[derive(Debug, Clone)]
pub struct MarketplaceClient {
    config: MarketplaceConfig,
    agent: ureq::Agent,
}

impl MarketplaceClient {
    /// Creates a client. Constructing a client performs no network or
    /// filesystem I/O.
    #[must_use]
    pub fn new(config: MarketplaceConfig) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(10))
            .build();
        Self { config, agent }
    }

    #[must_use]
    pub fn config(&self) -> &MarketplaceConfig {
        &self.config
    }

    #[must_use]
    pub fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    #[must_use]
    pub fn index_path(&self) -> PathBuf {
        self.config.cache_dir.join(CACHE_INDEX_FILE)
    }

    #[must_use]
    pub fn meta_path(&self) -> PathBuf {
        self.config.cache_dir.join(CACHE_META_FILE)
    }

    fn api_url(&self, path: &str) -> String {
        format!("{}{}", self.config.api_base.trim_end_matches('/'), path)
    }

    fn raw_url(&self, repository: &RepositoryRef, reference: &str, file: &str) -> String {
        format!(
            "{}/{}/{}/{}/{}",
            self.config.raw_base.trim_end_matches('/'),
            repository.owner,
            repository.repo,
            reference,
            file
        )
    }

    fn repository_ref(&self) -> Result<RepositoryRef, MarketplaceError> {
        RepositoryRef::parse_slug(&self.config.repository)
    }

    fn validate_ref(&self) -> Result<&str, MarketplaceError> {
        let reference = self.config.git_ref.trim();
        if reference.is_empty()
            || !reference
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "-_./".contains(character))
        {
            return Err(MarketplaceError::Invalid(format!(
                "invalid marketplace index ref `{}`",
                self.config.git_ref
            )));
        }
        Ok(reference)
    }

    /// Refreshes the cached main marketplace index.
    ///
    /// The contents API is queried for the Git blob sha. If the cached metadata
    /// still matches the sha, repository, and ref, the index file is not
    /// downloaded again.
    pub fn refresh(&self) -> Result<RefreshReport, MarketplaceError> {
        let repository = self.repository_ref()?;
        let repository_name = repository.full_name();
        let reference = self.validate_ref()?.to_string();
        let contents_url = self.api_url(&format!(
            "/repos/{repository_name}/contents/marketplace.json?ref={reference}"
        ));
        let contents_bytes = self.get_bytes(
            &contents_url,
            MAX_CONTENTS_RESPONSE_BYTES,
            "application/vnd.github+json",
        )?;
        let contents: ContentsResponse = parse_json(&contents_bytes, &contents_url)?;
        if let Some(kind) = contents.kind.as_deref() {
            if !kind.is_empty() && kind != "file" {
                return Err(MarketplaceError::Invalid(format!(
                    "marketplace.json at `{contents_url}` is a `{kind}`, not a file"
                )));
            }
        }
        let sha = contents.sha.trim().to_string();
        if sha.is_empty()
            || sha.len() > 128
            || !sha.chars().all(|character| character.is_ascii_graphic())
        {
            return Err(MarketplaceError::Invalid(format!(
                "contents API returned an invalid marketplace.json sha `{}`",
                contents.sha
            )));
        }

        let cached_meta = self.read_meta().ok();
        let cached_index = self.cached_index().ok();
        if let (Some(meta), Some(index)) = (&cached_meta, &cached_index) {
            if meta.sha == sha
                && meta.repository == repository_name
                && meta.reference == reference
            {
                return Ok(RefreshReport {
                    changed: false,
                    unchanged: true,
                    sha,
                    repository: repository_name,
                    reference,
                    plugins: index.plugins.len(),
                    index: self.index_path(),
                    meta: self.meta_path(),
                });
            }
        }

        let download_url = contents
            .download_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.raw_url(&repository, &reference, "marketplace.json"));
        if !(download_url.starts_with("https://") || download_url.starts_with("http://")) {
            return Err(MarketplaceError::Invalid(format!(
                "unsupported marketplace.json download URL `{download_url}`"
            )));
        }
        let bytes = self.get_bytes(&download_url, MAX_INDEX_BYTES, "application/json")?;
        let raw = std::str::from_utf8(&bytes).map_err(|error| {
            MarketplaceError::Invalid(format!("marketplace index is not UTF-8: {error}"))
        })?;
        let index = MarketplaceIndex::from_json(raw)?;

        fs::create_dir_all(&self.config.cache_dir)?;
        let report = RefreshReport {
            changed: true,
            unchanged: false,
            sha: sha.clone(),
            repository: repository_name.clone(),
            reference: reference.clone(),
            plugins: index.plugins.len(),
            index: self.index_path(),
            meta: self.meta_path(),
        };
        fsutil::write_atomic(&self.index_path(), &bytes)?;
        let meta = CacheMeta {
            sha,
            repository: repository_name,
            reference,
        };
        let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|error| {
            MarketplaceError::Invalid(format!("cannot encode cache metadata: {error}"))
        })?;
        fsutil::write_atomic(&self.meta_path(), &meta_bytes)?;
        Ok(report)
    }

    fn read_meta(&self) -> Result<CacheMeta, MarketplaceError> {
        let bytes = self.read_cache_file(&self.meta_path(), MAX_META_BYTES)?;
        serde_json::from_slice(&bytes).map_err(|error| {
            MarketplaceError::Invalid(format!("invalid marketplace cache metadata: {error}"))
        })
    }

    fn read_cache_file(&self, path: &Path, max_bytes: u64) -> Result<Vec<u8>, MarketplaceError> {
        if !path.exists() {
            return Err(MarketplaceError::NotFound(format!(
                "no cached marketplace index at `{}`; run `ninocut plugin marketplace-refresh`",
                self.index_path().display()
            )));
        }
        fsutil::read_regular_file_bounded(path, max_bytes).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => MarketplaceError::NotFound(format!(
                "no cached marketplace index at `{}`; run `ninocut plugin marketplace-refresh`",
                self.index_path().display()
            )),
            std::io::ErrorKind::InvalidInput => {
                MarketplaceError::UnsafePath(format!("{}: {error}", path.display()))
            }
            std::io::ErrorKind::InvalidData => {
                MarketplaceError::ResourceLimit(format!("{}: {error}", path.display()))
            }
            _ => MarketplaceError::Io(error),
        })
    }

    /// Loads and validates the cached main index without network access.
    pub fn cached_index(&self) -> Result<MarketplaceIndex, MarketplaceError> {
        let bytes = self.read_cache_file(&self.index_path(), MAX_INDEX_BYTES)?;
        let raw = std::str::from_utf8(&bytes).map_err(|error| {
            MarketplaceError::Invalid(format!("cached marketplace index is not UTF-8: {error}"))
        })?;
        MarketplaceIndex::from_json(raw)
    }

    /// Searches the cached main index without network access.
    pub fn search_local(&self, query: &str) -> Result<Vec<MarketplaceEntry>, MarketplaceError> {
        Ok(self.cached_index()?.search(query))
    }

    /// Resolves a name, `owner/repo`, or repository URL from the cached main
    /// index.
    pub fn resolve(&self, selector: &str) -> Result<ResolvedEntry, MarketplaceError> {
        self.cached_index()?.resolve(selector)
    }

    fn fetch_manifest(&self, repository: &RepositoryRef) -> Result<PluginManifest, MarketplaceError> {
        let url = self.raw_url(repository, "HEAD", "marketplace.json");
        let bytes = self.get_bytes(&url, MAX_METADATA_BYTES, "application/json")?;
        let raw = std::str::from_utf8(&bytes).map_err(|error| {
            MarketplaceError::Manifest(format!("marketplace.json is not UTF-8: {error}"))
        })?;
        PluginManifest::from_json(raw).map_err(|error| MarketplaceError::Manifest(error.to_string()))
    }

    /// Fetches and validates repository metadata for a selector.
    pub fn info(&self, selector: &str) -> Result<PluginInfo, MarketplaceError> {
        let resolved = self.resolve(selector)?;
        let manifest = self.fetch_manifest(&resolved.repository_ref())?;
        Ok(PluginInfo {
            name: resolved.name,
            repository: resolved.repository,
            owner: resolved.owner,
            repo: resolved.repo,
            manifest,
        })
    }

    /// Fetches and sorts installable releases for a selector.
    pub fn versions(&self, selector: &str) -> Result<VersionsReport, MarketplaceError> {
        let resolved = self.resolve(selector)?;
        let versions = self.fetch_releases(&resolved.repository_ref())?;
        Ok(VersionsReport {
            name: resolved.name,
            repository: resolved.repository,
            owner: resolved.owner,
            repo: resolved.repo,
            versions,
        })
    }

    fn fetch_releases(
        &self,
        repository: &RepositoryRef,
    ) -> Result<Vec<PluginRelease>, MarketplaceError> {
        let mut raw = Vec::new();
        let full_name = repository.full_name();
        for page in 1..=MAX_RELEASE_PAGES {
            let query = if page == 1 {
                format!("per_page={RELEASES_PER_PAGE}")
            } else {
                format!("per_page={RELEASES_PER_PAGE}&page={page}")
            };
            let url = self.api_url(&format!("/repos/{full_name}/releases?{query}"));
            let bytes =
                self.get_bytes(&url, MAX_RELEASE_API_BYTES, "application/vnd.github+json")?;
            let page_releases: Vec<GitHubRelease> = parse_json(&bytes, &url)?;
            let count = page_releases.len();
            raw.extend(page_releases);
            if count < RELEASES_PER_PAGE as usize || raw.len() >= MAX_RELEASES {
                break;
            }
        }
        raw.truncate(MAX_RELEASES);
        Ok(build_releases(raw))
    }

    /// Downloads, verifies, validates, and installs a marketplace plugin.
    pub fn install(
        &self,
        registry: &PluginRegistry,
        selector: &str,
        version: Option<&str>,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        let resolved = self.resolve(selector)?;
        let repository = resolved.repository_ref();
        let manifest = self.fetch_manifest(&repository)?;
        match registry.get(&manifest.id) {
            Ok(_) => return Err(MarketplaceError::AlreadyInstalled(manifest.id)),
            Err(PluginError::NotFound(_)) => {}
            Err(error) => return Err(error.into()),
        }
        let releases = self.fetch_releases(&repository)?;
        let release = select_release(&releases, version)?;
        let (wasm, checksum) = self.download_wasm(release)?;
        let installed = registry.install_from_bytes(
            &manifest,
            &wasm,
            &release.version,
            Some(&release.tag),
            Some(&resolved.repository),
        )?;
        if !installed.record.checksum.eq_ignore_ascii_case(&checksum) {
            return Err(MarketplaceError::Checksum(format!(
                "installed checksum {} does not match downloaded payload {checksum}",
                installed.record.checksum
            )));
        }
        Ok(installed)
    }

    /// Updates an installed marketplace plugin using its recorded repository,
    /// preserving its enabled state and rolling back on failure.
    pub fn update(
        &self,
        registry: &PluginRegistry,
        plugin_id: &str,
        version: Option<&str>,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        let existing = registry.get(plugin_id)?;
        let repository_url = existing.record.repository.ok_or_else(|| {
            MarketplaceError::Invalid(format!(
                "installed plugin `{plugin_id}` has no recorded marketplace repository; reinstall it from the marketplace"
            ))
        })?;
        let repository = RepositoryRef::parse_url(&repository_url)?;
        let manifest = self.fetch_manifest(&repository)?;
        if manifest.id != plugin_id {
            return Err(MarketplaceError::Invalid(format!(
                "repository metadata id `{}` does not match installed plugin `{plugin_id}`",
                manifest.id
            )));
        }
        let releases = self.fetch_releases(&repository)?;
        let release = select_release(&releases, version)?;
        let (wasm, checksum) = self.download_wasm(release)?;
        let updated = registry.update_from_bytes(
            &manifest,
            &wasm,
            &release.version,
            Some(&release.tag),
            Some(&repository_url),
        )?;
        if !updated.record.checksum.eq_ignore_ascii_case(&checksum) {
            return Err(MarketplaceError::Checksum(format!(
                "updated checksum {} does not match downloaded payload {checksum}",
                updated.record.checksum
            )));
        }
        Ok(updated)
    }

    fn download_wasm(
        &self,
        release: &PluginRelease,
    ) -> Result<(Vec<u8>, String), MarketplaceError> {
        let asset = release.wasm_asset().ok_or_else(|| {
            MarketplaceError::NotFound(format!(
                "release `{}` has no `{PLUGIN_WASM_FILE}` asset",
                release.tag
            ))
        })?;
        if let Some(size) = asset.size {
            if size > MAX_PLUGIN_WASM_BYTES {
                return Err(MarketplaceError::ResourceLimit(format!(
                    "release `{}` plugin.wasm is {size} bytes, above the {MAX_PLUGIN_WASM_BYTES} byte limit",
                    release.tag
                )));
            }
        }
        let url = asset.browser_download_url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(MarketplaceError::Invalid(format!(
                "unsupported plugin.wasm download URL `{url}`"
            )));
        }
        let bytes = self.get_bytes(url, MAX_PLUGIN_WASM_BYTES, "application/octet-stream")?;
        if let Some(digest) = asset.digest.as_deref() {
            let digest = digest.trim();
            let Some((algorithm, expected)) = digest.split_once(':') else {
                return Err(MarketplaceError::Checksum(format!(
                    "release asset digest `{digest}` must use sha256:<hex>"
                )));
            };
            if !algorithm.eq_ignore_ascii_case("sha256") {
                return Err(MarketplaceError::Checksum(format!(
                    "unsupported release asset digest algorithm `{algorithm}`"
                )));
            }
            if expected.len() != 64
                || !expected
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())
            {
                return Err(MarketplaceError::Checksum(format!(
                    "invalid SHA-256 digest `{expected}`"
                )));
            }
            let actual = sha256_hex(&bytes);
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(MarketplaceError::Checksum(format!(
                    "release asset SHA-256 mismatch for `{}`: expected {expected}, got {actual}",
                    release.tag
                )));
            }
        }
        let checksum = blake3_hex(&bytes);
        validate_wasm_header(&bytes)
            .map_err(|error| MarketplaceError::InvalidWasm(error.to_string()))?;
        Ok((bytes, checksum))
    }

    fn get_bytes(
        &self,
        url: &str,
        max_bytes: u64,
        accept: &str,
    ) -> Result<Vec<u8>, MarketplaceError> {
        let request = self
            .agent
            .get(url)
            .set("User-Agent", USER_AGENT)
            .set("Accept", accept)
            .set("X-GitHub-Api-Version", "2022-11-28");
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Err(MarketplaceError::Http {
                    url: url.to_string(),
                    status,
                });
            }
            Err(ureq::Error::Transport(error)) => {
                return Err(MarketplaceError::Network(format!(
                    "request `{url}` failed: {error}"
                )));
            }
        };
        read_bounded_response(response, url, max_bytes)
    }
}

fn read_bounded_response(
    response: ureq::Response,
    url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, MarketplaceError> {
    if let Some(length) = response
        .header("Content-Length")
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        if length > max_bytes {
            return Err(MarketplaceError::ResourceLimit(format!(
                "response from `{url}` is {length} bytes, above the {max_bytes} byte limit"
            )));
        }
    }
    let mut reader = response.into_reader().take(max_bytes.saturating_add(1));
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|error| {
        MarketplaceError::Network(format!("read response from `{url}`: {error}"))
    })?;
    if bytes.len() as u64 > max_bytes {
        return Err(MarketplaceError::ResourceLimit(format!(
            "response from `{url}` exceeds the {max_bytes} byte limit"
        )));
    }
    Ok(bytes)
}

fn parse_json<T: DeserializeOwned>(bytes: &[u8], url: &str) -> Result<T, MarketplaceError> {
    serde_json::from_slice(bytes).map_err(|error| {
        MarketplaceError::Invalid(format!("invalid JSON response from `{url}`: {error}"))
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(&digest)
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn trim_base(value: &str) -> String {
    value.trim().trim_end_matches('/').to_string()
}

/// Parses a requested marketplace version/tag, treating empty and `latest` as
/// unspecified.
#[must_use]
pub fn normalize_version_request(version: Option<&str>) -> Option<&str> {
    version
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "latest")
}
