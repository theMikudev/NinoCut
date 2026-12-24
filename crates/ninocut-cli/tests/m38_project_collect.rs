//! M38 project packaging / media collection coverage: deterministic .ncpkg
//! archives, manifest schema/hashes, referenced-only assets, timeline/scene
//! references, typed missing-asset/unsafe-input errors, atomic output and
//! overwrite semantics, plugin installed/missing/disabled payloads, agent
//! memory include/absent/invalid handling, user-font bundling vs
//! system/generic/override fonts, bounds, human output, strict JSON, and
//! capabilities/help.

mod common;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
    user_fonts: PathBuf,
}

impl Harness {
    fn new(label: &str) -> Self {
        let session = TestSession::new(label);
        let root = session.root.clone();
        let plugins = root.join(".test-plugins");
        let user_fonts = root.join(".test-user-fonts");
        Self {
            session,
            root,
            plugins,
            user_fonts,
        }
    }

    fn command_with_env(&self, args: &[String], json: bool) -> Command {
        let mut command = self.session.command();
        command
            .env("NINOCUT_PLUGIN_ROOT", &self.plugins)
            .env("NINOCUT_USER_FONTS", &self.user_fonts)
            .env_remove("NINOCUT_FONTS");
        command
            .args(args)
            .arg("--session-id")
            .arg(&self.session.id);
        if json {
            command.arg("--json");
        }
        command
    }

    fn raw(&self, args: &[String]) -> Output {
        self.command_with_env(args, true)
            .output()
            .expect("run ninocut")
    }

    fn raw_with_fonts_override(&self, args: &[String], override_dir: &Path) -> Output {
        let mut command = self.command_with_env(args, true);
        command.env("NINOCUT_FONTS", override_dir);
        command.output().expect("run ninocut")
    }

    fn human(&self, args: &[String]) -> Output {
        self.command_with_env(args, false)
            .output()
            .expect("run ninocut")
    }

    fn ok(&self, args: &[String]) -> Value {
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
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
        let output = self.raw(args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON failure stdout: {error}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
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

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn archived_font_bytes(replacement: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/NotoSans-Regular.ttf");
    let mut bytes = std::fs::read(&path).expect("read bundled Noto Sans");
    let needle: Vec<u8> = "Noto Sans"
        .encode_utf16()
        .flat_map(|unit| unit.to_be_bytes())
        .collect();
    let replacement: Vec<u8> = replacement
        .encode_utf16()
        .flat_map(|unit| unit.to_be_bytes())
        .collect();
    assert_eq!(needle.len(), replacement.len());
    let mut replaced = 0usize;
    let mut index = 0usize;
    while index + needle.len() <= bytes.len() {
        if bytes[index..index + needle.len()] == needle {
            bytes[index..index + needle.len()].copy_from_slice(&replacement);
            replaced += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    assert!(replaced >= 1, "bundled font family record was not found");
    bytes
}

fn oversized_font_bytes(base: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0u8; 64 * 1024 * 1024 + 1024 * 1024];
    bytes[..base.len()].copy_from_slice(base);
    bytes
}

fn archive_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let bytes = std::fs::read(path).expect("read package bytes");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("open .ncpkg zip archive");
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).expect("read zip entry");
        assert!(!entry.is_dir(), "package must not contain directory entries");
        assert!(!entry.is_symlink(), "package must not contain symlink entries");
        let name = std::str::from_utf8(entry.name_raw())
            .expect("UTF-8 entry name")
            .to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).expect("read zip entry data");
        assert!(
            entries.insert(name.clone(), data).is_none(),
            "duplicate archive entry {name}"
        );
    }
    entries
}

fn package_manifest(entries: &BTreeMap<String, Vec<u8>>) -> Value {
    let manifest_bytes = entries
        .get("manifest.json")
        .expect("manifest.json must exist");
    let manifest: Value = serde_json::from_slice(manifest_bytes).expect("parse manifest.json");
    ninocut_schemas::validate_document("project-package", &manifest)
        .expect("manifest must match project-package schema");
    assert_eq!(manifest["schema"], "ninocut.project-package/v1");
    assert_eq!(manifest["format"], "ninocut.ncpkg/v1");
    assert_eq!(manifest["created_by"]["name"], "NinoCut");
    assert_eq!(
        manifest["created_by"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    let listed = manifest["entries"].as_array().expect("manifest entries");
    let mut paths: Vec<String> = listed
        .iter()
        .map(|entry| entry["path"].as_str().expect("entry path").to_string())
        .collect();
    assert!(
        !paths.iter().any(|path| path == "manifest.json"),
        "manifest.entries must exclude manifest.json"
    );
    let mut sorted_paths = paths.clone();
    sorted_paths.sort();
    assert_eq!(paths, sorted_paths, "manifest entries must be sorted");
    paths.push("manifest.json".to_string());
    paths.sort();
    let actual: Vec<String> = entries.keys().cloned().collect();
    assert_eq!(actual, paths, "archive entries must match manifest entries");
    for entry in listed {
        let path = entry["path"].as_str().expect("entry path");
        let data = entries
            .get(path)
            .unwrap_or_else(|| panic!("missing archive entry {path}"));
        assert_eq!(entry["size"].as_u64(), Some(data.len() as u64));
        assert_eq!(entry["sha256"], sha256_hex(data));
        assert!(entry["kind"].as_str().is_some_and(|kind| !kind.is_empty()));
    }
    manifest
}

fn find_item<'a>(items: &'a Value, key: &str, value: &str) -> &'a Value {
    items
        .as_array()
        .unwrap_or_else(|| panic!("expected array: {items}"))
        .iter()
        .find(|item| item[key] == value)
        .unwrap_or_else(|| panic!("missing {key}={value} in {items}"))
}

