//! GitHub-hosted effect-plugin marketplace client.
//!
//! The main index (`ninocut.marketplace-index/v1`) is cached locally; explicit
//! network commands refresh the cache and fetch repository metadata and GitHub
//! Releases. No background network access is performed.

mod client;
mod error;
mod index;
mod release;

pub use client::{
    normalize_version_request, CacheMeta, MarketplaceClient, MarketplaceConfig,
    OfficialSuiteCounts, OfficialSuitePlan, OfficialSuitePluginReport, OfficialSuiteReport,
    PluginInfo, RefreshReport, SuiteMetadata, SuitePluginInfo, VersionsReport, CACHE_INDEX_FILE,
    CACHE_META_FILE, DEFAULT_API_BASE, DEFAULT_RAW_BASE, MAX_CONTENTS_RESPONSE_BYTES,
    MAX_INDEX_BYTES, MAX_META_BYTES,
};
pub use error::MarketplaceError;
pub use index::{
    MarketplaceEntry, MarketplaceIndex, RepositoryRef, ResolvedEntry,
    DEFAULT_MARKETPLACE_REF, DEFAULT_MARKETPLACE_REPOSITORY, MARKETPLACE_INDEX_SCHEMA,
    MAX_INDEX_ENTRIES, OFFICIAL_SUITE_REPOSITORY,
};
pub use release::{
    PluginRelease, ReleaseAssetInfo, MAX_RELEASES, MAX_RELEASE_API_BYTES, MAX_RELEASE_PAGES,
    RELEASES_PER_PAGE,
};
