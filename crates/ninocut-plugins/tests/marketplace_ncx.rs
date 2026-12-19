//! Integration tests for native `.ncx` GitHub Release marketplace install,
//! update, suite asset selection, rollback, and unsafe asset rejection.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};

use ninocut_plugins::marketplace::{
    MarketplaceClient, MarketplaceConfig, MARKETPLACE_INDEX_SCHEMA,
};
use ninocut_plugins::{
    blake3_hex, sha256_hex, PluginRegistry, MAX_NCX_PACKAGE_BYTES, NCX_PACKAGE_SCHEMA,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone)]
struct NamedAsset {
    name: String,
    path: String,
    digest: Option<String>,
    size: Option<u64>,
}

#[derive(Clone)]
struct ReleaseSpec {
    tag: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<NamedAsset>,
}

#[derive(Clone, Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifests: BTreeMap<String, String>,
    releases: BTreeMap<String, Vec<ReleaseSpec>>,
    assets: BTreeMap<String, Vec<u8>>,
    declared_lengths: BTreeMap<String, u64>,
}

fn sha256_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!(
        "sha256:{}",
        digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    )
}

fn start_remote(state: RemoteState) -> (common::MockServer, Arc<Mutex<RemoteState>>) {
    let state = Arc::new(Mutex::new(state));
    let handler_state = Arc::clone(&state);
    let server = common::MockServer::start(move |target| {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let state = handler_state.lock().expect("remote state");
        let base = state.base.clone();
        if path == "/api/repos/theMikudev/NinoCut/contents/marketplace.json" {
            if query != "ref=main" || state.sha.is_empty() {
                return common::MockResponse::not_found();
            }
            let body = serde_json::json!({
                "type": "file",
                "sha": state.sha,
                "download_url": format!("{base}/downloads/marketplace.json")
            });
            return common::MockResponse::ok_json(body.to_string());
        }
        if path == "/downloads/marketplace.json" {
            return common::MockResponse::ok_json(state.index_json.clone());
        }
        if let Some(rest) = path.strip_prefix("/raw/") {
            if let Some(repo) = rest.strip_suffix("/HEAD/marketplace.json") {
                if let Some(manifest) = state.manifests.get(repo) {
                    return common::MockResponse::ok_json(manifest.clone());
                }
            }
            return common::MockResponse::not_found();
        }
        if let Some(rest) = path.strip_prefix("/api/repos/") {
            if let Some(repo) = rest.strip_suffix("/releases") {
                let page = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("page="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                let specs = state.releases.get(repo).cloned().unwrap_or_default();
                let start = (page.saturating_sub(1)) * 100;
                let end = (start + 100).min(specs.len());
                let mut items = Vec::new();
                if start < specs.len() {
                    for spec in &specs[start..end] {
                        let assets = spec
                            .assets
                            .iter()
                            .map(|asset| {
                                let size = asset.size.or_else(|| {
                                    state
                                        .assets
                                        .get(&asset.path)
                                        .map(|bytes| bytes.len() as u64)
                                });
                                serde_json::json!({
                                    "name": asset.name,
                                    "browser_download_url": format!("{base}/assets/{}", asset.path),
                                    "size": size,
                                    "digest": asset.digest
                                })
                            })
                            .collect::<Vec<_>>();
                        items.push(serde_json::json!({
                            "tag_name": spec.tag,
                            "draft": spec.draft,
                            "prerelease": spec.prerelease,
                            "assets": assets
                        }));
                    }
                }
                return common::MockResponse::ok_json(
                    serde_json::to_string(&items).expect("releases json"),
                );
            }
        }
        if let Some(asset) = path.strip_prefix("/assets/") {
            if let Some(bytes) = state.assets.get(asset) {
                let mut response = common::MockResponse::ok_bytes(bytes.clone());
                if let Some(length) = state.declared_lengths.get(asset) {
                    response.declared_content_length = Some(*length);
                }
                return response;
            }
        }
        common::MockResponse::not_found()
    });
    state.lock().expect("remote state").base = server.base_url();
    (server, state)
}

fn index_json(entries: &[(&str, &str, bool, bool)]) -> String {
    serde_json::json!({
        "schema": MARKETPLACE_INDEX_SCHEMA,
        "plugins": entries
            .iter()
            .map(|(name, repository, official, suite)| {
                let mut value = serde_json::json!({
                    "name": name,
                    "repository": repository,
                });
                if *official {
                    value["official"] = json!(true);
                }
                if *suite {
                    value["suite"] = json!(true);
                }
                value
            })
            .collect::<Vec<_>>()
    })
    .to_string()
}

fn config(server: &common::MockServer, cache: &std::path::Path) -> MarketplaceConfig {
    MarketplaceConfig::new(cache)
        .with_api_base(server.url("/api"))
        .with_raw_base(server.url("/raw"))
}

fn manifest_v3(id: &str, name: &str, skills: &[&str]) -> Value {
    json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": name,
        "type": "effect",
        "description": "NCX marketplace fixture",
        "author": "NinoCut tests",
        "license": "MIT",
        "skills": skills,
        "effect": {
            "name": name,
            "description": "Fixture effect",
            "params": [
                {
                    "name": "intensity",
                    "type": "float",
                    "default": 1.0,
                    "min": 0.0,
                    "max": 4.0
                }
            ]
        }
    })
}