fn has_note(notes: &Value, kind: &str, id: &str, reason: &str) -> bool {
    notes
        .as_array()
        .expect("notes array")
        .iter()
        .any(|note| note["kind"] == kind && note["id"] == id && note["reason"] == reason)
}

fn install_test_plugin(harness: &Harness, id: &str, version: &str) -> (Vec<u8>, Vec<u8>) {
    let source = harness.root.join(format!("plugin-source-{id}"));
    std::fs::create_dir_all(&source).expect("create plugin source");
    let wasm = wat::parse_str("(module (memory (export \"memory\") 1))")
        .expect("compile minimal wasm");
    std::fs::write(source.join("plugin.wasm"), &wasm).expect("write plugin wasm");
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: id.to_string(),
        name: "Collect Test Plugin".to_string(),
        plugin_type: "effect".to_string(),
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        skills: Vec::new(),
        effect: EffectMetadata {
            name: "Collect Test Effect".to_string(),
            description: "Fixture".to_string(),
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
    let registry = PluginRegistry::new(harness.plugins.clone()).expect("open plugin registry");
    registry
        .install_local(&source, Some(version))
        .expect("install test plugin");
    let installed_manifest = std::fs::read(
        harness
            .plugins
            .join("plugins")
            .join(id)
            .join("marketplace.json"),
    )
    .expect("read installed marketplace.json");
    (wasm, installed_manifest)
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

#[test]
fn collect_capabilities_and_help_expose_command() {
    let harness = Harness::new("m38-cap");
    let data = harness.ok(&sv(&["capabilities", "project.collect"]));
    let entries = data.as_array().expect("capabilities array");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["command"], "project.collect");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], true);
    let flags = entry["flags"].as_array().expect("flags array");
    let output = flags
        .iter()
        .find(|flag| flag["long"] == "output")
        .expect("--output capability flag");
    assert_eq!(output["takes_value"], true);
    assert_eq!(output["required"], true);
    let project = flags
        .iter()
        .find(|flag| flag["long"] == "project")
        .expect("--project capability flag");
    assert_eq!(project["takes_value"], true);
    assert_eq!(project["required"], false);

    let help = harness
        .session
        .command()
        .args(["project", "collect", "--help"])
        .output()
        .expect("run project collect help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    for token in ["--output", "--project", ".ncpkg", "deterministic"] {
        assert!(text.contains(token), "help missing {token}: {text}");
    }
}

