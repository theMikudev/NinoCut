//! Integration coverage for ADR 0035 node/layer plugin effects.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_plugins::PluginRegistry;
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
        let plugins = root.join("plugins");
        Self {
            session,
            root,
            plugins,
        }
    }

    fn run(&self, args: &[String]) -> Output {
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
        let output = self.run(args);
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
        assert_eq!(value["ok"], true, "unexpected failure envelope: {value}");
        value["data"].clone()
    }

    fn err(&self, args: &[String], expected_code: &str) -> Value {
        let (output, value) = self.parse(args);
        assert!(
            !output.status.success(),
            "command unexpectedly succeeded: {args:?}\n{value}"
        );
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

    fn install(&self, name: &str, manifest: Value, wasm: &[u8]) {
        let source = self.root.join("sources").join(name);
        std::fs::create_dir_all(&source).expect("create plugin source");
        std::fs::write(source.join("plugin.wasm"), wasm).expect("write wasm");
        std::fs::write(
            source.join("marketplace.json"),
            serde_json::to_string_pretty(&manifest).expect("manifest JSON"),
        )
        .expect("write manifest");
        PluginRegistry::new(self.plugins.clone())
            .expect("open registry")
            .install_local(&source, Some("1.0.0"))
            .expect("install plugin");
    }

    fn install_wat(&self, name: &str, manifest: Value, wat_source: &str) {
        let wasm = wat::parse_str(wat_source).expect("compile test plugin WAT");
        self.install(name, manifest, &wasm);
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

fn plugin_manifest(id: &str) -> Value {
    json!({
        "schema": "ninocut.plugin/v2",
        "id": id,
        "name": id,
        "type": "effect",
        "effect": {
            "name": id,
            "params": [
                { "name": "mask", "type": "float", "default": 0.0, "min": 0.0, "max": 255.0 }
            ]
        }
    })
}

const TINT_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32) (local $mask i32)
    (local.set $mask (i32.const 0))
    (if (i32.ge_u (local.get $params_len) (i32.const 4))
      (then
        (local.set $mask (i32.and (i32.trunc_f32_s (f32.load (local.get $params))) (i32.const 255)))))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8 (i32.add (local.get $out) (local.get $index))
          (i32.xor (i32.load8_u (i32.add (local.get $input) (local.get $index))) (local.get $mask)))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (i32.xor (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 1)))) (local.get $mask)))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (i32.xor (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 2)))) (local.get $mask)))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
          (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 3)))))
        (local.set $index (i32.add (local.get $index) (i32.const 4)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

const FILL_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32)
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8 (i32.add (local.get $out) (local.get $index)) (i32.const 255))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1))) (i32.const 0))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2))) (i32.const 255))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3))) (i32.const 255))
        (local.set $index (i32.add (local.get $index) (i32.const 4)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

const COUNTER_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (global $counter (mut i32) (i32.const 0))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $width i32) (local $height i32) (local $len i32)
    (local $out i32) (local $index i32) (local $value i32)
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (global.set $counter (i32.add (global.get $counter) (i32.const 1)))
    (local.set $value (i32.mul (global.get $counter) (i32.const 40)))
    (local.set $len (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8 (i32.add (local.get $out) (local.get $index)) (local.get $value))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1))) (i32.const 0))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2))) (i32.const 0))
        (i32.store8 (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3))) (i32.const 255))
        (local.set $index (i32.add (local.get $index) (i32.const 4)))
        (br $loop)))
    (i32.store (i32.const 0) (i32.const 0))
    (i32.store (i32.const 4) (local.get $out))
    (i32.store (i32.const 8) (local.get $len))
    (i32.store (i32.const 12) (local.get $width))
    (i32.store (i32.const 16) (local.get $height))
    (i32.store (i32.const 20) (i32.const 0))
    (i32.store (i32.const 24) (i32.const 0))
    (i32.store (i32.const 28) (i32.const 0))
    (i32.store (i32.const 32) (i32.const 0))
    (i32.store (i32.const 36) (i32.const 0))
    (i32.const 0)))
"#;

const FUEL_LOOP_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param i32 i32 i32 i32 i32 i32)
    (result i32)
    (loop $spin (br $spin))
    (i32.const 0)))
"#;

fn create_rect_project(
    harness: &Harness,
    name: &str,
    width: f32,
    height: f32,
    background: &str,
) -> PathBuf {
    let project = harness.project(name);
    let size = format!("{width},{height}");
    let width_text = width.to_string();
    let height_text = height.to_string();
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "box", "--size", size.as_str(), "--fill", "#ff0000"],
        &project,
    ));
    harness.ok(&with_project(
        &["project", "update", "--width", width_text.as_str(), "--height", height_text.as_str(), "--background", background],
        &project,
    ));
    project
}

