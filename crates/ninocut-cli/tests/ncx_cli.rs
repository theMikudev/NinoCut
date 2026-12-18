mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ninocut_plugins::{blake3_hex, sha256_hex};
use serde_json::{json, Value};

const WASM: &[u8] = b"\0asm\x01\0\0\0";

fn run(args: &[&str], envs: &[(&str, String)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run ninocut")
}

fn v3_manifest(id: &str) -> Value {
    json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": "NCX CLI Plugin",
        "type": "effect",
        "description": "CLI .ncx test fixture",
        "author": "NinoCut tests",
        "license": "MIT",
        "skills": ["SKILL.md", "skills/ui/SKILL.md"],
        "effect": {
            "name": "NCX CLI Effect",
            "description": "Fixture",
            "params": [
                { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0 }
            ]
        }
    })
}

fn v2_manifest(id: &str) -> Value {
    json!({
        "schema": "ninocut.plugin/v2",
        "id": id,
        "name": "NCX Legacy CLI Plugin",
        "type": "effect",
        "effect": {
            "name": "NCX Legacy CLI Effect",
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

fn v3_entries(
    manifest: &Value,
    version: &str,
    wasm: &[u8],
    asset_name: &str,
    asset_body: &str,
) -> BTreeMap<String, Vec<u8>> {
    let wrapper = json!({
        "schema": "ninocut.plugin-package/v1",
        "version": version,
        "effect_version": version,
        "plugin": manifest,
        "effect_wasm": {
            "size": wasm.len(),
            "blake3": blake3_hex(wasm),
            "sha256": sha256_hex(wasm),
        }
    });
    let mut entries = BTreeMap::new();
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    entries.insert("effect.wasm".to_string(), wasm.to_vec());
    entries.insert("README.md".to_string(), b"# NCX CLI\n".to_vec());
    entries.insert("SKILL.md".to_string(), b"# Root skill\n".to_vec());
    entries.insert("skills/ui/SKILL.md".to_string(), b"# UI skill\n".to_vec());
    entries.insert(asset_name.to_string(), asset_body.as_bytes().to_vec());
    entries
}

fn v3_package(
    manifest: &Value,
    version: &str,
    wasm: &[u8],
    asset_name: &str,
    asset_body: &str,
) -> Vec<u8> {
    zip_bytes(
        v3_entries(manifest, version, wasm, asset_name, asset_body)
            .into_iter()
            .collect(),
    )
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn find_capability<'a>(commands: &'a [Value], name: &str) -> &'a Value {
    commands
        .iter()
        .find(|entry| entry["command"] == name)
        .unwrap_or_else(|| panic!("missing capability {name}"))
}

#[test]
fn ncx_inspect_install_list_skills_assets_update_and_remove() {
    let root = common::unique_root("ncx-cli");
    let plugin_root = root.join("registry").join("plugins");
    let envs = [(
        "NINOCUT_PLUGIN_ROOT",
        plugin_root.display().to_string(),
    )];
    let manifest = v3_manifest("com.example.ncxcli");
    let bytes = v3_package(
        &manifest,
        "1.2.3",
        WASM,
        "assets/presets/soft.json",
        "{\"intensity\":0.5}",
    );
    let package_path = root.join("plugin.ncx");
    write_file(&package_path, &bytes);
    let package_text = package_path.to_string_lossy().into_owned();

    // inspect is non-mutating and never creates the registry.
    let inspect = run(&["plugin", "inspect", &package_text, "--json"], &envs);
    assert!(
        inspect.status.success(),
        "inspect failed: stdout={} stderr={}",
        String::from_utf8_lossy(&inspect.stdout),
        String::from_utf8_lossy(&inspect.stderr)
    );
    let value = common::json(&inspect);
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "plugin.inspect");
    let data = common::ok(&value);
    assert_eq!(data["format"], "ninocut.ncx/v1");
    assert_eq!(data["schema"], "ninocut.plugin-package/v1");
    assert_eq!(data["version"], "1.2.3");
    assert_eq!(data["effect_version"], "1.2.3");
    assert_eq!(data["tag"], "v1.2.3");
    assert_eq!(data["id"], "com.example.ncxcli");
    assert_eq!(data["name"], "NCX CLI Plugin");
    assert_eq!(data["plugin_schema"], "ninocut.plugin/v3");
    assert_eq!(data["effect"]["name"], "NCX CLI Effect");
    assert_eq!(data["manifest"]["id"], "com.example.ncxcli");
    assert_eq!(data["package"]["size"], bytes.len() as u64);
    assert_eq!(data["package"]["blake3"], blake3_hex(&bytes));
    assert_eq!(data["package"]["sha256"], sha256_hex(&bytes));
    assert_eq!(data["wasm"]["size"], WASM.len() as u64);
    assert_eq!(data["wasm"]["blake3"], blake3_hex(WASM));
    assert_eq!(data["wasm"]["sha256"], sha256_hex(WASM));
    assert_eq!(
        data["skills"],
        json!(["SKILL.md", "skills/ui/SKILL.md"])
    );
    assert_eq!(data["assets"], json!(["assets/presets/soft.json"]));
    let files = data["files"].as_array().unwrap();
    assert!(files.iter().any(|file| file["path"] == "manifest.json"
        && file["kind"] == "manifest"
        && file["blake3"] == blake3_hex(&serde_json::to_vec_pretty(&json!({
            "schema": "ninocut.plugin-package/v1",
            "version": "1.2.3",
            "effect_version": "1.2.3",
            "plugin": manifest,
            "effect_wasm": {
                "size": WASM.len(),
                "blake3": blake3_hex(WASM),
                "sha256": sha256_hex(WASM),
            }
        })).unwrap())));
    assert!(files.iter().any(|file| file["path"] == "assets/presets/soft.json"
        && file["kind"] == "asset"));
    assert!(!plugin_root.exists(), "inspect must not create registry dirs");

    let human = run(&["plugin", "inspect", &package_text], &envs);
    assert!(human.status.success());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("ninocut.ncx/v1 1.2.3"));
    assert!(human_text.contains("com.example.ncxcli"));
    assert!(!plugin_root.exists());

    // install extracts validated package content into the registry.
    let install = run(&["plugin", "install", &package_text, "--json"], &envs);
    assert!(
        install.status.success(),
        "install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    assert_eq!(value["ok"], true);
    assert_eq!(value["command"], "plugin.install");
    let installed = common::ok(&value);
    assert_eq!(installed["id"], "com.example.ncxcli");
    assert_eq!(installed["version"], "1.2.3");
    assert_eq!(installed["tag"], "v1.2.3");
    assert_eq!(installed["enabled"], true);
    assert_eq!(installed["checksum"], blake3_hex(WASM));
    assert_eq!(installed["package"]["format"], "ninocut.ncx/v1");
    assert_eq!(installed["package"]["version"], "1.2.3");
    assert_eq!(installed["package"]["effect_version"], "1.2.3");
    assert_eq!(installed["package"]["checksum"], blake3_hex(&bytes));
    assert_eq!(installed["package"]["sha256"], sha256_hex(&bytes));
    assert_eq!(
        installed["package"]["assets"],
        json!(["assets/presets/soft.json"])
    );
    assert_eq!(
        installed["skills"],
        json!(["SKILL.md", "skills/ui/SKILL.md"])
    );
    let installed_dir = PathBuf::from(installed["path"].as_str().unwrap());
    assert!(installed_dir.join("marketplace.json").is_file());
    assert!(installed_dir.join("plugin.wasm").is_file());
    assert!(installed_dir.join("README.md").is_file());
    assert!(installed_dir.join("SKILL.md").is_file());
    assert!(installed_dir.join("skills/ui/SKILL.md").is_file());
    assert_eq!(
        std::fs::read(installed_dir.join("assets/presets/soft.json")).unwrap(),
        b"{\"intensity\":0.5}"
    );

    // compact installed index exposes paths/provenance, not skill documentation.
    let list = run(&["plugin", "list", "--json"], &envs);
    assert!(list.status.success());
    let list_text = String::from_utf8_lossy(&list.stdout);
    assert!(!list_text.contains("Root skill"));
    assert!(!list_text.contains("UI skill"));
    let value = common::json(&list);
    assert_eq!(value["data"].as_array().unwrap().len(), 1);
    assert_eq!(value["data"][0]["id"], "com.example.ncxcli");
    assert_eq!(value["data"][0]["package"]["version"], "1.2.3");
    assert_eq!(
        value["data"][0]["package"]["assets"],
        json!(["assets/presets/soft.json"])
    );
    assert_eq!(
        value["data"][0]["skills"],
        json!(["SKILL.md", "skills/ui/SKILL.md"])
    );

    // embedded skills are delivered through --get-skills.
    let destination = root.join("skills-out");
    let extracted = run(
        &[
            "--get-skills",
            "--dir",
            destination.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(extracted.status.success());
    let value = common::json(&extracted);
    let data = common::ok(&value);
    assert_eq!(data["written"], 11);
    assert_eq!(data["skills"].as_array().unwrap().len(), 10);
    let skills: Vec<&str> = data["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(skills.contains(&"plugin-com.example.ncxcli"));
    assert!(skills.contains(&"plugin-com.example.ncxcli-ui"));
    assert_eq!(
        std::fs::read_to_string(
            destination
                .join("skills/plugin-com.example.ncxcli/SKILL.md")
        )
        .unwrap(),
        "# Root skill\n"
    );
    assert_eq!(
        std::fs::read_to_string(
            destination
                .join("skills/plugin-com.example.ncxcli-ui/SKILL.md")
        )
        .unwrap(),
        "# UI skill\n"
    );

    let disable = run(&["plugin", "disable", "com.example.ncxcli", "--json"], &envs);
    assert!(disable.status.success());
    let disabled_destination = root.join("skills-disabled");
    let disabled = run(
        &[
            "--get-skills",
            "--dir",
            disabled_destination.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(disabled.status.success());
    let value = common::json(&disabled);
    assert_eq!(common::ok(&value)["written"], 9);
    assert_eq!(common::ok(&value)["skills"].as_array().unwrap().len(), 8);
    let enable = run(&["plugin", "enable", "com.example.ncxcli", "--json"], &envs);
    assert!(enable.status.success());

    // Reinstalling an updated .ncx updates atomically and preserves enabled.
    let updated_manifest = v3_manifest("com.example.ncxcli");
    let updated_wasm = b"\0asm\x01\0\0\0\x01";
    let updated_bytes = v3_package(
        &updated_manifest,
        "1.3.0",
        updated_wasm,
        "assets/presets/bold.json",
        "{\"intensity\":1.5}",
    );
    let updated_path = root.join("plugin-update.ncx");
    write_file(&updated_path, &updated_bytes);
    let updated_text = updated_path.to_string_lossy().into_owned();
    let update = run(&["plugin", "install", &updated_text, "--json"], &envs);
    assert!(
        update.status.success(),
        "update failed: stdout={} stderr={}",
        String::from_utf8_lossy(&update.stdout),
        String::from_utf8_lossy(&update.stderr)
    );
    let value = common::json(&update);
    let updated = common::ok(&value);
    assert_eq!(updated["version"], "1.3.0");
    assert_eq!(updated["tag"], "v1.3.0");
    assert_eq!(updated["enabled"], true);
    assert_eq!(updated["package"]["version"], "1.3.0");
    assert_eq!(updated["package"]["checksum"], blake3_hex(&updated_bytes));
    assert_eq!(updated["package"]["sha256"], sha256_hex(&updated_bytes));
    assert_eq!(
        updated["package"]["assets"],
        json!(["assets/presets/bold.json"])
    );
    let updated_dir = PathBuf::from(updated["path"].as_str().unwrap());
    assert!(!updated_dir.join("assets/presets/soft.json").exists());
    assert_eq!(
        std::fs::read(updated_dir.join("assets/presets/bold.json")).unwrap(),
        b"{\"intensity\":1.5}"
    );

    // Human output distinguishes update from initial install.
    let human_install = run(&["plugin", "install", &package_text], &envs);
    assert!(human_install.status.success());
    let stdout = String::from_utf8_lossy(&human_install.stdout);
    assert!(stdout.contains("updated com.example.ncxcli 1.2.3"), "{stdout}");
    let reinstall = run(&["plugin", "install", &package_text, "--json"], &envs);
    assert!(reinstall.status.success());

    let remove = run(&["plugin", "remove", "com.example.ncxcli", "--json"], &envs);
    assert!(remove.status.success());
    let removed = common::json(&remove);
    assert_eq!(common::ok(&removed)["removed"], "com.example.ncxcli");
    let list = run(&["plugin", "list", "--json"], &envs);
    assert!(list.status.success());
    assert_eq!(
        common::json(&list)["data"].as_array().unwrap().len(),
        0
    );

    // Legacy v2 packages install unchanged (no skills).
    let v2 = v2_manifest("com.example.legacycli");
    let wrapper = json!({
        "schema": "ninocut.plugin-package/v1",
        "version": "0.4.0",
        "plugin": v2,
    });
    let mut v2_entries = BTreeMap::new();
    v2_entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    v2_entries.insert("effect.wasm".to_string(), WASM.to_vec());
    let v2_bytes = zip_bytes(v2_entries.into_iter().collect());
    let v2_path = root.join("legacy.ncx");
    write_file(&v2_path, &v2_bytes);
    let v2_text = v2_path.to_string_lossy().into_owned();
    let v2_install = run(&["plugin", "install", &v2_text, "--json"], &envs);
    assert!(
        v2_install.status.success(),
        "v2 install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&v2_install.stdout),
        String::from_utf8_lossy(&v2_install.stderr)
    );
    let v2_value = common::json(&v2_install);
    assert_eq!(common::ok(&v2_value)["version"], "0.4.0");
    assert_eq!(common::ok(&v2_value)["tag"], "v0.4.0");
    assert_eq!(
        common::ok(&v2_value)["package"]["format"],
        "ninocut.ncx/v1"
    );
    let v2_list = run(&["plugin", "list", "--json"], &envs);
    assert!(v2_list.status.success());
    assert_eq!(common::json(&v2_list)["data"].as_array().unwrap().len(), 1);

    // Version override and wrong-extension files are rejected clearly.
    let override_error = run(
        &[
            "plugin",
            "install",
            &package_text,
            "--version",
            "9.9.9",
            "--json",
        ],
        &envs,
    );
    assert!(!override_error.status.success());
    let value = common::json(&override_error);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--version"));

    let wrong_ext = root.join("plugin.zip");
    write_file(&wrong_ext, &bytes);
    let wrong = run(
        &[
            "plugin",
            "install",
            wrong_ext.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(!wrong.status.success());
    assert_eq!(common::json(&wrong)["error"]["code"], "invalid_argument");

    let missing = run(
        &[
            "plugin",
            "install",
            root.join("missing.ncx").to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(!missing.status.success());
    assert_eq!(common::json(&missing)["error"]["code"], "not_found");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ncx_inspect_and_install_reject_malicious_packages() {
    let root = common::unique_root("ncx-cli-bad");
    let plugin_root = root.join("registry");
    let envs = [(
        "NINOCUT_PLUGIN_ROOT",
        plugin_root.display().to_string(),
    )];
    let manifest = v3_manifest("com.example.badcli");

    let mut entries = v3_entries(
        &manifest,
        "1.0.0",
        WASM,
        "assets/presets/soft.json",
        "{}",
    );
    entries.insert("../evil.txt".to_string(), b"escape".to_vec());
    let bad_path = root.join("traversal.ncx");
    write_file(&bad_path, &zip_bytes(entries.into_iter().collect()));
    let bad_text = bad_path.to_string_lossy().into_owned();

    let inspect = run(&["plugin", "inspect", &bad_text, "--json"], &envs);
    assert!(!inspect.status.success());
    let value = common::json(&inspect);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unsafe"));

    let install = run(&["plugin", "install", &bad_text, "--json"], &envs);
    assert!(!install.status.success());
    let value = common::json(&install);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unsafe"));

    // Tampered checksum metadata is rejected with checksum diagnostics.
    let wrapper = json!({
        "schema": "ninocut.plugin-package/v1",
        "version": "1.0.0",
        "plugin": manifest,
        "effect_wasm": {
            "size": WASM.len(),
            "blake3": "0".repeat(64),
            "sha256": sha256_hex(WASM),
        }
    });
    let mut entries = BTreeMap::new();
    entries.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&wrapper).unwrap(),
    );
    entries.insert("effect.wasm".to_string(), WASM.to_vec());
    entries.insert("README.md".to_string(), b"# Bad\n".to_vec());
    entries.insert("SKILL.md".to_string(), b"# Root\n".to_vec());
    entries.insert("skills/ui/SKILL.md".to_string(), b"# UI\n".to_vec());
    let checksum_path = root.join("checksum.ncx");
    write_file(
        &checksum_path,
        &zip_bytes(entries.into_iter().collect()),
    );
    let checksum_install = run(
        &[
            "plugin",
            "install",
            checksum_path.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(!checksum_install.status.success());
    let value = common::json(&checksum_install);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("checksum"));

    assert_eq!(wrapper["schema"], "ninocut.plugin-package/v1");
    let list = run(&["plugin", "list", "--json"], &envs);
    assert!(list.status.success());
    assert_eq!(common::json(&list)["data"].as_array().unwrap().len(), 0);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ncx_capabilities_and_sdk_builder_roundtrip() {
    let root = common::unique_root("ncx-cli-sdk");
    let plugin_root = root.join("registry");
    let envs = [(
        "NINOCUT_PLUGIN_ROOT",
        plugin_root.display().to_string(),
    )];

    let capabilities = run(&["capabilities", "--json"], &envs);
    assert!(capabilities.status.success());
    let value = common::json(&capabilities);
    let commands = value["data"].as_array().unwrap();
    let inspect = find_capability(commands, "plugin.inspect");
    assert_eq!(inspect["implemented"], true);
    assert_eq!(inspect["mutating"], false);
    assert_eq!(inspect["requires_session"], false);
    let install = find_capability(commands, "plugin.install");
    assert_eq!(install["implemented"], true);
    assert!(install["summary"].as_str().unwrap().contains(".ncx"));

    // Build a real project with the SDK builder library; it auto-creates
    // plugin.wasm and plugin.ncx.
    let project = root.join("sdk-project");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.sdkbuild",
        "name": "SDK Packaged Effect",
        "type": "effect",
        "skills": ["SKILL.md"],
        "effect": {
            "name": "SDK Packaged Effect",
            "params": [
                { "name": "amount", "type": "float", "default": 0.5, "min": 0.0, "max": 1.0 }
            ]
        }
    });
    write_file(
        &project.join("marketplace.json"),
        serde_json::to_vec_pretty(&manifest).unwrap().as_slice(),
    );
    write_file(&project.join("README.md"), b"# SDK Packaged Effect\n");
    write_file(&project.join("effect.ncut"), b"shader {\n  r = r;\n}\n");
    write_file(&project.join("SKILL.md"), b"# SDK skill\n");
    write_file(
        &project.join("assets/presets/one.json"),
        b"{\"amount\":0.25}",
    );
    let outcome = ninocut_plugin_builder::builder::build(
        &ninocut_plugin_builder::builder::BuildRequest {
            dir: project.clone(),
            out: None,
            check: false,
        },
    )
    .expect("SDK builder packages project");
    assert!(project.join("plugin.wasm").is_file());
    let package_path = outcome
        .package_output
        .clone()
        .expect("builder wrote plugin.ncx");
    assert_eq!(package_path, project.join("plugin.ncx"));
    assert!(package_path.is_file());
    let package = outcome.package.as_ref().expect("package outcome");
    assert_eq!(package.version, "0.1.0");
    assert_eq!(package.tag, "v0.1.0");
    assert_eq!(package.assets, vec!["assets/presets/one.json"]);
    assert_eq!(package.skills, vec!["SKILL.md"]);

    let package_text = package_path.to_string_lossy().into_owned();
    let inspect = run(&["plugin", "inspect", &package_text, "--json"], &envs);
    assert!(
        inspect.status.success(),
        "inspect SDK package failed: stdout={} stderr={}",
        String::from_utf8_lossy(&inspect.stdout),
        String::from_utf8_lossy(&inspect.stderr)
    );
    let value = common::json(&inspect);
    let data = common::ok(&value);
    assert_eq!(data["id"], "com.example.sdkbuild");
    assert_eq!(data["version"], "0.1.0");
    assert_eq!(data["package"]["blake3"], package.blake3);
    assert_eq!(data["package"]["sha256"], package.sha256);
    assert_eq!(data["skills"], json!(["SKILL.md"]));
    assert_eq!(data["assets"], json!(["assets/presets/one.json"]));
    assert_eq!(data["manifest"]["effect"]["params"][0]["name"], "amount");

    let install = run(&["plugin", "install", &package_text, "--json"], &envs);
    assert!(
        install.status.success(),
        "install SDK package failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let value = common::json(&install);
    let installed = common::ok(&value);
    assert_eq!(installed["id"], "com.example.sdkbuild");
    assert_eq!(installed["package"]["version"], "0.1.0");
    assert_eq!(installed["package"]["checksum"], package.blake3);
    assert_eq!(installed["package"]["sha256"], package.sha256);
    let installed_dir = PathBuf::from(installed["path"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(installed_dir.join("SKILL.md")).unwrap(),
        "# SDK skill\n"
    );
    assert_eq!(
        std::fs::read(installed_dir.join("assets/presets/one.json")).unwrap(),
        b"{\"amount\":0.25}"
    );

    let destination = root.join("skills");
    let extracted = run(
        &[
            "--get-skills",
            "--dir",
            destination.to_str().unwrap(),
            "--json",
        ],
        &envs,
    );
    assert!(extracted.status.success());
    let value = common::json(&extracted);
    assert_eq!(common::ok(&value)["written"], 10);
    assert_eq!(
        std::fs::read_to_string(
            destination.join("skills/plugin-com.example.sdkbuild/SKILL.md")
        )
        .unwrap(),
        "# SDK skill\n"
    );

    let remove = run(&["plugin", "remove", "com.example.sdkbuild", "--json"], &envs);
    assert!(remove.status.success());

    let _ = std::fs::remove_dir_all(root);
}
