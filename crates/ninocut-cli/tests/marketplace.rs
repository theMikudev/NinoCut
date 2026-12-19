//! CLI tests for the GitHub-hosted plugin marketplace using a loopback mock
//! HTTP server injected through the API/raw base environment variables.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

mod common;

#[derive(Clone)]
struct AssetSpec {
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
    assets: Vec<AssetSpec>,
}

#[derive(Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifests: BTreeMap<String, String>,
    releases: BTreeMap<String, Vec<ReleaseSpec>>,
    assets: BTreeMap<String, Vec<u8>>,
    raw_files: BTreeMap<String, Vec<u8>>,
    downloads: usize,
}

struct MockServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&str) -> (u16, Vec<u8>, &'static str) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_requests = Arc::clone(&requests);
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Accepted sockets can inherit nonblocking mode on Windows;
                        // always switch the connection to blocking reads with a timeout.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(count) => {
                                    buffer.extend_from_slice(&chunk[..count]);
                                    if buffer.windows(4).any(|window| window == b"\r\n\r\n")
                                        || buffer.len() > 64 * 1024
                                    {
                                        break;
                                    }
                                }
                                Err(error)
                                    if error.kind() == std::io::ErrorKind::Interrupted
                                        || error.kind() == std::io::ErrorKind::WouldBlock =>
                                {
                                    continue;
                                }
                                Err(_) => break,
                            }
                        }
                        let text = String::from_utf8_lossy(&buffer);
                        let request_line = text.lines().next().unwrap_or("");
                        let mut parts = request_line.split_whitespace();
                        let method = parts.next().unwrap_or("GET").to_string();
                        let target = parts.next().unwrap_or("/").to_string();
                        thread_requests
                            .lock()
                            .expect("requests")
                            .push(format!("{method} {target}"));
                        let (status, body, content_type) = handler(&target);
                        let reason = if status == 200 {
                            "OK"
                        } else if status == 404 {
                            "Not Found"
                        } else {
                            "Status"
                        };
                        let head = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.set_nodelay(true);
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&body);
                        let _ = stream.flush();
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            shutdown,
            handle: Some(handle),
            requests,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn index_json(entries: &[(&str, &str)]) -> String {
    index_json_flagged(
        &entries
            .iter()
            .map(|(name, repository)| (*name, *repository, false, false))
            .collect::<Vec<_>>(),
    )
}

fn index_json_flagged(entries: &[(&str, &str, bool, bool)]) -> String {
    serde_json::json!({
        "schema": "ninocut.marketplace-index/v1",
        "plugins": entries
            .iter()
            .map(|(name, repository, official, suite)| {
                let mut entry = serde_json::json!({
                    "name": name,
                    "repository": repository,
                });
                if *official {
                    entry["official"] = serde_json::json!(true);
                }
                if *suite {
                    entry["suite"] = serde_json::json!(true);
                }
                entry
            })
            .collect::<Vec<_>>()
    })
    .to_string()
}

fn plugin_wasm_asset(path: &str, digest: Option<String>) -> AssetSpec {
    AssetSpec {
        name: "plugin.wasm".to_string(),
        path: path.to_string(),
        digest,
        size: None,
    }
}

fn named_asset(name: &str, path: &str, digest: Option<String>) -> AssetSpec {
    AssetSpec {
        name: name.to_string(),
        path: path.to_string(),
        digest,
        size: None,
    }
}

fn sha256_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

fn manifest_json() -> String {
    serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.brightness",
        "name": "Brightness",
        "type": "effect",
        "description": "Adjusts brightness.",
        "author": "Acme",
        "license": "MIT",
        "effect": {
            "name": "Brightness",
            "description": "Adds brightness.",
            "params": [
                { "name": "brightness", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0, "description": "Offset" }
            ]
        }
    })
    .to_string()
}

fn start_remote(state: RemoteState) -> (MockServer, Arc<Mutex<RemoteState>>) {
    let state = Arc::new(Mutex::new(state));
    let handler_state = Arc::clone(&state);
    let server = MockServer::start(move |target| {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut state = handler_state.lock().expect("state");
        let base = state.base.clone();
        if path == "/api/repos/theMikudev/NinoCut/contents/marketplace.json" {
            if query != "ref=main" || state.sha.is_empty() {
                return (404, b"not found".to_vec(), "text/plain");
            }
            let body = serde_json::json!({
                "type": "file",
                "sha": state.sha,
                "download_url": format!("{base}/downloads/marketplace.json")
            })
            .to_string();
            return (200, body.into_bytes(), "application/json");
        }
        if path == "/downloads/marketplace.json" {
            state.downloads += 1;
            return (200, state.index_json.clone().into_bytes(), "application/json");
        }
        if let Some(rest) = path.strip_prefix("/raw/") {
            if let Some(repo) = rest.strip_suffix("/HEAD/marketplace.json") {
                if let Some(manifest) = state.manifests.get(repo) {
                    return (200, manifest.clone().into_bytes(), "application/json");
                }
            }
            if let Some(bytes) = state.raw_files.get(rest) {
                return (200, bytes.clone(), "text/plain; charset=utf-8");
            }
            return (404, b"not found".to_vec(), "text/plain");
        }
        if let Some(rest) = path.strip_prefix("/api/repos/") {
            if let Some(repo) = rest.strip_suffix("/releases") {
                let page = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("page="))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                let specs = state.releases.get(repo).cloned().unwrap_or_default();
                let mut items = Vec::new();
                if page == 1 {
                    for spec in &specs {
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
                return (
                    200,
                    serde_json::to_string(&items).expect("releases json").into_bytes(),
                    "application/json",
                );
            }
        }
        if let Some(asset) = path.strip_prefix("/assets/") {
            if let Some(bytes) = state.assets.get(asset) {
                return (200, bytes.clone(), "application/octet-stream");
            }
        }
        (404, b"not found".to_vec(), "text/plain")
    });
    state.lock().expect("state").base = server.base_url();
    (server, state)
}

fn unique_root(label: &str) -> PathBuf {
    common::unique_root(label)
}

fn run_command(
    args: &[&str],
    envs: &[(&str, String)],
) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run ninocut")
}

