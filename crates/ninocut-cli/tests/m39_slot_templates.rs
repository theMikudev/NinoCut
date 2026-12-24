//! M39 slot-based project templates coverage: strict manifest validation,
//! typed slots/defaults/ranges/enums, image/video assets, locks in template
//! apply/patch apply/direct node commands, dry-run/idempotence/atomic errors,
//! text overflow/visibility diagnostics, malformed/oversized/symlink errors,
//! context/doctor integration, and capabilities/help/human output.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use common::TestSession;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Harness {
    session: TestSession,
}

impl Harness {
    fn new(label: &str) -> Self {
        Self {
            session: TestSession::new(label),
        }
    }

    fn raw(&self, args: &[String]) -> Output {
        self.session
            .command()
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
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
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
        assert_eq!(value["ok"], false, "expected failure envelope: {value}");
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

    fn create_node(&self, project: &Path, kind: &str, id: &str, extra: &[&str]) {
        let mut args = sv(&[
            "node",
            "create",
            "--kind",
            kind,
            "--id",
            id,
            "--project",
            project.to_str().expect("project path UTF-8"),
        ]);
        for item in extra {
            args.push((*item).to_owned());
        }
        self.ok(&args);
    }

    fn write_raw_template(&self, project: &Path, bytes: &[u8]) -> PathBuf {
        let path = template_path(project);
        std::fs::create_dir_all(path.parent().expect("template parent")).expect("create .ninocut");
        std::fs::write(&path, bytes).expect("write template");
        path
    }

    fn write_template(&self, project: &Path, value: &Value) -> PathBuf {
        self.write_raw_template(
            project,
            serde_json::to_string_pretty(value)
                .expect("template JSON")
                .as_bytes(),
        )
    }

    fn write_values(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.session.folder.join(name);
        std::fs::write(
            &path,
            serde_json::to_string_pretty(value).expect("values JSON"),
        )
        .expect("write values");
        path
    }

    fn write_raw_values(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.session.folder.join(name);
        std::fs::write(&path, bytes).expect("write raw values");
        path
    }

    fn template_validate(&self, project: &Path) -> Value {
        self.ok(&with_project(&["project", "template", "validate"], project))
    }

    fn template_show(&self, project: &Path) -> Value {
        self.ok(&with_project(&["project", "template", "show"], project))
    }

    fn template_apply(&self, values: &Path, project: &Path, dry_run: bool) -> Value {
        let mut args = sv(&[
            "project",
            "template",
            "apply",
            "--values",
            values.to_str().expect("values path UTF-8"),
        ]);
        if dry_run {
            args.push("--dry-run".to_owned());
        }
        args.push("--project".to_owned());
        args.push(project.to_string_lossy().into_owned());
        self.ok(&args)
    }

    fn template_apply_err(&self, values: &Path, project: &Path, code: &str) -> Value {
        let args = sv(&[
            "project",
            "template",
            "apply",
            "--values",
            values.to_str().expect("values path UTF-8"),
            "--project",
            project.to_str().expect("project path UTF-8"),
        ]);
        self.err(&args, code)
    }

    fn state_path(&self) -> PathBuf {
        self.session.folder.join(".ninocut").join("state.json")
    }

    fn settle(&self, project: &Path) -> String {
        let expected = sha256_file(project);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value["project_hash"].as_str() == Some(expected.as_str()) {
                    std::thread::sleep(Duration::from_millis(200));
                    let again = std::fs::read_to_string(self.state_path()).unwrap_or_default();
                    if again == raw {
                        return raw;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "session watcher did not settle for {expected}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_state_saved(&self, after_seq: u64, expected_hash: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value["seq"].as_u64().unwrap_or(0) > after_seq
                    && value["project_hash"].as_str() == Some(expected_hash)
                {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "session watcher did not save applied project hash {expected_hash}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn state_seq(&self) -> u64 {
        let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
        let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        value["seq"].as_u64().unwrap_or(0)
    }

    fn patch_apply(&self, patch: &Value, project: &Path, extra: &[&str]) -> Result<Value, Value> {
        let patch_path = self.session.folder.join("patch.json");
        std::fs::write(
            &patch_path,
            serde_json::to_string_pretty(patch).expect("patch JSON"),
        )
        .expect("write patch");
        let mut args = sv(&[
            "project",
            "patch",
            "apply",
            patch_path.to_str().expect("patch UTF-8"),
            "--project",
            project.to_str().expect("project UTF-8"),
        ]);
        for item in extra {
            args.push((*item).to_owned());
        }
        let (output, value) = self.parse(&args);
        if output.status.success() {
            assert_eq!(value["ok"], true, "unexpected patch failure: {value}");
            Ok(value["data"].clone())
        } else {
            assert_eq!(value["ok"], false, "unexpected patch success: {value}");
            Err(value)
        }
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

fn template_path(project: &Path) -> PathBuf {
    project
        .parent()
        .expect("project parent")
        .join(".ninocut")
        .join("template.json")
}

fn sha256_file(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("read for hash");
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn add_assets(project: &Path, entries: &[(&str, &str)]) {
    let mut model = ninocut_engine::Project::load(project).expect("load project for assets");
    for (id, relative) in entries {
        model.assets.insert(
            ninocut_core::AssetId::new((*id).to_owned()).expect("asset id"),
            (*relative).to_owned(),
        );
    }
    model.save(project).expect("save project assets");
}

fn codes_from_validate(data: &Value) -> Vec<String> {
    data["diagnostics"]
        .as_array()
        .expect("template validate diagnostics")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn codes_from_context(data: &Value) -> Vec<String> {
    data["diagnostics"]["items"]
        .as_array()
        .expect("context diagnostics items")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn codes_from_doctor(data: &Value) -> Vec<String> {
    data["issues"]
        .as_array()
        .expect("doctor issues")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

fn codes_from_apply(data: &Value) -> Vec<String> {
    data["diagnostics"]
        .as_array()
        .expect("template apply diagnostics")
        .iter()
        .filter_map(|entry| entry["code"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn absent_template_preserves_existing_commands_and_reports_not_found() {
    let h = Harness::new("m39-template-absent");
    let project = h.project("AbsentTemplate");
    h.create_node(&project, "rect", "bg", &["--size", "50,50", "--fill", "#112233"]);
    let before = std::fs::read(&project).expect("read project");

    let context = h.ok(&with_project(&["project", "context"], &project));
    let template = &context["template"];
    assert_eq!(template["present"], false);
    assert_eq!(template["valid"], false);
    assert_eq!(template["status"], "absent");
    assert_eq!(template["id"], Value::Null);
    assert_eq!(template["slot_count"], 0);
    assert_eq!(template["locked_count"], 0);
    assert_eq!(template["errors"].as_array().expect("errors").len(), 0);
    assert!(codes_from_context(&context)
        .iter()
        .all(|code| !code.starts_with("template_")
            && !code.starts_with("slot_")
            && !code.starts_with("lock_")));
    assert_eq!(
        context["limits"]["max_template_json_bytes"],
        256u64 * 1024
    );

    let doctor = h.ok(&with_project(&["project", "doctor"], &project));
    assert_eq!(doctor["summary"]["errors"], 0);
    assert!(codes_from_doctor(&doctor).iter().all(|code| {
        !code.starts_with("template_") && !code.starts_with("slot_") && !code.starts_with("lock_")
    }));

    let values = h.write_values("absent-values.json", &json!({"x": 1}));
    for args in [
        with_project(&["project", "template", "validate"], &project),
        with_project(&["project", "template", "show"], &project),
        with_project(
            &[
                "project",
                "template",
                "apply",
                "--values",
                values.to_str().expect("values UTF-8"),
            ],
            &project,
        ),
    ] {
        let error = h.err(&args, "not_found");
        assert_eq!(error["error"]["context"]["kind"], "template_not_found");
    }
    assert_eq!(std::fs::read(&project).expect("read project"), before);
}

#[test]
fn validate_show_apply_roundtrip_all_typed_slots_defaults_and_idempotence() {
    let h = Harness::new("m39-template-roundtrip");
    let project = h.project("TemplateRoundtrip");
    h.create_node(&project, "group", "stage", &[]);
    h.create_node(&project, "group", "fx", &[]);
    h.create_node(&project, "rect", "hud", &["--size", "20,20"]);
    h.create_node(
        &project,
        "rect",
        "bg",
        &[
            "--parent",
            "stage",
            "--size",
            "100,100",
            "--fill",
            "#000000",
        ],
    );
    h.create_node(
        &project,
        "text",
        "title",
        &["--parent", "stage", "--content", "Hello", "--font-size", "16"],
    );
    h.create_node(
        &project,
        "text",
        "subtitle",
        &["--parent", "stage", "--content", "Sub", "--font-size", "12"],
    );
    h.create_node(
        &project,
        "text",
        "label",
        &["--parent", "stage", "--content", "Label", "--font-size", "12"],
    );
    h.create_node(
        &project,
        "image",
        "picnode",
        &["--parent", "stage", "--asset", "pic", "--size", "50,50"],
    );
    h.create_node(
        &project,
        "video",
        "vidnode",
        &["--parent", "stage", "--asset", "vid", "--size", "50,50"],
    );
    add_assets(
        &project,
        &[("pic", "assets/pic.png"), ("vid", "assets/clip.mp4")],
    );
    h.ok(&with_project(&["project", "save"], &project));
    h.settle(&project);

    let template = json!({
        "schema": "ninocut.template/v1",
        "id": "promo-card",
        "name": "Promo Card",
        "description": "M39 all-typed slot template",
        "slots": {
            "headline": {"type": "text", "required": true, "max_length": 32, "target": {"node": "title", "property": "content"}, "description": "Headline copy"},
            "body": {"type": "text", "default": "Default body", "target": {"node": "subtitle", "property": "content"}},
            "hint": {"type": "text", "target": {"node": "label", "property": "content"}},
            "accent": {"type": "color", "default": "#336699", "target": {"node": "bg", "property": "fill"}},
            "ink": {"type": "color", "default": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0}, "target": {"node": "title", "property": "text_color"}},
            "size_w": {"type": "number", "min": 10, "max": 200, "default": 120, "target": {"node": "bg", "property": "size.width"}},
            "pos_x": {"type": "number", "default": 10, "target": {"node": "bg", "property": "position.x"}},
            "radius": {"type": "number", "min": 0, "default": 8, "target": {"node": "bg", "property": "corner_radius"}},
            "stroke_c": {"type": "color", "default": "#ff0000", "target": {"node": "bg", "property": "stroke_color"}},
            "stroke_w": {"type": "number", "min": 0, "default": 2, "target": {"node": "bg", "property": "stroke_width"}},
            "visible_toggle": {"type": "boolean", "default": true, "target": {"node": "bg", "property": "visible"}},
            "opacity_val": {"type": "number", "min": 0, "max": 1, "default": 1, "target": {"node": "subtitle", "property": "opacity"}},
            "image_asset": {"type": "image", "default": "pic", "target": {"node": "picnode", "property": "asset"}},
            "video_asset": {"type": "video", "default": "vid", "target": {"node": "vidnode", "property": "asset"}},
            "loop_flag": {"type": "boolean", "default": true, "target": {"node": "vidnode", "property": "looped"}},
            "vol": {"type": "number", "min": 0, "max": 1, "default": 0.5, "target": {"node": "vidnode", "property": "volume"}},
            "spd": {"type": "number", "min": 0.1, "max": 4, "default": 1.5, "target": {"node": "vidnode", "property": "speed"}},
            "font_size_val": {"type": "number", "min": 8, "max": 72, "default": 20, "target": {"node": "title", "property": "font_size"}},
            "font_family_val": {"type": "text", "one_of": ["sans-serif", "Noto Sans"], "default": "sans-serif", "target": {"node": "title", "property": "font_family"}},
            "font_weight_val": {"type": "number", "min": 1, "max": 1000, "default": 700, "target": {"node": "title", "property": "font_weight"}},
            "font_style_val": {"type": "text", "enum": ["normal", "italic"], "default": "normal", "target": {"node": "title", "property": "font_style"}},
            "line_h": {"type": "number", "min": 0.5, "default": 1.4, "target": {"node": "title", "property": "line_height"}},
            "spacing": {"type": "number", "default": 0.5, "target": {"node": "title", "property": "letter_spacing"}},
            "max_w": {"type": "number", "min": 1, "default": 180, "target": {"node": "title", "property": "max_width"}},
            "box": {"type": "text", "default": "200,100", "target": {"node": "title", "property": "box_size"}},
            "rotation_val": {"type": "text", "default": "0,0,15", "target": {"node": "title", "property": "rotation"}},
            "scale_x": {"type": "number", "default": 1.5, "target": {"node": "title", "property": "scale.x"}},
            "adjustment_flag": {"type": "boolean", "default": false, "target": {"node": "fx", "property": "adjustment"}}
        },
        "locked": ["hud", {"node": "subtitle", "properties": ["line_height"]}]
    });
    let template_file = h.write_template(&project, &template);
    let template_bytes = std::fs::read(&template_file).expect("read template");
    let project_before = std::fs::read(&project).expect("read project");

    let validate = h.template_validate(&project);
    assert_eq!(validate["schema"], "ninocut.project.template/v1");
    assert_eq!(validate["valid"], true);
    assert_eq!(validate["status"], "valid");
    assert_eq!(validate["errors"], 0);
    assert_eq!(validate["warnings"], 0);
    assert_eq!(validate["diagnostics"].as_array().expect("diagnostics").len(), 0);
    assert_eq!(validate["template"]["schema"], "ninocut.template/v1");
    assert_eq!(validate["template"]["id"], "promo-card");
    assert_eq!(validate["summary"]["slot_count"], 28);
    assert_eq!(validate["summary"]["locked_count"], 2);
    assert_eq!(validate["summary"]["locked_property_count"], 1);
    assert_eq!(validate["limits"]["max_template_json_bytes"], 262144);
    assert_eq!(std::fs::read(&project).expect("read project"), project_before);

    let show = h.template_show(&project);
    assert_eq!(show["valid"], true);
    assert_eq!(show["slots"].as_array().expect("slots").len(), 28);
    assert_eq!(show["current_values"]["headline"]["value"], "Hello");
    assert_eq!(show["current_values"]["body"]["value"], "Sub");
    assert_eq!(show["current_values"]["image_asset"]["value"], "pic");
    assert_eq!(show["current_values"]["video_asset"]["value"], "vid");
    assert!(show["current_values"]["accent"]["value"].is_object());
    assert_eq!(show["current_values"]["visible_toggle"]["value"], true);
    assert_eq!(show["locked"].as_array().expect("locked").len(), 2);
    let headline = show["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .find(|entry| entry["name"] == "headline")
        .expect("headline slot");
    assert_eq!(headline["type"], "text");
    assert_eq!(headline["required"], true);
    assert_eq!(headline["max_length"], 32);
    assert_eq!(headline["target"]["node"], "title");
    assert_eq!(headline["target"]["property"], "content");
    assert_eq!(headline["current_value"], "Hello");
    assert_eq!(std::fs::read(&project).expect("read project"), project_before);

    let values = h.write_values(
        "roundtrip-values.json",
        &json!({
            "headline": "New Headline",
            "font_family_val": "Noto Sans",
            "font_style_val": "italic",
            "pos_x": 42,
            "scale_x": 2.0
        }),
    );
    let before_seq = h.state_seq();
    let applied = h.template_apply(&values, &project, false);
    assert_eq!(applied["valid"], true);
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["changed"], true);
    assert_eq!(applied["unset_slots"], json!(["hint"]));
    assert_eq!(applied["warnings"], 0, "unexpected warnings: {applied}");
    assert_eq!(applied["text_layout"][0]["fits"], true);
    let resolved = applied["resolved_values"].as_array().expect("resolved");
    assert!(resolved
        .iter()
        .any(|entry| entry["slot"] == "headline" && entry["source"] == "value"));
    assert!(resolved
        .iter()
        .any(|entry| entry["slot"] == "body" && entry["source"] == "default"));
    assert!(!resolved.iter().any(|entry| entry["slot"] == "hint"));
    let changes = applied["changes"].as_array().expect("changes");
    assert!(changes.iter().any(|change| {
        change["slot"] == "headline"
            && change["node"] == "title"
            && change["property"] == "content"
            && change["before"] == "Hello"
            && change["after"] == "New Headline"
    }));
    assert!(changes.iter().any(|change| {
        change["slot"] == "pos_x" && change["before"] == 0.0 && change["after"] == 42.0
    }));
    assert!(applied["visibility"]
        .as_array()
        .expect("visibility")
        .iter()
        .any(|entry| entry["node"] == "bg" && entry["effective_visible_after"] == true));

    let expected_hash = sha256_file(&project);
    h.wait_state_saved(before_seq, &expected_hash);
    let settled_state = h.settle(&project);

    let model = ninocut_engine::Project::load(&project).expect("load applied project");
    let id = |value: &str| ninocut_core::NodeId::new(value.to_owned()).expect("node id");
    let title = model.scene.node(&id("title")).expect("title");
    match &title.kind {
        ninocut_scene::NodeKind::Text {
            content,
            style,
            box_size,
        } => {
            assert_eq!(content, "New Headline");
            assert_eq!(style.font_family, "Noto Sans");
            assert_eq!(style.font_size, 20.0);
            assert_eq!(style.font_weight, 700);
            assert_eq!(style.font_style, ninocut_scene::FontStyle::Italic);
            assert_eq!(style.line_height, 1.4);
            assert_eq!(style.letter_spacing, 0.5);
            assert_eq!(style.max_width, Some(180.0));
            assert_eq!(style.color, ninocut_core::Color::WHITE);
            assert_eq!(
                *box_size,
                Some(ninocut_scene::TextBoxSize::Fixed(ninocut_core::Vec2::new(
                    200.0, 100.0
                )))
            );
        }
        other => panic!("title kind changed: {other:?}"),
    }
    assert_eq!(title.transform.rotation.z, 15.0);
    assert_eq!(title.transform.scale.x, 2.0);

    let subtitle = model.scene.node(&id("subtitle")).expect("subtitle");
    match &subtitle.kind {
        ninocut_scene::NodeKind::Text { content, .. } => assert_eq!(content, "Default body"),
        other => panic!("subtitle kind changed: {other:?}"),
    }
    assert_eq!(subtitle.opacity, 1.0);

    let bg = model.scene.node(&id("bg")).expect("bg");
    assert_eq!(
        bg.material.fill.expect("bg fill").to_srgba8(),
        [0x33, 0x66, 0x99, 0xff]
    );
    match &bg.kind {
        ninocut_scene::NodeKind::Rect { size, corner_radii } => {
            assert_eq!(*size, ninocut_core::Vec2::new(120.0, 100.0));
            assert_eq!(corner_radii.uniform_radius(), Some(8.0));
        }
        other => panic!("bg kind changed: {other:?}"),
    }
    assert_eq!(bg.transform.position.x, 42.0);
    let stroke = bg.material.stroke.expect("bg stroke");
    assert_eq!(stroke.width, 2.0);
    assert_eq!(stroke.color.to_srgba8(), [0xff, 0x00, 0x00, 0xff]);
    assert!(bg.visible);

    let picnode = model.scene.node(&id("picnode")).expect("picnode");
    match &picnode.kind {
        ninocut_scene::NodeKind::Image { asset, .. } => assert_eq!(asset.as_str(), "pic"),
        other => panic!("picnode kind changed: {other:?}"),
    }
    let vidnode = model.scene.node(&id("vidnode")).expect("vidnode");
    match &vidnode.kind {
        ninocut_scene::NodeKind::Video {
            asset,
            looped,
            volume,
            speed,
            ..
        } => {
            assert_eq!(asset.as_str(), "vid");
            assert!(*looped);
            assert_eq!(*volume, 0.5);
            assert_eq!(*speed, 1.5);
        }
        other => panic!("vidnode kind changed: {other:?}"),
    }
    let label = model.scene.node(&id("label")).expect("label");
    match &label.kind {
        ninocut_scene::NodeKind::Text { content, .. } => assert_eq!(content, "Label"),
        other => panic!("label kind changed: {other:?}"),
    }
    let fx = model.scene.node(&id("fx")).expect("fx");
    assert!(!fx.adjustment);

    let project_after_first = std::fs::read(&project).expect("read project");
    let template_after_first = std::fs::read(&template_file).expect("read template");
    let second = h.template_apply(&values, &project, false);
    assert_eq!(second["changed"], false);
    assert_eq!(second["applied"], true);
    assert_eq!(second["changes"].as_array().expect("changes").len(), 0);
    assert_eq!(second["before"]["revision"], second["after"]["revision"]);
    assert_eq!(std::fs::read(&project).expect("read project"), project_after_first);
    assert_eq!(
        std::fs::read(&template_file).expect("read template"),
        template_after_first
    );
    assert_eq!(
        std::fs::read_to_string(h.state_path()).unwrap_or_default(),
        settled_state,
        "idempotent apply must not notify the watcher"
    );
}

#[test]
fn value_constraint_errors_and_manifest_diagnostics_are_typed_and_deterministic() {
    let h = Harness::new("m39-template-values");
    let project = h.project("TemplateValues");
    h.create_node(&project, "rect", "bg", &["--size", "50,50", "--fill", "#000000"]);
    h.create_node(
        &project,
        "text",
        "title",
        &["--content", "Hello", "--font-size", "16"],
    );
    let template = json!({
        "schema": "ninocut.template/v1",
        "id": "value-check",
        "slots": {
            "headline": {"type": "text", "required": true, "target": {"node": "title", "property": "content"}},
            "opacity_val": {"type": "number", "min": 0, "max": 1, "target": {"node": "bg", "property": "opacity"}},
            "tone": {"type": "color", "enum": ["#ffffff", "#000000"], "target": {"node": "bg", "property": "fill"}},
            "label": {"type": "text", "max_length": 5, "target": {"node": "title", "property": "font_family"}},
            "flag": {"type": "boolean", "target": {"node": "bg", "property": "visible"}},
            "radius": {"type": "number", "min": 0, "max": 20, "target": {"node": "bg", "property": "corner_radius"}}
        }
    });
    h.write_template(&project, &template);
    let before = std::fs::read(&project).expect("read project");

    let cases: Vec<(&str, Value, &str, Option<&str>)> = vec![
        (
            "missing-required.json",
            json!({"opacity_val": 0.5}),
            "template_value_missing",
            Some("values.headline"),
        ),
        (
            "wrong-type.json",
            json!({"headline": 7}),
            "template_value_invalid",
            Some("values.headline"),
        ),
        (
            "range-low.json",
            json!({"headline": "ok", "opacity_val": -0.1}),
            "template_value_invalid",
            Some("values.opacity_val"),
        ),
        (
            "range-high.json",
            json!({"headline": "ok", "opacity_val": 1.1}),
            "template_value_invalid",
            Some("values.opacity_val"),
        ),
        (
            "enum.json",
            json!({"headline": "ok", "tone": "#00ff00"}),
            "template_value_invalid",
            Some("values.tone"),
        ),
        (
            "max-length.json",
            json!({"headline": "ok", "label": "toolong"}),
            "template_value_invalid",
            Some("values.label"),
        ),
        (
            "boolean.json",
            json!({"headline": "ok", "flag": "true"}),
            "template_value_invalid",
            Some("values.flag"),
        ),
        (
            "unknown-slot.json",
            json!({"headline": "ok", "nope": 1}),
            "template_value_unknown_slot",
            Some("values.nope"),
        ),
        (
            "intrinsic-range.json",
            json!({"headline": "ok", "radius": 30}),
            "template_value_invalid",
            Some("values.radius"),
        ),
        (
            "color-json-alpha.json",
            json!({"headline": "ok", "tone": {"r": 1.0, "g": 1.0, "b": 1.0, "a": 2.0}}),
            "template_value_invalid",
            Some("values.tone"),
        ),
    ];
    for (name, value, kind, field) in cases {
        let values = h.write_values(name, &value);
        let error = h.template_apply_err(&values, &project, "invalid_argument");
        assert_eq!(
            error["error"]["context"]["kind"], kind,
            "unexpected error kind for {name}: {error}"
        );
        if let Some(field) = field {
            assert_eq!(
                error["error"]["context"]["field"], field,
                "unexpected field for {name}: {error}"
            );
        }
    }
    let invalid_json = h.write_raw_values("bad.json", b"{not json");
    let error = h.template_apply_err(&invalid_json, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_values_invalid_json");
    let array_values = h.write_values("array.json", &json!([1, 2, 3]));
    let error = h.template_apply_err(&array_values, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_values_invalid_format");
    assert_eq!(std::fs::read(&project).expect("read project"), before);

    // Manifest diagnostics: a deliberately broken template reports deterministic codes.
    let broken = json!({
        "schema": "ninocut.template/v1",
        "unknown_root": true,
        "slots": {
            "bad_name!": {"type": "text", "target": {"node": "title", "property": "content"}},
            "missing_node": {"type": "text", "target": {"node": "nope", "property": "content"}},
            "unknown_prop": {"type": "text", "target": {"node": "title", "property": "bogus"}},
            "wrong_type": {"type": "boolean", "target": {"node": "title", "property": "content"}},
            "unsupported_kind": {"type": "text", "target": {"node": "bg", "property": "content"}},
            "bad_default": {"type": "number", "min": 0, "max": 1, "default": 5, "target": {"node": "bg", "property": "opacity"}},
            "bad_range": {"type": "number", "min": 5, "max": 1, "target": {"node": "bg", "property": "opacity"}},
            "dup_a": {"type": "text", "target": {"node": "title", "property": "content"}},
            "dup_b": {"type": "text", "target": {"node": "title", "property": "content"}},
            "conflict_whole": {"type": "text", "target": {"node": "title", "property": "position"}},
            "conflict_part": {"type": "number", "target": {"node": "title", "property": "position.x"}},
            "extra_field": {"type": "text", "bogus": 1, "target": {"node": "title", "property": "font_family"}},
            "bad_type": {"type": "wat", "target": {"node": "title", "property": "content"}},
            "target_locked": {"type": "color", "target": {"node": "bg", "property": "fill"}},
            "no_target": {"type": "text"},
            "required_default": {"type": "text", "required": true, "default": "x", "target": {"node": "title", "property": "font_family"}}
        },
        "locked": [
            "bg",
            "bg",
            {"node": "missing_lock", "properties": ["fill"]},
            {"node": "title", "properties": ["bogus_prop"]},
            {"node": "title", "properties": []},
            {"node": "title", "properties": ["content"], "extra": 1}
        ]
    });
    h.write_template(&project, &broken);
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], false);
    assert_eq!(validate["status"], "invalid");
    assert!(validate["errors"].as_u64().unwrap_or(0) >= 10);
    assert_eq!(validate["template"], Value::Null);
    let codes = codes_from_validate(&validate);
    for expected in [
        "template_unknown_field",
        "slot_unknown_field",
        "slot_invalid_property",
        "slot_target_kind_unsupported",
        "slot_target_type_mismatch",
        "slot_invalid_default",
        "slot_invalid_range",
        "slot_invalid_target",
        "slot_invalid_field",
        "slot_invalid_type",
        "slot_target_locked",
        "slot_duplicate_target",
        "slot_invalid_name",
        "lock_node_missing",
        "lock_invalid_property",
        "lock_invalid_field",
        "lock_unknown_field",
    ] {
        assert!(codes.iter().any(|code| code == expected), "missing diagnostic {expected}: {codes:?}");
    }
    assert!(codes.iter().any(|code| code == "slot_target_missing"));
    assert!(codes.iter().any(|code| code == "slot_target_conflict"));
    assert!(codes.iter().any(|code| code == "lock_duplicate"));

    // Explicit lock rejection in template apply values.
    h.write_template(
        &project,
        &json!({
            "schema": "ninocut.template/v1",
            "slots": {"tone": {"type": "color", "target": {"node": "bg", "property": "fill"}}},
            "locked": ["bg"]
        }),
    );
    let locked_validate = h.template_validate(&project);
    assert_eq!(locked_validate["valid"], false);
    assert!(codes_from_validate(&locked_validate).contains(&"slot_target_locked".to_owned()));
    let values = h.write_values("locked-slot.json", &json!({"tone": "#ffffff"}));
    let error = h.template_apply_err(&values, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "slot_target_locked");
    assert_eq!(error["error"]["context"]["node"], "bg");
    assert_eq!(std::fs::read(&project).expect("read project"), before);

    // Invalid definition JSON is reported before values/lock processing.
    h.write_raw_template(&project, b"{broken");
    let error = h.template_apply_err(&values, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_invalid_json");
    assert_eq!(std::fs::read(&project).expect("read project"), before);
}

#[test]
fn image_and_video_slots_validate_asset_existence_and_kind() {
    let h = Harness::new("m39-template-assets");
    let project = h.project("TemplateAssets");
    h.create_node(
        &project,
        "image",
        "img",
        &["--asset", "pic", "--size", "20,20"],
    );
    h.create_node(
        &project,
        "video",
        "vid",
        &["--asset", "clip", "--size", "20,20"],
    );
    add_assets(
        &project,
        &[
            ("pic", "assets/pic.png"),
            ("clip", "assets/clip.mp4"),
            ("snd", "assets/sound.mp3"),
        ],
    );
    let template = json!({
        "schema": "ninocut.template/v1",
        "slots": {
            "image_asset": {"type": "image", "required": true, "target": {"node": "img", "property": "asset"}},
            "video_asset": {"type": "video", "required": true, "target": {"node": "vid", "property": "asset"}}
        }
    });
    h.write_template(&project, &template);
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], true);
    let before = std::fs::read(&project).expect("read project");
    for (name, value, field) in [
        (
            "asset-wrong-image.json",
            json!({"image_asset": "clip", "video_asset": "clip"}),
            "values.image_asset",
        ),
        (
            "asset-wrong-video.json",
            json!({"image_asset": "pic", "video_asset": "pic"}),
            "values.video_asset",
        ),
        (
            "asset-missing.json",
            json!({"image_asset": "missing", "video_asset": "clip"}),
            "values.image_asset",
        ),
        (
            "asset-audio.json",
            json!({"image_asset": "snd", "video_asset": "clip"}),
            "values.image_asset",
        ),
    ] {
        let values = h.write_values(name, &value);
        let error = h.template_apply_err(&values, &project, "invalid_argument");
        assert_eq!(error["error"]["context"]["field"], field);
        assert_eq!(std::fs::read(&project).expect("read project"), before);
    }
    let values = h.write_values(
        "asset-valid.json",
        &json!({"image_asset": "pic", "video_asset": "clip"}),
    );
    let applied = h.template_apply(&values, &project, false);
    assert_eq!(applied["changed"], false);
    assert_eq!(applied["resolved_values"][0]["value"], "pic");

    let bad_default = json!({
        "schema": "ninocut.template/v1",
        "slots": {
            "image_asset": {"type": "image", "default": "missing", "target": {"node": "img", "property": "asset"}},
            "bad_enum": {"type": "image", "enum": ["pic", "missing"], "target": {"node": "img", "property": "asset"}}
        }
    });
    h.write_template(&project, &bad_default);
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], false);
    let codes = codes_from_validate(&validate);
    assert!(codes.contains(&"slot_invalid_default".to_owned()), "{codes:?}");
    assert!(codes.contains(&"slot_duplicate_target".to_owned()), "{codes:?}");
    assert!(codes.contains(&"slot_invalid_enum".to_owned()), "{codes:?}");
}

#[test]
fn locks_are_enforced_by_patch_apply_and_direct_node_commands() {
    let h = Harness::new("m39-template-locks");
    let project = h.project("TemplateLocks");
    h.create_node(&project, "group", "stage", &[]);
    h.create_node(&project, "rect", "locked", &["--parent", "stage", "--size", "20,20"]);
    h.create_node(&project, "rect", "free", &["--parent", "stage", "--size", "20,20"]);
    h.create_node(&project, "rect", "partial", &["--parent", "stage", "--size", "20,20", "--fill", "#000000"]);
    h.create_node(&project, "text", "title", &["--parent", "stage", "--content", "Hello", "--font-size", "16"]);
    let template = json!({
        "schema": "ninocut.template/v1",
        "id": "lock-check",
        "locked": [
            "locked",
            {"node": "partial", "properties": ["fill"]},
            {"node": "title", "properties": ["content"]}
        ]
    });
    let template_file = h.write_template(&project, &template);
    let template_bytes = std::fs::read(&template_file).expect("read template");
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], true, "template invalid: {validate}");
    assert_eq!(validate["summary"]["locked_count"], 3);

    let patch_cases: Vec<(&str, Value, Option<&str>, Option<&str>)> = vec![
        (
            "locked-update",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "locked", "set": {"name": "Nope"}}]}),
            Some("locked"),
            None,
        ),
        (
            "locked-property",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "partial", "set": {"fill": "#ffffff"}}]}),
            Some("partial"),
            Some("fill"),
        ),
        (
            "locked-content",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "title", "set": {"content": "Nope"}}]}),
            Some("title"),
            Some("content"),
        ),
        (
            "delete-locked",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.delete", "id": "locked"}]}),
            Some("locked"),
            None,
        ),
        (
            "delete-ancestor",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.delete", "id": "stage"}]}),
            Some("locked"),
            None,
        ),
        (
            "create-under-locked",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.create", "id": "child", "kind": "rect", "parent": "locked", "set": {"size": [4, 4]}}]}),
            Some("locked"),
            None,
        ),
        (
            "reparent-locked",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.reparent", "id": "locked", "parent": null}]}),
            Some("locked"),
            None,
        ),
        (
            "reparent-under-locked",
            json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.reparent", "id": "free", "parent": "locked"}]}),
            Some("locked"),
            None,
        ),
    ];
    let initial = std::fs::read(&project).expect("read project");
    for (label, patch, node, property) in patch_cases {
        let error = h
            .patch_apply(&patch, &project, &[])
            .expect_err(&format!("patch {label} should be blocked"));
        assert_eq!(error["error"]["code"], "invalid_state", "{label}: {error}");
        assert_eq!(error["error"]["context"]["kind"], "template_locked", "{label}: {error}");
        if let Some(node) = node {
            assert_eq!(error["error"]["context"]["node"], node, "{label}: {error}");
        }
        if let Some(property) = property {
            assert_eq!(error["error"]["context"]["property"], property, "{label}: {error}");
        }
        assert_eq!(std::fs::read(&project).expect("read project"), initial);
    }
    let dry_run_error = h
        .patch_apply(
            &json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "locked", "set": {"name": "Nope"}}]}),
            &project,
            &["--dry-run"],
        )
        .expect_err("locked dry-run patch should be blocked");
    assert_eq!(dry_run_error["error"]["code"], "invalid_state");

    // Direct node commands are guarded too.
    for args in [
        vec!["node", "update", "locked", "--name", "Nope"],
        vec!["node", "update", "partial", "--fill", "#ffffff"],
        vec!["node", "update", "title", "--content", "Nope"],
        vec!["node", "delete", "locked"],
        vec!["node", "create", "--kind", "rect", "--id", "child", "--parent", "locked", "--size", "4,4"],
        vec!["node", "reparent", "locked", "--to-root"],
        vec!["node", "duplicate", "locked", "--new-id", "copied"],
        vec!["node", "reorder", "locked", "--index", "0"],
    ] {
        let error = h.err(&with_project(&args, &project), "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "template_locked", "args {args:?}: {error}");
    }

    // Unlocked properties/nodes remain editable through both paths.
    let allowed_patch = h
        .patch_apply(
            &json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "partial", "set": {"opacity": 0.5}}]}),
            &project,
            &[],
        )
        .expect("unlocked property patch should apply");
    assert_eq!(allowed_patch["changed"], true);
    let allowed_node = h.ok(&with_project(
        &["node", "update", "partial", "--opacity", "0.75"],
        &project,
    ));
    assert_eq!(allowed_node["updated"], true);
    assert_eq!(std::fs::read(&template_file).expect("read template"), template_bytes);

    // Invalid template fails closed for patch/node mutations.
    h.write_raw_template(&project, b"{broken");
    let patch_error = h
        .patch_apply(
            &json!({"schema": "ninocut.patch/v1", "operations": [{"op": "node.update", "id": "free", "set": {"opacity": 0.5}}]}),
            &project,
            &[],
        )
        .expect_err("invalid template must fail closed");
    assert_eq!(patch_error["error"]["code"], "invalid_state");
    assert_eq!(patch_error["error"]["context"]["kind"], "template_invalid");
    let node_error = h.err(
        &with_project(&["node", "update", "free", "--opacity", "0.5"], &project),
        "invalid_state",
    );
    assert_eq!(node_error["error"]["context"]["kind"], "template_invalid");
}

