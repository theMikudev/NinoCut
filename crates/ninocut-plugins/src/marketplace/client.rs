//! HTTP GitHub marketplace client: refresh, local search, plugin info,
//! release versions, install, and update.

use std::collections::{BTreeMap, BTreeSet};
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
    blake3_hex, validate_skill_bytes, validate_skill_path, validate_wasm_header, EffectParam,
    PluginManifest, MAX_METADATA_BYTES, MAX_SKILL_FILE_BYTES, MAX_SKILL_TOTAL_BYTES, PLUGIN_SCHEMA,
    PLUGIN_SCHEMA_V3, PLUGIN_WASM_FILE,
};
use crate::ncx::{NcxPackage, MAX_NCX_PACKAGE_BYTES};
use crate::registry::{InstalledPlugin, PluginRegistry, MAX_PLUGIN_WASM_BYTES};
use crate::suite::{validate_asset_filename, PluginSuite, PLUGIN_SUITE_SCHEMA, SUITE_NCX_ASSET_EXTENSION};
use crate::PluginError;

use super::error::MarketplaceError;
use super::index::{
    MarketplaceEntry, MarketplaceIndex, RepositoryRef, ResolvedEntry, DEFAULT_MARKETPLACE_REF,
    DEFAULT_MARKETPLACE_REPOSITORY, OFFICIAL_SUITE_REPOSITORY,
};
use super::release::{
    build_releases, select_release, select_release_for_asset, select_single_release_asset,
    single_release_expected_assets, GitHubRelease, PluginRelease, MAX_RELEASES,
    MAX_RELEASE_API_BYTES, MAX_RELEASE_PAGES, PLUGIN_NCX_FILE, RELEASES_PER_PAGE,
};
use super::schedule::{
    next_check_from_latest_run, next_local_check_unix, parse_rfc3339_unix, CacheSchedule,
    CACHE_SCHEDULE_FILE, CACHE_SCHEDULE_SCHEMA, MARKETPLACE_WORKFLOW_FILE, SCHEDULE_SOURCE_OFFLINE,
};
use super::url::{
    resolve_redirect_location, validate_base_url, validate_http_url, MAX_REDIRECTS,
};
pub use super::schedule::{MAX_ACTIONS_RESPONSE_BYTES, MAX_SCHEDULE_BYTES};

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

/// One effect plugin listed in a suite repository's marketplace.json.
#[derive(Debug, Clone, Serialize)]
pub struct SuitePluginInfo {
    pub id: String,
    pub name: String,
    pub effect: String,
    pub params: Vec<EffectParam>,
    pub asset: String,
}

/// Suite-level metadata and plugins from a suite repository manifest.
#[derive(Debug, Clone, Serialize)]
pub struct SuiteMetadata {
    pub name: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub plugins: Vec<SuitePluginInfo>,
}

/// Validate metadata plus repository information for one marketplace plugin.
#[derive(Debug, Clone, Serialize)]
pub struct PluginInfo {
    pub name: String,
    pub repository: String,
    pub owner: String,
    pub repo: String,
    pub kind: &'static str,
    pub official: bool,
    pub suite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<PluginManifest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suite_metadata: Option<SuiteMetadata>,
}

/// Release list for one marketplace plugin repository.
#[derive(Debug, Clone, Serialize)]
pub struct VersionsReport {
    pub name: String,
    pub repository: String,
    pub owner: String,
    pub repo: String,
    pub kind: &'static str,
    pub official: bool,
    pub suite: bool,
    pub versions: Vec<PluginRelease>,
}

/// Counts of official suite plugin outcomes.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct OfficialSuiteCounts {
    pub installed: usize,
    pub updated: usize,
    pub skipped: usize,
    pub failed: usize,
    pub missing: usize,
    pub planned: usize,
}

/// One plugin entry in an official suite plan or report.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OfficialSuitePluginReport {
    pub id: String,
    pub name: String,
    pub asset: String,
    pub tag: Option<String>,
    pub size: Option<u64>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Read-only plan for installing or updating the official plugin suite.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OfficialSuitePlan {
    pub target: String,
    pub repository: String,
    pub official: bool,
    pub suite: bool,
    pub release_tag: String,
    pub official_plugins: usize,
    pub available_plugins: usize,
    pub missing_plugins: usize,
    pub total_bytes: u64,
    pub plugins: Vec<OfficialSuitePluginReport>,
}

/// Result report for an official suite batch install or dry run.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OfficialSuiteReport {
    pub target: String,
    pub repository: String,
    pub official: bool,
    pub suite: bool,
    pub release_tag: String,
    pub official_plugins: usize,
    pub available_plugins: usize,
    pub missing_plugins: usize,
    pub local_plugins: usize,
    pub local_matching_installed: usize,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub dry_run: bool,
    pub counts: OfficialSuiteCounts,
    pub plugins: Vec<OfficialSuitePluginReport>,
    pub failures: Vec<String>,
}

struct OfficialSuiteTarget {
    manifest: PluginManifest,
    asset: String,
    release: PluginRelease,
    path_prefix: String,
}

struct OfficialSuiteContext {
    plan: OfficialSuitePlan,
    repository: RepositoryRef,
    repository_url: String,
    targets: Vec<Option<OfficialSuiteTarget>>,
}

enum RepositoryMetadata {
    Plugin(PluginManifest),
    Suite(PluginSuite),
}

#[derive(Debug, Deserialize)]
struct SchemaProbe {
    #[serde(default)]
    schema: String,
}

