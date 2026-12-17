//! Integration tests for official suite batch install, dry-run planning,
//! plugin-shipped skills, and v3 marketplace plugins.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ninocut_plugins::marketplace::{
    MarketplaceClient, MarketplaceConfig, MarketplaceError, MARKETPLACE_INDEX_SCHEMA,
};
use ninocut_plugins::PluginRegistry;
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
    raw_files: BTreeMap<String, Vec<u8>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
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
            if let Some(bytes) = state.raw_files.get(rest) {
                return common::MockResponse::ok_bytes(bytes.clone());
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

fn manifest_v3(id: &str, name: &str, skills: &[&str]) -> Value {
    json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": name,
        "type": "effect",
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
                    "max": 4.0,
                    "animatable": true
                }
            ]
        }
    })
}

fn asset(name: &str, path: &str, bytes: &[u8]) -> NamedAsset {
    NamedAsset {
        name: name.to_string(),
        path: path.to_string(),
        digest: Some(digest(bytes)),
        size: Some(bytes.len() as u64),
    }
}

fn suite_manifest_v3(
    glow: Value,
    brightness: Value,
    missing: Value,
) -> String {
    json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "NinoCut MainFX",
        "description": "Official effect suite",
        "author": "theMikudev",
        "license": "MIT",
        "plugins": [
            { "asset": "glow.wasm", "path": "plugins/glow", "manifest": glow },
            { "asset": "brightness.wasm", "path": "plugins/brightness", "manifest": brightness },
            { "asset": "missing.wasm", "manifest": missing }
        ]
    })
    .to_string()
}

fn standard_state(glow_wasm: &[u8], brightness_wasm: &[u8]) -> RemoteState {
    let mut state = RemoteState::default();
    state.sha = "abc123".to_string();
    state.index_json = index_json(&[(
        "NinoCut-MainFX",
        "https://github.com/theMikudev/NinoCut-MainFX",
        true,
        true,
    )]);
    let glow = manifest_v3("com.example.glow", "Glow", &["SKILL.md"]);
    let brightness = manifest_v3(
        "com.example.brightness",
        "Brightness",
        &["skills/ui/SKILL.md"],
    );
    let missing = manifest_v3("com.example.missing", "Missing", &[]);
    state.manifests.insert(
        "theMikudev/NinoCut-MainFX".to_string(),
        suite_manifest_v3(glow, brightness, missing),
    );
    state.releases.insert(
        "theMikudev/NinoCut-MainFX".to_string(),
        vec![ReleaseSpec {
            tag: "v1.0.0".to_string(),
            draft: false,
            prerelease: false,
            assets: vec![
                asset("glow.wasm", "glow-1.wasm", glow_wasm),
                asset("brightness.wasm", "brightness-1.wasm", brightness_wasm),
            ],
        }],
    );
    state
        .assets
        .insert("glow-1.wasm".to_string(), glow_wasm.to_vec());
    state
        .assets
        .insert("brightness-1.wasm".to_string(), brightness_wasm.to_vec());
    state.raw_files.insert(
        "theMikudev/NinoCut-MainFX/v1.0.0/plugins/glow/SKILL.md".to_string(),
        b"# Glow skill v1\n".to_vec(),
    );
    state.raw_files.insert(
        "theMikudev/NinoCut-MainFX/v1.0.0/plugins/brightness/skills/ui/SKILL.md"
            .to_string(),
        b"# Brightness skill v1\n".to_vec(),
    );
    state
}

