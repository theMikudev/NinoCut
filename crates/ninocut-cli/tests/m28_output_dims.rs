//! M28 CLI integration coverage for v3 custom output dimensions/bounds.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_core::{Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_plugin_builder::builder::{build, BuildRequest};
use ninocut_render::Frame;
use ninocut_scene::Node;
use serde_json::{json, Value};

const CUSTOM_WIDTH_DSL: &str = r#"
output {
  format = rgba8;
  width = width * 2.0;
  height = height;
  offset_x = width;
  offset_y = 0.0;
}
shader {
  r = r;
  g = g;
  b = b;
  a = a;
}
"#;

const VARYING_DIMENSIONS_DSL: &str = r#"
output {
  format = rgba8;
  width = (frame == 0.0) ? width : width * 2.0;
  height = height;
}
shader {
  r = r;
  g = g;
  b = b;
  a = a;
}
"#;

const TEMPORAL_CUSTOM_DSL: &str = r#"
output {
  format = rgba8;
  width = width * 2.0;
  height = height;
  offset_x = width;
}
shader {
  r = prev_r(0.0, 0.0);
  g = next_g(0.0, 0.0);
  b = 0.0;
  a = 1.0;
}
"#;

fn run_with_plugin_root(
    session: &TestSession,
    plugin_root: &Path,
    args: &[&str],
    session_scoped: bool,
) -> Output {
    let mut command = session.command();
    command.env("NINOCUT_PLUGIN_ROOT", plugin_root);
    command.args(args);
    if session_scoped {
        command.arg("--session-id").arg(&session.id);
    }
    command.arg("--json");
    command.output().expect("run ninocut")
}

