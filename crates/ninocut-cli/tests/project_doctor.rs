//! Integration coverage for the M37 read-only project doctor and --apply-safe repairs.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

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
        assert!(output.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
        value["data"].clone()
    }

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}\n{value}"
        );
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], false, "expected failure envelope: {value}");
        assert_eq!(
            value["error"]["code"], expected_code,
            "wrong error code: {value}"
        );
        value
    }

    fn project(&self, name: &str) -> PathBuf {
        let args = vec!["project".to_owned(), "create".to_owned(), name.to_owned()];
        let data = self.ok(&args);
        PathBuf::from(data["project"].as_str().expect("project path"))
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

fn write_png(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    let frame = ninocut_render::Frame::filled(2, 2, ninocut_core::Color::from_srgba8(10, 20, 30, 255))
        .expect("frame");
    frame.save_png(path).expect("write png");
}

fn write_wav(path: &Path) {
    let sample_rate = 8000u32;
    let sample_count = 800usize;
    let data_len = (sample_count * 2) as u32;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for _ in 0..sample_count {
        bytes.extend_from_slice(&0i16.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("write wav");
}

fn issues_with_code<'a>(data: &'a Value, code: &str) -> Vec<&'a Value> {
    data["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|entry| entry["code"] == code)
        .collect()
}

fn find_issue<'a>(data: &'a Value, code: &str) -> &'a Value {
    issues_with_code(data, code)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("missing issue {code}: {}", data["issues"]))
}

fn build_rich_project(harness: &Harness) -> PathBuf {
    let project = harness.project("Doctor");
    let source_png = harness.root.join("source.png");
    write_png(&source_png);
    let source_wav = harness.root.join("source.wav");
    write_wav(&source_wav);
    harness.ok(&with_project(
        &[
            "asset", "import", source_png.to_str().unwrap(), "--id", "logo", "--filename",
            "logo.png",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "asset", "import", source_wav.to_str().unwrap(), "--id", "tone", "--filename",
            "tone.wav",
        ],
        &project,
    ));
    let ghost_png = harness.root.join("ghost-source.png");
    write_png(&ghost_png);
    harness.ok(&with_project(
        &[
            "asset", "import", ghost_png.to_str().unwrap(), "--id", "ghost", "--filename",
            "ghost.png",
        ],
        &project,
    ));
    let ghost_path = project
        .parent()
        .expect("project parent")
        .join("assets")
        .join("ghost.png");
    std::fs::remove_file(&ghost_path).expect("remove ghost asset file");

    harness.ok(&with_project(
        &["node", "create", "--kind", "group", "--id", "root", "--name", "Root"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--parent", "root", "--name",
            "Card", "--size", "100,50", "--fill", "#336699",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--parent", "root", "--name",
            "Title", "--content", "Hello", "--font-family", "DoesNotExistFont, sans-serif",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "photo", "--parent", "root", "--asset",
            "logo", "--size", "20,20",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "orphan", "--asset", "unmapped",
            "--size", "5,5",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "card", "--plugin", "missing-plugin", "--padding", "4"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "title", "--plugin", "disabled-plugin", "--enabled",
            "false",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["precomp", "create", "--id", "spare", "--name", "Spare", "--width", "16", "--height", "16"],
        &project,
    ));

    harness.ok(&with_project(
        &["timeline", "create", "--duration-frames", "60"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "track", "add", "--id", "video.main", "--kind", "video", "--name", "Main",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "audio.main", "--kind", "audio"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "spare-track", "--kind", "video"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "still", "--kind", "image", "--asset",
            "logo", "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "wrong-kind", "--kind", "image",
            "--asset", "tone", "--start", "1", "--duration", "1",
        ],
        &project,
    ));
    project
}

#[test]
fn capabilities_and_help_expose_project_doctor() {
    let harness = Harness::new("doctor-cap");
    let data = harness.ok(&sv(&["capabilities", "project.doctor"]));
    let entries = data.as_array().expect("capabilities array");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["command"], "project.doctor");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], true);
    assert_eq!(entry["mutating_flags"], json!(["apply-safe"]));
    assert!(entry["summary"]
        .as_str()
        .is_some_and(|summary| summary.contains("Diagnose project issues")));
    let flags = entry["flags"].as_array().expect("flags array");
    let apply_safe = flags
        .iter()
        .find(|flag| flag["long"] == "apply-safe")
        .expect("missing --apply-safe capability flag");
    assert_eq!(apply_safe["takes_value"], false);
    let project_flag = flags
        .iter()
        .find(|flag| flag["long"] == "project")
        .expect("missing --project capability flag");
    assert_eq!(project_flag["takes_value"], true);

    let help = harness
        .session
        .command()
        .args(["project", "doctor", "--help"])
        .output()
        .expect("run help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("--apply-safe"), "help missing --apply-safe: {text}");
    assert!(text.contains("--project"), "help missing --project: {text}");
    assert!(
        text.contains("safe, output-preserving repairs"),
        "help missing summary: {text}"
    );
}