#[test]
fn official_suite_plan_refreshes_index_and_fetches_manifest_and_releases_once() {
    let root = common::temp_root("official-plan");
    let glow_wasm = common::compile_wat(common::V2_DEALLOC_WAT);
    let brightness_wasm = common::compile_wat(common::V2_CUSTOM_DIMS_WAT);
    let state = standard_state(&glow_wasm, &brightness_wasm);
    let (server, _state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache));
    let plan = client
        .official_suite_plan(None)
        .expect("official suite plan");
    assert_eq!(plan.target, "NinoCut-MainFX");
    assert_eq!(
        plan.repository,
        "https://github.com/theMikudev/NinoCut-MainFX"
    );
    assert!(plan.official);
    assert!(plan.suite);
    assert_eq!(plan.release_tag, "v1.0.0");
    assert_eq!(plan.official_plugins, 3);
    assert_eq!(plan.available_plugins, 2);
    assert_eq!(plan.missing_plugins, 1);
    assert_eq!(
        plan.total_bytes,
        (glow_wasm.len() + brightness_wasm.len()) as u64
    );
    assert_eq!(plan.plugins.len(), 3);
    assert_eq!(plan.plugins[0].id, "com.example.glow");
    assert_eq!(plan.plugins[0].asset, "glow.wasm");
    assert_eq!(plan.plugins[0].tag.as_deref(), Some("v1.0.0"));
    assert_eq!(plan.plugins[0].size, Some(glow_wasm.len() as u64));
    assert_eq!(plan.plugins[0].status, "planned");
    assert_eq!(plan.plugins[2].id, "com.example.missing");
    assert_eq!(plan.plugins[2].status, "missing");
    assert_eq!(plan.plugins[2].tag, None);
    assert_eq!(plan.plugins[2].size, None);

    let requests = server.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.contains("/contents/marketplace.json"))
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.contains("/repos/theMikudev/NinoCut-MainFX/releases"))
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| {
                request.as_str()
                    == "GET /raw/theMikudev/NinoCut-MainFX/HEAD/marketplace.json"
            })
            .count(),
        1
    );
    assert!(!requests.iter().any(|request| request.contains("/assets/")));
    assert!(!requests
        .iter()
        .any(|request| request.contains("/v1.0.0/plugins/")));

    // A cached index entry that is not marked official+suite triggers refresh.
    let cache2 = root.join("cache-invalid");
    std::fs::create_dir_all(&cache2).unwrap();
    std::fs::write(
        cache2.join("marketplace.json"),
        index_json(&[(
            "NinoCut-MainFX",
            "https://github.com/theMikudev/NinoCut-MainFX",
            false,
            true,
        )]),
    )
    .unwrap();
    let client2 = MarketplaceClient::new(config(&server, &cache2));
    let plan2 = client2
        .official_suite_plan(Some("v1.0.0"))
        .expect("plan after refresh");
    assert_eq!(plan2.available_plugins, 2);
    let requests = server.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.contains("/contents/marketplace.json"))
            .count(),
        2
    );

    // Once cached and valid, planning uses the cache without refreshing.
    client2
        .official_suite_plan(Some("v1.0.0"))
        .expect("cached plan");
    let requests = server.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.contains("/contents/marketplace.json"))
            .count(),
        2
    );
}

#[test]
fn official_suite_dry_run_changes_nothing_and_reports_planned() {
    let root = common::temp_root("official-dry-run");
    let glow_wasm = common::compile_wat(common::V2_DEALLOC_WAT);
    let brightness_wasm = common::compile_wat(common::V2_CUSTOM_DIMS_WAT);
    let (server, _state) = start_remote(standard_state(&glow_wasm, &brightness_wasm));
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let report = client
        .install_official_suite(&registry, None, true)
        .expect("dry run report");
    assert!(report.dry_run);
    assert_eq!(report.official_plugins, 3);
    assert_eq!(report.available_plugins, 2);
    assert_eq!(report.missing_plugins, 1);
    assert_eq!(report.official_plugins, 3);
    assert_eq!(report.local_plugins, 0);
    assert_eq!(report.local_matching_installed, 0);
    assert_eq!(report.release_tag, "v1.0.0");
    assert_eq!(report.downloaded_bytes, 0);
    assert_eq!(report.counts.planned, 2);
    assert_eq!(report.counts.missing, 1);
    assert_eq!(report.counts.installed, 0);
    assert_eq!(report.counts.updated, 0);
    assert_eq!(report.counts.skipped, 0);
    assert_eq!(report.counts.failed, 0);
    assert!(report.failures.is_empty());
    assert_eq!(report.plugins[0].status, "planned");
    assert_eq!(report.plugins[1].status, "planned");
    assert_eq!(report.plugins[2].status, "missing");
    assert!(registry.list().expect("list").is_empty());
    let requests = server.requests();
    assert!(!requests.iter().any(|request| request.contains("/assets/")));
    assert!(!requests
        .iter()
        .any(|request| request.contains("/v1.0.0/plugins/")));
}