fn setup_state(wasm_v1: &[u8], wasm_v2: &[u8]) -> RemoteState {
    let digest_v2 = sha256_digest(wasm_v2);
    RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
        )]),
        manifests: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            manifest_json(),
        )]),
        releases: BTreeMap::from([(
            "acme/ninocut-brightness".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![plugin_wasm_asset("v1.wasm", None)],
                },
                ReleaseSpec {
                    tag: "v1.1.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![plugin_wasm_asset("v2.wasm", Some(digest_v2))],
                },
                ReleaseSpec {
                    tag: "v2.0.0-beta.1".to_string(),
                    draft: false,
                    prerelease: true,
                    assets: vec![plugin_wasm_asset("v1.wasm", None)],
                },
                ReleaseSpec {
                    tag: "v1.2.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![named_asset("notes.txt", "v1.wasm", None)],
                },
                ReleaseSpec {
                    tag: "1.3.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![plugin_wasm_asset("v1.wasm", None)],
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("v1.wasm".to_string(), wasm_v1.to_vec()),
            ("v2.wasm".to_string(), wasm_v2.to_vec()),
        ]),
        ..RemoteState::default()
    }
}

#[test]
fn marketplace_cli_refresh_search_info_versions_install_update_and_legacy_publish() {
    let root = unique_root("cli-marketplace");
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let wasm_v1 = b"\0asm\x01\0\0\0v1".to_vec();
    let wasm_v2 = b"\0asm\x01\0\0\0v2".to_vec();
    let state = setup_state(&wasm_v1, &wasm_v2);
    let (server, state) = start_remote(state);
    let envs = [
        (
            "NINOCUT_GITHUB_API_BASE",
            format!("{}/api", server.base_url()),
        ),
        (
            "NINOCUT_GITHUB_RAW_BASE",
            format!("{}/raw", server.base_url()),
        ),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];

    let refresh = run_command(
        &["plugin", "marketplace-refresh", "--json"],
        &envs,
    );
    assert!(
        refresh.status.success(),
        "refresh failed: stdout={} stderr={}",
        String::from_utf8_lossy(&refresh.stdout),
        String::from_utf8_lossy(&refresh.stderr)
    );
    let value = common::json(&refresh);
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "plugin.marketplace-refresh");
    assert_eq!(value["data"]["changed"], true);
    assert_eq!(value["data"]["unchanged"], false);
    assert_eq!(value["data"]["plugins"], 1);
    assert_eq!(value["data"]["repository"], "theMikudev/NinoCut");
    assert_eq!(value["data"]["ref"], "main");
    assert_eq!(state.lock().unwrap().downloads, 1);

    let unchanged = run_command(
        &[
            "plugin",
            "marketplace-refresh",
            "--cache",
            cache.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(unchanged.status.success());
    let value = common::json(&unchanged);
    assert_eq!(value["data"]["changed"], false);
    assert_eq!(value["data"]["unchanged"], true);
    assert_eq!(state.lock().unwrap().downloads, 1);

    // Change the remote sha/index and refresh again.
    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("brightness", "https://github.com/acme/ninocut-brightness"),
        ("contrast", "https://github.com/acme/ninocut-contrast"),
    ]);
    let changed = run_command(&["plugin", "marketplace-refresh", "--json"], &envs);
    assert!(changed.status.success());
    let value = common::json(&changed);
    assert_eq!(value["data"]["changed"], true);
    assert_eq!(value["data"]["plugins"], 2);
    assert_eq!(state.lock().unwrap().downloads, 2);

    // Local search reads only the cache and performs no network request.
    let requests_before = server.requests().len();
    let search = run_command(&["plugin", "search", "BRIGHT", "--json"], &envs);
    assert!(search.status.success());
    let value = common::json(&search);
    assert_eq!(value["command"], "plugin.search");
    assert_eq!(value["data"]["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(value["data"]["plugins"][0]["name"], "brightness");
    assert_eq!(
        value["data"]["plugins"][0]["repository"],
        "https://github.com/acme/ninocut-brightness"
    );
    assert_eq!(value["data"]["plugins"][0]["official"], false);
    assert_eq!(value["data"]["plugins"][0]["suite"], false);
    assert_eq!(server.requests().len(), requests_before);

    let missing_cache = run_command(
        &[
            "plugin",
            "search",
            "brightness",
            "--cache",
            root.join("missing").to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(!missing_cache.status.success());
    let value = common::json(&missing_cache);
    assert_eq!(value["error"]["code"], "not_found");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("marketplace-refresh"));

    let info = run_command(
        &[
            "plugin",
            "marketplace-info",
            "acme/ninocut-brightness",
            "--json",
        ],
        &envs,
    );
    assert!(
        info.status.success(),
        "info failed: {}",
        String::from_utf8_lossy(&info.stdout)
    );
    let value = common::json(&info);
    assert_eq!(value["command"], "plugin.marketplace-info");
    assert_eq!(value["data"]["kind"], "effect");
    assert_eq!(value["data"]["official"], false);
    assert_eq!(value["data"]["suite"], false);
    assert_eq!(value["data"]["manifest"]["id"], "com.example.brightness");
    assert_eq!(value["data"]["manifest"]["type"], "effect");
    assert!(value["data"].get("suite_metadata").is_none());
    assert_eq!(
        value["data"]["repository"],
        "https://github.com/acme/ninocut-brightness"
    );
    assert_eq!(value["data"]["owner"], "acme");
    assert!(server
        .requests()
        .iter()
        .any(|request| request == "GET /raw/acme/ninocut-brightness/HEAD/marketplace.json"));

    let versions = run_command(
        &["plugin", "marketplace-versions", "brightness", "--json"],
        &envs,
    );
    assert!(versions.status.success());
    let value = common::json(&versions);
    assert_eq!(value["command"], "plugin.marketplace-versions");
    let tags: Vec<&str> = value["data"]["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["tag"].as_str().unwrap())
        .collect();
    assert_eq!(tags, vec!["v2.0.0-beta.1", "v1.1.0", "v1.0.0"]);
    assert_eq!(value["data"]["versions"][0]["prerelease"], true);
    assert_eq!(value["data"]["versions"][1]["latest"], true);
    assert_eq!(value["data"]["versions"][2]["latest"], false);
    assert!(value["data"]["versions"][1]["size"].is_number());
    assert!(value["data"]["versions"][1]["assets"].is_array());

    let install = run_command(
        &[
            "plugin",
            "marketplace-install",
            "brightness",
            "--cache",
            cache.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(
        install.status.success(),
        "install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    assert_eq!(value["command"], "plugin.marketplace-install");
    assert_eq!(value["data"]["id"], "com.example.brightness");
    assert_eq!(value["data"]["version"], "1.1.0");
    assert_eq!(value["data"]["tag"], "v1.1.0");
    assert_eq!(
        value["data"]["repository"],
        "https://github.com/acme/ninocut-brightness"
    );
    assert_eq!(
        value["data"]["checksum"],
        ninocut_plugins::blake3_hex(&wasm_v2)
    );
    assert_eq!(value["data"]["enabled"], true);
    assert!(plugin_root
        .join("plugins")
        .join("com.example.brightness")
        .join("plugin.wasm")
        .is_file());

    let disable = run_command(
        &["plugin", "disable", "com.example.brightness", "--json"],
        &envs,
    );
    assert!(disable.status.success());

    let update = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.brightness",
            "--version",
            "v1.0.0",
            "--json",
        ],
        &envs,
    );
    assert!(
        update.status.success(),
        "update failed: stdout={} stderr={}",
        String::from_utf8_lossy(&update.stdout),
        String::from_utf8_lossy(&update.stderr)
    );
    let value = common::json(&update);
    assert_eq!(value["command"], "plugin.marketplace-update");
    assert_eq!(value["data"]["version"], "1.0.0");
    assert_eq!(value["data"]["tag"], "v1.0.0");
    assert_eq!(value["data"]["enabled"], false);
    assert_eq!(
        value["data"]["checksum"],
        ninocut_plugins::blake3_hex(&wasm_v1)
    );

    // Update failure keeps old installation intact.
    state
        .lock()
        .unwrap()
        .releases
        .get_mut("acme/ninocut-brightness")
        .expect("releases")
        [1]
        .assets[0]
        .digest = Some(format!("sha256:{}", "00".repeat(32)));
    let failed = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.brightness",
            "--version",
            "v1.1.0",
            "--json",
        ],
        &envs,
    );
    assert!(!failed.status.success());
    let value = common::json(&failed);
    assert_eq!(value["ok"], false);
    let list = run_command(&["plugin", "list", "--json"], &envs);
    let value = common::json(&list);
    assert_eq!(value["data"][0]["version"], "1.0.0");
    assert_eq!(value["data"][0]["enabled"], false);

    // Legacy publish invocation returns a typed not_implemented error.
    let legacy = run_command(&["plugin", "marketplace-publish", "--json"], &envs);
    assert_eq!(legacy.status.code(), Some(10));
    let value = common::json(&legacy);
    assert_eq!(value["ok"], false);
    assert_eq!(value["command"], "plugin.marketplace-publish");
    assert_eq!(value["error"]["code"], "not_implemented");
    let legacy_args = run_command(
        &[
            "plugin",
            "marketplace-publish",
            "manifest.json",
            "plugin.wasm",
            "index.json",
            "--key-id",
            "key",
            "--signing-key",
            &"07".repeat(32),
            "--json",
        ],
        &envs,
    );
    assert_eq!(legacy_args.status.code(), Some(10));
    let value = common::json(&legacy_args);
    assert_eq!(value["error"]["code"], "not_implemented");

    let _ = std::fs::remove_dir_all(root);
}

fn force_marketplace_schedule_due(cache: &std::path::Path) {
    let schedule_path = cache.join("schedule.json");
    let raw = std::fs::read_to_string(&schedule_path).expect("read schedule");
    let mut schedule: Value = serde_json::from_str(&raw).expect("schedule json");
    schedule["last_checked_unix"] = serde_json::json!(0);
    schedule["next_check_unix"] = serde_json::json!(0);
    std::fs::write(
        &schedule_path,
        serde_json::to_vec_pretty(&schedule).expect("encode schedule"),
    )
    .expect("write schedule");
}

#[test]
fn marketplace_cli_lazily_refreshes_when_due_and_falls_back_offline() {
    let root = unique_root("cli-marketplace-schedule");
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let wasm_v1 = b"\0asm\x01\0\0\0v1".to_vec();
    let wasm_v2 = b"\0asm\x01\0\0\0v2".to_vec();
    let state = setup_state(&wasm_v1, &wasm_v2);
    let (server, state) = start_remote(state);
    let envs = [
        (
            "NINOCUT_GITHUB_API_BASE",
            format!("{}/api", server.base_url()),
        ),
        (
            "NINOCUT_GITHUB_RAW_BASE",
            format!("{}/raw", server.base_url()),
        ),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];

    let refresh = run_command(&["plugin", "marketplace-refresh", "--json"], &envs);
    assert!(refresh.status.success());
    assert_eq!(state.lock().unwrap().downloads, 1);
    assert!(cache.join("schedule.json").is_file());
    let schedule: Value = serde_json::from_slice(
        &std::fs::read(cache.join("schedule.json")).expect("read schedule"),
    )
    .expect("schedule json");
    assert_eq!(schedule["schema"], "ninocut.marketplace-schedule/v1");
    assert_eq!(schedule["source"], "local-fallback");
    assert!(schedule["next_check_unix"].as_i64().unwrap() > schedule["last_checked_unix"].as_i64().unwrap());

    // Within the schedule buffer, search uses the cache without any request.
    state.lock().unwrap().sha = "bb".repeat(20);
    state.lock().unwrap().index_json = index_json(&[
        ("brightness", "https://github.com/acme/ninocut-brightness"),
        ("contrast", "https://github.com/acme/ninocut-contrast"),
    ]);
    let requests_before = server.requests().len();
    let cached_search = run_command(&["plugin", "search", "contrast", "--json"], &envs);
    assert!(cached_search.status.success());
    let value = common::json(&cached_search);
    assert_eq!(value["data"]["plugins"].as_array().unwrap().len(), 0);
    assert_eq!(server.requests().len(), requests_before);
    assert_eq!(state.lock().unwrap().downloads, 1);

    // Once the schedule is due, a plain search lazily refreshes the index.
    force_marketplace_schedule_due(&cache);
    let lazy_search = run_command(&["plugin", "search", "contrast", "--json"], &envs);
    assert!(
        lazy_search.status.success(),
        "lazy search failed: stdout={} stderr={}",
        String::from_utf8_lossy(&lazy_search.stdout),
        String::from_utf8_lossy(&lazy_search.stderr)
    );
    let value = common::json(&lazy_search);
    let plugins = value["data"]["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0]["name"], "contrast");
    assert_eq!(state.lock().unwrap().downloads, 2);

    // Explicit refresh failures stay honest while cached operations fall back
    // to the local index when the network is unreachable.
    force_marketplace_schedule_due(&cache);
    let offline_envs = [
        ("NINOCUT_GITHUB_API_BASE", "http://127.0.0.1:9".to_string()),
        ("NINOCUT_GITHUB_RAW_BASE", "http://127.0.0.1:9".to_string()),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];
    let offline_refresh = run_command(
        &["plugin", "marketplace-refresh", "--json"],
        &offline_envs,
    );
    assert!(!offline_refresh.status.success());
    let value = common::json(&offline_refresh);
    assert_eq!(value["error"]["code"], "io");

    let offline_search = run_command(&["plugin", "search", "contrast", "--json"], &offline_envs);
    assert!(
        offline_search.status.success(),
        "offline search failed: stdout={} stderr={}",
        String::from_utf8_lossy(&offline_search.stdout),
        String::from_utf8_lossy(&offline_search.stderr)
    );
    let value = common::json(&offline_search);
    assert_eq!(value["data"]["plugins"].as_array().unwrap().len(), 1);
    let schedule: Value = serde_json::from_slice(
        &std::fs::read(cache.join("schedule.json")).expect("read schedule"),
    )
    .expect("schedule json");
    assert_eq!(schedule["source"], "offline-fallback");

    let _ = std::fs::remove_dir_all(root);
}


fn suite_manifest_json() -> String {
    let brightness: Value =
        serde_json::from_str(&manifest_json()).expect("brightness manifest value");
    let contrast = serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.contrast",
        "name": "Contrast",
        "type": "effect",
        "description": "Adjusts contrast.",
        "author": "theMikudev",
        "license": "MIT",
        "effect": {
            "name": "Contrast",
            "description": "Adjusts contrast around mid-gray.",
            "params": [
                { "name": "contrast", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0, "description": "Multiplier" }
            ]
        }
    });
    let glow = serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.glow",
        "name": "Glow",
        "type": "effect",
        "description": "Adds glow.",
        "author": "theMikudev",
        "license": "MIT",
        "effect": {
            "name": "Glow",
            "description": "Adds deterministic glow.",
            "params": []
        }
    });
    serde_json::json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "NinoCut MainFX",
        "description": "Official NinoCut effect suite.",
        "author": "theMikudev",
        "license": "MIT",
        "plugins": [
            { "asset": "brightness.wasm", "manifest": brightness },
            { "manifest": contrast },
            { "asset": "glow.wasm", "manifest": glow }
        ]
    })
    .to_string()
}

