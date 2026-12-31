//! Integration coverage for the AI-agent-first editor CLI.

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

    fn raw_without_session(&self, args: &[String]) -> Output {
        self.session
            .command()
            .env("NINOCUT_PLUGIN_ROOT", &self.plugins)
            .args(args)
            .arg("--json")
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

fn write_png(path: &Path, r: u8, g: u8, b: u8) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    let frame = ninocut_render::Frame::filled(2, 2, ninocut_core::Color::from_srgba8(r, g, b, 255))
        .expect("frame");
    frame.save_png(path).expect("write png");
}

#[test]
fn capabilities_mark_all_editor_commands_implemented() {
    let harness = Harness::new("capabilities");
    let data = harness.ok(&sv(&["capabilities"]));
    let commands = data.as_array().expect("capabilities array");
    let expected = [
        "project.info",
        "project.update",
        "project.validate",
        "project.save",
        "project.state",
        "node.create",
        "node.list",
        "node.show",
        "node.bounds",
        "node.tree",
        "node.update",
        "node.delete",
        "node.duplicate",
        "node.reparent",
        "node.reorder",
        "node.effect.add",
        "node.effect.update",
        "node.effect.remove",
        "node.effect.list",
        "node.plugin-effect.add",
        "node.plugin-effect.update",
        "node.plugin-effect.remove",
        "node.plugin-effect.list",
        "node.mask.add",
        "node.mask.update",
        "node.mask.remove",
        "node.mask.list",
        "asset.list",
        "asset.import",
        "asset.remove",
        "asset.relink",
        "asset.info",
        "animation.clip.add",
        "animation.clip.remove",
        "animation.clip.list",
        "animation.clip.show",
        "animation.channel.add",
        "animation.channel.remove",
        "animation.channel.list",
        "animation.keyframe.add",
        "animation.keyframe.update",
        "animation.keyframe.remove",
        "animation.keyframe.list",
        "timeline.info",
        "timeline.create",
        "timeline.set-duration",
        "timeline.set-in-out",
        "timeline.track.add",
        "timeline.track.update",
        "timeline.track.remove",
        "timeline.track.list",
        "timeline.clip.add",
        "timeline.clip.update",
        "timeline.clip.remove",
        "timeline.clip.list",
        "timeline.transition.set",
        "timeline.transition.clear",
        "timeline.marker.add",
        "timeline.marker.update",
        "timeline.marker.remove",
        "timeline.marker.list",
    ];
    for name in expected {
        let entry = commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"));
        assert_eq!(entry["implemented"], true, "{name} must be implemented");
    }
}

#[test]
fn asset_import_capability_lists_all_supported_extensions() {
    let harness = Harness::new("asset-import-ext");
    let data = harness.ok(&sv(&["capabilities"]));
    let commands = data.as_array().expect("capabilities array");
    let import = commands
        .iter()
        .find(|entry| entry["command"] == "asset.import")
        .expect("asset.import capability");
    let source = import["flags"]
        .as_array()
        .expect("asset.import flags")
        .iter()
        .find(|flag| flag["name"] == "source")
        .expect("asset.import source flag");
    let help = source["help"].as_str().expect("asset.import source help");
    let list = help
        .strip_prefix("Source file to copy (")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("unexpected asset.import source help: {help}"));
    let listed: Vec<&str> = list
        .split(", ")
        .map(|item| item.strip_prefix("or ").unwrap_or(item))
        .collect();
    let expected = [
        "png", "gif", "webp", "jpg", "jpeg", "bmp", "dds", "ktx2", "tga", "ico",
        "cur", "xbm", "xpm", "pcx", "pict", "pct", "dpx", "cin", "emf", "wmf", "xwd", "ras", "sun", "sgi", "rgb", "bw", "rgba",
        "tif", "tiff", "exr", "hdr", "pic", "icns", "avif", "heic", "heif",
        "qoi", "jxl", "jp2", "j2k", "j2c", "jph", "pnm", "ppm", "pgm", "pbm", "pam", "psd", "glb", "gltf", "mp4",
        "mkv", "webm", "avi", "mov", "mxf", "apv", "m2v", "mpv", "m1v", "ogv", "ivf", "h264", "hevc", "h265",
        "ts", "flv", "wav", "aiff", "aif", "aifc", "caf", "mp3", "ac3", "ec3", "wv", "flac", "ogg",
        "oga", "opus", "m4a",
    ];
    assert_eq!(listed.as_slice(), expected.as_slice());
}