#[test]
fn official_suite_installs_updates_skips_preserves_enabled_and_collects_failures() {
    let root = common::temp_root("official-install");
    let glow_v1 = common::compile_wat(common::V2_DEALLOC_WAT);
    let brightness_v1 = common::compile_wat(common::V2_CUSTOM_DIMS_WAT);
    let glow_v2 = common::compile_wat(common::V2_CONTEXT_WAT);
    let brightness_v2 = common::compile_wat(common::V2_RGBA32F_WAT);
    let glow_v3 = common::compile_wat(common::V2_BAD_FLOAT_WAT);
    let brightness_v3 = common::compile_wat(common::V2_DEALLOC_WAT);
    let (server, state) = start_remote(standard_state(&glow_v1, &brightness_v1));
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    // Local plugin counts are reported separately from official matching ones.
    let local_source = root.join("local-source");
    std::fs::create_dir_all(local_source.join("skills")).unwrap();
    let local_manifest = manifest_v3("com.example.local", "Local", &["SKILL.md"]);
    let local_manifest = ninocut_plugins::PluginManifest::from_json(
        &local_manifest.to_string(),
    )
    .expect("local manifest");
    std::fs::write(
        local_source.join("marketplace.json"),
        serde_json::to_string_pretty(&local_manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(local_source.join("plugin.wasm"), &glow_v1).unwrap();
    std::fs::write(local_source.join("SKILL.md"), "# Local skill\n").unwrap();
    registry
        .install_local(&local_source, Some("1.0.0"))
        .expect("install local plugin");

    let report = client
        .install_official_suite(&registry, None, false)
        .expect("official install");
    assert!(!report.dry_run);
    assert_eq!(report.local_plugins, 1);
    assert_eq!(report.local_matching_installed, 0);
    assert_eq!(report.counts.installed, 2);
    assert_eq!(report.counts.updated, 0);
    assert_eq!(report.counts.skipped, 0);
    assert_eq!(report.counts.failed, 0);
    assert_eq!(report.counts.missing, 1);
    assert_eq!(report.counts.planned, 0);
    assert_eq!(report.downloaded_bytes, (glow_v1.len() + brightness_v1.len()) as u64);
    assert!(report.failures.is_empty());
    assert_eq!(report.plugins[0].status, "installed");
    assert_eq!(report.plugins[1].status, "installed");
    assert_eq!(report.plugins[2].status, "missing");
    let glow = registry.get("com.example.glow").expect("glow installed");
    assert_eq!(
        glow.record.repository.as_deref(),
        Some("https://github.com/theMikudev/NinoCut-MainFX")
    );
    assert_eq!(glow.record.tag.as_deref(), Some("v1.0.0"));
    assert_eq!(glow.record.asset.as_deref(), Some("glow.wasm"));
    assert_eq!(glow.record.skills, vec!["SKILL.md".to_string()]);
    assert_eq!(
        glow.read_skills().expect("glow skills"),
        vec![("SKILL.md".to_string(), "# Glow skill v1\n".to_string())]
    );
    let brightness = registry
        .get("com.example.brightness")
        .expect("brightness installed");
    assert_eq!(
        brightness.record.skills,
        vec!["skills/ui/SKILL.md".to_string()]
    );
    assert_eq!(
        brightness.read_skills().expect("brightness skills"),
        vec![(
            "skills/ui/SKILL.md".to_string(),
            "# Brightness skill v1\n".to_string()
        )]
    );
    assert!(brightness.path.join("skills/ui/SKILL.md").is_file());
    assert!(!glow.path.join("skills/glow/SKILL.md").exists());

    // Idempotent second run skips both installed plugins.
    registry
        .set_enabled("com.example.glow", false)
        .expect("disable glow");
    let report = client
        .install_official_suite(&registry, None, false)
        .expect("idempotent install");
    assert_eq!(report.local_plugins, 3);
    assert_eq!(report.local_matching_installed, 2);
    assert_eq!(report.counts.skipped, 2);
    assert_eq!(report.counts.installed, 0);
    assert_eq!(report.counts.updated, 0);
    assert_eq!(report.downloaded_bytes, 0);
    assert_eq!(report.plugins[0].status, "skipped");
    assert_eq!(report.plugins[1].status, "skipped");
    assert!(!registry.get("com.example.glow").unwrap().record.enabled);

    // Add v2.0.0 release with new payloads and skills; updates preserve enabled.
    {
        let mut state = state.lock().expect("state");
        state.releases.get_mut("theMikudev/NinoCut-MainFX").unwrap().push(
            ReleaseSpec {
                tag: "v2.0.0".to_string(),
                draft: false,
                prerelease: false,
                assets: vec![
                    asset("glow.wasm", "glow-2.wasm", &glow_v2),
                    asset("brightness.wasm", "brightness-2.wasm", &brightness_v2),
                ],
            },
        );
        state.assets.insert("glow-2.wasm".to_string(), glow_v2.clone());
        state
            .assets
            .insert("brightness-2.wasm".to_string(), brightness_v2.clone());
        state.raw_files.insert(
            "theMikudev/NinoCut-MainFX/v2.0.0/plugins/glow/SKILL.md".to_string(),
            b"# Glow skill v2\n".to_vec(),
        );
        state.raw_files.insert(
            "theMikudev/NinoCut-MainFX/v2.0.0/plugins/brightness/skills/ui/SKILL.md"
                .to_string(),
            b"# Brightness skill v2\n".to_vec(),
        );
    }
    let report = client
        .install_official_suite(&registry, Some("v2.0.0"), false)
        .expect("official update");
    assert_eq!(report.release_tag, "v2.0.0");
    assert_eq!(report.counts.updated, 2);
    assert_eq!(report.counts.installed, 0);
    assert_eq!(report.counts.failed, 0);
    assert_eq!(report.plugins[0].status, "updated");
    assert_eq!(report.plugins[1].status, "updated");
    assert_eq!(
        report.downloaded_bytes,
        (glow_v2.len() + brightness_v2.len()) as u64
    );
    let glow = registry.get("com.example.glow").expect("glow updated");
    assert_eq!(glow.record.tag.as_deref(), Some("v2.0.0"));
    assert!(!glow.record.enabled, "update preserves enabled state");
    assert_eq!(
        glow.read_skills().expect("glow v2 skill"),
        vec![("SKILL.md".to_string(), "# Glow skill v2\n".to_string())]
    );
    let brightness = registry
        .get("com.example.brightness")
        .expect("brightness updated");
    assert_eq!(brightness.record.tag.as_deref(), Some("v2.0.0"));
    assert!(brightness.record.enabled);
    assert_eq!(
        std::fs::read(brightness.path.join("plugin.wasm")).unwrap(),
        brightness_v2
    );

    // A broken asset for one plugin is collected while the other still updates.
    {
        let mut state = state.lock().expect("state");
        let bad = NamedAsset {
            name: "glow.wasm".to_string(),
            path: "glow-3.wasm".to_string(),
            digest: Some(format!("sha256:{}", "0".repeat(64))),
            size: Some(glow_v3.len() as u64),
        };
        state.releases.get_mut("theMikudev/NinoCut-MainFX").unwrap().push(
            ReleaseSpec {
                tag: "v3.0.0".to_string(),
                draft: false,
                prerelease: false,
                assets: vec![bad, asset("brightness.wasm", "brightness-3.wasm", &brightness_v3)],
            },
        );
        state.assets.insert("glow-3.wasm".to_string(), glow_v3.clone());
        state
            .assets
            .insert("brightness-3.wasm".to_string(), brightness_v3.clone());
        state.raw_files.insert(
            "theMikudev/NinoCut-MainFX/v3.0.0/plugins/glow/SKILL.md".to_string(),
            b"# Glow skill v3\n".to_vec(),
        );
        state.raw_files.insert(
            "theMikudev/NinoCut-MainFX/v3.0.0/plugins/brightness/skills/ui/SKILL.md"
                .to_string(),
            b"# Brightness skill v3\n".to_vec(),
        );
    }
    let report = client
        .install_official_suite(&registry, None, false)
        .expect("batch with failure");
    assert_eq!(report.release_tag, "v3.0.0");
    assert_eq!(report.counts.failed, 1);
    assert_eq!(report.counts.updated, 1);
    assert_eq!(report.counts.missing, 1);
    assert_eq!(report.counts.installed, 0);
    assert_eq!(report.plugins[0].status, "failed");
    assert!(report.plugins[0].error.as_deref().unwrap_or("").contains("SHA-256"));
    assert_eq!(report.plugins[1].status, "updated");
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].contains("com.example.glow"));
    assert_eq!(report.downloaded_bytes, brightness_v3.len() as u64);
    let glow = registry.get("com.example.glow").expect("glow rolled back");
    assert_eq!(glow.record.tag.as_deref(), Some("v2.0.0"));
    assert!(!glow.record.enabled);
    assert_eq!(std::fs::read(glow.wasm_path()).unwrap(), glow_v2);
    let brightness = registry
        .get("com.example.brightness")
        .expect("brightness v3");
    assert_eq!(brightness.record.tag.as_deref(), Some("v3.0.0"));
    assert_eq!(
        brightness.read_skills().expect("brightness v3 skill"),
        vec![(
            "skills/ui/SKILL.md".to_string(),
            "# Brightness skill v3\n".to_string()
        )]
    );
}

