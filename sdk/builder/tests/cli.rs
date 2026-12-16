use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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
            "ninocut-plugin-builder-cli-{}-{}-{}",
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
        fs::write(self.path.join(name), contents).unwrap();
    }

    fn copy_template(&self) {
        self.write("marketplace.json", TEMPLATE_MARKETPLACE);
        self.write("README.md", TEMPLATE_README);
        self.write("effect.ncut", TEMPLATE_EFFECT);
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

fn run(args: &[&str], cwd: Option<&Path>) -> Output {
    let mut command = Command::new(binary());
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.output().expect("builder binary runs")
}

fn json(output: &Output) -> serde_json::Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is UTF-8");
    assert_eq!(text.lines().count(), 1, "JSON mode must print one line: {text}");
    serde_json::from_str(text.trim()).expect("stdout is JSON")
}

#[test]
fn template_check_build_json_and_byte_identical_rebuild() {
    let dir = TempDir::new("template");
    dir.copy_template();
    let dir_text = dir.path().to_string_lossy().into_owned();

    let check = run(&["--dir", &dir_text, "--check", "--json"], None);
    assert!(check.status.success(), "stderr: {}", String::from_utf8_lossy(&check.stderr));
    let check_json = json(&check);
    assert_eq!(check_json["ok"], true);
    assert_eq!(check_json["mode"], "check");
    assert_eq!(check_json["plugin_id"], "com.example.brightness");
    assert_eq!(check_json["params"], 2);
    assert_eq!(check_json["output"], serde_json::Value::Null);
    assert_eq!(check_json["diagnostics"], serde_json::json!([]));
    assert!(check_json["wasm_bytes"].as_u64().unwrap() > 8);
    assert!(!dir.path().join("plugin.wasm").exists());

    let check_again = run(&["--dir", &dir_text, "--check", "--json"], None);
    assert_eq!(check.stdout, check_again.stdout, "check JSON is deterministic");

    let build = run(&["--dir", &dir_text, "--json"], None);
    assert!(build.status.success(), "stderr: {}", String::from_utf8_lossy(&build.stderr));
    let build_json = json(&build);
    assert_eq!(build_json["ok"], true);
    assert_eq!(build_json["mode"], "build");
    let output_path = dir.path().join("plugin.wasm");
    assert!(output_path.exists());
    let first_bytes = fs::read(&output_path).unwrap();
    assert_eq!(&first_bytes[..4], b"\0asm");
    assert_eq!(
        build_json["wasm_bytes"].as_u64().unwrap() as usize,
        first_bytes.len()
    );
    assert!(build_json["output"]
        .as_str()
        .unwrap()
        .ends_with("plugin.wasm"));
    assert_eq!(build_json["statements"], 5);
    assert_eq!(build_json["locals"], 2);

    let rebuild = run(&["--dir", &dir_text, "--json"], None);
    assert!(rebuild.status.success());
    let second_bytes = fs::read(&output_path).unwrap();
    assert_eq!(first_bytes, second_bytes, "builds are byte-identical");
    assert_eq!(build.stdout, rebuild.stdout);

    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|name| !name.contains(".tmp-")));
}

#[test]
fn out_option_writes_custom_path_and_creates_parent() {
    let dir = TempDir::new("out");
    dir.copy_template();
    let dir_text = dir.path().to_string_lossy().into_owned();
    let out = dir.path().join("nested").join("custom.wasm");
    let out_text = out.to_string_lossy().into_owned();

    let output = run(&["--dir", &dir_text, "--out", &out_text, "--json"], None);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let value = json(&output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["mode"], "build");
    assert_eq!(value["output"], out_text);
    assert!(out.exists());
    assert!(!dir.path().join("plugin.wasm").exists());
    assert_eq!(&fs::read(&out).unwrap()[..4], b"\0asm");
}

