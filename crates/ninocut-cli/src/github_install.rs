//! Install a NinoCut release fetched from GitHub Releases.
//!
//! This is an explicit opt-in network path: the rest of the engine stays
//! offline-first. The downloaded installer is verified against the release
//! asset digest or a `*.sha256` asset before it is executed.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const USER_AGENT: &str = "NinoCut-CLI";
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub struct GitHubInstallRequest {
    pub repository: String,
    pub tag: String,
    pub asset: String,
    pub token: Option<String>,
    pub path: PathBuf,
    pub no_path: bool,
    pub official_plugins: bool,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize, Clone)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

/// Verified release asset bytes downloaded for an automatic update.
#[derive(Debug, Clone)]
pub struct GitHubReleaseAsset {
    pub repository: String,
    pub tag: String,
    pub asset: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

fn resolve_token(token: Option<&str>) -> Option<String> {
    token
        .map(str::to_owned)
        .or_else(|| std::env::var("GITHUB_TOKEN").ok())
        .filter(|token| !token.trim().is_empty())
}

fn select_asset<'a>(
    release: &'a Release,
    requested: &str,
) -> Result<&'a ReleaseAsset, String> {
    if requested != "auto" {
        return release
            .assets
            .iter()
            .find(|asset| asset.name == requested)
            .ok_or_else(|| missing_asset(release, requested));
    }
    let version = release.tag_name.trim_start_matches('v');
    #[cfg(windows)]
    let _ = version;
    #[cfg(windows)]
    let candidates = vec![
        "NinoCut-Setup.exe".to_string(),
        "NinoCut-Portable.exe".to_string(),
        "ninocut.exe".to_string(),
    ];
    #[cfg(not(windows))]
    let candidates = vec![format!("NinoCut-{version}-linux-x86_64.tar.gz")];
    release
        .assets
        .iter()
        .find(|asset| candidates.iter().any(|name| name == &asset.name))
        .ok_or_else(|| missing_asset(release, "auto"))
}