#[test]
fn collect_rich_project_is_deterministic_verified_and_complete() {
    let harness = Harness::new("m38-rich");
    let (wasm, installed_manifest) = install_test_plugin(&harness, "com.example.tint", "1.2.3");
    let project = harness.project("Collect");
    let source_png = harness.root.join("logo-source.png");
    write_png(&source_png);
    let source_wav = harness.root.join("tone-source.wav");
    write_wav(&source_wav);
    let unused_png = harness.root.join("unused-source.png");
    write_png(&unused_png);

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
    harness.ok(&with_project(
        &[
            "asset", "import", unused_png.to_str().unwrap(), "--id", "unused", "--filename",
            "unused.png",
        ],
        &project,
    ));
    let unused_path = project
        .parent()
        .expect("project parent")
        .join("assets")
        .join("unused.png");
    std::fs::remove_file(&unused_path).expect("remove unreferenced asset file");

    harness.ok(&with_project(
        &["node", "create", "--kind", "image", "--id", "photo", "--asset", "logo", "--size", "20,20"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Noto Sans",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "banner", "--size", "200,100", "--markup",
            "<div style=\"font-family: DefinitelyMissingHtmlFont, serif\">Hi</div>",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "photo", "--plugin", "com.example.tint"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "title", "--plugin", "missing-plugin"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "create", "--duration-frames", "60"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "video.main", "--kind", "video", "--name", "Main"],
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

    let memory_input = harness.root.join("memory-input.json");
    std::fs::write(
        &memory_input,
        serde_json::to_string_pretty(&json!({
            "schema": "ninocut.agent/v1",
            "style": "clean geometric titles",
            "preferred_plugins": ["com.example.tint"]
        }))
        .unwrap(),
    )
    .unwrap();
    harness.ok(&with_project(
        &[
            "project", "memory", "set", "--file", memory_input.to_str().unwrap(),
        ],
        &project,
    ));
    let memory_path = project
        .parent()
        .expect("project parent")
        .join(".ninocut")
        .join("agent.json");
    let memory_bytes = std::fs::read(&memory_path).expect("read project memory");
    let raw_project = std::fs::read(&project).expect("read raw project bytes");
    let logo_bytes = std::fs::read(project.parent().unwrap().join("assets").join("logo.png")).unwrap();
    let tone_bytes = std::fs::read(project.parent().unwrap().join("assets").join("tone.wav")).unwrap();

    let out_dir = harness.root.join("out").join("nested");
    let output_one = out_dir.join("one.ncpkg");
    let output_two = out_dir.join("two.ncpkg");
    let first = harness.ok(&with_project(
        &["project", "collect", "--output", output_one.to_str().unwrap()],
        &project,
    ));
    assert!(out_dir.is_dir(), "collect must create output parent inside session");
    assert_eq!(first["schema"], "ninocut.project-package/v1");
    assert_eq!(first["format"], "ninocut.ncpkg/v1");
    assert_eq!(first["verified"], true);
    assert_eq!(first["project"], project.display().to_string());
    assert_eq!(first["output"], common::display_canonical(&output_one));
    let first_bytes = std::fs::read(&output_one).expect("read package one");
    assert_eq!(first["bytes"].as_u64(), Some(first_bytes.len() as u64));
    assert_eq!(first["sha256"], sha256_hex(&first_bytes));

    let second = harness.ok(&with_project(
        &["project", "collect", "--output", output_two.to_str().unwrap()],
        &project,
    ));
    let second_bytes = std::fs::read(&output_two).expect("read package two");
    assert_eq!(first_bytes, second_bytes, "identical inputs must produce identical package bytes");
    assert_eq!(first["sha256"], second["sha256"]);
    assert_eq!(first["entry_count"], second["entry_count"]);

    // Repeating onto an existing regular output atomically replaces it with identical bytes.
    let third = harness.ok(&with_project(
        &["project", "collect", "--output", output_one.to_str().unwrap()],
        &project,
    ));
    assert_eq!(third["sha256"], first["sha256"]);
    assert_eq!(std::fs::read(&output_one).unwrap(), first_bytes);

    // Human output without --json is concise, prints no envelope, and produces the same bytes.
    let output_human = out_dir.join("human.ncpkg");
    let human = harness.human(&with_project(
        &["project", "collect", "--output", output_human.to_str().unwrap()],
        &project,
    ));
    assert!(human.status.success());
    assert!(human.stderr.is_empty(), "human mode stderr: {}", String::from_utf8_lossy(&human.stderr));
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("collected project"));
    assert!(human_text.contains("verified"));
    assert!(!human_text.trim_start().starts_with('{'));
    assert_eq!(std::fs::read(&output_human).unwrap(), first_bytes);
    let leftover: Vec<String> = std::fs::read_dir(&out_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftover.is_empty(), "temporary files left behind: {leftover:?}");

    let entries = archive_entries(&output_one);
    let manifest = package_manifest(&entries);
    let listed = manifest["entries"].as_array().unwrap();
    assert_eq!(first["manifest_entry_count"].as_u64(), Some(listed.len() as u64));
    assert_eq!(first["entry_count"].as_u64(), Some((listed.len() + 1) as u64));

    assert_eq!(entries.get("project.json").expect("project entry"), &raw_project);
    let project_summary = &manifest["project"];
    assert_eq!(project_summary["name"], "Collect");
    assert_eq!(project_summary["resolution"]["width"], 1920.0);
    assert_eq!(project_summary["resolution"]["height"], 1080.0);
    assert_eq!(project_summary["fps"]["numerator"], 30);
    assert_eq!(project_summary["fps"]["denominator"], 1);
    assert_eq!(project_summary["fps_text"], "30/1");
    assert_eq!(project_summary["duration"]["source"], "timeline");
    assert_eq!(project_summary["duration"]["frames"], 60);
    assert_eq!(project_summary["scene_hash"].as_str().unwrap().len(), 64);
    assert_eq!(project_summary["project_sha256"], sha256_hex(&raw_project));
    assert_eq!(project_summary["project_size_bytes"].as_u64(), Some(raw_project.len() as u64));
    assert_eq!(project_summary["id"], format!("sha256:{}", sha256_hex(&raw_project)));

    // Referenced media only; unused asset excluded and reported.
    assert_eq!(entries.get("assets/logo.png").expect("logo entry"), &logo_bytes);
    assert_eq!(entries.get("assets/tone.wav").expect("tone entry"), &tone_bytes);
    assert!(!entries.contains_key("assets/unused.png"));
    assert!(!entries.keys().any(|path| path.starts_with("assets/assets/")));
    let assets = &manifest["assets"];
    assert_eq!(assets["count"], 2);
    assert_eq!(assets["files"], 2);
    let logo = find_item(&assets["items"], "id", "logo");
    assert_eq!(logo["path"], "assets/logo.png");
    assert_eq!(logo["archive_path"], "assets/logo.png");
    assert_eq!(logo["kind"], "image");
    assert_eq!(logo["sha256"], sha256_hex(&logo_bytes));
    assert_eq!(logo["size"].as_u64(), Some(logo_bytes.len() as u64));
    assert!(logo["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["kind"] == "node" && reference["node"] == "photo"));
    assert!(logo["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["kind"] == "timeline_clip"
            && reference["clip"] == "still"
            && reference["track"] == "video.main"));
    let tone = find_item(&assets["items"], "id", "tone");
    assert_eq!(tone["kind"], "audio_wav");
    assert_eq!(tone["archive_path"], "assets/tone.wav");
    assert!(tone["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["kind"] == "timeline_clip"
            && reference["clip"] == "music"
            && reference["track"] == "audio.main"));
    assert!(has_note(&manifest["skipped"], "asset", "unused", "unreferenced"));
    assert_eq!(manifest["dependencies"]["assets"], json!(["logo", "tone"]));

    // Fonts inventory: text + HTML families, bundled Noto Sans not copied, missing HTML family unresolved.
    let fonts = &manifest["fonts"];
    assert_eq!(fonts["status"]["loaded"], true);
    let noto = find_item(&fonts["items"], "family", "Noto Sans");
    assert_eq!(noto["available"], true);
    assert_eq!(noto["source"], "system+bundled");
    assert_eq!(noto["archive_paths"], json!([]));
    assert!(noto["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["node"] == "title" && reference["kind"] == "text"));
    let missing_html = find_item(&fonts["items"], "family", "DefinitelyMissingHtmlFont");
    assert_eq!(missing_html["available"], false);
    assert_eq!(missing_html["source"], "missing");
    assert!(missing_html["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["node"] == "banner" && reference["kind"] == "html"));
    let serif = find_item(&fonts["items"], "family", "serif");
    assert_eq!(serif["available"], true);
    assert_eq!(serif["source"], "generic");
    assert!(fonts["bundled_files"].as_array().unwrap().is_empty());
    assert!(fonts["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "DefinitelyMissingHtmlFont"));
    assert!(has_note(
        &manifest["unresolved"],
        "font",
        "DefinitelyMissingHtmlFont",
        "missing_font"
    ));
    assert!(has_note(
        &manifest["skipped"],
        "font",
        "Noto Sans",
        "system_or_bundled_font_not_bundled"
    ));
    assert!(has_note(
        &manifest["skipped"],
        "font",
        "serif",
        "generic_font_family_not_bundled"
    ));
    assert!(!entries.keys().any(|path| path.starts_with("fonts/")));

    // Plugin payloads: installed plugin bundled, missing plugin recorded honestly.
    let plugins = &manifest["plugins"];
    assert_eq!(plugins["used_count"], 2);
    assert_eq!(plugins["included_count"], 1);
    let tint = find_item(&plugins["items"], "id", "com.example.tint");
    assert_eq!(tint["installed"], true);
    assert_eq!(tint["enabled"], true);
    assert_eq!(tint["status"], "installed");
    assert_eq!(tint["version"], "1.2.3");
    assert_eq!(tint["wasm_archive_path"], "plugins/com.example.tint/plugin.wasm");
    assert_eq!(tint["manifest_archive_path"], "plugins/com.example.tint/marketplace.json");
    assert_eq!(
        entries.get("plugins/com.example.tint/plugin.wasm").expect("plugin wasm entry"),
        &wasm
    );
    assert_eq!(
        entries
            .get("plugins/com.example.tint/marketplace.json")
            .expect("plugin manifest entry"),
        &installed_manifest
    );
    assert_eq!(tint["wasm_sha256"], sha256_hex(&wasm));
    assert_eq!(tint["wasm_size"].as_u64(), Some(wasm.len() as u64));
    assert_eq!(tint["manifest_sha256"], sha256_hex(&installed_manifest));
    assert!(tint["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reference| reference["node"] == "photo"
            && reference["attachment_index"] == 0
            && reference["enabled"] == true));
    let missing_plugin = find_item(&plugins["items"], "id", "missing-plugin");
    assert_eq!(missing_plugin["installed"], false);
    assert_eq!(missing_plugin["enabled"], Value::Null);
    assert_eq!(missing_plugin["status"], "missing");
    assert!(missing_plugin["wasm_archive_path"].is_null());
    assert!(has_note(&manifest["unresolved"], "plugin", "missing-plugin", "missing_plugin"));
    assert!(plugins["unresolved"].as_array().unwrap().iter().any(|entry| entry == "missing-plugin"));
    assert!(!entries.keys().any(|path| path.contains("missing-plugin")));

    // Valid project memory is included under metadata/agent.json.
    let memory = &manifest["memory"];
    assert_eq!(memory["present"], true);
    assert_eq!(memory["included"], true);
    assert_eq!(memory["status"], "included");
    assert_eq!(memory["archive_path"], "metadata/agent.json");
    assert_eq!(memory["sha256"], sha256_hex(&memory_bytes));
    assert_eq!(memory["size"].as_u64(), Some(memory_bytes.len() as u64));
    assert_eq!(memory["schema"], "ninocut.agent/v1");
    assert_eq!(entries.get("metadata/agent.json").expect("memory entry"), &memory_bytes);
    assert_eq!(manifest["dependencies"]["memory"], true);
    assert_eq!(
        manifest["dependencies"]["fonts"],
        json!(["DefinitelyMissingHtmlFont", "Noto Sans", "serif"])
    );
    assert_eq!(
        manifest["dependencies"]["plugins"],
        json!(["com.example.tint", "missing-plugin"])
    );

    assert_eq!(manifest["limits"]["max_entries"], 1024);
    assert_eq!(manifest["limits"]["max_file_bytes"], 256 * 1024 * 1024);
    assert_eq!(manifest["limits"]["max_total_bytes"], 512 * 1024 * 1024);
    assert_eq!(manifest["limits"]["max_path_len"], 512);
    assert_eq!(manifest["limits"]["max_path_segment_len"], 128);
    assert_eq!(manifest["limits"]["max_project_json_bytes"], 64 * 1024 * 1024);
    assert_eq!(manifest["limits"]["max_memory_bytes"], 256 * 1024);
    assert_eq!(manifest["limits"]["max_user_font_bytes"], 64 * 1024 * 1024);
    assert_eq!(manifest["limits"]["max_plugin_wasm_bytes"], 16 * 1024 * 1024);
    let capabilities = &manifest["capabilities"];
    for key in [
        "restore_command",
        "import_command",
        "bundles_system_fonts",
        "bundles_bundled_fonts",
        "bundles_missing_plugins",
        "timestamps",
        "signatures",
        "encryption",
        "network",
    ] {
        assert_eq!(capabilities[key], false, "capability {key}");
    }
    assert_eq!(capabilities["bundles_user_fonts"], true);
    assert_eq!(capabilities["bundles_installed_plugin_binaries"], true);
}

#[test]
fn collect_bundles_used_user_fonts_and_respects_font_override() {
    let harness = Harness::new("m38-fonts");
    std::fs::create_dir_all(&harness.user_fonts).expect("create user font dir");
    let used_font = archived_font_bytes("Nino Test");
    let unused_font = archived_font_bytes("UnusedFnt");
    std::fs::write(harness.user_fonts.join("NinoTest-Regular.ttf"), &used_font).unwrap();
    std::fs::write(harness.user_fonts.join("UnusedFnt-Regular.ttf"), &unused_font).unwrap();
    let project = harness.project("Fonts");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Nino Test, sans-serif",
        ],
        &project,
    ));
    let output = harness.root.join("fonts.ncpkg");
    let data = harness.ok(&with_project(
        &["project", "collect", "--output", output.to_str().unwrap()],
        &project,
    ));
    assert_eq!(data["fonts"]["used_count"], 2);
    let entries = archive_entries(&output);
    let manifest = package_manifest(&entries);
    assert_eq!(
        entries.get("fonts/NinoTest-Regular.ttf").expect("user font entry"),
        &used_font
    );
    assert!(!entries.contains_key("fonts/UnusedFnt-Regular.ttf"));
    let fonts = &manifest["fonts"];
    let nino = find_item(&fonts["items"], "family", "Nino Test");
    assert_eq!(nino["available"], true);
    assert_eq!(nino["source"], "user");
    assert_eq!(nino["archive_paths"], json!(["fonts/NinoTest-Regular.ttf"]));
    assert_eq!(nino["references"][0]["node"], "title");
    assert_eq!(nino["references"][0]["kind"], "text");
    assert!(nino["references"][0]["precomp"].is_null());
    let sans = find_item(&fonts["items"], "family", "sans-serif");
    assert_eq!(sans["available"], true);
    assert_eq!(sans["source"], "generic");
    assert_eq!(sans["archive_paths"], json!([]));
    let bundled = fonts["bundled_files"].as_array().unwrap();
    assert_eq!(bundled.len(), 1);
    assert_eq!(bundled[0]["archive_path"], "fonts/NinoTest-Regular.ttf");
    assert_eq!(bundled[0]["filename"], "NinoTest-Regular.ttf");
    assert_eq!(bundled[0]["sha256"], sha256_hex(&used_font));
    assert_eq!(bundled[0]["size"].as_u64(), Some(used_font.len() as u64));
    assert!(bundled[0]["families"]
        .as_array()
        .unwrap()
        .iter()
        .any(|family| family.as_str() == Some("Nino Test")));
    assert!(fonts["unresolved"].as_array().unwrap().is_empty());
    assert!(has_note(
        &manifest["skipped"],
        "font",
        "sans-serif",
        "generic_font_family_not_bundled"
    ));
    assert_eq!(manifest["memory"]["present"], false);
    assert_eq!(manifest["memory"]["status"], "absent");
    assert!(!entries.contains_key("metadata/agent.json"));

    // NINOCUT_FONTS override fonts are inventoried but never bundled as user fonts.
    let override_output = harness.root.join("override.ncpkg");
    let override_args = with_project(
        &["project", "collect", "--output", override_output.to_str().unwrap()],
        &project,
    );
    let override_run = harness.raw_with_fonts_override(&override_args, &harness.user_fonts);
    assert!(
        override_run.status.success(),
        "override collect failed: stdout={} stderr={}",
        String::from_utf8_lossy(&override_run.stdout),
        String::from_utf8_lossy(&override_run.stderr)
    );
    assert!(override_run.stderr.is_empty());
    let override_entries = archive_entries(&override_output);
    let override_manifest = package_manifest(&override_entries);
    assert!(!override_entries.keys().any(|path| path.starts_with("fonts/")));
    let override_nino = find_item(&override_manifest["fonts"]["items"], "family", "Nino Test");
    assert_eq!(override_nino["available"], true);
    assert_eq!(override_nino["source"], "NINOCUT_FONTS");
    assert_eq!(override_nino["archive_paths"], json!([]));
    assert!(override_manifest["fonts"]["bundled_files"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(has_note(
        &override_manifest["skipped"],
        "font",
        "Nino Test",
        "override_font_not_bundled"
    ));
}

#[test]
fn collect_bundles_used_user_fonts_case_insensitively() {
    let harness = Harness::new("m38-font-case");
    std::fs::create_dir_all(&harness.user_fonts).expect("create user font dir");
    let font = archived_font_bytes("Nino Test");
    std::fs::write(harness.user_fonts.join("NinoTest-Regular.ttf"), &font).unwrap();
    let project = harness.project("FontCase");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "nino TEST",
        ],
        &project,
    ));
    let output = harness.root.join("font-case.ncpkg");
    harness.ok(&with_project(
        &["project", "collect", "--output", output.to_str().unwrap()],
        &project,
    ));
    let entries = archive_entries(&output);
    assert_eq!(
        entries.get("fonts/NinoTest-Regular.ttf").expect("case-insensitive font entry"),
        &font
    );
    let manifest = package_manifest(&entries);
    let item = find_item(&manifest["fonts"]["items"], "family", "nino TEST");
    assert_eq!(item["available"], true);
    assert_eq!(item["source"], "user");
    assert_eq!(
        item["archive_paths"],
        json!(["fonts/NinoTest-Regular.ttf"])
    );
    let bundled = manifest["fonts"]["bundled_files"].as_array().unwrap();
    assert_eq!(bundled.len(), 1);
    assert_eq!(bundled[0]["filename"], "NinoTest-Regular.ttf");
    assert!(bundled[0]["families"]
        .as_array()
        .unwrap()
        .iter()
        .any(|family| family.as_str() == Some("Nino Test")));
}

#[test]
fn collect_skips_unused_unsafe_oversized_and_symlinked_user_fonts() {
    let harness = Harness::new("m38-font-unused-unsafe");
    std::fs::create_dir_all(&harness.user_fonts).expect("create user font dir");
    let used_font = archived_font_bytes("Nino Test");
    let unused_font = archived_font_bytes("UnusedFnt");
    std::fs::write(harness.user_fonts.join("NinoTest-Regular.ttf"), &used_font).unwrap();
    std::fs::write(harness.user_fonts.join(".hidden.ttf"), &unused_font).unwrap();
    std::fs::write(
        harness.user_fonts.join("HugeUnused.ttf"),
        oversized_font_bytes(&unused_font),
    )
    .unwrap();
    let _ = try_symlink_file(
        &harness.user_fonts.join(".hidden.ttf"),
        &harness.user_fonts.join("LinkedUnused.ttf"),
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let name = std::ffi::OsString::from_vec(b"nonutf8-\xFF.ttf".to_vec());
        std::fs::write(harness.user_fonts.join(name), &unused_font).unwrap();
    }
    let project = harness.project("FontUnused");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Nino Test",
        ],
        &project,
    ));
    let output = harness.root.join("fonts-unused.ncpkg");
    harness.ok(&with_project(
        &["project", "collect", "--output", output.to_str().unwrap()],
        &project,
    ));
    let entries = archive_entries(&output);
    assert_eq!(
        entries.get("fonts/NinoTest-Regular.ttf").expect("used font entry"),
        &used_font
    );
    assert!(!entries.keys().any(|path| path.contains("hidden")));
    assert!(!entries.keys().any(|path| path.contains("HugeUnused")));
    assert!(!entries.keys().any(|path| path.contains("LinkedUnused")));
    let manifest = package_manifest(&entries);
    assert_eq!(manifest["fonts"]["bundled_files"].as_array().unwrap().len(), 1);
}

#[test]
fn collect_rejects_used_oversized_and_unsafe_user_fonts() {
    let oversized_harness = Harness::new("m38-font-huge-used");
    std::fs::create_dir_all(&oversized_harness.user_fonts).expect("create user font dir");
    let huge = archived_font_bytes("Nino Test");
    std::fs::write(
        oversized_harness.user_fonts.join("NinoTest-Huge.ttf"),
        oversized_font_bytes(&huge),
    )
    .unwrap();
    let project = oversized_harness.project("FontHugeUsed");
    oversized_harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Nino Test",
        ],
        &project,
    ));
    let output = oversized_harness.root.join("font-huge.ncpkg");
    let error = oversized_harness.err(
        &with_project(
            &["project", "collect", "--output", output.to_str().unwrap()],
            &project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "package_limit");
    assert!(!output.exists());

    let unsafe_harness = Harness::new("m38-font-unsafe-used");
    std::fs::create_dir_all(&unsafe_harness.user_fonts).expect("create user font dir");
    std::fs::write(unsafe_harness.user_fonts.join(".hidden.ttf"), &huge).unwrap();
    let unsafe_project = unsafe_harness.project("FontUnsafeUsed");
    unsafe_harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Nino Test",
        ],
        &unsafe_project,
    ));
    let unsafe_output = unsafe_harness.root.join("font-unsafe.ncpkg");
    let error = unsafe_harness.err(
        &with_project(
            &["project", "collect", "--output", unsafe_output.to_str().unwrap()],
            &unsafe_project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "unsafe_package_path");
    assert!(!unsafe_output.exists());
}

