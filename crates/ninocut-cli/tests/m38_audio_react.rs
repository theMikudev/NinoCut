//! M38 audio-reactive animation v1 coverage: deterministic DSP feature
//! extraction, response curves, baked animation keyframes, target mappings,
//! replace/preserve semantics, typed errors, atomic session save, schema
//! validation, evaluate/render/inspect integration, human output, and
//! capabilities/help metadata.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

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

    fn global_ok(&self, args: &[&str]) -> Value {
        let output = self
            .session
            .command()
            .args(args)
            .arg("--json")
            .output()
            .expect("run ninocut");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nargs: {args:?}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        assert!(output.status.success(), "global command failed: {args:?}\n{value}");
        assert!(output.stderr.is_empty(), "unexpected stderr: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(value["schema"], "ninocut.cli/v1");
        assert_eq!(value["ok"], true, "unexpected envelope: {value}");
        value["data"].clone()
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
            "command failed: {args:?}\nstdout: {}\nstderr: {}\n{value}",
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

    fn state_path(&self) -> PathBuf {
        self.session.folder.join(".ninocut").join("state.json")
    }

    fn state_seq(&self) -> u64 {
        let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
        let value: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        value["seq"].as_u64().unwrap_or(0)
    }

    /// Wait until the background watcher has persisted the current project hash
    /// and the state document is stable, so no pending autosave can race the
    /// no-write/no-notification assertions.
    fn settle_watcher(&self, project: &Path) -> String {
        let expected = sha256_file(project);
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        loop {
            let raw = std::fs::read_to_string(self.state_path()).unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                if value["project_hash"].as_str() == Some(expected.as_str()) {
                    std::thread::sleep(Duration::from_millis(250));
                    let again = std::fs::read_to_string(self.state_path()).unwrap_or_default();
                    if again == raw {
                        return raw;
                    }
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "session watcher did not settle for {expected}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn with_project(mut args: Vec<String>, project: &Path) -> Vec<String> {
    args.push("--project".to_owned());
    args.push(project.to_string_lossy().into_owned());
    args
}

fn pstr(path: &Path) -> String {
    path.to_string_lossy().into_owned()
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

fn write_pcm16_wav(path: &Path, sample_rate: u32, channels: u16, samples: &[i16]) {
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples.to_vec())
        .expect("valid audio buffer");
    std::fs::write(
        path,
        ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"),
    )
    .expect("write wav");
}

fn write_float32_wav(path: &Path, sample_rate: u32, channels: u16, samples: &[f32]) {
    let data_len = (samples.len() * 4) as u32;
    let block_align: u16 = channels * 4;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * u32::from(channels) * 4).to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("write float wav");
}

fn sine_pcm16(sample_rate: u32, sample_frames: usize, frequency: f64, amplitude: f64) -> Vec<i16> {
    (0..sample_frames)
        .map(|index| {
            let time = index as f64 / f64::from(sample_rate);
            (amplitude * (std::f64::consts::TAU * frequency * time).sin() * 32767.0).round() as i16
        })
        .collect()
}

fn sine_f32(sample_rate: u32, sample_frames: usize, frequency: f64, amplitude: f64) -> Vec<f32> {
    (0..sample_frames)
        .map(|index| {
            let time = index as f64 / f64::from(sample_rate);
            (amplitude * (std::f64::consts::TAU * frequency * time).sin()) as f32
        })
        .collect()
}

fn write_tone(path: &Path) {
    let samples = sine_pcm16(16_000, 16_000, 440.0, 0.8);
    write_pcm16_wav(path, 16_000, 1, &samples);
}

fn write_silence(path: &Path) {
    write_pcm16_wav(path, 16_000, 1, &vec![0i16; 16_000]);
}

fn react_args(
    project: &Path,
    node: &str,
    source: &str,
    feature: &str,
    target: &str,
    from: f32,
    to: f32,
    extra: &[&str],
) -> Vec<String> {
    let mut args = sv(&[
        "audio",
        "react",
        node,
        "--source",
        source,
        "--feature",
        feature,
        "--target",
        target,
        "--from",
        &from.to_string(),
        "--to",
        &to.to_string(),
    ]);
    for item in extra {
        args.push((*item).to_owned());
    }
    with_project(args, project)
}

fn create_rect(h: &Harness, project: &Path, id: &str) {
    h.ok(&with_project(
        sv(&[
            "node", "create", "--kind", "rect", "--id", id, "--size", "100,100", "--position",
            "10,20,30", "--rotation", "5,10,15", "--scale", "1,2,3", "--anchor", "0,0",
            "--anchor-mode", "pivot", "--fill", "#ff0000",
        ]),
        project,
    ));
}

fn clip_show(h: &Harness, project: &Path, node: &str, clip: &str) -> Value {
    h.ok(&with_project(
        sv(&["animation", "clip", "show", node, clip]),
        project,
    ))
}

fn evaluate(h: &Harness, project: &Path, node: &str, path: &str, frame: u64) -> Value {
    h.ok(&with_project(
        sv(&[
            "animation",
            "evaluate",
            node,
            "--path",
            path,
            "--frame",
            &frame.to_string(),
        ]),
        project,
    ))
}

fn f64_value(value: &Value) -> f64 {
    value.as_f64().unwrap_or_else(|| panic!("expected number: {value}"))
}

fn capability_flag<'a>(entry: &'a Value, long: &str) -> &'a Value {
    entry["flags"]
        .as_array()
        .unwrap_or_else(|| panic!("flags array missing: {entry}"))
        .iter()
        .find(|flag| flag["long"] == long || flag["name"] == long)
        .unwrap_or_else(|| panic!("missing capability flag --{long}: {entry}"))
}

#[test]
fn capabilities_help_and_schema_cover_audio_react() {
    let h = Harness::new("m38-audio-react-cap");
    let capabilities = h.global_ok(&["capabilities"]);
    let commands = capabilities.as_array().expect("capabilities array");
    let entry = commands
        .iter()
        .find(|entry| entry["command"] == "audio.react")
        .expect("audio.react capability");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], true);
    assert_eq!(entry["mutating"], true);
    let summary = entry["summary"].as_str().expect("summary");
    assert!(summary.contains("audio-reactive"), "{summary}");
    let flag = |long: &str| capability_flag(entry, long);
    assert_eq!(flag("node")["positional"], true);
    assert_eq!(flag("node")["required"], true);
    for long in [
        "source",
        "feature",
        "target",
        "from",
        "to",
        "smoothing",
        "threshold",
        "curve",
        "frame-range",
        "key-step",
        "fps",
        "clip",
        "project",
    ] {
        let meta = flag(long);
        assert!(
            meta["help"].as_str().is_some_and(|help| !help.is_empty()),
            "--{long} help missing: {meta}"
        );
        assert_eq!(meta["takes_value"], true, "--{long}");
    }
    for long in ["replace", "dry-run"] {
        let meta = flag(long);
        assert!(
            meta["help"].as_str().is_some_and(|help| !help.is_empty()),
            "--{long} help missing: {meta}"
        );
        assert_eq!(meta["takes_value"], false, "--{long}");
    }
    assert_eq!(flag("key-step")["default"], "1");
    assert_eq!(flag("smoothing")["default"], "0");
    assert_eq!(flag("threshold")["default"], "0");
    assert_eq!(flag("curve")["default"], "linear");
    assert_eq!(
        flag("curve")["possible_values"],
        json!(["linear", "ease-in", "ease-out", "exponential"])
    );
    let help = h
        .session
        .command()
        .args(["audio", "react", "--help"])
        .output()
        .expect("run help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    for token in [
        "audio react",
        "<NODE>",
        "--source",
        "--feature",
        "--target",
        "--from",
        "--to",
        "--smoothing",
        "--threshold",
        "--curve",
        "--frame-range",
        "--key-step",
        "--fps",
        "--clip",
        "--replace",
        "--dry-run",
        "audio-react",
        "band:0..7",
        "effect.<index>.<field>",
    ] {
        assert!(help_text.contains(token), "help missing {token}: {help_text}");
    }
    let schema = ninocut_schemas::schema_for("audio-react").expect("audio-react schema");
    assert_eq!(schema.id, "ninocut.audio.react/v1");
    assert!(ninocut_schemas::schema_for("ninocut.audio.react/v1").is_some());
}

