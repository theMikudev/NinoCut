//! GitHub-hosted effect-plugin marketplace client.
//!
//! The main index (`ninocut.marketplace-index/v1`) is cached locally. Any
//! marketplace operation lazily checks whether the cached index is due for a
//! fresh remote check (at most about once per hour, using the hourly GitHub
//! Actions index workflow schedule when readable and an hourly local fallback
//! otherwise). Explicit `marketplace-refresh` always performs a remote check.
//! No background network access is performed.

mod client;
mod error;
mod index;
mod release;
mod schedule;
mod url;

pub use client::{
    normalize_version_request, CacheMeta, MarketplaceClient, MarketplaceConfig,
    OfficialSuiteCounts, OfficialSuitePlan, OfficialSuitePluginReport, OfficialSuiteReport,
    PluginInfo, RefreshReport, SuiteMetadata, SuitePluginInfo, VersionsReport, CACHE_INDEX_FILE,
    CACHE_META_FILE, DEFAULT_API_BASE, DEFAULT_RAW_BASE, MAX_ACTIONS_RESPONSE_BYTES,
    MAX_CONTENTS_RESPONSE_BYTES, MAX_INDEX_BYTES, MAX_META_BYTES, MAX_SCHEDULE_BYTES,
};
pub use error::MarketplaceError;
pub use index::{
    MarketplaceEntry, MarketplaceIndex, RepositoryRef, ResolvedEntry,
    DEFAULT_MARKETPLACE_REF, DEFAULT_MARKETPLACE_REPOSITORY, MARKETPLACE_INDEX_SCHEMA,
    MAX_INDEX_ENTRIES, OFFICIAL_SUITE_REPOSITORY,
};
pub use release::{
    PluginRelease, ReleaseAssetInfo, MAX_RELEASES, MAX_RELEASE_API_BYTES, MAX_RELEASE_PAGES,
    PLUGIN_NCX_FILE, RELEASES_PER_PAGE,
};
pub use schedule::{
    floor_hour_unix, next_check_from_latest_run, next_local_check_unix, next_top_of_hour_unix,
    parse_rfc3339_unix, CacheSchedule, CACHE_SCHEDULE_FILE, CACHE_SCHEDULE_SCHEMA,
    INDEX_INTERVAL_SECONDS, MARKETPLACE_WORKFLOW_FILE, MARKETPLACE_WORKFLOW_NAME,
    REFRESH_BUFFER_SECONDS, SCHEDULE_SOURCE_ACTIONS, SCHEDULE_SOURCE_LOCAL,
    SCHEDULE_SOURCE_OFFLINE,
};