#[cfg(unix)]
#[test]
fn collect_bundles_colon_plugin_id_with_encoded_archive_path() {
    let harness = Harness::new("m38-colon-plugin");
    let (wasm, installed_manifest) = install_test_plugin(&harness, "acme:glow", "1.0.0");
    let project = harness.project("ColonPlugin");
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "4,4"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "acme:glow"],
        &project,
    ));
    let output = harness.root.join("colon-plugin.ncpkg");
    harness.ok(&with_project(
        &["project", "collect", "--output", output.to_str().unwrap()],
        &project,
    ));
    let entries = archive_entries(&output);
    let manifest = package_manifest(&entries);
    let plugin = find_item(&manifest["plugins"]["items"], "id", "acme:glow");
    assert_eq!(plugin["installed"], true);
    assert_eq!(plugin["status"], "installed");
    assert_eq!(
        plugin["manifest_archive_path"],
        "plugins/%acme%3Aglow/marketplace.json"
    );
    assert_eq!(
        plugin["wasm_archive_path"],
        "plugins/%acme%3Aglow/plugin.wasm"
    );
    assert_eq!(
        entries
            .get("plugins/%acme%3Aglow/marketplace.json")
            .expect("encoded manifest entry"),
        &installed_manifest
    );
    assert_eq!(
        entries
            .get("plugins/%acme%3Aglow/plugin.wasm")
            .expect("encoded wasm entry"),
        &wasm
    );
    assert!(manifest["dependencies"]["plugins"] == json!(["acme:glow"]));
    assert!(!entries.keys().any(|path| path.contains(':')));
}