fn suite_metadata(suite: &PluginSuite) -> Result<SuiteMetadata, MarketplaceError> {
    let mut plugins = Vec::with_capacity(suite.plugins.len());
    for entry in &suite.plugins {
        let asset = entry
            .resolved_asset()
            .map_err(|error| MarketplaceError::Manifest(error.to_string()))?;
        plugins.push(SuitePluginInfo {
            id: entry.manifest.id.clone(),
            name: entry.manifest.name.clone(),
            effect: entry.manifest.effect.name.clone(),
            params: entry.manifest.effect.params.clone(),
            asset,
        });
    }
    Ok(SuiteMetadata {
        name: suite.name.clone(),
        description: suite.description.clone(),
        author: suite.author.clone(),
        license: suite.license.clone(),
        plugins,
    })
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

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    run_started_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRunsResponse {
    #[serde(default)]
    workflow_runs: Vec<WorkflowRun>,
}

/// HTTP client for the GitHub-hosted effect-plugin marketplace.
#[derive(Debug, Clone)]
pub struct MarketplaceClient {
    config: MarketplaceConfig,
    agent: ureq::Agent,
    now_unix: Option<i64>,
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
            .redirects(0)
            .build();
        Self {
            config,
            agent,
            now_unix: None,
        }
    }

    /// Fixes the client's UTC time in Unix seconds for deterministic schedule
    /// evaluation. Without this, operations read `SystemTime::now()`; the CLI
    /// always injects the current UTC time at its command boundary.
    #[must_use]
    pub fn with_now_unix(mut self, now_unix: i64) -> Self {
        self.now_unix = Some(now_unix);
        self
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

    #[must_use]
    pub fn schedule_path(&self) -> PathBuf {
        self.config.cache_dir.join(CACHE_SCHEDULE_FILE)
    }

    fn now_unix(&self) -> i64 {
        self.now_unix.unwrap_or_else(current_unix_seconds)
    }

    fn validate_base(label: &str, base: &str) -> Result<(), MarketplaceError> {
        validate_base_url(base).map_err(|reason| {
            MarketplaceError::Invalid(format!(
                "invalid GitHub {label} base URL `{base}`: {reason}"
            ))
        })
    }

    fn validate_bases(&self) -> Result<(), MarketplaceError> {
        Self::validate_base("API", &self.config.api_base)?;
        Self::validate_base("raw", &self.config.raw_base)
    }

    fn api_url(&self, path: &str) -> Result<String, MarketplaceError> {
        let base = self.config.api_base.trim_end_matches('/');
        Self::validate_base("API", base)?;
        let url = format!("{base}{path}");
        validate_http_url(&url).map_err(|reason| {
            MarketplaceError::Invalid(format!("unsupported GitHub API URL `{url}`: {reason}"))
        })?;
        Ok(url)
    }

    fn raw_url(
        &self,
        repository: &RepositoryRef,
        reference: &str,
        file: &str,
    ) -> Result<String, MarketplaceError> {
        let base = self.config.raw_base.trim_end_matches('/');
        Self::validate_base("raw", base)?;
        let url = format!(
            "{}/{}/{}/{}/{}",
            base, repository.owner, repository.repo, reference, file
        );
        validate_http_url(&url).map_err(|reason| {
            MarketplaceError::Invalid(format!("unsupported GitHub raw URL `{url}`: {reason}"))
        })?;
        Ok(url)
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
    /// downloaded again. Every successful explicit refresh advances the lazy
    /// freshness schedule using the latest hourly marketplace index workflow
    /// run when GitHub Actions metadata is publicly readable, or the local next
    /// top-of-hour plus 30 minutes fallback. Explicit refresh failures are
    /// returned as typed errors.
    pub fn refresh(&self) -> Result<RefreshReport, MarketplaceError> {
        let now_unix = self.now_unix();
        self.refresh_at(now_unix)
    }

    fn refresh_at(&self, now_unix: i64) -> Result<RefreshReport, MarketplaceError> {
        let repository = self.repository_ref()?;
        let repository_name = repository.full_name();
        let reference = self.validate_ref()?.to_string();
        let contents_url = self.api_url(&format!(
            "/repos/{repository_name}/contents/marketplace.json?ref={reference}"
        ))?;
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
        let cached_index = self.cached_index_local().ok();
        if let (Some(meta), Some(index)) = (&cached_meta, &cached_index) {
            if meta.sha == sha
                && meta.repository == repository_name
                && meta.reference == reference
            {
                let report = RefreshReport {
                    changed: false,
                    unchanged: true,
                    sha: sha.clone(),
                    repository: repository_name.clone(),
                    reference: reference.clone(),
                    plugins: index.plugins.len(),
                    index: self.index_path(),
                    meta: self.meta_path(),
                };
                self.write_schedule_after_refresh(now_unix, &repository_name, &reference)?;
                return Ok(report);
            }
        }

        let download_url = contents
            .download_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .map_or_else(
                || self.raw_url(&repository, &reference, "marketplace.json"),
                Ok,
            )?;
        if let Err(reason) = validate_http_url(&download_url) {
            return Err(MarketplaceError::Invalid(format!(
                "unsupported marketplace.json download URL `{download_url}`: {reason}"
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
            repository: repository_name.clone(),
            reference: reference.clone(),
        };
        let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(|error| {
            MarketplaceError::Invalid(format!("cannot encode cache metadata: {error}"))
        })?;
        fsutil::write_atomic(&self.meta_path(), &meta_bytes)?;
        self.write_schedule_after_refresh(now_unix, &repository_name, &reference)?;
        Ok(report)
    }

    fn fetch_latest_workflow_run_unix(&self, repository_name: &str) -> Option<i64> {
        let url = self
            .api_url(&format!(
                "/repos/{repository_name}/actions/workflows/{MARKETPLACE_WORKFLOW_FILE}/runs?per_page=1"
            ))
            .ok()?;
        let bytes = self
            .get_bytes(
                &url,
                MAX_ACTIONS_RESPONSE_BYTES,
                "application/vnd.github+json",
            )
            .ok()?;
        let response: WorkflowRunsResponse = serde_json::from_slice(&bytes).ok()?;
        let mut latest: Option<i64> = None;
        for run in response.workflow_runs {
            let timestamp = run
                .created_at
                .as_deref()
                .and_then(parse_rfc3339_unix)
                .or_else(|| run.run_started_at.as_deref().and_then(parse_rfc3339_unix))
                .or_else(|| run.updated_at.as_deref().and_then(parse_rfc3339_unix));
            if let Some(timestamp) = timestamp {
                latest = Some(latest.map_or(timestamp, |current| current.max(timestamp)));
            }
        }
        latest
    }

    fn write_schedule_after_refresh(
        &self,
        now_unix: i64,
        repository_name: &str,
        reference: &str,
    ) -> Result<(), MarketplaceError> {
        let latest_run_unix = self.fetch_latest_workflow_run_unix(repository_name);
        let (next_check_unix, source, latest_run_unix) =
            next_check_from_latest_run(now_unix, latest_run_unix);
        let schedule = CacheSchedule {
            schema: CACHE_SCHEDULE_SCHEMA.to_string(),
            repository: repository_name.to_string(),
            reference: reference.to_string(),
            last_checked_unix: now_unix,
            next_check_unix,
            latest_run_unix,
            source: source.to_string(),
        };
        self.write_schedule(&schedule)
    }

    fn read_schedule(&self) -> Option<CacheSchedule> {
        let bytes =
            fsutil::read_regular_file_bounded(&self.schedule_path(), MAX_SCHEDULE_BYTES).ok()?;
        let schedule: CacheSchedule = serde_json::from_slice(&bytes).ok()?;
        if schedule.schema != CACHE_SCHEDULE_SCHEMA
            || schedule.last_checked_unix < 0
            || schedule.next_check_unix < schedule.last_checked_unix
            || schedule.latest_run_unix.is_some_and(|value| value < 0)
        {
            return None;
        }
        Some(schedule)
    }

    fn write_schedule(&self, schedule: &CacheSchedule) -> Result<(), MarketplaceError> {
        let bytes = serde_json::to_vec_pretty(schedule).map_err(|error| {
            MarketplaceError::Invalid(format!("cannot encode marketplace schedule: {error}"))
        })?;
        fsutil::write_atomic(&self.schedule_path(), &bytes)?;
        Ok(())
    }

    fn schedule_is_fresh(&self, now_unix: i64, repository: &str, reference: &str) -> bool {
        self.read_schedule().is_some_and(|schedule| {
            schedule.repository == repository
                && schedule.reference == reference
                && schedule.next_check_unix > now_unix
        })
    }

    fn ensure_fresh(&self) {
        let now_unix = self.now_unix();
        self.ensure_fresh_at(now_unix);
    }

    /// Lazily checks the remote index only when a local cache exists and the
    /// stored schedule allows another check. Failures are ignored so cached
    /// marketplace operations keep working offline; a failed automatic check
    /// records a local schedule backoff so repeated operations do not hammer
    /// GitHub.
    fn ensure_fresh_at(&self, now_unix: i64) {
        let Ok(repository) = self.repository_ref() else {
            return;
        };
        let Ok(reference) = self.validate_ref() else {
            return;
        };
        if !self.index_path().is_file() {
            return;
        }
        let repository_name = repository.full_name();
        if self.schedule_is_fresh(now_unix, &repository_name, reference) {
            return;
        }
        if self.refresh_at(now_unix).is_err() {
            let schedule = CacheSchedule {
                schema: CACHE_SCHEDULE_SCHEMA.to_string(),
                repository: repository_name,
                reference: reference.to_string(),
                last_checked_unix: now_unix,
                next_check_unix: next_local_check_unix(now_unix),
                latest_run_unix: None,
                source: SCHEDULE_SOURCE_OFFLINE.to_string(),
            };
            let _ = self.write_schedule(&schedule);
        }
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

    /// Loads and validates the cached main index, first lazily checking remote
    /// freshness when the cached index exists and the stored schedule allows it.
    pub fn cached_index(&self) -> Result<MarketplaceIndex, MarketplaceError> {
        self.ensure_fresh();
        self.cached_index_local()
    }

    fn cached_index_local(&self) -> Result<MarketplaceIndex, MarketplaceError> {
        let bytes = self.read_cache_file(&self.index_path(), MAX_INDEX_BYTES)?;
        let raw = std::str::from_utf8(&bytes).map_err(|error| {
            MarketplaceError::Invalid(format!("cached marketplace index is not UTF-8: {error}"))
        })?;
        MarketplaceIndex::from_json(raw)
    }

    /// Searches the cached main index, lazily checking remote freshness when a
    /// local cache exists and the schedule allows it.
    pub fn search_local(&self, query: &str) -> Result<Vec<MarketplaceEntry>, MarketplaceError> {
        self.ensure_fresh();
        Ok(self.cached_index_local()?.search(query))
    }

    /// Resolves a name, `owner/repo`, or repository URL from the cached main
    /// index, lazily checking remote freshness when a local cache exists and
    /// the schedule allows it.
    pub fn resolve(&self, selector: &str) -> Result<ResolvedEntry, MarketplaceError> {
        self.ensure_fresh();
        self.resolve_local(selector)
    }

    fn resolve_local(&self, selector: &str) -> Result<ResolvedEntry, MarketplaceError> {
        self.cached_index_local()?.resolve(selector)
    }

    fn fetch_repository_metadata(
        &self,
        repository: &RepositoryRef,
    ) -> Result<RepositoryMetadata, MarketplaceError> {
        let url = self.raw_url(repository, "HEAD", "marketplace.json")?;
        let bytes = self.get_bytes(&url, MAX_METADATA_BYTES, "application/json")?;
        let raw = std::str::from_utf8(&bytes).map_err(|error| {
            MarketplaceError::Manifest(format!("marketplace.json is not UTF-8: {error}"))
        })?;
        let probe: SchemaProbe = serde_json::from_str(raw).map_err(|error| {
            MarketplaceError::Manifest(format!("invalid marketplace.json JSON: {error}"))
        })?;
        match probe.schema.as_str() {
            PLUGIN_SCHEMA | PLUGIN_SCHEMA_V3 => PluginManifest::from_json(raw)
                .map(RepositoryMetadata::Plugin)
                .map_err(|error| MarketplaceError::Manifest(error.to_string())),
            PLUGIN_SUITE_SCHEMA => PluginSuite::from_json(raw)
                .map(RepositoryMetadata::Suite)
                .map_err(|error| MarketplaceError::Manifest(error.to_string())),
            "" => Err(MarketplaceError::Manifest(format!(
                "marketplace.json must declare schema `{PLUGIN_SCHEMA}`, `{PLUGIN_SCHEMA_V3}`, or `{PLUGIN_SUITE_SCHEMA}`"
            ))),
            other => Err(MarketplaceError::Manifest(format!(
                "unsupported plugin metadata schema `{other}`, expected `{PLUGIN_SCHEMA}`, `{PLUGIN_SCHEMA_V3}`, or `{PLUGIN_SUITE_SCHEMA}`"
            ))),
        }
    }

    fn validate_repository_kind(
        &self,
        resolved: &ResolvedEntry,
        metadata: &RepositoryMetadata,
    ) -> Result<(), MarketplaceError> {
        match metadata {
            RepositoryMetadata::Suite(_) if !resolved.suite => {
                Err(MarketplaceError::SuiteNotIndexed {
                    repository: resolved.repository.clone(),
                })
            }
            RepositoryMetadata::Plugin(manifest) if resolved.suite => Err(MarketplaceError::Invalid(format!(
                "cached marketplace index marks `{}` as a plugin suite but its marketplace.json is a single-effect `{}` manifest; update the repository topics or run `ninocut plugin marketplace-refresh`",
                resolved.repository, manifest.schema
            ))),
            _ => Ok(()),
        }
    }

    /// Fetches and validates repository metadata for a selector.
    pub fn info(&self, selector: &str) -> Result<PluginInfo, MarketplaceError> {
        self.ensure_fresh();
        let resolved = self.resolve_local(selector)?;
        let metadata = self.fetch_repository_metadata(&resolved.repository_ref())?;
        self.validate_repository_kind(&resolved, &metadata)?;
        let official = resolved.official;
        let suite = resolved.suite;
        let (kind, manifest, suite_metadata) = match metadata {
            RepositoryMetadata::Plugin(manifest) => ("effect", Some(manifest), None),
            RepositoryMetadata::Suite(suite_value) => {
                ("suite", None, Some(suite_metadata(&suite_value)?))
            }
        };
        Ok(PluginInfo {
            name: resolved.name,
            repository: resolved.repository,
            owner: resolved.owner,
            repo: resolved.repo,
            kind,
            official,
            suite,
            manifest,
            suite_metadata,
        })
    }

    /// Fetches and sorts installable releases for a selector.
    pub fn versions(&self, selector: &str) -> Result<VersionsReport, MarketplaceError> {
        self.ensure_fresh();
        let resolved = self.resolve_local(selector)?;
        let repository = resolved.repository_ref();
        let metadata = self.fetch_repository_metadata(&repository)?;
        self.validate_repository_kind(&resolved, &metadata)?;
        let expected_assets = match metadata {
            RepositoryMetadata::Suite(suite) => suite
                .asset_names()
                .map_err(|error| MarketplaceError::Manifest(error.to_string()))?
                .into_iter()
                .collect::<BTreeSet<_>>(),
            RepositoryMetadata::Plugin(manifest) => {
                single_release_expected_assets(&manifest.id)
            }
        };
        let versions = self.fetch_releases(&repository, &expected_assets)?;
        Ok(VersionsReport {
            name: resolved.name,
            repository: resolved.repository,
            owner: resolved.owner,
            repo: resolved.repo,
            kind: if resolved.suite { "suite" } else { "effect" },
            official: resolved.official,
            suite: resolved.suite,
            versions,
        })
    }

    fn fetch_releases(
        &self,
        repository: &RepositoryRef,
        expected_assets: &BTreeSet<String>,
    ) -> Result<Vec<PluginRelease>, MarketplaceError> {
        let mut raw = Vec::new();
        let full_name = repository.full_name();
        for page in 1..=MAX_RELEASE_PAGES {
            let query = if page == 1 {
                format!("per_page={RELEASES_PER_PAGE}")
            } else {
                format!("per_page={RELEASES_PER_PAGE}&page={page}")
            };
            let url = self.api_url(&format!("/repos/{full_name}/releases?{query}"))?;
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
        Ok(build_releases(raw, expected_assets))
    }

    /// Downloads, verifies, validates, and installs a marketplace plugin.
    pub fn install(
        &self,
        registry: &PluginRegistry,
        selector: &str,
        version: Option<&str>,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        self.install_with_plugin(registry, selector, version, None)
    }

    /// Downloads, verifies, validates, and installs one marketplace plugin.
    ///
    /// Suite repositories require `plugin` selecting one suite plugin id;
    /// single-effect repositories reject any `plugin` selector.
    pub fn install_with_plugin(
        &self,
        registry: &PluginRegistry,
        selector: &str,
        version: Option<&str>,
        plugin: Option<&str>,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        self.ensure_fresh();
        let resolved = self.resolve_local(selector)?;
        let repository = resolved.repository_ref();
        let metadata = self.fetch_repository_metadata(&repository)?;
        self.validate_repository_kind(&resolved, &metadata)?;
        let repository_url = resolved.repository;
        match metadata {
            RepositoryMetadata::Plugin(manifest) => {
                if plugin
                    .map(str::trim)
                    .is_some_and(|value| !value.is_empty())
                {
                    return Err(MarketplaceError::Invalid(format!(
                        "--plugin is only valid for suite repositories; `{repository_url}` is a single-effect `{}` plugin",
                        manifest.schema
                    )));
                }
                match registry.get(&manifest.id) {
                    Ok(_) => return Err(MarketplaceError::AlreadyInstalled(manifest.id)),
                    Err(PluginError::NotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
                let releases = self.fetch_releases(
                    &repository,
                    &single_release_expected_assets(&manifest.id),
                )?;
                let release = select_release(&releases, version)?;
                let asset = select_single_release_asset(release, &manifest.id).ok_or_else(|| {
                    MarketplaceError::NotFound(format!(
                        "release `{}` has no installable asset (`{PLUGIN_NCX_FILE}`, `{}.ncx`, or `{PLUGIN_WASM_FILE}`)",
                        release.tag, manifest.id
                    ))
                })?;
                let (installed, _) = self.apply_release_asset(
                    registry,
                    &repository,
                    &repository_url,
                    release,
                    &asset.name,
                    &manifest.id,
                    &manifest,
                    "",
                    false,
                )?;
                Ok(installed)
            }
            RepositoryMetadata::Suite(suite) => {
                let requested = plugin
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let Some(requested) = requested else {
                    return Err(MarketplaceError::Invalid(format!(
                        "suite repository `{repository_url}` requires --plugin ID; available plugin ids: {}",
                        suite.plugin_ids().join(", ")
                    )));
                };
                let entry = suite.find_plugin(requested).ok_or_else(|| {
                    MarketplaceError::Invalid(format!(
                        "unknown suite plugin `{requested}`; available plugin ids: {}",
                        suite.plugin_ids().join(", ")
                    ))
                })?;
                let asset = entry
                    .resolved_asset()
                    .map_err(|error| MarketplaceError::Manifest(error.to_string()))?;
                match registry.get(&entry.manifest.id) {
                    Ok(_) => {
                        return Err(MarketplaceError::AlreadyInstalled(
                            entry.manifest.id.clone(),
                        ));
                    }
                    Err(PluginError::NotFound(_)) => {}
                    Err(error) => return Err(error.into()),
                }
                let expected_assets = suite
                    .asset_names()
                    .map_err(|error| MarketplaceError::Manifest(error.to_string()))?
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                let releases = self.fetch_releases(&repository, &expected_assets)?;
                let release = select_release(&releases, version)?;
                if release.asset_named(&asset).is_none() {
                    return Err(MarketplaceError::NotFound(format!(
                        "release `{}` has no `{asset}` asset for suite plugin `{}`",
                        release.tag, entry.manifest.id
                    )));
                }
                let (installed, _) = self.apply_release_asset(
                    registry,
                    &repository,
                    &repository_url,
                    release,
                    &asset,
                    &entry.manifest.id,
                    &entry.manifest,
                    entry.path_prefix(),
                    false,
                )?;
                Ok(installed)
            }
        }
    }

    /// Updates an installed marketplace plugin using its recorded repository,
    /// preserving its enabled state and rolling back on failure.
    pub fn update(
        &self,
        registry: &PluginRegistry,
        plugin_id: &str,
        version: Option<&str>,
    ) -> Result<InstalledPlugin, MarketplaceError> {
        self.ensure_fresh();
        let existing = registry.get(plugin_id)?;
        let repository_url = existing.record.repository.ok_or_else(|| {
            MarketplaceError::Invalid(format!(
                "installed plugin `{plugin_id}` has no recorded marketplace repository; reinstall it from the marketplace"
            ))
        })?;
        let repository = RepositoryRef::parse_url(&repository_url)?;
        let metadata = self.fetch_repository_metadata(&repository)?;
        match metadata {
            RepositoryMetadata::Plugin(manifest) => {
                if let Ok(index) = self.cached_index_local() {
                    if let Ok(resolved) = index.resolve(&repository_url) {
                        if resolved.suite {
                            return Err(MarketplaceError::Invalid(format!(
                                "cached marketplace index marks `{}` as a plugin suite but its marketplace.json is a single-effect `{}` manifest; update the repository topics or run `ninocut plugin marketplace-refresh`",
                                resolved.repository, manifest.schema
                            )));
                        }
                    }
                }
                if manifest.id != plugin_id {
                    return Err(MarketplaceError::Invalid(format!(
                        "repository metadata id `{}` does not match installed plugin `{plugin_id}`",
                        manifest.id
                    )));
                }
                let releases = self.fetch_releases(
                    &repository,
                    &single_release_expected_assets(&manifest.id),
                )?;
                let release = select_release(&releases, version)?;
                let asset = select_single_release_asset(release, &manifest.id).ok_or_else(|| {
                    MarketplaceError::NotFound(format!(
                        "release `{}` has no installable asset (`{PLUGIN_NCX_FILE}`, `{}.ncx`, or `{PLUGIN_WASM_FILE}`)",
                        release.tag, manifest.id
                    ))
                })?;
                let (updated, _) = self.apply_release_asset(
                    registry,
                    &repository,
                    &repository_url,
                    release,
                    &asset.name,
                    &manifest.id,
                    &manifest,
                    "",
                    true,
                )?;
                Ok(updated)
            }
            RepositoryMetadata::Suite(suite) => {
                let resolved = self.resolve_local(&repository_url)?;
                if !resolved.suite {
                    return Err(MarketplaceError::SuiteNotIndexed {
                        repository: resolved.repository,
                    });
                }
                let entry = suite.find_plugin(plugin_id).ok_or_else(|| {
                    MarketplaceError::Invalid(format!(
                        "installed plugin `{plugin_id}` is not listed in suite manifest `{}`; available plugin ids: {}",
                        resolved.repository,
                        suite.plugin_ids().join(", ")
                    ))
                })?;
                let asset = entry
                    .resolved_asset()
                    .map_err(|error| MarketplaceError::Manifest(error.to_string()))?;
                let expected_assets = suite
                    .asset_names()
                    .map_err(|error| MarketplaceError::Manifest(error.to_string()))?
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                let releases = self.fetch_releases(&repository, &expected_assets)?;
                let release = select_release_for_asset(&releases, version, &asset)?;
                let (updated, _) = self.apply_release_asset(
                    registry,
                    &repository,
                    &repository_url,
                    release,
                    &asset,
                    &entry.manifest.id,
                    &entry.manifest,
                    entry.path_prefix(),
                    true,
                )?;
                Ok(updated)
            }
        }
    }

    fn resolve_official_suite(&self, now_unix: i64) -> Result<ResolvedEntry, MarketplaceError> {
        let canonical = RepositoryRef::parse_url(OFFICIAL_SUITE_REPOSITORY)?;
        let cached_valid = match self.cached_index_local() {
            Ok(index) => index.plugins.iter().any(|entry| {
                entry.official
                    && entry.suite
                    && RepositoryRef::parse_url(&entry.repository)
                        .map(|repository| repository.matches(&canonical))
                        .unwrap_or(false)
            }),
            Err(_) => false,
        };
        if !cached_valid {
            self.refresh_at(now_unix)?;
        }
        let index = self.cached_index_local()?;
        let entry = index
            .plugins
            .iter()
            .find(|entry| {
                entry.official
                    && entry.suite
                    && RepositoryRef::parse_url(&entry.repository)
                        .map(|repository| repository.matches(&canonical))
                        .unwrap_or(false)
            })
            .ok_or_else(|| {
                MarketplaceError::Invalid(format!(
                    "cached marketplace index has no canonical official suite entry for `{OFFICIAL_SUITE_REPOSITORY}` marked official and suite"
                ))
            })?;
        index.resolve(&entry.repository)
    }

    fn official_suite_context(
        &self,
        requested: Option<&str>,
        now_unix: i64,
    ) -> Result<OfficialSuiteContext, MarketplaceError> {
        let resolved = self.resolve_official_suite(now_unix)?;
        let repository = resolved.repository_ref();
        let metadata = self.fetch_repository_metadata(&repository)?;
        let suite = match metadata {
            RepositoryMetadata::Suite(suite) => suite,
            RepositoryMetadata::Plugin(_) => {
                return Err(MarketplaceError::Invalid(format!(
                    "official suite repository `{}` does not declare a suite marketplace.json",
                    resolved.repository
                )));
            }
        };
        let expected_assets = suite
            .asset_names()
            .map_err(|error| MarketplaceError::Manifest(error.to_string()))?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let releases = self.fetch_releases(&repository, &expected_assets)?;
        let root_release = select_release(&releases, requested)?;
        let release_tag = root_release.tag.clone();
        let mut plugins = Vec::with_capacity(suite.plugins.len());
        let mut targets = Vec::with_capacity(suite.plugins.len());
        let mut available_plugins = 0usize;
        let mut missing_plugins = 0usize;
        let mut total_bytes = 0u64;
        for entry in &suite.plugins {
            let id = entry.manifest.id.clone();
            let name = entry.manifest.name.clone();
            let asset = entry
                .resolved_asset()
                .map_err(|error| MarketplaceError::Manifest(error.to_string()))?;
            match select_release_for_asset(&releases, requested, &asset) {
                Ok(release) => {
                    let size = release.asset_named(&asset).and_then(|info| info.size);
                    total_bytes = total_bytes.saturating_add(size.unwrap_or(0));
                    available_plugins += 1;
                    plugins.push(OfficialSuitePluginReport {
                        id,
                        name,
                        asset: asset.clone(),
                        tag: Some(release.tag.clone()),
                        size,
                        status: "planned".to_string(),
                        error: None,
                    });
                    targets.push(Some(OfficialSuiteTarget {
                        manifest: entry.manifest.clone(),
                        asset,
                        release: release.clone(),
                        path_prefix: entry.path_prefix().to_string(),
                    }));
                }
                Err(MarketplaceError::NotFound(message)) => {
                    missing_plugins += 1;
                    plugins.push(OfficialSuitePluginReport {
                        id,
                        name,
                        asset,
                        tag: if requested.is_some() {
                            Some(root_release.tag.clone())
                        } else {
                            None
                        },
                        size: None,
                        status: "missing".to_string(),
                        error: Some(message),
                    });
                    targets.push(None);
                }
                Err(error) => return Err(error),
            }
        }
        let repository_url = resolved.repository.clone();
        let plan = OfficialSuitePlan {
            target: resolved.name,
            repository: resolved.repository,
            official: resolved.official,
            suite: resolved.suite,
            release_tag,
            official_plugins: suite.plugins.len(),
            available_plugins,
            missing_plugins,
            total_bytes,
            plugins,
        };
        Ok(OfficialSuiteContext {
            plan,
            repository,
            repository_url,
            targets,
        })
    }

    /// Plans an official suite batch install without changing the registry.
    pub fn official_suite_plan(
        &self,
        version: Option<&str>,
    ) -> Result<OfficialSuitePlan, MarketplaceError> {
        let requested = normalize_version_request(version);
        let now_unix = self.now_unix();
        self.ensure_fresh_at(now_unix);
        self.official_suite_context(requested, now_unix)
            .map(|context| context.plan)
    }

    /// Installs or updates every available plugin in the canonical official
    /// suite, or returns a plan report when `dry_run` is true.
    pub fn install_official_suite(
        &self,
        registry: &PluginRegistry,
        version: Option<&str>,
        dry_run: bool,
    ) -> Result<OfficialSuiteReport, MarketplaceError> {
        let requested = normalize_version_request(version);
        let now_unix = self.now_unix();
        self.ensure_fresh_at(now_unix);
        let OfficialSuiteContext {
            plan,
            repository,
            repository_url,
            targets,
        } = self.official_suite_context(requested, now_unix)?;
        let installed_plugins = registry.list()?;
        let local_plugins = installed_plugins.len();
        let suite_ids: BTreeSet<&str> = plan.plugins.iter().map(|entry| entry.id.as_str()).collect();
        let local_matching_installed = installed_plugins
            .iter()
            .filter(|plugin| {
                plugin.record.repository.as_deref() == Some(repository_url.as_str())
                    && suite_ids.contains(plugin.record.id.as_str())
            })
            .count();
        let mut counts = OfficialSuiteCounts::default();
        let mut entries = Vec::with_capacity(plan.plugins.len());
        let mut failures = Vec::new();
        let mut downloaded_bytes = 0u64;
        for (index, planned) in plan.plugins.iter().enumerate() {
            if planned.status == "missing" {
                counts.missing += 1;
                entries.push(planned.clone());
                continue;
            }
            if dry_run {
                counts.planned += 1;
                let mut entry = planned.clone();
                entry.status = "planned".to_string();
                entry.error = None;
                entries.push(entry);
                continue;
            }
            let Some(target) = targets.get(index).and_then(|target| target.as_ref()) else {
                counts.missing += 1;
                entries.push(planned.clone());
                continue;
            };
            let existing = match registry.get(&target.manifest.id) {
                Ok(plugin) => Some(plugin),
                Err(PluginError::NotFound(_)) => None,
                Err(error) => {
                    counts.failed += 1;
                    let message = error.to_string();
                    failures.push(format!("{}: {message}", target.manifest.id));
                    let mut entry = planned.clone();
                    entry.status = "failed".to_string();
                    entry.error = Some(message);
                    entries.push(entry);
                    continue;
                }
            };
            if let Some(plugin) = &existing {
                if plugin.record.repository.as_deref() == Some(repository_url.as_str())
                    && plugin.record.tag.as_deref() == Some(target.release.tag.as_str())
                    && plugin.record.asset.as_deref() == Some(target.asset.as_str())
                {
                    counts.skipped += 1;
                    let mut entry = planned.clone();
                    entry.status = "skipped".to_string();
                    entry.error = None;
                    entries.push(entry);
                    continue;
                }
            }
            let was_update = existing.is_some();
            let outcome = self.apply_release_asset(
                registry,
                &repository,
                &repository_url,
                &target.release,
                &target.asset,
                &target.manifest.id,
                &target.manifest,
                &target.path_prefix,
                was_update,
            );
            match outcome {
                Ok((_installed, asset_bytes)) => {
                    downloaded_bytes = downloaded_bytes.saturating_add(asset_bytes);
                    let mut entry = planned.clone();
                    if was_update {
                        counts.updated += 1;
                        entry.status = "updated".to_string();
                    } else {
                        counts.installed += 1;
                        entry.status = "installed".to_string();
                    }
                    entry.error = None;
                    entries.push(entry);
                }
                Err(error) => {
                    counts.failed += 1;
                    let message = error.to_string();
                    failures.push(format!("{}: {message}", target.manifest.id));
                    let mut entry = planned.clone();
                    entry.status = "failed".to_string();
                    entry.error = Some(message);
                    entries.push(entry);
                }
            }
        }
        Ok(OfficialSuiteReport {
            target: plan.target,
            repository: plan.repository,
            official: plan.official,
            suite: plan.suite,
            release_tag: plan.release_tag,
            official_plugins: plan.official_plugins,
            available_plugins: plan.available_plugins,
            missing_plugins: plan.missing_plugins,
            local_plugins,
            local_matching_installed,
            total_bytes: plan.total_bytes,
            downloaded_bytes,
            dry_run,
            counts,
            plugins: entries,
            failures,
        })
    }

    fn download_release_asset(
        &self,
        release: &PluginRelease,
        asset_name: &str,
    ) -> Result<DownloadedAsset, MarketplaceError> {
        validate_asset_filename(asset_name)
            .map_err(|error| MarketplaceError::Invalid(error.to_string()))?;
        let is_ncx = asset_name.ends_with(SUITE_NCX_ASSET_EXTENSION);
        let max_bytes = if is_ncx {
            MAX_NCX_PACKAGE_BYTES
        } else {
            MAX_PLUGIN_WASM_BYTES
        };
        let asset = release.asset_named(asset_name).ok_or_else(|| {
            MarketplaceError::NotFound(format!(
                "release `{}` has no `{asset_name}` asset",
                release.tag
            ))
        })?;
        if let Some(size) = asset.size {
            if size > max_bytes {
                return Err(MarketplaceError::ResourceLimit(format!(
                    "release `{}` asset `{asset_name}` is {size} bytes, above the {max_bytes} byte limit",
                    release.tag
                )));
            }
        }
        let url = asset.browser_download_url.trim();
        if let Err(reason) = validate_http_url(url) {
            return Err(MarketplaceError::Invalid(format!(
                "unsupported {asset_name} download URL `{url}`: {reason}"
            )));
        }
        let bytes = self.get_bytes(url, max_bytes, "application/octet-stream")?;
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
        let size = bytes.len() as u64;
        if is_ncx {
            let package = NcxPackage::from_bytes(&bytes).map_err(map_ncx_error)?;
            if package.version() != release.version.as_str() || package.tag() != release.tag {
                return Err(MarketplaceError::IncompatiblePackage(format!(
                    "release `{}` asset `{asset_name}` is .ncx package version `{}` (tag `{}`), expected version `{}` (tag `{}`)",
                    release.tag,
                    package.version(),
                    package.tag(),
                    release.version,
                    release.tag
                )));
            }
            Ok(DownloadedAsset::Ncx {
                package,
                checksum,
                size,
            })
        } else {
            validate_wasm_header(&bytes)
                .map_err(|error| MarketplaceError::InvalidWasm(error.to_string()))?;
            Ok(DownloadedAsset::Wasm {
                bytes,
                checksum,
                size,
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_release_asset(
        &self,
        registry: &PluginRegistry,
        repository: &RepositoryRef,
        repository_url: &str,
        release: &PluginRelease,
        asset_name: &str,
        expected_id: &str,
        manifest: &PluginManifest,
        path_prefix: &str,
        update: bool,
    ) -> Result<(InstalledPlugin, u64), MarketplaceError> {
        let downloaded = self.download_release_asset(release, asset_name)?;
        match downloaded {
            DownloadedAsset::Wasm {
                bytes,
                checksum,
                size,
            } => {
                let skills =
                    self.download_skill_files(repository, &release.tag, path_prefix, manifest)?;
                let installed = if update {
                    registry.update_from_bytes_with_asset_and_skills(
                        manifest,
                        &bytes,
                        &release.version,
                        Some(&release.tag),
                        Some(repository_url),
                        Some(asset_name),
                        &skills,
                    )?
                } else {
                    registry.install_from_bytes_with_asset_and_skills(
                        manifest,
                        &bytes,
                        &release.version,
                        Some(&release.tag),
                        Some(repository_url),
                        Some(asset_name),
                        &skills,
                    )?
                };
                if !installed.record.checksum.eq_ignore_ascii_case(&checksum) {
                    return Err(MarketplaceError::Checksum(format!(
                        "installed checksum {} does not match downloaded payload {checksum}",
                        installed.record.checksum
                    )));
                }
                Ok((installed, size))
            }
            DownloadedAsset::Ncx {
                package,
                checksum,
                size,
            } => {
                if package.id() != expected_id {
                    return Err(MarketplaceError::InvalidPackage(format!(
                        "release `{}` asset `{asset_name}` contains plugin `{}`, expected `{expected_id}`",
                        release.tag,
                        package.id()
                    )));
                }
                let installed = if update {
                    registry.update_ncx_package_with_provenance(
                        &package,
                        Some(repository_url),
                        Some(asset_name),
                    )?
                } else {
                    registry.install_ncx_package_with_provenance(
                        &package,
                        Some(repository_url),
                        Some(asset_name),
                    )?
                };
                let installed_checksum = installed
                    .record
                    .package
                    .as_ref()
                    .map(|record| record.checksum.as_str())
                    .unwrap_or("");
                if !installed_checksum.eq_ignore_ascii_case(&checksum) {
                    return Err(MarketplaceError::Checksum(format!(
                        "installed package checksum {installed_checksum} does not match downloaded package {checksum}"
                    )));
                }
                Ok((installed, size))
            }
        }
    }

    fn download_skill_files(
        &self,
        repository: &RepositoryRef,
        tag: &str,
        path_prefix: &str,
        manifest: &PluginManifest,
    ) -> Result<BTreeMap<String, Vec<u8>>, MarketplaceError> {
        let mut files = BTreeMap::new();
        let mut total = 0u64;
        let prefix = path_prefix.trim_matches('/');
        for path in &manifest.skills {
            validate_skill_path(path)
                .map_err(|error| MarketplaceError::Manifest(error.to_string()))?;
            let relative = if prefix.is_empty() {
                path.clone()
            } else {
                format!("{prefix}/{path}")
            };
            let url = self.raw_url(repository, tag, &relative)?;
            let bytes = self.get_bytes(&url, MAX_SKILL_FILE_BYTES, "text/plain; charset=utf-8")?;
            validate_skill_bytes(path, &bytes)
                .map_err(|error| MarketplaceError::Invalid(error.to_string()))?;
            total = total.checked_add(bytes.len() as u64).ok_or_else(|| {
                MarketplaceError::ResourceLimit(
                    "plugin-shipped skill files exceed the total size limit".to_string(),
                )
            })?;
            if total > MAX_SKILL_TOTAL_BYTES {
                return Err(MarketplaceError::ResourceLimit(format!(
                    "plugin-shipped skill files are {total} bytes, above the {MAX_SKILL_TOTAL_BYTES} byte total limit"
                )));
            }
            files.insert(path.clone(), bytes);
        }
        Ok(files)
    }

    fn get_bytes(
        &self,
        url: &str,
        max_bytes: u64,
        accept: &str,
    ) -> Result<Vec<u8>, MarketplaceError> {
        self.validate_bases()?;
        validate_http_url(url).map_err(|reason| {
            MarketplaceError::Invalid(format!(
                "unsupported marketplace URL `{url}`: {reason}"
            ))
        })?;
        let mut current = url.to_string();
        let mut redirects = 0usize;
        loop {
            let request = self
                .agent
                .get(&current)
                .set("User-Agent", USER_AGENT)
                .set("Accept", accept)
                .set("X-GitHub-Api-Version", "2022-11-28");
            let response = match request.call() {
                Ok(response) => response,
                Err(ureq::Error::Status(status, _)) => {
                    return Err(MarketplaceError::Http {
                        url: current,
                        status,
                    });
                }
                Err(ureq::Error::Transport(error)) => {
                    return Err(MarketplaceError::Network(format!(
                        "request `{current}` failed: {error}"
                    )));
                }
            };
            let status = response.status();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .header("Location")
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string);
                let Some(location) = location else {
                    return Err(MarketplaceError::Http {
                        url: current,
                        status,
                    });
                };
                drop(response);
                if redirects >= MAX_REDIRECTS {
                    return Err(MarketplaceError::Network(format!(
                        "request `{url}` exceeded {MAX_REDIRECTS} redirects"
                    )));
                }
                let next = resolve_redirect_location(&current, &location).map_err(|reason| {
                    MarketplaceError::Invalid(format!(
                        "unsupported redirect URL `{location}` from `{current}`: {reason}"
                    ))
                })?;
                redirects += 1;
                current = next;
                continue;
            }
            if (300..400).contains(&status) {
                return Err(MarketplaceError::Http {
                    url: current,
                    status,
                });
            }
            return read_bounded_response(response, &current, max_bytes);
        }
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

enum DownloadedAsset {
    Wasm {
        bytes: Vec<u8>,
        checksum: String,
        size: u64,
    },
    Ncx {
        package: NcxPackage,
        checksum: String,
        size: u64,
    },
}

fn map_ncx_error(error: PluginError) -> MarketplaceError {
    match error {
        PluginError::IncompatiblePackage(message) => MarketplaceError::IncompatiblePackage(message),
        PluginError::Checksum(message) => MarketplaceError::Checksum(message),
        PluginError::UnsafePath(message) | PluginError::UnsafePackage(message) => {
            MarketplaceError::UnsafePath(message)
        }
        PluginError::PackageLimit(message) => MarketplaceError::ResourceLimit(message),
        PluginError::Invalid(message) => MarketplaceError::InvalidPackage(message),
        PluginError::NotFound(message) => MarketplaceError::NotFound(message),
        PluginError::AlreadyInstalled(id) => MarketplaceError::AlreadyInstalled(id),
        PluginError::Io(error) => MarketplaceError::Io(error),
    }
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

fn current_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_cache(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-marketplace-url-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn client(api_base: &str, raw_base: &str, label: &str) -> MarketplaceClient {
        MarketplaceClient::new(
            MarketplaceConfig::new(temp_cache(label))
                .with_api_base(api_base)
                .with_raw_base(raw_base),
        )
    }

    fn repository() -> RepositoryRef {
        RepositoryRef::parse_slug("acme/plugin").unwrap()
    }

    fn serve(responses: Vec<&'static str>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        (format!("http://{address}"), handle)
    }

    #[test]
    fn base_url_overrides_require_https_or_loopback_http() {
        let remote_http = client("http://api.github.com", DEFAULT_RAW_BASE, "api-http");
        let error = remote_http.api_url("/repos/o/r").unwrap_err();
        assert!(matches!(error, MarketplaceError::Invalid(_)), "{error:?}");
        assert!(error.to_string().contains("invalid GitHub API base URL"));

        let remote_http = client(DEFAULT_API_BASE, "http://raw.githubusercontent.com", "raw-http");
        let error = remote_http
            .raw_url(&repository(), "main", "marketplace.json")
            .unwrap_err();
        assert!(matches!(error, MarketplaceError::Invalid(_)), "{error:?}");
        assert!(error.to_string().contains("invalid GitHub raw base URL"));

        for base in [
            "ftp://api.github.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "https://user@api.github.com",
            "https://api.github.com?x=1",
            "http://api.github.com:0",
        ] {
            let bad = client(base, DEFAULT_RAW_BASE, "api-invalid");
            let error = bad.api_url("/repos/o/r").unwrap_err();
            assert!(
                matches!(error, MarketplaceError::Invalid(_)),
                "base {base:?} must be rejected: {error:?}"
            );
            let bad = client(DEFAULT_API_BASE, base, "raw-invalid");
            let error = bad
                .raw_url(&repository(), "main", "marketplace.json")
                .unwrap_err();
            assert!(
                matches!(error, MarketplaceError::Invalid(_)),
                "raw base {base:?} must be rejected: {error:?}"
            );
        }

        for base in [
            "https://api.github.com",
            "http://127.0.0.1:8080/api",
            "http://localhost:9000/api",
            "http://[::1]:9000/api",
        ] {
            let good = client(base, DEFAULT_RAW_BASE, "api-ok");
            assert_eq!(
                good.api_url("/repos/o/r").unwrap(),
                format!("{base}/repos/o/r")
            );
        }
        for base in [
            "https://raw.githubusercontent.com",
            "http://127.0.0.1:8080/raw",
            "http://localhost:9000/raw",
            "http://[::1]:9000/raw",
        ] {
            let good = client(DEFAULT_API_BASE, base, "raw-ok");
            assert_eq!(
                good.raw_url(&repository(), "main", "marketplace.json")
                    .unwrap(),
                format!("{base}/acme/plugin/main/marketplace.json")
            );
        }
    }

    #[test]
    fn get_bytes_rejects_invalid_base_override_before_network() {
        let client = client(
            DEFAULT_API_BASE,
            "http://raw.githubusercontent.com",
            "invalid-base-config",
        );
        let error = client
            .get_bytes(
                "http://127.0.0.1:9/plugin.wasm",
                64,
                "application/octet-stream",
            )
            .unwrap_err();
        assert!(matches!(error, MarketplaceError::Invalid(_)), "{error:?}");
        assert!(
            error.to_string().contains("invalid GitHub raw base URL"),
            "{error}"
        );
    }

    #[test]
    fn get_bytes_rejects_remote_plaintext_and_invalid_download_urls_before_network() {
        let client = client(DEFAULT_API_BASE, DEFAULT_RAW_BASE, "download-url");
        for url in [
            "http://github.com/o/r/releases/download/v1.0.0/plugin.wasm",
            "http://objects.githubusercontent.com/plugin.wasm",
            "http://192.0.2.1/plugin.wasm",
            "http://raw.githubusercontent.com/o/r/main/plugin.wasm",
            "ftp://github.com/plugin.wasm",
            "file:///C:/plugin.wasm",
            "javascript:alert(1)",
            "https://user@github.com/plugin.wasm",
            "https://github.com/o/r#fragment",
        ] {
            let error = client
                .get_bytes(url, 64, "application/octet-stream")
                .unwrap_err();
            assert!(
                matches!(error, MarketplaceError::Invalid(_)),
                "URL {url:?} must be rejected as invalid: {error:?}"
            );
        }
    }

    #[test]
    fn get_bytes_follows_validated_loopback_redirects() {
        let (base, handle) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        ]);
        let client = client(DEFAULT_API_BASE, DEFAULT_RAW_BASE, "redirect-ok");
        let bytes = client
            .get_bytes(&format!("{base}/start"), 64, "application/octet-stream")
            .unwrap();
        assert_eq!(bytes, b"ok");
        handle.join().unwrap();
    }

    #[test]
    fn get_bytes_rejects_remote_plaintext_redirect_without_following() {
        let (base, handle) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: http://github.com/evil/plugin.wasm\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);
        let client = client(DEFAULT_API_BASE, DEFAULT_RAW_BASE, "redirect-plaintext");
        let error = client
            .get_bytes(&format!("{base}/start"), 64, "application/octet-stream")
            .unwrap_err();
        match error {
            MarketplaceError::Invalid(message) => {
                assert!(
                    message.contains("plaintext http") || message.contains("https"),
                    "redirect error must explain the HTTPS policy: {message}"
                );
            }
            other => panic!("expected invalid redirect error, got {other:?}"),
        }
        handle.join().unwrap();
    }
}
