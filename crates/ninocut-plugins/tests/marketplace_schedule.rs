//! Integration tests for lazy marketplace index freshness scheduling, Actions
//! schedule awareness, and offline fallback using a loopback HTTP server.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Mutex};

use ninocut_plugins::marketplace::{
    CacheSchedule, MarketplaceClient, MarketplaceConfig, CACHE_SCHEDULE_SCHEMA,
    MARKETPLACE_INDEX_SCHEMA, MARKETPLACE_WORKFLOW_FILE, SCHEDULE_SOURCE_ACTIONS,
    SCHEDULE_SOURCE_LOCAL, SCHEDULE_SOURCE_OFFLINE,
};

const T_22_00: i64 = 1_797_717_600;
const T_22_10: i64 = 1_797_718_200;
const T_23_30: i64 = 1_797_723_000;
const T_00_30: i64 = 1_797_726_600;

#[derive(Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifests: BTreeMap<String, String>,
    latest_run_iso: Option<String>,
    actions_status: Option<u16>,
    contents_status: Option<u16>,
    downloads: usize,
}

fn start_remote(state: RemoteState) -> (common::MockServer, Arc<Mutex<RemoteState>>) {
    let state = Arc::new(Mutex::new(state));
    let handler_state = Arc::clone(&state);
    let server = common::MockServer::start(move |target| {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut state = handler_state.lock().expect("remote state");
        let base = state.base.clone();
        if path == "/api/repos/theMikudev/NinoCut/contents/marketplace.json" {
            if let Some(status) = state.contents_status {
                let mut response = common::MockResponse::not_found();
                response.status = status;
                return response;
            }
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
        if path == format!(
            "/api/repos/theMikudev/NinoCut/actions/workflows/{MARKETPLACE_WORKFLOW_FILE}/runs"
        ) {
            if let Some(status) = state.actions_status {
                let mut response = common::MockResponse::not_found();
                response.status = status;
                return response;
            }
            if let Some(timestamp) = &state.latest_run_iso {
                let body = serde_json::json!({
                    "total_count": 1,
                    "workflow_runs": [{
                        "name": "Plugin Marketplace Index",
                        "created_at": timestamp
                    }]
                });
                return common::MockResponse::ok_json(body.to_string());
            }
            return common::MockResponse::not_found();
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
            if rest.ends_with("/releases") {
                return common::MockResponse::ok_json("[]");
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

fn read_schedule(client: &MarketplaceClient) -> CacheSchedule {
    let bytes = fs::read(client.schedule_path()).expect("read schedule state");
    let schedule: CacheSchedule = serde_json::from_slice(&bytes).expect("parse schedule state");
    assert_eq!(schedule.schema, CACHE_SCHEDULE_SCHEMA);
    assert_eq!(schedule.repository, "theMikudev/NinoCut");
    assert_eq!(schedule.reference, "main");
    schedule
}

#[test]
fn lazy_refresh_uses_actions_schedule_buffer_and_downloads_changed_index() {
    let root = common::temp_root("marketplace-schedule-actions");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[("alpha", "https://github.com/acme/alpha")]),
        latest_run_iso: Some("2026-12-19T22:00:00Z".to_string()),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_22_10);

    let first = client.refresh().expect("explicit seed refresh");
    assert!(first.changed);
    assert_eq!(state.lock().unwrap().downloads, 1);
    let schedule = read_schedule(&client);
    assert_eq!(schedule.last_checked_unix, T_22_10);
    assert_eq!(schedule.latest_run_unix, Some(T_22_00));
    assert_eq!(schedule.next_check_unix, T_23_30);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_ACTIONS);
    assert!(server.requests().iter().any(|request| {
        request
            == &format!(
                "GET /api/repos/theMikudev/NinoCut/actions/workflows/{MARKETPLACE_WORKFLOW_FILE}/runs?per_page=1"
            )
    }));

    // Change the remote index; a cached operation before 23:30 must not hit
    // GitHub and must keep using the local cache.
    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/alpha"),
        ("beta", "https://github.com/acme/beta"),
    ]);
    let requests_before = server.requests().len();
    let early = MarketplaceClient::new(config(&server, &cache))
        .with_now_unix(T_23_30 - 1);
    let cached = early.cached_index().expect("cached index");
    assert_eq!(cached.plugins.len(), 1);
    assert!(early.search_local("beta").expect("search old cache").is_empty());
    assert_eq!(early.resolve("alpha").expect("resolve old cache").name, "alpha");
    assert_eq!(server.requests().len(), requests_before);
    assert_eq!(state.lock().unwrap().downloads, 1);

    // At 23:30 the next check is allowed; the changed index is downloaded and
    // the new 23:00 workflow run advances the next check to 00:30.
    state.lock().unwrap().latest_run_iso = Some("2026-12-19T23:00:00Z".to_string());
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_23_30);
    let found = due.search_local("beta").expect("search refreshed cache");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "beta");
    assert_eq!(state.lock().unwrap().downloads, 2);
    let schedule = read_schedule(&due);
    assert_eq!(schedule.last_checked_unix, T_23_30);
    assert_eq!(schedule.latest_run_unix, Some(T_22_00 + 3600));
    assert_eq!(schedule.next_check_unix, T_00_30);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_ACTIONS);

    // One second before the new allowed time still uses the cache silently.
    let requests_before = server.requests().len();
    let early_again = MarketplaceClient::new(config(&server, &cache))
        .with_now_unix(T_00_30 - 1);
    assert_eq!(early_again.resolve("beta").expect("resolve").name, "beta");
    assert_eq!(server.requests().len(), requests_before);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn unchanged_index_keeps_local_and_stale_or_unavailable_actions_falls_back() {
    let root = common::temp_root("marketplace-schedule-fallback");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[("alpha", "https://github.com/acme/alpha")]),
        actions_status: Some(403),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_22_10);
    client.refresh().expect("refresh with Actions 403 fallback");
    let schedule = read_schedule(&client);
    assert_eq!(schedule.last_checked_unix, T_22_10);
    assert_eq!(schedule.latest_run_unix, None);
    assert_eq!(schedule.next_check_unix, T_23_30);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_LOCAL);
    assert_eq!(state.lock().unwrap().downloads, 1);
    let local_bytes = fs::read(cache.join("marketplace.json")).expect("cached index bytes");

    // Same remote blob sha with changed download body: contents comparison
    // keeps the local index and does not download again. A stale Actions run
    // timestamp falls back to next top-of-hour + 30 minutes.
    state.lock().unwrap().index_json =
        index_json(&[("beta", "https://github.com/acme/beta")]);
    state.lock().unwrap().actions_status = None;
    state.lock().unwrap().latest_run_iso = Some("2026-12-19T20:00:00Z".to_string());
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_23_30);
    let found = due.search_local("alpha").expect("search kept local index");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "alpha");
    assert_eq!(state.lock().unwrap().downloads, 1);
    assert_eq!(
        fs::read(cache.join("marketplace.json")).expect("cached index bytes"),
        local_bytes
    );
    let schedule = read_schedule(&due);
    assert_eq!(schedule.last_checked_unix, T_23_30);
    assert_eq!(schedule.latest_run_unix, None);
    assert_eq!(schedule.next_check_unix, T_00_30);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_LOCAL);
    assert!(server
        .requests()
        .iter()
        .filter(|request| request.contains("/contents/marketplace.json"))
        .count()
        >= 2);

    let requests_before = server.requests().len();
    let next = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_00_30 - 1);
    assert_eq!(next.cached_index().expect("cached index").plugins.len(), 1);
    assert_eq!(server.requests().len(), requests_before);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn offline_failure_keeps_local_cache_backs_off_and_explicit_refresh_stays_honest() {
    let root = common::temp_root("marketplace-schedule-offline");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[("alpha", "https://github.com/acme/alpha")]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let seed = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_22_10);
    seed.refresh().expect("seed refresh");
    assert_eq!(read_schedule(&seed).next_check_unix, T_23_30);

    // Explicit refresh failures stay typed and honest.
    state.lock().unwrap().contents_status = Some(500);
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_23_30);
    let explicit_error = due.refresh().expect_err("explicit refresh fails");
    assert_eq!(explicit_error.code(), "plugin.marketplace.http");
    assert_eq!(read_schedule(&due).next_check_unix, T_23_30);

    // Automatic check failure keeps the cached index usable and records an
    // offline backoff schedule for the next top-of-hour plus 30 minutes.
    let found = due.search_local("alpha").expect("offline search succeeds");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "alpha");
    let schedule = read_schedule(&due);
    assert_eq!(schedule.last_checked_unix, T_23_30);
    assert_eq!(schedule.latest_run_unix, None);
    assert_eq!(schedule.next_check_unix, T_00_30);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_OFFLINE);

    // Repeated operations before the backoff time make zero requests.
    state.lock().unwrap().contents_status = None;
    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json =
        index_json(&[("beta", "https://github.com/acme/beta")]);
    let requests_before = server.requests().len();
    let backed_off = MarketplaceClient::new(config(&server, &cache))
        .with_now_unix(T_00_30 - 1);
    assert!(backed_off.search_local("beta").expect("cached").is_empty());
    assert_eq!(server.requests().len(), requests_before);

    // A dropped network connection also falls back to the local cache.
    drop(server);
    let far = MarketplaceClient::new(
        MarketplaceConfig::new(&cache)
            .with_api_base("http://127.0.0.1:9")
            .with_raw_base("http://127.0.0.1:9"),
    )
    .with_now_unix(T_00_30);
    let found = far.search_local("alpha").expect("offline local cache");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "alpha");
    let schedule = read_schedule(&far);
    assert_eq!(schedule.last_checked_unix, T_00_30);
    assert_eq!(schedule.next_check_unix, T_00_30 + 3600);
    assert_eq!(schedule.source, SCHEDULE_SOURCE_OFFLINE);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn no_cache_preserves_typed_refresh_error_without_network() {
    let root = common::temp_root("marketplace-schedule-empty");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[("alpha", "https://github.com/acme/alpha")]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let cache = root.join("cache");
    let client = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_22_10);
    for error in [
        client.search_local("alpha").expect_err("search requires cache"),
        client.cached_index().expect_err("cached index requires cache"),
        client.resolve("alpha").expect_err("resolve requires cache"),
    ] {
        assert_eq!(error.code(), "plugin.marketplace.not_found");
        assert!(error.to_string().contains("marketplace-refresh"));
    }
    assert!(server.requests().is_empty());
    let _ = fs::remove_dir_all(root);
}