#[test]
fn collect_missing_assets_and_invalid_projects_fail_typed_without_output() {
    let harness = Harness::new("m38-errors");
    let project = harness.project("Errors");
    let ghost_source = harness.root.join("ghost-source.png");
    write_png(&ghost_source);
    harness.ok(&with_project(
        &[
            "asset", "import", ghost_source.to_str().unwrap(), "--id", "ghost", "--filename",
            "ghost.png",
        ],
        &project,
    ));
    let ghost_path = project.parent().unwrap().join("assets").join("ghost.png");
    std::fs::remove_file(&ghost_path).expect("remove ghost asset file");
    harness.ok(&with_project(
        &["node", "create", "--kind", "image", "--id", "ghost-node", "--asset", "ghost", "--size", "5,5"],
        &project,
    ));
    let existing_output = harness.root.join("keep.ncpkg");
    std::fs::write(&existing_output, b"sentinel").unwrap();
    let error = harness.err(
        &with_project(
            &["project", "collect", "--output", existing_output.to_str().unwrap()],
            &project,
        ),
        "not_found",
    );
    assert_eq!(error["error"]["context"]["kind"], "missing_asset");
    assert_eq!(error["error"]["context"]["asset"], "ghost");
    assert_eq!(std::fs::read(&existing_output).unwrap(), b"sentinel");
    let new_output = harness.root.join("missing.ncpkg");
    harness.err(
        &with_project(
            &["project", "collect", "--output", new_output.to_str().unwrap()],
            &project,
        ),
        "not_found",
    );
    assert!(!new_output.exists());
    let leftovers: Vec<String> = std::fs::read_dir(&harness.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind: {leftovers:?}");

    // Unmapped referenced asset fails typed not_found.
    let unmapped_harness = Harness::new("m38-unmapped");
    let unmapped_project = unmapped_harness.project("Unmapped");
    unmapped_harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "orphan", "--asset", "unmapped", "--size",
            "5,5",
        ],
        &unmapped_project,
    ));
    let unmapped_output = unmapped_harness.root.join("unmapped.ncpkg");
    let error = unmapped_harness.err(
        &with_project(
            &["project", "collect", "--output", unmapped_output.to_str().unwrap()],
            &unmapped_project,
        ),
        "not_found",
    );
    assert_eq!(error["error"]["context"]["kind"], "missing_asset_mapping");
    assert_eq!(error["error"]["context"]["asset"], "unmapped");
    assert!(!unmapped_output.exists());

    // Malformed / missing projects fail typed without writing output.
    let bad_dir = harness.root.join("bad-project");
    std::fs::create_dir_all(&bad_dir).unwrap();
    let bad_project = bad_dir.join("project.json");
    std::fs::write(&bad_project, b"{ not json").unwrap();
    let bad_output = harness.root.join("bad.ncpkg");
    harness.err(
        &[
            "project".to_owned(),
            "collect".to_owned(),
            "--output".to_owned(),
            bad_output.to_string_lossy().into_owned(),
            "--project".to_owned(),
            bad_project.to_string_lossy().into_owned(),
        ],
        "invalid_argument",
    );
    assert!(!bad_output.exists());
    let missing_project = harness.root.join("does-not-exist").join("project.json");
    harness.err(
        &[
            "project".to_owned(),
            "collect".to_owned(),
            "--output".to_owned(),
            bad_output.to_string_lossy().into_owned(),
            "--project".to_owned(),
            missing_project.to_string_lossy().into_owned(),
        ],
        "not_found",
    );
    assert!(!bad_output.exists());

    // Output must stay inside the session folder and use .ncpkg.
    let outside_dir = common::unique_root("m38-outside");
    let outside_output = outside_dir.join("escape.ncpkg");
    let valid_harness = Harness::new("m38-output");
    let valid_project = valid_harness.project("Output");
    valid_harness.err(
        &with_project(
            &["project", "collect", "--output", outside_output.to_str().unwrap()],
            &valid_project,
        ),
        "invalid_state",
    );
    assert!(!outside_output.exists());
    let wrong_ext = valid_harness.root.join("package.zip");
    let error = valid_harness.err(
        &with_project(
            &["project", "collect", "--output", wrong_ext.to_str().unwrap()],
            &valid_project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "invalid_output_extension");
    assert!(!wrong_ext.exists());
    let _ = std::fs::remove_dir_all(outside_dir);
}