#[test]
fn node_plugin_effect_crud_capabilities_and_query_include_plugin_effects() {
    let harness = Harness::new("node-plugin-crud");
    let capabilities = harness.ok(&sv(&["capabilities"]));
    let capabilities = capabilities.as_array().expect("capabilities array");
    for name in [
        "node.plugin-effect.add",
        "node.plugin-effect.update",
        "node.plugin-effect.remove",
        "node.plugin-effect.list",
    ] {
        let entry = capabilities
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"));
        assert_eq!(entry["implemented"], true, "{name} must be implemented");
    }

    let project = harness.project("CRUD");
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "10,10", "--fill", "#ff0000"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "plain", "--size", "10,10", "--fill", "#00ff00"],
        &project,
    ));

    // Invalid arguments.
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "missing", "--plugin", "com.example.tint"], &project),
        "not_found",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "box", "--plugin", "../bad"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint", "--params", "[1]"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint", "--params", "not-json"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint", "--padding", "-1"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint", "--padding", "1024.5"], &project),
        "invalid_argument",
    );

    // Add two effects, including null params normalization and defaults.
    let added = harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.tint",
            "--params", r#"{"mask":255}"#, "--padding", "3.5", "--enabled", "true",
        ],
        &project,
    ));
    assert_eq!(added["node"], "box");
    assert_eq!(added["index"], 0);
    assert_eq!(added["plugin_effect"]["plugin"], "com.example.tint");
    assert_eq!(added["plugin_effect"]["params"]["mask"], 255);
    assert_eq!(added["plugin_effect"]["enabled"], true);
    assert_eq!(added["plugin_effect"]["padding"], 3.5);
    assert_eq!(added["count"], 1);
    assert_eq!(added["plugin_effects"].as_array().unwrap().len(), 1);
    assert_eq!(added["session"], harness.session.id);

    let added_second = harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.two",
            "--params", "null", "--enabled", "false",
        ],
        &project,
    ));
    assert_eq!(added_second["index"], 1);
    assert_eq!(added_second["count"], 2);
    assert_eq!(added_second["plugin_effect"]["plugin"], "com.example.two");
    assert_eq!(added_second["plugin_effect"]["params"], json!({}));
    assert_eq!(added_second["plugin_effect"]["enabled"], false);
    assert_eq!(added_second["plugin_effect"]["padding"], 0.0);

    let listed = harness.ok(&with_project(&["node", "plugin-effect", "list", "box"], &project));
    assert_eq!(listed["node"], "box");
    assert_eq!(listed["count"], 2);
    assert_eq!(listed["plugin_effects"].as_array().unwrap().len(), 2);
    assert_eq!(listed["plugin_effects"][1]["plugin"], "com.example.two");

    let shown = harness.ok(&with_project(&["node", "show", "box"], &project));
    assert_eq!(shown["node"]["plugin_effects"].as_array().unwrap().len(), 2);
    let node_list = harness.ok(&with_project(&["node", "list"], &project));
    let listed_box = node_list["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "box")
        .unwrap();
    assert_eq!(listed_box["plugin_effects"].as_array().unwrap().len(), 2);

    let query = harness.ok(&with_project(&["node", "query", "--has-effects", "true"], &project));
    assert_eq!(query["count"], 1);
    assert_eq!(query["nodes"][0]["id"], "box");
    assert_eq!(query["nodes"][0]["has_effects"], true);
    let plain = harness.ok(&with_project(&["node", "query", "--name-contains", "plain"], &project));
    assert_eq!(plain["nodes"][0]["has_effects"], false);

    // Built-in node effect CRUD stays unchanged and counts as effects.
    harness.ok(&with_project(
        &["node", "effect", "add", "plain", "--type", "blur", "--radius", "1"],
        &project,
    ));
    let plain = harness.ok(&with_project(&["node", "query", "--name-contains", "plain"], &project));
    assert_eq!(plain["nodes"][0]["has_effects"], true);

    // Update, validation, and removal.
    harness.err(
        &with_project(&["node", "plugin-effect", "update", "box", "--index", "0"], &project),
        "invalid_argument",
    );
    harness.err(
        &with_project(&["node", "plugin-effect", "update", "box", "--index", "9", "--padding", "1"], &project),
        "not_found",
    );
    let updated = harness.ok(&with_project(
        &[
            "node", "plugin-effect", "update", "box", "--index", "0",
            "--plugin", "com.example.renamed", "--params", r#"{"mask":128}"#,
            "--enabled", "false", "--padding", "4",
        ],
        &project,
    ));
    assert_eq!(updated["index"], 0);
    assert_eq!(updated["plugin_effect"]["plugin"], "com.example.renamed");
    assert_eq!(updated["plugin_effect"]["params"]["mask"], 128);
    assert_eq!(updated["plugin_effect"]["enabled"], false);
    assert_eq!(updated["plugin_effect"]["padding"], 4.0);
    assert_eq!(updated["count"], 2);

    let removed = harness.ok(&with_project(
        &["node", "plugin-effect", "remove", "box", "--index", "1"],
        &project,
    ));
    assert_eq!(removed["index"], 1);
    assert_eq!(removed["plugin_effect"]["plugin"], "com.example.two");
    assert_eq!(removed["count"], 1);
    assert_eq!(removed["plugin_effects"].as_array().unwrap().len(), 1);
    harness.err(
        &with_project(&["node", "plugin-effect", "remove", "box", "--index", "5"], &project),
        "not_found",
    );

    // Persisted in the project document.
    let loaded = ninocut_engine::Project::load(&project).expect("reload project");
    let node = loaded.scene.node(&ninocut_core::NodeId::new("box").unwrap()).unwrap();
    assert_eq!(node.plugin_effects.len(), 1);
    assert_eq!(node.plugin_effects[0].plugin, "com.example.renamed");
    assert_eq!(node.plugin_effects[0].padding, 4.0);
}