fn manifest_json() -> String {
    serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.alpha",
        "name": "Alpha",
        "type": "effect",
        "description": "Alpha effect.",
        "author": "Acme",
        "license": "MIT",
        "effect": {
            "name": "Alpha",
            "description": "Alpha effect.",
            "params": [
                { "name": "amount", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 }
            ]
        }
    })
    .to_string()
}

#[test]
fn public_marketplace_operations_trigger_lazy_refresh_when_due() {
    let root = common::temp_root("marketplace-schedule-methods");
    let state = RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[("alpha", "https://github.com/acme/alpha")]),
        manifests: BTreeMap::from([("acme/alpha".to_string(), manifest_json())]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let cache = root.join("cache");
    let seed = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_22_10);
    seed.refresh().expect("seed refresh");
    assert_eq!(state.lock().unwrap().downloads, 1);

    // cached_index at the allowed time refreshes to beta.
    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/alpha"),
        ("beta", "https://github.com/acme/beta"),
    ]);
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_23_30);
    let cached = due.cached_index().expect("cached index refresh");
    assert_eq!(cached.plugins.len(), 2);
    assert_eq!(state.lock().unwrap().downloads, 2);
    assert_eq!(read_schedule(&due).next_check_unix, T_00_30);

    // resolve at the next allowed time refreshes to gamma.
    state.lock().unwrap().sha = "cc".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/alpha"),
        ("beta", "https://github.com/acme/beta"),
        ("gamma", "https://github.com/acme/gamma"),
    ]);
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(T_00_30);
    assert_eq!(due.resolve("gamma").expect("resolve refresh").name, "gamma");
    assert_eq!(state.lock().unwrap().downloads, 3);
    assert_eq!(read_schedule(&due).next_check_unix, T_00_30 + 3600);

    // info at the next allowed time refreshes to delta and fetches metadata.
    state.lock().unwrap().sha = "dd".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/alpha"),
        ("delta", "https://github.com/acme/delta"),
    ]);
    let next = T_00_30 + 3600;
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(next);
    let info = due.info("alpha").expect("info refresh");
    assert_eq!(info.name, "alpha");
    assert_eq!(state.lock().unwrap().downloads, 4);

    // versions at the next allowed time refreshes to epsilon.
    state.lock().unwrap().sha = "ee".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("alpha", "https://github.com/acme/alpha"),
        ("epsilon", "https://github.com/acme/epsilon"),
    ]);
    let next = next + 3600;
    let due = MarketplaceClient::new(config(&server, &cache)).with_now_unix(next);
    let versions = due.versions("alpha").expect("versions refresh");
    assert_eq!(versions.name, "alpha");
    assert_eq!(state.lock().unwrap().downloads, 5);
    let _ = fs::remove_dir_all(root);
}