#[test]
fn collect_rejects_symlinked_assets_outputs_and_plugin_registry() {
    let harness = Harness::new("m38-symlink");
    let project = harness.project("Symlink");
    let source = harness.root.join("real-source.png");
    write_png(&source);
    harness.ok(&with_project(
        &[
            "asset", "import", source.to_str().unwrap(), "--id", "real", "--filename", "real.png",
        ],
        &project,
    ));
    let real_asset = project.parent().unwrap().join("assets").join("real.png");
    let sym_asset = project.parent().unwrap().join("assets").join("sym.png");
    if !try_symlink_file(&real_asset, &sym_asset) {
        return;
    }
    // Add the symlink path to the project mapping and reference it.
    let mut value: Value = serde_json::from_slice(&std::fs::read(&project).unwrap()).unwrap();
    value["assets"]["sym"] = json!("assets/sym.png");
    std::fs::write(&project, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    harness.ok(&with_project(
        &["node", "create", "--kind", "image", "--id", "sym-node", "--asset", "sym", "--size", "4,4"],
        &project,
    ));
    let output = harness.root.join("symlink.ncpkg");
    let error = harness.err(
        &with_project(
            &["project", "collect", "--output", output.to_str().unwrap()],
            &project,
        ),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "unsafe_symlink");
    assert!(!output.exists());

    // Symlinked output path is rejected even when it stays inside the session.
    let clean_harness = Harness::new("m38-symlink-out");
    let clean_project = clean_harness.project("Clean");
    let target = clean_harness.root.join("target.ncpkg");
    std::fs::write(&target, b"target-sentinel").unwrap();
    let link = clean_harness.root.join("link.ncpkg");
    if !try_symlink_file(&target, &link) {
        return;
    }
    let error = clean_harness.err(
        &with_project(
            &["project", "collect", "--output", link.to_str().unwrap()],
            &clean_project,
        ),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "unsafe_output_path");
    assert_eq!(std::fs::read(&target).unwrap(), b"target-sentinel");

    // Symlinked plugin registry directory is rejected when plugins are referenced.
    let plugin_harness = Harness::new("m38-symlink-plugins");
    let plugin_project = plugin_harness.project("PluginSymlink");
    plugin_harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "10,10"],
        &plugin_project,
    ));
    plugin_harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.any"],
        &plugin_project,
    ));
    std::fs::create_dir_all(plugin_harness.root.join(".test-plugins")).unwrap();
    let real_plugins = plugin_harness.root.join("real-plugins");
    std::fs::create_dir_all(&real_plugins).unwrap();
    let plugin_link = plugin_harness.plugins.join("plugins");
    if !try_symlink_dir(&real_plugins, &plugin_link) {
        return;
    }
    let plugin_output = plugin_harness.root.join("plugins.ncpkg");
    let error = plugin_harness.err(
        &with_project(
            &["project", "collect", "--output", plugin_output.to_str().unwrap()],
            &plugin_project,
        ),
        "invalid_state",
    );
    assert_eq!(error["error"]["context"]["kind"], "plugin_registry_unsafe");
    assert!(!plugin_output.exists());
}

