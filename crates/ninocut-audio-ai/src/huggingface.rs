use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use crate::models::{safe_relative, validate_sha256, MODEL_SCHEMA};
use crate::{AiError, ModelFile, ModelManifest, ProviderKind};

const MAX_API_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct HfModel {
    #[serde(default)]
    siblings: Vec<HfSibling>,
}

#[derive(Debug, Deserialize)]
struct HfSibling {
    rfilename: String,
    #[serde(default)]
    lfs: Option<HfLfs>,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HfLfs {
    #[serde(default)]
    oid: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
}

fn validate_repo(repo: &str) -> Result<(), AiError> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| AiError::Config("HuggingFace repo must be OWNER/NAME".to_string()))?;
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 96
            && !part.contains("..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    };
    if !valid(owner) || !valid(name) || repo.matches('/').count() != 1 {
        return Err(AiError::Config(format!(
            "invalid HuggingFace repo '{repo}'"
        )));
    }
    Ok(())
}

/// Resolve selected files of a HuggingFace model repo into a model manifest.
///
/// The HuggingFace API must expose a SHA-256 (LFS oid or sha256) for every
/// selected file; otherwise the manifest cannot be safely installed and the
/// function returns an error instead of guessing.
///
/// An unauthenticated endpoint may use HTTP(S); when `HF_TOKEN` is set the
/// bearer token is only sent over HTTPS, except to loopback hosts
/// (`localhost`, `127.0.0.1`, `::1`).
pub fn resolve_huggingface_manifest(
    repo: &str,
    files: &[String],
    kind: ProviderKind,
    endpoint: Option<&str>,
) -> Result<ModelManifest, AiError> {
    let token = std::env::var("HF_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty());
    resolve_huggingface_manifest_with_token(repo, files, kind, endpoint, token.as_deref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointScheme {
    Http,
    Https,
}

#[derive(Debug)]
struct ValidatedEndpoint<'a> {
    base: &'a str,
    scheme: EndpointScheme,
    loopback: bool,
}

fn endpoint_error(detail: &str) -> AiError {
    AiError::Config(format!("invalid HuggingFace endpoint: {detail}"))
}

fn validate_huggingface_endpoint(endpoint: &str) -> Result<ValidatedEndpoint<'_>, AiError> {
    if endpoint.is_empty() {
        return Err(AiError::Config(
            "HuggingFace endpoint must start with http:// or https://".to_string(),
        ));
    }
    if endpoint
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
    {
        return Err(endpoint_error(
            "endpoint must not contain whitespace, control characters, or backslashes",
        ));
    }
    let bytes = endpoint.as_bytes();
    let (scheme, scheme_len) = if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        (EndpointScheme::Https, 8)
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        (EndpointScheme::Http, 7)
    } else {
        return Err(AiError::Config(
            "HuggingFace endpoint must start with http:// or https://".to_string(),
        ));
    };
    let rest = &endpoint[scheme_len..];
    if rest.is_empty() {
        return Err(endpoint_error("endpoint must include a host"));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(endpoint_error(
            "endpoint must not include a query string or fragment",
        ));
    }
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let path = &rest[authority_end..];
    if authority.is_empty() {
        return Err(endpoint_error("endpoint must include a host"));
    }
    let (host, port) = parse_authority(authority).map_err(|detail| endpoint_error(&detail))?;
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(endpoint_error("endpoint port must be a number"));
        }
        let port_number: u16 = port
            .parse()
            .map_err(|_| endpoint_error("endpoint port must be 1..=65535"))?;
        if port_number == 0 {
            return Err(endpoint_error("endpoint port must be 1..=65535"));
        }
    }
    if !path.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(endpoint_error(
            "endpoint path must contain only ASCII URL characters",
        ));
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host.eq_ignore_ascii_case("::1");
    Ok(ValidatedEndpoint {
        base: endpoint.trim_end_matches('/'),
        scheme,
        loopback,
    })
}