#[test]
fn dry_run_visibility_and_text_overflow_are_reported_without_rejecting() {
    let h = Harness::new("m39-template-dryrun");
    let project = h.project("TemplateDryRun");
    h.create_node(&project, "group", "stage", &[]);
    h.create_node(
        &project,
        "text",
        "caption",
        &["--parent", "stage", "--content", "Hi", "--font-size", "10"],
    );
    h.create_node(
        &project,
        "rect",
        "hidden",
        &["--parent", "stage", "--size", "20,20"],
    );
    h.settle(&project);
    let template = json!({
        "schema": "ninocut.template/v1",
        "slots": {
            "content": {"type": "text", "required": true, "max_length": 200, "target": {"node": "caption", "property": "content"}},
            "caption_size": {"type": "number", "min": 8, "default": 30, "target": {"node": "caption", "property": "font_size"}},
            "box": {"type": "text", "default": "20,10", "target": {"node": "caption", "property": "box_size"}},
            "show": {"type": "boolean", "default": false, "target": {"node": "hidden", "property": "visible"}}
        }
    });
    h.write_template(&project, &template);
    let before_bytes = std::fs::read(&project).expect("read project");
    let before_state = std::fs::read_to_string(h.state_path()).unwrap_or_default();
    let before_seq = h.state_seq();
    let values = h.write_values(
        "overflow-values.json",
        &json!({"content": "A very long line of text that cannot fit inside a tiny fixed text box at all"}),
    );
    let dry = h.template_apply(&values, &project, true);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["applied"], false);
    assert_eq!(dry["changed"], true);
    assert!(dry["changes"].as_array().expect("changes").len() >= 4);
    let visibility = dry["visibility"].as_array().expect("visibility");
    let hidden = visibility
        .iter()
        .find(|entry| entry["node"] == "hidden")
        .expect("hidden visibility");
    assert_eq!(hidden["effective_visible_before"], true);
    assert_eq!(hidden["effective_visible_after"], false);
    assert_eq!(hidden["visibility_changed"], true);
    let layout = dry["text_layout"].as_array().expect("text_layout");
    let caption = layout
        .iter()
        .find(|entry| entry["node"] == "caption")
        .expect("caption layout");
    assert_eq!(caption["available"], true);
    assert_eq!(caption["overflow"], true);
    assert_eq!(caption["fits"], false);
    assert!(caption["clipped_lines"].as_u64().unwrap_or(0) > 0);
    let codes = codes_from_apply(&dry);
    assert!(codes.contains(&"text_overflow".to_owned()), "{codes:?}");
    assert!(codes.contains(&"hidden_node_change".to_owned()), "{codes:?}");
    assert!(dry["warnings"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(std::fs::read(&project).expect("read project"), before_bytes);
    assert_eq!(std::fs::read_to_string(h.state_path()).unwrap_or_default(), before_state);
    assert_eq!(h.state_seq(), before_seq);

    let applied = h.template_apply(&values, &project, false);
    assert_eq!(applied["changed"], true);
    let expected_hash = sha256_file(&project);
    h.wait_state_saved(before_seq, &expected_hash);
    assert!(codes_from_apply(&applied).contains(&"text_overflow".to_owned()));
    assert!(codes_from_apply(&applied).contains(&"hidden_node_change".to_owned()));
    let model = ninocut_engine::Project::load(&project).expect("load applied");
    let hidden_id = ninocut_core::NodeId::new("hidden".to_owned()).unwrap();
    assert!(!model.scene.node(&hidden_id).expect("hidden node").visible);

    let fit_values = h.write_values(
        "fit-values.json",
        &json!({"content": "ok", "caption_size": 10, "box": "200,100", "show": true}),
    );
    let fitted = h.template_apply(&fit_values, &project, false);
    assert_eq!(fitted["changed"], true);
    let fit_codes = codes_from_apply(&fitted);
    assert!(!fit_codes.contains(&"text_overflow".to_owned()), "{fit_codes:?}");
    assert!(!fit_codes.contains(&"hidden_node_change".to_owned()), "{fit_codes:?}");
    let fit_layout = fitted["text_layout"]
        .as_array()
        .expect("text_layout")
        .iter()
        .find(|entry| entry["node"] == "caption")
        .expect("caption layout");
    assert_eq!(fit_layout["overflow"], false);
    assert_eq!(fit_layout["fits"], true);
    assert_eq!(
        fitted["visibility"]
            .as_array()
            .expect("visibility")
            .iter()
            .find(|entry| entry["node"] == "hidden")
            .expect("hidden visibility")["effective_visible_after"],
        true
    );
    let repeat = h.template_apply(&fit_values, &project, false);
    assert_eq!(repeat["changed"], false);
}

#[test]
fn apply_is_atomic_when_a_later_slot_target_fails() {
    let h = Harness::new("m39-template-atomic");
    let project = h.project("TemplateAtomic");
    h.create_node(&project, "rect", "bg", &["--size", "20,20", "--fill", "#000000"]);
    h.create_node(&project, "rect", "other", &["--size", "20,20"]);
    let template = json!({
        "schema": "ninocut.template/v1",
        "slots": {
            "fill": {"type": "color", "required": true, "target": {"node": "bg", "property": "fill"}},
            "stroke": {"type": "color", "required": true, "target": {"node": "other", "property": "stroke_color"}}
        }
    });
    let template_file = h.write_template(&project, &template);
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], true, "template should validate before apply: {validate}");
    let project_before = std::fs::read(&project).expect("read project");
    let template_before = std::fs::read(&template_file).expect("read template");
    let values = h.write_values(
        "atomic-values.json",
        &json!({"fill": "#ffffff", "stroke": "#ff0000"}),
    );
    let error = h.template_apply_err(&values, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_apply");
    assert_eq!(error["error"]["context"]["node"], "other");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("stroke requires both --stroke-color and --stroke-width"),
        "unexpected error: {error}"
    );
    assert_eq!(std::fs::read(&project).expect("read project"), project_before);
    assert_eq!(std::fs::read(&template_file).expect("read template"), template_before);
    let model = ninocut_engine::Project::load(&project).expect("load unchanged");
    let bg_id = ninocut_core::NodeId::new("bg".to_owned()).unwrap();
    assert_eq!(
        model.scene.node(&bg_id).expect("bg").material.fill.expect("fill").to_srgba8(),
        [0x00, 0x00, 0x00, 0xff],
        "earlier in-memory edit must not be saved"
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

#[test]
fn malformed_oversized_symlink_and_containment_inputs_fail_typed() {
    let h = Harness::new("m39-template-errors");
    let project = h.project("TemplateErrors");
    h.create_node(&project, "rect", "bg", &["--size", "20,20"]);
    let project_before = std::fs::read(&project).expect("read project");

    h.write_raw_template(&project, b"{not json");
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], false);
    assert_eq!(validate["status"], "invalid");
    assert!(codes_from_validate(&validate).contains(&"template_invalid_json".to_owned()));
    let error = h.err(&with_project(&["project", "template", "show"], &project), "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_invalid_json");

    h.write_raw_template(&project, &[0xff, 0xfe, 0x00]);
    let validate = h.template_validate(&project);
    assert!(codes_from_validate(&validate).contains(&"template_invalid_utf8".to_owned()));
    let error = h.err(&with_project(&["project", "template", "show"], &project), "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_invalid_utf8");

    h.write_raw_template(&project, &vec![b' '; 256 * 1024 + 1]);
    let validate = h.template_validate(&project);
    assert!(codes_from_validate(&validate).contains(&"template_oversized".to_owned()));
    let error = h.err(&with_project(&["project", "template", "show"], &project), "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_oversized");
    assert_eq!(error["error"]["context"]["max_bytes"], "262144");

    // Non-regular template path (a directory).
    let template_file = template_path(&project);
    std::fs::remove_file(&template_file).expect("remove template file");
    std::fs::create_dir(&template_file).expect("create template directory");
    let validate = h.template_validate(&project);
    assert!(codes_from_validate(&validate).contains(&"template_unsafe_path".to_owned()));
    let error = h.err(&with_project(&["project", "template", "show"], &project), "invalid_state");
    assert_eq!(error["error"]["context"]["kind"], "template_unsafe_path");
    std::fs::remove_dir(&template_file).expect("remove template directory");

    // Symlinked template file.
    let real_template = h.session.folder.join("real-template.json");
    std::fs::write(
        &real_template,
        serde_json::to_string(&json!({"schema": "ninocut.template/v1", "locked": []})).unwrap(),
    )
    .expect("write real template");
    if try_symlink_file(&real_template, &template_file) {
        let validate = h.template_validate(&project);
        assert!(codes_from_validate(&validate).contains(&"template_unsafe_path".to_owned()));
        let error = h.err(&with_project(&["project", "template", "show"], &project), "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "template_unsafe_path");
        std::fs::remove_file(&template_file).expect("remove template symlink");
    }

    // Restore a valid template for values-path checks.
    let valid_template = json!({
        "schema": "ninocut.template/v1",
        "slots": {"tone": {"type": "color", "default": "#ffffff", "target": {"node": "bg", "property": "fill"}}}
    });
    h.write_template(&project, &valid_template);
    let template_bytes = std::fs::read(&template_file).expect("read template");
    let valid_values = h.write_values("valid-values.json", &json!({"tone": "#000000"}));

    let oversized = h.write_raw_values("oversized-values.json", &vec![b' '; 256 * 1024 + 1]);
    let error = h.template_apply_err(&oversized, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_values_oversized");
    assert_eq!(error["error"]["context"]["max_bytes"], "262144");

    let bad_utf8 = h.write_raw_values("bad-utf8-values.json", &[0xff, 0xfe]);
    let error = h.template_apply_err(&bad_utf8, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_values_invalid_utf8");

    let values_dir = h.session.folder.join("values-dir");
    std::fs::create_dir_all(&values_dir).expect("create values dir");
    let error = h.template_apply_err(&values_dir, &project, "invalid_argument");
    assert_eq!(error["error"]["context"]["kind"], "template_values_invalid_input");

    let missing = h.session.folder.join("does-not-exist-values.json");
    let error = h.template_apply_err(&missing, &project, "not_found");
    assert_eq!(error["error"]["context"]["kind"], "template_values_not_found");

    let outside_dir = std::env::temp_dir().join(format!(
        "ninocut-m39-outside-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&outside_dir).expect("create outside dir");
    let outside = outside_dir.join("values.json");
    std::fs::write(&outside, b"{\"tone\":\"#000000\"}").expect("write outside values");
    let error = h.template_apply_err(&outside, &project, "invalid_state");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("outside the session folder"));
    let _ = std::fs::remove_dir_all(&outside_dir);

    let symlink_values = h.session.folder.join("values-link.json");
    if try_symlink_file(&valid_values, &symlink_values) {
        let error = h.template_apply_err(&symlink_values, &project, "invalid_state");
        assert_eq!(error["error"]["context"]["kind"], "template_values_unsafe_path");
        std::fs::remove_file(&symlink_values).expect("remove values symlink");
    }

    assert_eq!(std::fs::read(&project).expect("read project"), project_before);
    assert_eq!(std::fs::read(&template_file).expect("read template"), template_bytes);
}

#[test]
fn context_and_doctor_report_template_summary_and_diagnostics() {
    let h = Harness::new("m39-template-context");
    let project = h.project("TemplateContext");
    h.create_node(&project, "rect", "bg", &["--size", "20,20"]);
    h.create_node(&project, "text", "title", &["--content", "Hello", "--font-size", "16"]);
    let template = json!({
        "schema": "ninocut.template/v1",
        "id": "ctx-template",
        "name": "Context Template",
        "slots": {
            "content": {"type": "text", "default": "Hi", "target": {"node": "title", "property": "content"}}
        },
        "locked": ["bg"]
    });
    let template_file = h.write_template(&project, &template);
    let template_bytes = std::fs::read(&template_file).expect("read template");

    let context = h.ok(&with_project(&["project", "context"], &project));
    let summary = &context["template"];
    assert_eq!(summary["present"], true);
    assert_eq!(summary["valid"], true);
    assert_eq!(summary["status"], "valid");
    assert_eq!(summary["id"], "ctx-template");
    assert_eq!(summary["name"], "Context Template");
    assert_eq!(summary["slot_count"], 1);
    assert_eq!(summary["locked_count"], 1);
    assert_eq!(summary["locked_entry_count"], 1);
    assert_eq!(summary["locked_property_count"], 0);
    assert_eq!(summary["errors"].as_array().expect("errors").len(), 0);
    assert_eq!(summary["errors_truncated"], false);
    assert!(codes_from_context(&context)
        .iter()
        .all(|code| !code.starts_with("template_") && !code.starts_with("slot_") && !code.starts_with("lock_")));

    let doctor = h.ok(&with_project(&["project", "doctor"], &project));
    assert!(codes_from_doctor(&doctor)
        .iter()
        .all(|code| !code.starts_with("template_") && !code.starts_with("slot_") && !code.starts_with("lock_")));
    assert_eq!(doctor["limits"]["max_template_json_bytes"], 262144);

    // Invalid binding appears in context diagnostics and doctor issues.
    let invalid = json!({
        "schema": "ninocut.template/v1",
        "slots": {
            "bad": {"type": "text", "target": {"node": "missing-node", "property": "content"}}
        }
    });
    h.write_template(&project, &invalid);
    let invalid_bytes = std::fs::read(&template_file).expect("read template");
    let context = h.ok(&with_project(&["project", "context"], &project));
    let summary = &context["template"];
    assert_eq!(summary["present"], true);
    assert_eq!(summary["valid"], false);
    assert_eq!(summary["status"], "invalid");
    assert_eq!(summary["errors"].as_array().expect("errors").len(), 1);
    assert_eq!(summary["errors"][0]["code"], "slot_target_missing");
    assert!(codes_from_context(&context).contains(&"slot_target_missing".to_owned()));
    let doctor = h.ok(&with_project(&["project", "doctor"], &project));
    let issue = doctor["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .find(|issue| issue["code"] == "slot_target_missing")
        .expect("doctor template issue");
    assert_eq!(issue["severity"], "error");
    assert_eq!(issue["path"], template_file.display().to_string());
    assert!(issue["suggested_action"]
        .as_str()
        .unwrap_or("")
        .contains(".ninocut/template.json"));
    let doctor_fixed = h.ok(&with_project(&["project", "doctor", "--apply-safe"], &project));
    assert!(doctor_fixed["summary"]["errors"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(std::fs::read(&template_file).expect("read template"), invalid_bytes);

    // Bounded diagnostics: 40 unknown root fields truncate to 32 issues.
    let mut root = serde_json::Map::new();
    root.insert("schema".to_owned(), json!("ninocut.template/v1"));
    for index in 0..40 {
        root.insert(format!("unknown_{index:02}"), json!(true));
    }
    h.write_template(&project, &Value::Object(root));
    let context = h.ok(&with_project(&["project", "context"], &project));
    let summary = &context["template"];
    assert_eq!(summary["valid"], false);
    assert_eq!(summary["errors"].as_array().expect("errors").len(), 32);
    assert_eq!(summary["errors_truncated"], true);
    let validate = h.template_validate(&project);
    assert_eq!(validate["valid"], false);
    assert_eq!(validate["errors"], 32);
    assert_eq!(validate["errors_truncated"], true);

    // Malformed JSON is reported by doctor too.
    h.write_raw_template(&project, b"{bad");
    let doctor = h.ok(&with_project(&["project", "doctor"], &project));
    let issue = doctor["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .find(|issue| issue["code"] == "template_invalid_json")
        .expect("doctor malformed template issue");
    assert_eq!(issue["severity"], "error");
    let template_bytes_after = std::fs::read(&template_file).expect("read template");
    assert_eq!(template_bytes_after, b"{bad");
    assert_ne!(std::fs::read(&template_file).expect("read template"), template_bytes);
}

#[test]
fn capabilities_help_and_human_output_expose_template_commands() {
    let h = Harness::new("m39-template-cap");
    let validate = h.ok(&sv(&["capabilities", "project.template.validate"]));
    let validate = &validate.as_array().expect("capabilities")[0];
    assert_eq!(validate["command"], "project.template.validate");
    assert_eq!(validate["implemented"], true);
    assert_eq!(validate["requires_session"], true);
    assert_eq!(validate["mutating"], false);
    assert!(validate["summary"].as_str().unwrap_or("").contains("template"));
    assert!(validate["flags"]
        .as_array()
        .expect("flags")
        .iter()
        .any(|flag| flag["long"] == "project"));

    let show = h.ok(&sv(&["capabilities", "project.template.show"]));
    let show = &show.as_array().expect("capabilities")[0];
    assert_eq!(show["mutating"], false);
    assert_eq!(show["implemented"], true);

    let apply = h.ok(&sv(&["capabilities", "project.template.apply"]));
    let apply = &apply.as_array().expect("capabilities")[0];
    assert_eq!(apply["command"], "project.template.apply");
    assert_eq!(apply["implemented"], true);
    assert_eq!(apply["requires_session"], true);
    assert_eq!(apply["mutating"], true);
    let flags = apply["flags"].as_array().expect("flags");
    let values_flag = flags
        .iter()
        .find(|flag| flag["long"] == "values")
        .expect("--values flag");
    assert_eq!(values_flag["required"], true);
    assert_eq!(values_flag["takes_value"], true);
    let dry_run_flag = flags
        .iter()
        .find(|flag| flag["long"] == "dry-run")
        .expect("--dry-run flag");
    assert_eq!(dry_run_flag["takes_value"], false);
    assert!(flags.iter().any(|flag| flag["long"] == "project"));

    let all = h.ok(&sv(&["capabilities"]));
    for command in [
        "project.template.validate",
        "project.template.show",
        "project.template.apply",
    ] {
        assert!(all
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|entry| entry["command"] == command && entry["implemented"] == true));
    }

    let help = h
        .session
        .command()
        .args(["project", "template", "--help"])
        .output()
        .expect("template help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    for needle in ["validate", "show", "apply", "template.json"] {
        assert!(text.contains(needle), "template help missing {needle}: {text}");
    }
    let apply_help = h
        .session
        .command()
        .args(["project", "template", "apply", "--help"])
        .output()
        .expect("template apply help");
    assert!(apply_help.status.success());
    let text = String::from_utf8_lossy(&apply_help.stdout);
    for needle in ["--values", "--dry-run", "--project"] {
        assert!(text.contains(needle), "apply help missing {needle}: {text}");
    }

    let project = h.project("TemplateHuman");
    h.create_node(&project, "rect", "bg", &["--size", "20,20"]);
    h.write_template(
        &project,
        &json!({
            "schema": "ninocut.template/v1",
            "slots": {"tone": {"type": "color", "default": "#ffffff", "target": {"node": "bg", "property": "fill"}}}
        }),
    );
    let values = h.write_values("human-values.json", &json!({"tone": "#123456"}));
    let validate_human = h.human(&with_project(&["project", "template", "validate"], &project));
    assert!(validate_human.status.success());
    assert!(validate_human.stderr.is_empty());
    let text = String::from_utf8_lossy(&validate_human.stdout);
    assert!(text.contains("template") && text.contains("valid"), "{text}");
    let show_human = h.human(&with_project(&["project", "template", "show"], &project));
    assert!(show_human.status.success());
    let text = String::from_utf8_lossy(&show_human.stdout);
    assert!(text.contains("slot `tone`"), "{text}");
    let dry_human = h.human(&with_project(
        &[
            "project",
            "template",
            "apply",
            "--values",
            values.to_str().expect("values UTF-8"),
            "--dry-run",
        ],
        &project,
    ));
    assert!(dry_human.status.success());
    let text = String::from_utf8_lossy(&dry_human.stdout);
    assert!(text.contains("dry-run"), "{text}");
    let apply_human = h.human(&with_project(
        &[
            "project",
            "template",
            "apply",
            "--values",
            values.to_str().expect("values UTF-8"),
        ],
        &project,
    ));
    assert!(apply_human.status.success());
    assert!(apply_human.stderr.is_empty());
    let text = String::from_utf8_lossy(&apply_human.stdout);
    assert!(text.contains("template applied"), "{text}");
}