#[test]
fn collect_records_disabled_plugins_and_rejects_invalid_memory() {
    let harness = Harness::new("m38-memory-plugin");
    let (wasm, _manifest) = install_test_plugin(&harness, "com.example.tint", "1.0.0");
    let project = harness.project("MemoryPlugin");
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "10,10"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint"],
        &project,
    ));
    let registry = PluginRegistry::new(harness.plugins.clone()).unwrap();
    registry
        .set_enabled("com.example.tint", false)
        .expect("disable test plugin");
    let output = harness.root.join("disabled.ncpkg");
    let data = harness.ok(&with_project(
        &["project", "collect", "--output", output.to_str().unwrap()],
        &project,
    ));
    assert_eq!(data["plugins"]["included_count"], 1);
    let entries = archive_entries(&output);
    let manifest = package_manifest(&entries);
    let plugin = find_item(&manifest["plugins"]["items"], "id", "com.example.tint");
    assert_eq!(plugin["installed"], true);
    assert_eq!(plugin["enabled"], false);
    assert_eq!(plugin["status"], "disabled");
    assert_eq!(entries.get("plugins/com.example.tint/plugin.wasm").expect("wasm entry"), &wasm);
    assert!(plugin_harness_unresolved_empty(&manifest));

    // Invalid memory fails typed and leaves no output.
    let memory_dir = project.parent().unwrap().join(".ninocut");
    std::fs::create_dir_all(&memory_dir).unwrap();
    let memory_file = memory_dir.join("agent.json");
    std::fs::write(&memory_file, b"{bad").unwrap();
    let bad_output = harness.root.join("bad-memory.ncpkg");
    let error = harness.err(
        &with_project(
            &["project", "collect", "--output", bad_output.to_str().unwrap()],
            &project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_invalid_json");
    assert!(!bad_output.exists());

    // Oversized memory fails typed too.
    let oversized = format!(
        "{{\"schema\":\"ninocut.agent/v1\",\"style\":\"{}\"}}",
        "a".repeat(300 * 1024)
    );
    std::fs::write(&memory_file, oversized).unwrap();
    let error = harness.err(
        &with_project(
            &["project", "collect", "--output", bad_output.to_str().unwrap()],
            &project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "memory_oversized");
    assert!(!bad_output.exists());
    let leftovers: Vec<String> = std::fs::read_dir(&harness.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind: {leftovers:?}");
}

fn plugin_harness_unresolved_empty(manifest: &Value) -> bool {
    manifest["plugins"]["unresolved"]
        .as_array()
        .is_some_and(|items| items.is_empty())
}

#[test]
fn collect_bounds_reject_oversized_path_segments() {
    let harness = Harness::new("m38-bounds");
    let project = harness.project("Bounds");
    let source = harness.root.join("long-source.png");
    write_png(&source);
    harness.ok(&with_project(
        &[
            "asset", "import", source.to_str().unwrap(), "--id", "long", "--filename", "long.png",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "create", "--kind", "image", "--id", "long-node", "--asset", "long", "--size", "5,5"],
        &project,
    ));
    let mut value: Value = serde_json::from_slice(&std::fs::read(&project).unwrap()).unwrap();
    value["assets"]["long"] = json!(format!("assets/{}.png", "a".repeat(129)));
    std::fs::write(&project, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    let output = harness.root.join("long.ncpkg");
    let error = harness.err(
        &with_project(
            &["project", "collect", "--output", output.to_str().unwrap()],
            &project,
        ),
        "invalid_argument",
    );
    assert_eq!(error["error"]["context"]["kind"], "unsafe_package_path");
    assert!(!output.exists());
}