fn missing_asset(release: &Release, requested: &str) -> String {
    format!(
        "release {} has no asset `{}`; assets: {}",
        release.tag_name,
        requested,
        release
            .assets
            .iter()
            .map(|asset| asset.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn load_release(repository: &str, tag: &str, token: Option<&str>) -> Result<Release, String> {
    validate_repository(repository)?;
    let api = if tag == "latest" {
        format!("https://api.github.com/repos/{repository}/releases/latest")
    } else {
        format!("https://api.github.com/repos/{repository}/releases/tags/{tag}")
    };
    get_json(&api, token)
}

/// Return the tag name of the latest GitHub release.
pub fn latest_release_tag(repository: &str, token: Option<&str>) -> Result<String, String> {
    let token = resolve_token(token);
    let release = load_release(repository, "latest", token.as_deref())?;
    Ok(release.tag_name)
}

/// Download and verify the first preferred asset present in a release.
pub fn fetch_release_asset(
    repository: &str,
    tag: &str,
    preferred_assets: &[String],
    token: Option<&str>,
) -> Result<GitHubReleaseAsset, String> {
    let token = resolve_token(token);
    let release = load_release(repository, tag, token.as_deref())?;
    let asset = preferred_assets
        .iter()
        .find_map(|name| release.assets.iter().find(|asset| &asset.name == name))
        .ok_or_else(|| {
            let requested = if preferred_assets.is_empty() {
                "any supported asset".to_string()
            } else {
                preferred_assets.join(", ")
            };
            missing_asset(&release, &requested)
        })?;
    let bytes = download(&asset.browser_download_url, token.as_deref())?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(format!(
            "release asset is {} bytes, above the {} byte limit",
            bytes.len(),
            MAX_ASSET_BYTES
        ));
    }
    verify_checksum(&release, asset, &bytes, token.as_deref())?;
    Ok(GitHubReleaseAsset {
        repository: repository.to_string(),
        tag: release.tag_name,
        asset: asset.name.clone(),
        sha256: hex_digest(&bytes),
        bytes,
    })
}

pub fn install(request: &GitHubInstallRequest) -> Result<serde_json::Value, String> {
    validate_repository(&request.repository)?;
    let tag = if request.tag == "latest" {
        "latest".to_string()
    } else {
        request.tag.clone()
    };
    let token = resolve_token(request.token.as_deref());
    let release = load_release(&request.repository, &tag, token.as_deref())?;
    let asset = select_asset(&release, &request.asset)?;
    let bytes = download(&asset.browser_download_url, token.as_deref())?;
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(format!(
            "release asset is {} bytes, above the {} byte limit",
            bytes.len(),
            MAX_ASSET_BYTES
        ));
    }
    verify_checksum(&release, asset, &bytes, token.as_deref())?;

    let temporary = temporary_path();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| format!("create downloaded installer: {error}"))?;
    if let Err(error) = file.write_all(&bytes) {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("write downloaded installer: {error}"));
    }
    drop(file);
    let mut command = Command::new(&temporary);
    command
        .arg("install")
        .arg("--path")
        .arg(&request.path)
        .arg("--json");
    if request.no_path {
        command.arg("--no-path");
    }
    if request.official_plugins {
        command.arg("--official-plugins");
    }
    let output = match command.output() {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("run downloaded installer: {error}"));
        }
    };
    let _ = std::fs::remove_file(&temporary);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let envelope: serde_json::Value = serde_json::from_str(stdout.trim()).map_err(|error| {
        format!(
            "downloaded installer did not return JSON: {error}; stderr: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    if !output.status.success() || envelope.get("ok") != Some(&serde_json::Value::Bool(true)) {
        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("downloaded installer failed");
        return Err(message.to_string());
    }
    let data = envelope
        .get("data")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    Ok(serde_json::json!({
        "source": format!("github:{}/{}", request.repository, release.tag_name),
        "tag": release.tag_name,
        "asset": asset.name,
        "sha256": hex_digest(&bytes),
        "official_plugins_command": "ninocut plugin install-official --json",
        "data": data,
    }))
}

fn validate_repository(repository: &str) -> Result<(), String> {
    let (owner, name) = repository
        .split_once('/')
        .ok_or_else(|| "GitHub repository must be OWNER/REPO".to_string())?;
    let valid = |part: &str| {
        !part.is_empty()
            && !part.contains("..")
            && part
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
    };
    if !valid(owner) || !valid(name) || repository.matches('/').count() != 1 {
        return Err(format!("invalid GitHub repository `{repository}`"));
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .build()
}

fn get_json(url: &str, token: Option<&str>) -> Result<Release, String> {
    let response = request(url, token)
        .call()
        .map_err(|error| format!("GitHub API request: {error}"))?;
    let mut text = String::new();
    response
        .into_reader()
        .take(2 * 1024 * 1024)
        .read_to_string(&mut text)
        .map_err(|error| format!("GitHub release body: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("GitHub release JSON: {error}"))
}

fn download(url: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let response = request(url, token)
        .call()
        .map_err(|error| format!("download release asset: {error}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_ASSET_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read release asset: {error}"))?;
    Ok(bytes)
}

fn request(url: &str, token: Option<&str>) -> ureq::Request {
    let request = agent()
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json");
    match token {
        Some(token) => request.set("Authorization", &format!("Bearer {token}")),
        None => request,
    }
}

fn verify_checksum(
    release: &Release,
    asset: &ReleaseAsset,
    bytes: &[u8],
    token: Option<&str>,
) -> Result<(), String> {
    if let Some(digest) = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
    {
        if digest.eq_ignore_ascii_case(&hex_digest(bytes)) {
            return Ok(());
        }
        return Err("release asset SHA-256 does not match the GitHub digest".to_string());
    }
    let checksum_name = format!("{}.sha256", asset.name);
    let Some(checksum_asset) = release
        .assets
        .iter()
        .find(|candidate| candidate.name == checksum_name)
    else {
        return Err(format!(
            "release has no digest and no `{checksum_name}` asset; refusing to run the download"
        ));
    };
    let text = String::from_utf8_lossy(&download(
        &checksum_asset.browser_download_url,
        token,
    )?)
    .to_string();
    let expected = text
        .split_whitespace()
        .next()
        .ok_or_else(|| "checksum asset is empty".to_string())?;
    if expected.eq_ignore_ascii_case(&hex_digest(bytes)) {
        Ok(())
    } else {
        Err("release asset SHA-256 does not match the checksum asset".to_string())
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn temporary_path() -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    std::env::temp_dir().join(format!(
        "ninocut-github-{}-{unique}.exe",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(digest: Option<&str>, assets: Vec<(&str, &str)>) -> Release {
        let mut assets: Vec<ReleaseAsset> = assets
            .into_iter()
            .map(|(name, url)| ReleaseAsset {
                name: name.to_string(),
                browser_download_url: url.to_string(),
                digest: None,
            })
            .collect();
        if let Some(value) = digest {
            if let Some(first) = assets.first_mut() {
                first.digest = Some(value.to_string());
            }
        }
        Release {
            tag_name: "v0.1.0".to_string(),
            assets,
        }
    }

    #[test]
    fn repository_validation_accepts_owner_and_name() {
        assert!(validate_repository("theMikudev/NinoCut").is_ok());
        assert!(validate_repository("a/b-c_d.e").is_ok());
    }

    #[test]
    fn repository_validation_rejects_malformed_values() {
        for value in [
            "",
            "NinoCut",
            "/NinoCut",
            "owner/",
            "owner/name/extra",
            "owner/na me",
            "owner/na..me",
        ] {
            assert!(validate_repository(value).is_err(), "{value} must fail");
        }
    }

    #[test]
    fn digest_is_lowercase_hex_sha256() {
        assert_eq!(
            hex_digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn embedded_digest_must_match_downloaded_bytes() {
        let bytes = b"payload";
        let matching = format!("sha256:{}", hex_digest(bytes));
        let matching_release =
            release(Some(&matching), vec![("ninocut.exe", "https://example.invalid")]);
        let asset = matching_release.assets[0].clone();
        assert!(verify_checksum(&matching_release, &asset, bytes, None).is_ok());

        let mismatch = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        let mismatching_release =
            release(Some(mismatch), vec![("ninocut.exe", "https://example.invalid")]);
        let asset = mismatching_release.assets[0].clone();
        assert!(verify_checksum(&mismatching_release, &asset, bytes, None).is_err());
    }

    #[test]
    fn missing_digest_and_checksum_asset_is_refused() {
        let release = release(None, vec![("ninocut.exe", "https://example.invalid")]);
        let asset = release.assets[0].clone();
        let error = verify_checksum(&release, &asset, b"payload", None).unwrap_err();
        assert!(error.contains("ninocut.exe.sha256"), "{error}");
    }

    #[test]
    fn auto_asset_selection_uses_the_platform_installer() {
        let release = Release {
            tag_name: "v2.3.4".to_string(),
            assets: vec![
                ReleaseAsset {
                    name: "install-matrix-report.json".to_string(),
                    browser_download_url: "https://example.invalid/report".to_string(),
                    digest: None,
                },
                ReleaseAsset {
                    name: "NinoCut-Setup.exe".to_string(),
                    browser_download_url: "https://example.invalid/setup".to_string(),
                    digest: None,
                },
                ReleaseAsset {
                    name: "NinoCut-2.3.4-linux-x86_64.tar.gz".to_string(),
                    browser_download_url: "https://example.invalid/linux".to_string(),
                    digest: None,
                },
            ],
        };
        let selected = select_asset(&release, "auto").unwrap();
        #[cfg(windows)]
        assert_eq!(selected.name, "NinoCut-Setup.exe");
        #[cfg(not(windows))]
        assert_eq!(selected.name, "NinoCut-2.3.4-linux-x86_64.tar.gz");
        assert!(select_asset(&release, "missing.exe").is_err());
        assert_eq!(select_asset(&release, "NinoCut-Setup.exe").unwrap().name, "NinoCut-Setup.exe");
    }

    #[test]
    fn temporary_installer_is_an_exe_in_the_temp_directory() {
        let path = temporary_path();
        assert_eq!(path.extension().and_then(|value| value.to_str()), Some("exe"));
        assert_eq!(path.parent(), Some(std::env::temp_dir().as_path()));
    }
}
