//! M37 P1 project memory coverage: strict schema/validation, typed errors,
//! atomic show/set roundtrips, symlink containment, context/doctor
//! integration, plugin/resolution/fps advisories, and capabilities/help.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_plugins::{
    EffectMetadata, PluginManifest, PluginRegistry, PLUGIN_SCHEMA,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Harness {
    session: TestSession,
    root: PathBuf,
    plugins: PathBuf,
}

impl Harness {
    fn new(label: &str) -> Self {
        let session = TestSession::new(label);
        let root = session.root.clone();
        let plugins = root.join(".test-plugins");
        Self {
            session,
            root,
            plugins,
        }
    }

    fn raw(&self, args: &[String]) -> Output {
        self.session
            .command()
            .env("NINOCUT_PLUGIN_ROOT", &self.plugins)
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .arg("--json")
            .output()
            .expect("run ninocut")
    }

    fn human(&self, args: &[String]) -> Output {
        self.session
            .command()
            .env("NINOCUT_PLUGIN_ROOT", &self.plugins)
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id)
            .output()
            .expect("run ninocut")
    }

    fn parse(&self, args: &[String]) -> (Output, Value) {
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output, value)
    }

    fn ok(&self, args: &[String]) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            output.status.success(),
            "command failed: {args:?}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "unexpected stderr in JSON mode: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8_lossy(&output.stdout);
        let trimmed = text.trim();
        assert!(
            trimmed.starts_with('{') && trimmed.ends_with('}'),
            "expected one JSON envelope: {trimmed}"
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true);
        value["data"].clone()
    }

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}\n{value}"
        );
        assert!(
            output.stderr.is_empty(),
            "unexpected stderr in JSON failure mode: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], false);
        assert_eq!(
            value["error"]["code"], expected_code,
            "wrong error code: {value}"
        );
        value
    }

    fn project(&self, name: &str) -> PathBuf {
        let data = self.ok(&sv(&["project", "create", name]));
        PathBuf::from(data["project"].as_str().expect("project path"))
    }

    fn write_input(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value).expect("serialize input"),
        )
        .expect("write memory input");
        path
    }

    fn write_raw_input(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, bytes).expect("write raw memory input");
        path
    }
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn with_project(items: &[&str], project: &Path) -> Vec<String> {
    let mut args = sv(items);
    args.push("--project".to_owned());
    args.push(project.to_string_lossy().into_owned());
    args
}

fn memory_path(project: &Path) -> PathBuf {
    project
        .parent()
        .expect("project parent")
        .join(".ninocut")
        .join("agent.json")
}

fn memory_set_args(input: &Path, project: &Path) -> Vec<String> {
    sv(&[
        "project",
        "memory",
        "set",
        "--file",
        input.to_str().expect("input path UTF-8"),
        "--project",
        project.to_str().expect("project path UTF-8"),
    ])
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn issue_codes(data: &Value) -> Vec<String> {
    data["issues"]
        .as_array()
        .expect("doctor issues array")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn diagnostic_codes(data: &Value) -> Vec<String> {
    data["diagnostics"]["items"]
        .as_array()
        .expect("context diagnostics items")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn find_issue<'a>(data: &'a Value, code: &str, plugin: Option<&str>) -> &'a Value {
    data["issues"]
        .as_array()
        .expect("issues array")
        .iter()
        .find(|entry| {
            entry["code"] == code
                && plugin.is_none_or(|expected| entry["plugin"] == expected)
        })
        .unwrap_or_else(|| panic!("missing issue code={code} plugin={plugin:?}: {data}"))
}

fn assert_invalid_input(
    harness: &Harness,
    project: &Path,
    name: &str,
    raw: &[u8],
    expected_kind: &str,
    expected_field: Option<&str>,
) {
    let input = harness.write_raw_input(name, raw);
    let before = std::fs::read(memory_path(project)).ok();
    let error = harness.err(&memory_set_args(&input, project), "invalid_argument");
    assert_eq!(
        error["error"]["context"]["kind"], expected_kind,
        "unexpected error kind for {name}: {error}"
    );
    if let Some(field) = expected_field {
        assert_eq!(
            error["error"]["context"]["field"], field,
            "unexpected error field for {name}: {error}"
        );
    }
    assert_eq!(
        std::fs::read(memory_path(project)).ok(),
        before,
        "failed set must not modify project memory for {name}"
    );
}

#[cfg(windows)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_dir(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn remove_dir_symlink(link: &Path) {
    let _ = std::fs::remove_dir(link);
}

#[cfg(unix)]
fn remove_dir_symlink(link: &Path) {
    let _ = std::fs::remove_file(link);
}

