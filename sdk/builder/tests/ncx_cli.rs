use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

const TEMPLATE_MARKETPLACE: &str = include_str!("../../template/marketplace.json");
const TEMPLATE_README: &str = include_str!("../../template/README.md");
const TEMPLATE_EFFECT: &str = include_str!("../../template/effect.ncut");

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ninocut-plugin-builder-ncx-{}-{}-{}",
            std::process::id(),
            label,
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, name: &str, contents: &[u8]) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(target, contents).unwrap();
    }

    fn copy_template(&self) {
        self.write("marketplace.json", TEMPLATE_MARKETPLACE.as_bytes());
        self.write("README.md", TEMPLATE_README.as_bytes());
        self.write("effect.ncut", TEMPLATE_EFFECT.as_bytes());
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_ninocut-plugin-builder")
}

fn run(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("builder binary runs")
}

fn json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is UTF-8");
    assert_eq!(text.lines().count(), 1, "JSON mode must print one line: {text}");
    serde_json::from_str(text.trim()).expect("stdout is JSON")
}

fn v3_project(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    dir.write(
        "marketplace.json",
        json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.builderncx",
            "name": "Builder NCX Effect",
            "type": "effect",
            "description": "Builder package fixture",
            "author": "NinoCut tests",
            "license": "MIT",
            "skills": ["SKILL.md"],
            "effect": {
                "name": "Builder NCX Effect",
                "params": [
                    { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0 }
                ]
            }
        })
        .to_string()
        .as_bytes(),
    );
    dir.write("README.md", b"# Builder NCX Effect\n");
    dir.write("effect.ncut", b"shader {\n  r = r;\n}\n");
    dir.write("SKILL.md", b"# Builder skill\n");
    dir.write("assets/presets/soft.json", b"{\"intensity\":0.5}");
    dir
}

fn read_zip_entries(bytes: &[u8]) -> (Vec<String>, Vec<(String, Vec<u8>)>) {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
    let mut names = Vec::new();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        names.push(name.clone());
        entries.push((name, data));
    }
    (names, entries)
}

#[test]
fn builder_creates_deterministic_ncx_package_with_assets_and_metadata() {
    let dir = v3_project("deterministic");
    let dir_text = dir.path().to_string_lossy().into_owned();
    let output = run(&["--dir", &dir_text, "--package-version", "1.2.3", "--json"]);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value = json(&output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["mode"], "build");
    assert!(value["output"]
        .as_str()
        .unwrap()
        .ends_with("plugin.wasm"));
    assert!(value["package_output"]
        .as_str()
        .unwrap()
        .ends_with("plugin.ncx"));
    assert_eq!(value["package_version"], "1.2.3");
    assert_eq!(value["package_tag"], "v1.2.3");
    assert_eq!(value["package_skills"], 1);
    assert_eq!(value["package_assets"], 1);

    let wasm_path = dir.path().join("plugin.wasm");
    let package_path = dir.path().join("plugin.ncx");
    assert!(wasm_path.is_file());
    assert!(package_path.is_file());
    let wasm = fs::read(&wasm_path).unwrap();
    let package_bytes = fs::read(&package_path).unwrap();
    assert_eq!(
        value["package_bytes"].as_u64().unwrap() as usize,
        package_bytes.len()
    );
    assert_eq!(value["package_blake3"], blake3::hash(&package_bytes).to_hex().to_string());
    let digest = {
        use sha2::{Digest, Sha256};
        let mut encoded = String::new();
        for byte in Sha256::digest(&package_bytes) {
            encoded.push_str(&format!("{byte:02x}"));
        }
        encoded
    };
    assert_eq!(value["package_sha256"], digest);

    let (names, entries) = read_zip_entries(&package_bytes);
    assert_eq!(
        names,
        vec![
            "README.md".to_string(),
            "SKILL.md".to_string(),
            "assets/presets/soft.json".to_string(),
            "effect.wasm".to_string(),
            "manifest.json".to_string(),
        ]
    );
    let map: std::collections::BTreeMap<String, Vec<u8>> = entries.into_iter().collect();
    assert_eq!(map["effect.wasm"], wasm);
    assert_eq!(map["README.md"], b"# Builder NCX Effect\n");
    assert_eq!(map["SKILL.md"], b"# Builder skill\n");
    assert_eq!(map["assets/presets/soft.json"], b"{\"intensity\":0.5}");
    let manifest: Value = serde_json::from_slice(&map["manifest.json"]).unwrap();
    assert_eq!(manifest["schema"], "ninocut.plugin-package/v1");
    assert_eq!(manifest["version"], "1.2.3");
    assert_eq!(manifest["effect_version"], "1.2.3");
    assert_eq!(manifest["plugin"]["schema"], "ninocut.plugin/v3");
    assert_eq!(manifest["plugin"]["id"], "com.example.builderncx");
    assert_eq!(manifest["plugin"]["skills"], json!(["SKILL.md"]));
    assert_eq!(manifest["effect_wasm"]["size"], wasm.len());
    assert_eq!(
        manifest["effect_wasm"]["blake3"],
        blake3::hash(&wasm).to_hex().to_string()
    );
    assert_eq!(
        manifest["effect_wasm"]["size"]
            .as_u64()
            .unwrap() as usize,
        wasm.len()
    );

    let rebuild = run(&["--dir", &dir_text, "--package-version", "1.2.3", "--json"]);
    assert!(rebuild.status.success());
    assert_eq!(rebuild.stdout, output.stdout, "JSON output is deterministic");
    assert_eq!(
        fs::read(&package_path).unwrap(),
        package_bytes,
        ".ncx archive (including timestamps/order) is byte-identical"
    );
    let names_after: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names_after.iter().all(|name| !name.contains(".tmp-")));
}

