//! Tests for the signed static marketplace index.

mod common;

use ed25519_dalek::SigningKey;
use ninocut_plugins::index::{
    record_signing_payload, sign_record, IndexError, IndexRejection, IndexTrust, MarketplaceIndex,
    PluginRecord, VerifiedIndex, INDEX_SCHEMA,
};
use ninocut_plugins::manifest::{PluginCapability, PluginPermission};

const KEY_ID: &str = "acme-2026";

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

fn payload() -> Vec<u8> {
    b"ninocut integration test payload".to_vec()
}

fn record(id: &str, capabilities: Vec<PluginCapability>) -> PluginRecord {
    let bytes = payload();
    PluginRecord {
        id: id.to_string(),
        name: format!("Plugin {id}"),
        version: "1.0.0".to_string(),
        description: "Signed fixture".to_string(),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        capabilities,
        permissions: vec![PluginPermission::Gpu],
        entrypoint: "effect.wasm".to_string(),
        checksum: blake3::hash(&bytes).to_hex().to_string(),
        size: Some(bytes.len() as u64),
        key_id: String::new(),
        signature: None,
    }
}

fn signed(id: &str, key_id: &str, key: &SigningKey) -> PluginRecord {
    signed_with(id, vec![PluginCapability::Effect], key_id, key)
}

fn signed_with(
    id: &str,
    capabilities: Vec<PluginCapability>,
    key_id: &str,
    key: &SigningKey,
) -> PluginRecord {
    let mut record = record(id, capabilities);
    sign_record(&mut record, key_id, key).expect("sign record");
    record
}

fn index_json(records: &[PluginRecord]) -> String {
    serde_json::json!({
        "schema": INDEX_SCHEMA,
        "generated": "2026-12-15T00:00:00Z",
        "plugins": records,
    })
    .to_string()
}

#[test]
fn verifies_signed_records_and_builds_manifests() {
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let effect = signed("com.example.blur", KEY_ID, &key);
    let importer = signed_with(
        "com.example.importer",
        vec![PluginCapability::Importer],
        KEY_ID,
        &key,
    );
    let expected = record_signing_payload(&effect).expect("payload");

    let verified = VerifiedIndex::from_json(&index_json(&[effect, importer]), &trust)
        .expect("verify index");
    assert!(verified.rejected().is_empty());
    assert_eq!(verified.records().len(), 2);
    assert_eq!(
        verified
            .records()
            .iter()
            .map(|record| record.record().id.as_str())
            .collect::<Vec<_>>(),
        vec!["com.example.blur", "com.example.importer"]
    );

    let blur = verified.find("com.example.blur").expect("find effect");
    assert_eq!(blur.key_id(), KEY_ID);
    assert_eq!(blur.record().checksum, blake3::hash(&payload()).to_hex().to_string());
    blur.verify_payload(&payload())
        .expect("payload matches checksum");
    let mismatch = blur.verify_payload(b"tampered").expect_err("checksum mismatch");
    assert_eq!(mismatch.code(), "plugin.index.checksum");

    let manifest = blur.to_manifest().expect("install manifest");
    manifest.validate().expect("manifest validates");
    assert_eq!(manifest.id, "com.example.blur");
    assert_eq!(manifest.signature.as_deref(), blur.record().signature.as_deref());
    assert_eq!(
        verified.by_capability(PluginCapability::Importer).len(),
        1,
        "capability discovery returns the importer"
    );
    assert_eq!(
        verified.by_capability(PluginCapability::Effect).len(),
        1,
        "only the blur record declares the effect capability"
    );
    assert_eq!(
        verified.by_capability(PluginCapability::Effect)[0]
            .record()
            .id,
        "com.example.blur"
    );

    let direct = record_signing_payload(blur.record()).expect("payload");
    assert_eq!(direct, expected, "signing payload is reproducible");
}

#[test]
fn rejects_tampered_records() {
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let mut renamed = signed("com.example.blur", KEY_ID, &key);
    renamed.name = "Blur Lite (tampered)".to_string();
    let mut rechecksummed = signed("com.example.other", KEY_ID, &key);
    rechecksummed.checksum = "0".repeat(64);

    let verified =
        VerifiedIndex::from_json(&index_json(&[renamed, rechecksummed]), &trust).expect("verify");
    assert!(verified.records().is_empty());
    assert_eq!(verified.rejected().len(), 2);
    for rejected in verified.rejected() {
        assert_eq!(rejected.reason, IndexRejection::BadSignature);
        assert_eq!(rejected.reason.code(), "plugin.index.bad_signature");
    }
    assert!(verified.find("com.example.blur").is_none());
}

#[test]
fn rejects_unsigned_records() {
    let trust = trust_for(KEY_ID, &signing_key(7));
    let verified = VerifiedIndex::from_json(
        &index_json(&[record("com.example.blur", vec![PluginCapability::Effect])]),
        &trust,
    )
    .expect("verify index");
    assert!(verified.records().is_empty());
    assert_eq!(verified.rejected()[0].reason, IndexRejection::Unsigned);
    assert_eq!(verified.rejected()[0].reason.code(), "plugin.index.unsigned");
}

#[test]
fn rejects_records_from_untrusted_keys() {
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let rejected = signed("com.example.blur", "rogue-2026", &key);
    let verified = VerifiedIndex::from_json(&index_json(&[rejected]), &trust).expect("verify");
    assert!(verified.records().is_empty());
    assert_eq!(verified.rejected()[0].reason, IndexRejection::UnknownKey);
    assert_eq!(verified.rejected()[0].reason.code(), "plugin.index.unknown_key");
}