#[test]
fn sdk_built_brightness_node_effect_modifies_only_its_node() {
    use ninocut_plugin_builder::builder::{build, BuildRequest};

    let harness = Harness::new("node-sdk-effect");
    let source = harness.root.join("brightness-source");
    std::fs::create_dir_all(&source).unwrap();
    let template = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/template");
    for name in ["marketplace.json", "README.md", "effect.ncut"] {
        std::fs::copy(template.join(name), source.join(name)).unwrap();
    }
    build(&BuildRequest {
        dir: source.clone(),
        out: None,
        check: false,
    })
    .expect("build SDK template plugin");
    let wasm = std::fs::read(source.join("plugin.wasm")).unwrap();
    harness.install("brightness", serde_json::from_str(&std::fs::read_to_string(source.join("marketplace.json")).unwrap()).unwrap(), &wasm);

    let project = harness.project("SDK Node Effect");
    harness.ok(&with_project(
        &["project", "update", "--width", "16", "--height", "8", "--background", "#000000"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "left", "--size", "8,8", "--fill", "#ff0000"],
        &project,
    ));
    harness.ok(&with_project(
        &["node", "create", "--kind", "rect", "--id", "right", "--size", "8,8", "--fill", "#00ff00", "--position", "8,0"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "left", "--plugin", "com.example.brightness",
            "--params", r#"{"brightness":0.2,"contrast":1.0}"#,
        ],
        &project,
    ));

    let output_path = harness.root.join("node-brightness.png");
    harness.ok(&[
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
    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    let left = frame.pixel(4, 4).unwrap();
    assert!(left[0] >= 250, "left red should stay bright: {left:?}");
    assert!((45..=60).contains(&left[1]), "unexpected left green: {left:?}");
    assert!((45..=60).contains(&left[2]), "unexpected left blue: {left:?}");
    assert_eq!(left[3], 255);
    let right = frame.pixel(12, 4).unwrap();
    assert_eq!(right, [0, 255, 0, 255], "right node must be unchanged");
}

#[test]
fn node_plugin_effect_padding_and_disabled_effects_render_correctly() {
    let harness = Harness::new("node-padding");
    harness.install_wat("fill", plugin_manifest("com.example.fill"), FILL_WAT);
    let project = harness.project("Padding");
    harness.ok(&with_project(
        &["project", "update", "--width", "8", "--height", "8", "--background", "#000000"],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "2,2",
            "--fill", "#ff0000", "--position", "2,2",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.fill",
            "--padding", "2",
        ],
        &project,
    ));
    let output_path = harness.root.join("padding.png");
    harness.ok(&[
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
    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    // Bounds (2..4, 2..4) expanded by padding 2 cover pixels 0..6 on both
    // axes; pixels outside that padded region stay background black.
    assert_eq!(frame.pixel(0, 0), Some([255, 0, 255, 255]));
    assert_eq!(frame.pixel(5, 5), Some([255, 0, 255, 255]));
    assert_eq!(frame.pixel(6, 5), Some([0, 0, 0, 255]));
    assert_eq!(frame.pixel(4, 6), Some([0, 0, 0, 255]));

    // A disabled effect referencing a missing plugin is skipped and does not
    // need a host on render or dry-run. Each session folder allows one
    // project, so this sub-case uses its own session.
    let disabled_harness = Harness::new("node-padding-disabled");
    let disabled_project =
        create_rect_project(&disabled_harness, "Disabled", 4.0, 4.0, "#000000");
    disabled_harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.missing",
            "--enabled", "false",
        ],
        &disabled_project,
    ));
    let disabled_output = disabled_harness.root.join("disabled.png");
    disabled_harness.ok(&[
        "render".to_owned(),
        "start".to_owned(),
        disabled_project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        disabled_output.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    let frame = ninocut_render::Frame::load_png(&disabled_output).unwrap();
    assert_eq!(frame.pixel(2, 2), Some([255, 0, 0, 255]));
    disabled_harness.ok(&[
        "render".to_owned(),
        "start".to_owned(),
        disabled_project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        disabled_harness.root.join("disabled-dry.png").to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
        "--dry-run".to_owned(),
    ]);
}

#[test]
fn dry_run_validates_node_plugins_and_params_with_typed_errors() {
    let harness = Harness::new("node-dry-run");
    let project = create_rect_project(&harness, "DryRun", 8.0, 8.0, "#000000");
    let dry_run_args = |extra: &[&str]| -> Vec<String> {
        let mut args = vec![
            "render".to_owned(),
            "start".to_owned(),
            project.to_string_lossy().into_owned(),
            "--output".to_owned(),
            harness.root.join("dry.png").to_string_lossy().into_owned(),
            "--frame".to_owned(),
            "0".to_owned(),
            "--backend".to_owned(),
            "cpu".to_owned(),
            "--dry-run".to_owned(),
        ];
        let _ = extra;
        args
    };

    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.missing"],
        &project,
    ));
    let missing = harness.err(&dry_run_args(&[]), "not_found");
    assert!(missing["error"]["message"]
        .as_str()
        .unwrap()
        .contains("com.example.missing"));

    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    harness.ok(&with_project(
        &["node", "plugin-effect", "update", "box", "--index", "0", "--plugin", "com.example.tint"],
        &project,
    ));
    let valid = harness.ok(&dry_run_args(&[]));
    assert_eq!(valid["dry_run"], true);

    // Invalid params typed error from manifest compilation.
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "update", "box", "--index", "0",
            "--params", r#"{"unknown":1}"#,
        ],
        &project,
    ));
    let invalid_params = harness.err(&dry_run_args(&[]), "invalid_argument");
    assert!(invalid_params["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown effect parameter"));
    harness.ok(&with_project(
        &["node", "plugin-effect", "update", "box", "--index", "0", "--params", r#"{"mask":255}"#],
        &project,
    ));

    // Disabled registry plugin.
    harness.install_wat("disabled", plugin_manifest("com.example.disabled"), TINT_WAT);
    PluginRegistry::new(harness.plugins.clone())
        .unwrap()
        .set_enabled("com.example.disabled", false)
        .unwrap();
    harness.ok(&with_project(
        &["node", "plugin-effect", "update", "box", "--index", "0", "--plugin", "com.example.disabled"],
        &project,
    ));
    let disabled = harness.err(&dry_run_args(&[]), "invalid_state");
    assert!(disabled["error"]["message"]
        .as_str()
        .unwrap()
        .contains("disabled"));

    // Audio plugin media is rejected as invalid_argument.
    let audio_manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.audio",
        "name": "Audio",
        "type": "effect",
        "effect": { "name": "Audio", "media": "audio", "params": [] }
    });
    harness.install("audio", audio_manifest, b"\0asm\x01\0\0\0");
    harness.ok(&with_project(
        &["node", "plugin-effect", "update", "box", "--index", "0", "--plugin", "com.example.audio"],
        &project,
    ));
    let audio = harness.err(&dry_run_args(&[]), "invalid_argument");
    assert!(audio["error"]["message"]
        .as_str()
        .unwrap()
        .contains("audio effect"));
}

