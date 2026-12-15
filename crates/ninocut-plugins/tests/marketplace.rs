//! Tests for the offline marketplace client.

mod common;

use std::fs;
use std::path::Path;

use ed25519_dalek::SigningKey;
use ninocut_plugins::index::{
    sign_record, IndexRejection, IndexTrust, PluginRecord, VerifiedIndex, INDEX_SCHEMA,
};
use ninocut_plugins::manifest::{
    Entrypoints, PluginCapability, PluginManifest, PluginPermission, PLUGIN_SCHEMA,
};
use ninocut_plugins::marketplace::{
    build_record, LocalFile, MarketplaceClient, MarketplaceQuery, MemoryIndex, MemoryPayloads,
    PublishRequest,
};

const KEY_ID: &str = "acme-2026";
const GENERATED: &str = "2026-12-15T00:00:00Z";

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn trust_for(key_id: &str, key: &SigningKey) -> IndexTrust {
    let mut trust = IndexTrust::new();
    trust
        .add_public_key(key_id, &key.verifying_key().to_bytes())
        .expect("add trusted key");
    trust
}

fn manifest(id: &str, entrypoint: &str, capability: PluginCapability) -> PluginManifest {
    PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: id.to_string(),
        name: format!("Marketplace {id}"),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: format!("{capability:?} plugin for marketplace tests"),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        capabilities: vec![capability],
        permissions: vec![PluginPermission::Gpu],
        entrypoints: Entrypoints {
            native: None,
            wasm: Some(entrypoint.to_string()),
        },
        checksum: None,
        signature: None,
    }
}

fn payload_file(root: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = root.join(name);
    fs::write(&path, bytes).expect("write payload");
    path
}

fn index_json(records: &[PluginRecord]) -> String {
    serde_json::json!({
        "schema": INDEX_SCHEMA,
        "generated": GENERATED,
        "plugins": records,
    })
    .to_string()
}

fn signed(manifest: &PluginManifest, payload: &Path, key: &SigningKey) -> PluginRecord {
    let mut record = build_record(manifest, payload).expect("build record");
    sign_record(&mut record, KEY_ID, key).expect("sign record");
    record
}

fn contains_temporary_file(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(".tmp") {
            return true;
        }
        let path = entry.path();
        if path.is_dir() && contains_temporary_file(&path) {
            return true;
        }
    }
    false
}