#[test]
fn project_doctor_reports_issue_classes_deterministically_without_mutation() {
    let harness = Harness::new("doctor-rich");
    let project = build_rich_project(&harness);
    let before = std::fs::read(&project).expect("read project before");
    let args = with_project(&["project", "doctor"], &project);
    let first = harness.raw(&args);
    assert!(
        first.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&first.stderr));
    let text = String::from_utf8(first.stdout.clone()).expect("utf8 stdout");
    let envelope: Value = serde_json::from_str(text.trim()).expect("single JSON envelope");
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["command"], "project.doctor");
    assert_eq!(envelope["ok"], true);
    let data = &envelope["data"];
    assert_eq!(data["schema"], "ninocut.project.doctor/v1");
    assert_eq!(data["mode"], "read_only");
    assert_eq!(data["name"], "Doctor");
    assert_eq!(data["session"], harness.session.id);
    assert_eq!(data["project"], project.display().to_string());
    assert_eq!(data["state"]["scene_hash"].as_str().unwrap().len(), 64);
    assert_eq!(data["state"]["project_sha256"].as_str().unwrap().len(), 64);
    assert!(data["state"]["file_size_bytes"].as_u64().unwrap() > 0);
    assert_eq!(data["state"]["changed"], false);
    let summary = &data["summary"];
    assert_eq!(summary["changed"], false);
    assert_eq!(summary["safe_fixes_available"], 0);
    assert_eq!(summary["safe_fixes_applied"], 0);
    assert_eq!(summary["truncated"], false);
    assert_eq!(summary["total"], summary["errors"].as_u64().unwrap() + summary["warnings"].as_u64().unwrap() + summary["infos"].as_u64().unwrap());
    assert_eq!(summary["returned"], summary["total"]);
    assert!(summary["errors"].as_u64().unwrap() > 0);
    assert!(summary["warnings"].as_u64().unwrap() > 0);
    assert!(summary["infos"].as_u64().unwrap() > 0);
    assert_eq!(data["applied_fixes"], json!([]));
    assert_eq!(data["safe_fixes"], json!([]));
    assert_eq!(data["limits"]["max_list_items"], 500);
    assert_eq!(data["limits"]["scope"], "static_project_diagnostics_only");
    assert!(data["limits"]["not_checked"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "video_audio_media_decode_and_codec_validation"));

    let missing_asset = find_issue(data, "missing_asset_file");
    assert_eq!(missing_asset["severity"], "error");
    assert_eq!(missing_asset["asset"], "ghost");
    assert!(missing_asset["suggested_action"].as_str().is_some_and(|action| action.contains("asset relink")));
    let missing_mapping = issues_with_code(data, "missing_asset_mapping");
    assert!(missing_mapping.iter().any(|entry| entry["asset"] == "unmapped" && entry["node"] == "orphan"));
    let missing_plugin = find_issue(data, "plugin_missing");
    assert_eq!(missing_plugin["severity"], "error");
    assert_eq!(missing_plugin["plugin"], "missing-plugin");
    assert_eq!(missing_plugin["node"], "card");
    let unused = find_issue(data, "unused_asset");
    assert_eq!(unused["severity"], "warning");
    assert_eq!(unused["asset"], "ghost");
    assert!(unused["suggested_action"].as_str().is_some_and(|action| action.contains("never automatic")));
    let font = find_issue(data, "missing_font");
    assert_eq!(font["severity"], "warning");
    assert_eq!(font["node"], "title");
    assert_eq!(font["font"], "DoesNotExistFont");
    let disabled = find_issue(data, "plugin_disabled");
    assert_eq!(disabled["node"], "title");
    assert_eq!(disabled["plugin"], "disabled-plugin");
    let mismatch = find_issue(data, "timeline_clip_asset_kind_mismatch");
    assert_eq!(mismatch["severity"], "warning");
    assert_eq!(mismatch["track"], "video.main");
    assert_eq!(mismatch["clip"], "wrong-kind");
    assert_eq!(mismatch["asset"], "tone");
    let empty_track = issues_with_code(data, "timeline_track_empty");
    assert!(empty_track.iter().any(|entry| entry["track"] == "audio.main" && entry["severity"] == "info"));
    assert!(empty_track.iter().any(|entry| entry["track"] == "spare-track"));
    let empty_precomp = find_issue(data, "empty_precomp");
    assert_eq!(empty_precomp["precomp"], "spare");
    assert_eq!(empty_precomp["severity"], "info");
    let unused_precomp = find_issue(data, "unused_precomp");
    assert_eq!(unused_precomp["precomp"], "spare");
    assert_eq!(unused_precomp["severity"], "warning");
    for issue in data["issues"].as_array().unwrap() {
        assert!(issue["code"].is_string());
        assert!(matches!(issue["severity"].as_str(), Some("error" | "warning" | "info")));
        assert!(issue["message"].as_str().is_some_and(|message| !message.is_empty()));
        assert!(issue["suggested_action"].as_str().is_some_and(|action| !action.is_empty()));
        assert_eq!(issue["safe_fix"], false);
    }

    // Deterministic identical bytes and no project mutation in read-only mode.
    let second = harness.raw(&args);
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(before, std::fs::read(&project).expect("read project after"));

    let human = harness.human(&with_project(&["project", "doctor"], &project));
    assert!(human.status.success());
    let human_out = String::from_utf8_lossy(&human.stdout);
    assert!(human_out.contains("project doctor for `Doctor`"));
    assert!(human_out.contains("unused_asset"));
    assert!(human_out.contains("->"));
    assert!(!human_out.trim_start().starts_with('{'));
}

