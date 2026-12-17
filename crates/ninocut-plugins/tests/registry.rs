//! Local plugin registry lifecycle and safety integration tests.

mod common;

use std::collections::BTreeMap;

use ninocut_plugins::manifest::validate_wasm_header;
use ninocut_plugins::PluginRegistry;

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
