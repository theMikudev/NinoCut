//! M28 audio effect CLI + render audio plugin integration coverage.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_plugin_builder::builder::{build, BuildRequest};
use serde_json::{json, Value};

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

fn build_plugin(source: &Path, manifest: Value, ncut: &str) -> PathBuf {
    std::fs::create_dir_all(source).expect("create plugin source");
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    std::fs::write(source.join("README.md"), "# Test audio plugin\n").expect("write readme");
    std::fs::write(source.join("effect.ncut"), ncut).expect("write effect source");
    build(&BuildRequest {
        dir: source.to_path_buf(),
        out: None,
        check: false,
    })
    .expect("build audio plugin");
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

fn install_gain_plugin(session: &TestSession, plugin_root: &Path, root: &Path) -> PathBuf {
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.audiogain",
        "name": "Audio Gain",
        "type": "effect",
        "description": "Multiplies interleaved f32 audio samples.",
        "author": "NinoCut tests",
        "license": "MIT",
        "effect": {
            "name": "Audio Gain",
            "media": "audio",
            "params": [
                { "name": "gain", "type": "float", "default": 0.5, "min": 0.0, "max": 4.0 }
            ],
            "presets": [
                { "name": "loud", "description": "Double amplitude.", "params": { "gain": 2.0 } }
            ]
        }
    });
    let source = build_plugin(
        &root.join("plugin-sources").join("gain"),
        manifest,
        "audio {\n  out = out * param(\"gain\");\n}\n",
    );
    install_plugin(session, plugin_root, &source);
    source
}

fn install_swap_plugin(session: &TestSession, plugin_root: &Path, root: &Path) -> PathBuf {
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.audioswap",
        "name": "Audio Swap",
        "type": "effect",
        "effect": {
            "name": "Audio Swap",
            "media": "audio"
        }
    });
    let source = build_plugin(
        &root.join("plugin-sources").join("swap"),
        manifest,
        "audio {\n  let other = 1.0 - channel;\n  out = input_at(other, index);\n}\n",
    );
    install_plugin(session, plugin_root, &source);
    source
}

fn install_image_plugin(session: &TestSession, plugin_root: &Path, root: &Path) {
    let source = root.join("plugin-sources").join("image");
    std::fs::create_dir_all(&source).expect("create image plugin source");
    std::fs::write(source.join("plugin.wasm"), b"\0asm\x01\0\0\0").expect("write wasm");
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&json!({
            "schema": "ninocut.plugin/v3",
            "id": "com.example.imageonly",
            "name": "Image Only",
            "type": "effect",
            "effect": {
                "name": "Image Only",
                "media": "image"
            }
        }))
        .unwrap(),
    )
    .expect("write image manifest");
    install_plugin(session, plugin_root, &source);
}

fn write_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize, constant: i16) {
    let samples = vec![constant; frames * usize::from(channels)];
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| ((index as f32 * 0.05).sin() * 9_000.0) as i16)
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn write_stereo_ramp_wav(path: &Path, frames: usize) {
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        samples.push(1000i16 + (frame % 7) as i16);
        samples.push(2000i16 + (frame % 5) as i16);
    }
    let audio = ninocut_codec::AudioBuffer::new(48_000, 2, samples).expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn mean_abs(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples
        .iter()
        .map(|sample| f64::from(i32::from(*sample).abs()))
        .sum::<f64>()
        / samples.len() as f64
}

fn assert_scaled(actual: &[i16], expected: &[i16]) {
    assert_eq!(actual.len(), expected.len());
    for (index, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (i32::from(*a) - i32::from(*b)).abs() <= 1,
            "sample {index}: expected {b}, got {a}"
        );
    }
}

