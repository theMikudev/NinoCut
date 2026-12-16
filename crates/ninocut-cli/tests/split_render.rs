use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{Color, NodeId, Time, Vec2, Vec3};
use ninocut_scene::{Node, Scene};

fn unique_root(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock must be after 1970")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    root
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON")
}

fn render(
    scene: &Path,
    output: &Path,
    frames: &str,
    extra: &[&str],
    environment: &[(&str, &Path)],
) -> Output {
    let scene = scene.to_str().expect("scene path must be UTF-8");
    let output = output.to_str().expect("output path must be UTF-8");
    let mut args = vec![
        "render",
        "start",
        scene,
        "--output",
        output,
        "--frames",
        frames,
        "--backend",
        "cpu",
        "--json",
    ];
    args.extend_from_slice(extra);
    let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
    command.args(args);
    for (key, value) in environment {
        command.env(key, value);
    }
    command.output().expect("run ninocut render")
}

fn animated_scene() -> Scene {
    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let id = NodeId::new("mover").expect("node id");
    let mut node = Node::rect(id.clone(), Vec2::new(4.0, 4.0));
    node.transform.position = Vec3::new(0.0, 6.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("add node");

    let duration = Time::new(1, 1).expect("duration");
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(0.0, 6.0, 0.0))),
            Keyframe::new(duration, AnimValue::vec3(Vec3::new(12.0, 6.0, 0.0))),
        ],
    )
    .expect("animation channel");
    let mut clip =
        AnimationClip::new(ClipId::new("move").expect("clip id"), "move", duration)
            .expect("animation clip");
    clip.add_channel(channel).expect("channel");
    scene
        .attach_animation(&id, clip)
        .expect("attach animation");
    scene
}

fn static_scene() -> Scene {
    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("box").expect("node id"), Vec2::new(8.0, 8.0));
    node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    scene.add_node(node).expect("add node");
    scene
}

