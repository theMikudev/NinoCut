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
            media: ninocut_plugins::manifest::EffectMedia::Image,
            state_bytes: 0,
            fuel_limit: None,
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


const V3_PARAM_OUTPUT_WAT: &str = r#"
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
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32) (local $inputs i32) (local $source i32)
    (local $params i32) (local $width i32) (local $height i32)
    (local $len i32) (local $index i32) (local $value i32)
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (local.set $source (i32.load (local.get $inputs)))
    (local.set $params (i32.load offset=48 (local.get $ctx)))
    (local.set $value
      (i32.trunc_f32_s
        (f32.mul (f32.load (local.get $params)) (f32.const 255))))
    (local.set $len
      (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (local.get $value))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (i32.load8_u
            (i32.add (local.get $source) (i32.add (local.get $index) (i32.const 1)))))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (i32.load8_u
            (i32.add (local.get $source) (i32.add (local.get $index) (i32.const 2)))))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
          (i32.load8_u
            (i32.add (local.get $source) (i32.add (local.get $index) (i32.const 3)))))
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

const V3_INPUT_NEIGHBOR_WAT: &str = r#"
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
  (func (export "process_v2") (param $ctx i32) (result i32)
    (local $out i32) (local $inputs i32) (local $source i32)
    (local $mask i32) (local $blob i32) (local $prev i32) (local $next i32)
    (local $r i32) (local $g i32) (local $b i32)
    (local $width i32) (local $height i32) (local $len i32) (local $index i32)
    (local.set $width (i32.load offset=8 (local.get $ctx)))
    (local.set $height (i32.load offset=12 (local.get $ctx)))
    (local.set $inputs (i32.load offset=60 (local.get $ctx)))
    (local.set $source (i32.load (local.get $inputs)))
    (local.set $r (i32.load8_u (local.get $source)))
    (if (i32.and (i32.load offset=56 (local.get $inputs)) (i32.const 1))
      (then
        (local.set $mask (i32.load offset=32 (local.get $inputs)))
        (local.set $r (i32.load8_u (local.get $mask)))))
    (local.set $g (i32.const 0))
    (if (i32.and (i32.load offset=88 (local.get $inputs)) (i32.const 1))
      (then
        (local.set $blob (i32.load offset=64 (local.get $inputs)))
        (local.set $g (i32.load8_u (local.get $blob))))
      (else
        (if (i32.and (i32.load offset=152 (local.get $inputs)) (i32.const 1))
          (then
            (local.set $next (i32.load offset=128 (local.get $inputs)))
            (local.set $g (i32.load8_u (local.get $next)))))))
    (local.set $b (i32.const 0))
    (if (i32.and (i32.load offset=120 (local.get $inputs)) (i32.const 1))
      (then
        (local.set $prev (i32.load offset=96 (local.get $inputs)))
        (local.set $b (i32.load8_u (local.get $prev)))))
    (local.set $len
      (i32.mul (i32.mul (local.get $width) (local.get $height)) (i32.const 4)))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (local.get $r))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (local.get $g))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (local.get $b))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
          (i32.const 255))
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

fn install_json_plugin(
    plugin_root: &std::path::Path,
    source: &std::path::Path,
    manifest: &serde_json::Value,
    wat_source: &str,
) {
    std::fs::create_dir_all(source).unwrap();
    let wasm = wat::parse_str(wat_source).expect("compile test plugin WAT");
    std::fs::write(source.join("plugin.wasm"), wasm).unwrap();
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(manifest).unwrap(),
    )
    .unwrap();
    let registry = PluginRegistry::new(plugin_root.to_path_buf()).unwrap();
    registry.install_local(source, Some("1.0.0")).unwrap();
}

fn write_solid_red_project(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut project = Project::new("Effect", 8.0, 8.0).unwrap();
    let mut rect = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(rect).unwrap();
    let path = root.join(name);
    project.save(&path).unwrap();
    path
}

fn run_effect_render(
    session: &common::TestSession,
    project_path: &std::path::Path,
    output_path: &std::path::Path,
    plugin_root: &std::path::Path,
    plugin_id: &str,
    extra_args: &[&str],
) -> std::process::Output {
    let mut command = session.command();
    command.env("NINOCUT_PLUGIN_ROOT", plugin_root);
    command
        .args(["render", "start"])
        .arg(project_path)
        .arg("--output")
        .arg(output_path)
        .args(["--backend", "cpu", "--effect-plugin", plugin_id]);
    command.args(extra_args);
    command.args(["--json", "--session-id"]).arg(&session.id);
    command.output().expect("run effect render")
}