#[test]
fn audio_effect_capabilities_and_gain_params_presets_and_multichannel() {
    let session = TestSession::new("m28-audio-effect");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    install_gain_plugin(&session, &plugin_root, &root);

    let capability = global_ok(&session, &plugin_root, &["capabilities", "audio.effect"]);
    let entries = capability.as_array().expect("capability array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["command"], "audio.effect");
    assert_eq!(entries[0]["implemented"], true);
    assert_eq!(entries[0]["requires_session"], true);
    assert_eq!(entries[0]["mutating"], true);
    let flags = entries[0]["flags"].as_array().expect("flags");
    for name in ["plugin", "effect-params", "effect-preset"] {
        assert!(
            flags.iter().any(|flag| flag["long"] == name),
            "missing flag {name}: {flags:?}"
        );
    }

    let input = root.join("audio-input.wav");
    write_wav(&input, 48_000, 1, 240, 1000);
    let output = root.join("audio-gain.wav");
    let payload = ok(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&input),
            &path_str(&output),
            "--plugin",
            "com.example.audiogain",
            "--effect-params",
            r#"{"gain":0.25}"#,
        ],
    );
    assert_eq!(payload["plugin_id"], "com.example.audiogain");
    assert_eq!(payload["media"], "audio");
    assert_eq!(payload["sample_rate"], 48_000);
    assert_eq!(payload["channels"], 1);
    assert_eq!(payload["frames"], 240);
    assert_eq!(payload["output"], common::display_canonical(&output));
    assert!(payload["fuel_used"].as_u64().is_some());
    assert!((payload["duration_seconds"].as_f64().unwrap() - 240.0 / 48_000.0).abs() < 1e-9);
    assert_eq!(payload["analysis"]["sample_rate"], 48_000);
    assert_eq!(payload["analysis"]["channels"], 1);
    assert_eq!(payload["analysis"]["frames"], 240);
    let decoded = ninocut_codec::decode_wav_pcm16(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(decoded.samples().len(), 240);
    assert_scaled(decoded.samples(), &vec![250i16; 240]);

    let preset_output = root.join("audio-loud.wav");
    let preset_payload = ok(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&input),
            &path_str(&preset_output),
            "--plugin",
            "com.example.audiogain",
            "--effect-preset",
            "loud",
        ],
    );
    assert_eq!(preset_payload["frames"], 240);
    let decoded = ninocut_codec::decode_wav_pcm16(&std::fs::read(&preset_output).unwrap()).unwrap();
    assert_scaled(decoded.samples(), &vec![2000i16; 240]);

    let override_output = root.join("audio-override.wav");
    ok(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&input),
            &path_str(&override_output),
            "--plugin",
            "com.example.audiogain",
            "--effect-preset",
            "loud",
            "--effect-params",
            r#"{"gain":0.5}"#,
        ],
    );
    let decoded =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&override_output).unwrap()).unwrap();
    assert_scaled(decoded.samples(), &vec![500i16; 240]);

    let multichannel = root.join("audio-3ch.wav");
    write_wav(&multichannel, 44_100, 3, 120, 2000);
    let multichannel_output = root.join("audio-3ch-out.wav");
    let payload = ok(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&multichannel),
            &path_str(&multichannel_output),
            "--plugin",
            "com.example.audiogain",
            "--effect-params",
            r#"{"gain":0.5}"#,
        ],
    );
    assert_eq!(payload["sample_rate"], 44_100);
    assert_eq!(payload["channels"], 3);
    assert_eq!(payload["frames"], 120);
    assert_eq!(payload["analysis"]["channels"], 3);
    let decoded = ninocut_codec::decode_wav_pcm16(&std::fs::read(&multichannel_output).unwrap())
        .unwrap();
    assert_eq!(decoded.channels(), 3);
    assert_scaled(decoded.samples(), &vec![1000i16; 360]);

    let human = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
        .args([
            "audio",
            "effect",
            &path_str(&input),
            &path_str(&root.join("audio-human.wav")),
            "--plugin",
            "com.example.audiogain",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run human audio effect");
    assert!(human.status.success());
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("applied audio plugin com.example.audiogain"), "{stdout}");
}

#[test]
fn audio_effect_stereo_swap_and_errors() {
    let session = TestSession::new("m28-audio-effect-errors");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    install_gain_plugin(&session, &plugin_root, &root);
    install_swap_plugin(&session, &plugin_root, &root);
    install_image_plugin(&session, &plugin_root, &root);

    let stereo = root.join("stereo.wav");
    write_stereo_ramp_wav(&stereo, 150);
    let swapped = root.join("swapped.wav");
    let payload = ok(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&swapped),
            "--plugin",
            "com.example.audioswap",
        ],
    );
    assert_eq!(payload["plugin_id"], "com.example.audioswap");
    assert_eq!(payload["channels"], 2);
    assert_eq!(payload["frames"], 150);
    let decoded = ninocut_codec::decode_wav_pcm16(&std::fs::read(&swapped).unwrap()).unwrap();
    let expected: Vec<i16> = (0..150)
        .flat_map(|frame| [2000i16 + (frame % 5) as i16, 1000i16 + (frame % 7) as i16])
        .collect();
    assert_scaled(decoded.samples(), &expected);

    // Wrong media plugin (image effect) is a typed invalid_argument.
    let image_out = root.join("image-reject.wav");
    let failure = err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&image_out),
            "--plugin",
            "com.example.imageonly",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("audio effect"));
    assert!(!image_out.exists());

    // Silent/image input is rejected typed without output.
    let png = root.join("silent.png");
    let frame = ninocut_codec::Frame::new(4, 4, [255u8, 0, 0, 255].repeat(16)).unwrap();
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();
    let silent_out = root.join("silent-reject.wav");
    err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&png),
            &path_str(&silent_out),
            "--plugin",
            "com.example.audiogain",
        ],
        "invalid_argument",
    );
    assert!(!silent_out.exists());

    // Missing plugin, bad preset/params, bad output extension, disabled plugin.
    err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&root.join("missing.wav")),
            "--plugin",
            "com.example.missing",
        ],
        "not_found",
    );
    err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&root.join("bad-preset.wav")),
            "--plugin",
            "com.example.audiogain",
            "--effect-preset",
            "missing",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&root.join("bad-params.wav")),
            "--plugin",
            "com.example.audiogain",
            "--effect-params",
            r#"{"gain":"loud"}"#,
        ],
        "invalid_argument",
    );
    let bad_extension = root.join("bad-extension.mp3");
    err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&bad_extension),
            "--plugin",
            "com.example.audiogain",
        ],
        "invalid_argument",
    );
    assert!(!bad_extension.exists());

    global_ok(
        &session,
        &plugin_root,
        &["plugin", "disable", "com.example.audiogain"],
    );
    let disabled_out = root.join("disabled.wav");
    let failure = err(
        &session,
        &plugin_root,
        &[
            "audio",
            "effect",
            &path_str(&stereo),
            &path_str(&disabled_out),
            "--plugin",
            "com.example.audiogain",
        ],
        "invalid_state",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("disabled"));
    assert!(!disabled_out.exists());
}

