//! Effect-only plugin metadata, local registry, GitHub marketplace client, and
//! sandboxed WebAssembly effect host.
//!
//! - [`manifest`] defines `ninocut.plugin/v2` effect metadata and parameter
//!   encoding.
//! - [`ncx`] validates native `.ncx` ZIP plugin packages
//!   (`ninocut.plugin-package/v1`) containing a versioned wrapper manifest,
//!   `effect.wasm`, optional skills/README, and bounded `assets/`.
//! - [`registry`] atomically installs, lists, updates, enables/disables, and
//!   removes local effect plugins with BLAKE3 checksums.
//! - [`marketplace`] refreshes and searches the GitHub-hosted main marketplace
//!   index, lists releases, and installs/updates effect plugins with digest,
//!   BLAKE3, and WASM header verification.
//! - [`wasm`] (feature `wasm`, enabled by default) runs effect plugins in
//!   `wasmtime` without WASI, networking, filesystem, process, or clock access.
//!
//! Errors are typed: registry operations return [`PluginError`], marketplace
//! operations return [`marketplace::MarketplaceError`], and the WebAssembly
//! host returns [`wasm::HostError`]. Each type exposes stable
//! machine-readable `code()` strings.

use std::fmt;
use std::io;

mod fsutil;
mod hex;

pub mod manifest;
pub mod marketplace;
pub mod ncx;
pub mod registry;
pub mod suite;
#[cfg(feature = "wasm")]
pub mod wasm;

pub use manifest::{
    blake3_hex, sha256_hex, validate_skill_bytes, validate_skill_path, validate_wasm_header, EffectMedia,
    EffectMetadata, EffectParam, EffectParams, InputRole, InputSpec, OutputDimensions,
    OutputFormat, OutputSpec,
    PluginManifest, PresetSpec, EFFECT_PARAM_TYPE_FLOAT, MAX_EFFECT_FUEL_LIMIT, MAX_EFFECT_INPUTS,
    MAX_EFFECT_PARAMS, MAX_EFFECT_PARAMS_V3, MAX_METADATA_BYTES, MAX_PARAM_BLOB_BYTES, MAX_SKILLS,
    MAX_SKILL_FILE_BYTES, MAX_SKILL_TOTAL_BYTES, MAX_STATE_BYTES, MIN_EFFECT_FUEL_LIMIT,
    PLUGIN_SCHEMA, PLUGIN_SCHEMA_V3, PLUGIN_TYPE_EFFECT, PLUGIN_WASM_FILE,
};
pub use marketplace::{
    floor_hour_unix, next_check_from_latest_run, next_local_check_unix, next_top_of_hour_unix,
    normalize_version_request, parse_rfc3339_unix, CacheMeta, CacheSchedule, MarketplaceClient,
    MarketplaceConfig, MarketplaceEntry, MarketplaceError, MarketplaceIndex, OfficialSuiteCounts,
    OfficialSuitePlan, OfficialSuitePluginReport, OfficialSuiteReport, PluginInfo, PluginRelease,
    RefreshReport, ReleaseAssetInfo, RepositoryRef, ResolvedEntry, SuiteMetadata,
    SuitePluginInfo, VersionsReport, CACHE_INDEX_FILE, CACHE_META_FILE, CACHE_SCHEDULE_FILE,
    CACHE_SCHEDULE_SCHEMA, DEFAULT_API_BASE, DEFAULT_MARKETPLACE_REF,
    DEFAULT_MARKETPLACE_REPOSITORY, DEFAULT_RAW_BASE, INDEX_INTERVAL_SECONDS,
    MARKETPLACE_INDEX_SCHEMA, MARKETPLACE_WORKFLOW_FILE, MARKETPLACE_WORKFLOW_NAME,
    MAX_ACTIONS_RESPONSE_BYTES, MAX_INDEX_BYTES, MAX_RELEASE_API_BYTES, MAX_RELEASE_PAGES,
    MAX_RELEASES, MAX_SCHEDULE_BYTES, OFFICIAL_SUITE_REPOSITORY, PLUGIN_NCX_FILE,
    REFRESH_BUFFER_SECONDS, RELEASES_PER_PAGE, SCHEDULE_SOURCE_ACTIONS, SCHEDULE_SOURCE_LOCAL,
    SCHEDULE_SOURCE_OFFLINE,
};
pub use ncx::{
    validate_ncx_asset_path, validate_ncx_path, NcxChecksumSummary, NcxFileInfo, NcxInspectReport,
    NcxManifest, NcxPackage, NcxWasmChecksum, MAX_NCX_ASSET_FILE_BYTES, MAX_NCX_ASSET_TOTAL_BYTES,
    MAX_NCX_ENTRIES, MAX_NCX_MANIFEST_BYTES, MAX_NCX_PACKAGE_BYTES, MAX_NCX_PATH_LEN,
    MAX_NCX_TOTAL_UNCOMPRESSED_BYTES, NCX_EXTENSION, NCX_MANIFEST_FILE, NCX_PACKAGE_FORMAT,
    NCX_PACKAGE_SCHEMA, NCX_README_FILE, NCX_WASM_FILE,
};
pub use registry::{
    InstalledPackageRecord, InstalledPlugin, InstalledRecord, PluginRegistry,
    DEFAULT_LOCAL_VERSION, MAX_PLUGIN_WASM_BYTES, MAX_README_BYTES, METADATA_FILE, PLUGINS_DIR,
    README_FILE, RECORD_FILE,
};
pub use suite::{
    validate_asset_filename, validate_suite_path, PluginSuite, SuitePlugin,
    MAX_SUITE_ASSET_NAME_LEN, MAX_SUITE_PATH_LEN, PLUGIN_SUITE_SCHEMA,
    SUITE_ASSET_EXTENSION, SUITE_NCX_ASSET_EXTENSION,
};
#[cfg(feature = "wasm")]
pub use wasm::{
    AudioEffectInput, AudioEffectOutput, EffectFrameContext, EffectInput, EffectInputV2,
    EffectLimits, EffectNamedInput, EffectNamedInputData, EffectOutput, HostError, WasmEffect,
    WasmHost, AUDIO_CONTEXT_SIZE, AUDIO_EFFECT_ABI_NAME, AUDIO_EFFECT_ABI_VERSION,
    AUDIO_FORMAT_INTERLEAVED_F32, AUDIO_RESULT_DESCRIPTOR_SIZE, COLOR_SPACE_DISPLAY_SRGB,
    COLOR_SPACE_LINEAR_SRGB, CONTEXT_SIZE_AUDIO, CONTEXT_SIZE_V2, EFFECT_ABI_NAME,
    EFFECT_ABI_NAME_AUDIO, EFFECT_ABI_NAME_V2, EFFECT_ABI_VERSION, EFFECT_ABI_VERSION_AUDIO,
    EFFECT_ABI_VERSION_V2, EXPORT_PROCESS_AUDIO, OUTPUT_FORMAT_RGBA32F, OUTPUT_FORMAT_RGBA8,
    RESULT_DESCRIPTOR_SIZE_AUDIO, RESULT_DESCRIPTOR_SIZE_V2, STATE_FLAGS_OFFSET,
    STATE_FLAG_FRESH_ZERO, STATE_LEN_OFFSET, STATE_PTR_OFFSET,
};

