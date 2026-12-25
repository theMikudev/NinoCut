//! Native .ncx package format, registry, skills, and asset integration tests.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_plugins::{
    blake3_hex, sha256_hex, NcxPackage, PluginError, PluginManifest, PluginRegistry,
    NCX_PACKAGE_FORMAT, NCX_PACKAGE_SCHEMA,
};
use serde_json::json;

static COUNTER: AtomicU64 = AtomicU64::new(0);
const WASM: &[u8] = b"\0asm\x01\0\0\0";
const WASM_V2: &[u8] = b"\0asm\x01\0\0\0\x01";

fn temp_root(label: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ninocut-ncx-tests-{}-{id}-{label}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn v3_manifest(id: &str) -> serde_json::Value {
    json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": "NCX Test Effect",
        "type": "effect",
        "description": "NCX integration test plugin",
        "author": "NinoCut tests",
        "license": "MIT",
        "skills": ["SKILL.md", "skills/ui/SKILL.md"],
        "effect": {
            "name": "NCX Test Effect",
            "description": "Fixture",
            "params": [
                { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0 }
            ]
        }
    })
}

fn v2_manifest(id: &str) -> serde_json::Value {
    json!({
        "schema": "ninocut.plugin/v2",
        "id": id,
        "name": "NCX Legacy Effect",
        "type": "effect",
        "effect": {
            "name": "NCX Legacy Effect",
            "params": [
                { "name": "amount", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 }
            ]
        }
    })
}

