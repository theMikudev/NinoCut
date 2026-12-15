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
    (local $out i32) (local $index i32) (local $mask i32)
    (local.set $mask (i32.const 0))
    (if (i32.gt_u (local.get $params_len) (i32.const 0))
      (then (local.set $mask (i32.load8_u (local.get $params)))))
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
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_plugins::manifest::file_checksum;
use ninocut_plugins::{
    Entrypoints, PluginCapability, PluginManifest, PluginRegistry, PLUGIN_SCHEMA,
};
use ninocut_render::Frame;
use ninocut_scene::Node;

#[test]
fn render_applies_a_sandboxed_wasm_effect_plugin() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-effect-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let plugin_source = root.join("plugin");
    std::fs::create_dir_all(&plugin_source).unwrap();
    std::fs::write(plugin_source.join("xor.wasm"), EFFECT_WAT.as_bytes()).unwrap();
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.xor".to_string(),
        name: "XOR".to_string(),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        capabilities: vec![PluginCapability::Effect],
        permissions: Vec::new(),
        entrypoints: Entrypoints {
            native: None,
            wasm: Some("xor.wasm".to_string()),
        },
        checksum: Some(file_checksum(&plugin_source.join("xor.wasm")).unwrap()),
        signature: None,
    };
    std::fs::write(
        plugin_source.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let plugin_root = root.join("plugins");
    let registry = PluginRegistry::new(plugin_root.clone()).unwrap();
    registry.install_from_dir(&plugin_source, true).unwrap();

    let mut project = Project::new("Effect", 8.0, 8.0).unwrap();
    let mut rect = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(rect).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let output_path = root.join("effect.png");
    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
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
            "com.example.xor",
            "--effect-params",
            "ff",
            "--json",
        ])
        .output()
        .expect("render with effect");
    assert!(
        output.status.success(),
        "effect render failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let frame = Frame::load_png(&output_path).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(pixel[0] < 16, "red was not XORed: {pixel:?}");
    assert!(pixel[1] > 240 && pixel[2] > 240, "expected cyan, got {pixel:?}");
    assert_eq!(pixel[3], 255);
    let _ = std::fs::remove_dir_all(root);
}