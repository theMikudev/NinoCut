//! GitHub Release parsing, semver filtering, and deterministic ordering.

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::manifest::PLUGIN_WASM_FILE;

use super::MarketplaceError;

/// Releases requested per GitHub API page.
pub const RELEASES_PER_PAGE: u32 = 100;
/// Maximum number of release pages fetched.
pub const MAX_RELEASE_PAGES: u32 = 10;
/// Maximum number of releases accepted across pages.
pub const MAX_RELEASES: usize = 1000;
/// Maximum accepted releases API response size.
pub const MAX_RELEASE_API_BYTES: u64 = 4 * 1024 * 1024;

/// One release asset included in version listings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub digest: Option<String>,
}

/// One installable plugin release.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PluginRelease {
    pub tag: String,
    pub version: String,
    pub prerelease: bool,
    pub latest: bool,
    pub size: Option<u64>,
    pub assets: Vec<ReleaseAssetInfo>,
}

impl PluginRelease {
    #[must_use]
    pub fn wasm_asset(&self) -> Option<&ReleaseAssetInfo> {
        self.assets
            .iter()
            .find(|asset| asset.name == PLUGIN_WASM_FILE)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct GitHubRelease {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GitHubAsset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub digest: Option<String>,
}

struct ParsedRelease {
    release: PluginRelease,
    semver: Version,
}

/// Filters drafts and invalid tags, requires a downloadable `plugin.wasm`
/// asset, sorts by semver descending, and marks the highest stable release (or
/// highest prerelease fallback) as latest.
pub(crate) fn build_releases(raw: Vec<GitHubRelease>) -> Vec<PluginRelease> {
    let mut parsed = Vec::new();
    let mut seen_tags = std::collections::BTreeSet::new();
    for release in raw.into_iter().take(MAX_RELEASES) {
        if release.draft {
            continue;
        }
        let Some(version_text) = release.tag_name.strip_prefix('v') else {
            continue;
        };
        let Ok(semver) = Version::parse(version_text) else {
            continue;
        };
        let Some(wasm) = release
            .assets
            .iter()
            .find(|asset| asset.name == PLUGIN_WASM_FILE)
        else {
            continue;
        };
        if !valid_download_url(&wasm.browser_download_url) {
            continue;
        }
        if !seen_tags.insert(release.tag_name.clone()) {
            continue;
        }
        let prerelease = release.prerelease || !semver.pre.is_empty();
        let size = wasm.size;
        let mut assets: Vec<ReleaseAssetInfo> = release
            .assets
            .into_iter()
            .map(|asset| ReleaseAssetInfo {
                name: asset.name,
                browser_download_url: asset.browser_download_url,
                size: asset.size,
                digest: asset.digest,
            })
            .collect();
        assets.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.browser_download_url.cmp(&right.browser_download_url))
        });
        parsed.push(ParsedRelease {
            release: PluginRelease {
                tag: release.tag_name,
                version: semver.to_string(),
                prerelease,
                latest: false,
                size,
                assets,
            },
            semver,
        });
    }
    parsed.sort_by(|left, right| {
        right
            .semver
            .cmp(&left.semver)
            .then_with(|| left.release.tag.cmp(&right.release.tag))
    });
    if !parsed.is_empty() {
        let latest = parsed
            .iter()
            .position(|entry| !entry.release.prerelease)
            .unwrap_or(0);
        parsed[latest].release.latest = true;
    }
    parsed.into_iter().map(|entry| entry.release).collect()
}

fn valid_download_url(url: &str) -> bool {
    let url = url.trim();
    !url.is_empty()
        && url.len() <= 2048
        && (url.starts_with("https://") || url.starts_with("http://"))
}

pub(crate) fn select_release<'a>(
    releases: &'a [PluginRelease],
    requested: Option<&str>,
) -> Result<&'a PluginRelease, MarketplaceError> {
    let requested = requested
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "latest");
    if let Some(requested) = requested {
        let bare = requested.strip_prefix('v').unwrap_or(requested);
        releases
            .iter()
            .find(|release| {
                release.tag == requested
                    || release.version == requested
                    || release.version == bare
            })
            .ok_or_else(|| MarketplaceError::NotFound(format!(
                "no release matches `{requested}`; available latest release: {}",
                releases
                    .iter()
                    .find(|release| release.latest)
                    .map(|release| release.tag.as_str())
                    .unwrap_or("none")
            )))
    } else {
        releases
            .iter()
            .find(|release| release.latest)
            .ok_or_else(|| {
                MarketplaceError::NotFound(
                    "plugin has no installable releases (tags must match v<semver> and include plugin.wasm)"
                        .to_string(),
                )
            })
    }
}