#[test]
fn v3_typed_params_presets_and_keyframes_apply_across_gif_frames() {
    let session = common::TestSession::new("v3-params");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    let manifest = serde_json::json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.v3params",
        "name": "V3 Params",
        "type": "effect",
        "effect": {
            "name": "Param Output",
            "params": [
                { "name": "intensity", "type": "float", "default": 0.0, "min": 0.0, "max": 1.0, "animatable": true }
            ],
            "presets": [
                { "name": "half", "params": { "intensity": 0.5 } }
            ]
        }
    });
    install_json_plugin(
        &plugin_root,
        &root.join("sources").join("v3params"),
        &manifest,
        V3_PARAM_OUTPUT_WAT,
    );
    let project_path = write_solid_red_project(&root, "params-project.json");

    let preset_path = root.join("preset.png");
    let preset = run_effect_render(
        &session,
        &project_path,
        &preset_path,
        &plugin_root,
        "com.example.v3params",
        &["--frame", "0", "--effect-preset", "half"],
    );
    assert!(
        preset.status.success(),
        "preset render failed: {}",
        String::from_utf8_lossy(&preset.stdout)
    );
    let frame = Frame::load_png(&preset_path).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(
        (122..=132).contains(&pixel[0]),
        "preset intensity should produce mid red: {pixel:?}"
    );
    assert_eq!(pixel[1], 0);
    assert_eq!(pixel[2], 0);
    assert_eq!(pixel[3], 255);

    let override_path = root.join("override.png");
    let overridden = run_effect_render(
        &session,
        &project_path,
        &override_path,
        &plugin_root,
        "com.example.v3params",
        &[
            "--frame",
            "0",
            "--effect-preset",
            "half",
            "--effect-params",
            r#"{"intensity":1.0}"#,
        ],
    );
    assert!(
        overridden.status.success(),
        "override render failed: {}",
        String::from_utf8_lossy(&overridden.stdout)
    );
    let frame = Frame::load_png(&override_path).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert!(pixel[0] >= 250, "JSON override should win: {pixel:?}");

    let gif_path = root.join("animated.gif");
    let animated = run_effect_render(
        &session,
        &project_path,
        &gif_path,
        &plugin_root,
        "com.example.v3params",
        &[
            "--frames",
            "0:3",
            "--effect-params",
            r#"{"intensity":{"keyframes":[{"frame":0,"value":0.0},{"frame":2,"value":1.0}],"interpolation":"linear"}}"#,
        ],
    );
    assert!(
        animated.status.success(),
        "animated render failed: {}",
        String::from_utf8_lossy(&animated.stdout)
    );
    let bytes = std::fs::read(&gif_path).unwrap();
    let frames = ninocut_codec::decode_gif(&bytes).unwrap();
    assert_eq!(frames.len(), 3);
    let red0 = frames[0].rgba()[0];
    let red1 = frames[1].rgba()[0];
    let red2 = frames[2].rgba()[0];
    assert!(red0 <= 4, "frame 0 red should be near 0, got {red0}");
    assert!(
        (122..=132).contains(&red1),
        "frame 1 red should interpolate to mid, got {red1}"
    );
    assert!(red2 >= 250, "frame 2 red should be near 255, got {red2}");

    let bad_path = root.join("bad-preset.png");
    let bad = run_effect_render(
        &session,
        &project_path,
        &bad_path,
        &plugin_root,
        "com.example.v3params",
        &["--frame", "0", "--effect-preset", "missing"],
    );
    assert!(!bad.status.success());
    let value = common::json(&bad);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown effect preset"));

    let bad_input = run_effect_render(
        &session,
        &project_path,
        &root.join("bad-input.png"),
        &plugin_root,
        "com.example.v3params",
        &["--frame", "0", "--effect-input", "nope=missing.bin"],
    );
    assert!(!bad_input.status.success());
    let value = common::json(&bad_input);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown effect input"));
}