fn zip_bytes(entries: Vec<(String, Vec<u8>)>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        writer.start_file(name, options).unwrap();
        writer.write_all(&data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn wrapper_manifest(
    manifest: &serde_json::Value,
    version: &str,
    wasm: &[u8],
    with_checksum: bool,
) -> Vec<u8> {
    let mut wrapper = json!({
        "schema": NCX_PACKAGE_SCHEMA,
        "version": version,
        "effect_version": version,
        "plugin": manifest,
    });
    if with_checksum {
        wrapper["effect_wasm"] = json!({
            "size": wasm.len(),
            "blake3": blake3_hex(wasm),
            "sha256": sha256_hex(wasm),
        });
    }
    serde_json::to_vec_pretty(&wrapper).unwrap()
}

fn valid_entries(
    manifest: &serde_json::Value,
    version: &str,
    wasm: &[u8],
    with_checksum: bool,
) -> BTreeMap<String, Vec<u8>> {
    let mut entries = BTreeMap::new();
    entries.insert(
        "manifest.json".to_string(),
        wrapper_manifest(manifest, version, wasm, with_checksum),
    );
    entries.insert("effect.wasm".to_string(), wasm.to_vec());
    entries.insert("README.md".to_string(), b"# NCX Test\n".to_vec());
    if manifest["schema"] == "ninocut.plugin/v3" {
        entries.insert("SKILL.md".to_string(), b"# Root skill\n".to_vec());
        entries.insert(
            "skills/ui/SKILL.md".to_string(),
            b"# UI skill\n".to_vec(),
        );
        entries.insert(
            "assets/presets/soft.json".to_string(),
            b"{\"intensity\":0.5}".to_vec(),
        );
    }
    entries
}

fn package_bytes(
    manifest: &serde_json::Value,
    version: &str,
    wasm: &[u8],
    with_checksum: bool,
) -> Vec<u8> {
    let entries = valid_entries(manifest, version, wasm, with_checksum);
    zip_bytes(entries.into_iter().collect())
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Inserts a byte-identical duplicate of one ZIP entry (local record + central
/// directory entry) without relying on ZipWriter, which rejects duplicate names.
fn duplicate_entry_zip(bytes: Vec<u8>, target: &str) -> Vec<u8> {
    let eocd = (0..bytes.len().saturating_sub(21))
        .rev()
        .find(|&index| &bytes[index..index + 4] == b"PK\x05\x06")
        .expect("EOCD");
    let entry_count = read_u16(&bytes, eocd + 10) as usize;
    let cd_size = read_u32(&bytes, eocd + 12) as usize;
    let cd_offset = read_u32(&bytes, eocd + 16) as usize;
    let mut pos = cd_offset;
    let mut target_central = None;
    let mut target_local = None;
    let mut local_offsets = Vec::new();
    for _ in 0..entry_count {
        assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
        let name_len = read_u16(&bytes, pos + 28) as usize;
        let extra_len = read_u16(&bytes, pos + 30) as usize;
        let comment_len = read_u16(&bytes, pos + 32) as usize;
        let name = std::str::from_utf8(&bytes[pos + 46..pos + 46 + name_len]).unwrap();
        let local_offset = read_u32(&bytes, pos + 42) as usize;
        local_offsets.push(local_offset);
        if name == target {
            target_central = Some(pos);
            target_local = Some(local_offset);
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    let central_pos = target_central.expect("target central entry");
    let local_offset = target_local.expect("target local entry");
    let name_len = read_u16(&bytes, central_pos + 28) as usize;
    let extra_len = read_u16(&bytes, central_pos + 30) as usize;
    let comment_len = read_u16(&bytes, central_pos + 32) as usize;
    let central_header_len = 46 + name_len + extra_len + comment_len;
    let record_end = local_offsets
        .iter()
        .copied()
        .filter(|&offset| offset > local_offset)
        .min()
        .unwrap_or(cd_offset);
    let local_record_len = record_end - local_offset;
    let local_record = bytes[local_offset..record_end].to_vec();
    let central_record = bytes[central_pos..central_pos + central_header_len].to_vec();

    let new_local_offset = cd_offset;
    let new_central_start = cd_offset + local_record_len;
    let mut out = Vec::with_capacity(bytes.len() + local_record_len + central_header_len);
    out.extend_from_slice(&bytes[..cd_offset]);
    out.extend_from_slice(&local_record);
    out.extend_from_slice(&bytes[cd_offset..eocd]);
    let central_start = out.len();
    out.extend_from_slice(&central_record);
    out[central_start + 42..central_start + 46]
        .copy_from_slice(&(new_local_offset as u32).to_le_bytes());
    out.extend_from_slice(&bytes[eocd..]);
    let new_eocd = eocd + local_record_len + central_header_len;
    let new_count = (entry_count as u16 + 1).to_le_bytes();
    out[new_eocd + 8..new_eocd + 10].copy_from_slice(&new_count);
    out[new_eocd + 10..new_eocd + 12].copy_from_slice(&new_count);
    out[new_eocd + 12..new_eocd + 16]
        .copy_from_slice(&((cd_size + central_header_len) as u32).to_le_bytes());
    out[new_eocd + 16..new_eocd + 20]
        .copy_from_slice(&(new_central_start as u32).to_le_bytes());
    out
}

fn mark_entry_symlink(mut bytes: Vec<u8>, target: &str) -> Vec<u8> {
    let eocd = (0..bytes.len().saturating_sub(21))
        .rev()
        .find(|&index| &bytes[index..index + 4] == b"PK\x05\x06")
        .expect("EOCD");
    let entry_count = read_u16(&bytes, eocd + 10) as usize;
    let cd_offset = read_u32(&bytes, eocd + 16) as usize;
    let mut pos = cd_offset;
    for _ in 0..entry_count {
        let name_len = read_u16(&bytes, pos + 28) as usize;
        let extra_len = read_u16(&bytes, pos + 30) as usize;
        let comment_len = read_u16(&bytes, pos + 32) as usize;
        let name = std::str::from_utf8(&bytes[pos + 46..pos + 46 + name_len]).unwrap();
        if name == target {
            bytes[pos + 4..pos + 6].copy_from_slice(&0x0314u16.to_le_bytes());
            bytes[pos + 38..pos + 42]
                .copy_from_slice(&((0o120777u32) << 16).to_le_bytes());
            return bytes;
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    panic!("target entry not found: {target}");
}

fn write_package(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn error_code(error: PluginError) -> &'static str {
    error.code()
}

#[test]
fn valid_ncx_roundtrip_inspect_install_skills_assets_and_update() {
    let root = temp_root("roundtrip");
    let manifest = v3_manifest("com.example.ncx");
    let bytes = package_bytes(&manifest, "1.2.3", WASM, true);
    let package_path = write_package(&root, "plugin.ncx", &bytes);

    let package = NcxPackage::from_path(&package_path).unwrap();
    assert_eq!(package.id(), "com.example.ncx");
    assert_eq!(package.version(), "1.2.3");
    assert_eq!(package.effect_version(), "1.2.3");
    assert_eq!(package.tag(), "v1.2.3");
    assert_eq!(package.wasm, WASM);
    assert_eq!(package.package_blake3, blake3_hex(&bytes));
    assert_eq!(package.package_sha256, sha256_hex(&bytes));
    assert_eq!(package.wasm_blake3, blake3_hex(WASM));
    assert_eq!(package.wasm_sha256, sha256_hex(WASM));
    assert_eq!(
        package.skills.keys().cloned().collect::<Vec<_>>(),
        vec!["SKILL.md".to_string(), "skills/ui/SKILL.md".to_string()]
    );
    assert_eq!(
        package.assets.keys().cloned().collect::<Vec<_>>(),
        vec!["assets/presets/soft.json".to_string()]
    );
    assert_eq!(
        package.readme.as_deref(),
        Some(b"# NCX Test\n".as_slice())
    );

    let report = package.inspect();
    assert_eq!(report.format, NCX_PACKAGE_FORMAT);
    assert_eq!(report.schema, NCX_PACKAGE_SCHEMA);
    assert_eq!(report.version, "1.2.3");
    assert_eq!(report.effect_version, "1.2.3");
    assert_eq!(report.tag, "v1.2.3");
    assert_eq!(report.id, "com.example.ncx");
    assert_eq!(report.name, "NCX Test Effect");
    assert_eq!(report.plugin_schema, "ninocut.plugin/v3");
    assert_eq!(report.effect.name, "NCX Test Effect");
    assert_eq!(report.manifest.id, "com.example.ncx");
    assert_eq!(report.readme.as_deref(), Some("README.md"));
    assert_eq!(report.skills, vec!["SKILL.md", "skills/ui/SKILL.md"]);
    assert_eq!(report.assets, vec!["assets/presets/soft.json"]);
    assert_eq!(report.package.size, bytes.len() as u64);
    assert_eq!(report.package.blake3, blake3_hex(&bytes));
    assert_eq!(report.package.sha256, sha256_hex(&bytes));
    assert_eq!(report.wasm.size, WASM.len() as u64);
    assert_eq!(report.wasm.blake3, blake3_hex(WASM));
    let kinds: BTreeMap<&str, &str> = report
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.kind.as_str()))
        .collect();
    assert_eq!(kinds.get("manifest.json"), Some(&"manifest"));
    assert_eq!(kinds.get("effect.wasm"), Some(&"wasm"));
    assert_eq!(kinds.get("README.md"), Some(&"readme"));
    assert_eq!(kinds.get("SKILL.md"), Some(&"skill"));
    assert_eq!(kinds.get("skills/ui/SKILL.md"), Some(&"skill"));
    assert_eq!(kinds.get("assets/presets/soft.json"), Some(&"asset"));

    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let installed = registry.install_ncx(&package_path).unwrap();
    assert_eq!(installed.record.id, "com.example.ncx");
    assert_eq!(installed.record.version, "1.2.3");
    assert_eq!(installed.record.tag.as_deref(), Some("v1.2.3"));
    assert_eq!(installed.record.repository, None);
    assert_eq!(installed.record.asset, None);
    assert_eq!(installed.record.checksum, blake3_hex(WASM));
    assert_eq!(installed.record.skills, vec!["SKILL.md", "skills/ui/SKILL.md"]);
    let provenance = installed.record.package.as_ref().expect("package provenance");
    assert_eq!(provenance.format, NCX_PACKAGE_FORMAT);
    assert_eq!(provenance.version, "1.2.3");
    assert_eq!(provenance.effect_version.as_deref(), Some("1.2.3"));
    assert_eq!(provenance.checksum, blake3_hex(&bytes));
    assert_eq!(provenance.sha256, sha256_hex(&bytes));
    assert_eq!(provenance.assets, vec!["assets/presets/soft.json"]);
    assert_eq!(installed.assets(), &["assets/presets/soft.json".to_string()]);
    assert_eq!(
        installed.read_asset("assets/presets/soft.json").unwrap(),
        b"{\"intensity\":0.5}"
    );
    assert_eq!(installed.read_skills().unwrap().len(), 2);
    assert!(installed.path.join("marketplace.json").is_file());
    assert!(installed.path.join("plugin.wasm").is_file());
    assert!(installed.path.join("README.md").is_file());
    assert!(installed.path.join("SKILL.md").is_file());
    assert!(installed.path.join("assets/presets/soft.json").is_file());
    assert!(installed.path.join("installed.json").is_file());

    // Compact list/get do not include skill documentation; they expose paths,
    // package provenance, and deterministic effect metadata.
    let listed = registry.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].record.package.as_ref().unwrap().version, "1.2.3");
    assert_eq!(listed[0].assets().len(), 1);
    let listed_json = serde_json::to_string(&listed).unwrap();
    assert!(!listed_json.contains("Root skill"));

    // Traversal/unrecorded asset reads are rejected.
    let error = installed.read_asset("../README.md").unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");
    let error = installed.read_asset("assets/unknown.json").unwrap_err();
    assert_eq!(error.code(), "plugin.not_found");

    let duplicate = registry.install_ncx(&package_path).unwrap_err();
    assert_eq!(duplicate.code(), "plugin.already_installed");

    // Updating preserves enabled state and replaces skills/assets atomically.
    registry.set_enabled("com.example.ncx", false).unwrap();
    let updated_entries = {
        let mut entries = valid_entries(&manifest, "2.0.0", WASM_V2, true);
        entries.remove("assets/presets/soft.json");
        entries.insert(
            "assets/presets/bold.json".to_string(),
            b"{\"intensity\":1.5}".to_vec(),
        );
        entries
    };
    let updated_bytes = zip_bytes(updated_entries.into_iter().collect());
    let updated_path = write_package(&root, "plugin-2.ncx", &updated_bytes);
    let updated = registry.update_ncx(&updated_path).unwrap();
    assert_eq!(updated.record.version, "2.0.0");
    assert_eq!(updated.record.tag.as_deref(), Some("v2.0.0"));
    assert!(!updated.record.enabled);
    assert_eq!(updated.record.checksum, blake3_hex(WASM_V2));
    let provenance = updated.record.package.as_ref().unwrap();
    assert_eq!(provenance.version, "2.0.0");
    assert_eq!(provenance.checksum, blake3_hex(&updated_bytes));
    assert_eq!(provenance.sha256, sha256_hex(&updated_bytes));
    assert_eq!(provenance.assets, vec!["assets/presets/bold.json"]);
    assert!(
        updated
            .read_asset("assets/presets/bold.json")
            .unwrap()
            .starts_with(b"{\"intensity\":1.5}")
    );
    assert!(!updated.path.join("assets/presets/soft.json").exists());
    assert!(registry
        .get("com.example.ncx")
        .unwrap()
        .record
        .package
        .is_some());

    registry.remove("com.example.ncx").unwrap();
    assert!(registry.list().unwrap().is_empty());

    // Legacy v2 plugin manifests are accepted unchanged (no skills/assets).
    let v2 = v2_manifest("com.example.legacy.ncx");
    let v2_bytes = package_bytes(&v2, "0.5.0", WASM, false);
    let v2_path = write_package(&root, "legacy.ncx", &v2_bytes);
    let v2_package = NcxPackage::from_path(&v2_path).unwrap();
    assert_eq!(v2_package.manifest.plugin.schema, "ninocut.plugin/v2");
    assert_eq!(v2_package.effect_version(), "0.5.0");
    assert!(v2_package.skills.is_empty());
    assert!(v2_package.assets.is_empty());
    let v2_installed = registry.install_ncx(&v2_path).unwrap();
    assert_eq!(v2_installed.record.version, "0.5.0");
    assert_eq!(
        v2_installed.record.package.as_ref().unwrap().version,
        "0.5.0"
    );
    registry.remove("com.example.legacy.ncx").unwrap();

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ncx_manifest_validation_and_version_metadata() {
    let root = temp_root("manifest");
    let manifest = v3_manifest("com.example.meta");
    let package = NcxPackage::from_bytes(&package_bytes(&manifest, "1.0.0", WASM, true)).unwrap();
    assert_eq!(package.effect_version(), "1.0.0");

    // effect_version defaults to package version when omitted.
    let mut wrapper: serde_json::Value =
        serde_json::from_slice(&wrapper_manifest(&manifest, "1.0.0", WASM, true)).unwrap();
    wrapper.as_object_mut().unwrap().remove("effect_version");
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    let bytes = zip_bytes(entries.into_iter().collect());
    let parsed = NcxPackage::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.effect_version(), "1.0.0");

    // Explicit different effect_version is preserved.
    wrapper["effect_version"] = json!("0.9.0");
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    let parsed = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap();
    assert_eq!(parsed.version(), "1.0.0");
    assert_eq!(parsed.effect_version(), "0.9.0");

    // Unsupported package schema is incompatible.
    wrapper["schema"] = json!("ninocut.plugin-package/v2");
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_incompatible");

    // Invalid semver is incompatible.
    wrapper["schema"] = json!(NCX_PACKAGE_SCHEMA);
    wrapper["version"] = json!("v1.0.0");
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_incompatible");

    // Unknown wrapper fields are rejected.
    wrapper["version"] = json!("1.0.0");
    wrapper["unexpected"] = json!(true);
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");

    // Checksum mismatch is a typed checksum error.
    let mut bad_entries = valid_entries(&manifest, "1.0.0", WASM, true);
    bad_entries.insert("effect.wasm".to_string(), WASM_V2.to_vec());
    let error = NcxPackage::from_bytes(&zip_bytes(bad_entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.checksum");

    // Missing or invalid WASM header fails validation.
    let mut bad_wasm = WASM.to_vec();
    bad_wasm[0] = b'X';
    let mut entries = valid_entries(&manifest, "1.0.0", &bad_wasm, false);
    entries.insert("effect.wasm".to_string(), bad_wasm);
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");

    let path = write_package(&root, "plugin.ncx", &package_bytes(&manifest, "1.0.0", WASM, true));
    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let error = registry
        .install_ncx(&root.join("missing.ncx"))
        .unwrap_err();
    assert!(matches!(error, PluginError::NotFound(_)));
    let installed = registry.install_ncx(&path).unwrap();
    assert_eq!(installed.manifest.id, "com.example.meta");
    assert_eq!(installed.record.package.as_ref().unwrap().format, NCX_PACKAGE_FORMAT);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rejects_unsafe_malicious_and_oversized_packages() {
    let root = temp_root("malicious");
    let manifest = v3_manifest("com.example.bad");
    let registry = PluginRegistry::new(root.join("registry")).unwrap();

    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("../escape.txt".to_string(), b"nope".to_vec());
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");

    let invalid_paths = [
        "/absolute.txt",
        "assets\\escape.json",
        "C:evil.json",
        "assets/../escape.json",
        "assets//double.json",
        "assets/dir/",
        "assets/CON",
    ];
    for bad_path in invalid_paths {
        let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
        entries.insert(bad_path.to_string(), b"nope".to_vec());
        let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
        assert_eq!(error.code(), "plugin.package_unsafe", "path {bad_path}");
    }

    // Unexpected entry kinds are rejected (no DLLs or extra root files).
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("native.dll".to_string(), b"MZ".to_vec());
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");

    // Duplicate names are rejected.
    let duplicate = duplicate_entry_zip(package_bytes(&manifest, "1.0.0", WASM, true), "README.md");
    let error = NcxPackage::from_bytes(&duplicate).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");

    // Case-insensitive collisions are rejected too (Windows extraction safety).
    let mut list: Vec<(String, Vec<u8>)> = valid_entries(&manifest, "1.0.0", WASM, true)
        .into_iter()
        .collect();
    list.push(("ASSETS/PRESETS/SOFT.JSON".to_string(), b"x".to_vec()));
    let error = NcxPackage::from_bytes(&zip_bytes(list)).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");

    // Directory entries and symlinks are rejected.
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let dir_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    for (name, data) in valid_entries(&manifest, "1.0.0", WASM, true) {
        writer.start_file(name, dir_options).unwrap();
        writer.write_all(&data).unwrap();
    }
    writer.add_directory("assets/empty/", dir_options).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert_eq!(
        NcxPackage::from_bytes(&bytes).unwrap_err().code(),
        "plugin.package_unsafe"
    );

    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("assets/link".to_string(), b"target".to_vec());
    let bytes = mark_entry_symlink(
        zip_bytes(entries.into_iter().collect()),
        "assets/link",
    );
    let error = NcxPackage::from_bytes(&bytes).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");

    // Encrypted flag is rejected.
    let mut bytes = package_bytes(&manifest, "1.0.0", WASM, true);
    let mut patched = 0usize;
    let mut index = 0usize;
    while index + 10 < bytes.len() {
        if &bytes[index..index + 4] == b"PK\x03\x04" {
            bytes[index + 6] |= 1;
            patched += 1;
        } else if &bytes[index..index + 4] == b"PK\x01\x02" {
            bytes[index + 8] |= 1;
            patched += 1;
        }
        index += 1;
    }
    assert!(patched > 0);
    let error = NcxPackage::from_bytes(&bytes).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");

    // Missing required entries.
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.remove("manifest.json");
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.remove("effect.wasm");
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );

    // Missing declared skill and undeclared skill entry.
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.remove("SKILL.md");
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("skills/extra/SKILL.md".to_string(), b"# Extra\n".to_vec());
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );

    // Strict UTF-8 for JSON and text files.
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("README.md".to_string(), vec![0xff, 0xfe]);
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("SKILL.md".to_string(), vec![0xff, 0xfe]);
    assert_eq!(
        NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect()))
            .unwrap_err()
            .code(),
        "plugin.invalid"
    );

    // Size limits: manifest, asset, total assets, and entry count.
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "manifest.json".to_string(),
        vec![b' '; (1024 * 1024 + 1) as usize],
    );
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_limit");

    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert(
        "assets/huge.bin".to_string(),
        vec![b'a'; (4 * 1024 * 1024 + 1) as usize],
    );
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_limit");

    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.remove("assets/presets/soft.json");
    for index in 0..3 {
        entries.insert(
            format!("assets/chunk-{index}.bin"),
            vec![b'a'; 3 * 1024 * 1024],
        );
    }
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_limit");

    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    for index in 0..260 {
        entries.insert(format!("assets/file-{index}.bin"), b"x".to_vec());
    }
    let error = NcxPackage::from_bytes(&zip_bytes(entries.into_iter().collect())).unwrap_err();
    assert_eq!(error.code(), "plugin.package_limit");

    // Malicious packages never install or leave registry state behind.
    let mut entries = valid_entries(&manifest, "1.0.0", WASM, true);
    entries.insert("../escape.txt".to_string(), b"nope".to_vec());
    let path = write_package(&root, "bad.ncx", &zip_bytes(entries.into_iter().collect()));
    let error = registry.install_ncx(&path).unwrap_err();
    assert_eq!(error.code(), "plugin.package_unsafe");
    assert!(registry.list().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn installed_asset_tampering_and_validation_are_rejected() {
    let root = temp_root("tamper");
    let manifest = v3_manifest("com.example.tamper");
    let bytes = package_bytes(&manifest, "1.0.0", WASM, true);
    let package_path = write_package(&root, "plugin.ncx", &bytes);
    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let installed = registry.install_ncx(&package_path).unwrap();

    std::fs::write(installed.path.join("assets/extra.bin"), b"extra").unwrap();
    let error = registry.get("com.example.tamper").unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");
    std::fs::remove_file(installed.path.join("assets/extra.bin")).unwrap();

    let original = installed
        .read_asset("assets/presets/soft.json")
        .unwrap();
    assert_eq!(original, b"{\"intensity\":0.5}");

    std::fs::remove_file(installed.path.join("assets/presets/soft.json")).unwrap();
    let error = registry.get("com.example.tamper").unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            installed.path.join("README.md"),
            installed.path.join("assets/link.json"),
        )
        .unwrap();
        let error = registry.get("com.example.tamper").unwrap_err();
        assert_eq!(error.code(), "plugin.unsafe_path");
    }

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn inspect_is_deterministic_across_entry_order() {
    let manifest = v3_manifest("com.example.order");
    let entries = valid_entries(&manifest, "1.0.0", WASM, true);
    let forward: Vec<(String, Vec<u8>)> = entries.clone().into_iter().collect();
    let mut reversed: Vec<(String, Vec<u8>)> = entries.into_iter().collect();
    reversed.sort_by(|left, right| right.0.cmp(&left.0));
    let first = NcxPackage::from_bytes(&zip_bytes(forward)).unwrap();
    let second = NcxPackage::from_bytes(&zip_bytes(reversed)).unwrap();
    let first_report = first.inspect();
    let second_report = second.inspect();
    assert_eq!(first_report.id, second_report.id);
    assert_eq!(first_report.version, second_report.version);
    assert_eq!(first_report.effect, second_report.effect);
    assert_eq!(first_report.files, second_report.files);
    assert_eq!(first_report.skills, second_report.skills);
    assert_eq!(first_report.assets, second_report.assets);
    assert_eq!(first_report.wasm, second_report.wasm);
    assert_eq!(first_report.manifest, second_report.manifest);
}

#[test]
fn package_manifest_reuses_existing_plugin_manifest_validation() {
    let manifest = v3_manifest("bad id with spaces");
    let bytes = package_bytes(&manifest, "1.0.0", WASM, true);
    let error = NcxPackage::from_bytes(&bytes).unwrap_err();
    assert_eq!(error.code(), "plugin.invalid");

    // Validate that the wrapper manifest is also parseable directly.
    let raw = String::from_utf8(wrapper_manifest(
        &v3_manifest("com.example.direct"),
        "1.0.0",
        WASM,
        true,
    ))
    .unwrap();
    let parsed = ninocut_plugins::NcxManifest::from_json(&raw).unwrap();
    assert_eq!(parsed.plugin.id, "com.example.direct");
    let plugin: PluginManifest = parsed.plugin;
    plugin.validate().unwrap();
}

#[test]
fn installed_assets_reject_linked_assets_directory() {
    let root = temp_root("linked-assets");
    let outside = root.join("outside");
    std::fs::create_dir_all(outside.join("presets")).unwrap();
    let sentinel = outside.join("sentinel.txt");
    let outside_asset = outside.join("presets/soft.json");
    std::fs::write(&sentinel, "outside-before").unwrap();
    std::fs::write(&outside_asset, b"{\"outside\":true}").unwrap();
    let outside_entries = std::fs::read_dir(&outside).unwrap().count();

    let manifest = v3_manifest("com.example.linked-assets");
    let bytes = package_bytes(&manifest, "1.0.0", WASM, true);
    let package_path = write_package(&root, "plugin.ncx", &bytes);
    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let installed = registry.install_ncx(&package_path).unwrap();

    let assets = installed.path.join("assets");
    let backup = root.join("assets-backup");
    std::fs::rename(&assets, &backup).unwrap();
    if !common::try_link_dir(&outside, &assets) {
        std::fs::rename(&backup, &assets).unwrap();
        let _ = std::fs::remove_dir_all(root);
        return;
    }

    assert_eq!(
        installed
            .read_asset("assets/presets/soft.json")
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry
            .get("com.example.linked-assets")
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    let metadata = registry
        .get_metadata("com.example.linked-assets")
        .expect("metadata skips asset walk");
    assert_eq!(
        metadata.record.package.expect("package record").assets,
        vec!["assets/presets/soft.json".to_string()]
    );
    assert_eq!(
        registry
            .remove("com.example.linked-assets")
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert!(
        installed.path.join("marketplace.json").is_file(),
        "failed removal must restore the plugin directory"
    );
    assert_eq!(
        registry
            .update_ncx(&package_path)
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        std::fs::read(&outside_asset).unwrap(),
        b"{\"outside\":true}"
    );
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        outside_entries,
        "outside directory must not be modified"
    );

    common::remove_dir_link(&assets);
    std::fs::rename(&backup, &assets).unwrap();
    assert_eq!(
        installed.read_asset("assets/presets/soft.json").unwrap(),
        b"{\"intensity\":0.5}"
    );
    registry
        .remove("com.example.linked-assets")
        .expect("valid remove");
    assert!(registry.list().unwrap().is_empty());
    assert_eq!(std::fs::read(&outside_asset).unwrap(), b"{\"outside\":true}");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    let _ = std::fs::remove_dir_all(root);
}