#[test]
fn project_info_update_validate_save_and_html_states() {
    let harness = Harness::new("project");
    let project = harness.project("Demo");

    let info = harness.ok(&with_project(&["project", "info"], &project));
    assert_eq!(info["name"], "Demo");
    assert_eq!(info["width"], 1920.0);
    assert_eq!(info["height"], 1080.0);
    assert_eq!(info["fps"]["numerator"], 30);
    assert_eq!(info["nodes"], 0);
    assert_eq!(info["assets"], 0);
    assert_eq!(info["timeline"]["exists"], false);
    assert_eq!(info["background_hex"], "#000000");
    assert_eq!(info["scene_hash"].as_str().unwrap().len(), 64);

    let updated = harness.ok(&with_project(
        &[
            "project",
            "update",
            "--name",
            "Renamed",
            "--fps",
            "30000/1001",
            "--width",
            "640",
            "--height",
            "360",
            "--background",
            "#102030",
            "--metadata",
            "{\"author\":\"agent\",\"take\":1}",
        ],
        &project,
    ));
    assert_eq!(updated["name"], "Renamed");
    assert_eq!(updated["fps"]["numerator"], 30000);
    assert_eq!(updated["fps"]["denominator"], 1001);
    assert_eq!(updated["width"], 640.0);
    assert_eq!(updated["height"], 360.0);
    assert_eq!(updated["background_hex"], "#102030");
    assert_eq!(updated["metadata"]["author"], "agent");
    let loaded = ninocut_engine::Project::load(&project).expect("reload project");
    assert_eq!(loaded.name, "Renamed");
    assert_eq!(loaded.scene.width(), 640.0);
    assert!(loaded.scene.metadata().is_some_and(|meta| meta.contains_key("author")));

    let metadata_file = harness.root.join("metadata.json");
    std::fs::write(&metadata_file, "{\"from_file\":true}").unwrap();
    let with_meta_file = harness.ok(&with_project(
        &[
            "project",
            "update",
            "--metadata-file",
            metadata_file.to_str().unwrap(),
        ],
        &project,
    ));
    assert_eq!(with_meta_file["metadata"]["from_file"], true);
    let cleared_meta = harness.ok(&with_project(
        &["project", "update", "--clear-metadata"],
        &project,
    ));
    assert_eq!(cleared_meta["metadata"], Value::Null);
    harness.err(
        &with_project(&["project", "update", "--name", "  "], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["project", "update"], &project),
        "invalid_argument",
    );

    let saved = harness.ok(&with_project(&["project", "save"], &project));
    assert_eq!(saved["saved"], true);
    assert_eq!(saved["nodes"], 0);

    let valid = harness.ok(&with_project(&["project", "validate"], &project));
    assert_eq!(valid["valid"], true);
    assert_eq!(valid["errors"], 0);
    assert_eq!(valid["warnings"], 0);

    let invalid_json = harness.root.join("invalid.json");
    std::fs::write(&invalid_json, "{not json").unwrap();
    let invalid = harness.ok(&with_project(&["project", "validate"], &invalid_json));
    assert_eq!(invalid["valid"], false);
    assert!(invalid["errors"].as_u64().unwrap() >= 1);
    assert_eq!(invalid["diagnostics"][0]["code"], "invalid_json");

    let broken = ninocut_engine::Project::new("Broken", 64.0, 64.0).expect("new project");
    let mut broken = broken;
    broken.assets.insert(
        ninocut_core::AssetId::new("ghost").unwrap(),
        "assets/ghost.png".to_owned(),
    );
    let broken_path = harness.root.join("broken.json");
    broken.save(&broken_path).expect("save broken project");
    let broken_report = harness.ok(&with_project(&["project", "validate"], &broken_path));
    assert_eq!(broken_report["valid"], false);
    let diagnostics = broken_report["diagnostics"].as_array().unwrap();
    assert!(diagnostics.iter().any(|entry| entry["code"] == "missing_asset_file"));
    assert!(diagnostics.iter().any(|entry| entry["code"] == "unused_asset"));

    let mut escaping = ninocut_engine::Project::new("Escaping", 64.0, 64.0).unwrap();
    escaping.assets.insert(
        ninocut_core::AssetId::new("escape").unwrap(),
        "../escape.png".to_owned(),
    );
    let escaping_path = harness.root.join("escaping.json");
    escaping.save(&escaping_path).expect("save escaping project");
    let escaping_report = harness.ok(&with_project(&["project", "validate"], &escaping_path));
    assert_eq!(escaping_report["valid"], false);
    assert!(escaping_report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["code"] == "invalid_asset_path"));

    let missing = harness.root.join("missing-project.json");
    harness.err(
        &with_project(&["project", "info"], &missing),
        "not_found",
    );

    let markup = r#"<style>#card:hover { background: #ff0000; }</style><div id="card" style="width:20px;height:20px;background:#0000ff"></div>"#;
    harness.ok(&with_project(
        &[
            "node",
            "create",
            "--kind",
            "html",
            "--id",
            "hero",
            "--markup",
            markup,
            "--size",
            "120,60",
        ],
        &project,
    ));
    let forced = harness.ok(&with_project(
        &[
            "project",
            "state",
            "--node",
            "hero",
            "--element",
            "card",
            "--state",
            "hover",
        ],
        &project,
    ));
    assert_eq!(forced["node"], "hero");
    assert_eq!(forced["element"], "card");
    assert_eq!(forced["state"], "hover");
    assert_eq!(forced["changed"], true);
    assert_eq!(forced["elements"], 1);
    assert_eq!(forced["states"]["hero"]["card"][0], "hover");
    harness.ok(&with_project(
        &[
            "project", "state", "--node", "hero", "--element", "card", "--state", "focus",
        ],
        &project,
    ));
    let listed = harness.ok(&with_project(
        &["project", "state", "--list", "--node", "hero"],
        &project,
    ));
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["entries"][0]["element"], "card");
    assert_eq!(listed["entries"][0]["states"], serde_json::json!(["hover", "focus"]));
    let filtered = harness.ok(&with_project(
        &[
            "project", "state", "--list", "--node", "hero", "--element", "card", "--state",
            "focus",
        ],
        &project,
    ));
    assert_eq!(filtered["entries"][0]["states"], serde_json::json!(["focus"]));
    harness.ok(&with_project(
        &[
            "project", "state", "--node", "hero", "--element", "card", "--state", "hover",
            "--clear",
        ],
        &project,
    ));
    let after_one_clear = harness.ok(&with_project(
        &["project", "state", "--list"],
        &project,
    ));
    assert_eq!(after_one_clear["entries"][0]["states"], serde_json::json!(["focus"]));
    harness.ok(&with_project(
        &[
            "project", "state", "--node", "hero", "--element", "card", "--clear",
        ],
        &project,
    ));
    let empty = harness.ok(&with_project(&["project", "state", "--list"], &project));
    assert_eq!(empty["count"], 0);
    let raw = std::fs::read_to_string(&project).unwrap();
    assert!(!raw.contains("html_states"));
    harness.err(
        &with_project(
            &[
                "project", "state", "--node", "hero", "--element", "missing", "--state", "focus",
            ],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(&["project", "state", "--list", "--node", "missing"], &project),
        "not_found",
    );
}

