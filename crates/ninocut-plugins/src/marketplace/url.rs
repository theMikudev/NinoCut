//! Strict HTTP(S) URL policy shared by marketplace requests and redirects.

/// Maximum accepted length for a marketplace URL.
pub(crate) const MAX_URL_BYTES: usize = 2048;
/// Maximum redirect hops followed for one marketplace request.
pub(crate) const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Clone)]
pub(crate) struct ParsedHttpUrl<'a> {
    pub scheme: &'static str,
    pub authority: &'a str,
    pub path: &'a str,
}

/// Parses and validates a marketplace HTTP(S) URL.
///
/// HTTPS is required for non-loopback hosts. Plaintext HTTP is only accepted
/// for `localhost`, `127.0.0.1`, and `[::1]` (loopback mocks/tests).
pub(crate) fn parse_http_url(url: &str) -> Result<ParsedHttpUrl<'_>, String> {
    if url.is_empty() {
        return Err("URL must not be empty".to_string());
    }
    if url.len() > MAX_URL_BYTES {
        return Err(format!("URL exceeds {MAX_URL_BYTES} bytes"));
    }
    if !url.is_ascii() {
        return Err("URL must be ASCII".to_string());
    }
    if url.bytes().any(|byte| {
        byte.is_ascii_whitespace()
            || byte.is_ascii_control()
            || byte == b'\\'
            || byte == b'#'
    }) {
        return Err(
            "URL must not contain whitespace, control characters, backslashes, or fragments"
                .to_string(),
        );
    }
    let bytes = url.as_bytes();
    let (scheme, scheme_len) = if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        ("https", 8)
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        ("http", 7)
    } else {
        return Err("URL must use https:// (or http:// for loopback hosts)".to_string());
    };
    let rest = &url[scheme_len..];
    if rest.is_empty() {
        return Err("URL must include a host".to_string());
    }
    let before_query = match rest.split_once('?') {
        Some((head, _)) => head,
        None => rest,
    };
    let authority_end = before_query.find('/').unwrap_or(before_query.len());
    let authority = &before_query[..authority_end];
    let path = &before_query[authority_end..];
    if authority.is_empty() {
        return Err("URL must include a host".to_string());
    }
    let (host, port) = parse_authority(authority)?;
    if let Some(port) = port {
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("URL port must be a number".to_string());
        }
        let port_number: u16 = port
            .parse()
            .map_err(|_| "URL port must be 1..=65535".to_string())?;
        if port_number == 0 {
            return Err("URL port must be 1..=65535".to_string());
        }
    }
    if !path.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("URL path must contain only ASCII URL characters".to_string());
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host.eq_ignore_ascii_case("::1");
    if scheme == "http" && !loopback {
        return Err(format!(
            "plaintext http:// is only allowed for loopback hosts, not `{host}`"
        ));
    }
    Ok(ParsedHttpUrl {
        scheme,
        authority,
        path,
    })
}

fn parse_authority(authority: &str) -> Result<(&str, Option<&str>), String> {
    if authority.contains('@') {
        return Err("URL must not include userinfo".to_string());
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| "URL has an unterminated IPv6 host".to_string())?;
        let host = &after_open[..close];
        let remainder = &after_open[close + 1..];
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.'))
        {
            return Err("URL has an invalid IPv6 host".to_string());
        }
        let port = if remainder.is_empty() {
            None
        } else {
            Some(
                remainder
                    .strip_prefix(':')
                    .ok_or_else(|| "URL has an invalid host/port".to_string())?,
            )
        };
        Ok((host, port))
    } else {
        if authority.contains('[') || authority.contains(']') {
            return Err("URL has an invalid host".to_string());
        }
        let mut parts = authority.split(':');
        let host = parts.next().unwrap_or_default();
        let port = parts.next();
        if parts.next().is_some() {
            return Err("URL has an invalid host/port".to_string());
        }
        validate_hostname(host)?;
        Ok((host, port))
    }
}

fn validate_hostname(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 253 {
        return Err("URL has an invalid host".to_string());
    }
    for label in host.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(format!("URL has an invalid host `{host}`"));
        }
    }
    Ok(())
}

pub(crate) fn validate_http_url(url: &str) -> Result<(), String> {
    parse_http_url(url).map(|_| ())
}