#[test]
fn marketplace_cli_supports_official_suite_flows_and_plugin_selector() {
    let root = unique_root("cli-suite");
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let wasm_v1 = b"\0asm\x01\0\0\0suite-v1".to_vec();
    let wasm_v2 = b"\0asm\x01\0\0\0suite-v2".to_vec();
    let bad_digest = format!("sha256:{}", "00".repeat(32));
    let suite_repo = "theMikudev/NinoCut-MainFX";
    let state = RemoteState {
        sha: "cc".repeat(20),
        index_json: index_json_flagged(&[
            (
                "NinoCut-MainFX",
                "https://github.com/theMikudev/NinoCut-MainFX",
                true,
                true,
            ),
            (
                "brightness",
                "https://github.com/acme/ninocut-brightness",
                false,
                false,
            ),
        ]),
        manifests: BTreeMap::from([
            (suite_repo.to_string(), suite_manifest_json()),
            ("acme/ninocut-brightness".to_string(), manifest_json()),
        ]),
        releases: BTreeMap::from([
            (
                suite_repo.to_string(),
                vec![
                    ReleaseSpec {
                        tag: "v1.0.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![
                            named_asset("brightness.wasm", "suite-v1.wasm", None),
                            named_asset(
                                "com.example.contrast.wasm",
                                "suite-v1.wasm",
                                None,
                            ),
                            named_asset("glow.wasm", "suite-v1.wasm", None),
                        ],
                    },
                    ReleaseSpec {
                        tag: "v1.1.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![named_asset(
                            "brightness.wasm",
                            "suite-v2.wasm",
                            Some(sha256_digest(&wasm_v2)),
                        )],
                    },
                    ReleaseSpec {
                        tag: "v2.0.0-beta.1".to_string(),
                        draft: false,
                        prerelease: true,
                        assets: vec![named_asset(
                            "brightness.wasm",
                            "suite-v1.wasm",
                            None,
                        )],
                    },
                    ReleaseSpec {
                        tag: "v1.2.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![named_asset("other.wasm", "suite-v1.wasm", None)],
                    },
                    ReleaseSpec {
                        tag: "v0.8.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![named_asset(
                            "brightness.wasm",
                            "suite-v1.wasm",
                            Some(bad_digest),
                        )],
                    },
                ],
            ),
            (
                "acme/ninocut-brightness".to_string(),
                vec![
                    ReleaseSpec {
                        tag: "v1.0.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![plugin_wasm_asset("suite-v1.wasm", None)],
                    },
                    ReleaseSpec {
                        tag: "v1.1.0".to_string(),
                        draft: false,
                        prerelease: false,
                        assets: vec![plugin_wasm_asset("suite-v2.wasm", None)],
                    },
                ],
            ),
        ]),
        assets: BTreeMap::from([
            ("suite-v1.wasm".to_string(), wasm_v1.clone()),
            ("suite-v2.wasm".to_string(), wasm_v2.clone()),
        ]),
        ..RemoteState::default()
    };
    let (server, _state) = start_remote(state);
    let envs = [
        (
            "NINOCUT_GITHUB_API_BASE",
            format!("{}/api", server.base_url()),
        ),
        (
            "NINOCUT_GITHUB_RAW_BASE",
            format!("{}/raw", server.base_url()),
        ),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];

    let refresh = run_command(&["plugin", "marketplace-refresh", "--json"], &envs);
    assert!(
        refresh.status.success(),
        "refresh failed: {}",
        String::from_utf8_lossy(&refresh.stdout)
    );
    let value = common::json(&refresh);
    assert_eq!(value["data"]["plugins"], 2);

    let search = run_command(&["plugin", "search", "NinoCut-MainFX", "--json"], &envs);
    assert!(search.status.success());
    let value = common::json(&search);
    assert_eq!(value["data"]["plugins"][0]["official"], true);
    assert_eq!(value["data"]["plugins"][0]["suite"], true);
    let search_single = run_command(&["plugin", "search", "acme/ninocut-brightness", "--json"], &envs);
    assert!(search_single.status.success());
    let value = common::json(&search_single);
    assert_eq!(value["data"]["plugins"][0]["official"], false);
    assert_eq!(value["data"]["plugins"][0]["suite"], false);

    let info = run_command(
        &["plugin", "marketplace-info", "NinoCut-MainFX", "--json"],
        &envs,
    );
    assert!(
        info.status.success(),
        "suite info failed: {}",
        String::from_utf8_lossy(&info.stdout)
    );
    let value = common::json(&info);
    assert_eq!(value["command"], "plugin.marketplace-info");
    assert_eq!(value["data"]["kind"], "suite");
    assert_eq!(value["data"]["official"], true);
    assert_eq!(value["data"]["suite"], true);
    assert!(value["data"].get("manifest").is_none());
    assert_eq!(value["data"]["suite_metadata"]["name"], "NinoCut MainFX");
    assert_eq!(
        value["data"]["suite_metadata"]["description"],
        "Official NinoCut effect suite."
    );
    let plugins = value["data"]["suite_metadata"]["plugins"]
        .as_array()
        .expect("suite plugins");
    assert_eq!(plugins.len(), 3);
    assert_eq!(plugins[0]["id"], "com.example.brightness");
    assert_eq!(plugins[0]["name"], "Brightness");
    assert_eq!(plugins[0]["effect"], "Brightness");
    assert_eq!(plugins[0]["params"][0]["name"], "brightness");
    assert_eq!(plugins[0]["asset"], "brightness.wasm");
    assert_eq!(plugins[1]["id"], "com.example.contrast");
    assert_eq!(plugins[1]["asset"], "com.example.contrast.wasm");
    assert_eq!(plugins[2]["asset"], "glow.wasm");

    let versions = run_command(
        &["plugin", "marketplace-versions", "NinoCut-MainFX", "--json"],
        &envs,
    );
    assert!(versions.status.success());
    let value = common::json(&versions);
    assert_eq!(value["data"]["kind"], "suite");
    assert_eq!(value["data"]["official"], true);
    assert_eq!(value["data"]["suite"], true);
    let tags: Vec<&str> = value["data"]["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["tag"].as_str().unwrap())
        .collect();
    assert_eq!(
        tags,
        vec!["v2.0.0-beta.1", "v1.1.0", "v1.0.0", "v0.8.0"]
    );
    assert_eq!(value["data"]["versions"][0]["prerelease"], true);
    assert_eq!(value["data"]["versions"][1]["latest"], true);
    assert_eq!(value["data"]["versions"][2]["latest"], false);
    assert_eq!(value["data"]["versions"][2]["assets"].as_array().unwrap().len(), 3);

    let single_reject = run_command(
        &[
            "plugin",
            "marketplace-install",
            "brightness",
            "--plugin",
            "com.example.brightness",
            "--json",
        ],
        &envs,
    );
    assert!(!single_reject.status.success());
    let value = common::json(&single_reject);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"].as_str().unwrap().contains("--plugin"));

    let missing_plugin = run_command(
        &[
            "plugin",
            "marketplace-install",
            "NinoCut-MainFX",
            "--json",
        ],
        &envs,
    );
    assert!(!missing_plugin.status.success());
    let value = common::json(&missing_plugin);
    assert_eq!(value["error"]["code"], "invalid_argument");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("--plugin"));
    assert!(message.contains("com.example.brightness"));
    assert!(message.contains("com.example.contrast"));

    let unknown_plugin = run_command(
        &[
            "plugin",
            "marketplace-install",
            "NinoCut-MainFX",
            "--plugin",
            "missing.effect",
            "--json",
        ],
        &envs,
    );
    assert!(!unknown_plugin.status.success());
    let value = common::json(&unknown_plugin);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("com.example.brightness"));

    let missing_asset = run_command(
        &[
            "plugin",
            "marketplace-install",
            "NinoCut-MainFX",
            "--plugin",
            "com.example.contrast",
            "--json",
        ],
        &envs,
    );
    assert!(!missing_asset.status.success());
    let value = common::json(&missing_asset);
    assert_eq!(value["error"]["code"], "not_found");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("com.example.contrast.wasm"));
    assert!(message.contains("v1.1.0"));

    let install = run_command(
        &[
            "plugin",
            "marketplace-install",
            "NinoCut-MainFX",
            "--plugin",
            "com.example.brightness",
            "--json",
        ],
        &envs,
    );
    assert!(
        install.status.success(),
        "suite install failed: {}",
        String::from_utf8_lossy(&install.stdout)
    );
    let value = common::json(&install);
    assert_eq!(value["command"], "plugin.marketplace-install");
    assert_eq!(value["data"]["id"], "com.example.brightness");
    assert_eq!(value["data"]["version"], "1.1.0");
    assert_eq!(value["data"]["tag"], "v1.1.0");
    assert_eq!(
        value["data"]["repository"],
        "https://github.com/theMikudev/NinoCut-MainFX"
    );
    assert_eq!(value["data"]["asset"], "brightness.wasm");
    assert_eq!(
        value["data"]["checksum"],
        ninocut_plugins::blake3_hex(&wasm_v2)
    );
    assert_eq!(value["data"]["enabled"], true);

    let disable = run_command(
        &["plugin", "disable", "com.example.brightness", "--json"],
        &envs,
    );
    assert!(disable.status.success());
    let update = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.brightness",
            "--version",
            "v1.0.0",
            "--json",
        ],
        &envs,
    );
    assert!(
        update.status.success(),
        "suite update failed: {}",
        String::from_utf8_lossy(&update.stdout)
    );
    let value = common::json(&update);
    assert_eq!(value["data"]["version"], "1.0.0");
    assert_eq!(value["data"]["tag"], "v1.0.0");
    assert_eq!(value["data"]["asset"], "brightness.wasm");
    assert_eq!(value["data"]["enabled"], false);
    assert_eq!(
        value["data"]["checksum"],
        ninocut_plugins::blake3_hex(&wasm_v1)
    );

    let failed = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.brightness",
            "--version",
            "v0.8.0",
            "--json",
        ],
        &envs,
    );
    assert!(!failed.status.success());
    let value = common::json(&failed);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("SHA-256"));
    let list = run_command(&["plugin", "list", "--json"], &envs);
    let value = common::json(&list);
    let brightness = value["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|plugin| plugin["id"] == "com.example.brightness")
        .expect("brightness listed");
    assert_eq!(brightness["version"], "1.0.0");
    assert_eq!(brightness["enabled"], false);
    assert_eq!(brightness["asset"], "brightness.wasm");

    let contrast_install = run_command(
        &[
            "plugin",
            "marketplace-install",
            "NinoCut-MainFX",
            "--version",
            "v1.0.0",
            "--plugin",
            "com.example.contrast",
            "--json",
        ],
        &envs,
    );
    assert!(
        contrast_install.status.success(),
        "contrast install failed: {}",
        String::from_utf8_lossy(&contrast_install.stdout)
    );
    let value = common::json(&contrast_install);
    assert_eq!(value["data"]["id"], "com.example.contrast");
    assert_eq!(value["data"]["version"], "1.0.0");
    assert_eq!(value["data"]["asset"], "com.example.contrast.wasm");

    let enable = run_command(
        &["plugin", "enable", "com.example.brightness", "--json"],
        &envs,
    );
    assert!(enable.status.success());
    let update_latest = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.brightness",
            "--json",
        ],
        &envs,
    );
    assert!(update_latest.status.success());
    let value = common::json(&update_latest);
    assert_eq!(value["data"]["version"], "1.1.0");
    assert_eq!(value["data"]["asset"], "brightness.wasm");
    assert_eq!(value["data"]["enabled"], true);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn capabilities_expose_suite_plugin_flag_and_classification() {
    let output = run_command(&["capabilities", "--json"], &[]);
    assert!(output.status.success());
    let value = common::json(&output);
    let commands = value["data"].as_array().expect("capabilities");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    let install = find("plugin.marketplace-install");
    assert_eq!(install["implemented"], true);
    assert_eq!(install["requires_session"], false);
    assert_eq!(install["mutating"], true);
    let flags = install["flags"].as_array().expect("flags");
    let plugin_flag = flags
        .iter()
        .find(|flag| flag["long"] == "plugin")
        .expect("--plugin flag metadata");
    assert_eq!(plugin_flag["takes_value"], true);
    assert_eq!(plugin_flag["required"], false);
    assert_eq!(plugin_flag["value_name"], "ID");
    assert!(plugin_flag["help"]
        .as_str()
        .is_some_and(|help| help.contains("Suite plugin")));
    let info = find("plugin.marketplace-info");
    assert_eq!(info["requires_session"], false);
    let search = find("plugin.search");
    assert_eq!(search["requires_session"], false);
    assert_eq!(search["mutating"], false);
}


