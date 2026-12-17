//! CLI tests for the GitHub-hosted plugin marketplace using a loopback mock
//! HTTP server injected through the API/raw base environment variables.

use std::collections::BTreeMap;
use std::io::{Read, Write};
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
struct ReleaseSpec {
    tag: String,
    draft: bool,
    prerelease: bool,
    include_wasm: bool,
    asset_path: String,
    digest: Option<String>,
}

#[derive(Default)]
struct RemoteState {
    base: String,
    sha: String,
    index_json: String,
    manifest_json: String,
    releases: Vec<ReleaseSpec>,
    assets: BTreeMap<String, Vec<u8>>,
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
    serde_json::json!({
        "schema": "ninocut.marketplace-index/v1",
        "plugins": entries.iter().map(|(name, repository)| serde_json::json!({
            "name": name,
            "repository": repository
        })).collect::<Vec<_>>()
    })
    .to_string()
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
        if path == "/raw/acme/ninocut-brightness/HEAD/marketplace.json" {
            return (200, state.manifest_json.clone().into_bytes(), "application/json");
        }
        if path == "/api/repos/acme/ninocut-brightness/releases" {
            let page = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("page="))
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let mut items = Vec::new();
            if page == 1 {
                for spec in &state.releases {
                    let mut assets = Vec::new();
                    if spec.include_wasm {
                        let size = state
                            .assets
                            .get(&spec.asset_path)
                            .map(|bytes| bytes.len() as u64);
                        assets.push(serde_json::json!({
                            "name": "plugin.wasm",
                            "browser_download_url": format!("{base}/assets/{}", spec.asset_path),
                            "size": size,
                            "digest": spec.digest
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
            return (
                200,
                serde_json::to_string(&items).expect("releases json").into_bytes(),
                "application/json",
            );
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
    let digest_v2 = format!("sha256:{}", sha256_hex(wasm_v2));
    RemoteState {
        sha: "aa".repeat(20),
        index_json: index_json(&[(
            "brightness",
            "https://github.com/acme/ninocut-brightness",
        )]),
        manifest_json: manifest_json(),
        releases: vec![
            ReleaseSpec {
                tag: "v1.0.0".to_string(),
                draft: false,
                prerelease: false,
                include_wasm: true,
                asset_path: "v1.wasm".to_string(),
                digest: None,
            },
            ReleaseSpec {
                tag: "v1.1.0".to_string(),
                draft: false,
                prerelease: false,
                include_wasm: true,
                asset_path: "v2.wasm".to_string(),
                digest: Some(digest_v2),
            },
            ReleaseSpec {
                tag: "v2.0.0-beta.1".to_string(),
                draft: false,
                prerelease: true,
                include_wasm: true,
                asset_path: "v1.wasm".to_string(),
                digest: None,
            },
            ReleaseSpec {
                tag: "v1.2.0".to_string(),
                draft: false,
                prerelease: false,
                include_wasm: false,
                asset_path: String::new(),
                digest: None,
            },
            ReleaseSpec {
                tag: "1.3.0".to_string(),
                draft: false,
                prerelease: false,
                include_wasm: true,
                asset_path: "v1.wasm".to_string(),
                digest: None,
            },
        ],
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
    assert_eq!(value["data"]["manifest"]["id"], "com.example.brightness");
    assert_eq!(value["data"]["manifest"]["type"], "effect");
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
    state.lock().unwrap().releases[1].digest = Some(format!("sha256:{}", "00".repeat(32)));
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