#[test]
fn project_doctor_reports_scene_precomp_timeline_and_session_issues() {
    let harness = Harness::new("doctor-validation");
    let project = harness.project("ValidationDoctor");
    let source_png = harness.root.join("source.png");
    write_png(&source_png);
    harness.ok(&with_project(
        &[
            "asset", "import", source_png.to_str().unwrap(), "--id", "logo", "--filename",
            "logo.png",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["precomp", "create", "--id", "badge", "--width", "16", "--height", "16"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "precomp", "--id", "hero", "--precomp", "badge",
            "--position", "4,4", "--time-scale", "1/2", "--time-offset", "0",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "create", "--duration-frames", "30"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "video.main", "--kind", "video"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "still", "--kind", "image", "--asset",
            "logo", "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    let original: Value =
        serde_json::from_slice(&std::fs::read(&project).expect("read project")).expect("project json");

    let write_value = |value: &Value| {
        std::fs::write(&project, serde_json::to_string_pretty(value).expect("serialize value"))
            .expect("write project value");
    };
    let doctor = || harness.ok(&with_project(&["project", "doctor"], &project));

    // Missing precomp reference.
    let mut value = original.clone();
    value["scene"]["precomps"]
        .as_object_mut()
        .expect("precomps object")
        .remove("badge");
    write_value(&value);
    let data = doctor();
    let missing_precomp = find_issue(&data, "missing_precomp");
    assert_eq!(missing_precomp["severity"], "error");
    assert_eq!(missing_precomp["precomp"], "badge");
    assert_eq!(data["summary"]["safe_fixes_available"], 0);

    // Precomp cycle: precomp badge contains a node referencing badge itself.
    let mut value = original.clone();
    let mut node = value["scene"]["nodes"]["hero"].clone();
    node["id"] = json!("x");
    value["scene"]["precomps"]["badge"]["nodes"] = json!({ "x": node });
    value["scene"]["precomps"]["badge"]["roots"] = json!(["x"]);
    write_value(&value);
    let data = doctor();
    let cycle = find_issue(&data, "precomp_cycle");
    assert_eq!(cycle["severity"], "error");
    assert_eq!(cycle["precomp"], "badge");

    // Invalid node reference in roots.
    let mut value = original.clone();
    value["scene"]["roots"] = json!(["hero", "ghost-root"]);
    write_value(&value);
    let data = doctor();
    let missing_node = find_issue(&data, "missing_node");
    assert_eq!(missing_node["severity"], "error");
    assert_eq!(missing_node["node"], "ghost-root");

    // Invalid timeline (clip out of bounds after shortening duration).
    let mut value = original.clone();
    value["timeline"]["duration"]["numerator"] = json!(0);
    write_value(&value);
    let data = doctor();
    let out_of_bounds = find_issue(&data, "clip_out_of_bounds");
    assert_eq!(out_of_bounds["severity"], "error");
    assert_eq!(out_of_bounds["track"], "video.main");
    assert_eq!(out_of_bounds["clip"], "still");

    // Timeline clip references an unmapped asset.
    let mut value = original.clone();
    value["timeline"]["tracks"][0]["clips"][0]["asset"] = json!("ghost-asset");
    write_value(&value);
    let data = doctor();
    let mapping = issues_with_code(&data, "missing_asset_mapping");
    assert!(mapping.iter().any(|entry| {
        entry["asset"] == "ghost-asset"
            && entry["track"] == "video.main"
            && entry["clip"] == "still"
    }));

    // Session tracks a different open project than --project.
    let other_dir = harness.root.join("other-project");
    std::fs::create_dir_all(&other_dir).expect("create other project dir");
    let other = other_dir.join("project.json");
    std::fs::write(&other, serde_json::to_string_pretty(&original).expect("serialize original"))
        .expect("write other project");
    let data = harness.ok(&with_project(&["project", "doctor"], &other));
    let session_issue = find_issue(&data, "session_open_project_differs");
    assert_eq!(session_issue["severity"], "info");
    assert_eq!(session_issue["session"], harness.session.id);
}

#[test]
fn project_doctor_apply_safe_normalizes_asset_path_and_canonical_json_idempotently() {
    let harness = Harness::new("doctor-apply");
    let project = harness.project("ApplyDoctor");
    let source_png = harness.root.join("source.png");
    write_png(&source_png);
    harness.ok(&with_project(
        &[
            "asset", "import", source_png.to_str().unwrap(), "--id", "logo", "--filename",
            "logo.png",
        ],
        &project,
    ));
    let canonical = std::fs::read_to_string(&project).expect("read canonical project");
    let with_dot = canonical.replacen(
        "\"assets/logo.png\"",
        "\"./assets/logo.png\"",
        1,
    );
    assert_ne!(with_dot, canonical);
    std::fs::write(&project, &with_dot).expect("write dot path project");

    let read_only = harness.ok(&with_project(&["project", "doctor"], &project));
    assert_eq!(read_only["mode"], "read_only");
    assert_eq!(read_only["summary"]["safe_fixes_available"], 1);
    assert_eq!(read_only["summary"]["safe_fixes_applied"], 0);
    assert_eq!(read_only["summary"]["changed"], false);
    let path_issue = find_issue(&read_only, "invalid_asset_path");
    assert_eq!(path_issue["asset"], "logo");
    assert_eq!(path_issue["safe_fix"], true);
    assert_eq!(read_only["safe_fixes"][0]["code"], "normalize_asset_path");
    assert_eq!(read_only["safe_fixes"][0]["asset"], "logo");
    assert_eq!(read_only["safe_fixes"][0]["from"], "./assets/logo.png");
    assert_eq!(read_only["safe_fixes"][0]["to"], "assets/logo.png");
    assert_eq!(std::fs::read_to_string(&project).expect("read unchanged project"), with_dot);

    let applied = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(applied["mode"], "apply_safe");
    assert_eq!(applied["summary"]["changed"], true);
    assert_eq!(applied["state"]["changed"], true);
    assert_eq!(applied["summary"]["safe_fixes_applied"], 1);
    assert_eq!(applied["summary"]["safe_fixes_available"], 0);
    assert_eq!(applied["applied_fixes"].as_array().unwrap().len(), 1);
    assert_eq!(applied["applied_fixes"][0]["code"], "normalize_asset_path");
    assert_eq!(applied["applied_fixes"][0]["asset"], "logo");
    assert!(issues_with_code(&applied, "invalid_asset_path").is_empty());
    assert_eq!(applied["safe_fixes"], json!([]));
    let reloaded = ninocut_engine::Project::load(&project).expect("reload applied project");
    assert_eq!(
        reloaded
            .assets
            .get(&ninocut_core::AssetId::new("logo").unwrap())
            .map(|value| value.as_str()),
        Some("assets/logo.png")
    );
    let after_first = std::fs::read(&project).expect("read after first apply");

    let again = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(again["summary"]["changed"], false);
    assert_eq!(again["summary"]["safe_fixes_applied"], 0);
    assert_eq!(again["summary"]["safe_fixes_available"], 0);
    assert_eq!(again["applied_fixes"], json!([]));
    assert_eq!(after_first, std::fs::read(&project).expect("read after second apply"));

    // Non-canonical formatting with identical semantic JSON is safe to rewrite.
    let value: Value = serde_json::from_slice(&after_first).expect("parse applied project");
    let compact = serde_json::to_string(&value).expect("compact project JSON");
    std::fs::write(&project, &compact).expect("write compact project");
    let read_only = harness.ok(&with_project(&["project", "doctor"], &project));
    let canonical_issue = find_issue(&read_only, "project_json_not_canonical");
    assert_eq!(canonical_issue["severity"], "info");
    assert_eq!(canonical_issue["safe_fix"], true);
    assert_eq!(read_only["summary"]["safe_fixes_available"], 1);
    assert_eq!(read_only["safe_fixes"][0]["code"], "canonicalize_project_json");
    assert_eq!(std::fs::read_to_string(&project).expect("read compact"), compact);

    let applied = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(applied["summary"]["changed"], true);
    assert_eq!(applied["summary"]["safe_fixes_applied"], 1);
    assert_eq!(applied["applied_fixes"][0]["code"], "canonicalize_project_json");
    assert_eq!(applied["summary"]["safe_fixes_available"], 0);
    assert!(issues_with_code(&applied, "project_json_not_canonical").is_empty());
    let formatted = std::fs::read_to_string(&project).expect("read canonical project");
    assert!(formatted.ends_with('\n'));
    let formatted_value: Value = serde_json::from_str(&formatted).expect("parse canonical");
    assert_eq!(formatted_value, value);
    let after_second_apply = std::fs::read(&project).expect("read after canonical apply");

    let again = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(again["summary"]["changed"], false);
    assert_eq!(again["summary"]["safe_fixes_applied"], 0);
    assert_eq!(again["applied_fixes"], json!([]));
    assert_eq!(
        after_second_apply,
        std::fs::read(&project).expect("read after idempotent canonical apply")
    );
}

#[test]
fn project_doctor_never_auto_deletes_unused_assets_or_changes_behavior() {
    let harness = Harness::new("doctor-unused");
    let project = harness.project("UnusedDoctor");
    let source_png = harness.root.join("unused.png");
    write_png(&source_png);
    harness.ok(&with_project(
        &[
            "asset", "import", source_png.to_str().unwrap(), "--id", "ghost", "--filename",
            "ghost.png",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "create", "--kind", "text", "--id", "title", "--content", "Hi", "--font-family", "DoesNotExistFont"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "title", "--plugin", "missing-plugin"],
        &project,
    ));
    let asset_file = project
        .parent()
        .expect("project parent")
        .join("assets")
        .join("ghost.png");
    assert!(asset_file.is_file());
    let before = std::fs::read(&project).expect("read project before");

    let report = harness.ok(&with_project(&["project", "doctor"], &project));
    assert_eq!(report["summary"]["safe_fixes_available"], 0);
    let unused = find_issue(&report, "unused_asset");
    assert_eq!(unused["asset"], "ghost");
    assert_eq!(unused["safe_fix"], false);
    assert!(unused["suggested_action"]
        .as_str()
        .is_some_and(|action| action.contains("never automatic")));
    assert!(report["issues"].as_array().unwrap().iter().any(|entry| {
        entry["code"] == "missing_font" && entry["safe_fix"] == false
    }));
    assert!(report["issues"].as_array().unwrap().iter().any(|entry| {
        entry["code"] == "plugin_missing" && entry["safe_fix"] == false
    }));

    let applied = harness.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert_eq!(applied["summary"]["changed"], false);
    assert_eq!(applied["summary"]["safe_fixes_applied"], 0);
    assert_eq!(applied["applied_fixes"], json!([]));
    assert_eq!(applied["summary"]["safe_fixes_available"], 0);
    assert!(asset_file.is_file(), "unused asset file must not be deleted");
    assert_eq!(before, std::fs::read(&project).expect("project bytes must not change"));
    let reloaded = ninocut_engine::Project::load(&project).expect("reload project");
    assert!(reloaded
        .assets
        .contains_key(&ninocut_core::AssetId::new("ghost").unwrap()));
    assert!(issues_with_code(&applied, "unused_asset").len() == 1);
}

#[test]
fn project_doctor_errors_and_human_output() {
    let harness = Harness::new("doctor-errors");
    let project = harness.project("ErrorDoctor");
    let before = std::fs::read(&project).expect("read project before");

    let missing = harness.root.join("missing-project.json");
    harness.err(&with_project(&["project", "doctor"], &missing), "not_found");

    let malformed = harness.root.join("malformed.json");
    std::fs::write(&malformed, "{not json").expect("write malformed");
    harness.err(&with_project(&["project", "doctor"], &malformed), "invalid_argument");
    harness.err(
        &with_project(&["project", "doctor", "--apply-safe"], &malformed),
        "invalid_argument",
    );

    let wrong_schema = harness.root.join("wrong-schema.json");
    let raw = std::fs::read_to_string(&project).expect("read project");
    std::fs::write(&wrong_schema, raw.replace("ninocut.project/v1", "ninocut.project/v0"))
        .expect("write wrong schema");
    harness.err(&with_project(&["project", "doctor"], &wrong_schema), "invalid_argument");

    let wrong_shape = harness.root.join("wrong-shape.json");
    std::fs::write(&wrong_shape, "{\"schema\":\"ninocut.project/v1\"}").expect("write wrong shape");
    harness.err(&with_project(&["project", "doctor"], &wrong_shape), "invalid_argument");

    let no_session = harness
        .session
        .command()
        .args([
            "project",
            "doctor",
            "--project",
            project.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run without session");
    assert!(!no_session.status.success());
    let value: Value = serde_json::from_slice(&no_session.stdout).expect("error envelope");
    assert_eq!(value["schema"], "ninocut.cli/v1");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_state");

    let unknown_flag = harness.raw(&with_project(&["project", "doctor", "--bogus"], &project));
    assert!(!unknown_flag.status.success());
    let value: Value = serde_json::from_slice(&unknown_flag.stdout).expect("clap error envelope");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");

    // Semantic project validation failure blocks --apply-safe without writing.
    let mut invalid: Value = serde_json::from_slice(&before).expect("parse project");
    invalid["fps"]["numerator"] = json!(0);
    let invalid_path = harness.root.join("invalid-project.json");
    std::fs::write(&invalid_path, serde_json::to_string_pretty(&invalid).unwrap())
        .expect("write invalid project");
    let invalid_before = std::fs::read(&invalid_path).expect("read invalid before");
    let report = harness.ok(&with_project(&["project", "doctor"], &invalid_path));
    let fps_issue = find_issue(&report, "invalid_project_fps");
    assert_eq!(fps_issue["severity"], "error");
    assert_eq!(report["summary"]["safe_fixes_available"], 0);
    harness.err(
        &with_project(&["project", "doctor", "--apply-safe"], &invalid_path),
        "invalid_argument",
    );
    assert_eq!(
        invalid_before,
        std::fs::read(&invalid_path).expect("invalid project must not change")
    );

    // Human readable output includes issues and suggested actions and no JSON.
    let human = harness.human(&with_project(&["project", "doctor"], &invalid_path));
    assert!(human.status.success());
    let human_out = String::from_utf8_lossy(&human.stdout);
    assert!(human_out.contains("project doctor for `ErrorDoctor`"));
    assert!(human_out.contains("invalid_project_fps"));
    assert!(human_out.contains("->"));
    assert!(!human_out.trim_start().starts_with('{'));
}

#[test]
fn project_doctor_bounds_large_issue_lists() {
    let harness = Harness::new("doctor-bounds");
    let project = harness.project("BoundsDoctor");
    let mut big = ninocut_engine::Project::new("BoundsDoctor", 64.0, 64.0).expect("new project");
    for index in 0..520 {
        let asset = ninocut_core::AssetId::new(format!("asset-{index:03}")).expect("asset id");
        big.assets
            .insert(asset, format!("assets/missing-{index:03}.png"));
    }
    big.save(&project).expect("save big project");

    let data = harness.ok(&with_project(&["project", "doctor"], &project));
    let issues = data["issues"].as_array().expect("issues array");
    assert_eq!(issues.len(), 500);
    assert_eq!(data["summary"]["returned"], 500);
    assert_eq!(data["summary"]["truncated"], true);
    assert_eq!(data["summary"]["total"], 1040);
    assert_eq!(data["summary"]["errors"], 520);
    assert_eq!(data["summary"]["warnings"], 520);
    assert_eq!(data["summary"]["infos"], 0);
    assert_eq!(data["limits"]["issues_truncated"], true);
    assert_eq!(issues[0]["code"], "missing_asset_file");
    assert_eq!(data["summary"]["safe_fixes_available"], 0);
}
