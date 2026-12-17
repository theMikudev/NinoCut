//! Integration tests for multi-effect plugin suites using a loopback HTTP
//! server.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ninocut_plugins::marketplace::{
    MarketplaceClient, MarketplaceConfig, MarketplaceError, MARKETPLACE_INDEX_SCHEMA,
};
use ninocut_plugins::registry::MAX_PLUGIN_WASM_BYTES;
use ninocut_plugins::PluginRegistry;
use sha2::{Digest, Sha256};

#[derive(Clone)]
struct NamedWasm {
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
    assets: Vec<NamedWasm>,
}

#[derive(Clone, Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifests: BTreeMap<String, String>,
    releases: BTreeMap<String, Vec<ReleaseSpec>>,
    assets: BTreeMap<String, Vec<u8>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn start_remote(mut state: RemoteState) -> (common::MockServer, Arc<Mutex<RemoteState>>) {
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
                return common::MockResponse::ok_bytes(bytes.clone());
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
                    value["official"] = serde_json::json!(true);
                }
                if *suite {
                    value["suite"] = serde_json::json!(true);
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

fn manifest_value(id: &str, name: &str, effect: &str, param: Option<&str>) -> serde_json::Value {
    let params = match param {
        Some(name) => serde_json::json!([
            { "name": name, "type": "float", "default": 0.0, "min": -1.0, "max": 1.0, "description": "value" }
        ]),
        None => serde_json::json!([]),
    };
    serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": id,
        "name": name,
        "type": "effect",
        "description": "Fixture effect",
        "author": "NinoCut tests",
        "license": "MIT",
        "effect": {
            "name": effect,
            "description": "Fixture effect",
            "params": params
        }
    })
}

fn suite_value() -> serde_json::Value {
    serde_json::json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "NinoCut MainFX",
        "description": "Official effect suite",
        "author": "theMikudev",
        "license": "MIT",
        "plugins": [
            {
                "asset": "brightness.wasm",
                "manifest": manifest_value("com.example.brightness", "Brightness", "Brightness", Some("brightness"))
            },
            {
                "manifest": manifest_value("com.example.contrast", "Contrast", "Contrast", Some("contrast"))
            },
            {
                "asset": "glow.wasm",
                "manifest": manifest_value("com.example.glow", "Glow", "Glow", None)
            }
        ]
    })
}

fn suite_manifest() -> String {
    serde_json::to_string_pretty(&suite_value()).expect("suite manifest JSON")
}

fn single_manifest() -> String {
    serde_json::to_string_pretty(&manifest_value(
        "com.example.single",
        "Single",
        "Single",
        Some("amount"),
    ))
    .expect("single manifest JSON")
}

fn asset(name: &str, path: &str, bytes: &[u8]) -> NamedWasm {
    NamedWasm {
        name: name.to_string(),
        path: path.to_string(),
        digest: Some(digest(bytes)),
        size: None,
    }
}