#[test]
fn node_delete_and_import_replace_reconcile_html_states() {
    let harness = Harness::new("html-state-reconcile");
    let project = harness.project("HtmlStates");
    let markup = r#"<style>#card:hover { background: #ff0000; }</style><div id="card" style="width:20px;height:20px"></div>"#;
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "hero", "--markup", markup, "--size",
            "120,60",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "hero-child", "--parent", "hero",
            "--markup", markup, "--size", "60,30",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "alive", "--markup", markup, "--size",
            "60,30",
        ],
        &project,
    ));
    for node in ["hero", "hero-child", "alive"] {
        harness.ok(&with_project(
            &[
                "project", "state", "--node", node, "--element", "card", "--state", "hover",
            ],
            &project,
        ));
    }
    harness.ok(&with_project(&["node", "delete", "hero"], &project));
    let loaded = ninocut_engine::Project::load(&project).expect("project valid after delete");
    loaded.validate().expect("validated project after delete");
    assert!(!loaded.html_states.contains_key(&ninocut_core::NodeId::new("hero").unwrap()));
    assert!(!loaded
        .html_states
        .contains_key(&ninocut_core::NodeId::new("hero-child").unwrap()));
    let alive_id = ninocut_core::NodeId::new("alive").unwrap();
    assert!(loaded
        .html_states_for(&alive_id)
        .and_then(|states| states.get("card"))
        .is_some());
    let raw = std::fs::read_to_string(&project).expect("read project");
    assert!(!raw.contains("hero-child"));
    harness.ok(&with_project(&["project", "validate"], &project));

    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "replace-me", "--markup", markup,
            "--size", "60,30",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "project", "state", "--node", "replace-me", "--element", "card", "--state",
            "hover",
        ],
        &project,
    ));
    let import_file = harness.root.join("replace-html-with-rect.json");
    std::fs::write(
        &import_file,
        serde_json::to_string_pretty(&serde_json::json!([
            {
                "id": "replace-me",
                "kind": "rect",
                "name": "Replaced",
                "size": {"x": 10.0, "y": 10.0}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    let imported = harness.ok(&with_project(
        &[
            "node",
            "import",
            import_file.to_str().unwrap(),
            "--replace",
        ],
        &project,
    ));
    assert_eq!(imported["replaced"], serde_json::json!(["replace-me"]));
    let loaded = ninocut_engine::Project::load(&project).expect("project valid after replace");
    loaded.validate().expect("validated project after replace");
    let replace_id = ninocut_core::NodeId::new("replace-me").unwrap();
    assert!(!loaded.html_states.contains_key(&replace_id));
    assert!(loaded
        .html_states_for(&alive_id)
        .and_then(|states| states.get("card"))
        .is_some());
    harness.ok(&with_project(&["project", "validate"], &project));
    assert_eq!(
        loaded.html_states_for(&alive_id).unwrap().len(),
        1,
        "unrelated forced states must be preserved"
    );
}

#[test]
fn node_kinds_hierarchy_properties_and_effects() {
    let harness = Harness::new("nodes");
    let project = harness.project("Nodes");

    harness.ok(&with_project(
        &["node", "create", "--kind", "group", "--id", "root", "--name", "Root"],
        &project,
    ));
    let created = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--parent", "root", "--name",
            "Card", "--position", "10,20,0", "--rotation", "0,0,45", "--scale", "2,3,1",
            "--anchor", "0.5,0.5", "--visible", "true", "--opacity", "0.5", "--blend-mode",
            "multiply", "--fill", "#336699", "--stroke-color", "#ff0000", "--stroke-width",
            "2", "--size", "100,50", "--corner-radius", "4", "--corner-top-left", "8",
        ],
        &project,
    ));
    assert_eq!(created["id"], "card");
    assert_eq!(created["nodes"], 2);
    let card = &created["node"];
    assert_eq!(card["kind"], "rect");
    assert_eq!(card["parent"], "root");
    assert_eq!(card["transform"]["position"]["x"], 10.0);
    assert_eq!(card["transform"]["rotation"]["z"], 45.0);
    assert_eq!(card["transform"]["anchor"]["x"], 0.5);
    assert_eq!(card["visible"], true);
    assert_eq!(card["opacity"], 0.5);
    assert_eq!(card["blend_mode"], "multiply");
    assert_eq!(card["material"]["stroke"]["width"], 2.0);
    assert_eq!(card["size"]["x"], 100.0);
    assert_eq!(card["corner_radii"]["top_left"], 8.0);
    assert_eq!(card["corner_radii"]["bottom_left"], 4.0);

    let updated = harness.ok(&with_project(
        &[
            "node", "update", "card", "--clear-fill", "--clear-stroke", "--visible", "false",
            "--corner-top-right", "6", "--size", "120,60",
        ],
        &project,
    ));
    assert_eq!(updated["node"]["visible"], false);
    assert!(updated["node"]["material"]["fill"].is_null());
    assert!(updated["node"]["material"]["stroke"].is_null());
    assert_eq!(updated["node"]["size"]["x"], 120.0);
    assert_eq!(updated["node"]["corner_radii"]["top_right"], 6.0);

    let ellipse = harness.ok(&with_project(
        &["node", "create", "--kind", "ellipse", "--id", "dot", "--size", "40,20", "--fill", "#ff0000"],
        &project,
    ));
    assert_eq!(ellipse["node"]["radii"]["x"], 20.0);
    assert_eq!(ellipse["node"]["radii"]["y"], 10.0);

    let image = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "img", "--parent", "root", "--asset",
            "logo", "--size", "32,32", "--fit", "contain",
        ],
        &project,
    ));
    assert_eq!(image["node"]["asset"], "logo");
    assert_eq!(image["node"]["fit"], "contain");

    let text = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--font-family", "Grotesk", "--font-size", "24", "--font-weight", "700",
            "--text-color", "#aabbcc", "--line-height", "1.5", "--letter-spacing", "0.5",
            "--text-align", "center", "--max-width", "200", "--box-size", "220,80",
            "--position", "5,6,0",
        ],
        &project,
    ));
    assert_eq!(text["node"]["content"], "Hello");
    assert_eq!(text["node"]["style"]["font_family"], "Grotesk");
    assert_eq!(text["node"]["style"]["align"], "center");
    assert_eq!(text["node"]["style"]["max_width"], 200.0);
    assert_eq!(text["node"]["box_size"], serde_json::json!([220.0, 80.0]));
    let text_updated = harness.ok(&with_project(
        &[
            "node", "update", "title", "--content", "Hi", "--clear-max-width", "--clear-box",
            "--font-size", "30", "--text-color", "#112233",
        ],
        &project,
    ));
    assert_eq!(text_updated["node"]["content"], "Hi");
    assert_eq!(text_updated["node"]["style"]["font_size"], 30.0);
    assert!(text_updated["node"]["style"]["max_width"].is_null());
    assert!(text_updated["node"]["box_size"].is_null());

    let video = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "video", "--id", "vid", "--asset", "clip", "--size",
            "160,90", "--source-in-frame", "15", "--source-out", "1", "--speed", "2",
            "--volume", "0.5", "--looped", "true",
        ],
        &project,
    ));
    assert_eq!(video["node"]["source_in"]["numerator"], 1);
    assert_eq!(video["node"]["source_in"]["denominator"], 2);
    assert_eq!(video["node"]["source_out"]["numerator"], 1);
    assert_eq!(video["node"]["looped"], true);
    let video_updated = harness.ok(&with_project(
        &[
            "node", "update", "vid", "--clear-source-out", "--speed", "1", "--looped", "false",
        ],
        &project,
    ));
    assert!(video_updated["node"]["source_out"].is_null());
    assert_eq!(video_updated["node"]["speed"], 1.0);
    assert_eq!(video_updated["node"]["looped"], false);

    let html_file = harness.root.join("markup.html");
    std::fs::write(&html_file, "<div id='a'>file</div>").unwrap();
    let html = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "html", "--id", "page", "--markup-file",
            html_file.to_str().unwrap(), "--size", "320,180",
        ],
        &project,
    ));
    assert_eq!(html["node"]["markup"], "<div id='a'>file</div>");
    let html_updated = harness.ok(&with_project(
        &[
            "node", "update", "page", "--markup", "<p id='a'>new</p>", "--size", "300,160",
        ],
        &project,
    ));
    assert_eq!(html_updated["node"]["markup"], "<p id='a'>new</p>");
    assert_eq!(html_updated["node"]["size"]["x"], 300.0);

    let mesh = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "mesh3d", "--id", "mesh", "--asset", "model", "--size",
            "100,100",
        ],
        &project,
    ));
    assert_eq!(mesh["node"]["size"]["x"], 100.0);
    let mesh_cleared = harness.ok(&with_project(
        &["node", "update", "mesh", "--clear-size"],
        &project,
    ));
    assert!(mesh_cleared["node"]["size"].is_null());
    harness.ok(&with_project(
        &["node", "update", "mesh", "--size", "50,60"],
        &project,
    ));

    let list = harness.ok(&with_project(&["node", "list"], &project));
    assert_eq!(list["count"], 8);
    assert_eq!(list["nodes"].as_array().unwrap().len(), 8);
    let tree = harness.ok(&with_project(&["node", "tree", "--node", "root"], &project));
    assert_eq!(tree["count"], 3);
    assert_eq!(tree["tree"][0]["id"], "root");
    assert_eq!(tree["tree"][0]["children"].as_array().unwrap().len(), 2);

    let bounds = harness.ok(&with_project(&["node", "bounds", "card"], &project));
    assert_eq!(bounds["effective_visible"], false);
    assert_eq!(bounds["id"], "card");
    assert_eq!(bounds["local_bounds"]["width"], 120.0);
    assert_eq!(bounds["local_bounds"]["height"], 60.0);
    assert!(!bounds["world_bounds"].is_null());
    assert!(bounds["visible_world_bounds"].is_null());
    let show = harness.ok(&with_project(&["node", "show", "card"], &project));
    assert_eq!(show["node"]["id"], "card");
    assert_eq!(show["effective_visible"], false);
    assert_eq!(show["bounds"]["local_bounds"]["width"], 120.0);

    let duplicated = harness.ok(&with_project(
        &["node", "duplicate", "root", "--new-id", "root2"],
        &project,
    ));
    assert_eq!(duplicated["count"], 3);
    assert_eq!(duplicated["id"], "root2");
    harness.err(
        &with_project(&["node", "duplicate", "root", "--new-id", "root"], &project),
        "invalid_state",
    );
    harness.err(
        &with_project(
            &["node", "duplicate", "missing", "--new-id", "other"],
            &project,
        ),
        "not_found",
    );

    let reparented = harness.ok(&with_project(
        &["node", "reparent", "card", "--to-root", "--index", "0"],
        &project,
    ));
    assert!(reparented["parent"].is_null());
    let _reordered = harness.ok(&with_project(
        &["node", "reorder", "card", "--index", "2"],
        &project,
    ));
    let tree_after = harness.ok(&with_project(&["node", "tree"], &project));
    let roots = tree_after["tree"].as_array().unwrap();
    let card_position = roots
        .iter()
        .position(|entry| entry["id"] == "card")
        .expect("card is a root");
    assert_eq!(card_position, 2);

    harness.ok(&with_project(
        &["node", "reparent", "card", "--parent", "root2"],
        &project,
    ));
    harness.err(
        &with_project(&["node", "reparent", "root2", "--parent", "card"], &project),
        "invalid_state",
    );
    let deleted = harness.ok(&with_project(&["node", "delete", "root2"], &project));
    assert_eq!(deleted["count"], 4);
    assert_eq!(
        deleted["removed"],
        serde_json::json!(["root2", "root2:card", "root2:img", "card"])
    );

    harness.err(
        &with_project(&["node", "update", "title"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "show", "missing"], &project),
        "not_found",
    );
    harness.err(
        &with_project(&["node", "create", "--kind", "group", "--id", "root"], &project),
        "invalid_state",
    );
    harness.err(
        &with_project(&["node", "create", "--kind", "rect", "--id", "bad"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "create", "--kind", "text", "--id", "bad"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "update", "title", "--size", "10,10"], &project),
        "invalid_argument",
    );

    let effect_one = harness.ok(&with_project(
        &["node", "effect", "add", "img", "--type", "blur", "--radius", "3"],
        &project,
    ));
    assert_eq!(effect_one["index"], 0);
    assert_eq!(effect_one["effect"]["type"], "blur");
    assert_eq!(effect_one["effect"]["source"], "html_parse");
    let effect_two = harness.ok(&with_project(
        &[
            "node", "effect", "add", "img", "--type", "shadow", "--color", "#000000",
            "--offset", "2,3", "--blur", "4",
        ],
        &project,
    ));
    assert_eq!(effect_two["index"], 1);
    let listed_effects = harness.ok(&with_project(
        &["node", "effect", "list", "img"],
        &project,
    ));
    assert_eq!(listed_effects["count"], 2);
    assert_eq!(listed_effects["effects"][0]["source"], "html_parse");
    assert_eq!(listed_effects["effects"][1]["source"], "html_parse");
    let updated_effect = harness.ok(&with_project(
        &["node", "effect", "update", "img", "--index", "0", "--radius", "5"],
        &project,
    ));
    assert_eq!(updated_effect["effect"]["radius"], 5.0);
    harness.ok(&with_project(
        &[
            "node", "effect", "update", "img", "--index", "1", "--offset", "4,5",
        ],
        &project,
    ));
    let removed = harness.ok(&with_project(
        &["node", "effect", "remove", "img", "--index", "1"],
        &project,
    ));
    assert_eq!(removed["removed"]["type"], "shadow");
    assert_eq!(removed["effects"], 1);
    harness.err(
        &with_project(
            &["node", "effect", "add", "img", "--type", "blur", "--radius", "-1"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "effect", "add", "img", "--type", "blur"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["node", "effect", "remove", "img", "--index", "5"],
            &project,
        ),
        "not_found",
    );

    let legacy = harness.ok(&with_project(
        &[
            "project", "add-node", "rect", "--id", "legacy", "--size", "8,8", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    assert_eq!(legacy["node"], "legacy");
    assert_eq!(legacy["kind"], "legacy");
    assert!(legacy["project"].as_str().unwrap().ends_with("project.json"));
    let loaded = ninocut_engine::Project::load(&project).expect("reload nodes project");
    assert!(loaded.scene.node(&ninocut_core::NodeId::new("legacy").unwrap()).is_some());
}

#[test]
fn asset_import_list_info_relink_remove() {
    let harness = Harness::new("assets");
    let project = harness.project("Assets");
    let assets_dir = project.parent().unwrap().join("assets");
    let source_one = harness.root.join("source-one").join("logo.png");
    let source_two = harness.root.join("source-two").join("logo.png");
    write_png(&source_one, 10, 20, 30);
    write_png(&source_two, 200, 100, 50);

    let imported = harness.ok(&with_project(
        &[
            "asset", "import", source_one.to_str().unwrap(), "--id", "logo",
        ],
        &project,
    ));
    assert_eq!(imported["id"], "logo");
    assert_eq!(imported["path"], "assets/logo.png");
    assert_eq!(imported["kind"], "image");
    assert_eq!(imported["copied"], true);
    assert_eq!(imported["reused"], false);
    assert_eq!(imported["overwritten"], false);
    assert_eq!(imported["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        std::fs::read(&source_one).unwrap(),
        std::fs::read(assets_dir.join("logo.png")).unwrap()
    );
    let reused = harness.ok(&with_project(
        &[
            "asset", "import", source_one.to_str().unwrap(), "--id", "logo",
        ],
        &project,
    ));
    assert_eq!(reused["reused"], true);
    assert_eq!(reused["copied"], false);

    harness.err(
        &with_project(
            &[
                "asset", "import", source_two.to_str().unwrap(), "--id", "logo2",
            ],
            &project,
        ),
        "invalid_state",
    );
    let alt = harness.ok(&with_project(
        &[
            "asset", "import", source_two.to_str().unwrap(), "--id", "logo2", "--filename",
            "alt.png",
        ],
        &project,
    ));
    assert_eq!(alt["path"], "assets/alt.png");
    let overwritten = harness.ok(&with_project(
        &[
            "asset", "import", source_two.to_str().unwrap(), "--id", "logo", "--overwrite",
        ],
        &project,
    ));
    assert_eq!(overwritten["overwritten"], true);
    assert_eq!(
        std::fs::read(&source_two).unwrap(),
        std::fs::read(assets_dir.join("logo.png")).unwrap()
    );

    harness.err(
        &with_project(
            &[
                "asset", "import", source_one.to_str().unwrap(), "--id", "logo", "--filename",
                "other.png",
            ],
            &project,
        ),
        "invalid_state",
    );
    assert!(!assets_dir.join("other.png").exists());
    harness.err(
        &with_project(
            &[
                "asset", "import", source_two.to_str().unwrap(), "--id", "evil", "--filename",
                "../evil.png",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "asset", "import", source_two.to_str().unwrap(), "--id", "evil", "--filename",
                "sub/evil.png",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let text_file = harness.root.join("note.txt");
    std::fs::write(&text_file, "not an asset").unwrap();
    harness.err(
        &with_project(
            &["asset", "import", text_file.to_str().unwrap(), "--id", "note"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "asset", "import", harness.root.join("missing.png").to_str().unwrap(), "--id",
                "missing",
            ],
            &project,
        ),
        "not_found",
    );

    let clip_file = harness.root.join("clip.mp4");
    std::fs::write(&clip_file, b"not really video bytes").unwrap();
    let clip_asset = harness.ok(&with_project(
        &["asset", "import", clip_file.to_str().unwrap(), "--id", "clip"],
        &project,
    ));
    assert_eq!(clip_asset["kind"], "video_mp4");

    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "img", "--asset", "logo", "--size",
            "16,16",
        ],
        &project,
    ));
    let listed = harness.ok(&with_project(&["asset", "list"], &project));
    assert_eq!(listed["count"], 3);
    let logo_entry = listed["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "logo")
        .expect("logo asset");
    assert_eq!(logo_entry["references"].as_array().unwrap().len(), 1);
    let info = harness.ok(&with_project(&["asset", "info", "logo"], &project));
    assert_eq!(info["path"], "assets/logo.png");
    assert_eq!(info["exists"], true);
    assert_eq!(info["kind"], "image");
    assert_eq!(info["references"][0]["kind"], "node");
    assert_eq!(info["references"][0]["node"], "img");
    harness.err(
        &with_project(&["asset", "info", "missing"], &project),
        "not_found",
    );

    let relinked = harness.ok(&with_project(
        &["asset", "relink", "logo", "--path", "assets/alt.png"],
        &project,
    ));
    assert_eq!(relinked["path"], "assets/alt.png");
    assert_eq!(relinked["previous_path"], "assets/logo.png");
    harness.err(
        &with_project(
            &["asset", "relink", "logo", "--path", "../outside.png"],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &["asset", "relink", "logo", "--path", "assets/missing.png"],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(
            &["asset", "relink", "missing", "--path", "assets/alt.png"],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(&["asset", "remove", "logo", "--delete-file"], &project),
        "invalid_state",
    );
    harness.ok(&with_project(
        &["node", "delete", "img"],
        &project,
    ));
    let removed = harness.ok(&with_project(
        &["asset", "remove", "logo", "--delete-file", "--force"],
        &project,
    ));
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["deleted_file"], false);
    assert!(removed["delete_skipped"].is_string());
    assert!(assets_dir.join("alt.png").exists());
    assert!(assets_dir.join("logo.png").exists());
    let removed_shared = harness.ok(&with_project(
        &["asset", "remove", "logo2", "--delete-file", "--force"],
        &project,
    ));
    assert_eq!(removed_shared["deleted_file"], true);
    assert!(!assets_dir.join("alt.png").exists());
    assert!(assets_dir.join("logo.png").exists());
    harness.err(
        &with_project(&["asset", "info", "logo"], &project),
        "not_found",
    );

    let loaded = ninocut_engine::Project::load(&project).expect("reload assets project");
    assert!(!loaded.assets.contains_key(&ninocut_core::AssetId::new("logo").unwrap()));
    assert!(loaded.assets.contains_key(&ninocut_core::AssetId::new("clip").unwrap()));
}

#[test]
fn asset_list_dedups_shared_files_and_maps_references_once() {
    let harness = Harness::new("asset-refs");
    let project = harness.project("AssetRefs");
    let source = harness.root.join("source.png");
    write_png(&source, 10, 20, 30);

    harness.ok(&with_project(
        &[
            "asset", "import", source.to_str().unwrap(), "--id", "logo",
        ],
        &project,
    ));
    let duplicate = harness.ok(&with_project(
        &[
            "asset", "import", source.to_str().unwrap(), "--id", "dup",
        ],
        &project,
    ));
    assert_eq!(duplicate["path"], "assets/source.png");
    assert_eq!(duplicate["reused"], true);

    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "img", "--asset", "logo", "--size",
            "16,16",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "image", "--id", "dup_img", "--asset", "dup", "--size",
            "16,16",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "create", "--duration-frames", "60"],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "video.main", "--kind", "video"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "intro", "--kind", "image",
            "--asset", "logo", "--start", "0", "--duration", "1",
        ],
        &project,
    ));

    let listed = harness.ok(&with_project(&["asset", "list"], &project));
    assert_eq!(listed["count"], 2);
    let assets = listed["assets"].as_array().expect("assets array");
    assert_eq!(assets[0]["id"], "dup");
    assert_eq!(assets[1]["id"], "logo");
    let dup_hash = assets[0]["sha256"].as_str().expect("dup sha256");
    let logo_hash = assets[1]["sha256"].as_str().expect("logo sha256");
    assert_eq!(dup_hash.len(), 64);
    assert_eq!(dup_hash, logo_hash);

    let dup_references = assets[0]["references"].as_array().expect("dup references");
    assert_eq!(dup_references.len(), 1);
    assert_eq!(dup_references[0]["kind"], "node");
    assert_eq!(dup_references[0]["node"], "dup_img");

    let logo_references = assets[1]["references"].as_array().expect("logo references");
    assert_eq!(logo_references.len(), 2);
    assert_eq!(logo_references[0]["kind"], "node");
    assert_eq!(logo_references[0]["node"], "img");
    assert_eq!(logo_references[1]["kind"], "timeline_clip");
    assert_eq!(logo_references[1]["track"], "video.main");
    assert_eq!(logo_references[1]["clip"], "intro");

    let info = harness.ok(&with_project(&["asset", "info", "logo"], &project));
    assert_eq!(info["references"], assets[1]["references"]);
}

#[test]
fn animation_clip_channel_keyframe_flow() {
    let harness = Harness::new("animation");
    let project = harness.project("Animation");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "10,10", "--fill",
            "#ffffff",
        ],
        &project,
    ));

    let clip = harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "intro", "--name", "Intro",
            "--duration-frames", "30",
        ],
        &project,
    ));
    assert_eq!(clip["id"], "intro");
    assert_eq!(clip["clip"]["duration"]["numerator"], 1);
    assert_eq!(clip["clip"]["duration"]["denominator"], 1);
    assert_eq!(clip["clips"], 1);
    harness.err(
        &with_project(
            &["animation", "clip", "add", "box", "--id", "intro", "--duration", "1"],
            &project,
        ),
        "invalid_state",
    );

    let channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "intro", "--path", "opacity", "--frame", "0",
            "--value", "0.5", "--easing", "cubic-bezier:0.42,0,0.58,1",
        ],
        &project,
    ));
    assert_eq!(channel["path"], "opacity");
    assert_eq!(channel["channel"]["path_text"], "opacity");
    assert_eq!(channel["channel"]["keyframes"][0]["value"]["value"], 0.5);
    assert_eq!(channel["channels"], 1);
    harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "intro", "--path", "opacity", "--frame",
                "0", "--value", "1",
            ],
            &project,
        ),
        "invalid_state",
    );

    let keyframe = harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "intro", "--path", "opacity", "--frame",
            "15", "--value", "1", "--easing", "step",
        ],
        &project,
    ));
    assert_eq!(keyframe["keyframe"]["time"]["numerator"], 1);
    assert_eq!(keyframe["keyframe"]["time"]["denominator"], 2);
    assert_eq!(keyframe["keyframes"], 2);
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "add", "box", "intro", "--path", "opacity",
                "--time", "1/2", "--value", "0",
            ],
            &project,
        ),
        "invalid_state",
    );
    let updated = harness.ok(&with_project(
        &[
            "animation", "keyframe", "update", "box", "intro", "--path", "opacity", "--frame",
            "15", "--new-time", "20/30", "--value", "0", "--easing", "linear",
        ],
        &project,
    ));
    assert_eq!(updated["previous_time"]["numerator"], 1);
    assert_eq!(updated["keyframe"]["time"]["numerator"], 2);
    assert_eq!(updated["keyframe"]["time"]["denominator"], 3);
    assert_eq!(updated["keyframe"]["value"]["value"], 0.0);
    assert_eq!(updated["keyframe"]["easing"]["type"], "linear");
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "add", "box", "intro", "--path", "opacity", "--frame",
                "60", "--value", "0",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "update", "box", "intro", "--path", "opacity",
                "--frame", "0",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "remove", "box", "intro", "--path", "opacity", "--frame",
            "0",
        ],
        &project,
    ));
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "remove", "box", "intro", "--path", "opacity",
                "--frame", "20",
            ],
            &project,
        ),
        "invalid_state",
    );

    let channels: &[(&str, &str)] = &[
        ("transform.position", "0,0,0"),
        ("transform.rotation", "0,0,0"),
        ("transform.scale", "1,1,1"),
        ("visible", "true"),
        ("fill_color", "#ff0000"),
        ("transform", "{\"position\":{\"x\":1,\"y\":2,\"z\":3}}"),
        ("generic.scalar:glow", "2"),
        ("generic.color:rim", "#00ff00"),
        ("generic.transform:rig", "{}"),
    ];
    for (path, value) in channels {
        let added = harness.ok(&with_project(
            &[
                "animation", "channel", "add", "box", "intro", "--path", path, "--frame", "0",
                "--value", value,
            ],
            &project,
        ));
        assert_eq!(added["path"], *path);
    }
    let position_keyframe = harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "intro", "--path", "transform.position",
            "--time", "1/2", "--value", "10,20,30",
        ],
        &project,
    ));
    assert_eq!(position_keyframe["keyframes"], 2);
    let channel_list = harness.ok(&with_project(
        &["animation", "channel", "list", "box", "intro"],
        &project,
    ));
    assert_eq!(channel_list["channels"].as_array().unwrap().len(), 10);
    let keyframe_list = harness.ok(&with_project(
        &[
            "animation", "keyframe", "list", "box", "intro", "--path", "transform.position",
        ],
        &project,
    ));
    assert_eq!(keyframe_list["count"], 2);
    assert_eq!(keyframe_list["channels"].as_array().unwrap().len(), 1);
    let all_keyframes = harness.ok(&with_project(
        &["animation", "keyframe", "list", "box", "intro"],
        &project,
    ));
    assert_eq!(all_keyframes["count"], 11);

    harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "intro", "--path", "bogus", "--frame",
                "0", "--value", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "intro", "--path", "unknown", "--frame",
                "0", "--value", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "animation", "keyframe", "add", "box", "intro", "--path", "transform.position",
                "--frame", "0", "--value", "1,2",
            ],
            &project,
        ),
        "invalid_state",
    );

    let clip_list = harness.ok(&with_project(
        &["animation", "clip", "list", "--node", "box"],
        &project,
    ));
    assert_eq!(clip_list["count"], 1);
    assert_eq!(clip_list["clips"][0]["node"], "box");
    assert_eq!(clip_list["node"], "box");
    let positional_list = harness.ok(&with_project(
        &["animation", "clip", "list", "box"],
        &project,
    ));
    assert_eq!(positional_list["count"], 1);
    assert_eq!(positional_list["node"], "box");
    assert_eq!(positional_list["clips"][0]["clip"]["id"], "intro");
    harness.err(
        &with_project(&["animation", "clip", "list", "missing"], &project),
        "not_found",
    );
    harness.err(
        &with_project(
            &["animation", "clip", "list", "box", "--node", "box"],
            &project,
        ),
        "invalid_argument",
    );
    let clip_show = harness.ok(&with_project(
        &["animation", "clip", "show", "box", "intro"],
        &project,
    ));
    assert_eq!(clip_show["clip"]["id"], "intro");
    harness.ok(&with_project(
        &["animation", "channel", "remove", "box", "intro", "--path", "opacity"],
        &project,
    ));
    harness.err(
        &with_project(
            &["animation", "channel", "remove", "box", "intro", "--path", "opacity"],
            &project,
        ),
        "not_found",
    );
    harness.ok(&with_project(
        &["animation", "clip", "remove", "box", "intro"],
        &project,
    ));
    let empty = harness.ok(&with_project(&["animation", "clip", "list"], &project));
    assert_eq!(empty["count"], 0);
    harness.err(
        &with_project(&["animation", "clip", "show", "box", "intro"], &project),
        "not_found",
    );
    harness.err(
        &with_project(&["animation", "clip", "list", "--node", "missing"], &project),
        "not_found",
    );
}