#[test]
fn render_dry_run_reports_plugin_fuel_and_fuel_limit_override() {
    let harness = Harness::new("node-fuel");
    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    let v3_fuel_manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.counterfuel",
        "name": "Counter Fuel",
        "type": "effect",
        "effect": {
            "name": "Counter Fuel",
            "media": "image",
            "fuel_limit": 4_000_000_000u64,
            "params": [],
            "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
    });
    harness.install_wat("counterfuel", v3_fuel_manifest, COUNTER_WAT);

    let big = create_rect_project(&harness, "FuelBig", 1920.0, 1080.0, "#000000");
    let dry_run = |project: &Path, extra: &[&str]| -> Vec<String> {
        let mut args = vec![
            "render".to_owned(),
            "start".to_owned(),
            project.to_string_lossy().into_owned(),
            "--output".to_owned(),
            harness.root.join("fuel-dry.png").to_string_lossy().into_owned(),
            "--frame".to_owned(),
            "0".to_owned(),
            "--backend".to_owned(),
            "cpu".to_owned(),
            "--dry-run".to_owned(),
        ];
        args.extend(sv(extra));
        args
    };

    let plan = harness.ok(&dry_run(&big, &["--effect-plugin", "com.example.tint"]));
    assert_eq!(plan["dry_run"], true);
    let post = &plan["plugin_fuel"]["post_effect"];
    assert_eq!(post["plugin"], "com.example.tint");
    assert_eq!(post["source_width"], 1920);
    assert_eq!(post["source_height"], 1080);
    assert_eq!(post["fuel_limit_source"], "default");
    assert_eq!(post["base_fuel"], 200_000_000u64);
    assert_eq!(post["fuel_per_pixel"], 1024);
    assert_eq!(post["max_fuel"], 2_000_000_000u64);
    assert_eq!(post["estimated_per_call_fuel"], 2_000_000_000u64);
    assert!(post["manifest_fuel_limit"].is_null());
    assert!(post["cli_fuel_limit"].is_null());
    assert!(plan["plugin_fuel"]["audio_effect"].is_null());
    assert_eq!(plan["plugin_fuel"]["node_effects"], json!([]));

    let plan = harness.ok(&dry_run(
        &big,
        &[
            "--effect-plugin",
            "com.example.tint",
            "--effect-fuel-limit",
            "4000000000",
        ],
    ));
    let post = &plan["plugin_fuel"]["post_effect"];
    assert_eq!(post["fuel_limit_source"], "cli");
    assert_eq!(post["cli_fuel_limit"], 4_000_000_000u64);
    assert_eq!(post["max_fuel"], 4_000_000_000u64);
    assert_eq!(post["estimated_per_call_fuel"], 2_323_366_400u64);

    let plan = harness.ok(&dry_run(&big, &["--effect-plugin", "com.example.counterfuel"]));
    let post = &plan["plugin_fuel"]["post_effect"];
    assert_eq!(post["fuel_limit_source"], "manifest");
    assert_eq!(post["manifest_fuel_limit"], 4_000_000_000u64);
    assert_eq!(post["max_fuel"], 4_000_000_000u64);
    assert_eq!(post["estimated_per_call_fuel"], 2_323_366_400u64);

    let plan = harness.ok(&dry_run(
        &big,
        &[
            "--effect-plugin",
            "com.example.counterfuel",
            "--effect-fuel-limit",
            "1000000000",
        ],
    ));
    let post = &plan["plugin_fuel"]["post_effect"];
    assert_eq!(post["fuel_limit_source"], "cli");
    assert_eq!(post["manifest_fuel_limit"], 4_000_000_000u64);
    assert_eq!(post["cli_fuel_limit"], 1_000_000_000u64);
    assert_eq!(post["max_fuel"], 1_000_000_000u64);
    assert_eq!(post["estimated_per_call_fuel"], 1_000_000_000u64);

    let plan = harness.ok(&dry_run(
        &big,
        &[
            "--effect-plugin",
            "com.example.counterfuel",
            "--effect-fuel-limit",
            "5000000000",
        ],
    ));
    let post = &plan["plugin_fuel"]["post_effect"];
    assert_eq!(post["fuel_limit_source"], "cli");
    assert_eq!(post["max_fuel"], 5_000_000_000u64);
    assert_eq!(post["estimated_per_call_fuel"], 2_323_366_400u64);

    for invalid in ["0", "9999", "16000000001"] {
        let error = harness.err(
            &dry_run(
                &big,
                &[
                    "--effect-plugin",
                    "com.example.tint",
                    "--effect-fuel-limit",
                    invalid,
                ],
            ),
            "invalid_argument",
        );
        assert!(error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--effect-fuel-limit"));
    }

}

#[test]
fn render_dry_run_reports_node_plugin_fuel_estimate_and_override() {
    let harness = Harness::new("node-fuel-small");
    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    let v3_fuel_manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.counterfuel",
        "name": "Counter Fuel",
        "type": "effect",
        "effect": {
            "name": "Counter Fuel",
            "media": "image",
            "fuel_limit": 4_000_000_000u64,
            "params": [],
            "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
    });
    harness.install_wat("counterfuel", v3_fuel_manifest, COUNTER_WAT);
    let dry_run = |project: &Path, extra: &[&str]| -> Vec<String> {
        let mut args = vec![
            "render".to_owned(),
            "start".to_owned(),
            project.to_string_lossy().into_owned(),
            "--output".to_owned(),
            harness
                .root
                .join("fuel-dry-small.png")
                .to_string_lossy()
                .into_owned(),
            "--frame".to_owned(),
            "0".to_owned(),
            "--backend".to_owned(),
            "cpu".to_owned(),
            "--dry-run".to_owned(),
        ];
        args.extend(sv(extra));
        args
    };

    let small = create_rect_project(&harness, "FuelSmall", 8.0, 8.0, "#000000");
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.tint"],
        &small,
    ));
    let plan = harness.ok(&dry_run(&small, &[]));
    let nodes = plan["plugin_fuel"]["node_effects"]
        .as_array()
        .expect("node effects");
    assert_eq!(nodes.len(), 1);
    let node = &nodes[0];
    assert_eq!(node["node"], "box");
    assert_eq!(node["effect_index"], 0);
    assert_eq!(node["attachment_index"], 0);
    assert_eq!(node["plugin"], "com.example.tint");
    assert_eq!(node["basis"], "static_world_bounds");
    assert_eq!(node["certainty"], "static_estimate");
    assert_eq!(node["fuel_limit_source"], "default");
    assert_eq!(node["region_width"], 8);
    assert_eq!(node["region_height"], 8);
    assert_eq!(node["estimated_per_call_fuel"], 200_065_536u64);

    let plan = harness.ok(&dry_run(&small, &["--effect-fuel-limit", "500000"]));
    let node = &plan["plugin_fuel"]["node_effects"][0];
    assert_eq!(node["fuel_limit_source"], "cli");
    assert_eq!(node["base_fuel"], 500_000u64);
    assert_eq!(node["max_fuel"], 500_000u64);
    assert_eq!(node["estimated_per_call_fuel"], 500_000u64);

    harness.ok(&with_project(
        &[
            "node",
            "plugin-effect",
            "update",
            "box",
            "--index",
            "0",
            "--plugin",
            "com.example.counterfuel",
        ],
        &small,
    ));
    let plan = harness.ok(&dry_run(&small, &[]));
    let node = &plan["plugin_fuel"]["node_effects"][0];
    assert_eq!(node["fuel_limit_source"], "manifest");
    assert_eq!(node["manifest_fuel_limit"], 4_000_000_000u64);
    assert_eq!(node["max_fuel"], 4_000_000_000u64);
    assert_eq!(node["estimated_per_call_fuel"], 200_065_536u64);

    harness.ok(&with_project(
        &[
            "animation",
            "clip",
            "add",
            "box",
            "--id",
            "anim",
            "--duration-frames",
            "6",
        ],
        &small,
    ));
    harness.ok(&with_project(
        &[
            "animation",
            "channel",
            "add",
            "box",
            "anim",
            "--path",
            "transform.position",
            "--frame",
            "0",
            "--value",
            "0,0",
        ],
        &small,
    ));
    let plan = harness.ok(&dry_run(&small, &[]));
    let node = &plan["plugin_fuel"]["node_effects"][0];
    assert!(node["region_width"].is_null());
    assert!(node["region_height"].is_null());
    assert!(node["estimated_per_call_fuel"].is_null());
    assert_eq!(node["basis"], "animated_scene_unknown");
    assert_eq!(node["certainty"], "unknown");

    let bad_source = harness.root.join("sources").join("bad-fuel");
    std::fs::create_dir_all(&bad_source).unwrap();
    std::fs::write(bad_source.join("plugin.wasm"), b"\0asm\x01\0\0\0").unwrap();
    std::fs::write(
        bad_source.join("marketplace.json"),
        json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.badfuel",
            "name": "Bad Fuel",
            "type": "effect",
            "effect": {
                "name": "Bad Fuel",
                "media": "image",
                "fuel_limit": 0,
                "params": []
            }
        })
        .to_string(),
    )
    .unwrap();
    let bad_args = vec![
        "plugin".to_owned(),
        "install".to_owned(),
        bad_source.to_string_lossy().into_owned(),
        "--version".to_owned(),
        "1.0.0".to_owned(),
    ];
    let error = harness.err(&bad_args, "invalid_argument");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("effect.fuel_limit"));

    harness.install_wat("fuelloop", plugin_manifest("com.example.fuelloop"), FUEL_LOOP_WAT);
    harness.ok(&with_project(
        &[
            "node",
            "plugin-effect",
            "update",
            "box",
            "--index",
            "0",
            "--plugin",
            "com.example.fuelloop",
        ],
        &small,
    ));
    let capture_args = vec![
        "capture".to_owned(),
        "--project".to_owned(),
        small.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--output".to_owned(),
        harness.root.join("fuel-capture").to_string_lossy().into_owned(),
        "--fps".to_owned(),
        "30".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
        "--effect-fuel-limit".to_owned(),
        "500000".to_owned(),
    ];
    let error = harness.err(&capture_args, "invalid_argument");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("exhausted its fuel budget of 500000"),
        "unexpected fuel exhaustion message: {message}"
    );
}