#[test]
fn rejects_malformed_signatures() {
    let trust = trust_for(KEY_ID, &signing_key(7));
    let mut broken = signed("com.example.blur", KEY_ID, &signing_key(7));
    broken.signature = Some("not-hexadecimal".to_string());
    let verified = VerifiedIndex::from_json(&index_json(&[broken]), &trust).expect("verify");
    assert!(verified.records().is_empty());
    assert_eq!(
        verified.rejected()[0].reason,
        IndexRejection::MalformedSignature
    );
}

#[test]
fn rejects_signed_but_structurally_invalid_records() {
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let mut invalid = record("com.example.blur", vec![]);
    sign_record(&mut invalid, KEY_ID, &key).expect("sign record");
    let verified = VerifiedIndex::from_json(&index_json(&[invalid]), &trust).expect("verify");
    assert!(verified.records().is_empty());
    assert_eq!(verified.rejected()[0].reason, IndexRejection::InvalidRecord);
    assert!(verified.rejected()[0].detail.contains("capability"));
}

#[test]
fn rejects_duplicate_records() {
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let first = signed("com.example.blur", KEY_ID, &key);
    let duplicate = signed("com.example.blur", KEY_ID, &key);
    let verified =
        VerifiedIndex::from_json(&index_json(&[first, duplicate]), &trust).expect("verify");
    assert_eq!(verified.records().len(), 1);
    assert_eq!(verified.rejected().len(), 1);
    assert_eq!(
        verified.rejected()[0].reason,
        IndexRejection::DuplicateRecord
    );
}

#[test]
fn loads_and_verifies_a_static_index_file() {
    let root = common::temp_root("index");
    let key = signing_key(7);
    let trust = trust_for(KEY_ID, &key);
    let index_path = root.join("index.json");
    std::fs::write(
        &index_path,
        index_json(&[signed("com.example.blur", KEY_ID, &key)]),
    )
    .expect("write index");

    let verified = VerifiedIndex::load_static(&index_path, &trust).expect("load static index");
    assert_eq!(verified.schema, INDEX_SCHEMA);
    assert_eq!(verified.generated, "2026-12-15T00:00:00Z");
    assert_eq!(verified.records().len(), 1);

    let payload_path = root.join("effect.wasm");
    std::fs::write(&payload_path, payload()).expect("write payload");
    verified.records()[0]
        .verify_payload_file(&payload_path)
        .expect("payload matches checksum");

    let trust_path = root.join("trust.json");
    std::fs::write(
        &trust_path,
        serde_json::json!({
            "keys": [{
                "key_id": KEY_ID,
                "public_key": key.verifying_key().to_bytes()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            }]
        })
        .to_string(),
    )
    .expect("write trust document");
    let parsed_trust =
        IndexTrust::from_json(&std::fs::read_to_string(&trust_path).expect("read trust"))
            .expect("parse trust");
    assert!(parsed_trust.contains(KEY_ID));
    assert_eq!(parsed_trust.key_ids().collect::<Vec<_>>(), vec![KEY_ID]);

    let wrong_schema = root.join("wrong.json");
    std::fs::write(
        &wrong_schema,
        serde_json::json!({"schema": "ninocut.plugin-index/v9", "plugins": []}).to_string(),
    )
    .expect("write wrong schema");
    let error = MarketplaceIndex::load_static(&wrong_schema).expect_err("wrong schema");
    assert_eq!(error.code(), "plugin.index.invalid");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rejects_duplicate_trust_keys_and_bad_keys() {
    let key = signing_key(7);
    let raw = serde_json::json!({
        "keys": [
            { "key_id": KEY_ID, "public_key": "11".repeat(32) },
            { "key_id": KEY_ID, "public_key": "22".repeat(32) },
        ]
    })
    .to_string();
    let error = IndexTrust::from_json(&raw).expect_err("duplicate keys");
    assert_eq!(error.code(), "plugin.index.invalid");

    let mut trust = IndexTrust::new();
    assert!(trust
        .add_key_hex(KEY_ID, &"11".repeat(31))
        .expect_err("short key")
        .code()
        == "plugin.index.invalid");
    assert!(trust.is_empty());
    trust
        .add_public_key(KEY_ID, &key.verifying_key().to_bytes())
        .expect("add key");
    assert!(!trust.is_empty());

    let error: IndexError = VerifiedIndex::from_json("not json", &trust).expect_err("bad JSON");
    assert_eq!(error.code(), "plugin.index.invalid");
}

#[test]
fn signing_payload_covers_every_record_field() {
    let base = record("com.example.blur", vec![PluginCapability::Effect]);
    let payload = record_signing_payload(&base).expect("payload");
    let mut variants = Vec::new();

    let mut changed = base.clone();
    changed.entrypoint = "other.wasm".to_string();
    variants.push(changed);
    let mut changed = base.clone();
    changed.size = Some(1);
    variants.push(changed);
    let mut changed = base.clone();
    changed.permissions.clear();
    variants.push(changed);
    let mut changed = base.clone();
    changed.author = "Somebody else".to_string();
    variants.push(changed);

    for variant in variants {
        assert_ne!(
            record_signing_payload(&variant).expect("payload"),
            payload,
            "changing a signed field must change the payload"
        );
    }
}