#[test]
fn capabilities_help_and_session_exposure_for_project_memory() {
    let harness = Harness::new("memory-cap");
    let show = harness.ok(&sv(&["capabilities", "project.memory.show"]));
    let show_entries = show.as_array().expect("capabilities array");
    assert_eq!(show_entries.len(), 1);
    let show = &show_entries[0];
    assert_eq!(show["command"], "project.memory.show");
    assert_eq!(show["implemented"], true);
    assert_eq!(show["requires_session"], true);
    assert_eq!(show["mutating"], false);
    assert!(show["summary"]
        .as_str()
        .is_some_and(|summary| summary.contains("memory")));
    let show_flags = show["flags"].as_array().expect("flags array");
    let project_flag = show_flags
        .iter()
        .find(|flag| flag["long"] == "project")
        .expect("--project flag");
    assert_eq!(project_flag["takes_value"], true);

    let set = harness.ok(&sv(&["capabilities", "project.memory.set"]));
    let set_entries = set.as_array().expect("capabilities array");
    assert_eq!(set_entries.len(), 1);
    let set = &set_entries[0];
    assert_eq!(set["command"], "project.memory.set");
    assert_eq!(set["implemented"], true);
    assert_eq!(set["requires_session"], true);
    assert_eq!(set["mutating"], true);
    let set_flags = set["flags"].as_array().expect("flags array");
    let file_flag = set_flags
        .iter()
        .find(|flag| flag["long"] == "file")
        .expect("--file flag");
    assert_eq!(file_flag["takes_value"], true);
    assert_eq!(file_flag["required"], true);
    let project_flag = set_flags
        .iter()
        .find(|flag| flag["long"] == "project")
        .expect("--project flag");
    assert_eq!(project_flag["required"], false);

    let help = harness
        .session
        .command()
        .args(["project", "memory", "--help"])
        .output()
        .expect("run memory help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("show"), "help missing show: {text}");
    assert!(text.contains("set"), "help missing set: {text}");
    assert!(text.contains("agent.json"), "help missing path: {text}");

    let set_help = harness
        .session
        .command()
        .args(["project", "memory", "set", "--help"])
        .output()
        .expect("run memory set help");
    assert!(set_help.status.success());
    let text = String::from_utf8_lossy(&set_help.stdout);
    assert!(text.contains("--file"), "set help missing --file: {text}");
    assert!(text.contains("--project"), "set help missing --project: {text}");

    let project = harness.project("NoSessionMemory");
    let output = harness
        .session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", &harness.plugins)
        .args([
            "project",
            "memory",
            "show",
            "--project",
            project.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run without session");
    assert!(!output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).expect("error envelope");
    assert_eq!(value["schema"], "ninocut.cli/v1");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_state");
}

#[test]
fn absent_memory_keeps_old_projects_valid_and_show_is_read_only() {
    let harness = Harness::new("memory-absent");
    let project = harness.project("AbsentMemory");
    let project_before = std::fs::read(&project).expect("read project");
    let context_args = with_project(&["project", "context"], &project);
    let context = harness.ok(&context_args);
    let memory = &context["memory"];
    let expected_path = memory_path(&project);
    assert_eq!(memory["path"], expected_path.display().to_string());
    assert_eq!(memory["present"], false);
    assert_eq!(memory["valid"], false);
    assert_eq!(memory["status"], "absent");
    assert_eq!(memory["revision"], Value::Null);
    assert_eq!(memory["size_bytes"], Value::Null);
    assert_eq!(memory["config"], Value::Null);
    assert_eq!(memory["errors"].as_array().expect("errors").len(), 0);
    assert_eq!(memory["errors_truncated"], false);
    assert_eq!(memory["advisory"], true);
    assert!(diagnostic_codes(&context)
        .iter()
        .all(|code| !code.starts_with("memory_")));
    assert_eq!(
        context["limits"]["max_memory_json_bytes"],
        256u64 * 1024
    );
    assert_eq!(context["limits"]["max_memory_rules"], 64);
    assert_eq!(context["limits"]["max_memory_preferred_plugins"], 32);
    assert!(!expected_path.parent().expect("memory dir").exists());
    assert_eq!(std::fs::read(&project).expect("read project"), project_before);

    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    assert!(issue_codes(&doctor)
        .iter()
        .all(|code| !code.starts_with("memory_")));
    assert_eq!(doctor["state"]["project_sha256"], sha256_hex(&project_before));
    assert!(doctor["limits"]["memory_checked"]
        .as_str()
        .is_some_and(|text| text.contains("advisory")));

    let error = harness.err(
        &with_project(&["project", "memory", "show"], &project),
        "not_found",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_not_found");
    assert_eq!(
        error["error"]["context"]["path"],
        expected_path.display().to_string()
    );
    assert!(!expected_path.parent().expect("memory dir").exists());
    assert_eq!(std::fs::read(&project).expect("read project"), project_before);
    assert!(!harness.plugins.exists());
}

#[test]
fn memory_set_show_roundtrip_is_deterministic_and_integrates_with_context_doctor() {
    let harness = Harness::new("memory-roundtrip");
    let project = harness.project("RoundTrip");
    let input = json!({
        "schema": "ninocut.agent/v1",
        "style": "clean minimal editorial",
        "target": "YouTube 16:9 explainer",
        "resolution": { "width": 1920, "height": 1080 },
        "fps": { "numerator": 60, "denominator": 2 },
        "rules": [
            "Keep text readable",
            "Prefer brand colors",
            "No timestamps"
        ],
        "preferred_plugins": ["com.example.glow", "mainfx.brushed"]
    });
    let input_path = harness.write_input("roundtrip-memory.json", &input);
    let set = harness.ok(&memory_set_args(&input_path, &project));
    let expected_canonical = "{\n  \"schema\": \"ninocut.agent/v1\",\n  \"style\": \"clean minimal editorial\",\n  \"target\": \"YouTube 16:9 explainer\",\n  \"resolution\": {\n    \"width\": 1920,\n    \"height\": 1080\n  },\n  \"fps\": {\n    \"numerator\": 30,\n    \"denominator\": 1\n  },\n  \"rules\": [\n    \"Keep text readable\",\n    \"Prefer brand colors\",\n    \"No timestamps\"\n  ],\n  \"preferred_plugins\": [\n    \"com.example.glow\",\n    \"mainfx.brushed\"\n  ]\n}\n";
    let memory_file = memory_path(&project);
    let written = std::fs::read(&memory_file).expect("read memory file");
    assert_eq!(String::from_utf8(written.clone()).expect("utf8"), expected_canonical);
    assert_eq!(set["schema"], "ninocut.project.memory/v1");
    assert_eq!(set["advisory"], true);
    assert_eq!(set["project"], project.display().to_string());
    assert_eq!(set["path"], memory_file.display().to_string());
    assert_eq!(set["present"], true);
    assert_eq!(set["status"], "valid");
    assert_eq!(set["created"], true);
    assert_eq!(set["changed"], true);
    assert_eq!(set["previous_revision"], Value::Null);
    assert_eq!(set["revision"], sha256_hex(&written));
    assert_eq!(set["revision"].as_str().unwrap().len(), 64);
    assert_eq!(set["size_bytes"], written.len() as u64);
    assert_eq!(set["memory"]["schema"], "ninocut.agent/v1");
    assert_eq!(set["memory"]["style"], "clean minimal editorial");
    assert_eq!(set["memory"]["target"], "YouTube 16:9 explainer");
    assert_eq!(set["memory"]["resolution"]["width"], 1920);
    assert_eq!(set["memory"]["resolution"]["height"], 1080);
    assert_eq!(set["memory"]["fps"]["numerator"], 30);
    assert_eq!(set["memory"]["fps"]["denominator"], 1);
    assert_eq!(set["memory"]["rules"].as_array().unwrap().len(), 3);
    assert_eq!(set["memory"]["preferred_plugins"][0], "com.example.glow");
    ninocut_schemas::validate_document("agent-memory", &set["memory"])
        .expect("canonical memory matches published schema");
    assert!(ninocut_schemas::validate_document(
        "agent-memory",
        &json!({"schema": "ninocut.agent/v1", "bogus": true})
    )
    .is_err());
    let entries: Vec<String> = std::fs::read_dir(memory_file.parent().unwrap())
        .expect("read .ninocut")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["agent.json".to_owned()]);

    let repeat = harness.ok(&memory_set_args(&input_path, &project));
    assert_eq!(repeat["created"], false);
    assert_eq!(repeat["changed"], false);
    assert_eq!(repeat["revision"], set["revision"]);
    assert_eq!(repeat["previous_revision"], set["revision"]);
    assert_eq!(
        std::fs::read(&memory_file).expect("read memory file"),
        written
    );

    let show = harness.ok(&with_project(&["project", "memory", "show"], &project));
    assert_eq!(show["memory"], set["memory"]);
    assert_eq!(show["revision"], set["revision"]);
    assert_eq!(show["size_bytes"], set["size_bytes"]);
    assert_eq!(show["path"], memory_file.display().to_string());
    assert_eq!(show["present"], true);
    assert_eq!(show["status"], "valid");
    assert_eq!(show["limits"]["max_memory_json_bytes"], 256u64 * 1024);

    let human_show = harness.human(&with_project(&["project", "memory", "show"], &project));
    assert!(human_show.status.success());
    assert!(human_show.stderr.is_empty());
    let human_text = String::from_utf8_lossy(&human_show.stdout);
    assert!(human_text.contains("project memory at"));
    assert!(human_text.contains("style: clean minimal editorial"));
    assert!(human_text.contains("resolution: 1920x1080"));
    assert!(human_text.contains("fps: 30/1"));
    assert!(human_text.contains("rules: 3"));
    assert!(human_text.contains("preferred_plugins: 2"));
    assert!(human_text.contains("- Keep text readable"));
    assert!(!human_text.trim_start().starts_with('{'));

    let human_set = harness.human(&memory_set_args(&input_path, &project));
    assert!(human_set.status.success());
    assert!(human_set.stderr.is_empty());
    let human_set_text = String::from_utf8_lossy(&human_set.stdout);
    assert!(human_set_text.contains("project memory unchanged at"));
    assert!(human_set_text.contains("changed=false"));
    assert!(human_set_text.contains("created=false"));

    let context = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(context["memory"]["present"], true);
    assert_eq!(context["memory"]["valid"], true);
    assert_eq!(context["memory"]["status"], "valid");
    assert_eq!(context["memory"]["revision"], set["revision"]);
    assert_eq!(context["memory"]["size_bytes"], set["size_bytes"]);
    assert_eq!(context["memory"]["config"], set["memory"]);
    assert_eq!(context["memory"]["errors"].as_array().unwrap().len(), 0);
    assert_eq!(context["memory"]["errors_truncated"], false);
    assert!(diagnostic_codes(&context)
        .iter()
        .all(|code| !code.starts_with("memory_")));
    assert_eq!(context["state"]["scene_hash"].as_str().unwrap().len(), 64);

    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    let missing_glow = find_issue(&doctor, "memory_plugin_missing", Some("com.example.glow"));
    assert_eq!(missing_glow["severity"], "warning");
    assert_eq!(missing_glow["safe_fix"], false);
    assert_eq!(missing_glow["field"], "preferred_plugins");
    assert_eq!(missing_glow["path"], memory_file.display().to_string());
    assert!(missing_glow["suggested_action"]
        .as_str()
        .is_some_and(|text| text.contains("com.example.glow")));
    let _ = find_issue(&doctor, "memory_plugin_missing", Some("mainfx.brushed"));
    assert!(issue_codes(&doctor)
        .iter()
        .all(|code| code != "memory_resolution_mismatch"
            && code != "memory_fps_mismatch"
            && code != "memory_plugin_registry_error"));
    assert!(!harness.plugins.exists());
    assert_eq!(
        std::fs::read(&memory_file).expect("read memory file"),
        written
    );

    let doctor_safe = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(doctor_safe["summary"]["changed"], false);
    assert_eq!(
        std::fs::read(&memory_file).expect("read memory file"),
        written
    );

    harness.ok(&with_project(
        &["project", "update", "--width", "1280", "--height", "720", "--fps", "24/1"],
        &project,
    ));
    let mismatch = harness.ok(&with_project(&["project", "doctor"], &project));
    let resolution = find_issue(&mismatch, "memory_resolution_mismatch", None);
    assert_eq!(resolution["severity"], "info");
    assert_eq!(resolution["field"], "resolution");
    assert!(resolution["message"]
        .as_str()
        .is_some_and(|text| text.contains("1920x1080") && text.contains("1280x720")));
    let fps = find_issue(&mismatch, "memory_fps_mismatch", None);
    assert_eq!(fps["severity"], "info");
    assert_eq!(fps["field"], "fps");
    assert!(fps["message"]
        .as_str()
        .is_some_and(|text| text.contains("30/1") && text.contains("24/1")));
    assert_eq!(
        std::fs::read(&memory_file).expect("read memory file"),
        written
    );
    let context_after = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(context_after["memory"]["revision"], set["revision"]);
}

#[test]
fn memory_doctor_reports_installed_enabled_and_disabled_preferred_plugins() {
    let harness = Harness::new("memory-plugins");
    let project = harness.project("MemoryPlugins");
    let input = json!({
        "schema": "ninocut.agent/v1",
        "preferred_plugins": ["com.example.preferred"]
    });
    let input_path = harness.write_input("plugin-memory.json", &input);
    harness.ok(&memory_set_args(&input_path, &project));

    let source = harness.root.join("preferred-plugin-source");
    std::fs::create_dir_all(&source).expect("create plugin source");
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1))")
        .expect("compile minimal wasm");
    std::fs::write(source.join("plugin.wasm"), &wasm).expect("write wasm");
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.preferred".to_string(),
        name: "Preferred".to_string(),
        plugin_type: "effect".to_string(),
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        skills: Vec::new(),
        effect: EffectMetadata {
            name: "Preferred".to_string(),
            description: "Preferred plugin advisory test".to_string(),
            media: ninocut_plugins::manifest::EffectMedia::Image,
            state_bytes: 0,
            fuel_limit: None,
            params: Vec::new(),
            inputs: Vec::new(),
            output: None,
            presets: Vec::new(),
        },
    };
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    let registry = PluginRegistry::new(harness.plugins.clone()).expect("open registry");
    registry
        .install_local(&source, None)
        .expect("install preferred plugin");

    let enabled = harness.ok(&with_project(&["project", "doctor"], &project));
    assert!(issue_codes(&enabled)
        .iter()
        .all(|code| code != "memory_plugin_missing"
            && code != "memory_plugin_disabled"
            && code != "memory_plugin_registry_error"));

    registry
        .set_enabled("com.example.preferred", false)
        .expect("disable preferred plugin");
    let disabled = harness.ok(&with_project(&["project", "doctor"], &project));
    let issue = find_issue(&disabled, "memory_plugin_disabled", Some("com.example.preferred"));
    assert_eq!(issue["severity"], "info");
    assert_eq!(issue["field"], "preferred_plugins");
    assert!(issue["suggested_action"]
        .as_str()
        .is_some_and(|text| text.contains("com.example.preferred")));
    assert!(issue_codes(&disabled)
        .iter()
        .all(|code| code != "memory_plugin_missing"));
}