#[test]
fn builder_package_out_version_no_package_and_errors() {
    let dir = v3_project("options");
    let dir_text = dir.path().to_string_lossy().into_owned();
    let custom = dir.path().join("nested").join("custom.ncx");
    let custom_text = custom.to_string_lossy().into_owned();
    let output = run(&[
        "--dir",
        &dir_text,
        "--package-out",
        &custom_text,
        "--package-version",
        "2.0.0",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value = json(&output);
    assert_eq!(value["package_output"], custom_text);
    assert_eq!(value["package_version"], "2.0.0");
    assert_eq!(value["package_tag"], "v2.0.0");
    assert!(custom.is_file());
    assert!(!dir.path().join("plugin.ncx").exists());
    let manifest: Value = {
        let (_, entries) = read_zip_entries(&fs::read(&custom).unwrap());
        let manifest = entries
            .iter()
            .find(|(name, _)| name == "manifest.json")
            .unwrap();
        serde_json::from_slice(&manifest.1).unwrap()
    };
    assert_eq!(manifest["version"], "2.0.0");

    let no_pkg_dir = v3_project("no-package");
    let no_pkg_text = no_pkg_dir.path().to_string_lossy().into_owned();
    let no_pkg = run(&["--dir", &no_pkg_text, "--no-package", "--json"]);
    assert!(no_pkg.status.success());
    let value = json(&no_pkg);
    assert_eq!(value["package_output"], Value::Null);
    assert_eq!(value["package_version"], Value::Null);
    assert!(no_pkg_dir.path().join("plugin.wasm").is_file());
    assert!(!no_pkg_dir.path().join("plugin.ncx").exists());

    let conflict = run(&[
        "--dir",
        &no_pkg_text,
        "--no-package",
        "--package-out",
        "x.ncx",
        "--json",
    ]);
    assert!(!conflict.status.success());
    assert_eq!(json(&conflict)["error"]["code"], "cli_error");

    let bad_version = run(&["--dir", &no_pkg_text, "--package-version", "v1.0.0", "--json"]);
    assert!(!bad_version.status.success());
    assert_eq!(
        json(&bad_version)["error"]["code"],
        "invalid_package_version"
    );

    let check_dir = v3_project("check-only");
    let check_text = check_dir.path().to_string_lossy().into_owned();
    let check = run(&["--dir", &check_text, "--check", "--package-version", "3.0.0", "--json"]);
    assert!(check.status.success());
    let value = json(&check);
    assert_eq!(value["mode"], "check");
    assert_eq!(value["package_output"], Value::Null);
    assert_eq!(value["package_version"], "3.0.0");
    assert!(value["package_bytes"].as_u64().unwrap() > 0);
    assert!(value["package_blake3"].is_string());
    assert!(value["package_sha256"].is_string());
    assert!(!check_dir.path().join("plugin.wasm").exists());
    assert!(!check_dir.path().join("plugin.ncx").exists());
    let check_again = run(&["--dir", &check_text, "--check", "--package-version", "3.0.0", "--json"]);
    assert_eq!(check.stdout, check_again.stdout);

    let bad_asset_dir = v3_project("bad-asset");
    bad_asset_dir.write("assets/bad name.json", b"{}");
    let bad_asset_text = bad_asset_dir.path().to_string_lossy().into_owned();
    let bad_asset = run(&["--dir", &bad_asset_text, "--json"]);
    assert!(!bad_asset.status.success());
    let value = json(&bad_asset);
    assert_eq!(value["error"]["code"], "invalid_asset");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not safe"));

    #[cfg(unix)]
    {
        let symlink_dir = v3_project("symlink-asset");
        std::os::unix::fs::symlink(
            symlink_dir.path().join("README.md"),
            symlink_dir.path().join("assets/link.json"),
        )
        .unwrap();
        let symlink_text = symlink_dir.path().to_string_lossy().into_owned();
        let symlink_output = run(&["--dir", &symlink_text, "--json"]);
        assert!(!symlink_output.status.success());
        assert_eq!(json(&symlink_output)["error"]["code"], "unsafe_path");
    }
}

#[test]
fn legacy_v2_template_builds_ncx_package() {
    let dir = TempDir::new("v2");
    dir.copy_template();
    let dir_text = dir.path().to_string_lossy().into_owned();
    let output = run(&["--dir", &dir_text, "--package-version", "1.0.0", "--json"]);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value = json(&output);
    assert_eq!(value["schema"], "ninocut.plugin/v2");
    assert_eq!(value["package_skills"], 0);
    assert_eq!(value["package_assets"], 0);
    let package_path = dir.path().join("plugin.ncx");
    let package_bytes = fs::read(&package_path).unwrap();
    let (names, entries) = read_zip_entries(&package_bytes);
    assert_eq!(
        names,
        vec![
            "README.md".to_string(),
            "effect.wasm".to_string(),
            "manifest.json".to_string(),
        ]
    );
    let manifest = entries
        .iter()
        .find(|(name, _)| name == "manifest.json")
        .unwrap();
    let manifest: Value = serde_json::from_slice(&manifest.1).unwrap();
    assert_eq!(manifest["schema"], "ninocut.plugin-package/v1");
    assert_eq!(manifest["plugin"]["schema"], "ninocut.plugin/v2");
    assert_eq!(manifest["plugin"]["id"], "com.example.brightness");
    assert!(manifest["plugin"].get("skills").is_none());
    let wasm_entry = entries
        .iter()
        .find(|(name, _)| name == "effect.wasm")
        .unwrap();
    assert_eq!(
        wasm_entry.1,
        fs::read(dir.path().join("plugin.wasm")).unwrap()
    );
}