pub type PluginResult<T> = Result<T, PluginError>;

#[derive(Debug)]
pub enum PluginError {
    Invalid(String),
    Io(io::Error),
    NotFound(String),
    AlreadyInstalled(String),
    Checksum(String),
    UnsafePath(String),
    UnsafePackage(String),
    PackageLimit(String),
    IncompatiblePackage(String),
}

impl PluginError {
    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "plugin.invalid",
            Self::Io(_) => "plugin.io",
            Self::NotFound(_) => "plugin.not_found",
            Self::AlreadyInstalled(_) => "plugin.already_installed",
            Self::Checksum(_) => "plugin.checksum",
            Self::UnsafePath(_) => "plugin.unsafe_path",
            Self::UnsafePackage(_) => "plugin.package_unsafe",
            Self::PackageLimit(_) => "plugin.package_limit",
            Self::IncompatiblePackage(_) => "plugin.package_incompatible",
        }
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::NotFound(id) => write!(formatter, "plugin `{id}` was not found"),
            Self::AlreadyInstalled(id) => {
                write!(formatter, "plugin `{id}` is already installed")
            }
            Self::Checksum(message) => write!(formatter, "checksum failure: {message}"),
            Self::UnsafePath(message) => write!(formatter, "unsafe path: {message}"),
            Self::UnsafePackage(message) => write!(formatter, "unsafe .ncx package: {message}"),
            Self::PackageLimit(message) => write!(formatter, ".ncx package limit: {message}"),
            Self::IncompatiblePackage(message) => {
                write!(formatter, "incompatible .ncx package: {message}")
            }
        }
    }
}

impl std::error::Error for PluginError {}

impl From<io::Error> for PluginError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