fn v3_manifest_json(id: &str, name: &str, skills: &[&str]) -> String {
    serde_json::json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": name,
        "type": "effect",
        "author": "theMikudev",
        "license": "MIT",
        "skills": skills,
        "effect": {
            "name": name,
            "description": "Official suite fixture effect",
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
    .to_string()
}

fn official_suite_state(glow_wasm: &[u8], brightness_wasm: &[u8]) -> RemoteState {
    let glow = v3_manifest_json("com.example.glow", "Glow", &["SKILL.md"]);
    let brightness = v3_manifest_json(
        "com.example.brightness",
        "Brightness",
        &["skills/ui/SKILL.md"],
    );
    let suite = serde_json::json!({
        "schema": "ninocut.plugin-suite/v1",
        "name": "NinoCut MainFX",
        "description": "Official effect suite",
        "author": "theMikudev",
        "license": "MIT",
        "plugins": [
            {
                "asset": "glow.wasm",
                "path": "plugins/glow",
                "manifest": serde_json::from_str::<Value>(&glow).unwrap()
            },
            {
                "asset": "brightness.wasm",
                "path": "plugins/brightness",
                "manifest": serde_json::from_str::<Value>(&brightness).unwrap()
            }
        ]
    })
    .to_string();
    let digest_glow = sha256_digest(glow_wasm);
    let digest_brightness = sha256_digest(brightness_wasm);
    RemoteState {
        sha: "cc".repeat(20),
        index_json: index_json_flagged(&[(
            "NinoCut-MainFX",
            "https://github.com/theMikudev/NinoCut-MainFX",
            true,
            true,
        )]),
        manifests: BTreeMap::from([("theMikudev/NinoCut-MainFX".to_string(), suite)]),
        releases: BTreeMap::from([(
            "theMikudev/NinoCut-MainFX".to_string(),
            vec![ReleaseSpec {
                tag: "v1.0.0".to_string(),
                draft: false,
                prerelease: false,
                assets: vec![
                    named_asset("glow.wasm", "glow-1.wasm", Some(digest_glow)),
                    named_asset(
                        "brightness.wasm",
                        "brightness-1.wasm",
                        Some(digest_brightness),
                    ),
                ],
            }],
        )]),
        assets: BTreeMap::from([
            ("glow-1.wasm".to_string(), glow_wasm.to_vec()),
            ("brightness-1.wasm".to_string(), brightness_wasm.to_vec()),
        ]),
        raw_files: BTreeMap::from([
            (
                "theMikudev/NinoCut-MainFX/v1.0.0/plugins/glow/SKILL.md".to_string(),
                b"# Glow skill\n".to_vec(),
            ),
            (
                "theMikudev/NinoCut-MainFX/v1.0.0/plugins/brightness/skills/ui/SKILL.md"
                    .to_string(),
                b"# Brightness skill\n".to_vec(),
            ),
        ]),
        ..RemoteState::default()
    }
}

#[test]
fn plugin_install_official_dry_run_installs_with_skills_and_is_idempotent() {
    let root = unique_root("cli-official-suite");
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let glow_wasm = b"\0asm\x01\0\0\0glow".to_vec();
    let brightness_wasm = b"\0asm\x01\0\0\0brightness".to_vec();
    let expected_total = (glow_wasm.len() + brightness_wasm.len()) as u64;
    let state = official_suite_state(&glow_wasm, &brightness_wasm);
    let (server, _state) = start_remote(state);
    let envs = [
        (
            "NINOCUT_GITHUB_API_BASE",
            format!("{}/api", server.base_url()),
        ),
        (
            "NINOCUT_GITHUB_RAW_BASE",
            format!("{}/raw", server.base_url()),
        ),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];

    let dry_run = run_command(&["plugin", "install-official", "--dry-run", "--json"], &envs);
    assert!(
        dry_run.status.success(),
        "install-official dry-run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&dry_run.stdout),
        String::from_utf8_lossy(&dry_run.stderr)
    );
    let value = common::json(&dry_run);
    assert_eq!(value["command"], "plugin.install-official");
    let data = common::ok(&value);
    assert_eq!(data["dry_run"], true);
    assert_eq!(data["target"], "NinoCut-MainFX");
    assert_eq!(data["repository"], "https://github.com/theMikudev/NinoCut-MainFX");
    assert_eq!(data["official"], true);
    assert_eq!(data["suite"], true);
    assert_eq!(data["release_tag"], "v1.0.0");
    assert_eq!(data["official_plugins"], 2);
    assert_eq!(data["available_plugins"], 2);
    assert_eq!(data["missing_plugins"], 0);
    assert_eq!(data["local_plugins"], 0);
    assert_eq!(data["local_matching_installed"], 0);
    assert_eq!(data["total_bytes"], expected_total);
    assert_eq!(data["downloaded_bytes"], 0);
    assert_eq!(data["counts"]["planned"], 2);
    assert_eq!(data["counts"]["installed"], 0);
    assert_eq!(data["counts"]["failed"], 0);
    assert_eq!(data["plugins"][0]["status"], "planned");
    assert_eq!(data["plugins"][1]["status"], "planned");
    assert!(!plugin_root.join("plugins").join("com.example.glow").exists());

    let install = run_command(&["plugin", "install-official", "--json"], &envs);
    assert!(
        install.status.success(),
        "install-official failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    assert_eq!(value["command"], "plugin.install-official");
    let data = common::ok(&value);
    assert_eq!(data["dry_run"], false);
    assert_eq!(data["counts"]["installed"], 2);
    assert_eq!(data["counts"]["updated"], 0);
    assert_eq!(data["counts"]["skipped"], 0);
    assert_eq!(data["counts"]["failed"], 0);
    assert_eq!(data["downloaded_bytes"], expected_total);
    assert_eq!(data["local_plugins"], 0);
    assert_eq!(data["local_matching_installed"], 0);
    let glow_dir = plugin_root.join("plugins").join("com.example.glow");
    let brightness_dir = plugin_root
        .join("plugins")
        .join("com.example.brightness");
    assert!(glow_dir.join("plugin.wasm").is_file());
    assert!(brightness_dir.join("plugin.wasm").is_file());
    assert_eq!(
        std::fs::read_to_string(glow_dir.join("SKILL.md")).unwrap(),
        "# Glow skill\n"
    );
    assert_eq!(
        std::fs::read_to_string(brightness_dir.join("skills").join("ui").join("SKILL.md"))
            .unwrap(),
        "# Brightness skill\n"
    );
    let list = run_command(&["plugin", "list", "--json"], &envs);
    assert!(list.status.success());
    let value = common::json(&list);
    let plugins = value["data"].as_array().expect("plugin list");
    assert_eq!(plugins.len(), 2);
    let glow = plugins
        .iter()
        .find(|plugin| plugin["id"] == "com.example.glow")
        .expect("glow installed");
    assert_eq!(glow["skills"], serde_json::json!(["SKILL.md"]));
    let brightness = plugins
        .iter()
        .find(|plugin| plugin["id"] == "com.example.brightness")
        .expect("brightness installed");
    assert_eq!(
        brightness["skills"],
        serde_json::json!(["skills/ui/SKILL.md"])
    );

    let repeat = run_command(&["plugin", "install-official", "--json"], &envs);
    assert!(repeat.status.success());
    let value = common::json(&repeat);
    let data = common::ok(&value);
    assert_eq!(data["counts"]["installed"], 0);
    assert_eq!(data["counts"]["updated"], 0);
    assert_eq!(data["counts"]["skipped"], 2);
    assert_eq!(data["counts"]["failed"], 0);
    assert_eq!(data["downloaded_bytes"], 0);
    assert_eq!(data["local_plugins"], 2);
    assert_eq!(data["local_matching_installed"], 2);
    assert_eq!(data["plugins"][0]["status"], "skipped");
    assert_eq!(data["plugins"][1]["status"], "skipped");

    let alias = run_command(&["plugin", "official-install", "--dry-run", "--json"], &envs);
    assert!(
        alias.status.success(),
        "official-install alias failed: {}",
        String::from_utf8_lossy(&alias.stdout)
    );
    let value = common::json(&alias);
    assert_eq!(value["command"], "plugin.install-official");
    assert_eq!(value["data"]["dry_run"], true);
    assert_eq!(value["data"]["counts"]["planned"], 2);

    let _ = std::fs::remove_dir_all(root);
}

fn ncx_package_bytes(manifest: &str, version: &str, wasm: &[u8]) -> Vec<u8> {
    let manifest: Value = serde_json::from_str(manifest).expect("manifest JSON");
    let wrapper = serde_json::json!({
        "schema": "ninocut.plugin-package/v1",
        "version": version,
        "effect_version": version,
        "plugin": manifest,
        "effect_wasm": {
            "size": wasm.len(),
            "blake3": ninocut_plugins::blake3_hex(wasm),
            "sha256": ninocut_plugins::sha256_hex(wasm)
        }
    })
    .to_string();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    writer
        .start_file("manifest.json", options)
        .expect("manifest entry");
    writer.write_all(wrapper.as_bytes()).expect("manifest write");
    writer
        .start_file("effect.wasm", options)
        .expect("wasm entry");
    writer.write_all(wasm).expect("wasm write");
    writer
        .start_file("README.md", options)
        .expect("readme entry");
    writer
        .write_all(b"# NCX CLI Marketplace\n")
        .expect("readme write");
    if manifest["skills"]
        .as_array()
        .is_some_and(|skills| skills.iter().any(|skill| skill == "SKILL.md"))
    {
        writer
            .start_file("SKILL.md", options)
            .expect("skill entry");
        writer.write_all(b"# NCX CLI skill\n").expect("skill write");
    }
    writer.finish().expect("finish zip").into_inner()
}

#[test]
fn marketplace_cli_installs_and_updates_single_ncx_release_with_rollback() {
    let root = unique_root("cli-marketplace-ncx");
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let wasm_v1 = b"\0asm\x01\0\0\0ncx-v1".to_vec();
    let wasm_v2 = b"\0asm\x01\0\0\0ncx-v2".to_vec();
    let manifest = v3_manifest_json("com.example.glow", "Glow", &["SKILL.md"]);
    let pkg_v1 = ncx_package_bytes(&manifest, "1.0.0", &wasm_v1);
    let pkg_v2 = ncx_package_bytes(&manifest, "1.1.0", &wasm_v2);
    let broken = b"not a zip package".to_vec();
    let state = RemoteState {
        sha: "dd".repeat(20),
        index_json: index_json(&[("glow", "https://github.com/acme/ninocut-glow")]),
        manifests: BTreeMap::from([("acme/ninocut-glow".to_string(), manifest.clone())]),
        releases: BTreeMap::from([(
            "acme/ninocut-glow".to_string(),
            vec![
                ReleaseSpec {
                    tag: "v1.0.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![named_asset(
                        "plugin.ncx",
                        "glow-1.ncx",
                        Some(sha256_digest(&pkg_v1)),
                    )],
                },
                ReleaseSpec {
                    tag: "v1.1.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![named_asset(
                        "plugin.ncx",
                        "glow-2.ncx",
                        Some(sha256_digest(&pkg_v2)),
                    )],
                },
                ReleaseSpec {
                    tag: "v0.9.0".to_string(),
                    draft: false,
                    prerelease: false,
                    assets: vec![named_asset(
                        "plugin.ncx",
                        "glow-broken.ncx",
                        Some(sha256_digest(&broken)),
                    )],
                },
            ],
        )]),
        assets: BTreeMap::from([
            ("glow-1.ncx".to_string(), pkg_v1.clone()),
            ("glow-2.ncx".to_string(), pkg_v2.clone()),
            ("glow-broken.ncx".to_string(), broken),
        ]),
        ..RemoteState::default()
    };
    let (server, state) = start_remote(state);
    let envs = [
        (
            "NINOCUT_GITHUB_API_BASE",
            format!("{}/api", server.base_url()),
        ),
        (
            "NINOCUT_GITHUB_RAW_BASE",
            format!("{}/raw", server.base_url()),
        ),
        ("NINOCUT_PLUGIN_ROOT", plugin_root.display().to_string()),
        ("NINOCUT_PLUGIN_CACHE", cache.display().to_string()),
    ];
    let refresh = run_command(&["plugin", "marketplace-refresh", "--json"], &envs);
    assert!(refresh.status.success());

    let install = run_command(
        &["plugin", "marketplace-install", "glow", "--json"],
        &envs,
    );
    assert!(
        install.status.success(),
        "ncx install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    assert_eq!(value["command"], "plugin.marketplace-install");
    let data = common::ok(&value);
    assert_eq!(data["id"], "com.example.glow");
    assert_eq!(data["version"], "1.1.0");
    assert_eq!(data["tag"], "v1.1.0");
    assert_eq!(data["asset"], "plugin.ncx");
    assert_eq!(
        data["repository"],
        "https://github.com/acme/ninocut-glow"
    );
    assert_eq!(data["checksum"], ninocut_plugins::blake3_hex(&wasm_v2));
    assert_eq!(data["enabled"], true);
    assert_eq!(data["package"]["format"], "ninocut.ncx/v1");
    assert_eq!(data["package"]["version"], "1.1.0");
    assert_eq!(
        data["package"]["checksum"],
        ninocut_plugins::blake3_hex(&pkg_v2)
    );
    assert_eq!(
        data["package"]["sha256"],
        ninocut_plugins::sha256_hex(&pkg_v2)
    );
    let glow_dir = plugin_root.join("plugins").join("com.example.glow");
    assert_eq!(
        std::fs::read_to_string(glow_dir.join("SKILL.md")).unwrap(),
        "# NCX CLI skill\n"
    );

    let disable = run_command(&["plugin", "disable", "com.example.glow", "--json"], &envs);
    assert!(disable.status.success());
    let update = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.glow",
            "--version",
            "v1.0.0",
            "--json",
        ],
        &envs,
    );
    assert!(
        update.status.success(),
        "ncx update failed: stdout={} stderr={}",
        String::from_utf8_lossy(&update.stdout),
        String::from_utf8_lossy(&update.stderr)
    );
    let value = common::json(&update);
    assert_eq!(value["command"], "plugin.marketplace-update");
    let data = common::ok(&value);
    assert_eq!(data["version"], "1.0.0");
    assert_eq!(data["tag"], "v1.0.0");
    assert_eq!(data["asset"], "plugin.ncx");
    assert_eq!(data["enabled"], false);
    assert_eq!(data["package"]["version"], "1.0.0");
    assert_eq!(
        data["package"]["checksum"],
        ninocut_plugins::blake3_hex(&pkg_v1)
    );

    // GitHub asset digest mismatch keeps the previous .ncx install intact.
    state
        .lock()
        .unwrap()
        .releases
        .get_mut("acme/ninocut-glow")
        .expect("releases")[1]
        .assets[0]
        .digest = Some(format!("sha256:{}", "00".repeat(32)));
    let digest_failure = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.glow",
            "--version",
            "v1.1.0",
            "--json",
        ],
        &envs,
    );
    assert!(!digest_failure.status.success());
    let value = common::json(&digest_failure);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("SHA-256 mismatch"));

    // Malformed package bytes fail with a typed package error and roll back.
    let broken_failure = run_command(
        &[
            "plugin",
            "marketplace-update",
            "com.example.glow",
            "--version",
            "v0.9.0",
            "--json",
        ],
        &envs,
    );
    assert!(!broken_failure.status.success());
    let value = common::json(&broken_failure);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("invalid plugin package"));

    let list = run_command(&["plugin", "list", "--json"], &envs);
    let value = common::json(&list);
    assert_eq!(value["data"][0]["version"], "1.0.0");
    assert_eq!(value["data"][0]["enabled"], false);
    assert_eq!(value["data"][0]["asset"], "plugin.ncx");
    assert_eq!(value["data"][0]["package"]["version"], "1.0.0");
    let _ = std::fs::remove_dir_all(root);
}
