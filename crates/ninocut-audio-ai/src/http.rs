use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::Engine;
use serde_json::json;

use crate::{AiError, Provider, ProviderKind};

const MAX_AUDIO_BYTES: u64 = 256 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;

/// Text-to-speech request fields sent to a configured endpoint.
#[derive(Debug, Clone)]
pub struct TtsRequest<'a> {
    pub text: &'a str,
    pub language: Option<&'a str>,
    pub voice: Option<&'a str>,
}

/// Synthesize speech with a configured TTS provider.
///
/// The endpoint may return raw audio (content type audio/* or a RIFF/WAVE
/// body) or JSON with an audio_base64 field. The returned bytes are not
/// inspected beyond the size limit; the caller writes them to a file.
pub fn synthesize(provider: &Provider, request: &TtsRequest<'_>) -> Result<Vec<u8>, AiError> {
    if provider.kind != ProviderKind::Tts {
        return Err(AiError::Config(format!(
            "provider '{}' is not a TTS provider",
            provider.id
        )));
    }
    if request.text.trim().is_empty() {
        return Err(AiError::Config("TTS text must not be empty".to_string()));
    }
    if provider.runtime.as_deref() == Some("bundled") {
        return crate::local::synthesize_local(provider, request);
    }
    if !provider.command.is_empty() {
        return synthesize_command(provider, request);
    }
    let body = json!({
        "text": request.text,
        "model": provider.model,
        "language": request.language.or(provider.language.as_deref()),
        "voice": request.voice.or(provider.voice.as_deref()),
    });
    let response = send(provider, "application/json", body.to_string().into_bytes(), "audio/*, application/json")?;
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_AUDIO_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| AiError::Http(error.to_string()))?;
    if bytes.len() as u64 > MAX_AUDIO_BYTES {
        return Err(AiError::Http("TTS response exceeds 256 MiB".to_string()));
    }
    if content_type.starts_with("audio/") || bytes.starts_with(b"RIFF") {
        return Ok(bytes);
    }
    decode_audio_json(&bytes)
}

fn decode_audio_json(bytes: &[u8]) -> Result<Vec<u8>, AiError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|error| AiError::Protocol(format!("expected audio or JSON: {error}")))?;
    let encoded = value
        .get("audio_base64")
        .or_else(|| value.get("audio"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            AiError::Protocol(
                "JSON response has no audio_base64/audio field".to_string(),
            )
        })?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| AiError::Protocol(format!("invalid audio_base64: {error}")))
}

/// Transcribe audio with a configured STT provider.
///
/// The WAV bytes are sent as the request body with their audio content type.
/// The endpoint must return JSON with a text (or transcription) field.
pub fn transcribe(provider: &Provider, audio: &[u8]) -> Result<String, AiError> {
    if provider.kind != ProviderKind::Stt {
        return Err(AiError::Config(format!(
            "provider '{}' is not an STT provider",
            provider.id
        )));
    }
    if audio.is_empty() {
        return Err(AiError::Config("STT audio must not be empty".to_string()));
    }
    if audio.len() as u64 > MAX_AUDIO_BYTES {
        return Err(AiError::Config("STT audio exceeds 256 MiB".to_string()));
    }
    if provider.runtime.as_deref() == Some("bundled") {
        return crate::local::transcribe_local(provider, audio);
    }
    if !provider.command.is_empty() {
        return transcribe_command(provider, audio);
    }
    let response = send(provider, "audio/wav", audio.to_vec(), "application/json")?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| AiError::Http(error.to_string()))?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(AiError::Http("STT response exceeds 4 MiB".to_string()));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| AiError::Protocol(format!("STT response is not JSON: {error}")))?;
    value
        .get("text")
        .or_else(|| value.get("transcription"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| AiError::Protocol("STT JSON has no text field".to_string()))
}

