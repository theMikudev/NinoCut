mod common;

const EFFECT_WAT: &str = r#"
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
    (local $out i32) (local $index i32) (local $mask i32) (local $number i32)
    (local.set $mask (i32.const 0))
    (if (i32.ge_u (local.get $params_len) (i32.const 4))
      (then
        (local.set $number (i32.trunc_f32_s (f32.load (local.get $params))))
        (local.set $mask (i32.and (local.get $number) (i32.const 255))))
      (else
        (if (i32.gt_u (local.get $params_len) (i32.const 0))
          (then (local.set $mask (i32.load8_u (local.get $params)))))))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (local.get $index)))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 1))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 2))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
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

use ninocut_core::{Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_plugins::{
    EffectMetadata, EffectParam, PluginManifest, PluginRegistry, PLUGIN_SCHEMA,
};
use ninocut_render::Frame;
use ninocut_scene::Node;

fn render_effect_with_plugin(
    project_path: &std::path::Path,
    output_path: &std::path::Path,
    plugin_root: &std::path::Path,
    session: &common::TestSession,
    plugin_id: &str,
    params: &str,
) {
    let output = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", plugin_root)
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            output_path.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--effect-plugin",
            plugin_id,
            "--effect-params",
            params,
            "--json",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("render with effect");
    assert!(
        output.status.success(),
        "effect render failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn render_effect(
    project_path: &std::path::Path,
    output_path: &std::path::Path,
    plugin_root: &std::path::Path,
    session: &common::TestSession,
    params: &str,
) {
    render_effect_with_plugin(
        project_path,
        output_path,
        plugin_root,
        session,
        "com.example.xor",
        params,
    );
}

#[test]
fn render_applies_a_sandboxed_wasm_effect_plugin_with_hex_and_json_params() {
    let session = common::TestSession::new("effect");
    let root = session.root.clone();
    let plugin_source = root.join("plugin");
    std::fs::create_dir_all(&plugin_source).unwrap();
    let wasm = wat::parse_str(EFFECT_WAT).expect("compile effect WAT");
    std::fs::write(plugin_source.join("plugin.wasm"), &wasm).unwrap();
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.xor".to_string(),
        name: "XOR".to_string(),
        plugin_type: "effect".to_string(),
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        skills: Vec::new(),
        effect: EffectMetadata {
            name: "XOR".to_string(),
            description: "XOR RGB with a mask".to_string(),
            params: vec![EffectParam {
                name: "mask".to_string(),
                param_type: "float".to_string(),
                default: serde_json::json!(0.0),
                min: Some(0.0),
                max: Some(255.0),
                description: "Mask".to_string(),
                label: None,
                group: None,
                unit: None,
                ui: None,
                options: Vec::new(),
                animatable: true,
            }],
            inputs: Vec::new(),
            output: None,
            presets: Vec::new(),
        },
    };
    std::fs::write(
        plugin_source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let plugin_root = root.join("plugins");
    let registry = PluginRegistry::new(plugin_root.clone()).unwrap();
    registry.install_local(&plugin_source, None).unwrap();

    let mut project = Project::new("Effect", 8.0, 8.0).unwrap();
    let mut rect = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(rect).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    // Legacy hex blob: one byte mask 0xff.
    let hex_output = root.join("effect-hex.png");
    render_effect(&project_path, &hex_output, &plugin_root, &session, "ff");
    let frame = Frame::load_png(&hex_output).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(pixel[0] < 16, "red was not XORed: {pixel:?}");
    assert!(pixel[1] > 240 && pixel[2] > 240, "expected cyan, got {pixel:?}");
    assert_eq!(pixel[3], 255);

    // JSON object packed as little-endian f32 in declaration order.
    let json_output = root.join("effect-json.png");
    render_effect(&project_path, &json_output, &plugin_root, &session, r#"{"mask":255}"#);
    let frame = Frame::load_png(&json_output).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(pixel[0] < 16, "red was not XORed with JSON params: {pixel:?}");
    assert!(pixel[1] > 240 && pixel[2] > 240, "expected cyan, got {pixel:?}");
    assert_eq!(pixel[3], 255);
}

#[test]
fn sdk_built_template_plugin_installs_and_renders_with_json_params() {
    use ninocut_plugin_builder::builder::{build, BuildRequest};

    let session = common::TestSession::new("sdk-effect");
    let root = session.root.clone();
    let plugin_source = root.join("plugin");
    std::fs::create_dir_all(&plugin_source).unwrap();
    let template = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/template");
    for name in ["marketplace.json", "README.md", "effect.ncut"] {
        std::fs::copy(template.join(name), plugin_source.join(name)).unwrap();
    }
    let outcome = build(&BuildRequest {
        dir: plugin_source.clone(),
        out: None,
        check: false,
    })
    .expect("build SDK template plugin");
    assert!(plugin_source.join("plugin.wasm").is_file());
    assert_eq!(outcome.metadata.id, "com.example.brightness");

    let plugin_root = root.join("plugins");
    let install = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
        .args(["plugin", "install"])
        .arg(&plugin_source)
        .args(["--version", "1.0.0", "--json"])
        .output()
        .expect("install SDK plugin");
    assert!(
        install.status.success(),
        "plugin install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );
    let installed = common::json(&install);
    assert_eq!(common::ok(&installed)["id"], "com.example.brightness");

    let mut project = Project::new("SDK Effect", 8.0, 8.0).unwrap();
    let mut rect = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(rect).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let output_path = root.join("sdk-effect.png");
    render_effect_with_plugin(
        &project_path,
        &output_path,
        &plugin_root,
        &session,
        "com.example.brightness",
        r#"{"brightness":0.2,"contrast":1.0}"#,
    );
    let frame = Frame::load_png(&output_path).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(pixel[0] >= 250, "red channel should stay bright: {pixel:?}");
    assert!((48..=54).contains(&pixel[1]), "unexpected green channel: {pixel:?}");
    assert!((48..=54).contains(&pixel[2]), "unexpected blue channel: {pixel:?}");
    assert_eq!(pixel[3], 255);
}