fn manifest_v2(id: &str, name: &str) -> Value {
    json!({
        "schema": "ninocut.plugin/v2",
        "id": id,
        "name": name,
        "type": "effect",
        "description": "Legacy marketplace fixture",
        "author": "NinoCut tests",
        "license": "MIT",
        "effect": {
            "name": name,
            "description": "Fixture effect",
            "params": []
        }
    })
}

fn zip_bytes(entries: Vec<(String, Vec<u8>)>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        writer.start_file(name, options).expect("zip entry");
        writer.write_all(&data).expect("zip write");
    }
    writer.finish().expect("zip finish").into_inner()
}

fn wrapper_bytes(schema: &str, manifest: &Value, version: &str, declared_wasm: &[u8]) -> Vec<u8> {
    json!({
        "schema": schema,
        "version": version,
        "effect_version": version,
        "plugin": manifest,
        "effect_wasm": {
            "size": declared_wasm.len(),
            "blake3": blake3_hex(declared_wasm),
            "sha256": sha256_hex(declared_wasm)
        }
    })
    .to_string()
    .into_bytes()
}

struct PackageSpec<'a> {
    manifest: &'a Value,
    version: &'a str,
    wasm: &'a [u8],
    skill_text: Option<&'a str>,
    asset_text: Option<&'a str>,
}

fn package_bytes(spec: &PackageSpec<'_>) -> Vec<u8> {
    let mut entries = vec![
        (
            "manifest.json".to_string(),
            wrapper_bytes(NCX_PACKAGE_SCHEMA, spec.manifest, spec.version, spec.wasm),
        ),
        ("effect.wasm".to_string(), spec.wasm.to_vec()),
        ("README.md".to_string(), b"# NCX Marketplace\n".to_vec()),
    ];
    if let Some(skill) = spec.skill_text {
        entries.push(("SKILL.md".to_string(), skill.as_bytes().to_vec()));
    }
    if let Some(asset) = spec.asset_text {
        entries.push(("assets/presets/soft.json".to_string(), asset.as_bytes().to_vec()));
    }
    zip_bytes(entries)
}

fn ncx_package(manifest: &Value, version: &str, wasm: &[u8]) -> Vec<u8> {
    package_bytes(&PackageSpec {
        manifest,
        version,
        wasm,
        skill_text: if manifest["skills"]
            .as_array()
            .is_some_and(|skills| skills.iter().any(|skill| skill == "SKILL.md"))
        {
            Some("# NCX skill\n")
        } else {
            None
        },
        asset_text: Some("{\"intensity\":0.5}"),
    })
}

fn asset(name: &str, path: &str, bytes: &[u8]) -> NamedAsset {
    NamedAsset {
        name: name.to_string(),
        path: path.to_string(),
        digest: Some(sha256_digest(bytes)),
        size: Some(bytes.len() as u64),
    }
}

fn release(tag: &str, assets: Vec<NamedAsset>) -> ReleaseSpec {
    ReleaseSpec {
        tag: tag.to_string(),
        draft: false,
        prerelease: false,
        assets,
    }
}