fn command_temp_dir(label: &str) -> Result<PathBuf, AiError> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let directory = std::env::temp_dir().join(format!(
        "ninocut-ai-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory)
        .map_err(|error| AiError::Io(format!("create {}: {error}", directory.display())))?;
    Ok(directory)
}

fn run_command(
    provider: &Provider,
    replacements: &[(&str, &str)],
    stdin_bytes: &[u8],
) -> Result<std::process::Output, AiError> {
    let program = provider
        .command
        .first()
        .ok_or_else(|| AiError::Config("command provider has no program".to_string()))?;
    let arguments: Vec<String> = provider
        .command
        .iter()
        .skip(1)
        .map(|argument| {
            let mut value = argument.clone();
            for (name, replacement) in replacements {
                value = value.replace(name, replacement);
            }
            value
        })
        .collect();
    let mut child = Command::new(program)
        .args(&arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| AiError::Io(format!("spawn {program}: {error}")))?;
    let output = std::thread::scope(|scope| -> Result<std::process::Output, AiError> {
        let stdin_writer = child.stdin.take().map(|mut stdin| {
            scope.spawn(move || -> std::io::Result<()> {
                stdin.write_all(stdin_bytes)?;
                stdin.flush()
            })
        });
        let output = child
            .wait_with_output()
            .map_err(|error| AiError::Io(format!("wait for {program}: {error}")))?;
        if let Some(handle) = stdin_writer {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
                Ok(Err(error)) => {
                    return Err(AiError::Io(format!("write command stdin: {error}")));
                }
                Err(_) => {
                    return Err(AiError::Io(
                        "command stdin writer thread panicked".to_string(),
                    ));
                }
            }
        }
        Ok(output)
    })?;
    if !output.status.success() {
        return Err(AiError::Protocol(format!(
            "command {program} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output)
}

fn synthesize_command(provider: &Provider, request: &TtsRequest<'_>) -> Result<Vec<u8>, AiError> {
    let directory = command_temp_dir("tts")?;
    let output_path = directory.join("output.audio");
    let result = (|| -> Result<Vec<u8>, AiError> {
        let output_text = output_path.to_string_lossy().to_string();
        let language = request.language.or(provider.language.as_deref()).unwrap_or("");
        let voice = request.voice.or(provider.voice.as_deref()).unwrap_or("");
        let output = run_command(
            provider,
            &[
                ("{text}", request.text),
                ("{model}", &provider.model),
                ("{language}", language),
                ("{voice}", voice),
                ("{output}", &output_text),
            ],
            request.text.as_bytes(),
        )?;
        let bytes = if output_path.is_file() {
            std::fs::read(&output_path)
                .map_err(|error| AiError::Io(format!("read {}: {error}", output_path.display())))?
        } else {
            output.stdout
        };
        if bytes.is_empty() {
            return Err(AiError::Protocol(
                "TTS command produced no audio".to_string(),
            ));
        }
        Ok(bytes)
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

fn transcribe_command(provider: &Provider, audio: &[u8]) -> Result<String, AiError> {
    let directory = command_temp_dir("stt")?;
    let input_path = directory.join("input.wav");
    let output_path = directory.join("output.txt");
    let result = (|| -> Result<String, AiError> {
        std::fs::write(&input_path, audio).map_err(|error| {
            AiError::Io(format!("write {}: {error}", input_path.display()))
        })?;
        let input_text = input_path.to_string_lossy().to_string();
        let output_text = output_path.to_string_lossy().to_string();
        let output = run_command(
            provider,
            &[
                ("{input}", &input_text),
                ("{output}", &output_text),
                ("{model}", &provider.model),
            ],
            audio,
        )?;
        let text = if output_path.is_file() {
            std::fs::read_to_string(&output_path).map_err(|error| {
                AiError::Io(format!("read {}: {error}", output_path.display()))
            })?
        } else {
            String::from_utf8_lossy(&output.stdout).to_string()
        };
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(AiError::Protocol(
                "STT command produced no text".to_string(),
            ));
        }
        Ok(text)
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

fn send(
    provider: &Provider,
    content_type: &str,
    body: Vec<u8>,
    accept: &str,
) -> Result<ureq::Response, AiError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_millis(provider.timeout_ms))
        .build();
    let mut request = agent
        .post(&provider.endpoint)
        .set("Content-Type", content_type)
        .set("Accept", accept);
    if let Some(key) = provider.api_key.as_deref().filter(|key| !key.is_empty()) {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    request.send_bytes(&body).map_err(|error| match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            AiError::Http(format!("status {code}: {body}"))
        }
        ureq::Error::Transport(error) => AiError::Http(error.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use base64::Engine;

    use super::{synthesize, transcribe, TtsRequest};
    use crate::{Provider, ProviderKind};

    struct Captured {
        request_line: String,
        headers: String,
        body: Vec<u8>,
    }

    fn serve_once(response: Vec<u8>, content_type: &'static str) -> (String, thread::JoinHandle<Captured>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut data = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = stream.read(&mut buffer).expect("read request");
                if read == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..read]);
                if let Some(header_end) = find_header_end(&data) {
                    let headers = String::from_utf8_lossy(&data[..header_end]).to_string();
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if data.len() >= header_end + 4 + content_length {
                        break;
                    }
                }
            }
            let header_end = find_header_end(&data).unwrap_or(0);
            let headers = String::from_utf8_lossy(&data[..header_end]).to_string();
            let request_line = headers.lines().next().unwrap_or_default().to_string();
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            let body = data
                .get(header_end + 4..header_end + 4 + content_length)
                .unwrap_or_default()
                .to_vec();
            let response_head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            );
            stream.write_all(response_head.as_bytes()).unwrap();
            stream.write_all(&response).unwrap();
            Captured {
                request_line,
                headers,
                body,
            }
        });
        (format!("http://{address}/infer"), handle)
    }

    fn find_header_end(data: &[u8]) -> Option<usize> {
        data.windows(4).position(|window| window == b"\r\n\r\n")
    }

    fn provider(kind: ProviderKind, endpoint: String, key: Option<&str>) -> Provider {
        Provider {
            id: "mock".to_string(),
            kind,
            model: "mock-model".to_string(),
            endpoint,
            api_key: key.map(str::to_string),
            language: Some("en".to_string()),
            voice: Some("voice-a".to_string()),
            timeout_ms: 5000,
            command: Vec::new(),
            runtime: None,
        }
    }

    #[test]
    fn tts_sends_json_and_accepts_raw_audio() {
        let (endpoint, handle) = serve_once(b"RIFFmock".to_vec(), "audio/wav");
        let provider = provider(ProviderKind::Tts, endpoint, Some("secret"));
        let audio = synthesize(
            &provider,
            &TtsRequest {
                text: "hello",
                language: None,
                voice: None,
            },
        )
        .unwrap();
        assert_eq!(audio, b"RIFFmock");
        let captured = handle.join().unwrap();
        assert!(captured.request_line.starts_with("POST /infer"));
        assert!(captured.headers.to_ascii_lowercase().contains("authorization: bearer secret"));
        let body = String::from_utf8(captured.body).unwrap();
        assert!(body.contains("hello"));
        assert!(body.contains("mock-model"));
        assert!(body.contains("voice-a"));
    }

    #[test]
    fn tts_accepts_base64_json_audio() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"RIFFjson");
        let payload = format!("{{\"audio_base64\":\"{encoded}\"}}").into_bytes();
        let (endpoint, handle) = serve_once(payload, "application/json");
        let provider = provider(ProviderKind::Tts, endpoint, None);
        let audio = synthesize(
            &provider,
            &TtsRequest {
                text: "hello",
                language: None,
                voice: None,
            },
        )
        .unwrap();
        assert_eq!(audio, b"RIFFjson");
        handle.join().unwrap();
    }

    #[test]
    fn stt_posts_audio_and_reads_text() {
        let (endpoint, handle) = serve_once(b"{\"text\":\"hello world\"}".to_vec(), "application/json");
        let provider = provider(ProviderKind::Stt, endpoint, None);
        let text = transcribe(&provider, b"RIFFaudio").unwrap();
        assert_eq!(text, "hello world");
        let captured = handle.join().unwrap();
        assert_eq!(captured.body, b"RIFFaudio");
        assert!(captured.headers.to_ascii_lowercase().contains("content-type: audio/wav"));
    }


    #[cfg(windows)]
    #[test]
    fn command_provider_runs_a_local_program() {
        let stt = Provider {
            id: "cmd-stt".to_string(),
            kind: ProviderKind::Stt,
            model: "local".to_string(),
            endpoint: String::new(),
            api_key: None,
            language: None,
            voice: None,
            timeout_ms: 5000,
            command: vec!["cmd".to_string(), "/C".to_string(), "echo".to_string(), "hello".to_string()],
            runtime: None,
        };
        assert_eq!(transcribe(&stt, b"audio").unwrap(), "hello");
        let tts = Provider {
            id: "cmd-tts".to_string(),
            kind: ProviderKind::Tts,
            model: "local".to_string(),
            endpoint: String::new(),
            api_key: None,
            language: None,
            voice: None,
            timeout_ms: 5000,
            command: vec!["cmd".to_string(), "/C".to_string(), "echo".to_string(), "RIFFcmd".to_string()],
            runtime: None,
        };
        let audio = synthesize(
            &tts,
            &TtsRequest {
                text: "hello",
                language: None,
                voice: None,
            },
        )
        .unwrap();
        assert!(audio.starts_with(b"RIFFcmd"));
    }

    #[cfg(windows)]
    #[test]
    fn command_provider_tolerates_early_exit_with_large_stdin() {
        let stt = Provider {
            id: "cmd-stt".to_string(),
            kind: ProviderKind::Stt,
            model: "local".to_string(),
            endpoint: String::new(),
            api_key: None,
            language: None,
            voice: None,
            timeout_ms: 5000,
            command: vec!["cmd".to_string(), "/C".to_string(), "echo".to_string(), "ok".to_string()],
            runtime: None,
        };
        let audio = vec![0u8; 2 * 1024 * 1024];
        assert_eq!(transcribe(&stt, &audio).unwrap(), "ok");
    }

    #[test]
    fn wrong_provider_kind_fails_before_network() {
        let tts_provider =
            provider(ProviderKind::Tts, "http://127.0.0.1:1/infer".to_string(), None);
        assert!(transcribe(&tts_provider, b"audio").is_err());
        let stt_provider =
            provider(ProviderKind::Stt, "http://127.0.0.1:1/infer".to_string(), None);
        assert!(synthesize(
            &stt_provider,
            &TtsRequest {
                text: "x",
                language: None,
                voice: None
            }
        )
        .is_err());
    }
}