#[test]
fn stateful_v3_plugin_preserves_guest_state_across_sequential_capture_frames() {
    let harness = Harness::new("node-stateful");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.counter",
        "name": "Counter",
        "type": "effect",
        "effect": {
            "name": "Counter",
            "media": "image",
            "params": [
                { "name": "step", "type": "float", "default": 1.0, "min": 0.0, "max": 10.0 }
            ],
            "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
    });
    harness.install_wat("counter", manifest, COUNTER_WAT);
    let project = create_rect_project(&harness, "Stateful", 4.0, 4.0, "#000000");
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.counter"],
        &project,
    ));
    let capture_dir = harness.root.join("stateful-capture");
    let summary = harness.ok(&[
        "capture".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--range".to_owned(),
        "0:3".to_owned(),
        "--output".to_owned(),
        capture_dir.to_string_lossy().into_owned(),
        "--fps".to_owned(),
        "30".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert_eq!(summary["count"], 3);
    let mut values = Vec::new();
    for frame_index in 0..3 {
        let path = capture_dir.join(format!("frame-{frame_index:06}.png"));
        let frame = ninocut_render::Frame::load_png(&path).unwrap();
        let pixel = frame.pixel(2, 2).unwrap();
        values.push(pixel[0]);
        assert_eq!(pixel[1], 0);
        assert_eq!(pixel[2], 0);
        assert_eq!(pixel[3], 255);
    }
    assert!((39..=41).contains(&values[0]), "frame 0 red: {values:?}");
    assert!((79..=81).contains(&values[1]), "frame 1 red: {values:?}");
    assert!((119..=121).contains(&values[2]), "frame 2 red: {values:?}");
}

#[test]
fn html_export_marks_plugin_effect_raster_fallback_and_errors_without_plugin() {
    let harness = Harness::new("node-html-export");
    let project = create_rect_project(&harness, "Export", 4.0, 4.0, "#000000");
    harness.ok(&with_project(
        &["node", "plugin-effect", "add", "box", "--plugin", "com.example.missing"],
        &project,
    ));
    let missing_html = harness.root.join("missing.html");
    harness.err(
        &[
            "project".to_owned(),
            "export-html".to_owned(),
            "--project".to_owned(),
            project.to_string_lossy().into_owned(),
            "--output".to_owned(),
            missing_html.to_string_lossy().into_owned(),
            "--frame".to_owned(),
            "0".to_owned(),
            "--backend".to_owned(),
            "cpu".to_owned(),
        ],
        "not_found",
    );

    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    harness.ok(&with_project(
        &["node", "plugin-effect", "update", "box", "--index", "0", "--plugin", "com.example.tint"],
        &project,
    ));
    let html_path = harness.root.join("export.html");
    let export = harness.ok(&[
        "project".to_owned(),
        "export-html".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        html_path.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert!(export["parity"]["raster_fallback"].as_u64().unwrap() >= 1);
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("effect.plugin"), "HTML metadata missing effect.plugin");
    assert!(html.contains("data-raster-source=\"ninocut\""));

    // Inspect and CPU render use the same host-aware path.
    let inspect = harness.ok(&[
        "inspect".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert_eq!(inspect["width"], 4);
}

#[test]
fn split_render_workers_load_their_own_plugin_host() {
    let harness = Harness::new("node-split");
    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    let project = create_rect_project(&harness, "Split", 4.0, 4.0, "#000000");
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.tint",
            "--params", r#"{"mask":255}"#,
        ],
        &project,
    ));
    let gif_path = harness.root.join("split.gif");
    let summary = harness.ok(&[
        "render".to_owned(),
        "start".to_owned(),
        project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        gif_path.to_string_lossy().into_owned(),
        "--frames".to_owned(),
        "0:4".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
        "--split".to_owned(),
        "2".to_owned(),
    ]);
    assert_eq!(summary["split_jobs"], 2);
    let bytes = std::fs::read(&gif_path).unwrap();
    let frames = ninocut_codec::decode_gif(&bytes).unwrap();
    assert_eq!(frames.len(), 4);
    for frame in &frames {
        let rgba = frame.rgba();
        assert!(rgba[0] < 16, "red should be XORed away: {rgba:?}");
        assert!(rgba[1] > 240 && rgba[2] > 240, "expected cyan: {rgba:?}");
        assert_eq!(rgba[3], 255);
    }
}


const M29_ANIMATE_SOURCE: &str = r#"
shader {
  let curve_value = curve_eval("curve", 0.5);
  let red_value = param("intensity") + param_r("tint") * 0.5 + curve_value * 0.1;
  let green_value = param_x("offset") * 0.5 + param_y("offset") * 0.5 + param_y("bias") * 0.25;
  let enabled_value = 0.0;
  if (param_bool("enabled")) {
    enabled_value = 0.75;
  }
  let blue_value = enabled_value + param_z("bias") * 0.2;
  r = clamp(red_value, 0.0, 1.0);
  g = clamp(green_value, 0.0, 1.0);
  b = clamp(blue_value, 0.0, 1.0);
  a = 1.0;
}
"#;

fn build_m29_animate_plugin(harness: &Harness) -> (Value, Vec<u8>) {
    use ninocut_plugin_builder::builder::{build, BuildRequest};

    let source = harness.root.join("m29-animate-source");
    std::fs::create_dir_all(&source).expect("create plugin source");
    std::fs::write(source.join("README.md"), "# M29 Animate\n").expect("write README");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.m29animate",
        "name": "M29 Animate",
        "type": "effect",
        "effect": {
            "name": "M29 Animate",
            "media": "image",
            "params": [
                { "name": "intensity", "type": "float", "default": 0.0, "min": 0.0, "max": 1.0 },
                { "name": "tint", "type": "color", "default": "#000000" },
                { "name": "offset", "type": "vec2", "default": [0.0, 0.0] },
                { "name": "bias", "type": "vec3", "default": [0.0, 0.0, 0.0] },
                { "name": "quad", "type": "vec4", "default": [0.0, 0.0, 0.0, 0.0] },
                { "name": "enabled", "type": "bool", "default": false },
                {
                    "name": "curve",
                    "type": "curve",
                    "default": [[0.0, 0.0], [0.5, 0.0], [1.0, 0.0]]
                }
            ],
            "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
    });
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).expect("manifest JSON"),
    )
    .expect("write manifest");
    std::fs::write(source.join("effect.ncut"), M29_ANIMATE_SOURCE).expect("write effect");
    build(&BuildRequest {
        dir: source.clone(),
        out: None,
        check: false,
    })
    .expect("build M29 animate plugin");
    let wasm = std::fs::read(source.join("plugin.wasm")).expect("read wasm");
    (manifest, wasm)
}