#[test]
fn timeline_info_tracks_clips_transitions_and_markers() {
    let harness = Harness::new("timeline");
    let project = harness.project("Timeline");

    let absent = harness.ok(&with_project(&["timeline", "info"], &project));
    assert_eq!(absent["exists"], false);
    assert!(absent["timeline"].is_null());
    harness.err(
        &with_project(&["timeline", "track", "list"], &project),
        "invalid_state",
    );

    let created = harness.ok(&with_project(
        &["timeline", "create", "--duration-frames", "300"],
        &project,
    ));
    assert_eq!(created["created"], true);
    assert_eq!(created["timeline"]["duration"]["numerator"], 10);
    assert_eq!(created["timeline"]["duration"]["denominator"], 1);
    assert_eq!(created["summary"]["duration_frames"], 300);
    harness.err(
        &with_project(&["timeline", "create", "--duration", "1"], &project),
        "invalid_state",
    );
    let resized = harness.ok(&with_project(
        &["timeline", "set-duration", "--duration", "20"],
        &project,
    ));
    assert_eq!(resized["created"], false);
    assert_eq!(resized["timeline"]["duration"]["numerator"], 20);
    let set_in_out = harness.ok(&with_project(
        &["timeline", "set-in-out", "--in", "1", "--out-frame", "150"],
        &project,
    ));
    assert_eq!(set_in_out["timeline"]["in_point"]["numerator"], 1);
    assert_eq!(set_in_out["timeline"]["out_point"]["numerator"], 5);
    let cleared = harness.ok(&with_project(
        &["timeline", "set-in-out", "--clear-in"],
        &project,
    ));
    assert!(cleared["timeline"]["in_point"].is_null());
    assert_eq!(cleared["timeline"]["out_point"]["numerator"], 5);
    harness.err(
        &with_project(
            &["timeline", "set-in-out", "--in", "6", "--out", "2"],
            &project,
        ),
        "invalid_argument",
    );

    harness.ok(&with_project(
        &[
            "timeline", "track", "add", "--id", "video.main", "--kind", "video", "--name",
            "Main",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "audio.main", "--kind", "audio"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "track", "add", "--id", "video.extra", "--kind", "video",
        ],
        &project,
    ));
    harness.err(
        &with_project(
            &["timeline", "track", "add", "--id", "video.main", "--kind", "video"],
            &project,
        ),
        "invalid_state",
    );
    let track_updated = harness.ok(&with_project(
        &[
            "timeline", "track", "update", "audio.main", "--name", "Music", "--muted", "true",
            "--locked", "true",
        ],
        &project,
    ));
    assert_eq!(track_updated["track"]["name"], "Music");
    assert_eq!(track_updated["track"]["muted"], true);
    assert_eq!(track_updated["track"]["locked"], true);
    let tracks = harness.ok(&with_project(&["timeline", "track", "list"], &project));
    assert_eq!(tracks["count"], 3);

    let intro = harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "intro", "--name", "Intro",
            "--kind", "image", "--asset", "still", "--start", "0", "--duration", "2",
            "--source-in", "0", "--source-out", "2", "--speed", "1", "--gain", "1",
            "--transition-in-kind", "fade", "--transition-in-duration", "1/2",
            "--transition-out-kind", "wipe", "--transition-out-duration-frames", "30",
        ],
        &project,
    ));
    assert_eq!(intro["clip"]["source_out"]["numerator"], 2);
    assert_eq!(intro["clip"]["transition_in"]["kind"], "fade");
    assert_eq!(intro["clip"]["transition_in"]["duration"]["numerator"], 1);
    assert_eq!(intro["clip"]["transition_in"]["duration"]["denominator"], 2);
    assert_eq!(intro["clip"]["transition_out"]["kind"], "wipe");
    assert_eq!(intro["summary"]["clips"], 1);
    let second = harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "video.main", "--id", "second", "--kind", "video",
            "--asset", "clip", "--start", "2", "--duration", "3",
        ],
        &project,
    ));
    assert_eq!(second["clip"]["id"], "second");
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "add", "video.main", "--id", "overlap", "--kind", "video",
                "--asset", "clip", "--start", "1", "--duration", "2",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "add", "video.main", "--id", "wrongkind", "--kind",
                "audio", "--asset", "song", "--start", "5", "--duration", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "add", "video.main", "--id", "noasset", "--kind", "video",
                "--start", "5", "--duration", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "add", "missing.track", "--id", "x", "--kind", "video",
                "--asset", "clip", "--duration", "1",
            ],
            &project,
        ),
        "not_found",
    );
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "audio.main", "--id", "music", "--kind", "audio",
            "--asset", "song", "--start", "0", "--duration", "5",
        ],
        &project,
    ));

    let clip_updated = harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "intro", "--name", "Opening", "--speed", "2",
            "--gain", "0.8", "--source-in-frame", "15", "--clear-source-out",
            "--transition-in-duration-frames", "15", "--clear-transition-out",
        ],
        &project,
    ));
    assert_eq!(clip_updated["clip"]["name"], "Opening");
    assert_eq!(clip_updated["clip"]["speed"], 2.0);
    assert!((clip_updated["clip"]["gain"].as_f64().unwrap() - 0.8).abs() < 0.001);
    assert_eq!(clip_updated["clip"]["source_in"]["numerator"], 1);
    assert_eq!(clip_updated["clip"]["source_in"]["denominator"], 2);
    assert!(clip_updated["clip"]["source_out"].is_null());
    assert_eq!(clip_updated["clip"]["transition_in"]["duration"]["numerator"], 1);
    assert_eq!(clip_updated["clip"]["transition_in"]["duration"]["denominator"], 2);
    assert!(clip_updated["clip"].get("transition_out").is_none());
    harness.err(
        &with_project(
            &[
                "timeline", "clip", "update", "music", "--track", "video.main",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let moved = harness.ok(&with_project(
        &[
            "timeline", "clip", "update", "second", "--track", "video.extra", "--name",
            "Second",
        ],
        &project,
    ));
    assert_eq!(moved["track"], "video.extra");
    assert_eq!(moved["clip"]["name"], "Second");
    harness.ok(&with_project(
        &["timeline", "clip", "update", "intro", "--clear-transition-in"],
        &project,
    ));
    harness.err(
        &with_project(&["timeline", "clip", "update", "missing", "--name", "x"], &project),
        "not_found",
    );
    harness.err(
        &with_project(&["timeline", "clip", "update", "intro"], &project),
        "invalid_argument",
    );

    let transition = harness.ok(&with_project(
        &[
            "timeline", "transition", "set", "second", "--edge", "out", "--kind",
            "cross_dissolve", "--duration", "1",
        ],
        &project,
    ));
    assert_eq!(transition["edge"], "out");
    assert_eq!(transition["clip"]["transition_out"]["kind"], "cross_dissolve");
    let transition_cleared = harness.ok(&with_project(
        &["timeline", "transition", "clear", "second", "--edge", "out"],
        &project,
    ));
    assert_eq!(transition_cleared["edge"], "out");
    assert!(transition_cleared["clip"].get("transition_out").is_none());
    harness.err(
        &with_project(
            &[
                "timeline", "transition", "set", "second", "--edge", "middle", "--kind",
                "fade", "--duration", "1",
            ],
            &project,
        ),
        "invalid_argument",
    );

    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "text.main", "--kind", "text"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "text.main", "--id", "caption", "--kind", "text",
            "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &["timeline", "track", "add", "--id", "group.main", "--kind", "group"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "timeline", "clip", "add", "group.main", "--id", "grp", "--kind", "group",
            "--start", "0", "--duration", "1",
        ],
        &project,
    ));
    let clips = harness.ok(&with_project(&["timeline", "clip", "list"], &project));
    assert_eq!(clips["count"], 5);
    let filtered = harness.ok(&with_project(
        &["timeline", "clip", "list", "--track", "video.extra"],
        &project,
    ));
    assert_eq!(filtered["count"], 1);
    assert_eq!(filtered["clips"][0]["clip"]["id"], "second");

    let marker = harness.ok(&with_project(
        &["timeline", "marker", "add", "--frame", "30", "--name", "hook"],
        &project,
    ));
    assert_eq!(marker["marker"]["time"]["numerator"], 1);
    assert_eq!(marker["markers"], 1);
    harness.ok(&with_project(
        &["timeline", "marker", "add", "--time", "2", "--name", "beat"],
        &project,
    ));
    let markers = harness.ok(&with_project(&["timeline", "marker", "list"], &project));
    assert_eq!(markers["count"], 2);
    let marker_updated = harness.ok(&with_project(
        &[
            "timeline", "marker", "update", "--time", "1", "--new-frame", "45", "--name",
            "hook2",
        ],
        &project,
    ));
    assert_eq!(marker_updated["marker"]["name"], "hook2");
    assert_eq!(marker_updated["marker"]["time"]["numerator"], 3);
    assert_eq!(marker_updated["marker"]["time"]["denominator"], 2);
    harness.ok(&with_project(
        &["timeline", "marker", "remove", "--time", "2"],
        &project,
    ));
    harness.err(
        &with_project(
            &["timeline", "marker", "remove", "--time", "2"],
            &project,
        ),
        "not_found",
    );
    harness.err(
        &with_project(
            &["timeline", "marker", "add", "--time", "25"],
            &project,
        ),
        "invalid_argument",
    );
    let markers_after = harness.ok(&with_project(&["timeline", "marker", "list"], &project));
    assert_eq!(markers_after["count"], 1);

    harness.ok(&with_project(&["timeline", "clip", "remove", "music"], &project));
    harness.err(
        &with_project(&["timeline", "clip", "remove", "music"], &project),
        "not_found",
    );
    harness.ok(&with_project(
        &["timeline", "track", "remove", "audio.main"],
        &project,
    ));
    harness.err(
        &with_project(
            &["timeline", "track", "remove", "audio.main"],
            &project,
        ),
        "not_found",
    );
    let final_info = harness.ok(&with_project(&["timeline", "info"], &project));
    assert_eq!(final_info["exists"], true);
    assert_eq!(final_info["summary"]["tracks"], 4);
    assert_eq!(final_info["summary"]["clips"], 4);
    assert_eq!(final_info["summary"]["markers"], 1);
    let loaded = ninocut_engine::Project::load(&project).expect("reload timeline project");
    loaded.validate().expect("valid reloaded timeline project");
    let timeline = loaded.timeline.expect("timeline persisted");
    assert_eq!(timeline.tracks.len(), 4);
    assert_eq!(timeline.markers.len(), 1);
}

