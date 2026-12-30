//! Reading the credential out of what a step returned.
use super::*;

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Whether a `browser` step may start or capture at `url`: HTTPS (or HTTP on loopback)
/// and on either the environment's host or one of the plugin's declared `hosts`.
pub fn browser_capture_url_allowed(
    url: &url::Url,
    env_url: &str,
    allowed_hosts: &[String],
) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let Some(port) = url.port_or_known_default() else {
        return false;
    };
    let scheme = url.scheme();
    if scheme != "https" && !(scheme == "http" && is_loopback_host(&host)) {
        return false;
    }
    if let Ok(env) = url::Url::parse(env_url)
        && let (Some(env_host), Some(env_port)) = (env.host_str(), env.port_or_known_default())
        && env_host.eq_ignore_ascii_case(&host)
        && env_port == port
        && (scheme == "https" || env.scheme() == "http")
    {
        return true;
    }
    scheme == "https" && fetch::host_allowed(allowed_hosts, &host, port)
}

pub(super) fn check_captured_value(raw: String) -> Result<Zeroizing<String>> {
    let value = Zeroizing::new(raw);
    if value.is_empty() || value.len() > MAX_CREDENTIAL_VALUE {
        return Err(OdxError::validation(
            "upstream.credential_capture_failed",
            "captured credential value is empty or too large",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(OdxError::validation(
            "upstream.credential_capture_failed",
            "captured credential value contains control characters",
        ));
    }
    Ok(value)
}

pub fn capture_from_query(url: &url::Url, name: &str) -> Result<Zeroizing<String>> {
    let found = url
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                format!("query parameter {name} was not present in the captured URL"),
            )
        })?;
    check_captured_value(found)
}

pub fn capture_from_fragment(url: &url::Url, name: Option<&str>) -> Result<Zeroizing<String>> {
    let fragment = url.fragment().ok_or_else(|| {
        OdxError::validation(
            "upstream.credential_capture_failed",
            "the captured URL had no fragment",
        )
    })?;
    let found = match name {
        Some(name) => url::form_urlencoded::parse(fragment.as_bytes())
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .ok_or_else(|| {
                OdxError::validation(
                    "upstream.credential_capture_failed",
                    format!("fragment parameter {name} was not present in the captured URL"),
                )
            })?,
        None => fragment.to_owned(),
    };
    check_captured_value(found)
}

pub fn capture_from_cookies(cookies: &[(String, String)], name: &str) -> Result<Zeroizing<String>> {
    let found = cookies
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                format!("cookie {name} was not present"),
            )
        })?;
    check_captured_value(found)
}

pub fn capture_from_json(body: &[u8], pointer: &str) -> Result<Zeroizing<String>> {
    let parsed: Value = serde_json::from_slice(body).map_err(|_| {
        OdxError::validation(
            "upstream.credential_capture_failed",
            "credential response was not valid JSON",
        )
    })?;
    let target = parsed.pointer(pointer).ok_or_else(|| {
        OdxError::validation(
            "upstream.credential_capture_failed",
            format!("JSON pointer {pointer} was not found in the response"),
        )
    })?;
    let raw = target
        .as_str()
        .ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                format!("JSON pointer {pointer} did not resolve to a string"),
            )
        })?
        .to_owned();
    check_captured_value(raw)
}

pub fn capture_from_header(headers: &HeaderMap, name: &str) -> Result<Zeroizing<String>> {
    let raw = headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                format!("response header {name} was not present"),
            )
        })?
        .to_owned();
    check_captured_value(raw)
}

/// Optional `expires_in` seconds parsed from a URL's query or fragment parameter.
pub fn extract_expires_in_from_url(url: &url::Url, param: &str) -> Option<u64> {
    let raw = url
        .query_pairs()
        .find(|(k, _)| k == param)
        .map(|(_, v)| v.into_owned())
        .or_else(|| {
            url.fragment().and_then(|frag| {
                url::form_urlencoded::parse(frag.as_bytes())
                    .find(|(k, _)| k == param)
                    .map(|(_, v)| v.into_owned())
            })
        })?;
    parse_expires_in_str(&raw)
}

