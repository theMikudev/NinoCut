use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ninocut-plugin-builder-v3-cli-{}-{}-{}",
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

    fn write(&self, name: &str, contents: &str) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(target, contents).unwrap();
    }

    fn write_bytes(&self, name: &str, contents: &[u8]) {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(target, contents).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

const V3_MANIFEST: &str = r##"{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.v3glow",
  "name": "V3 Glow",
  "type": "effect",
  "description": "v3 test plugin",
  "skills": ["SKILL.md", "skills/guide/SKILL.md"],
  "effect": {
    "name": "V3 Glow",
    "media": "image",
    "params": [
      {"name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0, "label": "Intensity", "group": "Main", "unit": "x", "ui": "slider"},
      {"name": "mode", "type": "enum", "default": "soft", "options": ["soft", "hard"]}
    ],
    "output": {"formats": ["rgba8", "rgba32f"], "dimensions": "same"}
  }
}"##;

const V3_EFFECT: &str = r#"
output rgba32f;
shader {
    let intensity = param("intensity");
    r = r * intensity;
    if (param_enum_is("mode", "hard")) {
        g = g * 2.0;
    }
}
"#;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_ninocut-plugin-builder")
}

fn run(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("builder binary runs")
}

fn json(output: &Output) -> serde_json::Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is UTF-8");
    assert_eq!(text.lines().count(), 1, "JSON mode must print one line: {text}");
    serde_json::from_str(text.trim()).expect("stdout is JSON")
}

fn project(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    dir.write("marketplace.json", V3_MANIFEST);
    dir.write("README.md", "# V3 Glow\n");
    dir.write("effect.ncut", V3_EFFECT);
    dir.write("SKILL.md", "# Plugin skill\nUse the plugin.\n");
    dir.write("skills/guide/SKILL.md", "# Nested skill\n");
    dir
}

#[test]
fn v3_check_build_json_and_skill_validation() {
    let dir = project("ok");
    let dir_text = dir.path().to_string_lossy().into_owned();
    let check = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(check.status.success(), "stdout: {}", String::from_utf8_lossy(&check.stdout));
    let value = json(&check);
    assert_eq!(value["ok"], true);
    assert_eq!(value["mode"], "check");
    assert_eq!(value["schema"], "ninocut.plugin/v3");
    assert_eq!(value["media"], "image");
    assert_eq!(value["skills"], 2);
    assert_eq!(value["params"], 2);
    assert_eq!(value["plugin_id"], "com.example.v3glow");
    assert_eq!(value["output"], serde_json::Value::Null);
    assert!(value["wasm_bytes"].as_u64().unwrap() > 8);
    assert!(!dir.path().join("plugin.wasm").exists());

    let build = run(&["--dir", &dir_text, "--json"]);
    assert!(build.status.success());
    let build_json = json(&build);
    assert_eq!(build_json["ok"], true);
    assert_eq!(build_json["schema"], "ninocut.plugin/v3");
    assert_eq!(build_json["media"], "image");
    assert_eq!(build_json["skills"], 2);
    let wasm_path = dir.path().join("plugin.wasm");
    let first = fs::read(&wasm_path).unwrap();
    assert_eq!(&first[..4], b"\0asm");
    let rebuild = run(&["--dir", &dir_text, "--json"]);
    assert!(rebuild.status.success());
    assert_eq!(fs::read(&wasm_path).unwrap(), first);
    assert_eq!(build.stdout, rebuild.stdout);
}