fn parse_authority(authority: &str) -> Result<(&str, Option<&str>), String> {
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| "endpoint has an unterminated IPv6 host".to_string())?;
        let host = &after_open[..close];
        let remainder = &after_open[close + 1..];
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.'))
        {
            return Err("endpoint has an invalid IPv6 host".to_string());
        }
        let port = if remainder.is_empty() {
            None
        } else {
            Some(
                remainder
                    .strip_prefix(':')
                    .ok_or_else(|| "endpoint has an invalid host/port".to_string())?,
            )
        };
        Ok((host, port))
    } else {
        if authority.contains('[') || authority.contains(']') {
            return Err("endpoint has an invalid host".to_string());
        }
        let mut parts = authority.split(':');
        let host = parts.next().unwrap_or_default();
        let port = parts.next();
        if parts.next().is_some() {
            return Err("endpoint has an invalid host/port".to_string());
        }
        if host.is_empty()
            || !host.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
            })
        {
            return Err("endpoint has an invalid host".to_string());
        }
        Ok((host, port))
    }
}

fn checked_endpoint<'a>(
    endpoint: &'a str,
    token: Option<&str>,
) -> Result<ValidatedEndpoint<'a>, AiError> {
    let endpoint = validate_huggingface_endpoint(endpoint)?;
    if let Some(token) = token.filter(|token| !token.trim().is_empty()) {
        if token
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            return Err(AiError::Config(
                "HF_TOKEN must not contain whitespace or control characters".to_string(),
            ));
        }
        if endpoint.scheme == EndpointScheme::Http && !endpoint.loopback {
            return Err(AiError::Config(
                "HuggingFace endpoint must use https when sending HF_TOKEN to a non-loopback host"
                    .to_string(),
            ));
        }
    }
    Ok(endpoint)
}