/// Validates a configurable API/raw base URL override. Base URLs must not
/// carry a query string because request paths are appended directly.
pub(crate) fn validate_base_url(url: &str) -> Result<(), String> {
    parse_http_url(url)?;
    if url.contains('?') {
        return Err("base URL must not include a query string".to_string());
    }
    Ok(())
}

pub(crate) fn is_allowed_http_url(url: &str) -> bool {
    parse_http_url(url).is_ok()
}

/// Resolves a redirect `Location` against the current request URL.
///
/// The resolved URL is validated with the same HTTPS/loopback policy before it
/// can be requested, so an HTTPS redirect cannot silently downgrade to remote
/// plaintext HTTP.
pub(crate) fn resolve_redirect_location(base: &str, location: &str) -> Result<String, String> {
    let base_parsed = parse_http_url(base)?;
    let location = location.trim();
    if location.is_empty() {
        return Err("redirect location is empty".to_string());
    }
    if !location.is_ascii()
        || location.bytes().any(|byte| {
            byte.is_ascii_whitespace()
                || byte.is_ascii_control()
                || byte == b'\\'
                || byte == b'#'
        })
    {
        return Err("redirect location contains unsupported characters".to_string());
    }
    let bytes = location.as_bytes();
    let has_http_scheme = (bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://"))
        || (bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://"));
    if has_http_scheme {
        let candidate = location.to_string();
        validate_redirect_target(base_parsed.scheme, &candidate)?;
        return Ok(candidate);
    }
    let first_segment_end = location
        .find(|character| character == '/' || character == '?')
        .unwrap_or(location.len());
    if location[..first_segment_end].contains(':') {
        return Err("redirect location uses an unsupported URL scheme".to_string());
    }
    if let Some(rest) = location.strip_prefix("//") {
        let candidate = format!("{}://{rest}", base_parsed.scheme);
        validate_redirect_target(base_parsed.scheme, &candidate)?;
        return Ok(candidate);
    }
    if location.starts_with('/') {
        let candidate = format!(
            "{}://{}{}",
            base_parsed.scheme, base_parsed.authority, location
        );
        validate_redirect_target(base_parsed.scheme, &candidate)?;
        return Ok(candidate);
    }
    if location.starts_with('?') {
        let path = if base_parsed.path.is_empty() {
            "/"
        } else {
            base_parsed.path
        };
        let candidate = format!(
            "{}://{}{}{}",
            base_parsed.scheme, base_parsed.authority, path, location
        );
        validate_redirect_target(base_parsed.scheme, &candidate)?;
        return Ok(candidate);
    }
    let (location_path, location_query) = match location.split_once('?') {
        Some((head, tail)) => (head, Some(tail)),
        None => (location, None),
    };
    let base_directory = match base_parsed.path.rfind('/') {
        Some(index) => &base_parsed.path[..=index],
        None => "/",
    };
    let merged = normalize_path(&format!("{base_directory}{location_path}"));
    let mut candidate = format!(
        "{}://{}{}",
        base_parsed.scheme, base_parsed.authority, merged
    );
    if let Some(query) = location_query {
        candidate.push('?');
        candidate.push_str(query);
    }
    validate_redirect_target(base_parsed.scheme, &candidate)?;
    Ok(candidate)
}

fn validate_redirect_target(base_scheme: &str, candidate: &str) -> Result<(), String> {
    let target = parse_http_url(candidate)?;
    if base_scheme == "https" && target.scheme != "https" {
        return Err("an https:// request must not redirect to plaintext http://".to_string());
    }
    Ok(())
}

fn normalize_path(path: &str) -> String {
    let trailing_slash = path.ends_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut result = String::from("/");
    result.push_str(&segments.join("/"));
    if trailing_slash && !result.ends_with('/') {
        result.push('/');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{
        is_allowed_http_url, resolve_redirect_location, validate_base_url, validate_http_url,
        MAX_URL_BYTES,
    };

    #[test]
    fn accepts_https_and_loopback_http_only() {
        for url in [
            "https://api.github.com/repos/o/r",
            "https://raw.githubusercontent.com/o/r/main/plugin.wasm",
            "https://github.com/o/r/releases/download/v1.0.0/plugin.wasm",
            "http://127.0.0.1:8080/api",
            "http://localhost/api",
            "http://[::1]:9000/raw/plugin.wasm",
        ] {
            assert!(validate_http_url(url).is_ok(), "{url} must be allowed");
            assert!(is_allowed_http_url(url));
        }
    }

    #[test]
    fn rejects_remote_plaintext_invalid_schemes_and_malformed_urls() {
        for url in [
            "",
            "http://api.github.com/repos/o/r",
            "http://raw.githubusercontent.com/o/r/main/plugin.wasm",
            "http://192.168.1.10/plugin.wasm",
            "http://10.0.0.1:8080/plugin.wasm",
            "http://localhost.example.com/plugin.wasm",
            "https://",
            "https:///repos/o/r",
            "https://user:pass@github.com/o/r",
            "https://github.com\\o/r",
            "https://github.com/o/r?x=1 y",
            "https://github.com/o/r#frag",
            "ftp://github.com/o/r",
            "file:///C:/plugin.wasm",
            "javascript:alert(1)",
            "data:text/plain,hello",
            "https://github.com:0/o/r",
            "https://github.com:99999/o/r",
            "https://github.com:port/o/r",
            "https://[::1/o/r",
            "https://.com/o/r",
            " https://github.com/o/r",
            "https://github.com/o/r\n",
        ] {
            assert!(validate_http_url(url).is_err(), "{url:?} must be rejected");
            assert!(!is_allowed_http_url(url));
        }
        let too_long = format!("https://github.com/{}", "a".repeat(MAX_URL_BYTES));
        assert!(validate_http_url(&too_long).is_err());
    }

    #[test]
    fn base_urls_reject_query_strings() {
        assert!(validate_base_url("https://api.github.com").is_ok());
        assert!(validate_base_url("https://api.github.com/prefix").is_ok());
        assert!(validate_base_url("http://127.0.0.1:8080/api").is_ok());
        assert!(validate_base_url("https://api.github.com?x=1").is_err());
        assert!(validate_base_url("https://api.github.com/prefix?x=1").is_err());
        assert!(validate_base_url("http://api.github.com").is_err());
    }

    #[test]
    fn resolves_relative_redirects_and_rejects_downgrades() {
        let base = "https://github.com/o/r/releases/download/v1.0.0/plugin.wasm";
        assert_eq!(
            resolve_redirect_location(base, "https://objects.githubusercontent.com/x?sig=1")
                .unwrap(),
            "https://objects.githubusercontent.com/x?sig=1"
        );
        assert_eq!(
            resolve_redirect_location(base, "/o/r/releases/download/v2/plugin.wasm").unwrap(),
            "https://github.com/o/r/releases/download/v2/plugin.wasm"
        );
        assert_eq!(
            resolve_redirect_location(base, "../v2/plugin.wasm").unwrap(),
            "https://github.com/o/r/releases/download/v2/plugin.wasm"
        );
        assert_eq!(
            resolve_redirect_location(base, "plugin-v2.wasm").unwrap(),
            "https://github.com/o/r/releases/download/v1.0.0/plugin-v2.wasm"
        );
        assert_eq!(
            resolve_redirect_location(base, "//example.com/plugin.wasm").unwrap(),
            "https://example.com/plugin.wasm"
        );
        assert_eq!(
            resolve_redirect_location("https://github.com/o/r?x=1", "?y=2").unwrap(),
            "https://github.com/o/r?y=2"
        );
        for location in [
            "http://github.com/o/r/plugin.wasm",
            "http://objects.githubusercontent.com/x",
            "ftp://github.com/o/r",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://github.com:0/plugin.wasm",
            "https://user@github.com/plugin.wasm",
            "\\evil.example/x",
            "/path with space",
            "",
        ] {
            assert!(
                resolve_redirect_location(base, location).is_err(),
                "redirect {location:?} from HTTPS must be rejected"
            );
        }
        for downgrade in [
            "http://127.0.0.1:8080/loopback",
            "http://localhost/loopback",
            "http://github.com/plaintext",
        ] {
            assert!(
                resolve_redirect_location("https://github.com/o/r/plugin.wasm", downgrade).is_err(),
                "an https:// request must never downgrade to plaintext http:// ({downgrade:?})"
            );
        }
        let loopback_base = "http://127.0.0.1:8080/start";
        assert_eq!(
            resolve_redirect_location(loopback_base, "/final").unwrap(),
            "http://127.0.0.1:8080/final"
        );
        assert!(
            resolve_redirect_location(loopback_base, "//example.com/start").is_err(),
            "loopback HTTP must not redirect to remote plaintext HTTP"
        );
        assert!(resolve_redirect_location(loopback_base, "https://example.com/start").is_ok());
    }
}
