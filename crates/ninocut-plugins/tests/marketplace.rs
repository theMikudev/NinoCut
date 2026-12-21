//! Integration tests for the GitHub marketplace client using a loopback HTTP
//! server.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ninocut_plugins::marketplace::{
    MarketplaceClient, MarketplaceConfig, MarketplaceError, MARKETPLACE_INDEX_SCHEMA,
};
use ninocut_plugins::registry::MAX_PLUGIN_WASM_BYTES;
use ninocut_plugins::{PluginRegistry, MAX_PLUGIN_WASM_BYTES as PLUGIN_WASM_LIMIT};
use sha2::{Digest, Sha256};

#[derive(Clone, Default)]
struct WasmSpec {
    path: String,
    digest: Option<String>,
    size: Option<u64>,
}

#[derive(Clone)]
struct ReleaseSpec {
    tag: String,
    draft: bool,
    prerelease: bool,
    wasm: Option<WasmSpec>,
    extra_asset: bool,
}

#[derive(Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifests: BTreeMap<String, String>,
    releases: BTreeMap<String, Vec<ReleaseSpec>>,
    assets: BTreeMap<String, Vec<u8>>,
    declared_lengths: BTreeMap<String, u64>,
    downloads: usize,
    release_padding_bytes: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn start_remote(mut state: RemoteState) -> (common::MockServer, Arc<Mutex<RemoteState>>) {
    let state = Arc::new(Mutex::new(state));
    let handler_state = Arc::clone(&state);
    let server = common::MockServer::start(move |target| {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut state = handler_state.lock().expect("remote state");
        let base = state.base.clone();
        if path == "/api/repos/theMikudev/NinoCut/contents/marketplace.json" {
            if query != "ref=main" {
                return common::MockResponse::not_found();
            }
            if state.sha.is_empty() {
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
            state.downloads += 1;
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
                        let mut assets = Vec::new();
                        if let Some(wasm) = &spec.wasm {
                            let size = wasm
                                .size
                                .or_else(|| state.assets.get(&wasm.path).map(|bytes| bytes.len() as u64));
                            assets.push(serde_json::json!({
                                "name": "plugin.wasm",
                                "browser_download_url": format!("{base}/assets/{}", wasm.path),
                                "size": size,
                                "digest": wasm.digest
                            }));
                        }
                        if spec.extra_asset {
                            assets.push(serde_json::json!({
                                "name": "notes.txt",
                                "browser_download_url": format!("{base}/assets/notes.txt"),
                                "size": 0
                            }));
                        }
                        items.push(serde_json::json!({
                            "tag_name": spec.tag,
                            "draft": spec.draft,
                            "prerelease": spec.prerelease,
                            "assets": assets
                        }));
                    }
                }
                if state.release_padding_bytes > 0 {
                    if let Some(first) = items.first_mut() {
                        if let Some(object) = first.as_object_mut() {
                            object.insert(
                                "body".to_string(),
                                serde_json::Value::String("x".repeat(state.release_padding_bytes)),
                            );
                        }
                    }
                }
                return common::MockResponse::ok_json(serde_json::to_string(&items).expect("json"));
            }
        }
        if let Some(asset_name) = path.strip_prefix("/assets/") {
            if let Some(bytes) = state.assets.get(asset_name) {
                let mut response = common::MockResponse::ok_bytes(bytes.clone());
                if let Some(length) = state.declared_lengths.get(asset_name) {
                    response.declared_content_length = Some(*length);
                }
                return response;
            }
        }
        if let Some(path_name) = path.strip_prefix("/files/") {
            if let Some(bytes) = state.assets.get(path_name) {
                return common::MockResponse::ok_bytes(bytes.clone());
            }
        }
        common::MockResponse::not_found()
    });
    state.lock().expect("remote state").base = server.base_url();
    (server, state)
}

fn index_json(entries: &[(&str, &str)]) -> String {
    serde_json::json!({
        "schema": MARKETPLACE_INDEX_SCHEMA,
        "plugins": entries.iter().map(|(name, repository)| serde_json::json!({
            "name": name,
            "repository": repository
        })).collect::<Vec<_>>()
    })
    .to_string()
}