fn valid_wasm() -> Vec<u8> {
    common::compile_wat(common::EFFECT_WAT)
}

fn wasm_variant(base: &[u8], marker: &[u8]) -> Vec<u8> {
    let mut bytes = base.to_vec();
    bytes.extend_from_slice(marker);
    bytes
}

#[test]
fn single_ncx_install_update_latest_and_asset_precedence() {
    let root = common::temp_root("ncx-single");
    let wasm = valid_wasm();
    let wasm_v2 = wasm_variant(&wasm, b"v2");
    let wasm_v3 = wasm_variant(&wasm, b"v3");
    let wasm_alt = wasm_variant(&wasm, b"alt");
    let manifest = manifest_v3("com.example.brightness", "Brightness", &["SKILL.md"]);
    let other_manifest = manifest_v2("com.example.other", "Other");
    let mut manifests = BTreeMap::new();
    manifests.insert(
        "acme/ninocut-brightness".to_string(),
        serde_json::to_string(&manifest).unwrap(),
    );
    manifests.insert(
        "acme/ninocut-legacy".to_string(),
        serde_json::to_string(&other_manifest).unwrap(),
    );

    let pkg_v1 = package_bytes(&PackageSpec {
        manifest: &manifest,
        version: "1.0.0",
        wasm: &wasm,
        skill_text: Some("# v1 skill\n"),
        asset_text: Some("{\"intensity\":0.1}"),
    });
    let pkg_v2 = ncx_package(&manifest, "1.1.0", &wasm_v2);
    let pkg_v3 = ncx_package(&manifest, "1.2.0", &wasm_v3);
    let pkg_alt = ncx_package(&manifest, "1.2.0", &wasm_alt);
    let legacy_wasm = wasm_variant(&wasm, b"legacy");
    let wasm_3 = wasm_variant(&wasm, b"wasm3");

    let state = RemoteState {
        sha: "44".repeat(20),
        index_json: index_json(&[
            (
                "brightness",
                "https://github.com/acme/ninocut-brightness",
                false,
                false,
            ),
            (
                "legacy",
                "https://github.com/acme/ninocut-legacy",
                false,
                false,
            ),
        ]),
        manifests,
        releases: BTreeMap::from([
            (
                "acme/ninocut-brightness".to_string(),
                vec![
                    release(
                        "v1.0.0",
                        vec![asset("plugin.ncx", "brightness-1.ncx", &pkg_v1)],
                    ),
                    release(
                        "v1.1.0",
                        vec![asset(
                            "com.example.brightness.ncx",
                            "brightness-2.ncx",
                            &pkg_v2,
                        )],
                    ),
                    // Both native names and legacy plugin.wasm: plugin.ncx wins.
                    release(
                        "v1.2.0",
                        vec![
                            asset("com.example.brightness.ncx", "brightness-alt.ncx", &pkg_alt),
                            asset("plugin.ncx", "brightness-3.ncx", &pkg_v3),
                            asset("plugin.wasm", "brightness-3.wasm", &wasm_3),
                        ],
                    ),
                ],
            ),
            (
                "acme/ninocut-legacy".to_string(),
                vec![release(
                    "v1.0.0",
                    vec![asset("plugin.wasm", "legacy.wasm", &legacy_wasm)],
                )],
            ),
        ]),
        assets: BTreeMap::from([
            ("brightness-1.ncx".to_string(), pkg_v1.clone()),
            ("brightness-2.ncx".to_string(), pkg_v2.clone()),
            ("brightness-3.ncx".to_string(), pkg_v3.clone()),
            ("brightness-3.wasm".to_string(), wasm_3),
            ("brightness-alt.ncx".to_string(), pkg_alt.clone()),
            ("legacy.wasm".to_string(), legacy_wasm.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let installed = client
        .install(&registry, "brightness", None)
        .expect("install latest .ncx");
    assert_eq!(installed.record.id, "com.example.brightness");
    assert_eq!(installed.record.version, "1.2.0");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.2.0"));
    assert_eq!(
        installed.record.repository.as_deref(),
        Some("https://github.com/acme/ninocut-brightness")
    );
    assert_eq!(installed.record.asset.as_deref(), Some("plugin.ncx"));
    assert_eq!(installed.record.checksum, blake3_hex(&wasm_v3));
    let package = installed.record.package.as_ref().expect("package provenance");
    assert_eq!(package.format, "ninocut.ncx/v1");
    assert_eq!(package.version, "1.2.0");
    assert_eq!(package.checksum, blake3_hex(&pkg_v3));
    assert_eq!(package.sha256, sha256_hex(&pkg_v3));
    assert_eq!(package.assets, vec!["assets/presets/soft.json".to_string()]);
    assert_eq!(
        installed.read_skills().expect("skills"),
        vec![("SKILL.md".to_string(), "# NCX skill\n".to_string())]
    );
    assert_eq!(
        installed.read_asset("assets/presets/soft.json").expect("asset"),
        b"{\"intensity\":0.5}".to_vec()
    );
    assert!(installed.path.join("README.md").is_file());
    assert_eq!(std::fs::read(installed.wasm_path()).expect("wasm"), wasm_v3);

    let duplicate = client
        .install(&registry, "brightness", None)
        .expect_err("already installed");
    assert_eq!(duplicate.code(), "plugin.marketplace.already_installed");

    registry
        .set_enabled("com.example.brightness", false)
        .expect("disable");
    let updated = client
        .update(&registry, "com.example.brightness", Some("v1.0.0"))
        .expect("update to v1.0.0");
    assert_eq!(updated.record.version, "1.0.0");
    assert_eq!(updated.record.asset.as_deref(), Some("plugin.ncx"));
    assert_eq!(updated.record.checksum, blake3_hex(&wasm));
    assert!(!updated.record.enabled);
    assert_eq!(
        updated.record.package.as_ref().expect("package").checksum,
        blake3_hex(&pkg_v1)
    );
    assert_eq!(
        updated.read_skills().expect("skills"),
        vec![("SKILL.md".to_string(), "# v1 skill\n".to_string())]
    );
    assert_eq!(
        updated.read_asset("assets/presets/soft.json").expect("asset"),
        b"{\"intensity\":0.1}".to_vec()
    );

    let latest = client
        .update(&registry, "com.example.brightness", None)
        .expect("update latest");
    assert_eq!(latest.record.version, "1.2.0");
    assert_eq!(latest.record.asset.as_deref(), Some("plugin.ncx"));
    assert_eq!(latest.record.checksum, blake3_hex(&wasm_v3));
    assert!(!latest.record.enabled);

    let updated = client
        .update(&registry, "com.example.brightness", Some("v1.1.0"))
        .expect("update to id.ncx release");
    assert_eq!(updated.record.version, "1.1.0");
    assert_eq!(
        updated.record.asset.as_deref(),
        Some("com.example.brightness.ncx")
    );
    assert_eq!(
        updated.record.package.as_ref().expect("package").version,
        "1.1.0"
    );

    let legacy = client
        .install(&registry, "legacy", None)
        .expect("legacy wasm install");
    assert_eq!(legacy.record.version, "1.0.0");
    assert_eq!(legacy.record.asset.as_deref(), Some("plugin.wasm"));
    assert!(legacy.record.package.is_none());
    assert_eq!(legacy.record.checksum, blake3_hex(&legacy_wasm));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn single_ncx_digest_size_and_package_failures_roll_back() {
    let root = common::temp_root("ncx-rollback");
    let wasm = valid_wasm();
    let wasm_v2 = wasm_variant(&wasm, b"v2");
    let manifest = manifest_v3("com.example.brightness", "Brightness", &[]);
    let pkg_v1 = ncx_package(&manifest, "1.0.0", &wasm);
    let pkg_v2 = ncx_package(&manifest, "1.1.0", &wasm_v2);
    let malformed = b"not a zip package".to_vec();
    let incompatible_schema = zip_bytes(vec![
        (
            "manifest.json".to_string(),
            wrapper_bytes("ninocut.plugin-package/v99", &manifest, "1.4.0", &wasm),
        ),
        ("effect.wasm".to_string(), wasm.clone()),
    ]);
    let version_mismatch = ncx_package(&manifest, "9.9.9", &wasm);
    let wrong_manifest = manifest_v3("com.example.other", "Other", &[]);
    let wrong_id = ncx_package(&wrong_manifest, "1.6.0", &wasm);
    let checksum_mismatch = zip_bytes(vec![
        (
            "manifest.json".to_string(),
            wrapper_bytes(NCX_PACKAGE_SCHEMA, &manifest, "1.7.0", &wasm),
        ),
        ("effect.wasm".to_string(), wasm_v2.clone()),
    ]);

    let state = RemoteState {
        sha: "55".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
            false,
            false,
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            serde_json::to_string(&manifest).unwrap(),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            vec![
                release(
                    "v1.0.0",
                    vec![asset("plugin.ncx", "pkg-1.ncx", &pkg_v1)],
                ),
                release(
                    "v1.1.0",
                    vec![NamedAsset {
                        name: "plugin.ncx".to_string(),
                        path: "pkg-2.ncx".to_string(),
                        digest: Some(format!("sha256:{}", "00".repeat(32))),
                        size: Some(pkg_v2.len() as u64),
                    }],
                ),
                release(
                    "v1.2.0",
                    vec![NamedAsset {
                        name: "plugin.ncx".to_string(),
                        path: "pkg-1.ncx".to_string(),
                        digest: Some(sha256_digest(&pkg_v1)),
                        size: Some(MAX_NCX_PACKAGE_BYTES + 1),
                    }],
                ),
                release(
                    "v1.3.0",
                    vec![asset("plugin.ncx", "malformed.ncx", &malformed)],
                ),
                release(
                    "v1.4.0",
                    vec![asset(
                        "plugin.ncx",
                        "incompatible-schema.ncx",
                        &incompatible_schema,
                    )],
                ),
                release(
                    "v1.5.0",
                    vec![asset("plugin.ncx", "version-mismatch.ncx", &version_mismatch)],
                ),
                release(
                    "v1.6.0",
                    vec![asset("plugin.ncx", "wrong-id.ncx", &wrong_id)],
                ),
                release(
                    "v1.7.0",
                    vec![asset("plugin.ncx", "wasm-checksum.ncx", &checksum_mismatch)],
                ),
                release(
                    "v1.8.0",
                    vec![asset("other.ncx", "pkg-1.ncx", &pkg_v1)],
                ),
            ],
        )]),
        assets: BTreeMap::from([
            ("pkg-1.ncx".to_string(), pkg_v1.clone()),
            ("pkg-2.ncx".to_string(), pkg_v2.clone()),
            ("malformed.ncx".to_string(), malformed),
            ("incompatible-schema.ncx".to_string(), incompatible_schema),
            ("version-mismatch.ncx".to_string(), version_mismatch),
            ("wrong-id.ncx".to_string(), wrong_id),
            ("wasm-checksum.ncx".to_string(), checksum_mismatch),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");
    client
        .install(&registry, "brightness", Some("v1.0.0"))
        .expect("install baseline");
    registry
        .set_enabled("com.example.brightness", false)
        .expect("disable baseline");

    let cases = [
        ("v1.1.0", "plugin.marketplace.checksum"),
        ("v1.2.0", "plugin.marketplace.resource_limit"),
        ("v1.3.0", "plugin.marketplace.invalid_package"),
        ("v1.4.0", "plugin.marketplace.incompatible_package"),
        ("v1.5.0", "plugin.marketplace.incompatible_package"),
        ("v1.6.0", "plugin.marketplace.invalid_package"),
        ("v1.7.0", "plugin.marketplace.checksum"),
        ("v1.8.0", "plugin.marketplace.not_found"),
    ];
    for (tag, expected_code) in cases {
        let error = client
            .update(&registry, "com.example.brightness", Some(tag))
            .expect_err("release must be rejected");
        assert_eq!(error.code(), expected_code, "tag {tag}: {error}");
        let current = registry.get("com.example.brightness").expect("still installed");
        assert_eq!(current.record.version, "1.0.0");
        assert_eq!(current.record.checksum, blake3_hex(&wasm));
        assert_eq!(current.record.asset.as_deref(), Some("plugin.ncx"));
        assert!(!current.record.enabled);
        assert_eq!(
            current.record.package.as_ref().expect("package").checksum,
            blake3_hex(&pkg_v1)
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

fn suite_manifest_json(glow_asset: &str) -> String {
    json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "NinoCut MainFX",
        "description": "Official effect suite",
        "author": "theMikudev",
        "license": "MIT",
        "plugins": [
            {
                "asset": "brightness.wasm",
                "path": "plugins/brightness",
                "manifest": manifest_v2("com.example.brightness", "Brightness")
            },
            {
                "asset": glow_asset,
                "path": "plugins/glow",
                "manifest": manifest_v3("com.example.glow", "Glow", &["SKILL.md"])
            }
        ]
    })
    .to_string()
}

#[test]
fn suite_selects_wasm_and_ncx_assets_and_updates_ncx_with_rollback() {
    let root = common::temp_root("ncx-suite");
    let wasm = valid_wasm();
    let wasm_v2 = wasm_variant(&wasm, b"v2");
    let glow_manifest = manifest_v3("com.example.glow", "Glow", &["SKILL.md"]);
    let glow_v1 = ncx_package(&glow_manifest, "1.0.0", &wasm);
    let glow_v2 = ncx_package(&glow_manifest, "1.1.0", &wasm_v2);
    let state = RemoteState {
        sha: "66".repeat(20),
        index_json: index_json(&[(
            "NinoCut-MainFX",
            "https://github.com/theMikudev/NinoCut-MainFX",
            true,
            true,
        )]),
        manifests: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            suite_manifest_json("glow.ncx"),
        )]),
        releases: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            vec![
                release(
                    "v1.0.0",
                    vec![
                        asset("brightness.wasm", "brightness-1.wasm", &wasm),
                        asset("glow.ncx", "glow-1.ncx", &glow_v1),
                    ],
                ),
                release(
                    "v1.1.0",
                    vec![
                        asset("brightness.wasm", "brightness-2.wasm", &wasm_v2),
                        asset("glow.ncx", "glow-2.ncx", &glow_v2),
                    ],
                ),
                release(
                    "v1.2.0",
                    vec![asset("brightness.wasm", "brightness-2.wasm", &wasm_v2)],
                ),
            ],
        )]),
        assets: BTreeMap::from([
            ("brightness-1.wasm".to_string(), wasm.clone()),
            ("brightness-2.wasm".to_string(), wasm_v2.clone()),
            ("glow-1.ncx".to_string(), glow_v1.clone()),
            ("glow-2.ncx".to_string(), glow_v2.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let brightness = client
        .install_with_plugin(
            &registry,
            "NinoCut-MainFX",
            Some("v1.1.0"),
            Some("com.example.brightness"),
        )
        .expect("install wasm suite plugin");
    assert_eq!(brightness.record.asset.as_deref(), Some("brightness.wasm"));
    assert!(brightness.record.package.is_none());
    assert_eq!(brightness.record.checksum, blake3_hex(&wasm_v2));

    let missing = client
        .install_with_plugin(
            &registry,
            "NinoCut-MainFX",
            Some("v1.2.0"),
            Some("com.example.glow"),
        )
        .expect_err("requested release has no glow.ncx");
    assert_eq!(missing.code(), "plugin.marketplace.not_found");
    assert!(missing.to_string().contains("glow.ncx"));
    assert!(missing.to_string().contains("v1.2.0"));

    let glow = client
        .install_with_plugin(
            &registry,
            "NinoCut-MainFX",
            Some("v1.1.0"),
            Some("com.example.glow"),
        )
        .expect("install ncx suite plugin");
    assert_eq!(glow.record.version, "1.1.0");
    assert_eq!(glow.record.asset.as_deref(), Some("glow.ncx"));
    assert_eq!(glow.record.checksum, blake3_hex(&wasm_v2));
    assert_eq!(
        glow.record.package.as_ref().expect("package").checksum,
        blake3_hex(&glow_v2)
    );
    assert_eq!(
        glow.record.repository.as_deref(),
        Some("https://github.com/theMikudev/NinoCut-MainFX")
    );
    assert_eq!(
        glow.read_skills().expect("skills"),
        vec![("SKILL.md".to_string(), "# NCX skill\n".to_string())]
    );
    assert_eq!(
        glow.read_asset("assets/presets/soft.json").expect("asset"),
        b"{\"intensity\":0.5}".to_vec()
    );

    registry
        .set_enabled("com.example.glow", false)
        .expect("disable glow");
    let updated = client
        .update(&registry, "com.example.glow", Some("v1.0.0"))
        .expect("update suite ncx to v1.0.0");
    assert_eq!(updated.record.version, "1.0.0");
    assert_eq!(updated.record.asset.as_deref(), Some("glow.ncx"));
    assert_eq!(
        updated.record.package.as_ref().expect("package").checksum,
        blake3_hex(&glow_v1)
    );
    assert!(!updated.record.enabled);

    // Latest skips v1.2.0 because it does not contain glow.ncx.
    let latest = client
        .update(&registry, "com.example.glow", None)
        .expect("update suite ncx latest containing asset");
    assert_eq!(latest.record.version, "1.1.0");
    assert_eq!(latest.record.tag.as_deref(), Some("v1.1.0"));
    assert_eq!(latest.record.asset.as_deref(), Some("glow.ncx"));
    assert!(!latest.record.enabled);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn unsafe_suite_ncx_asset_names_and_unlisted_single_assets_are_rejected() {
    for bad_asset in [
        "../escape.ncx",
        "dir/glow.ncx",
        "dir\\glow.ncx",
        "glow.txt",
        ".ncx",
        "glow..ncx",
        "glow.NCX",
    ] {
        let root = common::temp_root("ncx-unsafe-asset");
        let manifest = manifest_v3("com.example.glow", "Glow", &[]);
        let pkg = ncx_package(&manifest, "1.0.0", &valid_wasm());
        let state = RemoteState {
            sha: "77".repeat(20),
            index_json: index_json(&[(
                "NinoCut-MainFX",
                "https://github.com/theMikudev/NinoCut-MainFX",
                true,
                true,
            )]),
            manifests: BTreeMap::from([(
                "theMikudev/NinoCut-MainFX".to_string(),
                suite_manifest_json(bad_asset),
            )]),
            releases: BTreeMap::from([(
                "theMikudev/NinoCut-MainFX".to_string(),
                vec![release(
                    "v1.0.0",
                    vec![asset("glow.ncx", "glow.ncx", &pkg)],
                )],
            )]),
            assets: BTreeMap::from([("glow.ncx".to_string(), pkg)]),
            ..RemoteState::default()
        };
        let (server, _state) = start_remote(state);
        let client = MarketplaceClient::new(config(&server, &root.join("cache")));
        let registry = PluginRegistry::new(root.join("registry")).expect("registry");
        client.refresh().expect("refresh");
        let error = client
            .info("NinoCut-MainFX")
            .expect_err("unsafe suite asset must be rejected");
        assert_eq!(
            error.code(),
            "plugin.marketplace.manifest",
            "asset {bad_asset}"
        );
        assert!(
            error.to_string().contains("safe basename"),
            "asset {bad_asset}: {error}"
        );
        assert!(registry.list().expect("list").is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    // A single-effect release with only an unrecognized/unsafe .ncx name is
    // not installable.
    let root = common::temp_root("ncx-single-unsafe");
    let manifest = manifest_v3("com.example.glow", "Glow", &[]);
    let pkg = ncx_package(&manifest, "1.0.0", &valid_wasm());
    let state = RemoteState {
        sha: "78".repeat(20),
        index_json: index_json(&[(
            "glow",
            "https://github.com/acme/ninocut-glow",
            false,
            false,
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-glow".to_string(),
            serde_json::to_string(&manifest).unwrap(),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-glow".to_string(),
            vec![
                release(
                    "v1.0.0",
                    vec![
                        asset("../escape.ncx", "glow.ncx", &pkg),
                        asset("unrelated.ncx", "glow.ncx", &pkg),
                    ],
                ),
                release(
                    "v1.1.0",
                    vec![asset("plugin.ncx", "glow.ncx", &pkg)],
                ),
            ],
        )]),
        assets: BTreeMap::from([("glow.ncx".to_string(), pkg.clone())]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");
    let versions = client.versions("glow").expect("versions");
    let tags: Vec<&str> = versions
        .versions
        .iter()
        .map(|entry| entry.tag.as_str())
        .collect();
    assert_eq!(tags, vec!["v1.1.0"]);
    let missing = client
        .install(&registry, "glow", Some("v1.0.0"))
        .expect_err("unsafe single asset is not selectable");
    assert_eq!(missing.code(), "plugin.marketplace.not_found");
    assert!(registry.list().expect("list").is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn official_suite_dry_run_installs_and_updates_ncx_assets() {
    let root = common::temp_root("ncx-official");
    let wasm = valid_wasm();
    let wasm_v2 = wasm_variant(&wasm, b"v2");
    let glow_manifest = manifest_v3("com.example.glow", "Glow", &["SKILL.md"]);
    let glow_v1 = ncx_package(&glow_manifest, "1.0.0", &wasm);
    let glow_v2 = ncx_package(&glow_manifest, "1.1.0", &wasm_v2);
    let state = RemoteState {
        sha: "88".repeat(20),
        index_json: index_json(&[(
            "NinoCut-MainFX",
            "https://github.com/theMikudev/NinoCut-MainFX",
            true,
            true,
        )]),
        manifests: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            suite_manifest_json("glow.ncx"),
        )]),
        releases: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            vec![
                release(
                    "v1.0.0",
                    vec![
                        asset("brightness.wasm", "brightness-1.wasm", &wasm),
                        asset("glow.ncx", "glow-1.ncx", &glow_v1),
                    ],
                ),
                release(
                    "v1.1.0",
                    vec![
                        asset("brightness.wasm", "brightness-2.wasm", &wasm_v2),
                        asset("glow.ncx", "glow-2.ncx", &glow_v2),
                    ],
                ),
            ],
        )]),
        assets: BTreeMap::from([
            ("brightness-1.wasm".to_string(), wasm.clone()),
            ("brightness-2.wasm".to_string(), wasm_v2.clone()),
            ("glow-1.ncx".to_string(), glow_v1.clone()),
            ("glow-2.ncx".to_string(), glow_v2.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    let plan = client
        .official_suite_plan(Some("v1.0.0"))
        .expect("official plan");
    assert_eq!(plan.available_plugins, 2);
    assert_eq!(plan.missing_plugins, 0);
    assert_eq!(
        plan.plugins
            .iter()
            .find(|plugin| plugin.id == "com.example.glow")
            .expect("glow plan")
            .asset,
        "glow.ncx"
    );
    assert_eq!(plan.total_bytes, (wasm.len() + glow_v1.len()) as u64);

    let dry_run = client
        .install_official_suite(&registry, Some("v1.0.0"), true)
        .expect("official dry run");
    assert!(dry_run.dry_run);
    assert_eq!(dry_run.counts.planned, 2);
    assert_eq!(dry_run.downloaded_bytes, 0);
    assert!(registry.list().expect("list").is_empty());

    let installed = client
        .install_official_suite(&registry, Some("v1.0.0"), false)
        .expect("official install");
    assert_eq!(installed.counts.installed, 2);
    assert_eq!(installed.counts.failed, 0);
    let glow = registry.get("com.example.glow").expect("glow installed");
    assert_eq!(glow.record.asset.as_deref(), Some("glow.ncx"));
    assert_eq!(
        glow.record.package.as_ref().expect("package").checksum,
        blake3_hex(&glow_v1)
    );
    let brightness = registry.get("com.example.brightness").expect("brightness");
    assert_eq!(brightness.record.asset.as_deref(), Some("brightness.wasm"));
    assert!(brightness.record.package.is_none());

    let skipped = client
        .install_official_suite(&registry, Some("v1.0.0"), false)
        .expect("official skip");
    assert_eq!(skipped.counts.skipped, 2);
    assert_eq!(skipped.downloaded_bytes, 0);

    registry
        .set_enabled("com.example.glow", false)
        .expect("disable glow");
    let updated = client
        .install_official_suite(&registry, Some("v1.1.0"), false)
        .expect("official update");
    assert_eq!(updated.counts.updated, 2);
    let glow = registry.get("com.example.glow").expect("glow updated");
    assert_eq!(glow.record.version, "1.1.0");
    assert_eq!(glow.record.asset.as_deref(), Some("glow.ncx"));
    assert_eq!(
        glow.record.package.as_ref().expect("package").checksum,
        blake3_hex(&glow_v2)
    );
    assert!(!glow.record.enabled);
    let _ = std::fs::remove_dir_all(root);
}