#[test]
fn rejects_invalid_suites_and_unindexed_suite_topics() {
    let root = common::temp_root("suite-validation");
    let valid_suite = suite_manifest();
    let state = RemoteState {
        sha: "11".repeat(20),
        index_json: index_json(&[
            (
                "NinoCut-MainFX",
                "https://github.com/theMikudev/NinoCut-MainFX",
                true,
                true,
            ),
            (
                "single",
                "https://github.com/acme/ninocut-single",
                false,
                false,
            ),
            (
                "suite-unindexed",
                "https://github.com/acme/suite-unindexed",
                false,
                false,
            ),
            (
                "suite-mismatch",
                "https://github.com/acme/suite-mismatch",
                false,
                true,
            ),
        ]),
        manifests: BTreeMap::from([
            (
                "theMikudev/NinoCut-MainFX".to_string(),
                valid_suite.clone(),
            ),
            ("acme/ninocut-single".to_string(), single_manifest()),
            ("acme/suite-unindexed".to_string(), valid_suite.clone()),
            ("acme/suite-mismatch".to_string(), single_manifest()),
        ]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let error = client.info("acme/suite-unindexed").expect_err("topic check");
    assert_eq!(error.code(), "plugin.marketplace.suite_not_indexed");
    assert!(matches!(error, MarketplaceError::SuiteNotIndexed { .. }));
    assert!(error.to_string().contains("NinoCut-suite"));
    assert!(error.to_string().contains("NinoCut-marketplace"));

    let error = client
        .install_with_plugin(
            &registry,
            "acme/suite-unindexed",
            None,
            Some("com.example.brightness"),
        )
        .expect_err("unindexed suite install");
    assert_eq!(error.code(), "plugin.marketplace.suite_not_indexed");

    let error = client
        .info("acme/suite-mismatch")
        .expect_err("suite topic on single manifest");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    assert!(error.to_string().contains("plugin suite"));
    let error = client
        .versions("acme/suite-mismatch")
        .expect_err("suite versions mismatch");
    assert_eq!(error.code(), "plugin.marketplace.invalid");

    let error = client
        .install_with_plugin(&registry, "acme/ninocut-single", None, Some("x"))
        .expect_err("single rejects plugin selector");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    assert!(error.to_string().contains("--plugin"));
    assert!(error.to_string().contains("single-effect"));

    let error = client
        .install(&registry, "NinoCut-MainFX", None)
        .expect_err("suite requires --plugin");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    let message = error.to_string();
    assert!(message.contains("--plugin"));
    assert!(message.contains("com.example.brightness"));
    assert!(message.contains("com.example.contrast"));
    assert!(message.contains("com.example.glow"));

    let error = client
        .install_with_plugin(&registry, "NinoCut-MainFX", None, Some("missing.effect"))
        .expect_err("unknown suite plugin");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    assert!(error.to_string().contains("com.example.brightness"));

    let mut invalid_cases: Vec<(&str, serde_json::Value)> = Vec::new();
    let mut duplicate_id = suite_value();
    duplicate_id["plugins"][1]["manifest"]["id"] =
        serde_json::json!("com.example.brightness");
    invalid_cases.push(("duplicate plugin id", duplicate_id));
    let mut duplicate_asset = suite_value();
    duplicate_asset["plugins"][1]["asset"] = serde_json::json!("BRIGHTNESS.wasm");
    invalid_cases.push(("duplicate asset", duplicate_asset));
    let mut traversal_asset = suite_value();
    traversal_asset["plugins"][0]["asset"] = serde_json::json!("../escape.wasm");
    invalid_cases.push(("path traversal asset", traversal_asset));
    let mut directory_asset = suite_value();
    directory_asset["plugins"][0]["asset"] = serde_json::json!("plugins/effect.wasm");
    invalid_cases.push(("path separator asset", directory_asset));
    let mut empty_plugins = suite_value();
    empty_plugins["plugins"] = serde_json::json!([]);
    invalid_cases.push(("empty plugins", empty_plugins));
    let mut non_effect_nested = suite_value();
    non_effect_nested["plugins"][0]["manifest"]["type"] = serde_json::json!("renderer");
    invalid_cases.push(("non-effect nested manifest", non_effect_nested));
    let mut unsafe_default = suite_value();
    unsafe_default["plugins"][1]["manifest"]["id"] = serde_json::json!("com.example:contrast");
    invalid_cases.push(("unsafe default asset", unsafe_default));
    let mut unknown_schema = suite_value();
    unknown_schema["schema"] = serde_json::json!("ninocut.plugin-suite/v9");
    invalid_cases.push(("unknown schema", unknown_schema));

    for (label, value) in invalid_cases {
        state.lock().unwrap().manifests.insert(
            "theMikudev/NinoCut-MainFX".to_string(),
            serde_json::to_string(&value).expect("invalid suite JSON"),
        );
        let error = client
            .info("NinoCut-MainFX")
            .expect_err(&format!("suite should reject {label}"));
        assert_eq!(
            error.code(),
            "plugin.marketplace.manifest",
            "unexpected error for {label}: {error}"
        );
    }
    assert!(registry.list().expect("registry list").is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn info_versions_and_official_suite_flags() {
    let root = common::temp_root("suite-info");
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let mut wasm_v2 = wasm.clone();
    wasm_v2.extend_from_slice(b"v2");
    let state = RemoteState {
        sha: "22".repeat(20),
        index_json: index_json(&[
            (
                "NinoCut-MainFX",
                "https://github.com/theMikudev/NinoCut-MainFX",
                true,
                true,
            ),
            (
                "single",
                "https://github.com/acme/ninocut-single",
                false,
                false,
            ),
        ]),
        manifests: BTreeMap::from([
            (
                "theMikudev/NinoCut-MainFX".to_string(),
                suite_manifest(),
            ),
            ("acme/ninocut-single".to_string(), single_manifest()),
        ]),
        releases: BTreeMap::from([
            (
                "theMikudev/NinoCut-MainFX".to_string(),
                vec![
                    ReleaseSpec {
                        tag: "v1.0.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![
                            asset("brightness.wasm", "b1.wasm", &wasm),
                            asset("com.example.contrast.wasm", "c1.wasm", &wasm),
                            asset("glow.wasm", "g1.wasm", &wasm),
                        ],
                    },
                    ReleaseSpec {
                        tag: "v1.1.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![asset("brightness.wasm", "b2.wasm", &wasm_v2)],
                    },
                    ReleaseSpec {
                        tag: "v2.0.0-beta.1".to_string(),
                        draft: false,
                        prerelease: true,
                        assets: vec![asset("brightness.wasm", "b2.wasm", &wasm_v2)],
                    },
                    ReleaseSpec {
                        tag: "v1.2.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![asset("other.wasm", "b1.wasm", &wasm)],
                    },
                    ReleaseSpec {
                        tag: "v3.0.0".to_string(),
                        draft: true,
                        prerelease: false,
                        assets: vec![asset("brightness.wasm", "b2.wasm", &wasm_v2)],
                    },
                    ReleaseSpec {
                        tag: "1.5.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![asset("brightness.wasm", "b1.wasm", &wasm)],
                    },
                ],
            ),
            (
                "acme/ninocut-single".to_string(),
                vec![ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![asset("plugin.wasm", "b1.wasm", &wasm)],
                }],
            ),
        ]),
        assets: BTreeMap::from([
            ("b1.wasm".to_string(), wasm.clone()),
            ("b2.wasm".to_string(), wasm_v2.clone()),
            ("c1.wasm".to_string(), wasm.clone()),
            ("g1.wasm".to_string(), wasm.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    client.refresh().expect("refresh");

    let info = client.info("NinoCut-MainFX").expect("suite info");
    assert_eq!(info.kind, "suite");
    assert!(info.official);
    assert!(info.suite);
    assert_eq!(info.repository, "https://github.com/theMikudev/NinoCut-MainFX");
    assert!(info.manifest.is_none());
    let metadata = info.suite_metadata.as_ref().expect("suite metadata");
    assert_eq!(metadata.name, "NinoCut MainFX");
    assert_eq!(metadata.description, "Official effect suite");
    assert_eq!(metadata.plugins.len(), 3);
    assert_eq!(metadata.plugins[0].id, "com.example.brightness");
    assert_eq!(metadata.plugins[0].name, "Brightness");
    assert_eq!(metadata.plugins[0].effect, "Brightness");
    assert_eq!(metadata.plugins[0].asset, "brightness.wasm");
    assert_eq!(metadata.plugins[0].params[0].name, "brightness");
    assert_eq!(metadata.plugins[1].asset, "com.example.contrast.wasm");
    assert_eq!(metadata.plugins[2].asset, "glow.wasm");
    let info_json = serde_json::to_value(&info).expect("info JSON");
    assert!(info_json.get("manifest").is_none());
    assert_eq!(info_json["suite_metadata"]["name"], "NinoCut MainFX");

    let single = client.info("single").expect("single info");
    assert_eq!(single.kind, "effect");
    assert!(!single.official);
    assert!(!single.suite);
    assert!(single.manifest.is_some());
    assert!(single.suite_metadata.is_none());
    let single_json = serde_json::to_value(&single).expect("single info JSON");
    assert!(single_json.get("suite_metadata").is_none());
    assert_eq!(single_json["manifest"]["id"], "com.example.single");

    let entries = client.search_local("NinoCut-MainFX").expect("search");
    assert_eq!(entries.len(), 1);
    assert!(entries[0].official);
    assert!(entries[0].suite);
    let entries = client.search_local("single").expect("search single");
    assert!(!entries[0].official);
    assert!(!entries[0].suite);

    let versions = client
        .versions("NinoCut-MainFX")
        .expect("suite versions");
    assert_eq!(versions.kind, "suite");
    assert!(versions.official);
    assert!(versions.suite);
    let tags: Vec<&str> = versions
        .versions
        .iter()
        .map(|release| release.tag.as_str())
        .collect();
    assert_eq!(tags, vec!["v2.0.0-beta.1", "v1.1.0", "v1.0.0"]);
    assert!(versions.versions[0].prerelease);
    assert!(!versions.versions[0].latest);
    assert!(versions.versions[1].latest);
    assert_eq!(versions.versions[2].assets.len(), 3);
    assert_eq!(versions.versions[2].assets[0].name, "brightness.wasm");
    assert_eq!(
        versions.versions[2].assets[1].name,
        "com.example.contrast.wasm"
    );
    assert_eq!(versions.versions[2].assets[2].name, "glow.wasm");
    assert_eq!(versions.versions[2].size, None);

    let single_versions = client.versions("single").expect("single versions");
    assert_eq!(single_versions.kind, "effect");
    assert_eq!(single_versions.versions.len(), 1);
    assert_eq!(single_versions.versions[0].tag, "v1.0.0");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn installs_and_updates_suite_plugins_with_asset_checks_and_rollback() {
    let root = common::temp_root("suite-install");
    let wasm_v1 = common::compile_wat(common::EFFECT_WAT);
    let mut wasm_v2 = wasm_v1.clone();
    wasm_v2.extend_from_slice(b"v2");
    let mut wasm_c101 = wasm_v1.clone();
    wasm_c101.extend_from_slice(b"c101");
    let bad_digest = format!("sha256:{}", "00".repeat(32));
    let bad_wasm = b"not wasm".to_vec();
    let state = RemoteState {
        sha: "33".repeat(20),
        index_json: index_json(&[(
            "NinoCut-MainFX",
            "https://github.com/theMikudev/NinoCut-MainFX",
            true,
            true,
        )]),
        manifests: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            suite_manifest(),
        )]),
        releases: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![
                        asset("brightness.wasm", "b1.wasm", &wasm_v1),
                        asset("com.example.contrast.wasm", "c1.wasm", &wasm_v1),
                    ],
                },
                ReleaseSpec {
                    tag: "v1.0.1".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![asset(
                        "com.example.contrast.wasm",
                        "c101.wasm",
                        &wasm_c101,
                    )],
                },
                ReleaseSpec {
                    tag: "v1.1.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![asset("brightness.wasm", "b2.wasm", &wasm_v2)],
                },
                ReleaseSpec {
                    tag: "v0.8.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![NamedWasm {
                        name: "brightness.wasm".to_string(),
                        path: "b1.wasm".to_string(),
                        digest: Some(bad_digest),
                        size: None,
                    }],
                },
                ReleaseSpec {
                    tag: "v0.9.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![NamedWasm {
                        name: "brightness.wasm".to_string(),
                        path: "bad.wasm".to_string(),
                        digest: Some(digest(&bad_wasm)),
                        size: None,
                    }],
                },
                ReleaseSpec {
                    tag: "v0.7.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![NamedWasm {
                        name: "brightness.wasm".to_string(),
                        path: "b1.wasm".to_string(),
                        digest: None,
                        size: Some(MAX_PLUGIN_WASM_BYTES + 1),
                    }],
                },
                ReleaseSpec {
                    tag: "v0.6.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![NamedWasm {
                        name: "glow.wasm".to_string(),
                        path: "b1.wasm".to_string(),
                        digest: Some(format!("sha256:{}", "ff".repeat(32))),
                        size: None,
                    }],
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("b1.wasm".to_string(), wasm_v1.clone()),
            ("b2.wasm".to_string(), wasm_v2.clone()),
            ("c1.wasm".to_string(), wasm_v1.clone()),
            ("c101.wasm".to_string(), wasm_c101.clone()),
            ("bad.wasm".to_string(), bad_wasm),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let installed = client
        .install_with_plugin(&registry, "NinoCut-MainFX", None, Some("com.example.brightness"))
        .expect("install brightness latest");
    assert_eq!(installed.record.id, "com.example.brightness");
    assert_eq!(installed.record.version, "1.1.0");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.1.0"));
    assert_eq!(
        installed.record.repository.as_deref(),
        Some("https://github.com/theMikudev/NinoCut-MainFX")
    );
    assert_eq!(installed.record.asset.as_deref(), Some("brightness.wasm"));
    assert_eq!(installed.record.checksum, blake3_hex(&wasm_v2));
    assert!(installed.record.enabled);
    let record_json: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            registry
                .root()
                .join("plugins")
                .join("com.example.brightness")
                .join("installed.json"),
        )
        .expect("installed record"),
    )
    .expect("record JSON");
    assert_eq!(record_json["asset"], "brightness.wasm");

    let duplicate = client
        .install_with_plugin(&registry, "NinoCut-MainFX", None, Some("com.example.brightness"))
        .expect_err("duplicate suite plugin");
    assert_eq!(duplicate.code(), "plugin.marketplace.already_installed");

    let missing_asset = client
        .install_with_plugin(&registry, "NinoCut-MainFX", None, Some("com.example.contrast"))
        .expect_err("latest release lacks contrast asset");
    assert_eq!(missing_asset.code(), "plugin.marketplace.not_found");
    assert!(missing_asset.to_string().contains("com.example.contrast.wasm"));
    assert!(missing_asset.to_string().contains("v1.1.0"));
    assert_eq!(registry.list().expect("list").len(), 1);

    let contrast = client
        .install_with_plugin(
            &registry,
            "NinoCut-MainFX",
            Some("v1.0.0"),
            Some("com.example.contrast"),
        )
        .expect("install contrast specific");
    assert_eq!(contrast.record.version, "1.0.0");
    assert_eq!(
        contrast.record.asset.as_deref(),
        Some("com.example.contrast.wasm")
    );
    assert_eq!(contrast.record.checksum, blake3_hex(&wasm_v1));

    let bad_install = client
        .install_with_plugin(
            &registry,
            "NinoCut-MainFX",
            Some("v0.6.0"),
            Some("com.example.glow"),
        )
        .expect_err("install checksum error");
    assert_eq!(bad_install.code(), "plugin.marketplace.checksum");
    assert!(registry.get("com.example.glow").is_err());

    registry
        .set_enabled("com.example.brightness", false)
        .expect("disable brightness");
    let updated = client
        .update(&registry, "com.example.brightness", Some("v1.0.0"))
        .expect("update brightness to v1.0.0");
    assert_eq!(updated.record.version, "1.0.0");
    assert_eq!(updated.record.tag.as_deref(), Some("v1.0.0"));
    assert_eq!(updated.record.asset.as_deref(), Some("brightness.wasm"));
    assert_eq!(updated.record.checksum, blake3_hex(&wasm_v1));
    assert!(!updated.record.enabled);

    let error = client
        .update(&registry, "com.example.brightness", Some("v0.8.0"))
        .expect_err("update bad digest");
    assert_eq!(error.code(), "plugin.marketplace.checksum");
    let current = registry.get("com.example.brightness").expect("still installed");
    assert_eq!(current.record.version, "1.0.0");
    assert_eq!(current.record.checksum, blake3_hex(&wasm_v1));
    assert!(!current.record.enabled);

    let error = client
        .update(&registry, "com.example.brightness", Some("v0.9.0"))
        .expect_err("update bad wasm");
    assert_eq!(error.code(), "plugin.marketplace.invalid_wasm");
    assert_eq!(
        registry.get("com.example.brightness").unwrap().record.version,
        "1.0.0"
    );

    let error = client
        .update(&registry, "com.example.brightness", Some("v0.7.0"))
        .expect_err("update oversize asset");
    assert_eq!(error.code(), "plugin.marketplace.resource_limit");

    registry
        .set_enabled("com.example.brightness", true)
        .expect("enable brightness");
    let updated = client
        .update(&registry, "com.example.brightness", None)
        .expect("update brightness latest");
    assert_eq!(updated.record.version, "1.1.0");
    assert_eq!(updated.record.asset.as_deref(), Some("brightness.wasm"));
    assert!(updated.record.enabled);

    registry
        .set_enabled("com.example.contrast", false)
        .expect("disable contrast");
    let updated = client
        .update(&registry, "com.example.contrast", None)
        .expect("update contrast latest containing asset");
    assert_eq!(updated.record.version, "1.0.1");
    assert_eq!(updated.record.tag.as_deref(), Some("v1.0.1"));
    assert_eq!(
        updated.record.asset.as_deref(),
        Some("com.example.contrast.wasm")
    );
    assert_eq!(updated.record.checksum, blake3_hex(&wasm_c101));
    assert!(!updated.record.enabled);

    let error = client
        .update(&registry, "com.example.contrast", Some("v1.1.0"))
        .expect_err("requested suite release lacks asset");
    assert_eq!(error.code(), "plugin.marketplace.not_found");
    assert!(error.to_string().contains("com.example.contrast.wasm"));
    let current = registry.get("com.example.contrast").expect("still installed");
    assert_eq!(current.record.version, "1.0.1");
    assert!(!current.record.enabled);
    let _ = std::fs::remove_dir_all(root);
}