#[test]
fn session_containment_roundtrip_and_determinism() {
    let harness = Harness::new("session");
    let project = harness.project("Session Demo");
    let canonical_project = std::fs::canonicalize(&project).expect("canonical project path");
    let canonical_folder = std::fs::canonicalize(&harness.root).expect("canonical session folder");
    assert!(canonical_project.starts_with(&canonical_folder));
    assert_eq!(harness.session.id, harness.session.id.trim());

    let source = harness.root.join("logo.png");
    write_png(&source, 30, 60, 90);
    let imported = harness.ok(&sv(&[
        "asset",
        "import",
        source.to_str().unwrap(),
        "--id",
        "logo",
    ]));
    assert_eq!(imported["session"], harness.session.id);
    assert_eq!(imported["path"], "assets/logo.png");

    let html_file = harness.root.join("card.html");
    std::fs::write(&html_file, "<div id='card'>ok</div>").unwrap();
    let node = harness.ok(&sv(&[
        "node",
        "create",
        "--kind",
        "html",
        "--id",
        "hero",
        "--markup-file",
        html_file.to_str().unwrap(),
        "--size",
        "100,50",
    ]));
    assert_eq!(node["session"], harness.session.id);

    let outside = common::unique_root("editor-outside");
    let outside_html = outside.join("escape.html");
    std::fs::write(&outside_html, "<div id='x'>escape</div>").unwrap();
    let outside_png = outside.join("outside.png");
    write_png(&outside_png, 9, 8, 7);
    harness.err(
        &sv(&[
            "asset",
            "import",
            outside_png.to_str().unwrap(),
            "--id",
            "outside",
        ]),
        "invalid_state",
    );
    harness.err(
        &sv(&[
            "node",
            "create",
            "--kind",
            "html",
            "--id",
            "escape",
            "--markup-file",
            outside_html.to_str().unwrap(),
            "--size",
            "10,10",
        ]),
        "invalid_state",
    );
    harness.err(
        &sv(&[
            "asset",
            "import",
            source.to_str().unwrap(),
            "--id",
            "evil",
            "--filename",
            "../evil.png",
        ]),
        "invalid_argument",
    );

    let outside_project = outside.join("project.json");
    ninocut_engine::Project::new("Outside", 64.0, 64.0)
        .expect("outside project")
        .save(&outside_project)
        .expect("save outside");
    harness.err(
        &sv(&["node", "list", "--project", outside_project.to_str().unwrap()]),
        "invalid_state",
    );

    let outside_meta = outside.join("meta.json");
    std::fs::write(&outside_meta, "{\"x\":1}").unwrap();
    harness.err(
        &sv(&[
            "project",
            "update",
            "--metadata-file",
            outside_meta.to_str().unwrap(),
        ]),
        "invalid_state",
    );

    let timeline_info = harness.ok(&sv(&["timeline", "info"]));
    assert_eq!(timeline_info["session"], harness.session.id);
    assert_eq!(timeline_info["exists"], false);

    let validation = harness.ok(&sv(&["project", "validate"]));
    assert_eq!(validation["valid"], true);
    assert_eq!(validation["errors"], 0);

    let loaded = ninocut_engine::Project::load(&project).expect("reload session project");
    assert_eq!(loaded.assets.len(), 1);
    assert!(loaded
        .scene
        .node(&ninocut_core::NodeId::new("hero").unwrap())
        .is_some());
    loaded.validate().expect("session project validates");

    let first_info = harness.raw(&sv(&["project", "info"]));
    let second_info = harness.raw(&sv(&["project", "info"]));
    assert!(first_info.status.success());
    assert_eq!(
        first_info.stdout, second_info.stdout,
        "project info must be deterministic"
    );
    let first_list = harness.raw(&sv(&["node", "list"]));
    let second_list = harness.raw(&sv(&["node", "list"]));
    assert!(first_list.status.success());
    assert_eq!(
        first_list.stdout, second_list.stdout,
        "node list must be deterministic"
    );

    let no_session = harness.raw_without_session(&sv(&["project", "info"]));
    assert!(!no_session.status.success());
    let no_session_value: Value = serde_json::from_slice(&no_session.stdout).expect("json");
    assert_eq!(no_session_value["error"]["code"], "invalid_state");
    let no_session_validate = harness.raw_without_session(&sv(&[
        "project",
        "validate",
        "--project",
        project.to_str().unwrap(),
    ]));
    assert!(!no_session_validate.status.success());
    let no_session_value: Value =
        serde_json::from_slice(&no_session_validate.stdout).expect("json");
    assert_eq!(no_session_value["error"]["code"], "invalid_state");
    let _ = std::fs::remove_dir_all(outside);
}