#[test]
fn v3_effect_image_data_inputs_temporal_neighbors_and_required_inputs() {
    let session = common::TestSession::new("v3-inputs");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    let manifest = serde_json::json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.v3inputs",
        "name": "V3 Inputs",
        "type": "effect",
        "effect": {
            "name": "Inputs And Neighbors",
            "inputs": [
                { "name": "mask", "role": "image", "required": false },
                { "name": "blob", "role": "data", "required": false },
                { "name": "prev", "role": "previous_frame", "required": false },
                { "name": "next", "role": "next_frame", "required": false }
            ]
        }
    });
    install_json_plugin(
        &plugin_root,
        &root.join("sources").join("v3inputs"),
        &manifest,
        V3_INPUT_NEIGHBOR_WAT,
    );
    let project_path = write_solid_red_project(&root, "inputs-project.json");

    let mask_path = root.join("mask.png");
    let mut mask_pixels = Vec::new();
    for _ in 0..64 {
        mask_pixels.extend_from_slice(&[17, 0, 0, 255]);
    }
    Frame::from_rgba8(8, 8, mask_pixels)
        .unwrap()
        .save_png(&mask_path)
        .unwrap();
    let blob_path = root.join("data.bin");
    std::fs::write(&blob_path, [0x42u8, 0x99]).unwrap();
    let mask_arg = format!("mask={}", mask_path.display());
    let blob_arg = format!("blob={}", blob_path.display());
    let input_path = root.join("inputs.png");
    let with_inputs = run_effect_render(
        &session,
        &project_path,
        &input_path,
        &plugin_root,
        "com.example.v3inputs",
        &[
            "--frame",
            "0",
            "--effect-input",
            mask_arg.as_str(),
            "--effect-input",
            blob_arg.as_str(),
        ],
    );
    assert!(
        with_inputs.status.success(),
        "input render failed: {}",
        String::from_utf8_lossy(&with_inputs.stdout)
    );
    let frame = Frame::load_png(&input_path).unwrap();
    let pixel = frame.pixel(4, 4).unwrap();
    assert_eq!(pixel, [17, 0x42, 0, 255]);

    let temporal_path = root.join("temporal.gif");
    let temporal = run_effect_render(
        &session,
        &project_path,
        &temporal_path,
        &plugin_root,
        "com.example.v3inputs",
        &["--frames", "0:3"],
    );
    assert!(
        temporal.status.success(),
        "temporal render failed: {}",
        String::from_utf8_lossy(&temporal.stdout)
    );
    let bytes = std::fs::read(&temporal_path).unwrap();
    let frames = ninocut_codec::decode_gif(&bytes).unwrap();
    assert_eq!(frames.len(), 3);
    let first = &frames[0].rgba()[0..4];
    let middle = &frames[1].rgba()[0..4];
    let last = &frames[2].rgba()[0..4];
    assert_eq!(&first[0..3], &[255u8, 255, 0][..], "first frame next neighbor only");
    assert_eq!(&middle[0..3], &[255u8, 255, 255][..], "middle frame prev and next");
    assert_eq!(&last[0..3], &[255u8, 0, 255][..], "last frame prev neighbor only");

    let required_manifest = serde_json::json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.v3required",
        "name": "V3 Required",
        "type": "effect",
        "effect": {
            "name": "Required Input",
            "inputs": [
                { "name": "blob", "role": "data", "required": true }
            ]
        }
    });
    install_json_plugin(
        &plugin_root,
        &root.join("sources").join("v3required"),
        &required_manifest,
        V3_PARAM_OUTPUT_WAT,
    );
    let missing = run_effect_render(
        &session,
        &project_path,
        &root.join("missing.png"),
        &plugin_root,
        "com.example.v3required",
        &["--frame", "0"],
    );
    assert!(!missing.status.success());
    let value = common::json(&missing);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("missing required effect input"));
}

#[test]
fn split_render_applies_effect_plugin_to_merged_frames() {
    let session = common::TestSession::new("split-effect");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    let manifest = serde_json::json!({
        "schema": "ninocut.plugin/v2",
        "id": "com.example.xor",
        "name": "XOR",
        "type": "effect",
        "effect": {
            "name": "XOR",
            "params": [
                { "name": "mask", "type": "float", "default": 0.0, "min": 0.0, "max": 255.0 }
            ]
        }
    });
    install_json_plugin(
        &plugin_root,
        &root.join("sources").join("xor"),
        &manifest,
        EFFECT_WAT,
    );
    let project_path = write_solid_red_project(&root, "split-project.json");
    let gif_path = root.join("split.gif");
    let split = run_effect_render(
        &session,
        &project_path,
        &gif_path,
        &plugin_root,
        "com.example.xor",
        &["--frames", "0:4", "--split", "2", "--effect-params", "ff"],
    );
    assert!(
        split.status.success(),
        "split effect render failed: stdout={} stderr={}",
        String::from_utf8_lossy(&split.stdout),
        String::from_utf8_lossy(&split.stderr)
    );
    let bytes = std::fs::read(&gif_path).unwrap();
    let frames = ninocut_codec::decode_gif(&bytes).unwrap();
    assert_eq!(frames.len(), 4);
    for frame in &frames {
        let pixel = &frame.rgba()[0..4];
        assert!(pixel[0] < 16, "red was not XORed: {pixel:?}");
        assert!(pixel[1] > 240 && pixel[2] > 240, "expected cyan: {pixel:?}");
        assert_eq!(pixel[3], 255);
    }
}