#[test]
fn audio_react_bakes_deterministic_opacity_keys_from_file_and_asset() {
    let h = Harness::new("m38-audio-react-bake");
    let project = h.project("ReactOpacity");
    create_rect(&h, &project, "box");
    let tone = h.session.folder.join("tone.wav");
    write_tone(&tone);
    let dry_args = react_args(
        &project,
        "box",
        &pstr(&tone),
        "rms",
        "opacity",
        0.2,
        1.0,
        &["--frame-range", "0:12", "--key-step", "1", "--dry-run"],
    );
    let args = react_args(
        &project,
        "box",
        &pstr(&tone),
        "rms",
        "opacity",
        0.2,
        1.0,
        &["--frame-range", "0:12", "--key-step", "1"],
    );
    let raw_before = std::fs::read(&project).expect("project bytes");
    h.settle_watcher(&project);
    let seq_before = h.state_seq();

    let first = h.raw(&dry_args);
    let second = h.raw(&dry_args);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout, "dry-run output must be deterministic");
    assert!(first.stderr.is_empty());
    let envelope: Value = serde_json::from_slice(&first.stdout).expect("envelope JSON");
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["command"], "audio.react");
    assert_eq!(envelope["ok"], true);
    let dry = envelope["data"].clone();
    assert_eq!(dry["schema"], "ninocut.audio.react/v1");
    ninocut_schemas::validate_document("audio-react", &dry).expect("schema validates");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["applied"], false);
    assert_eq!(dry["changed"], true);
    assert_eq!(dry["node"], "box");
    assert_eq!(dry["clip"], "audio-react");
    assert_eq!(dry["target"], "opacity");
    assert_eq!(dry["path"], "opacity");
    assert_eq!(dry["value_kind"], "scalar");
    assert_eq!(dry["fps"], "30/1");
    assert_eq!(dry["frame_rate"], json!({"numerator": 30, "denominator": 1}));
    assert_eq!(dry["frame_range"], json!({"start": 0, "end": 12}));
    assert_eq!(dry["analysis_frame_count"], 12);
    assert_eq!(dry["key_step"], 1);
    assert_eq!(dry["source"]["kind"], "file");
    assert_eq!(dry["source"]["asset"], Value::Null);
    assert_eq!(dry["source"]["format"], "wav");
    assert_eq!(dry["source"]["sample_rate"], 16_000);
    assert_eq!(dry["source"]["channels"], 1);
    assert_eq!(dry["source"]["sample_frames"], 16_000);
    assert_eq!(dry["feature"], "rms");
    assert_eq!(dry["feature_parameters"]["fft_len"], Value::Null);
    assert_eq!(dry["feature_parameters"]["window_samples_max"], Value::Null);
    assert_eq!(dry["feature_parameters"]["low_cutoff_hz"], 250.0);
    assert_eq!(dry["feature_parameters"]["mid_cutoff_hz"], 2000.0);
    let edges = dry["feature_parameters"]["band_edges_hz"]
        .as_array()
        .expect("band edges");
    assert_eq!(edges.len(), 9);
    assert!((f64_value(&edges[0]) - 20.0).abs() < 1e-9);
    assert!((f64_value(&edges[8]) - 20_000.0).abs() < 1e-6);
    assert_eq!(dry["feature_stats"]["silent"], false);
    assert!(f64_value(&dry["feature_stats"]["raw_max"]) > 0.5);
    assert_eq!(dry["feature_stats"]["normalized_max"], 1.0);
    assert_eq!(dry["response"]["curve"], "linear");
    assert_eq!(dry["response"]["smoothing"], 0.0);
    assert_eq!(dry["response"]["threshold"], 0.0);
    assert!((f64_value(&dry["response"]["from"]) - 0.2).abs() < 1e-6);
    assert!((f64_value(&dry["response"]["to"]) - 1.0).abs() < 1e-6);
    assert_eq!(dry["keyframes"]["count"], 13);
    assert_eq!(dry["keyframes"]["stepped_count"], 12);
    assert_eq!(dry["keyframes"]["first_frame"], 0);
    assert_eq!(dry["keyframes"]["last_frame"], 12);
    assert_eq!(dry["keyframes"]["closing_frame"], 12);
    assert_eq!(dry["keyframes"]["easing"], "linear");
    assert_eq!(dry["keyframes"]["preview_limit"], 5);
    let preview = dry["keyframes"]["preview"].as_array().expect("preview");
    assert_eq!(preview.len(), 5);
    for (index, entry) in preview.iter().enumerate() {
        assert_eq!(entry["frame"], index as u64);
        assert_eq!(entry["value"]["type"], "scalar");
        let value = f64_value(&entry["value"]["value"]);
        assert!((0.2..=1.0).contains(&value), "preview value {value}");
    }
    assert_eq!(preview[0]["local_time"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(preview[1]["local_time"], json!({"numerator": 1, "denominator": 30}));
    assert_eq!(dry["keyframes"]["last_keyframe"]["frame"], 12);
    assert_eq!(
        dry["keyframes"]["last_keyframe"]["local_time"],
        json!({"numerator": 2, "denominator": 5})
    );
    assert_eq!(dry["clip_start"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(dry["clip_duration"], json!({"numerator": 2, "denominator": 5}));
    assert_eq!(dry["created_clip"], true);
    assert_eq!(dry["created_channel"], true);
    assert_eq!(dry["replaced"], false);
    assert_eq!(dry["before"]["revision"], sha256_file(&project));
    assert_ne!(dry["after"]["revision"], dry["before"]["revision"]);
    assert_ne!(dry["after"]["scene_hash"], dry["before"]["scene_hash"]);
    assert_eq!(dry["warnings"], json!([]));
    assert_eq!(dry["limits"]["max_frames"], 100_000);
    assert_eq!(dry["limits"]["preview_limit"], 5);
    assert_eq!(std::fs::read(&project).expect("project bytes"), raw_before);
    assert_eq!(h.state_seq(), seq_before);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(h.state_seq(), seq_before);

    let human = h.human(&dry_args);
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("dry-run"), "{human_text}");
    assert!(human_text.contains("audio-reactive"), "{human_text}");

    let applied = h.ok(&args);
    ninocut_schemas::validate_document("audio-react", &applied).expect("schema validates");
    assert_eq!(applied["dry_run"], false);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["changed"], true);
    assert_eq!(applied["before"], dry["before"]);
    assert_eq!(applied["after"], dry["after"]);
    assert_eq!(applied["after"]["revision"], sha256_file(&project));

    let shown = clip_show(&h, &project, "box", "audio-react");
    let clip = &shown["clip"];
    assert_eq!(clip["start"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(clip["duration"], json!({"numerator": 2, "denominator": 5}));
    let channels = clip["channels"].as_array().expect("channels");
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0]["path"], json!({"channel": "opacity"}));
    let keyframes = channels[0]["keyframes"].as_array().expect("keyframes");
    assert_eq!(keyframes.len(), 13);
    assert_eq!(keyframes[0]["time"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(keyframes[1]["time"], json!({"numerator": 1, "denominator": 30}));
    assert_eq!(keyframes[12]["time"], json!({"numerator": 2, "denominator": 5}));
    assert_eq!(keyframes[0]["easing"], json!({"type": "linear"}));
    for index in 0..=12usize {
        let evaluated = evaluate(&h, &project, "box", "opacity", index as u64);
        let evaluated_value = f64_value(&evaluated["values"]["opacity"]["value"]);
        let key_value = f64_value(&keyframes[index]["value"]["value"]);
        assert!(
            (evaluated_value - key_value).abs() < 1e-6,
            "frame {index}: evaluated {evaluated_value} != key {key_value}"
        );
    }
    for (index, entry) in preview.iter().enumerate() {
        let evaluated = evaluate(&h, &project, "box", "opacity", index as u64);
        let evaluated_value = f64_value(&evaluated["values"]["opacity"]["value"]);
        let preview_value = f64_value(&entry["value"]["value"]);
        assert!((evaluated_value - preview_value).abs() < 1e-6);
    }
    let validation = h.ok(&with_project(sv(&["project", "validate"]), &project));
    assert_eq!(validation["valid"], true);

    // Same audio as a project asset maps the same keys idempotently with --replace.
    h.ok(&with_project(
        sv(&["asset", "import", &pstr(&tone), "--id", "tone"]),
        &project,
    ));
    let bytes_after_asset = std::fs::read(&project).expect("project bytes");
    let asset_args = react_args(
        &project,
        "box",
        "tone",
        "rms",
        "opacity",
        0.2,
        1.0,
        &["--frame-range", "0:12", "--replace"],
    );
    let asset_applied = h.ok(&asset_args);
    ninocut_schemas::validate_document("audio-react", &asset_applied).expect("schema validates");
    assert_eq!(asset_applied["source"]["kind"], "asset");
    assert_eq!(asset_applied["source"]["asset"], "tone");
    assert_eq!(asset_applied["changed"], false);
    assert_eq!(asset_applied["replaced"], true);
    assert_eq!(asset_applied["created_clip"], false);
    assert_eq!(asset_applied["created_channel"], false);
    assert_eq!(asset_applied["before"]["revision"], asset_applied["after"]["revision"]);
    assert_eq!(std::fs::read(&project).expect("project bytes"), bytes_after_asset);
}

#[test]
fn audio_react_target_mapping_covers_scalars_vectors_components_text_and_effects() {
    let h = Harness::new("m38-audio-react-targets");
    let project = h.project("ReactTargets");
    create_rect(&h, &project, "box");
    h.ok(&with_project(
        sv(&[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
            "--position", "0,0,0",
        ]),
        &project,
    ));
    h.ok(&with_project(
        sv(&["node", "create", "--kind", "group", "--id", "grp"]),
        &project,
    ));
    h.ok(&with_project(
        sv(&[
            "node", "update", "box", "--stroke-color", "#ffffff", "--stroke-width", "2",
        ]),
        &project,
    ));
    h.ok(&with_project(
        sv(&["node", "effect", "add", "box", "--type", "blur", "--radius", "2"]),
        &project,
    ));
    let silence = h.session.folder.join("silence.wav");
    write_silence(&silence);
    let source = pstr(&silence);
    let preview_value = |data: &Value| -> Value {
        data["keyframes"]["preview"][0]["value"]["value"].clone()
    };

    let rotation_z = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "rotation.z",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(rotation_z["target"], "rotation.z");
    assert_eq!(rotation_z["value_kind"], "vec3");
    assert_eq!(rotation_z["path"], "transform.rotation");
    assert_eq!(
        preview_value(&rotation_z),
        json!({"x": 5.0, "y": 10.0, "z": 7.0})
    );
    let position_x = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "position.x",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(
        preview_value(&position_x),
        json!({"x": 7.0, "y": 20.0, "z": 30.0})
    );
    let position_y = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "position.y",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(
        preview_value(&position_y),
        json!({"x": 10.0, "y": 7.0, "z": 30.0})
    );
    let scale_uniform = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "scale-uniform",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(scale_uniform["target"], "scale");
    assert_eq!(preview_value(&scale_uniform), json!({"x": 7.0, "y": 7.0, "z": 7.0}));
    let rotation = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "rotation",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&rotation), json!({"x": 7.0, "y": 7.0, "z": 7.0}));
    let scale_y = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "transform.scale.y",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&scale_y), json!({"x": 1.0, "y": 7.0, "z": 3.0}));
    let scale_uniform_x = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "scale-uniform.x",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(scale_uniform_x["target"], "scale.x");
    assert_eq!(scale_uniform_x["path"], "transform.scale");
    assert_eq!(scale_uniform_x["value_kind"], "vec3");
    assert_eq!(
        preview_value(&scale_uniform_x),
        json!({"x": 7.0, "y": 2.0, "z": 3.0})
    );
    let transform_scale_uniform_y = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "transform.scale-uniform.y",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(transform_scale_uniform_y["target"], "scale.y");
    assert_eq!(transform_scale_uniform_y["path"], "transform.scale");
    assert_eq!(
        preview_value(&transform_scale_uniform_y),
        json!({"x": 1.0, "y": 7.0, "z": 3.0})
    );
    let scale_uniform_z = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "scale-uniform.z",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(scale_uniform_z["target"], "scale.z");
    assert_eq!(scale_uniform_z["path"], "transform.scale");
    assert_eq!(
        preview_value(&scale_uniform_z),
        json!({"x": 1.0, "y": 2.0, "z": 7.0})
    );
    let transform_scale_uniform = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "transform.scale-uniform",
        7.0,
        9.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(transform_scale_uniform["target"], "scale");
    assert_eq!(transform_scale_uniform["path"], "transform.scale");
    assert_eq!(
        preview_value(&transform_scale_uniform),
        json!({"x": 7.0, "y": 7.0, "z": 7.0})
    );

    let opacity_high = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "opacity",
        5.0,
        5.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&opacity_high), json!(1.0));
    assert!(opacity_high["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|warning| warning.as_str().is_some_and(|text| text.contains("clamps mapped values to 0..=1"))));
    let opacity_low = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "opacity",
        -2.0,
        -2.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&opacity_low), json!(0.0));

    let font = h.ok(&react_args(
        &project,
        "title",
        &source,
        "rms",
        "style.font_size",
        12.0,
        24.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(font["target"], "style.font_size");
    assert_eq!(preview_value(&font), json!(12.0));
    let spacing = h.ok(&react_args(
        &project,
        "title",
        &source,
        "rms",
        "style.letter_spacing",
        0.0,
        5.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&spacing), json!(0.0));

    let corner = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "corner_radius",
        0.0,
        10.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&corner), json!(0.0));
    let stroke = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "stroke.width",
        1.0,
        3.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(preview_value(&stroke), json!(1.0));

    let blur = h.ok(&react_args(
        &project,
        "box",
        &source,
        "rms",
        "effect.0.radius",
        0.0,
        20.0,
        &["--frame-range", "0:4", "--dry-run"],
    ));
    assert_eq!(blur["target"], "effect.0.radius");
    assert_eq!(blur["path"], "generic.scalar:effect.0.radius");
    assert_eq!(blur["value_kind"], "scalar");
    assert_eq!(preview_value(&blur), json!(0.0));

    let bytes_before = std::fs::read(&project).expect("project bytes");
    let font_on_rect = h.err(
        &react_args(&project, "box", &source, "rms", "style.font_size", 12.0, 24.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(font_on_rect["error"]["message"].as_str().unwrap().contains("requires a text node"));
    let corner_on_group = h.err(
        &react_args(&project, "grp", &source, "rms", "corner_radius", 0.0, 10.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(corner_on_group["error"]["message"].as_str().unwrap().contains("rect or image"));
    let stroke_without_stroke = h.err(
        &react_args(&project, "grp", &source, "rms", "stroke.width", 1.0, 3.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(stroke_without_stroke["error"]["message"].as_str().unwrap().contains("stroke"));
    let wrong_effect_field = h.err(
        &react_args(&project, "box", &source, "rms", "effect.0.brightness", 0.0, 2.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(wrong_effect_field["error"]["message"].as_str().unwrap().contains("blur supports radius"));
    let missing_effect = h.err(
        &react_args(&project, "box", &source, "rms", "effect.1.radius", 0.0, 2.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(missing_effect["error"]["message"].as_str().unwrap().contains("effect index 1"));
    let negative_corner = h.err(
        &react_args(&project, "box", &source, "rms", "corner_radius", -1.0, 2.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(negative_corner["error"]["message"].as_str().unwrap().contains("non-negative"));
    assert_eq!(std::fs::read(&project).expect("project bytes"), bytes_before);
}

#[test]
fn audio_react_replace_preserves_channels_modifiers_and_other_clips() {
    let h = Harness::new("m38-audio-react-replace");
    let project = h.project("ReactReplace");
    create_rect(&h, &project, "box");
    let tone = h.session.folder.join("tone.wav");
    write_tone(&tone);
    let source = pstr(&tone);
    let opacity_args = react_args(
        &project, "box", &source, "rms", "opacity", 0.2, 1.0,
        &["--frame-range", "0:12"],
    );
    let first = h.ok(&opacity_args);
    assert_eq!(first["changed"], true);
    h.ok(&with_project(
        sv(&[
            "animation", "modifier", "add", "box", "audio-react", "--path", "opacity",
            "--type", "loop",
        ]),
        &project,
    ));
    let rotation_args = react_args(
        &project, "box", &source, "rms", "rotation.z", 0.0, 90.0,
        &["--frame-range", "0:12"],
    );
    let second = h.ok(&rotation_args);
    assert_eq!(second["changed"], true);
    assert_eq!(second["created_clip"], false);
    assert_eq!(second["created_channel"], true);
    let clip_before = clip_show(&h, &project, "box", "audio-react");
    let channels_before = clip_before["clip"]["channels"].as_array().expect("channels");
    assert_eq!(channels_before.len(), 2);
    let opacity_before = channels_before
        .iter()
        .find(|channel| channel["path"]["channel"] == "opacity")
        .expect("opacity channel");
    assert_eq!(opacity_before["modifiers"], json!([{"type": "loop"}]));
    let rotation_before = channels_before
        .iter()
        .find(|channel| channel["path"]["channel"] == "rotation")
        .expect("rotation channel")
        .clone();

    let raw_before_conflict = std::fs::read(&project).expect("project bytes");
    let conflict_args = react_args(
        &project, "box", &source, "rms", "opacity", 0.5, 1.0,
        &["--frame-range", "0:12"],
    );
    let conflict = h.err(&conflict_args, "invalid_state");
    let message = conflict["error"]["message"].as_str().expect("message");
    assert!(message.contains("already has channel"), "{message}");
    assert!(message.contains("--replace"), "{message}");
    assert_eq!(conflict["error"]["context"]["node"], "box");
    assert_eq!(conflict["error"]["context"]["clip"], "audio-react");
    assert_eq!(std::fs::read(&project).expect("project bytes"), raw_before_conflict);

    let replaced = h.ok(&{
        let mut args = conflict_args.clone();
        args.push("--replace".to_owned());
        args
    });
    assert_eq!(replaced["changed"], true);
    assert_eq!(replaced["replaced"], true);
    assert_eq!(replaced["created_channel"], false);
    assert_eq!(replaced["created_clip"], false);
    let clip_after = clip_show(&h, &project, "box", "audio-react");
    let channels_after = clip_after["clip"]["channels"].as_array().expect("channels");
    assert_eq!(channels_after.len(), 2);
    let opacity_after = channels_after
        .iter()
        .find(|channel| channel["path"]["channel"] == "opacity")
        .expect("opacity channel");
    assert_eq!(opacity_after["modifiers"], json!([{"type": "loop"}]));
    assert_ne!(opacity_after["keyframes"], opacity_before["keyframes"]);
    let first_replaced = f64_value(&opacity_after["keyframes"][0]["value"]["value"]);
    assert!((0.5..=1.0).contains(&first_replaced), "replaced value {first_replaced}");
    let rotation_after = channels_after
        .iter()
        .find(|channel| channel["path"]["channel"] == "rotation")
        .expect("rotation channel");
    assert_eq!(rotation_after, &rotation_before);

    // A custom clip id leaves the default clip and other clips untouched.
    let intro_args = react_args(
        &project, "box", &source, "rms", "position.x", 0.0, 50.0,
        &["--frame-range", "0:4", "--clip", "intro"],
    );
    let intro = h.ok(&intro_args);
    assert_eq!(intro["clip"], "intro");
    assert_eq!(intro["created_clip"], true);
    assert_eq!(intro["created_channel"], true);
    let default_clip = clip_show(&h, &project, "box", "audio-react");
    assert_eq!(default_clip["clip"]["channels"].as_array().expect("channels").len(), 2);
    let intro_clip = clip_show(&h, &project, "box", "intro");
    assert_eq!(intro_clip["clip"]["channels"].as_array().expect("channels").len(), 1);
    assert_eq!(intro_clip["clip"]["duration"], json!({"numerator": 2, "denominator": 15}));

    // Existing clip span is respected; a range past the clip end fails typed without writes.
    let bytes_before = std::fs::read(&project).expect("project bytes");
    let outside = h.err(
        &react_args(
            &project, "box", &source, "rms", "position.y", 0.0, 10.0,
            &["--frame-range", "0:6", "--clip", "intro"],
        ),
        "invalid_argument",
    );
    assert!(
        outside["error"]["message"]
            .as_str()
            .unwrap()
            .contains("outside target clip span"),
        "{outside}"
    );
    assert_eq!(std::fs::read(&project).expect("project bytes"), bytes_before);
    h.ok(&with_project(
        sv(&["animation", "clip", "update", "box", "intro", "--duration-frames", "10"]),
        &project,
    ));
    let extended = h.ok(&react_args(
        &project, "box", &source, "rms", "scale.y", 1.0, 2.0,
        &["--frame-range", "0:6", "--clip", "intro"],
    ));
    assert_eq!(extended["created_clip"], false);
    assert_eq!(extended["created_channel"], true);
    let intro_clip = clip_show(&h, &project, "box", "intro");
    assert_eq!(intro_clip["clip"]["channels"].as_array().expect("channels").len(), 2);
}

#[test]
fn audio_react_frame_range_key_step_default_and_clip_start_semantics() {
    let h = Harness::new("m38-audio-react-range");
    let project = h.project("ReactRange");
    create_rect(&h, &project, "box");
    let tone = h.session.folder.join("tone.wav");
    write_tone(&tone);
    let source = pstr(&tone);

    let default_range = h.ok(&react_args(
        &project, "box", &source, "rms", "opacity", 0.2, 1.0, &["--dry-run"],
    ));
    assert_eq!(default_range["frame_range"], json!({"start": 0, "end": 30}));
    assert_eq!(default_range["analysis_frame_count"], 30);
    assert_eq!(default_range["keyframes"]["count"], 31);
    assert_eq!(default_range["keyframes"]["last_frame"], 30);
    assert_eq!(
        default_range["clip_duration"],
        json!({"numerator": 1, "denominator": 1})
    );

    let matching_fps = h.ok(&react_args(
        &project, "box", &source, "rms", "opacity", 0.2, 1.0,
        &["--frame-range", "0:4", "--fps", "30/1", "--dry-run"],
    ));
    assert_eq!(matching_fps["fps"], "30/1");
    let range = react_args(
        &project, "box", &source, "rms", "opacity", 0.2, 1.0,
        &["--frame-range", "5:12", "--key-step", "3"],
    );
    let dry = h.ok(&{
        let mut args = range.clone();
        args.push("--dry-run".to_owned());
        args
    });
    ninocut_schemas::validate_document("audio-react", &dry).expect("schema validates");
    assert_eq!(dry["frame_range"], json!({"start": 5, "end": 12}));
    assert_eq!(dry["analysis_frame_count"], 7);
    assert_eq!(dry["key_step"], 3);
    assert_eq!(dry["keyframes"]["count"], 4);
    assert_eq!(dry["keyframes"]["stepped_count"], 3);
    assert_eq!(dry["keyframes"]["first_frame"], 5);
    assert_eq!(dry["keyframes"]["last_frame"], 12);
    let preview = dry["keyframes"]["preview"].as_array().expect("preview");
    let frames: Vec<u64> = preview
        .iter()
        .map(|entry| entry["frame"].as_u64().expect("frame"))
        .collect();
    assert_eq!(frames, vec![5, 8, 11, 12]);
    assert_eq!(dry["clip_start"], json!({"numerator": 1, "denominator": 6}));
    assert_eq!(dry["clip_duration"], json!({"numerator": 7, "denominator": 30}));
    assert_eq!(preview[0]["local_time"], json!({"numerator": 0, "denominator": 1}));
    assert_eq!(preview[1]["local_time"], json!({"numerator": 1, "denominator": 10}));
    assert_eq!(preview[2]["local_time"], json!({"numerator": 1, "denominator": 5}));
    assert_eq!(preview[3]["local_time"], json!({"numerator": 7, "denominator": 30}));

    let applied = h.ok(&range);
    assert_eq!(applied["changed"], true);
    let shown = clip_show(&h, &project, "box", "audio-react");
    assert_eq!(shown["clip"]["start"], json!({"numerator": 1, "denominator": 6}));
    assert_eq!(shown["clip"]["duration"], json!({"numerator": 7, "denominator": 30}));
    for entry in preview {
        let frame = entry["frame"].as_u64().expect("frame");
        let evaluated = evaluate(&h, &project, "box", "opacity", frame);
        let value = f64_value(&evaluated["values"]["opacity"]["value"]);
        assert!((value - f64_value(&entry["value"]["value"])).abs() < 1e-6);
    }
    let before_clip = evaluate(&h, &project, "box", "opacity", 4);
    assert_eq!(before_clip["values"], json!({}));
    let at_clip_end = evaluate(&h, &project, "box", "opacity", 12);
    assert!(at_clip_end["values"]["opacity"]["value"].is_number());
    let after_clip = evaluate(&h, &project, "box", "opacity", 13);
    assert_eq!(after_clip["values"], json!({}));

    let bytes_before = std::fs::read(&project).expect("project bytes");
    let earlier_range = h.err(
        &react_args(
            &project, "box", &source, "rms", "position.x", 0.0, 10.0,
            &["--frame-range", "0:4"],
        ),
        "invalid_argument",
    );
    assert!(
        earlier_range["error"]["message"]
            .as_str()
            .unwrap()
            .contains("outside target clip span")
    );
    let mismatch_fps = h.err(
        &react_args(
            &project, "box", &source, "rms", "opacity", 0.2, 1.0,
            &["--frame-range", "5:8", "--fps", "60/1"],
        ),
        "invalid_argument",
    );
    assert!(mismatch_fps["error"]["message"].as_str().unwrap().contains("does not match project frame rate"));
    let zero_step = h.err(
        &react_args(
            &project, "box", &source, "rms", "opacity", 0.2, 1.0,
            &["--frame-range", "5:8", "--key-step", "0"],
        ),
        "invalid_argument",
    );
    assert!(zero_step["error"]["message"].as_str().unwrap().contains("--key-step"));
    assert_eq!(std::fs::read(&project).expect("project bytes"), bytes_before);
}

#[test]
fn audio_react_feature_fixtures_normalization_and_silence() {
    let h = Harness::new("m38-audio-react-features");
    let project = h.project("ReactFeatures");
    create_rect(&h, &project, "box");
    let folder = &h.session.folder;
    let silence = folder.join("silence.wav");
    write_silence(&silence);
    let low = folder.join("low.wav");
    write_pcm16_wav(&low, 16_000, 1, &sine_pcm16(16_000, 16_000, 60.0, 0.8));
    let mid = folder.join("mid.wav");
    write_pcm16_wav(&mid, 16_000, 1, &sine_pcm16(16_000, 16_000, 440.0, 0.8));
    let high = folder.join("high.wav");
    write_pcm16_wav(&high, 16_000, 1, &sine_pcm16(16_000, 16_000, 3000.0, 0.8));
    let stats_range = ["--frame-range", "0:10", "--dry-run"];
    let raw_row = |source: &Path, feature: &str| -> Value {
        let data = h.ok(&react_args(
            &project,
            "box",
            &pstr(source),
            feature,
            "opacity",
            0.0,
            1.0,
            &stats_range,
        ));
        ninocut_schemas::validate_document("audio-react", &data).expect("schema validates");
        data
    };

    let silent = raw_row(&silence, "rms");
    assert_eq!(silent["feature_stats"]["silent"], true);
    assert_eq!(silent["feature_stats"]["raw_max"], 0.0);
    assert_eq!(silent["feature_stats"]["normalized_max"], 0.0);
    assert_eq!(silent["feature_stats"]["scale"], 0.0);
    assert_eq!(silent["response"]["processed_max"], 0.0);
    assert!((f64_value(&silent["keyframes"]["preview"][0]["value"]["value"]) - 0.0).abs() < 1e-6);
    assert!(silent["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|warning| warning.as_str().is_some_and(|text| text.contains("silence epsilon"))));

    let low_on_low = raw_row(&low, "low");
    let mid_on_low = raw_row(&low, "mid");
    let high_on_low = raw_row(&low, "high");
    let mid_on_mid = raw_row(&mid, "mid");
    let low_on_mid = raw_row(&mid, "low");
    let band3_on_mid = raw_row(&mid, "band:3");
    let band0_on_mid = raw_row(&mid, "band:0");
    let high_on_high = raw_row(&high, "high");
    let low_on_high = raw_row(&high, "low");
    let low_max = f64_value(&low_on_low["feature_stats"]["raw_max"]);
    let mid_low_max = f64_value(&mid_on_low["feature_stats"]["raw_max"]);
    let high_low_max = f64_value(&high_on_low["feature_stats"]["raw_max"]);
    let mid_max = f64_value(&mid_on_mid["feature_stats"]["raw_max"]);
    let low_mid_max = f64_value(&low_on_mid["feature_stats"]["raw_max"]);
    let band3_max = f64_value(&band3_on_mid["feature_stats"]["raw_max"]);
    let band0_max = f64_value(&band0_on_mid["feature_stats"]["raw_max"]);
    let high_max = f64_value(&high_on_high["feature_stats"]["raw_max"]);
    let low_high_max = f64_value(&low_on_high["feature_stats"]["raw_max"]);
    assert!(low_max > 0.05, "low_max {low_max}");
    assert!(mid_max > 0.05, "mid_max {mid_max}");
    assert!(high_max > 0.05, "high_max {high_max}");
    assert!(mid_low_max < low_max * 0.05, "mid_on_low {mid_low_max}");
    assert!(high_low_max < low_max * 0.05, "high_on_low {high_low_max}");
    assert!(low_mid_max < mid_max * 0.05, "low_on_mid {low_mid_max}");
    assert!(low_high_max < high_max * 0.05, "low_on_high {low_high_max}");
    for data in [&low_on_low, &mid_on_mid, &high_on_high, &band3_on_mid] {
        assert_eq!(data["feature_stats"]["silent"], false);
        assert_eq!(data["feature_stats"]["normalized_max"], 1.0);
        assert_eq!(data["feature_stats"]["scale"], data["feature_stats"]["raw_max"]);
    }
    assert!(band3_max > mid_max * 0.5, "band3 {band3_max} vs mid {mid_max}");
    assert!(band0_max < band3_max * 0.05, "band0 {band0_max} vs band3 {band3_max}");
    assert_eq!(band3_on_mid["feature_parameters"]["fft_len"], 1024);
    assert_eq!(band3_on_mid["feature_parameters"]["window_samples_max"], 534);

    // Onset: silence frames then tone onset at frame 3 (1600 samples / 16000 Hz * 30 fps).
    let step = folder.join("step.wav");
    let mut step_samples = vec![0i16; 16_000];
    step_samples[1600..16000].copy_from_slice(&sine_pcm16(16_000, 14_400, 440.0, 0.8));
    write_pcm16_wav(&step, 16_000, 1, &step_samples);
    let onset = h.ok(&react_args(
        &project,
        "box",
        &pstr(&step),
        "onset",
        "opacity",
        0.0,
        1.0,
        &stats_range,
    ));
    ninocut_schemas::validate_document("audio-react", &onset).expect("schema validates");
    assert_eq!(onset["feature_stats"]["silent"], false);
    assert_eq!(onset["feature_stats"]["normalized_max"], 1.0);
    let onset_preview = onset["keyframes"]["preview"].as_array().expect("preview");
    for index in 0..3 {
        assert_eq!(onset_preview[index]["value"]["value"], 0.0, "onset frame {index}");
    }
    assert!(
        f64_value(&onset_preview[3]["value"]["value"]) > 0.5,
        "onset frame 3: {}",
        onset_preview[3]
    );

    // Float32 WAV decodes through the same deterministic pipeline as PCM16.
    let mid_float = folder.join("mid-float.wav");
    write_float32_wav(&mid_float, 16_000, 1, &sine_f32(16_000, 16_000, 440.0, 0.8));
    let pcm_rms = raw_row(&mid, "rms");
    let float_rms = raw_row(&mid_float, "rms");
    let pcm_rms_max = f64_value(&pcm_rms["feature_stats"]["raw_max"]);
    let float_rms_max = f64_value(&float_rms["feature_stats"]["raw_max"]);
    assert!((pcm_rms_max - 0.8 / 2.0_f64.sqrt()).abs() < 0.01, "pcm rms {pcm_rms_max}");
    assert!((pcm_rms_max - float_rms_max).abs() < 0.01, "float rms {float_rms_max} vs pcm {pcm_rms_max}");
    assert_eq!(float_rms["source"]["format"], "wav");

    // Stereo mixdown is the arithmetic mean: opposite-polarity channels cancel.
    let stereo = folder.join("stereo-cancel.wav");
    let left = sine_pcm16(16_000, 16_000, 440.0, 0.8);
    let mut interleaved = Vec::with_capacity(32_000);
    for sample in &left {
        interleaved.push(*sample);
        interleaved.push(-*sample);
    }
    write_pcm16_wav(&stereo, 16_000, 2, &interleaved);
    let cancelled = raw_row(&stereo, "rms");
    assert_eq!(cancelled["source"]["channels"], 2);
    assert_eq!(cancelled["feature_stats"]["silent"], true);
    assert_eq!(cancelled["feature_stats"]["raw_max"], 0.0);

    // Short audio is zero-padded beyond the end and reports a warning.
    let short = folder.join("short.wav");
    write_pcm16_wav(&short, 16_000, 1, &sine_pcm16(16_000, 160, 440.0, 0.8));
    let short_high = raw_row(&short, "high");
    assert_eq!(short_high["analysis_frame_count"], 10);
    assert_eq!(short_high["keyframes"]["count"], 11);
    assert!(short_high["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|warning| warning.as_str().is_some_and(|text| text.contains("zero-padded"))));
}

#[test]
fn audio_react_typed_errors_leave_project_and_watcher_untouched() {
    let h = Harness::new("m38-audio-react-errors");
    let project = h.project("ReactErrors");
    create_rect(&h, &project, "box");
    h.ok(&with_project(
        sv(&["node", "create", "--kind", "group", "--id", "grp"]),
        &project,
    ));
    h.ok(&with_project(
        sv(&["node", "create", "--kind", "text", "--id", "title", "--content", "Hi"]),
        &project,
    ));
    let folder = &h.session.folder;
    let tone = folder.join("tone.wav");
    write_tone(&tone);
    let source = pstr(&tone);
    let bad_format = folder.join("bad.xyz");
    std::fs::write(&bad_format, b"not audio at all").expect("write bad source");
    let outside = std::env::temp_dir().join(format!(
        "ninocut-m38-audio-react-outside-{}.wav",
        std::process::id()
    ));
    write_pcm16_wav(&outside, 16_000, 1, &sine_pcm16(16_000, 1600, 440.0, 0.8));
    let raw_before = std::fs::read(&project).expect("project bytes");
    let state_before = h.settle_watcher(&project);
    let seq_before = h.state_seq();

    let missing_node = h.err(
        &react_args(&project, "ghost", &source, "rms", "opacity", 0.0, 1.0, &["--dry-run"]),
        "not_found",
    );
    let message = missing_node["error"]["message"].as_str().expect("message");
    assert!(message.contains("ghost"), "{message}");
    assert_eq!(missing_node["error"]["context"]["node"], "ghost");

    let bad_feature = h.err(
        &react_args(&project, "box", &source, "tempo", "opacity", 0.0, 1.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(bad_feature["error"]["message"].as_str().unwrap().contains("band:0..=7"));
    let bad_band = h.err(
        &react_args(&project, "box", &source, "band:8", "opacity", 0.0, 1.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(bad_band["error"]["message"].as_str().unwrap().contains("band:0..=7"));
    let bad_target = h.err(
        &react_args(&project, "box", &source, "rms", "opacity.x", 0.0, 1.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(bad_target["error"]["message"].as_str().unwrap().contains("unknown audio react target"));
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--smoothing", "9", "--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--threshold", "1.5", "--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--frame-range", "5:5", "--dry-run"]),
        "invalid_argument",
    );
    let too_many = h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--frame-range", "0:100001", "--dry-run"]),
        "invalid_argument",
    );
    assert!(too_many["error"]["message"].as_str().unwrap().contains("100000"));
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--frame-range", "0:4", "--fps", "24/1", "--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--frame-range", "0:4", "--key-step", "0", "--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "box", &source, "rms", "corner_radius", -1.0, 2.0, &["--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "title", &source, "rms", "effect.0.radius", 0.0, 1.0, &["--dry-run"]),
        "invalid_argument",
    );
    h.err(
        &react_args(&project, "box", &pstr(&folder.join("missing.wav")), "rms", "opacity", 0.0, 1.0, &["--dry-run"]),
        "not_found",
    );
    let unsupported = h.err(
        &react_args(&project, "box", &pstr(&bad_format), "rms", "opacity", 0.0, 1.0, &["--dry-run"]),
        "invalid_argument",
    );
    assert!(unsupported["error"]["message"].as_str().unwrap().contains("unsupported") || unsupported["error"]["message"].as_str().unwrap().contains("audio"));
    let outside_err = h.err(
        &react_args(&project, "box", &pstr(&outside), "rms", "opacity", 0.0, 1.0, &["--dry-run"]),
        "invalid_state",
    );
    assert!(outside_err["error"]["message"].as_str().unwrap().contains("outside the session folder"));
    let _ = std::fs::remove_file(&outside);

    // A failing spectral limit (020000 Hz source is rejected by decoder; use bounded work via fps)
    // Invalid clip id is rejected before any write.
    h.err(
        &react_args(&project, "box", &source, "rms", "opacity", 0.0, 1.0, &["--clip", "bad ..id", "--dry-run"]),
        "invalid_argument",
    );

    assert_eq!(std::fs::read(&project).expect("project bytes"), raw_before);
    assert_eq!(h.state_seq(), seq_before);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(h.state_seq(), seq_before);
    assert_eq!(
        std::fs::read_to_string(h.state_path()).unwrap_or_default(),
        state_before
    );
}

#[test]
fn audio_react_baked_channel_evaluates_renders_and_inspects() {
    let h = Harness::new("m38-audio-react-render");
    let project = h.project("ReactRender");
    h.ok(&with_project(
        sv(&[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "100,100", "--position",
            "100,100,0", "--anchor", "0.5,0.5", "--anchor-mode", "pivot", "--fill", "#ffffff",
        ]),
        &project,
    ));
    let step = h.session.folder.join("step.wav");
    let mut step_samples = vec![0i16; 16_000];
    step_samples[1600..16000].copy_from_slice(&sine_pcm16(16_000, 14_400, 440.0, 0.8));
    write_pcm16_wav(&step, 16_000, 1, &step_samples);
    let applied = h.ok(&react_args(
        &project,
        "box",
        &pstr(&step),
        "onset",
        "opacity",
        0.1,
        1.0,
        &["--frame-range", "0:10"],
    ));
    assert_eq!(applied["changed"], true);
    ninocut_schemas::validate_document("audio-react", &applied).expect("schema validates");
    let validation = h.ok(&with_project(sv(&["project", "validate"]), &project));
    assert_eq!(validation["valid"], true);

    let frame0 = evaluate(&h, &project, "box", "opacity", 0);
    let frame3 = evaluate(&h, &project, "box", "opacity", 3);
    let value0 = f64_value(&frame0["values"]["opacity"]["value"]);
    let value3 = f64_value(&frame3["values"]["opacity"]["value"]);
    assert!(value0 < 0.5, "frame0 {value0}");
    assert!(value3 > 0.5, "frame3 {value3}");
    assert!(value3 > value0);

    let first_png = h.session.folder.join("frame0.png");
    let later_png = h.session.folder.join("frame3.png");
    h.ok(&sv(&[
        "render",
        "start",
        &pstr(&project),
        "--output",
        &pstr(&first_png),
        "--frame",
        "0",
        "--backend",
        "cpu",
    ]));
    h.ok(&sv(&[
        "render",
        "start",
        &pstr(&project),
        "--output",
        &pstr(&later_png),
        "--frame",
        "3",
        "--backend",
        "cpu",
    ]));
    let first_frame = ninocut_render::Frame::load_png(&first_png).expect("load frame 0");
    let later_frame = ninocut_render::Frame::load_png(&later_png).expect("load frame 3");
    let dark = first_frame.pixel(100, 100).expect("pixel frame 0");
    let bright = later_frame.pixel(100, 100).expect("pixel frame 3");
    assert!(
        bright[0] > dark[0] && bright[1] > dark[1] && bright[2] > dark[2],
        "rendered opacity animation did not brighten the node: frame0 {dark:?}, frame3 {bright:?}"
    );

    let inspected = h.ok(&sv(&[
        "inspect",
        "--project",
        &pstr(&project),
        "--frame",
        "3",
        "--values",
        "--backend",
        "cpu",
    ]));
    assert_eq!(inspected["frame"], 3);
    let inspected_opacity = f64_value(&inspected["sampled_values"]["box"]["opacity"]["value"]);
    assert!((inspected_opacity - value3).abs() < 1e-6, "inspect opacity {inspected_opacity} != evaluate {value3}");
    let human = h.human(&with_project(sv(&["project", "validate"]), &project));
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
}