fn resolve_huggingface_manifest_with_token(
    repo: &str,
    files: &[String],
    kind: ProviderKind,
    endpoint: Option<&str>,
    token: Option<&str>,
) -> Result<ModelManifest, AiError> {
    validate_repo(repo)?;
    if files.is_empty() {
        return Err(AiError::Config(
            "select at least one model file with --file".to_string(),
        ));
    }
    let endpoint = checked_endpoint(
        endpoint.unwrap_or("https://huggingface.co"),
        token,
    )?;
    let base = endpoint.base;
    let token = token.filter(|token| !token.trim().is_empty());
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .build();
    let mut request = agent
        .get(&format!("{base}/api/models/{repo}?blobs=true"))
        .set("Accept", "application/json")
        .set("User-Agent", "NinoCut");
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let response = request.call().map_err(|error| match error {
        ureq::Error::Status(code, response) => AiError::Http(format!(
            "status {code}: {}",
            response.into_string().unwrap_or_default()
        )),
        ureq::Error::Transport(error) => AiError::Http(error.to_string()),
    })?;
    if let Some(length) = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok())
    {
        if length > MAX_API_BYTES {
            return Err(AiError::Http(
                "HuggingFace API response exceeds 16 MiB".to_string(),
            ));
        }
    }
    let mut raw = Vec::new();
    response
        .into_reader()
        .take(MAX_API_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|error| AiError::Http(error.to_string()))?;
    if raw.len() as u64 > MAX_API_BYTES {
        return Err(AiError::Http(
            "HuggingFace API response exceeds 16 MiB".to_string(),
        ));
    }
    let model: HfModel = serde_json::from_slice(&raw)
        .map_err(|error| AiError::Protocol(format!("HuggingFace model JSON: {error}")))?;
    let available: std::collections::BTreeMap<&str, Option<&str>> = model
        .siblings
        .iter()
        .map(|sibling| {
            let sha = sibling
                .lfs
                .as_ref()
                .and_then(|lfs| lfs.sha256.as_deref().or(lfs.oid.as_deref()))
                .or(sibling.sha256.as_deref());
            (sibling.rfilename.as_str(), sha)
        })
        .collect();

    let mut manifest_files = Vec::with_capacity(files.len());
    for path in files {
        safe_relative(path)?;
        let Some(sha) = available.get(path.as_str()) else {
            return Err(AiError::Config(format!(
                "HuggingFace repo '{repo}' has no file '{path}'"
            )));
        };
        let sha = sha.ok_or_else(|| {
            AiError::Protocol(format!(
                "HuggingFace did not expose a SHA-256 for '{path}'; refusing an unverifiable manifest"
            ))
        })?;
        validate_sha256(sha)?;
        manifest_files.push(ModelFile {
            path: path.clone(),
            url: format!("{base}/{repo}/resolve/main/{path}"),
            sha256: sha.to_string(),
        });
    }
    let name = repo
        .rsplit('/')
        .next()
        .ok_or_else(|| AiError::Config("HuggingFace repo has no name".to_string()))?
        .to_string();
    let manifest = ModelManifest {
        schema: MODEL_SCHEMA.to_string(),
        name,
        kind,
        license: None,
        runtime: None,
        files: manifest_files,
    };
    manifest.validate()?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::resolve_huggingface_manifest;
    use crate::ProviderKind;

    fn serve(body: Vec<u8>) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            assert!(
                request.contains("?blobs=true"),
                "resolver must request HuggingFace blob metadata: {request}"
            );
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
            request
        });
        (format!("http://{address}"), handle)
    }

    fn sha() -> String {
        "a".repeat(64)
    }

    #[test]
    fn resolves_selected_files_with_lfs_hashes() {
        let body = serde_json::json!({
            "siblings": [
                {"rfilename": "config.json", "lfs": {"oid": sha()}},
                {"rfilename": "weights.bin", "lfs": {"oid": sha()}},
                {"rfilename": "README.md"}
            ]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let manifest = resolve_huggingface_manifest(
            "acme/tiny-tts",
            &[
                "weights.bin".to_string(),
                "config.json".to_string(),
            ],
            ProviderKind::Tts,
            Some(&endpoint),
        )
        .unwrap();
        assert_eq!(manifest.name, "tiny-tts");
        assert_eq!(manifest.files.len(), 2);
        assert_eq!(manifest.files[0].path, "weights.bin");
        assert!(manifest.files[0]
            .url
            .ends_with("acme/tiny-tts/resolve/main/weights.bin"));
        assert_eq!(manifest.files[0].sha256, sha());
        handle.join().unwrap();
    }

    #[test]
    fn resolves_live_api_lfs_sha256_shape() {
        let body = serde_json::json!({
            "siblings": [
                {
                    "rfilename": "model.safetensors",
                    "lfs": { "sha256": sha(), "size": 1234 }
                },
                { "rfilename": "config.json", "blobId": "0123456789abcdef0123456789abcdef01234567" }
            ]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let manifest = resolve_huggingface_manifest(
            "openai/whisper-tiny",
            &["model.safetensors".to_string()],
            ProviderKind::Stt,
            Some(&endpoint),
        )
        .unwrap();
        assert_eq!(manifest.kind, ProviderKind::Stt);
        assert_eq!(manifest.files[0].sha256, sha());
        handle.join().unwrap();
    }

    #[test]
    fn refuses_files_without_hashes_or_bad_repos() {
        let body = serde_json::json!({
            "siblings": [{"rfilename": "README.md"}]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body);
        let error = resolve_huggingface_manifest(
            "acme/tiny-tts",
            &["README.md".to_string()],
            ProviderKind::Tts,
            Some(&endpoint),
        )
        .unwrap_err();
        assert_eq!(error.code(), "protocol");
        handle.join().unwrap();
        assert!(resolve_huggingface_manifest(
            "../escape",
            &["README.md".to_string()],
            ProviderKind::Tts,
            None
        )
        .is_err());
    }

    #[test]
    fn endpoint_policy_requires_https_for_non_loopback_tokens() {
        assert!(super::checked_endpoint("https://huggingface.co", Some("hf_secret")).is_ok());
        assert!(super::checked_endpoint("https://huggingface.co/mirror", Some("hf_secret")).is_ok());
        assert!(super::checked_endpoint("http://127.0.0.1:8080", Some("hf_secret")).is_ok());
        assert!(super::checked_endpoint("http://localhost:8080", Some("hf_secret")).is_ok());
        assert!(super::checked_endpoint("http://[::1]:8080", Some("hf_secret")).is_ok());
        assert!(super::checked_endpoint("http://192.0.2.1:9", None).is_ok());
        for endpoint in [
            "http://huggingface.co",
            "http://huggingface.co:443",
            "http://192.0.2.1:9",
            "http://10.0.0.1/api",
            "http://localhost.example.com:8080",
        ] {
            let error = super::checked_endpoint(endpoint, Some("hf_secret")).unwrap_err();
            assert_eq!(error.code(), "invalid_config", "endpoint {endpoint}");
            assert!(
                error.to_string().contains("https"),
                "error must explain HTTPS requirement: {error}"
            );
        }
        let error = super::checked_endpoint("https://huggingface.co", Some("hf_secret\nInjected"))
            .unwrap_err();
        assert_eq!(error.code(), "invalid_config");
    }

    #[test]
    fn remote_plaintext_endpoint_with_token_is_rejected_before_request() {
        let error = super::resolve_huggingface_manifest_with_token(
            "acme/tiny-tts",
            &["weights.bin".to_string()],
            ProviderKind::Tts,
            Some("http://192.0.2.1:9"),
            Some("hf_secret"),
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_config");
        assert!(error.to_string().contains("https"));
    }

    #[test]
    fn loopback_http_sends_bearer_only_when_token_is_present() {
        let body = serde_json::json!({
            "siblings": [
                {"rfilename": "weights.bin", "lfs": {"oid": sha()}}
            ]
        })
        .to_string()
        .into_bytes();
        let (endpoint, handle) = serve(body.clone());
        let manifest = super::resolve_huggingface_manifest_with_token(
            "acme/tiny-tts",
            &["weights.bin".to_string()],
            ProviderKind::Tts,
            Some(&endpoint),
            Some("hf_secret"),
        )
        .unwrap();
        assert_eq!(manifest.files.len(), 1);
        let request = handle.join().unwrap().to_ascii_lowercase();
        assert!(
            request.contains("authorization: bearer hf_secret"),
            "loopback token request must carry the bearer token: {request}"
        );

        let (endpoint, handle) = serve(body);
        let manifest = super::resolve_huggingface_manifest_with_token(
            "acme/tiny-tts",
            &["weights.bin".to_string()],
            ProviderKind::Tts,
            Some(&endpoint),
            None,
        )
        .unwrap();
        assert_eq!(manifest.files.len(), 1);
        let request = handle.join().unwrap().to_ascii_lowercase();
        assert!(
            !request.contains("authorization:"),
            "missing token must not send an Authorization header: {request}"
        );
    }

    #[test]
    fn rejects_invalid_endpoints() {
        for endpoint in [
            "",
            "ftp://huggingface.co",
            "file:///etc/passwd",
            "huggingface.co",
            "https://",
            "https:///api",
            "https://user@huggingface.co",
            "https://huggingface.co/api?x=1",
            "https://huggingface.co/api#frag",
            "https://huggingface.co\\evil",
            "https://huggingface.co:0",
            "https://huggingface.co:99999",
            "https://huggingface.co:abc",
            "https://[::1",
            "https://[zzzz]",
            " https://huggingface.co",
            "https://huggingface.co/api model",
        ] {
            let error = super::checked_endpoint(endpoint, None).unwrap_err();
            assert_eq!(
                error.code(),
                "invalid_config",
                "endpoint {endpoint:?} must be rejected"
            );
        }
        let error = resolve_huggingface_manifest(
            "acme/tiny-tts",
            &["weights.bin".to_string()],
            ProviderKind::Tts,
            Some("ftp://huggingface.co"),
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_config");
    }
}