/// Optional `expires_in` seconds parsed from a JSON pointer (integer or numeric string).
pub fn extract_expires_in_from_json(body: &[u8], pointer: &str) -> Option<u64> {
    let parsed: Value = serde_json::from_slice(body).ok()?;
    let v = parsed.pointer(pointer)?;
    let secs = v
        .as_u64()
        .or_else(|| v.as_str().and_then(parse_expires_in_str))?;
    (1..=u64::from(MAX_CREDENTIAL_EXPIRES_IN_SECS))
        .contains(&secs)
        .then_some(secs)
}

fn parse_expires_in_str(raw: &str) -> Option<u64> {
    let secs = raw.trim().parse::<u64>().ok()?;
    (1..=u64::from(MAX_CREDENTIAL_EXPIRES_IN_SECS))
        .contains(&secs)
        .then_some(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_values_from_query_fragment_cookie_json_and_header() {
        let u = url::Url::parse(
            "https://odoo.example.test/auth/cb?token=q_tok_123&expires_in=900#session_token=f_tok_456&other=1",
        )
        .unwrap();
        assert_eq!(
            capture_from_query(&u, "token").unwrap().as_str(),
            "q_tok_123"
        );
        assert!(capture_from_query(&u, "missing").is_err());

        assert_eq!(
            capture_from_fragment(&u, Some("session_token"))
                .unwrap()
                .as_str(),
            "f_tok_456"
        );
        assert_eq!(
            capture_from_fragment(&u, None).unwrap().as_str(),
            "session_token=f_tok_456&other=1"
        );
        assert!(capture_from_fragment(&u, Some("missing")).is_err());
        assert_eq!(extract_expires_in_from_url(&u, "expires_in"), Some(900));

        let cookies = vec![
            ("other".into(), "x".into()),
            ("session_id".into(), "sess_abc_789".into()),
        ];
        assert_eq!(
            capture_from_cookies(&cookies, "session_id")
                .unwrap()
                .as_str(),
            "sess_abc_789"
        );
        assert!(capture_from_cookies(&cookies, "missing").is_err());

        let json_body = br#"{"nested":{"session_token":"tok_json_1"},"expires_in":1800}"#;
        assert_eq!(
            capture_from_json(json_body, "/nested/session_token")
                .unwrap()
                .as_str(),
            "tok_json_1"
        );
        assert_eq!(
            extract_expires_in_from_json(json_body, "/expires_in"),
            Some(1800)
        );
        assert!(capture_from_json(json_body, "/missing").is_err());
        assert!(
            capture_from_json(json_body, "/expires_in").is_err(),
            "non-string rejected"
        );

        let mut headers = HeaderMap::new();
        headers.insert("X-Auth-Token", HeaderValue::from_static("hdr_tok_999"));
        assert_eq!(
            capture_from_header(&headers, "x-auth-token")
                .unwrap()
                .as_str(),
            "hdr_tok_999"
        );
        assert!(capture_from_header(&headers, "x-missing").is_err());
    }

    #[test]
    fn only_the_environment_and_declared_hosts_are_allowed() {
        let env_url = "https://odoo.example.test";
        let hosts = vec!["login.example.test".to_owned()];
        assert!(browser_capture_url_allowed(
            &url::Url::parse("https://odoo.example.test/cb?t=1").unwrap(),
            env_url,
            &hosts
        ));
        assert!(browser_capture_url_allowed(
            &url::Url::parse("https://login.example.test/done#t=1").unwrap(),
            env_url,
            &hosts
        ));
        assert!(
            !browser_capture_url_allowed(
                &url::Url::parse("https://unlisted.example.test/cb?t=1").unwrap(),
                env_url,
                &hosts
            ),
            "unlisted host must not capture"
        );
        assert!(
            !browser_capture_url_allowed(
                &url::Url::parse("http://odoo.example.test/cb?t=1").unwrap(),
                env_url,
                &hosts
            ),
            "plaintext http on non-loopback rejected"
        );
        assert!(browser_capture_url_allowed(
            &url::Url::parse("http://127.0.0.1:8069/cb?t=1").unwrap(),
            "http://127.0.0.1:8069",
            &[]
        ));
    }
}