#[test]
fn render_split_matches_single_process_output() {
    let root = unique_root("split-render");
    // Exercise worker arguments that contain spaces.
    let project_dir = root.join("project dir with spaces");
    std::fs::create_dir_all(&project_dir).expect("create project dir");
    let scene_path = project_dir.join("scene.json");
    std::fs::write(
        &scene_path,
        animated_scene().to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");

    let normal_path = project_dir.join("normal.mp4");
    let split_path = project_dir.join("split.mp4");

    let normal = render(&scene_path, &normal_path, "0:30", &[], &[]);
    assert!(
        normal.status.success(),
        "single-process render failed: {}",
        String::from_utf8_lossy(&normal.stderr)
    );
    let normal_json = json(&normal);
    assert_eq!(normal_json["ok"], true);
    assert_eq!(normal_json["data"]["frames"], 30);
    assert!(normal_json["data"].get("split_jobs").is_none());

    let split_temp = root.join("split temp");
    std::fs::create_dir_all(&split_temp).expect("create split temp root");
    let split = render(
        &scene_path,
        &split_path,
        "0:30",
        &["--split", "2"],
        &[
            ("TEMP", split_temp.as_path()),
            ("TMP", split_temp.as_path()),
            ("TMPDIR", split_temp.as_path()),
        ],
    );
    assert!(
        split.status.success(),
        "split render failed: {}",
        String::from_utf8_lossy(&split.stderr)
    );
    let split_json = json(&split);
    assert_eq!(split_json["ok"], true);
    assert_eq!(split_json["data"]["frames"], 30);
    assert_eq!(split_json["data"]["split_jobs"], 2);
    assert_eq!(split_json["data"]["split_workers"], 2);
    let chunks = split_json["data"]["split_chunks"]
        .as_array()
        .expect("split_chunks must be an array");
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0]["index"], 0);
    assert_eq!(chunks[0]["start"], 0);
    assert_eq!(chunks[0]["end"], 15);
    assert_eq!(chunks[1]["index"], 1);
    assert_eq!(chunks[1]["start"], 15);
    assert_eq!(chunks[1]["end"], 30);
    assert!(
        std::fs::read_dir(&split_temp)
            .expect("read split temp root")
            .next()
            .is_none(),
        "split work directories must be removed after success"
    );

    let normal_bytes = std::fs::read(&normal_path).expect("read single-process output");
    let split_bytes = std::fs::read(&split_path).expect("read split output");
    assert!(
        normal_bytes.len() > 12,
        "single-process MP4 output must not be empty"
    );
    assert_eq!(&normal_bytes[4..8], b"ftyp");
    assert!(normal_bytes.windows(4).any(|window| window == b"avc1"));
    assert_eq!(
        normal_bytes, split_bytes,
        "split output must be byte-identical to single-process output"
    );

    let (normal_frames, normal_audio) =
        ninocut_codec::decode_native_mp4(&normal_bytes).expect("decode single-process output");
    let (split_frames, split_audio) =
        ninocut_codec::decode_native_mp4(&split_bytes).expect("decode split output");
    assert!(normal_audio.is_none());
    assert!(split_audio.is_none());
    assert_eq!(normal_frames.len(), 30);
    assert_eq!(split_frames.len(), 30);
    for frame in normal_frames.iter().chain(split_frames.iter()) {
        assert_eq!(frame.width(), 16);
        assert_eq!(frame.height(), 16);
    }

    let mut decoded = Vec::new();
    for index in [0usize, 15, 29] {
        let left = &normal_frames[index];
        let right = &split_frames[index];
        assert_eq!(
            left.rgba(),
            right.rgba(),
            "frame {index} differs between single-process and split output"
        );
        decoded.push(left);
    }
    assert_ne!(
        decoded[0].rgba(),
        decoded[1].rgba(),
        "the test scene must animate so merge order is observable"
    );
    assert_ne!(
        decoded[1].rgba(),
        decoded[2].rgba(),
        "the test scene must animate so merge order is observable"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn render_split_reports_typed_failures() {
    let root = unique_root("split-errors");
    let scene_path = root.join("scene.json");
    std::fs::write(
        &scene_path,
        static_scene().to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    let output_path = root.join("out.mp4");

    let single_job = render(&scene_path, &output_path, "0:2", &["--split", "1"], &[]);
    assert_eq!(single_job.status.code(), Some(2));
    assert_eq!(json(&single_job)["error"]["code"], "invalid_argument");

    let too_many_jobs = render(
        &scene_path,
        &output_path,
        "0:1",
        &["--split", "2"],
        &[],
    );
    assert_eq!(too_many_jobs.status.code(), Some(2));
    assert_eq!(
        json(&too_many_jobs)["error"]["code"],
        "invalid_argument"
    );

    let alias = render(
        &scene_path,
        &output_path,
        "0:2",
        &["--split-jobs", "3"],
        &[],
    );
    assert_eq!(alias.status.code(), Some(2));
    assert_eq!(json(&alias)["error"]["code"], "invalid_argument");

    let png_output = root.join("out.png");
    let png = render(&scene_path, &png_output, "0:1", &["--split", "2"], &[]);
    assert_eq!(png.status.code(), Some(2));
    assert_eq!(json(&png)["error"]["code"], "invalid_argument");

    // A temp path that cannot hold the split work tree must surface a typed
    // I/O error instead of panicking or leaving a partial render behind.
    let not_a_directory = root.join("temp-file");
    std::fs::write(&not_a_directory, b"not a directory").expect("write temp blocker");
    let blocked = render(
        &scene_path,
        &output_path,
        "0:2",
        &["--split", "2"],
        &[
            ("TEMP", not_a_directory.as_path()),
            ("TMP", not_a_directory.as_path()),
            ("TMPDIR", not_a_directory.as_path()),
        ],
    );
    assert_eq!(
        blocked.status.code(),
        Some(40),
        "stderr: {}",
        String::from_utf8_lossy(&blocked.stderr)
    );
    assert_eq!(json(&blocked)["error"]["code"], "io");
    assert!(!output_path.exists(), "failed split must not write an output");

    let _ = std::fs::remove_dir_all(&root);
}