#[test]
fn every_editor_command_requires_an_active_session() {
    let harness = Harness::new("strict");
    let project = harness.project("Strict");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "card", "--size", "10,10", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    let source = harness.root.join("source.png");
    write_png(&source, 1, 2, 3);
    let source = source.to_string_lossy().into_owned();
    let project_arg = project.to_string_lossy().into_owned();
    let cases: Vec<Vec<String>> = vec![
        with_project(&["project", "info"], &project),
        with_project(&["project", "update", "--name", "Strict 2"], &project),
        with_project(&["project", "validate"], &project),
        with_project(&["project", "save"], &project),
        with_project(&["project", "state", "--list"], &project),
        with_project(&["node", "create", "--kind", "group", "--id", "next"], &project),
        with_project(&["node", "list"], &project),
        with_project(&["node", "show", "card"], &project),
        with_project(&["node", "bounds", "card"], &project),
        with_project(&["node", "tree"], &project),
        with_project(&["node", "update", "card", "--name", "Updated"], &project),
        with_project(&["node", "delete", "card"], &project),
        with_project(&["node", "duplicate", "card", "--new-id", "copy"], &project),
        with_project(&["node", "reparent", "card", "--to-root"], &project),
        with_project(&["node", "reorder", "card", "--index", "0"], &project),
        with_project(
            &["node", "effect", "add", "card", "--type", "blur", "--radius", "1"],
            &project,
        ),
        with_project(
            &["node", "effect", "update", "card", "--index", "0", "--radius", "2"],
            &project,
        ),
        with_project(&["node", "effect", "remove", "card", "--index", "0"], &project),
        with_project(&["node", "effect", "list", "card"], &project),
        with_project(
            &[
                "node", "mask", "add", "card", "--id", "m", "--shape", "rect", "--width",
                "10", "--height", "10",
            ],
            &project,
        ),
        with_project(&["node", "mask", "update", "card", "--id", "m", "--name", "M"], &project),
        with_project(&["node", "mask", "remove", "card", "--id", "m"], &project),
        with_project(&["node", "mask", "list", "card"], &project),
        with_project(&["asset", "list"], &project),
        with_project(&["asset", "info", "missing"], &project),
        with_project(&["asset", "import", &source, "--id", "logo"], &project),
        with_project(
            &["asset", "relink", "missing", "--path", "assets/source.png"],
            &project,
        ),
        with_project(&["asset", "remove", "missing"], &project),
        with_project(
            &[
                "animation", "clip", "add", "card", "--id", "clip", "--duration", "1",
            ],
            &project,
        ),
        with_project(&["animation", "clip", "remove", "card", "clip"], &project),
        with_project(&["animation", "clip", "list"], &project),
        with_project(&["animation", "clip", "show", "card", "clip"], &project),
        with_project(
            &[
                "animation", "channel", "add", "card", "clip", "--path", "opacity", "--frame",
                "0", "--value", "1",
            ],
            &project,
        ),
        with_project(
            &[
                "animation", "channel", "remove", "card", "clip", "--path", "opacity",
            ],
            &project,
        ),
        with_project(&["animation", "channel", "list", "card", "clip"], &project),
        with_project(
            &[
                "animation", "keyframe", "add", "card", "clip", "--path", "opacity", "--frame",
                "0", "--value", "1",
            ],
            &project,
        ),
        with_project(
            &[
                "animation", "keyframe", "update", "card", "clip", "--path", "opacity",
                "--frame", "0", "--value", "0.5",
            ],
            &project,
        ),
        with_project(
            &[
                "animation", "keyframe", "remove", "card", "clip", "--path", "opacity",
                "--frame", "0",
            ],
            &project,
        ),
        with_project(
            &["animation", "keyframe", "list", "card", "clip"],
            &project,
        ),
        with_project(&["timeline", "info"], &project),
        with_project(&["timeline", "create", "--duration", "1"], &project),
        with_project(&["timeline", "set-duration", "--duration", "1"], &project),
        with_project(&["timeline", "set-in-out", "--clear-in"], &project),
        with_project(
            &["timeline", "track", "add", "--id", "t", "--kind", "video"],
            &project,
        ),
        with_project(&["timeline", "track", "update", "t", "--name", "T"], &project),
        with_project(&["timeline", "track", "remove", "t"], &project),
        with_project(&["timeline", "track", "list"], &project),
        with_project(
            &[
                "timeline", "clip", "add", "t", "--id", "c", "--kind", "image", "--asset", "a",
                "--duration", "1",
            ],
            &project,
        ),
        with_project(&["timeline", "clip", "update", "c", "--name", "C"], &project),
        with_project(&["timeline", "clip", "remove", "c"], &project),
        with_project(&["timeline", "clip", "list"], &project),
        with_project(
            &[
                "timeline", "transition", "set", "c", "--edge", "in", "--kind", "fade",
                "--duration", "0.5",
            ],
            &project,
        ),
        with_project(
            &["timeline", "transition", "clear", "c", "--edge", "in"],
            &project,
        ),
        with_project(&["timeline", "marker", "add", "--time", "0"], &project),
        with_project(
            &["timeline", "marker", "update", "--time", "0", "--name", "M"],
            &project,
        ),
        with_project(&["timeline", "marker", "remove", "--time", "0"], &project),
        with_project(&["timeline", "marker", "list"], &project),
    ];
    for args in cases {
        let output = harness.raw_without_session(&args);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON for {args:?}: {error}; stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(!output.status.success(), "command without session succeeded: {args:?} {value}");
        assert_eq!(
            value["error"]["code"], "invalid_state",
            "expected invalid_state without session for {args:?}: {value}"
        );
    }
    let _ = project_arg;
}

#[test]
fn render_start_json_suppresses_stale_session_warnings() {
    let harness = Harness::new("stale-render");
    std::fs::create_dir_all(&harness.session.sessions).expect("sessions dir");
    std::fs::write(harness.session.sessions.join("stale-bad.json"), b"{broken")
        .expect("write stale index");
    let project = harness.project("QuietRender");
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill",
            "#ffffff",
        ],
        &project,
    ));
    let output_path = harness.root.join("quiet.png");
    // render start takes the project as a positional argument, not --project.
    let output = harness.raw(&[
        "render".to_owned(),
        "start".to_owned(),
        project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        output_path.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert!(
        output.status.success(),
        "render start failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("render JSON stdout");
    assert_eq!(value["ok"], true, "{value}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("skipping unavailable session"),
        "JSON render start must not emit stale-session warnings to stderr: {stderr}"
    );
    assert!(output_path.is_file(), "render output missing");
}