#[test]
fn memory_validation_rejects_each_field_bounds_unknown_fields_and_oversized_input() {
    let harness = Harness::new("memory-validation");
    let project = harness.project("MemoryValidation");
    let valid_schema = "\"schema\":\"ninocut.agent/v1\"";

    assert_invalid_input(&harness, &project, "bad.json", b"{", "memory_invalid_json", None);
    assert_invalid_input(
        &harness,
        &project,
        "utf8.json",
        &[b'{', 0xff, b'}'],
        "memory_invalid_utf8",
        None,
    );
    assert_invalid_input(
        &harness,
        &project,
        "root-array.json",
        b"[]",
        "memory_invalid_schema",
        None,
    );
    assert_invalid_input(
        &harness,
        &project,
        "missing-schema.json",
        br#"{"style":"x"}"#,
        "memory_invalid_schema",
        Some("schema"),
    );
    assert_invalid_input(
        &harness,
        &project,
        "wrong-schema.json",
        br#"{"schema":"ninocut.agent/v2"}"#,
        "memory_invalid_schema",
        Some("schema"),
    );
    assert_invalid_input(
        &harness,
        &project,
        "schema-type.json",
        br#"{"schema":1}"#,
        "memory_invalid_schema",
        Some("schema"),
    );
    assert_invalid_input(
        &harness,
        &project,
        "unknown.json",
        br#"{"schema":"ninocut.agent/v1","bogus":true}"#,
        "memory_unknown_field",
        Some("bogus"),
    );

    for (name, style_value, kind) in [
        ("style-empty.json", json!(""), "empty"),
        ("style-space.json", json!("   "), "space"),
        ("style-null.json", Value::Null, "null"),
        ("style-long.json", json!("x".repeat(257)), "long"),
        ("style-control.json", json!("line\nbreak"), "control"),
    ] {
        let input = json!({ "schema": "ninocut.agent/v1", "style": style_value });
        let raw = serde_json::to_vec(&input).expect("serialize");
        assert_invalid_input(
            &harness,
            &project,
            name,
            &raw,
            "memory_invalid_field",
            Some("style"),
        );
        let _ = kind;
    }
    let target = json!({ "schema": "ninocut.agent/v1", "target": "t".repeat(257) });
    assert_invalid_input(
        &harness,
        &project,
        "target-long.json",
        &serde_json::to_vec(&target).expect("serialize"),
        "memory_invalid_field",
        Some("target"),
    );

    let resolution_cases = [
        ("resolution-missing.json", json!({"width": 1920}), "resolution.height"),
        ("resolution-zero.json", json!({"width": 0, "height": 1080}), "resolution.width"),
        ("resolution-high.json", json!({"width": 65536, "height": 1080}), "resolution.width"),
        ("resolution-float.json", json!({"width": 1920.5, "height": 1080}), "resolution.width"),
        ("resolution-extra.json", json!({"width": 1920, "height": 1080, "extra": 1}), "resolution.extra"),
        ("resolution-string.json", json!("1920x1080"), "resolution"),
    ];
    for (name, resolution, field) in resolution_cases {
        let input = json!({"schema": "ninocut.agent/v1", "resolution": resolution});
        assert_invalid_input(
            &harness,
            &project,
            name,
            &serde_json::to_vec(&input).expect("serialize"),
            "memory_invalid_resolution",
            Some(field),
        );
    }

    let fps_cases = [
        ("fps-numerator-zero.json", json!({"numerator": 0, "denominator": 1}), "fps.numerator"),
        ("fps-denominator-zero.json", json!({"numerator": 30, "denominator": 0}), "fps.denominator"),
        ("fps-missing.json", json!({"numerator": 30}), "fps.denominator"),
        ("fps-overflow.json", json!({"numerator": 4294967296u64, "denominator": 1}), "fps.numerator"),
        ("fps-string.json", json!("30"), "fps"),
    ];
    for (name, fps, field) in fps_cases {
        let input = json!({"schema": "ninocut.agent/v1", "fps": fps});
        assert_invalid_input(
            &harness,
            &project,
            name,
            &serde_json::to_vec(&input).expect("serialize"),
            "memory_invalid_fps",
            Some(field),
        );
    }

    let many_rules: Vec<String> = (0..65).map(|index| format!("rule {index}")).collect();
    let too_many_rules = json!({"schema": "ninocut.agent/v1", "rules": many_rules});
    assert_invalid_input(
        &harness,
        &project,
        "rules-many.json",
        &serde_json::to_vec(&too_many_rules).expect("serialize"),
        "memory_invalid_rule",
        Some("rules"),
    );
    let rule_cases = [
        ("rule-empty.json", json!([""]), "rules[0]"),
        ("rule-long.json", json!(["r".repeat(513)]), "rules[0]"),
        ("rule-duplicate.json", json!(["same", "same"]), "rules[1]"),
        ("rule-control.json", json!(["bad\trule"]), "rules[0]"),
        ("rule-type.json", json!([1]), "rules[0]"),
    ];
    for (name, rules, field) in rule_cases {
        let input = json!({"schema": "ninocut.agent/v1", "rules": rules});
        assert_invalid_input(
            &harness,
            &project,
            name,
            &serde_json::to_vec(&input).expect("serialize"),
            "memory_invalid_rule",
            Some(field),
        );
    }

    let many_plugins: Vec<String> = (0..33).map(|index| format!("plugin{index}")).collect();
    let too_many_plugins =
        json!({"schema": "ninocut.agent/v1", "preferred_plugins": many_plugins});
    assert_invalid_input(
        &harness,
        &project,
        "plugins-many.json",
        &serde_json::to_vec(&too_many_plugins).expect("serialize"),
        "memory_invalid_plugin",
        Some("preferred_plugins"),
    );
    let plugin_cases = [
        ("plugin-syntax.json", json!(["bad plugin!"]), "preferred_plugins[0]"),
        ("plugin-dotdot.json", json!(["a..b"]), "preferred_plugins[0]"),
        ("plugin-duplicate.json", json!(["ok", "ok"]), "preferred_plugins[1]"),
        ("plugin-long.json", json!(["a".repeat(129)]), "preferred_plugins[0]"),
        ("plugin-type.json", json!([1]), "preferred_plugins[0]"),
    ];
    for (name, plugins, field) in plugin_cases {
        let input = json!({"schema": "ninocut.agent/v1", "preferred_plugins": plugins});
        assert_invalid_input(
            &harness,
            &project,
            name,
            &serde_json::to_vec(&input).expect("serialize"),
            "memory_invalid_plugin",
            Some(field),
        );
    }

    assert!(!memory_path(&project).parent().unwrap().exists());

    let oversized = vec![b' '; 256 * 1024 + 1];
    let oversized_input = harness.write_raw_input("oversized-memory.json", &oversized);
    let error = harness.err(&memory_set_args(&oversized_input, &project), "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "memory_oversized");
    assert_eq!(error["error"]["context"]["max_bytes"], "262144");
    assert!(!memory_path(&project).exists());

    let missing_input = harness.root.join("does-not-exist-memory.json");
    let error = harness.err(&memory_set_args(&missing_input, &project), "not_found");
    assert_eq!(error["error"]["context"]["kind"], "memory_input_not_found");

    let outside_root = common::unique_root("memory-outside-input");
    let outside_input = outside_root.join("memory.json");
    std::fs::write(&outside_input, br#"{"schema":"ninocut.agent/v1"}"#).expect("write outside");
    let error = harness.err(&memory_set_args(&outside_input, &project), "invalid_state");
    assert!(error["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("outside the session folder")));
    assert!(!memory_path(&project).exists());
    let _ = std::fs::remove_dir_all(outside_root);

    let minimal = harness.write_raw_input(
        "minimal-memory.json",
        format!("{{{valid_schema}}}").as_bytes(),
    );
    let set = harness.ok(&memory_set_args(&minimal, &project));
    assert_eq!(set["memory"]["schema"], "ninocut.agent/v1");
    assert_eq!(set["memory"]["rules"], json!([]));
    assert_eq!(set["memory"]["preferred_plugins"], json!([]));
    assert!(set["memory"].get("style").is_none());
    assert!(set["memory"].get("target").is_none());
    assert!(set["memory"].get("resolution").is_none());
    assert!(set["memory"].get("fps").is_none());
    let expected = "{\n  \"schema\": \"ninocut.agent/v1\",\n  \"rules\": [],\n  \"preferred_plugins\": []\n}\n";
    assert_eq!(
        std::fs::read_to_string(memory_path(&project)).expect("read memory"),
        expected
    );
}

#[test]
fn malformed_truncated_and_oversized_memory_do_not_crash_unrelated_commands() {
    let harness = Harness::new("memory-malformed");
    let project = harness.project("MalformedMemory");
    let memory_file = memory_path(&project);
    std::fs::create_dir_all(memory_file.parent().unwrap()).expect("create .ninocut");
    let raw = b"{not json";
    std::fs::write(&memory_file, raw).expect("write malformed memory");
    let revision = sha256_hex(raw);

    let info = harness.ok(&with_project(&["project", "info"], &project));
    assert_eq!(info["schema"], "ninocut.project/v1");
    assert_eq!(std::fs::read(&memory_file).expect("read memory"), raw.to_vec());

    let context_args = with_project(&["project", "context"], &project);
    let first = harness.ok(&context_args);
    let second = harness.ok(&context_args);
    assert_eq!(first["memory"], second["memory"]);
    let memory = &first["memory"];
    assert_eq!(memory["present"], true);
    assert_eq!(memory["valid"], false);
    assert_eq!(memory["status"], "invalid");
    assert_eq!(memory["revision"], revision);
    assert_eq!(memory["size_bytes"], raw.len() as u64);
    assert_eq!(memory["config"], Value::Null);
    let errors = memory["errors"].as_array().expect("memory errors");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["code"], "memory_invalid_json");
    assert_eq!(errors[0]["severity"], "error");
    assert_eq!(memory["errors_truncated"], false);
    assert!(diagnostic_codes(&first)
        .iter()
        .any(|code| code == "memory_invalid_json"));
    assert_eq!(first["diagnostics"]["valid"], false);

    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    let issue = find_issue(&doctor, "memory_invalid_json", None);
    assert_eq!(issue["severity"], "error");
    assert_eq!(issue["safe_fix"], false);
    assert_eq!(issue["path"], memory_file.display().to_string());
    assert!(issue["suggested_action"]
        .as_str()
        .is_some_and(|text| text.contains("project memory set")));
    let doctor_safe = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(issue_codes(&doctor_safe).iter().any(|code| code == "memory_invalid_json"), true);
    assert_eq!(std::fs::read(&memory_file).expect("read memory"), raw.to_vec());

    let error = harness.err(
        &with_project(&["project", "memory", "show"], &project),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_invalid_json");
    assert_eq!(error["error"]["context"]["path"], memory_file.display().to_string());
    assert_eq!(std::fs::read(&memory_file).expect("read memory"), raw.to_vec());

    std::fs::write(&memory_file, br#"{"schema":"bad"}"#).expect("write wrong schema");
    let context = harness.ok(&context_args);
    assert_eq!(context["memory"]["errors"][0]["code"], "memory_invalid_schema");
    assert_eq!(context["memory"]["errors"][0]["field"], "schema");
    let error = harness.err(
        &with_project(&["project", "memory", "show"], &project),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_invalid_schema");
    assert_eq!(error["error"]["context"]["field"], "schema");

    std::fs::write(
        &memory_file,
        br#"{"schema":"ninocut.agent/v1","bogus":true}"#,
    )
    .expect("write unknown field");
    let context = harness.ok(&context_args);
    assert_eq!(context["memory"]["errors"][0]["code"], "memory_unknown_field");
    assert_eq!(context["memory"]["errors"][0]["field"], "bogus");
    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    let _ = find_issue(&doctor, "memory_unknown_field", None);

    let mut many_unknown = serde_json::Map::new();
    many_unknown.insert("schema".to_owned(), json!("ninocut.agent/v1"));
    for index in 0..40 {
        many_unknown.insert(format!("extra{index:02}"), json!(true));
    }
    std::fs::write(
        &memory_file,
        serde_json::to_vec(&Value::Object(many_unknown)).expect("serialize"),
    )
    .expect("write many unknown fields");
    let context = harness.ok(&context_args);
    assert_eq!(context["memory"]["errors"].as_array().unwrap().len(), 32);
    assert_eq!(context["memory"]["errors_truncated"], true);
    assert_eq!(context["memory"]["errors"][0]["code"], "memory_unknown_field");

    let oversized = vec![b' '; 256 * 1024 + 1];
    std::fs::write(&memory_file, &oversized).expect("write oversized memory");
    let context = harness.ok(&context_args);
    assert_eq!(context["memory"]["present"], true);
    assert_eq!(context["memory"]["valid"], false);
    assert_eq!(context["memory"]["status"], "invalid");
    assert_eq!(context["memory"]["revision"], Value::Null);
    assert_eq!(context["memory"]["size_bytes"], oversized.len() as u64);
    assert_eq!(context["memory"]["config"], Value::Null);
    assert_eq!(context["memory"]["errors"][0]["code"], "memory_oversized");
    assert!(diagnostic_codes(&context)
        .iter()
        .any(|code| code == "memory_oversized"));
    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    assert_eq!(find_issue(&doctor, "memory_oversized", None)["severity"], "error");
    let error = harness.err(
        &with_project(&["project", "memory", "show"], &project),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_oversized");
    assert_eq!(error["error"]["context"]["max_bytes"], "262144");
    assert_eq!(std::fs::read(&memory_file).expect("read memory"), oversized);

    let repair_input = harness.write_input(
        "repair-memory.json",
        &json!({"schema": "ninocut.agent/v1", "style": "repaired"}),
    );
    let repaired = harness.ok(&memory_set_args(&repair_input, &project));
    assert_eq!(repaired["created"], false);
    assert_eq!(repaired["changed"], true);
    assert_eq!(repaired["previous_revision"], Value::Null);
    assert!(repaired["size_bytes"].as_u64().unwrap() < 256 * 1024);
    let show = harness.ok(&with_project(&["project", "memory", "show"], &project));
    assert_eq!(show["memory"]["style"], "repaired");
    let context = harness.ok(&context_args);
    assert_eq!(context["memory"]["valid"], true);
    assert_eq!(context["memory"]["status"], "valid");
}

#[test]
fn memory_rejects_symlinks_non_directories_and_escapes_without_touching_targets() {
    let harness = Harness::new("memory-unsafe");
    let project = harness.project("MemoryUnsafe");
    let project_dir = project.parent().expect("project parent").to_path_buf();
    let ninocut_dir = project_dir.join(".ninocut");
    let valid_input = harness.write_input(
        "unsafe-valid.json",
        &json!({"schema": "ninocut.agent/v1", "style": "safe"}),
    );

    // A regular file named .ninocut is rejected and preserved.
    std::fs::write(&ninocut_dir, b"not a directory").expect("write .ninocut file");
    let file_before = std::fs::read(&ninocut_dir).expect("read .ninocut file");
    let error = harness.err(
        &with_project(&["project", "memory", "show"], &project),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
    let context = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(context["memory"]["present"], true);
    assert_eq!(context["memory"]["valid"], false);
    assert_eq!(context["memory"]["status"], "invalid");
    assert_eq!(context["memory"]["revision"], Value::Null);
    assert_eq!(context["memory"]["size_bytes"], Value::Null);
    assert_eq!(context["memory"]["errors"][0]["code"], "memory_unsafe_path");
    assert!(diagnostic_codes(&context)
        .iter()
        .any(|code| code == "memory_unsafe_path"));
    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    assert_eq!(find_issue(&doctor, "memory_unsafe_path", None)["severity"], "error");
    let error = harness.err(&memory_set_args(&valid_input, &project), "invalid_state");
    assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
    assert_eq!(
        std::fs::read(&ninocut_dir).expect("read .ninocut file"),
        file_before
    );
    std::fs::remove_file(&ninocut_dir).expect("remove .ninocut file");

    // A symlinked .ninocut directory pointing outside is rejected and untouched.
    let outside_dir_root = common::unique_root("memory-outside-dir");
    let outside_agent = outside_dir_root.join("agent.json");
    let outside_bytes = br#"{"schema":"ninocut.agent/v1","style":"outside"}"#;
    std::fs::write(&outside_agent, outside_bytes).expect("write outside agent");
    if try_symlink_dir(&outside_dir_root, &ninocut_dir) {
        let error = harness.err(
            &with_project(&["project", "memory", "show"], &project),
            "invalid_state",
        );
        assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
        assert!(error["error"]["message"]
            .as_str()
            .is_some_and(|message| !message.contains(outside_dir_root.to_string_lossy().as_ref())));
        let context = harness.ok(&with_project(&["project", "context"], &project));
        assert_eq!(context["memory"]["valid"], false);
        assert_eq!(context["memory"]["revision"], Value::Null);
        assert_eq!(context["memory"]["errors"][0]["code"], "memory_unsafe_path");
        let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
        let _ = find_issue(&doctor, "memory_unsafe_path", None);
        let error = harness.err(&memory_set_args(&valid_input, &project), "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
        assert_eq!(
            std::fs::read(&outside_agent).expect("read outside agent"), outside_bytes.to_vec()
        );
        assert!(!outside_dir_root.join(".ninocut").exists());
        remove_dir_symlink(&ninocut_dir);
    }
    let _ = std::fs::remove_dir_all(outside_dir_root);

    // A symlinked agent.json pointing outside is rejected and untouched.
    std::fs::create_dir_all(&ninocut_dir).expect("create .ninocut");
    let outside_file_root = common::unique_root("memory-outside-file");
    let outside_file = outside_file_root.join("outside-agent.json");
    let outside_bytes = br#"{"schema":"ninocut.agent/v1","style":"outside file"}"#;
    std::fs::write(&outside_file, outside_bytes).expect("write outside file");
    let agent_link = ninocut_dir.join("agent.json");
    if try_symlink_file(&outside_file, &agent_link) {
        let error = harness.err(
            &with_project(&["project", "memory", "show"], &project),
            "invalid_state",
        );
        assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
        let context = harness.ok(&with_project(&["project", "context"], &project));
        assert_eq!(context["memory"]["valid"], false);
        assert_eq!(context["memory"]["revision"], Value::Null);
        assert_eq!(context["memory"]["errors"][0]["code"], "memory_unsafe_path");
        let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
        let _ = find_issue(&doctor, "memory_unsafe_path", None);
        let error = harness.err(&memory_set_args(&valid_input, &project), "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "memory_unsafe_path");
        assert_eq!(
            std::fs::read(&outside_file).expect("read outside file"), outside_bytes.to_vec()
        );
        let _ = std::fs::remove_file(&agent_link);
    }
    let _ = std::fs::remove_dir_all(outside_file_root);
    let _ = std::fs::remove_dir_all(&ninocut_dir);
}
