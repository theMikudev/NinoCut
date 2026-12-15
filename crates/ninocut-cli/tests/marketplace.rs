use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use ninocut_plugins::{
    build_record, sign_record, Entrypoints, MarketplaceIndex, PluginCapability, PluginManifest,
    INDEX_SCHEMA, PLUGIN_SCHEMA,
};
use std::process::Command;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn marketplace_refresh_search_and_install_use_a_verified_index() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-marketplace-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let payload = root.join("effect.wasm");
    std::fs::write(&payload, b"\0asm\x01\0\0\0payload").unwrap();

    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.effect".to_string(),
        name: "Example Effect".to_string(),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: "A test effect".to_string(),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        capabilities: vec![PluginCapability::Effect],
        permissions: Vec::new(),
        entrypoints: Entrypoints {
            native: None,
            wasm: Some("effect.wasm".to_string()),
        },
        checksum: None,
        signature: None,
    };
    manifest.validate().unwrap();
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let mut record = build_record(&manifest, &payload).unwrap();
    sign_record(&mut record, "test-key", &key).unwrap();
    let index = MarketplaceIndex {
        schema: INDEX_SCHEMA.to_string(),
        generated: "2026-12-15T00:00:00Z".to_string(),
        plugins: vec![record],
    };
    let index_path = root.join("index.json");
    std::fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();
    let cache = root.join("cache");
    let plugin_root = root.join("plugins");
    let trust = format!("test-key={}", hex(key.verifying_key().as_bytes()));

    let refresh = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "plugin",
            "marketplace-refresh",
            index_path.to_str().unwrap(),
            "--cache",
            cache.to_str().unwrap(),
            "--trust",
            &trust,
            "--json",
        ])
        .output()
        .expect("refresh marketplace");
    assert!(
        refresh.status.success(),
        "refresh failed: stderr={} stdout={}",
        String::from_utf8_lossy(&refresh.stderr),
        String::from_utf8_lossy(&refresh.stdout)
    );
    let response: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(response["data"]["accepted"], 1);
    assert_eq!(response["data"]["rejected"], 0);

    let search = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "plugin",
            "marketplace-search",
            "example",
            "--cache",
            cache.to_str().unwrap(),
            "--trust",
            &trust,
            "--json",
        ])
        .output()
        .expect("search marketplace");
    assert!(search.status.success());
    let response: serde_json::Value = serde_json::from_slice(&search.stdout).unwrap();
    assert_eq!(response["data"]["records"][0]["id"], "com.example.effect");

    let install = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
        .args([
            "plugin",
            "marketplace-install",
            "com.example.effect",
            "--payload",
            root.to_str().unwrap(),
            "--cache",
            cache.to_str().unwrap(),
            "--trust",
            &trust,
            "--json",
        ])
        .output()
        .expect("install marketplace plugin");
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(plugin_root
        .join("plugins")
        .join("com.example.effect")
        .join("effect.wasm")
        .is_file());

    let tampered = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "plugin",
            "marketplace-refresh",
            index_path.to_str().unwrap(),
            "--cache",
            cache.to_str().unwrap(),
            "--trust",
            "other-key=00",
            "--json",
        ])
        .output()
        .expect("tampered refresh");
    assert!(!tampered.status.success());
    let _ = std::fs::remove_dir_all(root);
}
#[test]
fn marketplace_publish_signs_an_index_that_refresh_accepts() {
    use ninocut_plugins::{
        Entrypoints, PluginCapability, PluginManifest, PLUGIN_SCHEMA,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-publish-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let payload = root.join("effect.wasm");
    std::fs::write(&payload, b"\0asm\x01\0\0\0publish").unwrap();
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.publish".to_string(),
        name: "Publish Effect".to_string(),
        version: "2.0.0".to_string(),
        api_version: 1,
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        capabilities: vec![PluginCapability::Effect],
        permissions: Vec::new(),
        entrypoints: Entrypoints {
            native: None,
            wasm: Some("effect.wasm".to_string()),
        },
        checksum: None,
        signature: None,
    };
    let manifest_path = root.join("manifest.json");
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    let index = root.join("index.json");
    let seed = "07".repeat(32);
    let publish = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "plugin",
            "marketplace-publish",
            manifest_path.to_str().unwrap(),
            payload.to_str().unwrap(),
            index.to_str().unwrap(),
            "--key-id",
            "test-key",
            "--signing-key",
            &seed,
            "--json",
        ])
        .output()
        .expect("publish marketplace index");
    assert!(
        publish.status.success(),
        "publish failed: {}",
        String::from_utf8_lossy(&publish.stdout)
    );
    let response: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(response["data"]["id"], "com.example.publish");
    assert_eq!(response["data"]["key_id"], "test-key");
    assert_eq!(response["data"]["entrypoint"], "effect.wasm");

    let key = SigningKey::from_bytes(&[7u8; 32]);
    let trust = format!("test-key={}", hex(key.verifying_key().as_bytes()));
    let cache = root.join("cache");
    let refresh = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "plugin",
            "marketplace-refresh",
            index.to_str().unwrap(),
            "--cache",
            cache.to_str().unwrap(),
            "--trust",
            &trust,
            "--json",
        ])
        .output()
        .expect("refresh published index");
    assert!(
        refresh.status.success(),
        "refresh after publish failed: {}",
        String::from_utf8_lossy(&refresh.stdout)
    );
    let body: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(body["data"]["accepted"], 1);
    let _ = std::fs::remove_dir_all(root);
}