#[test]
fn refreshes_searches_and_caches_a_signed_index() {
    let root = common::temp_root("marketplace-search");
    let key = signing_key(7);
    let client = MarketplaceClient::new(trust_for(KEY_ID, &key), root.join("cache"));

    let effect_payload = payload_file(&root, "blur.wasm", b"blur payload");
    let importer_payload = payload_file(&root, "png.wasm", b"png payload");
    let effect = signed(
        &manifest("com.example.blur", "effects/blur.wasm", PluginCapability::Effect),
        &effect_payload,
        &key,
    );
    let importer = signed(
        &manifest(
            "com.example.png",
            "importers/png.wasm",
            PluginCapability::Importer,
        ),
        &importer_payload,
        &key,
    );

    let report = client
        .refresh(&MemoryIndex::new(index_json(&[effect, importer])))
        .expect("refresh index");
    assert_eq!(report.accepted, 2);
    assert_eq!(report.rejected, 0);
    assert!(report.index.is_file());

    assert_eq!(client.search(&MarketplaceQuery::default()).unwrap().len(), 2);
    let by_text = client.search(&MarketplaceQuery::new("blur")).unwrap();
    assert_eq!(by_text.len(), 1);
    assert_eq!(by_text[0].record().id, "com.example.blur");

    let by_capability = client
        .search(&MarketplaceQuery::default().with_capability(PluginCapability::Importer))
        .expect("search by capability");
    assert_eq!(by_capability.len(), 1);
    assert_eq!(by_capability[0].record().id, "com.example.png");

    let by_entrypoint = client
        .search(&MarketplaceQuery::default().with_entrypoint("png.wasm"))
        .expect("search by entrypoint");
    assert_eq!(by_entrypoint.len(), 1);
    assert_eq!(by_entrypoint[0].record().id, "com.example.png");

    let cached = client.cached().expect("cached index verifies");
    assert_eq!(cached.generated, GENERATED);
    assert_eq!(cached.records().len(), 2);
    assert!(cached.rejected().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_tampered_payloads_without_installing() {
    let root = common::temp_root("marketplace-tampered");
    let key = signing_key(7);
    let client = MarketplaceClient::new(trust_for(KEY_ID, &key), root.join("cache"));
    let payload = payload_file(&root, "blur.wasm", b"authentic payload");
    let record = signed(
        &manifest("com.example.blur", "blur.wasm", PluginCapability::Effect),
        &payload,
        &key,
    );
    client
        .refresh(&MemoryIndex::new(index_json(&[record])))
        .expect("refresh index");
    let found = client.search(&MarketplaceQuery::new("blur")).expect("search");
    assert_eq!(found.len(), 1);

    let mut payloads = MemoryPayloads::new();
    payloads.insert("com.example.blur", b"tampered payload".to_vec());
    let error = client
        .install(&found[0], &payloads)
        .expect_err("tampered payload must be rejected");
    assert_eq!(error.code(), "plugin.marketplace.checksum");

    let plugins = root.join("cache").join("install").join("plugins");
    let installed = fs::read_dir(&plugins)
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert_eq!(installed, 0, "nothing may be installed after a checksum error");
    assert!(!contains_temporary_file(&root));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn publishes_verifies_and_installs_a_round_trip() {
    let root = common::temp_root("marketplace-roundtrip");
    let key = signing_key(9);
    let client = MarketplaceClient::new(trust_for(KEY_ID, &key), root.join("cache"));
    let payload_bytes = b"simulated wasm payload bytes".to_vec();
    let payload = payload_file(&root, "effect.wasm", &payload_bytes);
    let manifest = manifest("com.example.blur", "effect.wasm", PluginCapability::Effect);
    let index_path = root.join("published").join("index.json");

    let report = client
        .publish(
            &PublishRequest {
                manifest: &manifest,
                payload: &payload,
                key_id: KEY_ID,
                signing_key: &key,
                generated: GENERATED,
            },
            &index_path,
        )
        .expect("publish index");
    assert_eq!(
        report.record.checksum,
        blake3::hash(&payload_bytes).to_hex().to_string()
    );
    assert_eq!(report.record.size, Some(payload_bytes.len() as u64));
    assert_eq!(report.record.key_id, KEY_ID);
    assert!(report.record.signature.is_some());
    assert!(index_path.is_file());

    // Publisher output is verifiable again through the local file source.
    let refresh = client
        .refresh(&LocalFile::new(&index_path))
        .expect("refresh from published index");
    assert_eq!(refresh.accepted, 1);
    assert_eq!(refresh.rejected, 0);
    let found = client
        .search(
            &MarketplaceQuery::new("marketplace")
                .with_capability(PluginCapability::Effect),
        )
        .expect("search published record");
    assert_eq!(found.len(), 1);

    let mut payloads = MemoryPayloads::new();
    payloads.insert("com.example.blur", payload_bytes.clone());
    let downloaded = client
        .download(&found[0], &payloads)
        .expect("download published payload");
    assert_eq!(
        fs::read(&downloaded).expect("read downloaded payload"),
        payload_bytes
    );
    let expected_name = format!("{}.bin", report.record.checksum);
    assert_eq!(
        downloaded.file_name().and_then(|name| name.to_str()),
        Some(expected_name.as_str())
    );
    let installed = client
        .install(&found[0], &payloads)
        .expect("install published payload");
    assert_eq!(installed.manifest.id, "com.example.blur");
    assert!(installed.enabled);
    assert_eq!(
        fs::read(installed.path.join("effect.wasm")).expect("read installed payload"),
        payload_bytes
    );
    assert!(installed.path.starts_with(root.join("cache").join("install")));
    assert!(
        fs::read_to_string(installed.path.join("manifest.json"))
            .expect("installed manifest")
            .contains("com.example.blur")
    );
    assert!(!contains_temporary_file(&root));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_unsigned_and_unknown_key_records() {
    let root = common::temp_root("marketplace-trust");
    let key = signing_key(7);
    let client = MarketplaceClient::new(trust_for(KEY_ID, &key), root.join("cache"));
    let payload = payload_file(&root, "blur.wasm", b"payload");

    let unsigned = build_record(
        &manifest("com.example.unsigned", "blur.wasm", PluginCapability::Effect),
        &payload,
    )
    .expect("build unsigned record");
    let mut rogue = build_record(
        &manifest("com.example.rogue", "blur.wasm", PluginCapability::Effect),
        &payload,
    )
    .expect("build rogue record");
    sign_record(&mut rogue, "rogue-2026", &key).expect("sign with rogue key");

    let report = client
        .refresh(&MemoryIndex::new(index_json(&[unsigned, rogue])))
        .expect("refresh index");
    assert_eq!(report.accepted, 0);
    assert_eq!(report.rejected, 2);
    let cached = client.cached().expect("cached index");
    assert!(cached.records().is_empty());
    let reasons: Vec<IndexRejection> = cached.rejected().iter().map(|r| r.reason).collect();
    assert!(reasons.contains(&IndexRejection::Unsigned));
    assert!(reasons.contains(&IndexRejection::UnknownKey));
    assert!(client.search(&MarketplaceQuery::default()).unwrap().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn replaces_the_cache_atomically_and_preserves_it_on_failure() {
    let root = common::temp_root("marketplace-atomic");
    let key = signing_key(7);
    let client = MarketplaceClient::new(trust_for(KEY_ID, &key), root.join("cache"));

    let first_payload = payload_file(&root, "first.wasm", b"first payload");
    let second_payload = payload_file(&root, "second.wasm", b"second payload");
    let first = signed(
        &manifest("com.example.first", "first.wasm", PluginCapability::Effect),
        &first_payload,
        &key,
    );
    let second = signed(
        &manifest("com.example.second", "second.wasm", PluginCapability::Effect),
        &second_payload,
        &key,
    );

    client
        .refresh(&MemoryIndex::new(index_json(&[first])))
        .expect("refresh first index");
    assert!(client.search(&MarketplaceQuery::default()).unwrap()[0]
        .record()
        .id
        .eq("com.example.first"));

    let error = client
        .refresh(&MemoryIndex::new(b"not an index".to_vec()))
        .expect_err("invalid index must fail");
    assert_eq!(error.code(), "plugin.marketplace.invalid");
    assert_eq!(
        client.search(&MarketplaceQuery::default()).unwrap()[0]
            .record()
            .id,
        "com.example.first",
        "failed refresh must keep the previous cache"
    );

    client
        .refresh(&MemoryIndex::new(index_json(&[second])))
        .expect("refresh second index");
    let records = client.search(&MarketplaceQuery::default()).expect("search");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record().id, "com.example.second");
    assert!(!contains_temporary_file(&root.join("cache")));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_path_traversal_from_ids_and_entrypoints() {
    let root = common::temp_root("marketplace-traversal");
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let client = MarketplaceClient::new(trust.clone(), root.join("cache"));
    let payload = payload_file(&root, "effect.wasm", b"payload");

    let mut bad_id = manifest("com.example.blur", "effect.wasm", PluginCapability::Effect);
    bad_id.id = "../escape".to_string();
    let error = build_record(&bad_id, &payload).expect_err("traversing id must fail");
    assert_eq!(error.code(), "plugin.marketplace.manifest");

    let mut bad_entrypoint =
        manifest("com.example.blur", "effect.wasm", PluginCapability::Effect);
    bad_entrypoint.entrypoints.wasm = Some("../escape.wasm".to_string());
    let error = build_record(&bad_entrypoint, &payload).expect_err("traversing entrypoint");
    assert_eq!(error.code(), "plugin.marketplace.manifest");

    let mut absolute = manifest("com.example.blur", "effect.wasm", PluginCapability::Effect);
    absolute.entrypoints.wasm = Some("C:\\escape.wasm".to_string());
    let error = build_record(&absolute, &payload).expect_err("absolute entrypoint");
    assert_eq!(error.code(), "plugin.marketplace.manifest");

    // A signed record with a traversing entrypoint is structurally invalid and
    // must be rejected by the shared index verifier.
    let mut record = build_record(
        &manifest("com.example.blur", "effect.wasm", PluginCapability::Effect),
        &payload,
    )
    .expect("build record");
    record.entrypoint = "../escape.wasm".to_string();
    sign_record(&mut record, KEY_ID, &key).expect("sign record");
    let raw = index_json(&[record]);
    let verified = VerifiedIndex::from_json(&raw, &trust).expect("verify index");
    assert!(verified.records().is_empty());
    assert_eq!(verified.rejected()[0].reason, IndexRejection::InvalidRecord);

    client
        .refresh(&MemoryIndex::new(raw))
        .expect("refresh rejected index");
    assert!(client.search(&MarketplaceQuery::default()).unwrap().is_empty());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn explains_the_native_publish_limitation() {
    let root = common::temp_root("marketplace-native");
    let payload = payload_file(&root, "effect.dll", b"native payload");
    let mut native = manifest("com.example.native", "effect.dll", PluginCapability::Effect);
    native.entrypoints.wasm = None;
    native.entrypoints.native = Some("effect.dll".to_string());

    let error = build_record(&native, &payload).expect_err("native-only publish is unsupported");
    assert_eq!(error.code(), "plugin.marketplace.unsupported");
    assert!(error.to_string().contains("native-only"));
    let _ = fs::remove_dir_all(root);
}