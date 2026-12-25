//! Local plugin registry lifecycle and safety integration tests.

mod common;

use std::collections::BTreeMap;

use ninocut_plugins::manifest::validate_wasm_header;
use ninocut_plugins::{PluginRegistry, MAX_PLUGIN_WASM_BYTES};

#[test]
fn local_install_update_and_remove_lifecycle() {
    let root = common::temp_root("registry-lifecycle");
    let manifest = common::effect_manifest(
        "com.example.brightness",
        vec![common::float_param("brightness", 0.0, Some(-1.0), Some(1.0))],
    );
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let source = common::plugin_source(&root, &manifest, &wasm, Some("# Brightness"));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    let installed = registry
        .install_local(&source, None)
        .expect("install default version");
    assert_eq!(installed.record.id, "com.example.brightness");
    assert_eq!(installed.record.version, "0.0.0-local");
    assert_eq!(installed.record.tag, None);
    assert_eq!(installed.record.repository, None);
    assert_eq!(installed.record.plugin_type, "effect");
    assert_eq!(installed.record.checksum, blake3::hash(&wasm).to_hex().to_string());
    assert!(installed.record.enabled);
    assert_eq!(installed.manifest.effect.params[0].name, "brightness");
    assert!(installed.path.join("marketplace.json").is_file());
    assert!(installed.path.join("plugin.wasm").is_file());
    assert!(installed.path.join("installed.json").is_file());
    assert!(installed.path.join("README.md").is_file());

    let listed = registry.list().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].record.version, "0.0.0-local");

    let error = registry
        .install_local(&source, Some("2.0.0"))
        .expect_err("duplicate install");
    assert_eq!(error.code(), "plugin.already_installed");

    registry
        .set_enabled("com.example.brightness", false)
        .expect("disable");
    assert!(!registry.get("com.example.brightness").unwrap().record.enabled);

    let mut replacement = common::compile_wat(common::EFFECT_WAT);
    replacement.extend_from_slice(b"next");
    let updated = registry
        .update_from_bytes(
            &manifest,
            &replacement,
            "2.1.0",
            Some("v2.1.0"),
            Some("https://github.com/acme/brightness"),
        )
        .expect("update");
    assert_eq!(updated.record.version, "2.1.0");
    assert_eq!(updated.record.tag.as_deref(), Some("v2.1.0"));
    assert_eq!(
        updated.record.repository.as_deref(),
        Some("https://github.com/acme/brightness")
    );
    assert!(!updated.record.enabled, "update preserves disabled state");
    assert_eq!(
        registry.get("com.example.brightness").unwrap().record.checksum,
        blake3::hash(&replacement).to_hex().to_string()
    );

    // Failed update leaves previous bytes and record untouched.
    let error = registry
        .update_from_bytes(&manifest, b"not wasm", "3.0.0", None, None)
        .expect_err("invalid wasm must fail");
    assert_eq!(error.code(), "plugin.invalid");
    let current = registry.get("com.example.brightness").unwrap();
    assert_eq!(current.record.version, "2.1.0");
    assert_eq!(
        std::fs::read(current.path.join("plugin.wasm")).unwrap(),
        replacement
    );

    registry
        .set_enabled("com.example.brightness", true)
        .expect("enable");
    registry.remove("com.example.brightness").expect("remove");
    assert!(registry.list().expect("list").is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn custom_version_and_source_validation() {
    let root = common::temp_root("registry-validation");
    let manifest = common::effect_manifest("com.example.simple", Vec::new());
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let source = common::plugin_source(&root, &manifest, &wasm, Some("readme"));
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    let installed = registry
        .install_local(&source, Some("1.2.3"))
        .expect("custom version");
    assert_eq!(installed.record.version, "1.2.3");
    registry.remove("com.example.simple").expect("remove");

    // Missing marketplace.json and plugin.wasm are rejected.
    let missing_manifest = root.join("missing-manifest");
    std::fs::create_dir_all(&missing_manifest).unwrap();
    std::fs::write(missing_manifest.join("plugin.wasm"), &wasm).unwrap();
    assert!(registry
        .install_local(&missing_manifest, None)
        .is_err());

    let missing_wasm = root.join("missing-wasm");
    std::fs::create_dir_all(&missing_wasm).unwrap();
    std::fs::write(
        missing_wasm.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    assert!(registry.install_local(&missing_wasm, None).is_err());

    // Old manifest schema and path-traversal ids are rejected.
    let old_source = root.join("old-source");
    std::fs::create_dir_all(&old_source).unwrap();
    std::fs::write(old_source.join("plugin.wasm"), &wasm).unwrap();
    std::fs::write(
        old_source.join("marketplace.json"),
        r#"{
            "schema": "ninocut.plugin/v1",
            "id": "com.example.old",
            "name": "Old",
            "version": "1.0.0",
            "api_version": 1,
            "capabilities": ["effect"],
            "permissions": [],
            "entrypoints": { "wasm": "plugin.wasm" }
        }"#,
    )
    .unwrap();
    assert!(registry.install_local(&old_source, None).is_err());

    let mut bad_id = manifest.clone();
    bad_id.id = "../escape".to_string();
    let traversal_source = common::plugin_source(&root, &bad_id, &wasm, None);
    assert!(registry.install_local(&traversal_source, None).is_err());

    // Invalid wasm headers are rejected before installation.
    let mut bad_header = manifest.clone();
    bad_header.id = "com.example.bad-header".to_string();
    let bad_source = common::plugin_source(&root, &bad_header, b"not wasm", None);
    let error = registry
        .install_local(&bad_source, None)
        .expect_err("bad wasm header");
    assert_eq!(error.code(), "plugin.invalid");
    assert!(validate_wasm_header(&wasm).is_ok());

    // Oversized metadata is rejected.
    let mut huge = manifest.clone();
    huge.id = "com.example.huge".to_string();
    let huge_source = root.join("huge-source");
    std::fs::create_dir_all(&huge_source).unwrap();
    std::fs::write(huge_source.join("plugin.wasm"), &wasm).unwrap();
    std::fs::write(
        huge_source.join("marketplace.json"),
        format!("{{\"padding\":\"{}\"}}", "a".repeat(300 * 1024)),
    )
    .unwrap();
    assert!(registry.install_local(&huge_source, None).is_err());

    // Invalid version strings are rejected.
    let error = registry
        .install_local(&source, Some("not-a-version"))
        .expect_err("bad version");
    assert_eq!(error.code(), "plugin.invalid");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rejects_symlinks_and_corrupt_records() {
    let root = common::temp_root("registry-safety");
    let manifest = common::effect_manifest("com.example.safety", Vec::new());
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let source = common::plugin_source(&root, &manifest, &wasm, None);
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let installed = registry.install_local(&source, None).expect("install");

    // Tampering with installed wasm is detected on read.
    std::fs::write(installed.path.join("plugin.wasm"), b"\0asm\x01\0\0\0tamper").unwrap();
    let error = registry.get("com.example.safety").expect_err("tampered");
    assert_eq!(error.code(), "plugin.checksum");
    registry.remove("com.example.safety").expect("remove");
    drop(registry);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let linked = root.join("linked-source");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(
            linked.join("marketplace.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        symlink(root.join("real.wasm"), linked.join("plugin.wasm")).unwrap();
        std::fs::write(root.join("real.wasm"), &wasm).unwrap();
        let registry = PluginRegistry::new(root.join("registry-link")).expect("registry");
        let error = registry
            .install_local(&linked, None)
            .expect_err("symlink rejected");
        assert_eq!(error.code(), "plugin.unsafe_path");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn local_install_copies_and_validates_plugin_skills() {
    let root = common::temp_root("registry-skills");
    let mut manifest = common::v3_manifest("com.example.skilled", Vec::new());
    manifest.skills = vec![
        "SKILL.md".to_string(),
        "skills/glow/SKILL.md".to_string(),
    ];
    let wasm = common::compile_wat(common::V2_DEALLOC_WAT);
    let source = common::plugin_source(&root, &manifest, &wasm, None);
    std::fs::create_dir_all(source.join("skills/glow")).unwrap();
    std::fs::write(source.join("SKILL.md"), "# Root skill\n").unwrap();
    std::fs::write(source.join("skills/glow/SKILL.md"), "# Glow skill\n").unwrap();
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install skilled plugin");
    assert_eq!(installed.record.skills, manifest.skills);
    assert_eq!(
        installed.read_skills().expect("read skills"),
        vec![
            ("SKILL.md".to_string(), "# Root skill\n".to_string()),
            ("skills/glow/SKILL.md".to_string(), "# Glow skill\n".to_string()),
        ]
    );
    assert_eq!(
        std::fs::read_to_string(installed.path.join("SKILL.md")).unwrap(),
        "# Root skill\n"
    );
    assert_eq!(
        std::fs::read_to_string(installed.path.join("skills/glow/SKILL.md")).unwrap(),
        "# Glow skill\n"
    );
    let record_text =
        std::fs::read_to_string(installed.path.join("installed.json")).unwrap();
    let record_json: serde_json::Value = serde_json::from_str(&record_text).unwrap();
    assert_eq!(record_json["skills"], serde_json::json!(manifest.skills));
    let loaded = registry.get("com.example.skilled").expect("get skilled");
    assert_eq!(loaded.record.skills.len(), 2);

    // Updating replaces skills and omits the record field when empty.
    let mut replacement = manifest.clone();
    replacement.skills = Vec::new();
    let updated = registry
        .update_from_bytes(&replacement, &wasm, "2.0.0", None, None)
        .expect("update without skills");
    assert!(updated.record.skills.is_empty());
    assert!(!updated.path.join("SKILL.md").exists());
    assert!(!updated.path.join("skills").exists());
    let record_text =
        std::fs::read_to_string(updated.path.join("installed.json")).unwrap();
    let record_json: serde_json::Value = serde_json::from_str(&record_text).unwrap();
    assert!(record_json.get("skills").is_none());

    let mut skills = BTreeMap::new();
    skills.insert("SKILL.md".to_string(), b"# New skill\n".to_vec());
    let updated = registry
        .update_from_bytes_with_asset_and_skills(
            &{
                let mut m = replacement.clone();
                m.skills = vec!["SKILL.md".to_string()];
                m
            },
            &wasm,
            "2.1.0",
            None,
            None,
            None,
            &skills,
        )
        .expect("update with skills");
    assert_eq!(updated.record.skills, vec!["SKILL.md".to_string()]);
    assert_eq!(
        std::fs::read_to_string(updated.path.join("SKILL.md")).unwrap(),
        "# New skill\n"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rejects_invalid_skill_files_and_tampering() {
    let root = common::temp_root("registry-skills-reject");
    let wasm = common::compile_wat(common::V2_DEALLOC_WAT);
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    let mut missing = common::v3_manifest("com.example.missing-skill", Vec::new());
    missing.skills = vec!["SKILL.md".to_string()];
    let source = common::plugin_source(&root, &missing, &wasm, None);
    let error = registry
        .install_local(&source, None)
        .expect_err("missing skill");
    assert_eq!(error.code(), "plugin.not_found", "{error}");

    let mut empty_manifest = missing.clone();
    empty_manifest.id = "com.example.empty-skill".to_string();
    let source = common::plugin_source(&root, &empty_manifest, &wasm, None);
    std::fs::write(source.join("SKILL.md"), b"").unwrap();
    assert_eq!(
        registry.install_local(&source, None).unwrap_err().code(),
        "plugin.invalid"
    );
    std::fs::write(source.join("SKILL.md"), [0xffu8, 0xfe]).unwrap();
    assert_eq!(
        registry.install_local(&source, None).unwrap_err().code(),
        "plugin.invalid"
    );
    std::fs::write(source.join("SKILL.md"), vec![b'a'; 256 * 1024 + 1]).unwrap();
    assert_eq!(
        registry.install_local(&source, None).unwrap_err().code(),
        "plugin.invalid"
    );

    let mut unsafe_manifest = missing.clone();
    unsafe_manifest.id = "com.example.unsafe-skill".to_string();
    unsafe_manifest.skills = vec!["../SKILL.md".to_string()];
    assert!(unsafe_manifest.validate().is_err());

    let mut total_manifest = common::v3_manifest("com.example.total-skill", Vec::new());
    total_manifest.skills = (0..5)
        .map(|index| format!("skills/s{index}/SKILL.md"))
        .collect();
    let source = common::plugin_source(&root, &total_manifest, &wasm, None);
    for index in 0..5 {
        let directory = source.join(format!("skills/s{index}"));
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("SKILL.md"), vec![b'a'; 256 * 1024]).unwrap();
    }
    let error = registry
        .install_local(&source, None)
        .expect_err("total skill size");
    assert_eq!(error.code(), "plugin.invalid");

    let mut tamper_manifest = common::v3_manifest("com.example.tamper-skill", Vec::new());
    tamper_manifest.skills = vec!["SKILL.md".to_string()];
    let source = common::plugin_source(&root, &tamper_manifest, &wasm, None);
    std::fs::write(source.join("SKILL.md"), "# tamper test\n").unwrap();
    let installed = registry
        .install_local(&source, None)
        .expect("install tamper fixture");
    std::fs::remove_file(installed.path.join("SKILL.md")).unwrap();
    assert_eq!(
        registry.get("com.example.tamper-skill").unwrap_err().code(),
        "plugin.not_found"
    );

    #[cfg(unix)]
    {
        let mut symlink_manifest = common::v3_manifest("com.example.symlink-skill", Vec::new());
        symlink_manifest.skills = vec!["SKILL.md".to_string()];
        let source = common::plugin_source(&root, &symlink_manifest, &wasm, None);
        let _ = std::fs::remove_file(source.join("SKILL.md"));
        std::fs::write(root.join("real-skill.md"), "# real\n").unwrap();
        std::os::unix::fs::symlink(root.join("real-skill.md"), source.join("SKILL.md")).unwrap();
        let error = registry
            .install_local(&source, None)
            .expect_err("symlink skill");
        assert_eq!(error.code(), "plugin.unsafe_path");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn metadata_listing_matches_strict_listing_for_valid_plugins() {
    let root = common::temp_root("registry-metadata-parity");
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");

    let mut alpha_manifest = common::v3_manifest("com.example.alpha", Vec::new());
    alpha_manifest.skills = vec!["SKILL.md".to_string()];
    let alpha_wasm = common::compile_wat(common::V2_DEALLOC_WAT);
    let alpha_source = common::plugin_source(
        &root.join("alpha"),
        &alpha_manifest,
        &alpha_wasm,
        Some("# Alpha"),
    );
    std::fs::write(alpha_source.join("SKILL.md"), "# Alpha skill\n").unwrap();
    registry
        .install_local(&alpha_source, Some("1.0.0"))
        .expect("install alpha");

    let beta_manifest = common::effect_manifest(
        "com.example.beta",
        vec![common::float_param("amount", 0.25, Some(0.0), Some(1.0))],
    );
    let beta_wasm = common::compile_wat(common::EFFECT_WAT);
    let beta_source = common::plugin_source(
        &root.join("beta"),
        &beta_manifest,
        &beta_wasm,
        Some("# Beta"),
    );
    registry
        .install_local(&beta_source, Some("2.0.0"))
        .expect("install beta");

    let strict_list = registry.list().expect("strict list");
    let metadata_list = registry.list_metadata().expect("metadata list");
    assert_eq!(
        metadata_list
            .iter()
            .map(|plugin| plugin.record.id.as_str())
            .collect::<Vec<_>>(),
        vec!["com.example.alpha", "com.example.beta"]
    );
    assert_eq!(
        serde_json::to_value(&metadata_list).expect("metadata JSON"),
        serde_json::to_value(&strict_list).expect("strict JSON"),
    );

    let read_only = PluginRegistry::read_only(root.join("registry"));
    assert_eq!(
        serde_json::to_value(read_only.list_metadata().expect("read-only metadata list"))
            .expect("read-only metadata JSON"),
        serde_json::to_value(&strict_list).expect("strict JSON"),
    );
    for id in ["com.example.alpha", "com.example.beta"] {
        let strict = registry.get(id).expect("strict get");
        let metadata = registry.get_metadata(id).expect("metadata get");
        assert_eq!(
            serde_json::to_value(&metadata).expect("metadata JSON"),
            serde_json::to_value(&strict).expect("strict JSON"),
        );
        assert_eq!(
            serde_json::to_value(read_only.get_metadata(id).expect("read-only metadata get"))
                .expect("read-only metadata JSON"),
            serde_json::to_value(&strict).expect("strict JSON"),
        );
    }
    assert_eq!(
        registry
            .get_metadata("com.example.missing")
            .unwrap_err()
            .code(),
        "plugin.not_found"
    );
    assert_eq!(
        read_only
            .get_metadata("com.example.missing")
            .unwrap_err()
            .code(),
        "plugin.not_found"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn metadata_listing_skips_payload_skill_and_asset_reads() {
    let root = common::temp_root("registry-metadata-skip");
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let wasm = common::compile_wat(common::EFFECT_WAT);

    // Missing skill bodies are not read by the metadata path.
    let mut skill_manifest = common::v3_manifest("com.example.skill-skip", Vec::new());
    skill_manifest.skills = vec!["SKILL.md".to_string()];
    let source = common::plugin_source(&root.join("skill"), &skill_manifest, &wasm, None);
    std::fs::write(source.join("SKILL.md"), "# Skill\n").unwrap();
    let skill_installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install skill plugin");
    std::fs::remove_file(skill_installed.path.join("SKILL.md")).unwrap();
    assert_eq!(
        registry.get("com.example.skill-skip").unwrap_err().code(),
        "plugin.not_found"
    );
    let metadata = registry
        .get_metadata("com.example.skill-skip")
        .expect("metadata ignores skill body");
    assert_eq!(metadata.record.skills, vec!["SKILL.md".to_string()]);

    // plugin.wasm bytes and checksum are not read by the metadata path.
    let payload_manifest = common::effect_manifest("com.example.payload-skip", Vec::new());
    let source = common::plugin_source(&root.join("payload"), &payload_manifest, &wasm, None);
    let payload_installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install payload plugin");
    // A valid wasm header with different bytes fails the strict checksum
    // check without failing header validation first.
    std::fs::write(
        payload_installed.path.join("plugin.wasm"),
        b"\0asm\x01\0\0\0",
    )
    .unwrap();
    assert_eq!(
        registry
            .get("com.example.payload-skip")
            .unwrap_err()
            .code(),
        "plugin.checksum"
    );
    let metadata = registry
        .get_metadata("com.example.payload-skip")
        .expect("metadata ignores payload bytes");
    assert_eq!(metadata.record.checksum, payload_installed.record.checksum);

    // Recorded package asset trees are not walked by the metadata path.
    let assets_manifest = common::effect_manifest("com.example.assets-skip", Vec::new());
    let source = common::plugin_source(&root.join("assets"), &assets_manifest, &wasm, None);
    let assets_installed = registry
        .install_local(&source, Some("1.2.3"))
        .expect("install package metadata plugin");
    let record_path = assets_installed.path.join("installed.json");
    let original_record = std::fs::read(&record_path).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&original_record).unwrap();
    record["tag"] = serde_json::json!("v1.2.3");
    record["package"] = serde_json::json!({
        "format": "ninocut.ncx/v1",
        "version": "1.2.3",
        "checksum": "a".repeat(64),
        "sha256": "b".repeat(64),
        "assets": ["assets/presets/soft.json"],
    });
    std::fs::write(&record_path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    let strict_error = registry.get("com.example.assets-skip").unwrap_err();
    assert_eq!(strict_error.code(), "plugin.not_found", "{strict_error}");
    let metadata = registry
        .get_metadata("com.example.assets-skip")
        .expect("metadata skips asset walk");
    assert_eq!(
        metadata.record.package.as_ref().expect("package").assets,
        vec!["assets/presets/soft.json".to_string()]
    );

    // Metadata listing succeeds for all three even though strict listing fails.
    assert_eq!(registry.list_metadata().expect("metadata list").len(), 3);
    assert!(registry.list().is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn metadata_listing_validates_entrypoint_metadata_without_reading_it() {
    let root = common::temp_root("registry-metadata-bounds");
    let registry = PluginRegistry::new(root.join("registry")).expect("registry");
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let manifest = common::effect_manifest("com.example.bounds", Vec::new());
    let source = common::plugin_source(&root, &manifest, &wasm, None);
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install");
    let wasm_path = installed.path.join("plugin.wasm");

    // Missing entrypoint.
    std::fs::rename(&wasm_path, installed.path.join("plugin.wasm.bak")).unwrap();
    let error = registry.get_metadata("com.example.bounds").unwrap_err();
    assert_eq!(error.code(), "plugin.not_found", "{error}");
    std::fs::rename(installed.path.join("plugin.wasm.bak"), &wasm_path).unwrap();

    // Entrypoint directory instead of a regular file.
    std::fs::remove_file(&wasm_path).unwrap();
    std::fs::create_dir(&wasm_path).unwrap();
    let error = registry.get_metadata("com.example.bounds").unwrap_err();
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    std::fs::remove_dir(&wasm_path).unwrap();
    std::fs::write(&wasm_path, &wasm).unwrap();

    // Oversized entrypoint is rejected from file metadata alone.
    let oversized = std::fs::OpenOptions::new()
        .write(true)
        .open(&wasm_path)
        .unwrap();
    oversized.set_len(MAX_PLUGIN_WASM_BYTES + 1).unwrap();
    drop(oversized);
    let error = registry.get_metadata("com.example.bounds").unwrap_err();
    assert_eq!(error.code(), "plugin.package_limit", "{error}");
    std::fs::write(&wasm_path, &wasm).unwrap();

    #[cfg(unix)]
    {
        std::fs::remove_file(&wasm_path).unwrap();
        std::os::unix::fs::symlink(root.join("real.wasm"), &wasm_path).unwrap();
        std::fs::write(root.join("real.wasm"), &wasm).unwrap();
        let error = registry.get_metadata("com.example.bounds").unwrap_err();
        assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
        std::fs::remove_file(&wasm_path).unwrap();
        std::fs::write(&wasm_path, &wasm).unwrap();
    }

    // Malformed recorded checksums are rejected without hashing the payload.
    let record_path = installed.path.join("installed.json");
    let original_record = std::fs::read(&record_path).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&original_record).unwrap();
    record["checksum"] = serde_json::json!("not-a-digest");
    std::fs::write(&record_path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    let error = registry.get_metadata("com.example.bounds").unwrap_err();
    assert_eq!(error.code(), "plugin.checksum", "{error}");
    std::fs::write(&record_path, &original_record).unwrap();
    registry
        .get_metadata("com.example.bounds")
        .expect("metadata valid again");
    registry
        .get("com.example.bounds")
        .expect("strict path still valid");

    // Read-only construction and metadata listing never create directories.
    let missing_root = root.join("never-created");
    let read_only = PluginRegistry::read_only(missing_root.clone());
    assert!(read_only.list_metadata().expect("metadata list").is_empty());
    assert!(read_only.list().expect("strict list").is_empty());
    assert_eq!(
        read_only
            .get_metadata("com.example.bounds")
            .unwrap_err()
            .code(),
        "plugin.not_found"
    );
    assert!(
        !missing_root.exists(),
        "read-only registry must not create directories"
    );

    // new() keeps its create-if-missing behavior for install/update writes.
    let created = PluginRegistry::new(root.join("created")).expect("create registry");
    assert!(created.root().join("plugins").is_dir());
    assert!(created.list_metadata().expect("metadata list").is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn registry_rejects_linked_root_and_plugins_directory() {
    let root = common::temp_root("registry-linked-dirs");
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "outside-before").unwrap();
    let outside_entries = std::fs::read_dir(&outside).unwrap().count();

    // A linked registry root is rejected by create and read-only paths.
    let linked_root = root.join("linked-root");
    if !common::try_link_dir(&outside, &linked_root) {
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let error = PluginRegistry::new(linked_root.clone()).expect_err("linked root");
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    let read_only = PluginRegistry::read_only(linked_root.clone());
    assert_eq!(read_only.list().unwrap_err().code(), "plugin.unsafe_path");
    assert_eq!(
        read_only.list_metadata().unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        read_only
            .get_metadata("com.example.missing")
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    common::remove_dir_link(&linked_root);

    // A linked `plugins/` directory under a real root is rejected too.
    let registry_root = root.join("registry");
    std::fs::create_dir_all(&registry_root).unwrap();
    let plugins = registry_root.join("plugins");
    if !common::try_link_dir(&outside, &plugins) {
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let error = PluginRegistry::new(registry_root.clone()).expect_err("linked plugins");
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    let read_only = PluginRegistry::read_only(registry_root.clone());
    assert_eq!(read_only.list().unwrap_err().code(), "plugin.unsafe_path");
    assert_eq!(
        read_only.list_metadata().unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        read_only.get("com.example.missing").unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        read_only
            .get_metadata("com.example.missing")
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    common::remove_dir_link(&plugins);

    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        outside_entries,
        "outside directory must not be modified"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn install_update_and_remove_reject_linked_target_and_staging() {
    let root = common::temp_root("registry-linked-install");
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "outside-before").unwrap();
    let manifest = common::effect_manifest("com.example.linked-install", Vec::new());
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let source = common::plugin_source(&root.join("install-source"), &manifest, &wasm, None);
    let registry = PluginRegistry::new(root.join("registry")).unwrap();

    // Pre-existing linked plugin destination directory.
    let target = registry.root().join("plugins").join(&manifest.id);
    if !common::try_link_dir(&outside, &target) {
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let error = registry
        .install_local(&source, Some("1.0.0"))
        .expect_err("linked target");
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    common::remove_dir_link(&target);

    // Pre-existing linked staging directory blocks installs before writing.
    let staging = registry.root().join("staging");
    if !common::try_link_dir(&outside, &staging) {
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let error = registry
        .install_local(&source, Some("1.0.0"))
        .expect_err("linked staging");
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
    common::remove_dir_link(&staging);

    // Valid install, update, and remove still succeed.
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("valid install");
    assert_eq!(installed.record.version, "1.0.0");

    // Linked staging also blocks update and removal without mutation.
    std::fs::remove_dir(registry.root().join("staging")).unwrap();
    if common::try_link_dir(&outside, &registry.root().join("staging")) {
        let error = registry
            .update_from_bytes(&manifest, &wasm, "1.1.0", None, None)
            .expect_err("update with linked staging");
        assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
        let error = registry
            .remove(&manifest.id)
            .expect_err("remove with linked staging");
        assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
        assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
        common::remove_dir_link(&registry.root().join("staging"));
        assert_eq!(
            registry.get(&manifest.id).expect("plugin intact").record.version,
            "1.0.0"
        );
    }

    let mut replacement = wasm.clone();
    replacement.extend_from_slice(b"next");
    let updated = registry
        .update_from_bytes(&manifest, &replacement, "1.1.0", None, None)
        .expect("valid update");
    assert_eq!(updated.record.version, "1.1.0");
    registry.remove(&manifest.id).expect("valid remove");
    assert!(registry.list().expect("list").is_empty());
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn registry_operations_reject_linked_plugin_directory() {
    let root = common::temp_root("registry-linked-plugin-dir");
    let outside = root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "outside-before").unwrap();
    let manifest = common::effect_manifest("com.example.linked-plugin", Vec::new());
    let wasm = common::compile_wat(common::EFFECT_WAT);
    let source = common::plugin_source(&root.join("plugin-source"), &manifest, &wasm, None);
    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install fixture");

    let backup = root.join("plugin-backup");
    std::fs::rename(&installed.path, &backup).unwrap();
    if !common::try_link_dir(&outside, &installed.path) {
        std::fs::rename(&backup, &installed.path).unwrap();
        let _ = std::fs::remove_dir_all(root);
        return;
    }

    let read_only = PluginRegistry::read_only(registry.root().to_path_buf());
    assert_eq!(read_only.list().unwrap_err().code(), "plugin.unsafe_path");
    assert_eq!(
        read_only.list_metadata().unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry.get(&manifest.id).unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry
            .get_metadata(&manifest.id)
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry.remove(&manifest.id).unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry
            .update_from_bytes(&manifest, &wasm, "1.1.0", None, None)
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry
            .install_local(&source, Some("1.0.0"))
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);

    common::remove_dir_link(&installed.path);
    std::fs::rename(&backup, &installed.path).unwrap();
    assert_eq!(
        registry.get(&manifest.id).expect("restored plugin").record.version,
        "1.0.0"
    );
    registry.remove(&manifest.id).expect("valid remove");
    assert!(registry.list().expect("list").is_empty());
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn skill_reads_and_removal_reject_linked_skill_directory() {
    let root = common::temp_root("registry-linked-skills");
    let outside = root.join("outside");
    std::fs::create_dir_all(outside.join("nested")).unwrap();
    let sentinel = outside.join("sentinel.txt");
    let outside_skill = outside.join("nested/SKILL.md");
    std::fs::write(&sentinel, "outside-before").unwrap();
    std::fs::write(&outside_skill, "# OUTSIDE-SKILL\n").unwrap();
    let outside_entries = std::fs::read_dir(&outside).unwrap().count();

    let wasm = common::compile_wat(common::V2_DEALLOC_WAT);

    // A source skill directory link must be rejected before reading through it.
    let mut linked_manifest = common::v3_manifest("com.example.linked-source-skill", Vec::new());
    linked_manifest.skills = vec!["skills/nested/SKILL.md".to_string()];
    let linked_source =
        common::plugin_source(&root.join("linked-source-base"), &linked_manifest, &wasm, None);
    if !common::try_link_dir(&outside, &linked_source.join("skills")) {
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    let registry = PluginRegistry::new(root.join("registry")).unwrap();
    let error = registry
        .install_local(&linked_source, None)
        .expect_err("linked source skill dir");
    assert_eq!(error.code(), "plugin.unsafe_path", "{error}");
    assert_eq!(std::fs::read(&outside_skill).unwrap(), b"# OUTSIDE-SKILL\n");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    common::remove_dir_link(&linked_source.join("skills"));

    // A valid install still succeeds.
    let mut manifest = common::v3_manifest("com.example.linked-skills", Vec::new());
    manifest.skills = vec![
        "SKILL.md".to_string(),
        "skills/nested/SKILL.md".to_string(),
    ];
    let source = common::plugin_source(&root.join("skill-source"), &manifest, &wasm, None);
    std::fs::write(source.join("SKILL.md"), "# Root skill\n").unwrap();
    std::fs::create_dir_all(source.join("skills/nested")).unwrap();
    std::fs::write(source.join("skills/nested/SKILL.md"), "# Nested skill\n").unwrap();
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install skills");

    // Replacing the installed skills directory with a link is rejected on
    // reads, updates, and removal, and removal restores the plugin intact.
    let skills_backup = root.join("skills-backup");
    std::fs::rename(installed.path.join("skills"), &skills_backup).unwrap();
    if !common::try_link_dir(&outside, &installed.path.join("skills")) {
        std::fs::rename(&skills_backup, installed.path.join("skills")).unwrap();
        let _ = std::fs::remove_dir_all(root);
        return;
    }
    assert_eq!(
        installed.read_skills().unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert_eq!(
        registry.get(&manifest.id).unwrap_err().code(),
        "plugin.unsafe_path"
    );
    let metadata = registry
        .get_metadata(&manifest.id)
        .expect("metadata skips skill reads");
    assert_eq!(metadata.record.skills, manifest.skills);
    assert_eq!(
        registry.remove(&manifest.id).unwrap_err().code(),
        "plugin.unsafe_path"
    );
    assert!(
        installed.path.join("SKILL.md").is_file(),
        "failed removal must restore the plugin directory"
    );
    assert_eq!(
        registry
            .update_from_bytes(&manifest, &wasm, "2.0.0", None, None)
            .unwrap_err()
            .code(),
        "plugin.unsafe_path"
    );
    assert_eq!(std::fs::read(&outside_skill).unwrap(), b"# OUTSIDE-SKILL\n");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        outside_entries,
        "outside directory must not be modified"
    );

    common::remove_dir_link(&installed.path.join("skills"));
    std::fs::rename(&skills_backup, installed.path.join("skills")).unwrap();
    assert_eq!(
        installed.read_skills().expect("restored skills").len(),
        2
    );
    registry.remove(&manifest.id).expect("valid remove");
    assert!(registry.list().expect("list").is_empty());
    assert_eq!(std::fs::read(&outside_skill).unwrap(), b"# OUTSIDE-SKILL\n");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside-before");
    let _ = std::fs::remove_dir_all(root);
}