fn ok(session: &TestSession, plugin_root: &Path, args: &[&str]) -> Value {
    let output = run_with_plugin_root(session, plugin_root, args, true);
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "command failed: {args:?}\nstdout: {}\nstderr: {}\n{value}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn err(session: &TestSession, plugin_root: &Path, args: &[&str], code: &str) -> Value {
    let output = run_with_plugin_root(session, plugin_root, args, true);
    let value = common::json(&output);
    assert!(
        !output.status.success(),
        "command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn global_ok(session: &TestSession, plugin_root: &Path, args: &[&str]) -> Value {
    let output = run_with_plugin_root(session, plugin_root, args, false);
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}\n{value}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn custom_manifest(id: &str, dimensions: &str) -> Value {
    json!({
        "schema": "ninocut.plugin/v3",
        "id": id,
        "name": "Custom Output",
        "type": "effect",
        "description": "M28 custom output dimensions test plugin.",
        "author": "NinoCut tests",
        "license": "MIT",
        "effect": {
            "name": "Custom Output",
            "output": { "formats": ["rgba8"], "dimensions": dimensions }
        }
    })
}

fn write_plugin_source(source: &Path, manifest: &Value, ncut: &str) {
    std::fs::create_dir_all(source).expect("create plugin source");
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    std::fs::write(source.join("README.md"), "# Test plugin\n").expect("write readme");
    std::fs::write(source.join("effect.ncut"), ncut).expect("write effect source");
}

fn build_plugin(source: &Path, manifest: &Value, ncut: &str) -> PathBuf {
    write_plugin_source(source, manifest, ncut);
    build(&BuildRequest {
        dir: source.to_path_buf(),
        out: None,
        check: false,
    })
    .expect("build plugin");
    source.to_path_buf()
}

fn install_plugin(session: &TestSession, plugin_root: &Path, source: &Path) -> Value {
    global_ok(
        session,
        plugin_root,
        &[
            "plugin",
            "install",
            &path_str(source),
            "--version",
            "1.0.0",
        ],
    )
}

fn install_custom_width_plugin(session: &TestSession, plugin_root: &Path, root: &Path) {
    let source = build_plugin(
        &root.join("sources").join("doublewidth"),
        &custom_manifest("com.example.doublewidth", "custom"),
        CUSTOM_WIDTH_DSL,
    );
    install_plugin(session, plugin_root, &source);
}

fn write_solid_project(root: &Path) -> PathBuf {
    let mut project = Project::new("OutputDims", 8.0, 8.0).expect("create project");
    let mut rect = Node::rect(NodeId::new("box").expect("node id"), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::from_srgba8(200, 100, 50, 255));
    project.scene.add_node(rect).expect("add node");
    let path = root.join("project.json");
    project.save(&path).expect("save project");
    path
}

fn effect_render(
    session: &TestSession,
    plugin_root: &Path,
    project: &Path,
    output: &Path,
    plugin: &str,
    extra_args: &[&str],
) -> Output {
    let mut command = session.command();
    command.env("NINOCUT_PLUGIN_ROOT", plugin_root);
    command
        .args(["render", "start"])
        .arg(project)
        .arg("--output")
        .arg(output)
        .args(["--backend", "cpu", "--effect-plugin", plugin]);
    command.args(extra_args);
    command.args(["--session-id"]).arg(&session.id).arg("--json");
    command.output().expect("run effect render")
}

fn render_ok(
    session: &TestSession,
    plugin_root: &Path,
    project: &Path,
    output: &Path,
    plugin: &str,
    extra_args: &[&str],
) -> Value {
    let output = effect_render(session, plugin_root, project, output, plugin, extra_args);
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "effect render failed: {extra_args:?}\nstdout: {}\nstderr: {}\n{value}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn render_err(
    session: &TestSession,
    plugin_root: &Path,
    project: &Path,
    output: &Path,
    plugin: &str,
    extra_args: &[&str],
    code: &str,
) -> Value {
    let result = effect_render(session, plugin_root, project, output, plugin, extra_args);
    let value = common::json(&result);
    assert!(
        !result.status.success(),
        "effect render unexpectedly succeeded: {extra_args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

#[test]
fn custom_output_dimensions_png_jpeg_webp_summary_and_dry_run() {
    let session = TestSession::new("m28-output-stills");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    install_custom_width_plugin(&session, &plugin_root, &root);
    let project = write_solid_project(&root);

    let plan_path = root.join("plan.png");
    let plan = render_ok(
        &session,
        &plugin_root,
        &project,
        &plan_path,
        "com.example.doublewidth",
        &["--frame", "0", "--dry-run"],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["width"], 8);
    assert_eq!(plan["height"], 8);
    assert_eq!(plan["effect_plugin"], "com.example.doublewidth");
    assert_eq!(plan["warnings"].as_array().expect("warnings").len(), 0);
    assert!(!plan_path.exists());

    let bad_params = render_err(
        &session,
        &plugin_root,
        &project,
        &plan_path,
        "com.example.doublewidth",
        &["--frame", "0", "--dry-run", "--effect-params", r#"{"bogus":1}"#],
        "invalid_argument",
    );
    assert!(bad_params["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown effect parameter"));
    let bad_preset = render_err(
        &session,
        &plugin_root,
        &project,
        &plan_path,
        "com.example.doublewidth",
        &["--frame", "0", "--dry-run", "--effect-preset", "missing"],
        "invalid_argument",
    );
    assert!(bad_preset["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown effect preset"));
    assert!(!plan_path.exists());

    let png_path = root.join("custom.png");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &png_path,
        "com.example.doublewidth",
        &["--frame", "0"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["format"], "png");
    assert_eq!(summary["frames"], 1);
    let frame = Frame::load_png(&png_path).expect("decode custom PNG");
    assert_eq!((frame.width(), frame.height()), (16, 8));
    let pixel = frame.pixel(12, 4).expect("right-half pixel");
    assert!(
        pixel[0] > 170 && (70..=130).contains(&pixel[1]) && (20..=80).contains(&pixel[2]) && pixel[3] == 255,
        "expected shifted source colour in right half, got {pixel:?}"
    );
    assert_eq!(frame.pixel(4, 4), Some([0, 0, 0, 0]));

    let jpeg_path = root.join("custom.jpg");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &jpeg_path,
        "com.example.doublewidth",
        &["--frame", "0"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["format"], "jpeg");
    let frame = ninocut_codec::decode_jpeg(&std::fs::read(&jpeg_path).expect("read jpeg"))
        .expect("decode custom JPEG");
    assert_eq!((frame.width(), frame.height()), (16, 8));
    let offset = (4 * 16 + 12) * 4;
    let pixel = &frame.rgba()[offset..offset + 4];
    assert!(
        pixel[0] > 170 && pixel[1] > 70 && pixel[2] > 20 && pixel[3] == 255,
        "expected shifted source colour in right half, got {pixel:?}"
    );

    let webp_path = root.join("custom.webp");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &webp_path,
        "com.example.doublewidth",
        &["--frame", "0"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["format"], "webp");
    let frame = ninocut_codec::decode_webp(&std::fs::read(&webp_path).expect("read webp"))
        .expect("decode custom WebP");
    assert_eq!((frame.width(), frame.height()), (16, 8));
    let pixel = &frame.rgba()[offset..offset + 4];
    assert!(
        pixel[0] > 170 && (70..=130).contains(&pixel[1]) && (20..=80).contains(&pixel[2]) && pixel[3] == 255,
        "expected shifted source colour in right half, got {pixel:?}"
    );
}

#[test]
fn custom_output_dimensions_multi_frame_formats_and_split() {
    let session = TestSession::new("m28-output-video");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    install_custom_width_plugin(&session, &plugin_root, &root);
    let project = write_solid_project(&root);

    let gif_path = root.join("custom.gif");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &gif_path,
        "com.example.doublewidth",
        &["--frames", "0:4", "--fps", "10"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["frames"], 4);
    let gif_bytes = std::fs::read(&gif_path).expect("read GIF");
    let frames = ninocut_codec::decode_gif(&gif_bytes).expect("decode custom GIF");
    assert_eq!(frames.len(), 4);
    assert!(frames
        .iter()
        .all(|frame| frame.width() == 16 && frame.height() == 8));
    let gif_offset = (4 * 16 + 12) * 4;
    assert!(frames.iter().all(|frame| {
        let pixel = &frame.rgba()[gif_offset..gif_offset + 4];
        pixel[0] > 150 && pixel[3] == 255
    }));

    let mp4_path = root.join("custom.mp4");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &mp4_path,
        "com.example.doublewidth",
        &["--frames", "0:4", "--fps", "10"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["frames"], 4);
    let (frames, _) = ninocut_codec::decode_native_mp4(
        &std::fs::read(&mp4_path).expect("read MP4"),
    )
    .expect("decode custom MP4");
    assert_eq!(frames.len(), 4);
    assert!(frames
        .iter()
        .all(|frame| frame.width() == 16 && frame.height() == 8));

    let webm_path = root.join("custom.webm");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &webm_path,
        "com.example.doublewidth",
        &["--frames", "0:4", "--fps", "10"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["frames"], 4);
    let (frames, _) = ninocut_codec::decode_native_webm(
        &std::fs::read(&webm_path).expect("read WebM"),
    )
    .expect("decode custom WebM");
    assert!(!frames.is_empty());
    assert!(frames
        .iter()
        .all(|frame| frame.width() == 16 && frame.height() == 8));

    let split_path = root.join("split.gif");
    let split = render_ok(
        &session,
        &plugin_root,
        &project,
        &split_path,
        "com.example.doublewidth",
        &["--frames", "0:4", "--fps", "10", "--split", "2"],
    );
    assert_eq!(split["width"], 16);
    assert_eq!(split["height"], 8);
    assert_eq!(split["split_jobs"], 2);
    let split_bytes = std::fs::read(&split_path).expect("read split GIF");
    let split_frames = ninocut_codec::decode_gif(&split_bytes).expect("decode split GIF");
    assert_eq!(split_frames.len(), 4);
    assert!(split_frames
        .iter()
        .all(|frame| frame.width() == 16 && frame.height() == 8));
    assert_eq!(
        split_bytes, gif_bytes,
        "split custom-size GIF must match single-process output"
    );
}

#[test]
fn custom_output_keeps_temporal_neighbors_at_source_dimensions() {
    let session = TestSession::new("m28-output-neighbors");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.customtemporal",
        "name": "Custom Temporal",
        "type": "effect",
        "effect": {
            "name": "Custom Temporal",
            "inputs": [
                { "name": "prev", "role": "previous_frame", "required": false },
                { "name": "next", "role": "next_frame", "required": false }
            ],
            "output": { "formats": ["rgba8"], "dimensions": "custom" }
        }
    });
    let source = build_plugin(
        &root.join("sources").join("customtemporal"),
        &manifest,
        TEMPORAL_CUSTOM_DSL,
    );
    install_plugin(&session, &plugin_root, &source);
    let project = write_solid_project(&root);

    let gif_path = root.join("temporal-custom.gif");
    let summary = render_ok(
        &session,
        &plugin_root,
        &project,
        &gif_path,
        "com.example.customtemporal",
        &["--frames", "0:3", "--fps", "10"],
    );
    assert_eq!(summary["width"], 16);
    assert_eq!(summary["height"], 8);
    let frames =
        ninocut_codec::decode_gif(&std::fs::read(&gif_path).expect("read temporal GIF"))
            .expect("decode temporal GIF");
    assert_eq!(frames.len(), 3);
    assert!(frames
        .iter()
        .all(|frame| frame.width() == 16 && frame.height() == 8));
    let offset = (4 * 16 + 12) * 4;
    let first = &frames[0].rgba()[offset..offset + 4];
    let middle = &frames[1].rgba()[offset..offset + 4];
    let last = &frames[2].rgba()[offset..offset + 4];
    assert!(
        first[0] < 30 && first[1] > 70 && first[3] == 255,
        "frame 0 should see raw next neighbor: {first:?}"
    );
    assert!(
        middle[0] > 150 && middle[1] > 70 && middle[3] == 255,
        "frame 1 should see raw prev and next neighbors: {middle:?}"
    );
    assert!(
        last[0] > 150 && last[1] < 30 && last[3] == 255,
        "frame 2 should see raw prev neighbor: {last:?}"
    );
}

#[test]
fn varying_output_dimensions_and_same_manifest_mismatch_fail_typed() {
    let session = TestSession::new("m28-output-errors");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    let project = write_solid_project(&root);

    let varying_source = build_plugin(
        &root.join("sources").join("varying"),
        &custom_manifest("com.example.varyingdims", "custom"),
        VARYING_DIMENSIONS_DSL,
    );
    install_plugin(&session, &plugin_root, &varying_source);
    let varying_output = root.join("varying.gif");
    let failure = render_err(
        &session,
        &plugin_root,
        &project,
        &varying_output,
        "com.example.varyingdims",
        &["--frames", "0:2", "--fps", "10"],
        "invalid_state",
    );
    let message = failure["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("varying output dimensions")
            && message.contains("identical dimensions"),
        "unexpected varying-dimension error: {message}"
    );
    assert!(!varying_output.exists());

    let same_builder_source = root.join("sources").join("same-builder");
    write_plugin_source(
        &same_builder_source,
        &custom_manifest("com.example.samebuilder", "same"),
        CUSTOM_WIDTH_DSL,
    );
    let build_error = build(&BuildRequest {
        dir: same_builder_source.clone(),
        out: None,
        check: false,
    })
    .expect_err("builder must reject custom output under same manifest");
    assert_eq!(build_error.code, "invalid_dsl");
    assert!(
        build_error.message.contains("dimensions") && build_error.message.contains("custom"),
        "unexpected builder diagnostic: {}",
        build_error.message
    );

    let custom_source = build_plugin(
        &root.join("sources").join("doublewidth"),
        &custom_manifest("com.example.doublewidth", "custom"),
        CUSTOM_WIDTH_DSL,
    );
    let same_host_source = root.join("sources").join("same-host");
    std::fs::create_dir_all(&same_host_source).expect("create same manifest source");
    std::fs::copy(
        custom_source.join("plugin.wasm"),
        same_host_source.join("plugin.wasm"),
    )
    .expect("copy custom wasm");
    write_plugin_source(
        &same_host_source,
        &custom_manifest("com.example.samehost", "same"),
        CUSTOM_WIDTH_DSL,
    );
    std::fs::remove_file(same_host_source.join("effect.ncut"))
        .expect("installed local source does not need effect.ncut");
    install_plugin(&session, &plugin_root, &same_host_source);
    let mismatch_output = root.join("same-mismatch.png");
    let failure = render_err(
        &session,
        &plugin_root,
        &project,
        &mismatch_output,
        "com.example.samehost",
        &["--frame", "0"],
        "invalid_state",
    );
    let message = failure["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("must match source dimensions"),
        "unexpected same-manifest host error: {message}"
    );
    assert!(!mismatch_output.exists());
}
