//! Issue #16 regression coverage for CLI help metadata, radial gradient
//! angle rejection, and path bbox normalization/positioning docs behavior.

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

fn flag<'a>(entry: &'a Value, long: &str) -> &'a Value {
    entry["flags"]
        .as_array()
        .unwrap_or_else(|| panic!("capability flags missing: {entry}"))
        .iter()
        .find(|flag| flag["long"] == long)
        .unwrap_or_else(|| panic!("capability flag --{long} missing: {entry}"))
}

#[test]
fn capability_help_lists_all_node_kinds_effect_types_and_gradient_angle_scope() {
    let harness = Harness::new("cap-help");
    let commands = harness.ok(&sv(&["capabilities"]));
    let commands = commands.as_array().expect("capabilities array");
    let create = commands
        .iter()
        .find(|entry| entry["command"] == "node.create")
        .expect("node.create capability");
    let kind_help = flag(create, "kind")["help"].as_str().expect("kind help");
    for kind in ["group", "rect", "ellipse", "image", "text", "video", "html", "mesh3d", "path"] {
        assert!(kind_help.contains(kind), "node.create --kind help missing {kind}: {kind_help}");
    }
    let commands_help = flag(create, "commands")["help"]
        .as_str()
        .expect("commands help");
    assert!(
        commands_help.contains("normalized") && commands_help.contains("bounding"),
        "node.create --commands help must document bbox normalization: {commands_help}"
    );
    let angle_help = flag(create, "fill-gradient-angle")["help"]
        .as_str()
        .expect("fill-gradient-angle help");
    assert!(angle_help.contains("linear"), "{angle_help}");
    assert!(angle_help.contains("radial"), "{angle_help}");
    let stroke_angle_help = flag(create, "stroke-gradient-angle")["help"]
        .as_str()
        .expect("stroke-gradient-angle help");
    assert!(stroke_angle_help.contains("linear"), "{stroke_angle_help}");
    assert!(stroke_angle_help.contains("radial"), "{stroke_angle_help}");

    let effect_add = commands
        .iter()
        .find(|entry| entry["command"] == "node.effect.add")
        .expect("node.effect.add capability");
    let type_help = flag(effect_add, "type")["help"].as_str().expect("type help");
    for effect_type in ["blur", "shadow", "color_adjust", "glow"] {
        assert!(
            type_help.contains(effect_type),
            "node.effect.add --type help missing {effect_type}: {type_help}"
        );
    }
    let summary = effect_add["summary"].as_str().expect("effect summary");
    for effect_type in ["blur", "shadow", "color_adjust", "glow"] {
        assert!(
            summary.contains(effect_type),
            "node.effect.add summary missing {effect_type}: {summary}"
        );
    }
}

#[test]
fn radial_gradient_angle_error_names_the_linear_only_flag() {
    let harness = Harness::new("radial-angle");
    let project = harness.project("RadialAngle");
    let error = harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "rect", "--id", "bg", "--size", "400,200",
                "--position", "200,100", "--anchor", "0.5,0.5", "--anchor-mode", "pivot",
                "--fill-gradient-kind", "radial", "--fill-gradient-angle", "0",
                "--fill-gradient-stop", "#ffffff@0", "--fill-gradient-stop", "#d3e6df@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
    let message = error["error"]["message"].as_str().expect("error message");
    assert!(
        message.contains("--fill-gradient-angle applies only to linear gradients"),
        "unclear radial angle error: {message}"
    );
    harness.err(
        &with_project(
            &[
                "node", "create", "--kind", "rect", "--id", "bgs", "--size", "400,200",
                "--stroke-gradient-kind", "radial", "--stroke-gradient-angle", "45",
                "--stroke-gradient-width", "2", "--stroke-gradient-stop", "#ffffff@0",
                "--stroke-gradient-stop", "#000000@1",
            ],
            &project,
        ),
        "invalid_argument",
    );
}

#[test]
fn path_geometry_normalizes_to_own_bbox_and_positions_via_pivot() {
    let harness = Harness::new("path-bbox");
    let project = harness.project("PathBBox");
    let polygon = r#"[{"cmd":"move_to","to":{"x":300,"y":1080}},{"cmd":"line_to","to":{"x":950,"y":60}},{"cmd":"line_to","to":{"x":1920,"y":700}},{"cmd":"line_to","to":{"x":1920,"y":1080}},{"cmd":"close"}]"#;
    let anchored_at_min = harness.ok(&with_project(
        &[
            "node", "create", "--kind", "path", "--id", "finMain", "--commands", polygon,
            "--closed", "true", "--fill", "#000000", "--anchor", "0,0",
            "--anchor-mode", "pivot", "--position", "0,0",
        ],
        &project,
    ));
    assert_eq!(anchored_at_min["node"]["kind"], "path");
    let bounds = harness.ok(&with_project(&["node", "bounds", "finMain"], &project));
    assert_eq!(bounds["local_bounds"]["x"], 0.0);
    assert_eq!(bounds["local_bounds"]["y"], 0.0);
    assert_eq!(bounds["local_bounds"]["width"], 1620.0);
    assert_eq!(bounds["local_bounds"]["height"], 1020.0);
    assert_eq!(bounds["world_bounds"]["x"], 0.0);
    assert_eq!(bounds["world_bounds"]["y"], 0.0);

    // Documented positioning example: position = bbox_min + anchor * bbox_size
    // keeps the polygon at its original shared design-box coordinates.
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "path", "--id", "finPlaced", "--commands", polygon,
            "--closed", "true", "--fill", "#000000", "--anchor", "0.5,0.5",
            "--anchor-mode", "pivot", "--position", "1110,570",
        ],
        &project,
    ));
    let placed = harness.ok(&with_project(&["node", "bounds", "finPlaced"], &project));
    assert_eq!(placed["local_bounds"]["x"], -810.0);
    assert_eq!(placed["local_bounds"]["y"], -510.0);
    assert_eq!(placed["local_bounds"]["width"], 1620.0);
    assert_eq!(placed["local_bounds"]["height"], 1020.0);
    assert_eq!(placed["world_bounds"]["x"], 300.0);
    assert_eq!(placed["world_bounds"]["y"], 60.0);
    assert_eq!(placed["world_bounds"]["width"], 1620.0);
    assert_eq!(placed["world_bounds"]["height"], 1020.0);
}