fn create_project(session: &TestSession, plugin_root: &Path, name: &str) {
    ok(session, plugin_root, &["project", "create", name]);
    ok(
        session,
        plugin_root,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "10"],
    );
    ok(
        session,
        plugin_root,
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "4,4", "--fill",
            "#ffffff",
        ],
    );
}

#[test]
fn render_audio_effect_mp4_webm_split_dry_run_and_errors() {
    let session = TestSession::new("m28-render-audio-effect");
    let root = session.root.clone();
    let plugin_root = root.join("plugins");
    install_gain_plugin(&session, &plugin_root, &root);
    install_image_plugin(&session, &plugin_root, &root);
    create_project(&session, &plugin_root, "RenderAudioEffect");

    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 4_800);
    let source_abs = mean_abs(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&tone).unwrap())
            .unwrap()
            .samples(),
    );

    // Baseline MP4 without plugin.
    let baseline_mp4 = root.join("baseline.mp4");
    ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&baseline_mp4),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--backend",
            "cpu",
        ],
    );
    let (_, baseline_audio) =
        ninocut_codec::decode_native_mp4(&std::fs::read(&baseline_mp4).unwrap()).unwrap();
    let baseline_abs = mean_abs(baseline_audio.expect("baseline audio").samples());
    assert!(baseline_abs > 100.0, "baseline audio should be audible");

    // MP4 with JSON parameter gain 0.25.
    let plugin_mp4 = root.join("plugin.mp4");
    let rendered = ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&plugin_mp4),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--audio-effect-params",
            r#"{"gain":0.25}"#,
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["audio_codec"], "aac");
    let plugin_summary = &rendered["audio"]["plugin"];
    assert_eq!(plugin_summary["plugin_id"], "com.example.audiogain");
    assert_eq!(plugin_summary["frames"], 4_800);
    assert_eq!(plugin_summary["channels"], 2);
    assert_eq!(plugin_summary["sample_rate"], 48_000);
    assert!(plugin_summary["fuel_used"].as_u64().is_some());
    let (_, plugin_audio) =
        ninocut_codec::decode_native_mp4(&std::fs::read(&plugin_mp4).unwrap()).unwrap();
    let plugin_abs = mean_abs(plugin_audio.expect("plugin audio").samples());
    assert!(plugin_abs > 0.0, "plugin audio should remain audible");
    assert!(
        plugin_abs > baseline_abs * 0.12 && plugin_abs < baseline_abs * 0.45,
        "expected ~0.25 gain: baseline={baseline_abs}, plugin={plugin_abs}"
    );

    // WebM with preset loud (gain 2.0).
    let plugin_webm = root.join("plugin.webm");
    let rendered = ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&plugin_webm),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--audio-effect-preset",
            "loud",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "webm");
    assert_eq!(rendered["audio_codec"], "opus");
    let plugin_summary = &rendered["audio"]["plugin"];
    assert_eq!(plugin_summary["plugin_id"], "com.example.audiogain");
    assert_eq!(plugin_summary["frames"], 4_800);
    assert_eq!(plugin_summary["channels"], 2);
    assert_eq!(plugin_summary["sample_rate"], 48_000);
    let (_, plugin_audio) =
        ninocut_codec::decode_native_webm(&std::fs::read(&plugin_webm).unwrap()).unwrap();
    let plugin_abs = mean_abs(plugin_audio.expect("webm plugin audio").samples());
    assert!(
        plugin_abs > source_abs * 1.5,
        "expected ~2x preset gain: source={source_abs}, plugin={plugin_abs}"
    );

    // Split render applies the audio plugin once in the parent.
    let split_mp4 = root.join("split-plugin.mp4");
    let rendered = ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&split_mp4),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--audio-effect-params",
            r#"{"gain":0.25}"#,
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["split_jobs"], 2);
    assert_eq!(rendered["audio"]["plugin"]["frames"], 4_800);
    let (_, split_audio) =
        ninocut_codec::decode_native_mp4(&std::fs::read(&split_mp4).unwrap()).unwrap();
    let split_abs = mean_abs(split_audio.expect("split audio").samples());
    assert!(
        split_abs > baseline_abs * 0.12 && split_abs < baseline_abs * 0.45,
        "split audio plugin must not be applied twice: baseline={baseline_abs}, split={split_abs}"
    );

    // Dry-run validates plugin/params/input and reports the audio plan.
    let plan_path = root.join("plan.mp4");
    let plan = ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&plan_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--audio-effect-preset",
            "loud",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["audio_plan"]["plugin"], "com.example.audiogain");
    assert_eq!(plan["audio_plan"]["plugin_preset"], "loud");
    assert_eq!(plan["audio_effect_plugin"], "com.example.audiogain");
    assert_eq!(plan["audio_effect_preset"], "loud");
    assert_eq!(plan["audio_plan"]["source"], "file");
    assert!(!plan_path.exists());
    let audio_fuel = &plan["plugin_fuel"]["audio_effect"];
    assert_eq!(audio_fuel["plugin"], "com.example.audiogain");
    assert_eq!(audio_fuel["interleaved_samples"], 9_600);
    assert_eq!(audio_fuel["fuel_limit_source"], "default");
    assert_eq!(audio_fuel["base_fuel"], 200_000_000u64);
    assert_eq!(audio_fuel["fuel_per_audio_sample"], 512);
    assert_eq!(audio_fuel["max_fuel"], 2_000_000_000u64);
    assert_eq!(audio_fuel["estimated_per_call_fuel"], 204_915_200u64);
    assert_eq!(audio_fuel["basis"], "explicit_wav_samples");
    assert_eq!(audio_fuel["certainty"], "deterministic_per_call_cap");

    let override_plan = ok(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&plan_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--effect-fuel-limit",
            "100000000",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    let audio_fuel = &override_plan["plugin_fuel"]["audio_effect"];
    assert_eq!(audio_fuel["fuel_limit_source"], "cli");
    assert_eq!(audio_fuel["cli_fuel_limit"], 100_000_000u64);
    assert_eq!(audio_fuel["base_fuel"], 100_000_000u64);
    assert_eq!(audio_fuel["max_fuel"], 100_000_000u64);
    assert_eq!(audio_fuel["estimated_per_call_fuel"], 100_000_000u64);
    let invalid_fuel = err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&plan_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--effect-fuel-limit",
            "0",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
    assert!(invalid_fuel["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--effect-fuel-limit"));

    let plan_refs = global_ok(&session, &plugin_root, &["capabilities", "render.start"]);
    let flags = plan_refs[0]["flags"].as_array().expect("render flags");
    for name in [
        "audio-effect-plugin",
        "audio-effect-params",
        "audio-effect-preset",
        "effect-fuel-limit",
    ] {
        assert!(
            flags.iter().any(|flag| flag["long"] == name && flag["takes_value"] == true),
            "missing render flag {name}"
        );
    }

    // Silent format rejected.
    let png_path = root.join("audio-reject.png");
    let failure = err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&png_path),
            "--frame",
            "0",
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("silent"));
    assert!(!png_path.exists());

    // No audio for MP4 rejected.
    let no_audio = root.join("no-audio.mp4");
    let failure = err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&no_audio),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("audio"));
    assert!(!no_audio.exists());

    // Wrong-media plugin rejected in dry-run and render.
    let image_plan = root.join("image-plan.mp4");
    err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&image_plan),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.imageonly",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
    assert!(!image_plan.exists());

    // Missing plugin, unknown preset, params without plugin.
    err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("missing-plugin.mp4")),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.missing",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "not_found",
    );
    err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("bad-preset.mp4")),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-plugin",
            "com.example.audiogain",
            "--audio-effect-preset",
            "missing",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &plugin_root,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("params-no-plugin.mp4")),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--audio",
            &path_str(&tone),
            "--audio-effect-params",
            r#"{"gain":0.5}"#,
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
}