#[test]
fn single_effect_v3_marketplace_install_and_update_fetch_skills() {
    let root = common::temp_root("marketplace-v3-single");
    let wasm_v1 = common::compile_wat(common::V2_DEALLOC_WAT);
    let wasm_v2 = common::compile_wat(common::V2_CUSTOM_DIMS_WAT);
    let mut state = RemoteState::default();
    state.sha = "single123".to_string();
    state.index_json = index_json(&[(
        "v3single",
        "https://github.com/acme/v3single",
        false,
        false,
    )]);
    state.manifests.insert(
        "acme/v3single".to_string(),
        manifest_v3("com.example.v3single", "V3 Single", &["SKILL.md"]).to_string(),
    );
    state.releases.insert(
        "acme/v3single".to_string(),
        vec![ReleaseSpec {
            tag: "v1.0.0".to_string(),
            draft: false,
            prerelease: false,
            assets: vec![asset("plugin.wasm", "single-1.wasm", &wasm_v1)],
        }],
    );
    state
        .assets
        .insert("single-1.wasm".to_string(), wasm_v1.clone());
    state.raw_files.insert(
        "acme/v3single/v1.0.0/SKILL.md".to_string(),
        b"# Single v1\n".to_vec(),
    );
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache));
    client.refresh().expect("refresh index");
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let installed = client
        .install(&registry, "v3single", None)
        .expect("install v3 single");
    assert_eq!(installed.manifest.schema, "ninocut.plugin/v3");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.0.0"));
    assert_eq!(installed.record.skills, vec!["SKILL.md".to_string()]);
    assert_eq!(
        installed.read_skills().expect("skills"),
        vec![("SKILL.md".to_string(), "# Single v1\n".to_string())]
    );
    registry
        .set_enabled("com.example.v3single", false)
        .expect("disable");

    {
        let mut state = state.lock().expect("state");
        state.releases.get_mut("acme/v3single").unwrap().push(ReleaseSpec {
            tag: "v1.1.0".to_string(),
            draft: false,
            prerelease: false,
            assets: vec![asset("plugin.wasm", "single-2.wasm", &wasm_v2)],
        });
        state
            .assets
            .insert("single-2.wasm".to_string(), wasm_v2.clone());
        state.raw_files.insert(
            "acme/v3single/v1.1.0/SKILL.md".to_string(),
            b"# Single v2\n".to_vec(),
        );
    }
    let updated = client
        .update(&registry, "com.example.v3single", None)
        .expect("update v3 single");
    assert_eq!(updated.record.tag.as_deref(), Some("v1.1.0"));
    assert!(!updated.record.enabled);
    assert_eq!(std::fs::read(updated.wasm_path()).unwrap(), wasm_v2);
    assert_eq!(
        updated.read_skills().expect("updated skills"),
        vec![("SKILL.md".to_string(), "# Single v2\n".to_string())]
    );

    // Missing skill file from the release tag fails the install and leaves the
    // registry untouched.
    let mut broken_state = RemoteState::default();
    broken_state.sha = "broken123".to_string();
    broken_state.index_json = index_json(&[(
        "v3broken",
        "https://github.com/acme/v3broken",
        false,
        false,
    )]);
    broken_state.manifests.insert(
        "acme/v3broken".to_string(),
        manifest_v3("com.example.v3broken", "V3 Broken", &["SKILL.md"]).to_string(),
    );
    broken_state.releases.insert(
        "acme/v3broken".to_string(),
        vec![ReleaseSpec {
            tag: "v1.0.0".to_string(),
            draft: false,
            prerelease: false,
            assets: vec![asset("plugin.wasm", "broken-1.wasm", &wasm_v1)],
        }],
    );
    broken_state
        .assets
        .insert("broken-1.wasm".to_string(), wasm_v1.clone());
    let (broken_server, _broken) = start_remote(broken_state);
    let broken_client = MarketplaceClient::new(config(&broken_server, &root.join("cache-broken")));
    broken_client.refresh().expect("refresh broken index");
    let error = broken_client
        .install(&registry, "v3broken", None)
        .expect_err("missing skill must fail");
    assert!(matches!(error, MarketplaceError::Http { status: 404, .. }));
    assert!(registry.get("com.example.v3broken").is_err());
}
