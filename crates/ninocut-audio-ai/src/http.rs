use std::io::Read;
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
