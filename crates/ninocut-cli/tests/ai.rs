//! CLI integration tests for capability-gated TTS/STT providers.

use std::io::{Read, Write};
use std::net::TcpListener;
mod common;

use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ninocut-ai-cli-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn serve_once(response: Vec<u8>, content_type: &'static str) -> (u16, thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut data = Vec::new();
        let mut buffer = [0u8; 4096];
        let body = loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break Vec::new();
            }
            data.extend_from_slice(&buffer[..read]);
            if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&data[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if data.len() >= end + 4 + length {
                    break data[end + 4..end + 4 + length].to_vec();
                }
            }
        };
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            response.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(&response).unwrap();
        body
    });
    (port, handle)
}

fn run(args: &[&str]) -> Value {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "command failed: {value}");
    &value["data"]
}

fn run_session(session: &common::TestSession, args: &[&str]) -> Value {
    let output: Output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run ninocut");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn providers_tts_and_stt_work_through_mock_endpoints() {
    let (tts_port, tts_server) = serve_once(b"RIFFmock-audio".to_vec(), "audio/wav");
    let (stt_port, stt_server) =
        serve_once(b"{\"text\":\"hello from stt\"}".to_vec(), "application/json");
    let session = common::TestSession::new("ai-providers");
    let root = session.root.clone();
    let config = root.join("ai.json");
    std::fs::write(
        &config,
        serde_json::json!({
            "schema": "ninocut.ai/v1",
            "providers": [
                {
                    "id": "tts-local",
                    "kind": "tts",
                    "model": "kitten",
                    "endpoint": format!("http://127.0.0.1:{tts_port}/tts"),
                    "api_key": "secret-key",
                    "voice": "default",
                    "timeout_ms": 5000
                },
                {
                    "id": "stt-local",
                    "kind": "stt",
                    "model": "whisper-small",
                    "endpoint": format!("http://127.0.0.1:{stt_port}/stt"),
                    "timeout_ms": 5000
                }
            ]
        })
        .to_string(),
    )
    .unwrap();

    let providers = ok(&run_session(&session, &[
        "ai",
        "providers",
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(providers["count"], 2);
    assert!(!providers.to_string().contains("secret-key"));
    assert_eq!(providers["providers"][0]["has_api_key"], true);

    let audio_path = root.join("speech.wav");
    let tts = ok(&run_session(&session, &[
        "ai",
        "tts",
        "--provider",
        "tts-local",
        "--text",
        "hello",
        "--output",
        audio_path.to_str().unwrap(),
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(tts["provider"], "tts-local");
    assert_eq!(tts["bytes"], 14);
    assert_eq!(std::fs::read(&audio_path).unwrap(), b"RIFFmock-audio");
    let tts_request = tts_server.join().unwrap();
    assert!(String::from_utf8_lossy(&tts_request).contains("hello"));

    let input_audio = root.join("input.wav");
    std::fs::write(&input_audio, b"RIFFinput-audio").unwrap();
    let text_path = root.join("transcript.txt");
    let stt = ok(&run_session(&session, &[
        "ai",
        "stt",
        "--provider",
        "stt-local",
        "--audio",
        input_audio.to_str().unwrap(),
        "--output",
        text_path.to_str().unwrap(),
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(stt["characters"], 14);
    assert_eq!(std::fs::read_to_string(&text_path).unwrap(), "hello from stt");
    let stt_request = stt_server.join().unwrap();
    assert_eq!(stt_request, b"RIFFinput-audio");

    let wrong = run_session(&session, &[
        "ai",
        "tts",
        "--provider",
        "stt-local",
        "--text",
        "hello",
        "--output",
        root.join("bad.wav").to_str().unwrap(),
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(wrong["ok"], false);
    assert_eq!(wrong["error"]["code"], "invalid_argument");
}

#[test]
fn ai_models_install_and_list_a_verified_file() {
    use sha2::{Digest, Sha256};

    let root = temp_dir("models");
    let payload = b"mock-model-bytes".to_vec();
    let digest = Sha256::digest(&payload);
    let sha256: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let (port, server) = serve_once(payload.clone(), "application/octet-stream");
    let manifest = root.join("manifest.json");
    std::fs::write(
        &manifest,
        serde_json::json!({
            "schema": "ninocut.model/v1",
            "name": "tiny-tts",
            "kind": "tts",
            "license": "test",
            "files": [{
                "path": "weights.bin",
                "url": format!("http://127.0.0.1:{port}/weights.bin"),
                "sha256": sha256
            }]
        })
        .to_string(),
    )
    .unwrap();
    let models = root.join("models");
    let installed = ok(&run(&[
        "ai",
        "models",
        "install",
        manifest.to_str().unwrap(),
        "--dir",
        models.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(installed["model"]["name"], "tiny-tts");
    assert_eq!(installed["model"]["files"], 1);
    assert_eq!(std::fs::read(models.join("tiny-tts/weights.bin")).unwrap(), payload);
    server.join().unwrap();

    let listed = ok(&run(&[
        "ai",
        "models",
        "list",
        "--dir",
        models.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["models"][0]["name"], "tiny-tts");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ai_models_presets_are_listed_and_validated() {
    let listed = ok(&run(&["ai", "models", "presets", "--json"])).clone();
    let presets = listed["presets"].as_array().unwrap();
    assert!(presets.len() >= 8);
    assert_eq!(listed["count"], presets.len());
    let ids: Vec<&str> = presets
        .iter()
        .map(|preset| preset["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"kokoro-82m"));
    assert!(ids.contains(&"kitten-tts-nano-0.8"));
    assert!(ids.contains(&"whisper-tiny"));
    assert!(ids.contains(&"parakeet-tdt-0.6b-v2"));
    let unknown = run(&[
        "ai",
        "models",
        "install-preset",
        "not-a-preset",
        "--json",
    ]);
    assert_eq!(unknown["ok"], false);
    assert_eq!(unknown["error"]["code"], "not_found");
}

#[test]
fn ai_models_resolve_a_huggingface_manifest() {
    let payload = serde_json::json!({
        "siblings": [
            {"rfilename": "weights.bin", "lfs": {"oid": "a".repeat(64)}}
        ]
    })
    .to_string()
    .into_bytes();
    let (port, server) = serve_once(payload, "application/json");
    let session = common::TestSession::new("ai-hf");
    let root = session.root.clone();
    let manifest = root.join("manifest.json");
    let resolved = ok(&run_session(&session, &[
        "ai",
        "models",
        "resolve",
        "--repo",
        "acme/tiny-tts",
        "--kind",
        "tts",
        "--file",
        "weights.bin",
        "--endpoint",
        &format!("http://127.0.0.1:{port}"),
        "--output",
        manifest.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(resolved["name"], "tiny-tts");
    assert_eq!(resolved["files"], 1);
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    assert_eq!(document["schema"], "ninocut.model/v1");
    assert_eq!(document["files"][0]["path"], "weights.bin");
    assert_eq!(document["files"][0]["sha256"], "a".repeat(64));
    server.join().unwrap();
}


#[test]
fn bundled_provider_reports_mode_and_missing_model_is_typed() {
    let session = common::TestSession::new("ai-bundled");
    let root = session.root.clone();
    let models = root.join("models");
    std::fs::create_dir_all(&models).unwrap();
    let config = root.join("ai.json");
    std::fs::write(
        &config,
        serde_json::json!({
            "schema": "ninocut.ai/v1",
            "providers": [{
                "id": "local-tts",
                "kind": "tts",
                "model": "kokoro-82m",
                "endpoint": "",
                "runtime": "bundled"
            }, {
                "id": "local-stt",
                "kind": "stt",
                "model": "parakeet-tdt-0.6b-v2",
                "endpoint": "",
                "runtime": "bundled"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let command = |args: &[&str]| -> Value {
        let output = session
            .command()
            .args(args)
            .arg("--session-id")
            .arg(&session.id)
            .env("NINOCUT_MODELS_DIR", &models)
            .output()
            .expect("run ninocut");
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON: {error}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
    };
    let providers = command(&[
        "ai",
        "providers",
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]);
    let providers = ok(&providers);
    assert_eq!(providers["providers"][0]["mode"], "bundled");
    assert_eq!(providers["providers"][0]["has_api_key"], false);
    assert_eq!(providers["providers"][1]["mode"], "bundled");

    let audio = root.join("out.wav");
    let tts = command(&[
        "ai",
        "tts",
        "--provider",
        "local-tts",
        "--text",
        "hello",
        "--output",
        audio.to_str().unwrap(),
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(tts["ok"], false);
    assert_eq!(tts["error"]["code"], "not_found");

    let wav = root.join("input.wav");
    std::fs::write(&wav, b"RIFF-not-inspected-model-missing").unwrap();
    let transcript = root.join("out.txt");
    let stt = command(&[
        "ai",
        "stt",
        "--provider",
        "local-stt",
        "--audio",
        wav.to_str().unwrap(),
        "--output",
        transcript.to_str().unwrap(),
        "--config",
        config.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(stt["ok"], false);
    assert_eq!(stt["error"]["code"], "not_found");

    let invalid_config = root.join("invalid.json");
    std::fs::write(
        &invalid_config,
        serde_json::json!({
            "schema": "ninocut.ai/v1",
            "providers": [{
                "id": "bad",
                "kind": "tts",
                "model": "kokoro-82m",
                "endpoint": "",
                "runtime": "magic"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let invalid = command(&[
        "ai",
        "providers",
        "--config",
        invalid_config.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(invalid["ok"], false);
    assert_eq!(invalid["error"]["code"], "invalid_argument");
}

