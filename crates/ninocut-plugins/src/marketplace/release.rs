//! GitHub Release parsing, semver filtering, and deterministic ordering.

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::manifest::PLUGIN_WASM_FILE;
use crate::suite::validate_asset_filename;

use super::MarketplaceError;

/// Canonical native `.ncx` release asset name for single-effect plugins.
pub const PLUGIN_NCX_FILE: &str = "plugin.ncx";

/// Releases requested per GitHub API page.
pub const RELEASES_PER_PAGE: u32 = 100;
/// Maximum number of release pages fetched.
pub const MAX_RELEASE_PAGES: u32 = 10;
/// Maximum number of releases accepted across pages.
pub const MAX_RELEASES: usize = 1000;
/// Maximum accepted releases API response size per page.
///
/// Official suites with long release histories and hundreds of release assets
/// per release can exceed several MiB of JSON; keep a generous but bounded cap.
pub const MAX_RELEASE_API_BYTES: u64 = 32 * 1024 * 1024;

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
        self.asset_named(PLUGIN_WASM_FILE)
    }

    #[must_use]
    pub fn asset_named(&self, name: &str) -> Option<&ReleaseAssetInfo> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// Deterministic single-effect release asset preference order:
/// `plugin.ncx`, then `<id>.ncx` when that is a safe asset basename, then
/// `plugin.wasm`. Existing `.wasm`-only releases resolve unchanged.
pub(crate) fn single_release_asset_names(id: &str) -> Vec<String> {
    let mut names = vec![PLUGIN_NCX_FILE.to_string()];
    let id_asset = format!("{id}.ncx");
    if id_asset.as_str() != PLUGIN_NCX_FILE && validate_asset_filename(&id_asset).is_ok() {
        names.push(id_asset);
    }
    names.push(PLUGIN_WASM_FILE.to_string());
    names
}

/// Expected release asset names for a single-effect repository manifest id.
pub(crate) fn single_release_expected_assets(id: &str) -> std::collections::BTreeSet<String> {
    single_release_asset_names(id).into_iter().collect()
}

/// Selects the deterministic installable asset for a single-effect release.
pub(crate) fn select_single_release_asset<'a>(
    release: &'a PluginRelease,
    id: &str,
) -> Option<&'a ReleaseAssetInfo> {
    single_release_asset_names(id)
        .iter()
        .find_map(|name| release.asset_named(name))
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

/// Filters drafts and invalid tags, requires at least one downloadable asset
/// from `expected_assets`, sorts by semver descending, and marks the highest
/// stable release (or highest prerelease fallback) as latest.
///
/// For a single-effect repository `expected_assets` contains `plugin.ncx`,
/// optional safe `<id>.ncx`, and legacy `plugin.wasm`. For a suite it
/// contains every resolved suite asset name (`.wasm` or `.ncx`), so releases
/// with at least one expected asset are listed.
pub(crate) fn build_releases(
    raw: Vec<GitHubRelease>,
    expected_assets: &std::collections::BTreeSet<String>,
) -> Vec<PluginRelease> {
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
        let matching: Vec<&GitHubAsset> = release
            .assets
            .iter()
            .filter(|asset| expected_assets.contains(&asset.name))
            .collect();
        if !matching
            .iter()
            .any(|asset| valid_download_url(&asset.browser_download_url))
        {
            continue;
        }
        if !seen_tags.insert(release.tag_name.clone()) {
            continue;
        }
        let prerelease = release.prerelease || !semver.pre.is_empty();
        let size = if matching.len() == 1 {
            matching[0].size
        } else {
            None
        };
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
    super::url::is_allowed_http_url(url.trim())
}

#[cfg(test)]
mod tests {
    use super::valid_download_url;

    #[test]
    fn download_urls_require_https_except_loopback_http() {
        assert!(valid_download_url(
            "https://github.com/o/r/releases/download/v1.0.0/plugin.wasm"
        ));
        assert!(valid_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset?sig=abc"
        ));
        assert!(valid_download_url("http://127.0.0.1:8080/plugin.wasm"));
        assert!(valid_download_url("http://localhost/plugin.wasm"));
        for url in [
            "",
            "http://github.com/o/r/releases/download/v1.0.0/plugin.wasm",
            "http://objects.githubusercontent.com/plugin.wasm",
            "http://192.168.1.20/plugin.wasm",
            "ftp://github.com/o/r/plugin.wasm",
            "file:///C:/plugin.wasm",
            "javascript:alert(1)",
            "https://user@github.com/plugin.wasm",
            "https://github.com/o/r#fragment",
        ] {
            assert!(!valid_download_url(url), "{url:?} must be rejected");
        }
    }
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
                    "plugin has no installable releases (tags must match v<semver> and include an installable plugin asset)".to_string(),
                )
            })
    }
}

/// Selects the requested release (requiring `asset_name`) or, for latest, the
/// highest stable release containing `asset_name` (falling back to the highest
/// prerelease containing it).
pub(crate) fn select_release_for_asset<'a>(
    releases: &'a [PluginRelease],
    requested: Option<&str>,
    asset_name: &str,
) -> Result<&'a PluginRelease, MarketplaceError> {
    let requested = requested
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "latest");
    if let Some(requested) = requested {
        let bare = requested.strip_prefix('v').unwrap_or(requested);
        let release = releases
            .iter()
            .find(|release| {
                release.tag == requested
                    || release.version == requested
                    || release.version == bare
            })
            .ok_or_else(|| {
                MarketplaceError::NotFound(format!(
                    "no release matches `{requested}`; available latest release: {}",
                    releases
                        .iter()
                        .find(|release| release.latest)
                        .map(|release| release.tag.as_str())
                        .unwrap_or("none")
                ))
            })?;
        if release.asset_named(asset_name).is_none() {
            return Err(MarketplaceError::NotFound(format!(
                "release `{}` has no `{asset_name}` asset",
                release.tag
            )));
        }
        return Ok(release);
    }
    if let Some(release) = releases
        .iter()
        .find(|release| !release.prerelease && release.asset_named(asset_name).is_some())
    {
        return Ok(release);
    }
    releases
        .iter()
        .find(|release| release.asset_named(asset_name).is_some())
        .ok_or_else(|| {
            MarketplaceError::NotFound(format!(
                "plugin has no installable releases containing `{asset_name}`"
            ))
        })
}