#[test]
fn keyframed_node_plugin_effect_params_change_frames_vectors_evaluate_and_html_metadata() {
    let harness = Harness::new("node-keyframes");
    let (manifest, wasm) = build_m29_animate_plugin(&harness);
    harness.install("m29animate", manifest, &wasm);

    let project = harness.project("Keyframes");
    harness.ok(&with_project(
        &[
            "project", "update", "--width", "8", "--height", "8", "--background", "#000000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill",
            "#ff0000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.m29animate",
            "--params",
            r##"{"intensity":0.0,"tint":"#000000","offset":[0,0],"bias":[0,0,0],"quad":[0,0,0,0],"enabled":false,"curve":[[0.0,0.0],[0.5,1.0],[1.0,0.0]]}"##,
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "anim", "--duration-frames", "6",
        ],
        &project,
    ));

    let scalar_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic.scalar:plugin_effect.0.intensity", "--frame", "0", "--value", "0.0",
        ],
        &project,
    ));
    assert_eq!(scalar_channel["path"], "generic.scalar:plugin_effect.0.intensity");
    assert_eq!(scalar_channel["channel"]["path"]["channel"], "generic_scalar");
    let color_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic.color:plugin_effect.0.tint", "--frame", "0", "--value", "#000000",
        ],
        &project,
    ));
    assert_eq!(color_channel["channel"]["path"]["channel"], "generic_color");
    let vec2_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic_vec2:plugin_effect.0.offset", "--frame", "0", "--value", "[0,0]",
        ],
        &project,
    ));
    assert_eq!(vec2_channel["path"], "generic.vec2:plugin_effect.0.offset");
    assert_eq!(vec2_channel["channel"]["path"]["channel"], "generic_vec2");
    assert_eq!(vec2_channel["channel"]["path"]["name"], "plugin_effect.0.offset");
    assert_eq!(vec2_channel["channel"]["path_text"], "generic.vec2:plugin_effect.0.offset");
    assert_eq!(vec2_channel["channel"]["keyframes"][0]["value"]["type"], "vec2");
    assert_eq!(vec2_channel["channel"]["keyframes"][0]["value"]["value"]["x"], 0.0);
    let vec3_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic-vec3:plugin_effect.0.bias", "--frame", "0", "--value", "0,0,0",
        ],
        &project,
    ));
    assert_eq!(vec3_channel["path"], "generic.vec3:plugin_effect.0.bias");
    assert_eq!(vec3_channel["channel"]["path"]["channel"], "generic_vec3");
    assert_eq!(vec3_channel["channel"]["path"]["name"], "plugin_effect.0.bias");
    assert_eq!(vec3_channel["channel"]["path_text"], "generic.vec3:plugin_effect.0.bias");
    assert_eq!(vec3_channel["channel"]["keyframes"][0]["value"]["type"], "vec3");
    let vec4_channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic-vec4:plugin_effect.0.quad", "--frame", "0", "--value", "[0,0,0,0]",
        ],
        &project,
    ));
    assert_eq!(vec4_channel["path"], "generic.vec4:plugin_effect.0.quad");
    assert_eq!(vec4_channel["channel"]["path"]["channel"], "generic_vec4");
    assert_eq!(vec4_channel["channel"]["path"]["name"], "plugin_effect.0.quad");
    assert_eq!(vec4_channel["channel"]["path_text"], "generic.vec4:plugin_effect.0.quad");
    assert_eq!(vec4_channel["channel"]["keyframes"][0]["value"]["type"], "vec4");
    assert_eq!(vec4_channel["channel"]["keyframes"][0]["value"]["value"]["w"], 0.0);
    harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic.bool:plugin_effect.0.enabled", "--frame", "0", "--value", "false",
        ],
        &project,
    ));

    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.scalar:plugin_effect.0.intensity", "--frame", "4", "--value", "1.0",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.color:plugin_effect.0.tint", "--frame", "4", "--value", "#ff0000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic_vec2:plugin_effect.0.offset", "--frame", "4", "--value", "[1,0]",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.vec3:plugin_effect.0.bias", "--frame", "4",
            "--value", "[0.2,0.4,0.6]",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.vec4:plugin_effect.0.quad", "--frame", "4",
            "--value", "[0.25,0.5,0.75,1.0]",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.bool:plugin_effect.0.enabled", "--frame", "4", "--value", "true",
        ],
        &project,
    ));

    let evaluated = harness.ok(&with_project(
        &["animation", "evaluate", "box", "--frame", "2"],
        &project,
    ));
    assert_eq!(evaluated["animated"], true);
    let values = evaluated["values"].as_object().expect("evaluated values");
    assert_eq!(
        values["generic.scalar:plugin_effect.0.intensity"]["type"],
        "scalar"
    );
    assert_eq!(
        values["generic.color:plugin_effect.0.tint"]["type"],
        "color"
    );
    assert_eq!(
        values["generic.bool:plugin_effect.0.enabled"]["type"],
        "bool"
    );
    assert_eq!(
        values["generic.vec2:plugin_effect.0.offset"]["type"],
        "vec2"
    );
    assert_eq!(
        values["generic.vec2:plugin_effect.0.offset"]["value"]["x"],
        0.5
    );
    assert_eq!(
        values["generic.vec2:plugin_effect.0.offset"]["value"]["y"],
        0.0
    );
    assert_eq!(
        values["generic.vec3:plugin_effect.0.bias"]["type"],
        "vec3"
    );
    let bias_z = values["generic.vec3:plugin_effect.0.bias"]["value"]["z"]
        .as_f64()
        .expect("bias z");
    assert!((bias_z - 0.3).abs() < 1.0e-5, "bias z was {bias_z}");
    assert_eq!(
        values["generic.vec4:plugin_effect.0.quad"]["type"],
        "vec4"
    );
    let quad = &values["generic.vec4:plugin_effect.0.quad"]["value"];
    for (component, expected) in [("x", 0.125), ("y", 0.25), ("z", 0.375), ("w", 0.5)] {
        let actual = quad[component].as_f64().expect("quad component");
        assert!(
            (actual - expected).abs() < 1.0e-5,
            "quad {component} was {actual}, expected {expected}"
        );
    }

    let capture_dir = harness.root.join("keyframe-capture");
    let summary = harness.ok(&[
        "capture".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--range".to_owned(),
        "0:5".to_owned(),
        "--output".to_owned(),
        capture_dir.to_string_lossy().into_owned(),
        "--fps".to_owned(),
        "30".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert_eq!(summary["count"], 5);
    let pixel_at = |frame_index: u64| -> [u8; 4] {
        let path = capture_dir.join(format!("frame-{frame_index:06}.png"));
        let frame = ninocut_render::Frame::load_png(&path).unwrap();
        frame.pixel(4, 4).unwrap()
    };
    let first = pixel_at(0);
    let middle = pixel_at(2);
    let last = pixel_at(4);
    assert!(
        (first[0] as i32 - 26).abs() <= 4,
        "frame 0 red should include the static curve value: {first:?}"
    );
    assert!(first[1] <= 2 && first[2] <= 2, "frame 0 pixel: {first:?}");
    assert_eq!(first[3], 255);
    assert!(
        (middle[0] as i32 - 217).abs() <= 6
            && (middle[1] as i32 - 77).abs() <= 6
            && (middle[2] as i32 - 15).abs() <= 4,
        "frame 2 pixel: {middle:?}"
    );
    assert_eq!(middle[3], 255);
    assert!(
        (last[0] as i32 - 255).abs() <= 4
            && (last[1] as i32 - 153).abs() <= 6
            && (last[2] as i32 - 222).abs() <= 6,
        "frame 4 pixel: {last:?}"
    );
    assert_eq!(last[3], 255);
    assert_ne!(first, middle);
    assert_ne!(middle, last);
    assert_ne!(first, last);

    let html_path = harness.root.join("keyframes.html");
    let export = harness.ok(&[
        "project".to_owned(),
        "export-html".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        html_path.to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "2".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert!(export["parity"]["raster_fallback"].as_u64().unwrap() >= 1);
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains(r#""property":"generic.vec2:plugin_effect.0.offset""#));
    assert!(html.contains(r#""property":"generic.vec3:plugin_effect.0.bias""#));
    assert!(html.contains(r#""channel":"generic_vec2""#));
    assert!(html.contains(r#""channel":"generic_vec3""#));
    assert!(html.contains(r#""property":"generic.vec4:plugin_effect.0.quad""#));
    assert!(html.contains(r#""channel":"generic_vec4""#));
}

#[test]
fn invalid_animated_node_plugin_param_fails_render_with_typed_node_error() {
    let harness = Harness::new("node-keyframes-invalid");
    let (manifest, wasm) = build_m29_animate_plugin(&harness);
    harness.install("m29animate", manifest, &wasm);
    let project = harness.project("InvalidKeyframe");
    harness.ok(&with_project(
        &[
            "project", "update", "--width", "8", "--height", "8", "--background", "#000000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill",
            "#ff0000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.m29animate",
            "--params", r#"{"intensity":0.0}"#,
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "anim", "--duration-frames", "6",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic.scalar:plugin_effect.0.intensity", "--frame", "0", "--value", "0.0",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "keyframe", "add", "box", "anim", "--path",
            "generic.scalar:plugin_effect.0.intensity", "--frame", "4", "--value", "5.0",
        ],
        &project,
    ));

    harness.ok(&[
        "render".to_owned(),
        "start".to_owned(),
        project.to_string_lossy().into_owned(),
        "--output".to_owned(),
        harness.root.join("dry.png").to_string_lossy().into_owned(),
        "--frame".to_owned(),
        "0".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
        "--dry-run".to_owned(),
    ]);
    let error = harness.err(
        &[
            "render".to_owned(),
            "start".to_owned(),
            project.to_string_lossy().into_owned(),
            "--output".to_owned(),
            harness.root.join("invalid.png").to_string_lossy().into_owned(),
            "--frame".to_owned(),
            "4".to_owned(),
            "--backend".to_owned(),
            "cpu".to_owned(),
        ],
        "invalid_argument",
    );
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("node `box`"), "message: {message}");
    assert!(message.contains("com.example.m29animate"), "message: {message}");
    assert!(message.contains("intensity"), "message: {message}");
}

const M31_VEC4_SOURCE: &str = r#"
shader {
  r = clamp(param_x("quad") + param_w("quad"), 0.0, 1.0);
  g = clamp(param_y("quad"), 0.0, 1.0);
  b = clamp(param_z("quad"), 0.0, 1.0);
  a = 1.0;
}
"#;

fn build_m31_vec4_plugin(harness: &Harness) -> (Value, Vec<u8>) {
    use ninocut_plugin_builder::builder::{build, BuildRequest};

    let source = harness.root.join("m31-vec4-source");
    std::fs::create_dir_all(&source).expect("create plugin source");
    std::fs::write(source.join("README.md"), "# M31 Vec4\n").expect("write README");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.m31vec4",
        "name": "M31 Vec4",
        "type": "effect",
        "effect": {
            "name": "M31 Vec4",
            "media": "image",
            "params": [
                { "name": "quad", "type": "vec4", "default": [0.0, 0.0, 0.0, 0.0] }
            ],
            "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
    });
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).expect("manifest JSON"),
    )
    .expect("write manifest");
    std::fs::write(source.join("effect.ncut"), M31_VEC4_SOURCE).expect("write effect");
    build(&BuildRequest {
        dir: source.clone(),
        out: None,
        check: false,
    })
    .expect("build M31 vec4 plugin");
    let wasm = std::fs::read(source.join("plugin.wasm")).expect("read wasm");
    (manifest, wasm)
}

#[test]
fn keyframed_vec4_node_plugin_param_reaches_wasm_and_changes_frames() {
    let harness = Harness::new("node-keyframes-vec4");
    let (manifest, wasm) = build_m31_vec4_plugin(&harness);
    harness.install("m31vec4", manifest, &wasm);

    let project = harness.project("Vec4Keyframes");
    harness.ok(&with_project(
        &[
            "project", "update", "--width", "8", "--height", "8", "--background", "#000000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill",
            "#ff0000",
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "box", "--plugin", "com.example.m31vec4",
            "--params", r#"{"quad":[0,0,0,0]}"#,
        ],
        &project,
    ));
    harness.ok(&with_project(
        &[
            "animation", "clip", "add", "box", "--id", "anim", "--duration-frames", "10",
        ],
        &project,
    ));
    let channel = harness.ok(&with_project(
        &[
            "animation", "channel", "add", "box", "anim", "--path",
            "generic.vec4:plugin_effect.0.quad", "--frame", "0", "--value", "[0,0,0,0]",
        ],
        &project,
    ));
    assert_eq!(channel["path"], "generic.vec4:plugin_effect.0.quad");
    assert_eq!(channel["channel"]["path"]["channel"], "generic_vec4");
    assert_eq!(channel["channel"]["keyframes"][0]["value"]["type"], "vec4");
    assert_eq!(
        channel["channel"]["keyframes"][0]["value"]["value"],
        json!({"x": 0.0, "y": 0.0, "z": 0.0, "w": 0.0})
    );

    for (frame, path, value) in [
        ("2", "generic_vec4:plugin_effect.0.quad", "[1,0,0,0]"),
        ("4", "generic.vec4:plugin_effect.0.quad", "0,1,0,0"),
        ("6", "generic-vec4:plugin_effect.0.quad", "[0,0,1,0]"),
        ("8", "generic.vec4:plugin_effect.0.quad", "0,0,0,1"),
    ] {
        harness.ok(&with_project(
            &[
                "animation", "keyframe", "add", "box", "anim", "--path", path, "--frame", frame,
                "--value", value,
            ],
            &project,
        ));
    }

    let evaluated = harness.ok(&with_project(
        &[
            "animation", "evaluate", "box", "--frame", "4", "--path",
            "generic.vec4:plugin_effect.0.quad",
        ],
        &project,
    ));
    assert_eq!(evaluated["animated"], true);
    assert_eq!(evaluated["path"], "generic.vec4:plugin_effect.0.quad");
    let values = evaluated["values"].as_object().expect("evaluated values");
    assert_eq!(values.len(), 1);
    let value = &values["generic.vec4:plugin_effect.0.quad"];
    assert_eq!(value["type"], "vec4");
    assert_eq!(
        value["value"],
        json!({"x": 0.0, "y": 1.0, "z": 0.0, "w": 0.0})
    );

    let invalid_length = harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "anim", "--path",
                "generic.vec4:plugin_effect.0.other", "--frame", "0", "--value", "[1,2,3]",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(invalid_length["error"]["message"]
        .as_str()
        .unwrap()
        .contains("x,y,z,w"));
    let invalid_number = harness.err(
        &with_project(
            &[
                "animation", "channel", "add", "box", "anim", "--path",
                "generic.vec4:plugin_effect.0.other", "--frame", "0",
                "--value", "[1,2,NaN,4]",
            ],
            &project,
        ),
        "invalid_argument",
    );
    assert!(invalid_number["error"]["message"]
        .as_str()
        .unwrap()
        .contains("finite numbers"));

    let capture_dir = harness.root.join("vec4-capture");
    let summary = harness.ok(&[
        "capture".to_owned(),
        "--project".to_owned(),
        project.to_string_lossy().into_owned(),
        "--range".to_owned(),
        "0:9".to_owned(),
        "--output".to_owned(),
        capture_dir.to_string_lossy().into_owned(),
        "--fps".to_owned(),
        "30".to_owned(),
        "--backend".to_owned(),
        "cpu".to_owned(),
    ]);
    assert_eq!(summary["count"], 9);
    let pixel_at = |frame_index: u64| -> [u8; 4] {
        let path = capture_dir.join(format!("frame-{frame_index:06}.png"));
        let frame = ninocut_render::Frame::load_png(&path).unwrap();
        frame.pixel(4, 4).unwrap()
    };
    assert_eq!(pixel_at(0), [0, 0, 0, 255]);
    assert_eq!(pixel_at(2), [255, 0, 0, 255]);
    assert_eq!(pixel_at(4), [0, 255, 0, 255]);
    assert_eq!(pixel_at(6), [0, 0, 255, 255]);
    assert_eq!(pixel_at(8), [255, 0, 0, 255]);
}

#[test]
fn repeated_node_plugin_attachments_render_from_cached_host_modules() {
    let harness = Harness::new("node-repeat");
    harness.install_wat("tint", plugin_manifest("com.example.tint"), TINT_WAT);
    let project = harness.project("Repeat");
    harness.ok(&with_project(
        &[
            "project", "update", "--width", "15", "--height", "5", "--background",
            "#000000",
        ],
        &project,
    ));
    for (id, x) in [("left", 0), ("middle", 5), ("right", 10)] {
        let position = format!("{x},0");
        harness.ok(&with_project(
            &[
                "node", "create", "--kind", "rect", "--id", id, "--size", "5,5",
                "--fill", "#ff0000", "--position", position.as_str(), "--anchor", "0,0",
                "--anchor-mode", "pivot",
            ],
            &project,
        ));
        harness.ok(&with_project(
            &[
                "node", "plugin-effect", "add", id, "--plugin", "com.example.tint",
                "--params", r#"{"mask":255}"#,
            ],
            &project,
        ));
    }
    // A second attachment of the same plugin on one node gets its own
    // instance while reusing the compiled module and registry validation.
    harness.ok(&with_project(
        &[
            "node", "plugin-effect", "add", "middle", "--plugin", "com.example.tint",
            "--params", r#"{"mask":0}"#,
        ],
        &project,
    ));
    let listed = harness.ok(&with_project(&["node", "plugin-effect", "list", "middle"], &project));
    assert_eq!(listed["count"], 2);

    let output_path = harness.root.join("repeat.png");
    harness.ok(&[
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
    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    for x in [2, 7, 12] {
        assert_eq!(frame.pixel(x, 2), Some([0, 255, 255, 255]), "pixel x={x}");
    }
}
