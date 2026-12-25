//! Integration coverage for the M37 read-only project context command.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::Value;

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
        let args = vec![
            "project".to_owned(),
            "create".to_owned(),
            name.to_owned(),
        ];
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

fn find_item<'a>(items: &'a Value, key: &str, value: &str) -> &'a Value {
    items
        .as_array()
        .unwrap_or_else(|| panic!("expected array: {items}"))
        .iter()
        .find(|item| item[key] == value)
        .unwrap_or_else(|| panic!("missing {key}={value} in {items}"))
}

fn diagnostic_codes(data: &Value) -> Vec<String> {
    data["diagnostics"]["items"]
        .as_array()
        .expect("diagnostic items")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn build_rich_project(harness: &Harness) -> PathBuf {
    let project = harness.project("Context");
    let source_png = harness.root.join("source.png");
    write_png(&source_png);
    let source_wav = harness.root.join("source.wav");
    write_wav(&source_wav);
    harness.ok(&with_project(
        &[
            "asset",
            "import",
            source_png.to_str().unwrap(),
            "--id",
            "logo",
            "--filename",
            "logo.png",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "asset",
            "import",
            source_wav.to_str().unwrap(),
            "--id",
            "tone",
            "--filename",
            "tone.wav",
        ],
        &project,
    ));
    let ghost_png = harness.root.join("ghost-source.png");
    write_png(&ghost_png);
    harness.ok(&with_project(
        &[
            "asset",
            "import",
            ghost_png.to_str().unwrap(),
            "--id",
            "ghost",
            "--filename",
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
        &[
            "node", "effect", "add", "card", "--type", "blur", "--radius", "2",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "card", "--plugin", "missing-plugin", "--padding",
            "4",
        ],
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
        &[
            "animation", "clip", "add", "card", "--id", "fade", "--name", "Fade",
            "--duration-frames", "30",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "channel", "add", "card", "fade", "--path", "opacity", "--frame", "0",
            "--value", "0.5",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "card", "fade", "--path", "opacity", "--frame", "15",
            "--value", "1",
        ],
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
        &[
            "timeline", "clip", "add", "video.main", "--id", "still", "--kind", "image",
            "--asset", "logo", "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "audio.main", "--id", "music", "--kind", "audio",
            "--asset", "tone", "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "marker", "add", "--frame", "15", "--name", "hook"],
        &project,
    ));
    project
}

#[test]
fn capabilities_and_help_expose_project_context() {
    let harness = Harness::new("context-cap");
    let data = harness.ok(&sv(&["capabilities", "project.context"]));
    let entries = data.as_array().expect("capabilities array");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["command"], "project.context");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], false);
    assert!(entry["summary"]
        .as_str()
        .is_some_and(|summary| summary.contains("static context")));
    let flags = entry["flags"].as_array().expect("flags array");
    for name in ["node", "project"] {
        let flag = flags
            .iter()
            .find(|flag| flag["long"] == name)
            .unwrap_or_else(|| panic!("missing --{name} capability flag"));
        assert_eq!(flag["takes_value"], true);
    }
    let help = harness
        .session
        .command()
        .args(["project", "context", "--help"])
        .output()
        .expect("run help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("--node"), "help missing --node: {text}");
    assert!(
        text.contains("read-only static context"),
        "help missing summary: {text}"
    );
}

#[test]
fn project_context_reports_sections_deterministically() {
    let harness = Harness::new("context-rich");
    let project = build_rich_project(&harness);
    // Flush the watcher's pending periodic state save before capturing the
    // read-only context twice; otherwise the live session `seq` can advance
    // asynchronously between the two invocations (not a context mutation).
    harness.ok(&sv(&["session", "update", "--label", "context-rich"]));
    let args = with_project(&["project", "context"], &project);
    let first = harness.raw(&args);
    assert!(
        first.status.success(),
        "context failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&first.stderr));
    let text = String::from_utf8(first.stdout.clone()).expect("utf8 stdout");
    let trimmed = text.trim();
    assert!(trimmed.starts_with('{') && trimmed.ends_with('}'));
    let envelope: Value = serde_json::from_str(trimmed).expect("single JSON envelope");
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["command"], "project.context");
    assert_eq!(envelope["ok"], true);
    let data = &envelope["data"];
    assert_eq!(data["schema"], "ninocut.project.context/v1");
    assert_eq!(data["name"], "Context");
    assert_eq!(data["project_schema"], "ninocut.project/v1");
    assert_eq!(data["scene_schema"], "ninocut.scene/v1");
    assert_eq!(data["width"], 1920.0);
    assert_eq!(data["height"], 1080.0);
    assert_eq!(data["fps"]["numerator"], 30);
    assert_eq!(data["fps"]["denominator"], 1);
    assert_eq!(data["fps_text"], "30/1");
    assert_eq!(data["background_hex"], "#000000");
    assert_eq!(data["duration"]["source"], "timeline");
    assert_eq!(data["duration"]["frames"], 60);
    assert_eq!(data["duration"]["seconds"], 2.0);
    assert_eq!(data["state"]["scene_hash"].as_str().unwrap().len(), 64);
    assert_eq!(data["state"]["session"]["id"], harness.session.id);
    assert!(data["state"]["session"]["seq"].is_u64());
    assert_eq!(data["state"]["checkpoints"]["count"], 0);
    assert_eq!(data["limits"]["max_nodes"], 500);

    // Scene graph and precomp summary.
    let scene = &data["scene"];
    assert_eq!(scene["node_count"], 5);
    assert_eq!(scene["root_count"], 2);
    assert_eq!(scene["precomp_count"], 0);
    let card = find_item(&scene["nodes"], "id", "card");
    assert_eq!(card["kind"], "rect");
    assert_eq!(card["name"], "Card");
    assert_eq!(card["parent"], "root");
    assert_eq!(card["visible"], true);
    assert_eq!(card["animated"], true);
    assert_eq!(card["builtin_effects"], 1);
    assert_eq!(card["plugin_effects"], 1);
    assert_eq!(card["bounds"]["local"]["width"], 100.0);
    assert_eq!(card["bounds"]["local"]["height"], 50.0);
    assert!(card["bounds"]["world"]["x"].is_number());
    let title = find_item(&scene["nodes"], "id", "title");
    assert_eq!(title["kind"], "text");

    // Assets, hashes, dimensions, and missing references.
    let assets = &data["assets"];
    assert_eq!(assets["count"], 3);
    let logo = find_item(&assets["items"], "id", "logo");
    assert_eq!(logo["kind"], "image");
    assert_eq!(logo["path"], "assets/logo.png");
    assert_eq!(logo["exists"], true);
    assert_eq!(logo["referenced"], true);
    assert!(logo["size_bytes"].as_u64().unwrap() > 0);
    assert_eq!(logo["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(logo["dimensions"]["width"], 2);
    assert_eq!(logo["dimensions"]["height"], 2);
    assert!(logo["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["kind"] == "node" && entry["node"] == "photo"));
    assert!(logo["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["kind"] == "timeline_clip" && entry["clip"] == "still"));
    let tone = find_item(&assets["items"], "id", "tone");
    assert_eq!(tone["kind"], "audio_wav");
    assert_eq!(tone["dimensions"], Value::Null);
    let ghost = find_item(&assets["items"], "id", "ghost");
    assert_eq!(ghost["exists"], false);
    assert_eq!(ghost["sha256"], Value::Null);
    let missing = assets["missing"].as_array().unwrap();
    assert!(missing
        .iter()
        .any(|entry| entry["asset"] == "ghost" && entry["reason"] == "missing_asset_file"));
    assert!(missing
        .iter()
        .any(|entry| entry["asset"] == "unmapped" && entry["reason"] == "missing_asset_mapping"));
    assert!(assets["unused"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "ghost"));

    // Fonts used and availability.
    let fonts = &data["fonts"];
    assert_eq!(fonts["status"]["loaded"], true);
    assert_eq!(fonts["text_nodes"], 1);
    let missing_family = find_item(&fonts["families"], "family", "DoesNotExistFont");
    assert_eq!(missing_family["available"], false);
    assert_eq!(missing_family["nodes"][0]["node"], "title");
    let fallback_family = find_item(&fonts["families"], "family", "sans-serif");
    assert_eq!(fallback_family["available"], true);
    assert!(fonts["missing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "DoesNotExistFont"));

    // Animation and timeline summaries.
    let animation = &data["animation"];
    assert_eq!(animation["animated_nodes"], 1);
    assert_eq!(animation["clip_count"], 1);
    assert_eq!(animation["channel_count"], 1);
    assert_eq!(animation["keyframe_count"], 2);
    assert_eq!(animation["nodes"][0]["node"], "card");
    assert_eq!(animation["nodes"][0]["clips"][0]["id"], "fade");
    assert_eq!(animation["nodes"][0]["clips"][0]["channels"][0]["path"], "opacity");
    assert_eq!(animation["range"]["start"]["numerator"], 0);
    assert_eq!(animation["range"]["end"]["denominator"], 1);
    let timeline = &data["timeline"];
    assert_eq!(timeline["exists"], true);
    assert_eq!(timeline["duration_frames"], 60);
    assert_eq!(timeline["track_count"], 2);
    assert_eq!(timeline["clip_count"], 2);
    assert_eq!(timeline["marker_count"], 1);
    assert_eq!(timeline["markers"][0]["name"], "hook");
    assert_eq!(timeline["audio"]["track_count"], 1);
    assert_eq!(timeline["audio"]["clip_count"], 1);
    assert_eq!(timeline["audio"]["assets"], serde_json::json!(["tone"]));
    let video_track = find_item(&timeline["tracks"], "id", "video.main");
    assert_eq!(video_track["clips"][0]["id"], "still");
    assert_eq!(video_track["clips"][0]["asset"], "logo");

    // Plugins and diagnostics.
    let plugins = &data["plugins"];
    assert_eq!(plugins["registry_present"], false);
    assert_eq!(plugins["installed_count"], 0);
    assert_eq!(plugins["used_count"], 2);
    let missing_plugin = plugins["used"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["plugin"] == "missing-plugin")
        .expect("missing plugin reference");
    assert_eq!(missing_plugin["node"], "card");
    assert_eq!(missing_plugin["installed"], false);
    assert_eq!(missing_plugin["available"], false);
    assert_eq!(missing_plugin["status"], "missing");
    assert_eq!(missing_plugin["padding"], 4.0);
    let disabled_plugin = plugins["used"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["plugin"] == "disabled-plugin")
        .expect("disabled plugin reference");
    assert_eq!(disabled_plugin["node"], "title");
    assert_eq!(disabled_plugin["enabled"], false);
    assert_eq!(disabled_plugin["status"], "attachment_disabled");
    let diagnostics = &data["diagnostics"];
    assert_eq!(diagnostics["kind"], "static_validation_and_preflight");
    assert_eq!(diagnostics["valid"], false);
    assert!(diagnostics["errors"].as_u64().unwrap() > 0);
    assert!(diagnostics["warnings"].as_u64().unwrap() > 0);
    let codes = diagnostic_codes(data);
    for code in [
        "missing_asset_file",
        "missing_asset_mapping",
        "unused_asset",
        "missing_font",
        "plugin_missing",
        "plugin_disabled",
    ] {
        assert!(
            codes.iter().any(|candidate| candidate == code),
            "missing diagnostic {code}: {codes:?}"
        );
    }
    let font_diagnostic = diagnostics["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["code"] == "missing_font")
        .expect("missing font diagnostic");
    assert_eq!(font_diagnostic["severity"], "warning");
    assert_eq!(font_diagnostic["node"], "title");
    assert_eq!(font_diagnostic["family"], "DoesNotExistFont");
    assert_eq!(
        diagnostics["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["code"] == "plugin_missing")
            .count(),
        1
    );

    // Deterministic identical bytes without mutations.
    let second = harness.raw(&args);
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn project_context_node_filter_and_errors() {
    let harness = Harness::new("context-node");
    let project = build_rich_project(&harness);
    let args = with_project(&["project", "context", "--node", "card"], &project);
    let data = harness.ok(&args);
    assert_eq!(data["schema"], "ninocut.project.context/v1");
    assert_eq!(data["focus"]["node"], "card");
    assert_eq!(data["node"]["id"], "card");
    assert_eq!(data["node"]["kind"], "rect");
    assert_eq!(data["node"]["children"], serde_json::json!([]));
    assert_eq!(data["node"]["ancestors"], serde_json::json!(["root"]));
    assert_eq!(data["node"]["bounds"]["local"]["width"], 100.0);
    assert!(data["scene"].is_null());
    let related = &data["related"];
    assert_eq!(related["animation"]["node"], "card");
    assert_eq!(related["animation"]["clips"][0]["id"], "fade");
    assert_eq!(related["effects"][0]["type"], "blur");
    assert_eq!(related["effects"][0]["source"], "html_parse");
    assert_eq!(related["plugin_effects"].as_array().unwrap().len(), 1);
    assert_eq!(related["plugin_effects"][0]["plugin"], "missing-plugin");
    assert_eq!(related["plugin_effects"][0]["status"], "missing");
    assert_eq!(related["fonts"]["text_nodes"], 0);
    let codes: Vec<String> = related["diagnostics"]["items"]
        .as_array()
        .expect("related diagnostics")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect();
    assert!(codes.iter().any(|code| code == "plugin_missing"), "{codes:?}");
    assert!(!codes.iter().any(|code| code == "missing_font"), "{codes:?}");
    assert!(!codes.iter().any(|code| code == "missing_asset_file"), "{codes:?}");

    let photo_data = harness.ok(&with_project(
        &["project", "context", "--node", "photo"],
        &project,
    ));
    assert_eq!(photo_data["node"]["id"], "photo");
    assert_eq!(photo_data["related"]["asset"]["id"], "logo");
    assert_eq!(photo_data["related"]["asset"]["dimensions"]["width"], 2);
    assert!(photo_data["related"]["animation"]["clips"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(photo_data["related"]["plugin_effects"]
        .as_array()
        .unwrap()
        .is_empty());

    let title_data = harness.ok(&with_project(
        &["project", "context", "--node", "title"],
        &project,
    ));
    assert_eq!(title_data["related"]["fonts"]["text_nodes"], 1);
    assert!(title_data["related"]["fonts"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "DoesNotExistFont"));
    let title_codes: Vec<String> = title_data["related"]["diagnostics"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect();
    assert!(title_codes.iter().any(|code| code == "missing_font"));
    assert!(title_codes.iter().any(|code| code == "plugin_disabled"));
    assert!(!title_codes.iter().any(|code| code == "plugin_missing"));

    let unknown = harness.err(
        &with_project(&["project", "context", "--node", "missing"], &project),
        "not_found",
    );
    assert_eq!(unknown["error"]["code"], "not_found");
    let invalid = harness.err(
        &with_project(&["project", "context", "--node", "bad/node"], &project),
        "invalid_argument",
    );
    assert_eq!(invalid["error"]["code"], "invalid_argument");

    let human = harness.human(&with_project(&["project", "context", "--node", "card"], &project));
    assert!(human.status.success());
    let human_out = String::from_utf8_lossy(&human.stdout);
    assert!(human_out.contains("project context for node `card`"));
    assert!(human_out.contains("missing-plugin"));
    assert!(!human_out.trim_start().starts_with('{'));
}

#[test]
fn project_context_handles_empty_and_malformed_projects() {
    let harness = Harness::new("context-errors");
    let project = harness.project("Empty");
    let empty = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(empty["schema"], "ninocut.project.context/v1");
    assert_eq!(empty["duration"]["source"], "none");
    assert_eq!(empty["duration"]["frames"], 0);
    assert_eq!(empty["duration"]["seconds"], 0.0);
    assert_eq!(empty["scene"]["node_count"], 0);
    assert_eq!(empty["assets"]["count"], 0);
    assert_eq!(empty["fonts"]["text_nodes"], 0);
    assert_eq!(empty["animation"]["clip_count"], 0);
    assert_eq!(empty["timeline"]["exists"], false);
    assert_eq!(empty["plugins"]["used_count"], 0);
    assert_eq!(empty["diagnostics"]["valid"], true);
    assert_eq!(empty["diagnostics"]["errors"], 0);
    assert_eq!(empty["diagnostics"]["warnings"], 0);

    let human = harness.human(&with_project(&["project", "context"], &project));
    assert!(human.status.success());
    let human_out = String::from_utf8_lossy(&human.stdout);
    assert!(human_out.contains("project context for `Empty`"));
    assert!(!human_out.trim_start().starts_with('{'));

    let missing = harness.root.join("missing-project.json");
    harness.err(
        &with_project(&["project", "context"], &missing),
        "not_found",
    );

    let malformed = harness.root.join("malformed.json");
    std::fs::write(&malformed, "{not json").expect("write malformed");
    harness.err(
        &with_project(&["project", "context"], &malformed),
        "invalid_argument",
    );

    let wrong_schema = harness.root.join("wrong-schema.json");
    let raw = std::fs::read_to_string(&project).expect("read project");
    std::fs::write(
        &wrong_schema,
        raw.replace("ninocut.project/v1", "ninocut.project/v0"),
    )
    .expect("write wrong schema");
    harness.err(
        &with_project(&["project", "context"], &wrong_schema),
        "invalid_argument",
    );

    let no_session = harness
        .session
        .command()
        .args([
            "project",
            "context",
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
}

#[cfg(windows)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[test]
fn project_context_rejects_asset_symlink_escape_without_leaking_target_metadata() {
    let harness = Harness::new("context-asset-symlink");
    let project = harness.project("SymlinkEscape");
    let source_png = harness.root.join("source.png");
    write_png(&source_png);
    harness.ok(&with_project(
        &[
            "asset", "import", source_png.to_str().unwrap(), "--id", "logo", "--filename",
            "logo.png",
        ],
        &project,
    ));
    let asset_path = project
        .parent()
        .expect("project parent")
        .join("assets")
        .join("logo.png");
    let outside_root = common::unique_root("context-outside-asset");
    let outside_png = outside_root.join("outside.png");
    write_png(&outside_png);
    std::fs::remove_file(&asset_path).expect("remove project asset");
    if !try_symlink_file(&outside_png, &asset_path) {
        let _ = std::fs::remove_dir_all(outside_root);
        return;
    }

    let data = harness.ok(&with_project(&["project", "context"], &project));
    let logo = find_item(&data["assets"]["items"], "id", "logo");
    assert_eq!(logo["exists"], false);
    assert_eq!(logo["rejected"], true);
    assert_eq!(logo["rejection_code"], "asset_path_escapes_project");
    assert_eq!(logo["size_bytes"], Value::Null);
    assert_eq!(logo["sha256"], Value::Null);
    assert_eq!(logo["dimensions"], Value::Null);
    assert_eq!(logo["animated"], false);
    assert!(data["assets"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["asset"] == "logo"
            && entry["reason"] == "asset_path_escapes_project"));
    let codes = diagnostic_codes(&data);
    assert!(
        codes.iter().any(|code| code == "asset_path_escapes_project"),
        "missing escape diagnostic: {codes:?}"
    );

    let doctor = harness.ok(&with_project(&["project", "doctor"], &project));
    assert!(doctor["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["code"] == "asset_path_escapes_project" && entry["asset"] == "logo"));

    let _ = std::fs::remove_file(&asset_path);
    let _ = std::fs::remove_dir_all(outside_root);
}

#[test]
fn project_path_rejects_symlinked_project_json_escaping_session() {
    let harness = Harness::new("context-project-symlink");
    let outside_root = common::unique_root("context-outside-project");
    let outside_project = outside_root.join("project.json");
    let project = ninocut_engine::Project::new("Outside", 64.0, 64.0).expect("new project");
    project.save(&outside_project).expect("save outside project");
    let linked_dir = harness.root.join("linked-project");
    std::fs::create_dir_all(&linked_dir).expect("create linked dir");
    let link = linked_dir.join("project.json");
    if !try_symlink_file(&outside_project, &link) {
        let _ = std::fs::remove_dir_all(&linked_dir);
        let _ = std::fs::remove_dir_all(outside_root);
        return;
    }
    let error = harness.err(&with_project(&["project", "info"], &linked_dir), "invalid_state");
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("outside the session folder")),
        "unexpected error: {error}"
    );
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_dir_all(&linked_dir);
    let _ = std::fs::remove_dir_all(outside_root);
}

#[test]
fn project_context_enforces_asset_and_metadata_limits() {
    let harness = Harness::new("context-limits");
    let project = harness.project("Limits");
    let mut big = ninocut_engine::Project::new("Limits", 64.0, 64.0).expect("new project");
    for index in 0..510 {
        let asset = ninocut_core::AssetId::new(format!("asset-{index:03}")).expect("asset id");
        big.assets
            .insert(asset, format!("assets/missing-{index:03}.png"));
    }
    let mut metadata = std::collections::BTreeMap::new();
    metadata.insert("a-huge".to_owned(), Value::String("x".repeat(5000)));
    for index in 0..70 {
        metadata.insert(format!("k{index:03}"), Value::from(index));
    }
    big.scene.set_metadata(Some(metadata));
    big.save(&project).expect("save big project");

    let data = harness.ok(&with_project(&["project", "context"], &project));
    let assets = &data["assets"];
    assert_eq!(assets["count"], 510);
    assert_eq!(assets["items"].as_array().unwrap().len(), 500);
    assert_eq!(assets["items_returned"], 500);
    assert_eq!(assets["items_truncated"], true);
    assert_eq!(assets["unused_count"], 510);
    assert_eq!(assets["unused"].as_array().unwrap().len(), 500);
    assert_eq!(assets["unused_truncated"], true);
    assert_eq!(assets["missing_count"], 510);
    assert_eq!(assets["missing_returned"], 500);
    assert_eq!(assets["missing"].as_array().unwrap().len(), 500);
    assert_eq!(assets["missing_truncated"], true);
    assert_eq!(assets["truncated"], true);

    let metadata = &data["metadata"];
    assert_eq!(metadata["entry_count"], 71);
    assert_eq!(metadata["returned"], 64);
    assert_eq!(metadata["truncated"], true);
    assert_eq!(metadata["entries"].as_array().unwrap().len(), 64);
    let huge = metadata["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == "a-huge")
        .expect("huge metadata entry");
    assert_eq!(huge["truncated"], true);
    assert!(huge.get("value").is_none());
    assert_eq!(data["limits"]["max_asset_hash_bytes"], 64u64 * 1024 * 1024);
    assert_eq!(data["limits"]["max_asset_hash_total_bytes"], 512u64 * 1024 * 1024);
    assert_eq!(data["limits"]["max_unused_assets"], 500);
    assert_eq!(data["limits"]["max_missing_assets"], 500);
    assert_eq!(data["limits"]["max_asset_references"], 100);
    assert_eq!(data["limits"]["max_font_nodes_per_family"], 100);
    assert_eq!(data["limits"]["max_plugin_uses"], 500);
    assert_eq!(data["limits"]["max_metadata_entries"], 64);
    assert_eq!(data["limits"]["max_metadata_value_bytes"], 4096);
    assert_eq!(data["limits"]["max_project_json_bytes"], 64u64 * 1024 * 1024);
}

#[test]
fn project_context_enforces_reference_font_and_plugin_use_limits() {
    let harness = Harness::new("context-ref-limits");
    let project = harness.project("RefLimits");
    let mut model = ninocut_engine::Project::new("RefLimits", 64.0, 64.0).expect("new project");
    let asset = ninocut_core::AssetId::new("logo").expect("asset id");
    model.assets.insert(asset.clone(), "assets/logo.png".to_owned());
    write_png(
        &project
            .parent()
            .expect("project parent")
            .join("assets")
            .join("logo.png"),
    );
    for index in 0..120 {
        let id = ninocut_core::NodeId::new(format!("img-{index:03}")).expect("node id");
        let node = ninocut_scene::Node::new(
            id,
            ninocut_scene::NodeKind::image(
                asset.clone(),
                ninocut_core::Vec2::new(2.0, 2.0),
            ),
        );
        model.scene.add_node(node).expect("add image node");
    }
    for index in 0..105 {
        let id = ninocut_core::NodeId::new(format!("text-{index:03}")).expect("node id");
        let node = ninocut_scene::Node::new(id, ninocut_scene::NodeKind::text("Hi"));
        model.scene.add_node(node).expect("add text node");
    }
    let heavy_id = ninocut_core::NodeId::new("heavy").expect("heavy id");
    let mut heavy = ninocut_scene::Node::new(heavy_id, ninocut_scene::NodeKind::Group);
    for index in 0..501 {
        heavy
            .plugin_effects
            .push(ninocut_scene::PluginEffect::new(format!(
                "plugin-{index:03}"
            )));
    }
    model.scene.add_node(heavy).expect("add heavy node");
    model.save(&project).expect("save ref limits project");

    let data = harness.ok(&with_project(&["project", "context"], &project));
    let logo = find_item(&data["assets"]["items"], "id", "logo");
    assert_eq!(logo["references"].as_array().unwrap().len(), 100);
    assert_eq!(logo["references_total"], 120);
    assert_eq!(logo["references_truncated"], true);

    let fonts = &data["fonts"];
    let family = &fonts["families"][0];
    assert_eq!(family["nodes"].as_array().unwrap().len(), 100);
    assert_eq!(family["node_count"], 105);
    assert_eq!(family["nodes_truncated"], true);
    assert_eq!(fonts["nodes_truncated"], true);
    assert_eq!(fonts["truncated"], true);

    let plugins = &data["plugins"];
    assert_eq!(plugins["used_count"], 501);
    assert_eq!(plugins["used_returned"], 500);
    assert_eq!(plugins["used"].as_array().unwrap().len(), 500);
    assert_eq!(plugins["used_truncated"], true);
}

#[test]
fn project_commands_reject_oversized_project_json() {
    let harness = Harness::new("context-oversized");
    let project = harness.project("Oversized");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&project)
        .expect("open project for sizing");
    file.set_len(64u64 * 1024 * 1024 + 1).expect("set oversized length");
    drop(file);
    for args in [
        with_project(&["project", "context"], &project),
        with_project(&["project", "doctor"], &project),
        with_project(&["project", "validate"], &project),
    ] {
        let error = harness.err(&args, "invalid_argument");
        assert!(
            error["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("larger than")),
            "unexpected error: {error}"
        );
    }
    let patch = harness.root.join("noop.json");
    std::fs::write(
        &patch,
        serde_json::to_string(&serde_json::json!({
            "schema": "ninocut.patch/v1",
            "operations": []
        }))
        .expect("patch json"),
    )
    .expect("write patch");
    let error = harness.err(
        &with_project(&["project", "patch", "apply", patch.to_str().unwrap()], &project),
        "invalid_argument",
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("larger than")),
        "unexpected error: {error}"
    );
}

#[test]
fn project_context_caps_checkpoint_count_and_bytes() {
    let harness = Harness::new("context-checkpoint-caps");
    let project = harness.project("CheckpointCaps");
    harness.ok(&sv(&["checkpoint", "create", "--label", "one"]));
    let directory = project
        .parent()
        .expect("project parent")
        .join("checkpoints");
    let original = std::fs::read_dir(&directory)
        .expect("checkpoint dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .expect("checkpoint file");
    for index in 0..500 {
        std::fs::copy(&original, directory.join(format!("copy-{index:03}.json")))
            .expect("copy checkpoint");
    }
    let data = harness.ok(&with_project(&["project", "context"], &project));
    let checkpoints = &data["state"]["checkpoints"];
    assert_eq!(checkpoints["count"], 500);
    assert_eq!(checkpoints["returned"], 500);
    assert_eq!(checkpoints["total_count"], 501);
    assert_eq!(checkpoints["truncated"], true);
    let listed = harness.ok(&sv(&["checkpoint", "list"]));
    assert_eq!(listed.as_array().expect("checkpoint list array").len(), 500);

    let oversized = directory.join("000-oversized.json");
    let file = std::fs::File::create(&oversized).expect("create oversized checkpoint");
    file.set_len(16u64 * 1024 * 1024 + 1).expect("set oversized length");
    drop(file);
    let data = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(data["state"]["checkpoints"]["count"], Value::Null);
    assert_eq!(data["state"]["checkpoints"]["latest"], Value::Null);
    let codes = diagnostic_codes(&data);
    assert!(
        codes.iter().any(|code| code == "checkpoint_scan_failed"),
        "missing checkpoint warning: {codes:?}"
    );
    let error = harness.err(&sv(&["checkpoint", "list"]), "invalid_argument");
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("larger than")),
        "unexpected error: {error}"
    );
}

#[test]
fn project_context_lists_installed_plugin_metadata_without_payload_or_skill_reads() {
    let harness = Harness::new("context-plugin-metadata");
    let project = harness.project("Plugin Metadata");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "10,10",
            "--fill", "#336699",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "card", "--plugin", "com.example.context",
            "--params", r#"{"amount":0.5}"#,
        ],
        &project,
    ));

    let source = harness.root.join("context-plugin-source");
    std::fs::create_dir_all(&source).expect("create plugin source");
    std::fs::write(source.join("plugin.wasm"), b"\0asm\x01\0\0\0").expect("write plugin wasm");
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.context",
            "name": "Context Plugin",
            "type": "effect",
            "description": "Context metadata fixture",
            "author": "NinoCut tests",
            "license": "MIT",
            "skills": ["SKILL.md"],
            "effect": {
                "name": "Context Effect",
                "params": [
                    { "name": "amount", "type": "float", "default": 0.5, "min": 0.0, "max": 1.0 }
                ]
            }
        }))
        .expect("manifest JSON"),
    )
    .expect("write manifest");
    std::fs::write(source.join("SKILL.md"), "# Context skill\n").expect("write skill");
    let registry = ninocut_plugins::PluginRegistry::new(harness.plugins.clone())
        .expect("open plugin registry");
    let installed = registry
        .install_local(&source, Some("1.0.0"))
        .expect("install context plugin");
    // Remove skill bodies and corrupt the payload after install: strict
    // list/get would reject, while project context only needs metadata and
    // entrypoint file metadata.
    std::fs::remove_file(installed.path.join("SKILL.md")).expect("remove installed skill");
    std::fs::write(installed.path.join("plugin.wasm"), b"not a wasm payload")
        .expect("corrupt installed wasm");

    let data = harness.ok(&with_project(&["project", "context"], &project));
    let plugins = &data["plugins"];
    assert_eq!(plugins["registry_present"], true);
    assert_eq!(plugins["installed_count"], 1);
    assert_eq!(plugins["scan_error"], Value::Null);
    let installed_entry = &plugins["installed"][0];
    assert_eq!(installed_entry["id"], "com.example.context");
    assert_eq!(installed_entry["version"], "1.0.0");
    assert_eq!(installed_entry["enabled"], true);
    assert_eq!(installed_entry["name"], "Context Plugin");
    assert_eq!(installed_entry["effect_name"], "Context Effect");
    assert_eq!(installed_entry["effect_media"], "image");
    let used = &plugins["used"][0];
    assert_eq!(used["plugin"], "com.example.context");
    assert_eq!(used["node"], "card");
    assert_eq!(used["installed"], true);
    assert_eq!(used["available"], true);
    assert_eq!(used["status"], "available");
    assert_eq!(used["manifest_name"], "Context Plugin");
    assert_eq!(used["effect_name"], "Context Effect");
    assert_eq!(used["installed_enabled"], true);
    assert_eq!(used["version"], "1.0.0");
    let codes = diagnostic_codes(&data);
    assert!(
        !codes.iter().any(|code| code == "plugin_registry_error"),
        "unexpected registry warning: {codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "plugin_missing"),
        "unexpected missing plugin: {codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "plugin_invalid_params"),
        "unexpected invalid params: {codes:?}"
    );

    // Focused node context uses the per-id metadata lookup path too.
    let focused = harness.ok(&with_project(
        &["project", "context", "--node", "card"],
        &project,
    ));
    let focused_used = &focused["related"]["plugin_effects"][0];
    assert_eq!(focused_used["plugin"], "com.example.context");
    assert_eq!(focused_used["installed"], true);
    assert_eq!(focused_used["available"], true);
    assert_eq!(focused_used["status"], "available");
}

#[test]
fn project_context_does_not_create_plugin_registry_directories() {
    let harness = Harness::new("context-no-plugin-dir");
    let project = harness.project("NoPlugins");
    assert!(!harness.plugins.exists());
    let data = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(data["plugins"]["registry_present"], false);
    assert_eq!(data["plugins"]["scan_error"], Value::Null);
    assert!(
        !harness.plugins.exists(),
        "project context must not create the plugin root"
    );
    assert!(!harness.plugins.join("plugins").exists());

    std::fs::create_dir_all(&harness.plugins).expect("create plugin root");
    let data = harness.ok(&with_project(&["project", "context"], &project));
    assert_eq!(data["plugins"]["registry_present"], false);
    assert!(
        !harness.plugins.join("plugins").exists(),
        "project context must not create the plugins directory"
    );
}