#[test]
fn missing_files_produce_clear_errors() {
    let dir = TempDir::new("missing");
    let dir_text = dir.path().to_string_lossy().into_owned();

    let missing_marketplace = run(&["--dir", &dir_text, "--json"], None);
    assert!(!missing_marketplace.status.success());
    assert!(missing_marketplace.status.code().is_some());
    let value = json(&missing_marketplace);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "missing_file");
    assert_eq!(value["error"]["file"], "marketplace.json");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("marketplace.json"));

    dir.write("marketplace.json", TEMPLATE_MARKETPLACE);
    let missing_readme = run(&["--dir", &dir_text, "--json"], None);
    assert!(!missing_readme.status.success());
    let value = json(&missing_readme);
    assert_eq!(value["error"]["code"], "missing_file");
    assert!(value["error"]["message"].as_str().unwrap().contains("README"));

    dir.write("README.md", TEMPLATE_README);
    let missing_effect = run(&["--dir", &dir_text, "--json"], None);
    assert!(!missing_effect.status.success());
    let value = json(&missing_effect);
    assert_eq!(value["error"]["code"], "missing_file");
    assert_eq!(value["error"]["file"], "effect.ncut");

    let missing_path = dir.path().join("does-not-exist").to_string_lossy().into_owned();
    let missing_dir = run(&["--dir", &missing_path, "--json"], None);
    assert!(!missing_dir.status.success());
    assert_eq!(json(&missing_dir)["error"]["code"], "io_error");
}

#[test]
fn readme_lookup_is_case_insensitive() {
    for readme_name in ["readme.md", "ReadMe.MD", "README.MD"] {
        let dir = TempDir::new("readme-case");
        dir.write("marketplace.json", TEMPLATE_MARKETPLACE);
        dir.write(readme_name, TEMPLATE_README);
        dir.write("effect.ncut", TEMPLATE_EFFECT);
        let dir_text = dir.path().to_string_lossy().into_owned();
        let output = run(&["--dir", &dir_text, "--check", "--json"], None);
        assert!(
            output.status.success(),
            "{readme_name} rejected: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn dsl_and_metadata_errors_report_positions_in_json_and_text() {
    let dir = TempDir::new("errors");
    dir.copy_template();
    dir.write("effect.ncut", "shader {\n  r = @;\n}");
    let dir_text = dir.path().to_string_lossy().into_owned();

    let output = run(&["--dir", &dir_text, "--check", "--json"], None);
    assert!(!output.status.success());
    let value = json(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_dsl");
    assert_eq!(value["error"]["file"], "effect.ncut");
    assert_eq!(value["error"]["line"], 2);
    assert_eq!(value["error"]["column"], 7);
    assert_eq!(value["diagnostics"][0]["line"], 2);
    assert!(output.stderr.is_empty(), "JSON mode writes errors to stdout");

    let human = run(&["--dir", &dir_text, "--check"], None);
    assert!(!human.status.success());
    assert!(human.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(stderr.contains("effect.ncut:2:7"), "stderr: {stderr}");
    assert!(stderr.contains("invalid_dsl"));

    dir.write("effect.ncut", "shader {\n  r = param(\"missing\");\n}");
    let unknown_param = run(&["--dir", &dir_text, "--json"], None);
    assert!(!unknown_param.status.success());
    let value = json(&unknown_param);
    assert_eq!(value["error"]["code"], "invalid_dsl");
    assert_eq!(value["error"]["line"], 2);
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown parameter"));

    dir.write("effect.ncut", TEMPLATE_EFFECT);
    let old_schema = TEMPLATE_MARKETPLACE.replace("ninocut.plugin/v2", "ninocut.plugin/v1");
    dir.write("marketplace.json", &old_schema);
    let metadata = run(&["--dir", &dir_text, "--json"], None);
    assert!(!metadata.status.success());
    let value = json(&metadata);
    assert_eq!(value["error"]["code"], "invalid_metadata");
    assert_eq!(value["error"]["file"], "marketplace.json");
    assert!(value["error"]["message"].as_str().unwrap().contains("schema"));
}

#[test]
fn help_version_unknown_args_and_default_directory() {
    let help = run(&["--help"], None);
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("--dir"));
    assert!(text.contains("--out"));
    assert!(text.contains("--check"));
    assert!(text.contains("--json"));

    let version = run(&["--version"], None);
    assert!(version.status.success());
    let text = String::from_utf8(version.stdout).unwrap();
    assert!(text.contains(env!("CARGO_PKG_VERSION")));

    let unknown = run(&["--bogus", "--json"], None);
    assert!(!unknown.status.success());
    let value = json(&unknown);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "cli_error");

    let dir = TempDir::new("default-dir");
    dir.copy_template();
    let default_check = run(&["--check", "--json"], Some(dir.path()));
    assert!(default_check.status.success());
    let value = json(&default_check);
    assert_eq!(value["ok"], true);
    assert_eq!(value["dir"], ".");
    let default_build = run(&[], Some(dir.path()));
    assert!(default_build.status.success());
    assert!(dir.path().join("plugin.wasm").exists());
}