fn config(server: &common::MockServer, cache: &std::path::Path) -> MarketplaceConfig {
    MarketplaceConfig::new(cache)
        .with_api_base(server.url("/api"))
        .with_raw_base(server.url("/raw"))
}

fn manifest_json(id: &str, name: &str) -> String {
    serde_json::to_string_pretty(&common::effect_manifest(
        id,
        vec![common::float_param("brightness", 0.0, Some(-1.0), Some(1.0))],
    ))
    .expect("manifest json")
    .replace("Test Effect", name)
}

fn valid_wasm() -> Vec<u8> {
    common::compile_wat(common::EFFECT_WAT)
}

#[test]
fn refreshes_unchanged_and_changed_indexes_and_searches_offline() {
    let root = common::temp_root("marketplace-refresh");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[
            ("zebra", "https://github.com/acme/ninocut-zebra"),
            ("alpha", "https://github.com/acme/ninocut-alpha"),
        ]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache));

    let first = client.refresh().expect("first refresh");
    assert!(first.changed);
    assert!(!first.unchanged);
    assert_eq!(first.plugins, 2);
    assert_eq!(first.sha, "aa".repeat(20));
    assert_eq!(first.repository, "theMikudev/NinoCut");
    assert_eq!(first.reference, "main");
    assert_eq!(state.lock().unwrap().downloads, 1);
    assert!(cache.join("marketplace.json").is_file());
    assert!(cache.join("meta.json").is_file());
    let cached = client.cached_index().expect("cached index");
    assert_eq!(cached.plugins[0].name, "alpha");
    assert_eq!(cached.plugins[1].name, "zebra");
    assert_eq!(
        cached.plugins[1].repository,
        "https://github.com/acme/ninocut-zebra"
    );

    let second = client.refresh().expect("unchanged refresh");
    assert!(!second.changed);
    assert!(second.unchanged);
    assert_eq!(state.lock().unwrap().downloads, 1);
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.contains("/downloads/marketplace.json"))
            .count(),
        1
    );

    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/ninocut-alpha"),
        ("beta", "https://github.com/acme/ninocut-beta"),
    ]);
    let changed = client.refresh().expect("changed refresh");
    assert!(changed.changed);
    assert!(!changed.unchanged);
    assert_eq!(changed.plugins, 2);
    assert_eq!(state.lock().unwrap().downloads, 2);
    let cached = client.cached_index().expect("updated cached index");
    assert_eq!(cached.plugins[1].name, "beta");

    // Invalid replacement leaves the previous cache intact.
    state.lock().unwrap().sha = "cc".repeat(20);
    state.lock().unwrap().index_json = serde_json::json!({
        "schema": MARKETPLACE_INDEX_SCHEMA,
        "plugins": [
            { "name": "a", "repository": "https://github.com/o/r" },
            { "name": "b", "repository": "https://github.com/O/R" }
        ]
    })
    .to_string();
    let error = client.refresh().expect_err("duplicate repository must fail");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    assert_eq!(client.cached_index().expect("cache remains").plugins[0].name, "alpha");

    drop(server);
    let found = client.search_local("ALPHA").expect("offline search");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "alpha");
    assert_eq!(client.search_local("github.com/acme/ninocut-beta").unwrap().len(), 1);
    assert_eq!(client.search_local("").unwrap().len(), 2);

    let empty_cache = root.join("empty-cache");
    let empty_client = MarketplaceClient::new(
        MarketplaceConfig::new(&empty_cache)
            .with_api_base("http://127.0.0.1:9")
            .with_raw_base("http://127.0.0.1:9"),
    );
    let error = empty_client.search_local("alpha").unwrap_err();
    assert_eq!(error.code(), "plugin.marketplace.not_found");
    assert!(error.to_string().contains("marketplace-refresh"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn info_resolves_selectors_and_reports_ambiguity() {
    let root = common::temp_root("marketplace-info");
    let manifest = manifest_json("com.example.brightness", "Brightness");
    let mut manifests = BTreeMap::new();
    manifests.insert("acme/ninocut-brightness".to_string(), manifest);
    let state = RemoteState {
        sha: "dd".repeat(20),
        index_json: index_json(&[
            ("brightness", "https://github.com/acme/ninocut-brightness"),
            ("shared", "https://github.com/a/shared"),
            ("shared", "https://github.com/b/shared"),
        ]),
        manifests,
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    client.refresh().expect("refresh");

    for selector in [
        "brightness",
        "acme/ninocut-brightness",
        "https://github.com/acme/ninocut-brightness",
    ] {
        let info = client.info(selector).expect("resolve info");
        assert_eq!(info.kind, "effect");
        assert!(!info.official);
        assert!(!info.suite);
        assert!(info.suite_metadata.is_none());
        let manifest = info.manifest.as_ref().expect("single manifest");
        assert_eq!(manifest.id, "com.example.brightness");
        assert_eq!(info.repository, "https://github.com/acme/ninocut-brightness");
        assert_eq!(info.owner, "acme");
        assert_eq!(info.repo, "ninocut-brightness");
        assert_eq!(manifest.effect.params[0].name, "brightness");
    }
    assert!(server
        .requests()
        .iter()
        .any(|request| request == "GET /raw/acme/ninocut-brightness/HEAD/marketplace.json"));

    let error = client.info("shared").expect_err("ambiguous name");
    match &error {
        MarketplaceError::Ambiguous { candidates, .. } => {
            assert_eq!(
                candidates,
                &vec![
                    "https://github.com/a/shared".to_string(),
                    "https://github.com/b/shared".to_string()
                ]
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(error.to_string().contains("https://github.com/a/shared"));
    assert!(error.to_string().contains("https://github.com/b/shared"));

    let error = client.info("a/shared").expect_err("missing manifest");
    assert_eq!(error.code(), "plugin.marketplace.http");
    assert!(client.info("https://github.com/../escape").is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn versions_filter_tags_detect_prereleases_and_mark_latest_stable() {
    let root = common::temp_root("marketplace-versions");
    let wasm = valid_wasm();
    let digest = format!("sha256:{}", sha256_hex(&wasm));
    let state = RemoteState {
        sha: "ee".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            manifest_json("com.example.brightness", "Brightness"),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "1.0.0.wasm".to_string(),
                        digest: Some(digest.clone()),
                        size: Some(wasm.len() as u64),
                    }),
                    extra_asset: true,
                },
                ReleaseSpec {
                    tag: "v1.1.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "1.1.0.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v2.0.0-beta.1".to_string(),
                    draft: false,
                    prerelease: true,
                    wasm: Some(WasmSpec {
                        path: "beta.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "1.5.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "bad-tag.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v1.2.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: None,
                    extra_asset: true,
                },
                ReleaseSpec {
                    tag: "v3.0.0".to_string(),
                    draft: true,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "draft.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("1.0.0.wasm".to_string(), wasm.clone()),
            ("1.1.0.wasm".to_string(), wasm.clone()),
            ("beta.wasm".to_string(), wasm.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    client.refresh().expect("refresh");
    let report = client.versions("brightness").expect("versions");
    assert_eq!(report.repository, "https://github.com/acme/ninocut-brightness");
    let tags: Vec<&str> = report
        .versions
        .iter()
        .map(|release| release.tag.as_str())
        .collect();
    assert_eq!(tags, vec!["v2.0.0-beta.1", "v1.1.0", "v1.0.0"]);
    assert_eq!(report.versions[0].version, "2.0.0-beta.1");
    assert!(report.versions[0].prerelease);
    assert!(!report.versions[0].latest);
    assert!(!report.versions[1].prerelease);
    assert!(report.versions[1].latest);
    assert_eq!(report.versions[1].size, Some(wasm.len() as u64));
    assert_eq!(report.versions[2].assets.len(), 2);
    assert_eq!(report.versions[2].assets[0].name, "notes.txt");
    assert_eq!(report.versions[2].assets[1].name, "plugin.wasm");
    assert_eq!(
        report.versions[2].assets[1].digest.as_deref(),
        Some(digest.as_str())
    );

    // Highest prerelease becomes latest when no stable release exists.
    let mut state_guard = _state.lock().unwrap();
    state_guard.releases.insert(
        "acme/ninocut-brightness".to_string(),
        vec![
            ReleaseSpec {
                tag: "v0.2.0-rc.1".to_string(),
                draft: false,
                prerelease: true,
                wasm: Some(WasmSpec {
                    path: "beta.wasm".to_string(),
                    digest: None,
                    size: None,
                }),
                extra_asset: false,
            },
            ReleaseSpec {
                tag: "v0.1.0-beta.1".to_string(),
                draft: false,
                prerelease: true,
                wasm: Some(WasmSpec {
                    path: "beta.wasm".to_string(),
                    digest: None,
                    size: None,
                }),
                extra_asset: false,
            },
        ],
    );
    drop(state_guard);
    let report = client.versions("a/b").err();
    assert!(report.is_some());
    let report = client.versions("acme/ninocut-brightness").expect("versions fallback");
    assert_eq!(report.versions[0].tag, "v0.2.0-rc.1");
    assert!(report.versions[0].latest);
    assert!(!report.versions[1].latest);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn large_release_list_response_over_four_mib_is_accepted() {
    let root = common::temp_root("marketplace-large-releases");
    let state = RemoteState {
        sha: "ef".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            manifest_json("com.example.brightness", "Brightness"),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            vec![ReleaseSpec {
                tag: "v2.1.0".to_string(),
                draft: false,
                prerelease: false,
                wasm: Some(WasmSpec {
                    path: "huge.wasm".to_string(),
                    digest: None,
                    size: Some(1234),
                }),
                extra_asset: false,
            }],
        )]),
        release_padding_bytes: 5 * 1024 * 1024,
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    client.refresh().expect("refresh");
    let report = client.versions("brightness").expect("large releases list");
    assert_eq!(report.versions.len(), 1);
    assert_eq!(report.versions[0].tag, "v2.1.0");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn paginates_release_pages() {
    let root = common::temp_root("marketplace-pages");
    let mut specs = Vec::new();
    for index in 0..101 {
        specs.push(ReleaseSpec {
            tag: format!("v1.0.{index}"),
            draft: false,
            prerelease: false,
            wasm: Some(WasmSpec {
                path: "effect.wasm".to_string(),
                digest: None,
                size: None,
            }),
            extra_asset: false,
        });
    }
    let mut assets = BTreeMap::new();
    assets.insert("effect.wasm".to_string(), valid_wasm());
    let state = RemoteState {
        sha: "12".repeat(20),
        index_json: index_json(&[("many", "https://github.com/acme/many")]),
        manifests: BTreeMap::from([(
            "acme/many".to_string(),
            manifest_json("com.example.many", "Many"),
        )]),
        releases: BTreeMap::from([("acme/many".to_string(), specs)]),
        assets,
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    client.refresh().expect("refresh");
    let report = client.versions("many").expect("versions");
    assert_eq!(report.versions.len(), 101);
    assert_eq!(report.versions[0].tag, "v1.0.100");
    assert!(server
        .requests()
        .iter()
        .any(|request| request.ends_with("/releases?per_page=100")));
    assert!(server
        .requests()
        .iter()
        .any(|request| request.contains("page=2")));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn installs_updates_preserves_enabled_and_rolls_back_on_failure() {
    let root = common::temp_root("marketplace-install");
    let wasm_v1 = valid_wasm();
    let mut wasm_v2 = wasm_v1.clone();
    wasm_v2.extend_from_slice(b"v2");
    let mut wasm_v3 = wasm_v1.clone();
    wasm_v3.extend_from_slice(b"v3");
    let digest_v2 = format!("sha256:{}", sha256_hex(&wasm_v2));
    let bad_digest = format!("sha256:{}", "00".repeat(32));
    let bad_wasm = b"not wasm".to_vec();
    let bad_wasm_digest = format!("sha256:{}", sha256_hex(&bad_wasm));

    let state = RemoteState {
        sha: "34".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            manifest_json("com.example.brightness", "Brightness"),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "v1.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v1.1.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "v2.wasm".to_string(),
                        digest: Some(digest_v2.clone()),
                        size: Some(wasm_v2.len() as u64),
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v0.8.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "v3.wasm".to_string(),
                        digest: Some(bad_digest.clone()),
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v0.9.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "bad.wasm".to_string(),
                        digest: Some(bad_wasm_digest.clone()),
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v0.7.0".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "huge.wasm".to_string(),
                        digest: None,
                        size: Some(MAX_PLUGIN_WASM_BYTES + 1),
                    }),
                    extra_asset: false,
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("v1.wasm".to_string(), wasm_v1.clone()),
            ("v2.wasm".to_string(), wasm_v2.clone()),
            ("v3.wasm".to_string(), wasm_v3.clone()),
            ("bad.wasm".to_string(), bad_wasm.clone()),
            ("huge.wasm".to_string(), wasm_v1.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let installed = client
        .install(&registry, "brightness", None)
        .expect("install latest");
    assert_eq!(installed.record.id, "com.example.brightness");
    assert_eq!(installed.record.version, "1.1.0");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.1.0"));
    assert_eq!(
        installed.record.repository.as_deref(),
        Some("https://github.com/acme/ninocut-brightness")
    );
    assert_eq!(installed.record.checksum, blake3_hex(&wasm_v2));
    assert_eq!(installed.record.asset.as_deref(), Some("plugin.wasm"));
    assert!(installed.record.enabled);
    assert_eq!(installed.manifest.effect.params[0].name, "brightness");
    let installed_dir = registry.root().join("plugins").join("com.example.brightness");
    assert!(installed_dir.join("marketplace.json").is_file());
    assert!(installed_dir.join("plugin.wasm").is_file());
    assert!(installed_dir.join("installed.json").is_file());
    assert_eq!(std::fs::read(installed_dir.join("plugin.wasm")).unwrap(), wasm_v2);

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
    assert_eq!(updated.record.tag.as_deref(), Some("v1.0.0"));
    assert!(!updated.record.enabled);
    assert_eq!(updated.record.checksum, blake3_hex(&wasm_v1));

    // Digest mismatch: old installation remains intact and disabled.
    let error = client
        .update(&registry, "com.example.brightness", Some("v0.8.0"))
        .expect_err("bad digest");
    assert_eq!(error.code(), "plugin.marketplace.checksum");
    let current = registry.get("com.example.brightness").expect("still installed");
    assert_eq!(current.record.version, "1.0.0");
    assert_eq!(current.record.checksum, blake3_hex(&wasm_v1));
    assert!(!current.record.enabled);

    // Invalid WASM header: old installation remains intact.
    let error = client
        .update(&registry, "com.example.brightness", Some("v0.9.0"))
        .expect_err("bad wasm");
    assert_eq!(error.code(), "plugin.marketplace.invalid_wasm");
    assert_eq!(
        registry.get("com.example.brightness").unwrap().record.version,
        "1.0.0"
    );

    // Oversize declared asset: rejected by the size cap.
    let error = client
        .update(&registry, "com.example.brightness", Some("v0.7.0"))
        .expect_err("oversize asset");
    assert_eq!(error.code(), "plugin.marketplace.resource_limit");

    // Restore enabled and verify the successful update preserves it.
    registry
        .set_enabled("com.example.brightness", true)
        .expect("enable");
    let updated = client
        .update(&registry, "com.example.brightness", None)
        .expect("update latest");
    assert_eq!(updated.record.version, "1.1.0");
    assert!(updated.record.enabled);

    // Update rejects an install without a recorded repository.
    registry.remove("com.example.brightness").expect("remove");
    let local_root = common::temp_root("marketplace-local");
    let local_source = common::plugin_source(
        &local_root,
        &common::effect_manifest("com.example.local", Vec::new()),
        &wasm_v1,
        None,
    );
    registry
        .install_local(&local_source, Some("1.0.0"))
        .expect("local install");
    let error = client
        .update(&registry, "com.example.local", None)
        .expect_err("local plugin has no repository");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    let _ = std::fs::remove_dir_all(local_root);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn install_specific_version_and_bad_payload_checks() {
    let root = common::temp_root("marketplace-specific");
    let wasm = valid_wasm();
    let digest = format!("sha256:{}", sha256_hex(&wasm));
    let state = RemoteState {
        sha: "56".repeat(20),
        index_json: index_json(&[("brightness", "https://github.com/acme/brightness")]),
        manifests: BTreeMap::from([(
            "acme/brightness".to_string(),
            manifest_json("com.example.brightness", "Brightness"),
        )]),
        releases: BTreeMap::from([(
            "acme/brightness".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.2.3".to_string(),
                    draft: false,
                    prerelease: false,
                    wasm: Some(WasmSpec {
                        path: "1.2.3.wasm".to_string(),
                        digest: Some(digest),
                        size: None,
                    }),
                    extra_asset: false,
                },
                ReleaseSpec {
                    tag: "v2.0.0-rc.1".to_string(),
                    draft: false,
                    prerelease: true,
                    wasm: Some(WasmSpec {
                        path: "2.0.0.wasm".to_string(),
                        digest: None,
                        size: None,
                    }),
                    extra_asset: false,
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("1.2.3.wasm".to_string(), wasm.clone()),
            ("2.0.0.wasm".to_string(), wasm.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let client = MarketplaceClient::new(config(&server, &root.join("cache")));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    client.refresh().expect("refresh");

    let installed = client
        .install(&registry, "https://github.com/acme/brightness", Some("v1.2.3"))
        .expect("install specific tag");
    assert_eq!(installed.record.version, "1.2.3");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.2.3"));
    registry.remove("com.example.brightness").expect("remove");

    let installed = client
        .install(&registry, "acme/brightness", Some("1.2.3"))
        .expect("install bare version");
    assert_eq!(installed.record.version, "1.2.3");
    registry.remove("com.example.brightness").expect("remove");

    let missing = client
        .install(&registry, "acme/brightness", Some("v9.9.9"))
        .expect_err("missing version");
    assert_eq!(missing.code(), "plugin.marketplace.not_found");

    // Bad tag / missing plugin.wasm releases leave no installable version.
    state.lock().unwrap().releases.insert(
        "acme/brightness".to_string(),
        vec![ReleaseSpec {
            tag: "1.0.0".to_string(),
            draft: false,
            prerelease: false,
            wasm: None,
            extra_asset: true,
        }],
    );
    let no_releases = client
        .install(&registry, "acme/brightness", None)
        .expect_err("no installable releases");
    assert_eq!(no_releases.code(), "plugin.marketplace.not_found");
    assert_eq!(registry.list().unwrap().len(), 0);

    // Declared Content-Length cap.
    state.lock().unwrap().releases.insert(
        "acme/brightness".to_string(),
        vec![ReleaseSpec {
            tag: "v3.0.0".to_string(),
            draft: false,
            prerelease: false,
            wasm: Some(WasmSpec {
                path: "1.2.3.wasm".to_string(),
                digest: None,
                size: None,
            }),
            extra_asset: false,
        }],
    );
    state
        .lock()
        .unwrap()
        .declared_lengths
        .insert("1.2.3.wasm".to_string(), PLUGIN_WASM_LIMIT + 1);
    let oversize = client
        .install(&registry, "acme/brightness", None)
        .expect_err("oversize response");
    assert_eq!(oversize.code(), "plugin.marketplace.resource_limit");
    assert_eq!(registry.list().unwrap().len(), 0);

    // Raw manifest failures are typed.
    state.lock().unwrap().manifests.clear();
    let error = client.info("acme/brightness").expect_err("missing metadata");
    assert_eq!(error.code(), "plugin.marketplace.http");
    let _ = std::fs::remove_dir_all(root);
}
