//! End-to-end coverage that MP4 render/export uses the native pure-Rust
//! codecs and succeeds without an FFmpeg binary.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{Color, NodeId, Vec2, Vec3};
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

/// Run the CLI with PATH pointing at an empty directory and without
/// `NINOCUT_FFMPEG`, so locating any external FFmpeg binary fails.
fn run_without_ffmpeg(session: &common::TestSession, empty_path: &Path, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .env("PATH", empty_path)
        .env_remove("NINOCUT_FFMPEG")
        .output()
        .expect("run ninocut without FFmpeg")
}

fn write_scene(root: &Path) -> PathBuf {
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(10, 20, 30, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("box").expect("node id"), Vec2::new(12.0, 12.0));
    node.transform.position = Vec3::new(10.0, 10.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(255, 128, 0, 255));
    scene.add_node(node).expect("add node");
    let path = root.join("scene.json");
    std::fs::write(&path, scene.to_json_pretty().expect("serialize scene"))
        .expect("write scene");
    path
}

fn write_tone_wav(path: &Path) {
    let samples: Vec<i16> = (0..800)
        .map(|index| ((index as f32 * 0.1).sin() * 8_000.0) as i16)
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, samples).expect("audio buffer");
    let bytes = ninocut_codec::encode_wav_pcm16(&audio).expect("encode WAV");
    std::fs::write(path, bytes).expect("write WAV");
}

#[test]
fn render_mp4_with_audio_works_without_ffmpeg() {
    let session = common::TestSession::new("native-render-audio");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    let scene_path = write_scene(&root);
    let audio_path = root.join("tone.wav");
    write_tone_wav(&audio_path);
    let output_path = root.join("out.mp4");

    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            scene_path.to_str().expect("scene path must be UTF-8"),
            "--output",
            output_path.to_str().expect("output path must be UTF-8"),
            "--audio",
            audio_path.to_str().expect("audio path must be UTF-8"),
            "--frames",
            "0:2",
            "--fps",
            "30",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        render.status.success(),
        "native MP4 render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&render.stdout),
        String::from_utf8_lossy(&render.stderr)
    );
    let envelope = json(&render);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["frames"], 2);
    assert_eq!(envelope["data"]["width"], 32);
    assert_eq!(envelope["data"]["height"], 32);

    let bytes = std::fs::read(&output_path).expect("read rendered MP4");
    assert!(bytes.len() > 12, "rendered MP4 must not be empty");
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));

    let extracted = root.join("extracted");
    let extracted_wav = root.join("extracted.wav");
    let decode = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "codec",
            "frames",
            output_path.to_str().expect("output path must be UTF-8"),
            extracted
                .to_str()
                .expect("extracted directory path must be UTF-8"),
            "--audio",
            extracted_wav
                .to_str()
                .expect("extracted audio path must be UTF-8"),
            "--json",
        ],
    );
    assert!(
        decode.status.success(),
        "native MP4 decode failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&decode.stdout),
        String::from_utf8_lossy(&decode.stderr)
    );
    let decoded = json(&decode);
    assert_eq!(decoded["ok"], true);
    assert_eq!(decoded["data"]["frames"], 2);
    assert_eq!(decoded["data"]["width"], 32);
    assert_eq!(decoded["data"]["height"], 32);
    assert_eq!(
        decoded["data"]["audio"],
        common::display_canonical(&extracted_wav)
    );
    assert!(extracted.join("frame-000000.png").is_file());
    assert!(extracted.join("frame-000001.png").is_file());
    let wav = std::fs::read(&extracted_wav).expect("read extracted WAV");
    assert!(wav.starts_with(b"RIFF"));
    assert_eq!(&wav[8..12], b"WAVE");

}

#[test]
fn render_mp4_without_audio_works_without_ffmpeg() {
    let session = common::TestSession::new("native-render-silent");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    let scene_path = write_scene(&root);
    let output_path = root.join("out.mp4");

    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            scene_path.to_str().expect("scene path must be UTF-8"),
            "--output",
            output_path.to_str().expect("output path must be UTF-8"),
            "--frames",
            "0:2",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        render.status.success(),
        "silent native MP4 render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&render.stdout),
        String::from_utf8_lossy(&render.stderr)
    );
    let envelope = json(&render);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["frames"], 2);
    assert_eq!(envelope["data"]["width"], 32);
    assert_eq!(envelope["data"]["height"], 32);

    let bytes = std::fs::read(&output_path).expect("read rendered MP4");
    assert!(bytes.len() > 12, "rendered MP4 must not be empty");
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));
    assert!(!bytes.windows(4).any(|window| window == b"mp4a"));

    let (frames, audio) = ninocut_codec::decode_native_mp4(&bytes).expect("decode silent MP4");
    assert_eq!(frames.len(), 2);
    assert!(audio.is_none());

}