#[test]
fn v3_missing_and_invalid_skill_files_fail_clearly() {
    let dir = project("missing-skill");
    fs::remove_file(dir.path().join("SKILL.md")).unwrap();
    let dir_text = dir.path().to_string_lossy().into_owned();
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    let value = json(&output);
    assert_eq!(value["error"]["code"], "missing_skill");
    assert_eq!(value["error"]["file"], "SKILL.md");

    dir.write("SKILL.md", "");
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    assert_eq!(json(&output)["error"]["code"], "invalid_skill");

    dir.write_bytes("SKILL.md", &[0xff, 0xfe, 0xfd]);
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    assert_eq!(json(&output)["error"]["code"], "invalid_skill");

    let too_large = vec![b'a'; 256 * 1024 + 1];
    dir.write_bytes("SKILL.md", &too_large);
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    assert_eq!(json(&output)["error"]["code"], "invalid_skill");

    // Total skill size above 1 MiB is rejected even when each file is valid.
    let dir = TempDir::new("skill-total");
    let skill_paths: Vec<String> = (0..5)
        .map(|index| format!("skills/part-{index}/SKILL.md"))
        .collect();
    let skills_json = format!(
        "[{}]",
        skill_paths
            .iter()
            .map(|path| format!("\"{path}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    let manifest = V3_MANIFEST
        .replace(
            r#""skills": ["SKILL.md", "skills/guide/SKILL.md"]"#,
            &format!(r#""skills": {skills_json}"#),
        )
        .replace("com.example.v3glow", "com.example.bigskills");
    dir.write("marketplace.json", &manifest);
    dir.write("README.md", "# Big\n");
    dir.write("effect.ncut", V3_EFFECT);
    let large = vec![b'a'; 240 * 1024];
    for path in &skill_paths {
        dir.write_bytes(path, &large);
    }
    let dir_text = dir.path().to_string_lossy().into_owned();
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    assert_eq!(json(&output)["error"]["code"], "invalid_skill");
}

#[test]
fn v3_metadata_and_dsl_errors_use_typed_codes() {
    let dir = project("bad-skill-path");
    let manifest = V3_MANIFEST.replace(r#""SKILL.md", "skills/guide/SKILL.md""#, r#""../SKILL.md""#);
    dir.write("marketplace.json", &manifest);
    let dir_text = dir.path().to_string_lossy().into_owned();
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    let value = json(&output);
    assert_eq!(value["error"]["code"], "invalid_metadata");
    assert!(value["error"]["message"].as_str().unwrap().contains("skill path"));

    let manifest = V3_MANIFEST.replace(
        r#""type": "effect","#,
        r#""type": "effect", "unknown": true,"#,
    );
    dir.write("marketplace.json", &manifest);
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    assert_eq!(json(&output)["error"]["code"], "invalid_metadata");

    dir.write("marketplace.json", V3_MANIFEST);
    dir.write("effect.ncut", "shader {\n  r = nope(1.0);\n}\n");
    let output = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!output.status.success());
    let value = json(&output);
    assert_eq!(value["error"]["code"], "invalid_dsl");
    assert_eq!(value["error"]["file"], "effect.ncut");
    assert_eq!(value["error"]["line"], 2);
    assert_eq!(value["error"]["column"], 7);
}

#[test]
fn v3_audio_manifest_builds_with_media_in_json() {
    let dir = TempDir::new("audio-ok");
    let manifest = r##"{
      "schema": "ninocut.plugin/v3",
      "id": "com.example.audiogain",
      "name": "Audio Gain",
      "type": "effect",
      "effect": {
        "name": "Audio Gain",
        "media": "audio",
        "params": [{"name": "gain", "type": "float", "default": 1.0}],
        "output": {"formats": []}
      }
    }"##;
    dir.write("marketplace.json", manifest);
    dir.write("README.md", "# Audio Gain\n");
    dir.write(
        "effect.ncut",
        r#"audio {
    out = out * param("gain");
}
"#,
    );
    let dir_text = dir.path().to_string_lossy().into_owned();
    let check = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(check.status.success(), "stdout: {}", String::from_utf8_lossy(&check.stdout));
    let value = json(&check);
    assert_eq!(value["ok"], true);
    assert_eq!(value["mode"], "check");
    assert_eq!(value["media"], "audio");
    assert_eq!(value["schema"], "ninocut.plugin/v3");
    assert!(!dir.path().join("plugin.wasm").exists());

    let build = run(&["--dir", &dir_text, "--json"]);
    assert!(build.status.success(), "stdout: {}", String::from_utf8_lossy(&build.stdout));
    let value = json(&build);
    assert_eq!(value["ok"], true);
    assert_eq!(value["media"], "audio");
    let wasm = fs::read(dir.path().join("plugin.wasm")).unwrap();
    assert_eq!(&wasm[..4], b"\0asm");
    assert!(wasm.windows(13).any(|window| window == b"process_audio"));
}

#[test]
fn v3_custom_output_manifest_validation_and_build() {
    let dir = project("custom-output-same-manifest");
    dir.write(
        "effect.ncut",
        "output { width = width * 2.0; }\nshader { r = r; }\n",
    );
    let dir_text = dir.path().to_string_lossy().into_owned();
    let rejected = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!rejected.status.success());
    let value = json(&rejected);
    assert_eq!(value["error"]["code"], "invalid_dsl");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("dimensions") && message.contains("custom"),
        "message: {message}"
    );

    let custom_manifest = V3_MANIFEST.replace(
        r#""formats": ["rgba8", "rgba32f"], "dimensions": "same""#,
        r#""formats": ["rgba8"], "dimensions": "custom""#,
    );
    assert_ne!(custom_manifest.as_str(), V3_MANIFEST);
    dir.write("marketplace.json", &custom_manifest);
    dir.write(
        "effect.ncut",
        r#"output {
    format = rgba8;
    width = width * 2.0;
    height = height;
    offset_x = 1.0;
    offset_y = -1.0;
}
shader { r = r; }
"#,
    );
    let check = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(
        check.status.success(),
        "stdout: {}",
        String::from_utf8_lossy(&check.stdout)
    );
    let value = json(&check);
    assert_eq!(value["ok"], true);
    assert_eq!(value["mode"], "check");
    assert!(value["wasm_bytes"].as_u64().unwrap() > 8);

    let build = run(&["--dir", &dir_text, "--json"]);
    assert!(
        build.status.success(),
        "stdout: {}",
        String::from_utf8_lossy(&build.stdout)
    );
    let wasm = fs::read(dir.path().join("plugin.wasm")).unwrap();
    assert_eq!(&wasm[..4], b"\0asm");

    dir.write(
        "effect.ncut",
        "output { format = rgba32f; width = width * 2.0; }\nshader { r = r; }\n",
    );
    let rejected_format = run(&["--dir", &dir_text, "--check", "--json"]);
    assert!(!rejected_format.status.success());
    let value = json(&rejected_format);
    assert_eq!(value["error"]["code"], "invalid_dsl");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("rgba32f") && message.contains("formats"),
        "message: {message}"
    );
}