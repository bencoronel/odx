//! Checks on `credential_flows` when a plugin is saved.
use super::{template::*, *};
use std::collections::HashSet;

fn valid_param_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '=')
}

fn valid_json_pointer(pointer: &str) -> bool {
    !pointer.is_empty()
        && pointer.len() <= 256
        && pointer.starts_with('/')
        && !pointer.chars().any(char::is_control)
}

/// The host part of an `https://` URL template, placeholders unrendered.
pub(super) fn authority(url_template: &str) -> Option<&str> {
    url_template
        .get(..8)
        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))?;
    url_template[8..].split(['/', '?', '#']).next()
}

/// A host written in the manifest must be in `hosts`; one built from a placeholder is checked when the flow runs.
fn check_static_host(url_template: &str, what: &str, hosts: &[String]) -> Result<()> {
    let authority = authority(url_template)
        .ok_or_else(|| invalid(format!("{what} must start with https://")))?;
    if authority.is_empty() || authority.contains('@') {
        return Err(invalid(format!(
            "{what} must have a host without user credentials"
        )));
    }
    if authority.contains('{') {
        return Ok(());
    }
    let parsed = url::Url::parse(&format!("https://{authority}/"))
        .map_err(|_| invalid(format!("{what} has an invalid host")))?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(443);
    if !fetch::host_allowed(hosts, &host, port) {
        return Err(invalid(format!(
            "{what}: {host}:{port} is not among the plugin's hosts"
        )));
    }
    Ok(())
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn check_line(
    template: &str,
    what: &str,
    max: usize,
    allow_secrets: bool,
    earlier: &Earlier,
) -> Result<()> {
    if template.is_empty() || template.len() > max || template.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{what} must be 1 to {max} single-line characters"
        )));
    }
    check_placeholders(template, what, allow_secrets, earlier)
}

/// Starts at the environment, at `https://`, or at a loopback server (only reached when it is the environment).
fn check_browser_prefix(url: &str, what: &str) -> Result<()> {
    let lower = url.to_ascii_lowercase();
    if url.starts_with("{env.url}")
        || [
            "https://",
            "http://localhost",
            "http://127.0.0.1",
            "http://[::1]",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return Ok(());
    }
    Err(invalid(format!(
        "{what} must start with https://, {{env.url}} or http://localhost/127.0.0.1"
    )))
}

fn clean_pattern(pattern: &str, what: &str, earlier: &Earlier) -> Result<String> {
    let pattern = pattern.trim();
    check_line(pattern, what, MAX_CREDENTIAL_PATTERN, false, earlier)?;
    check_browser_prefix(pattern, what)?;
    Ok(pattern.to_owned())
}

fn clean_param_name(name: &str, what: &str) -> Result<String> {
    let name = name.trim();
    if !valid_param_name(name) {
        return Err(invalid(format!("{what} is not valid")));
    }
    Ok(name.to_owned())
}

/// Validate and normalize `credential_flows` in a plugin draft.
pub(in crate::extensions) fn clean_credential_flows(
    flows: &[CredentialFlow],
    hosts: &[String],
) -> Result<Vec<CredentialFlow>> {
    if flows.len() > MAX_PLUGIN_CREDENTIAL_FLOWS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_CREDENTIAL_FLOWS} credential flows"
        )));
    }
    let mut seen_ids = HashSet::new();
    flows
        .iter()
        .map(|flow| clean_credential_flow(flow, hosts, &mut seen_ids))
        .collect()
}

fn clean_credential_flow(
    flow: &CredentialFlow,
    hosts: &[String],
    seen_ids: &mut HashSet<String>,
) -> Result<CredentialFlow> {
    let id = flow.id.trim();
    if !valid_id(id) || !seen_ids.insert(id.to_owned()) {
        return Err(invalid(
            "credential flow ids are 1 to 40 letters, digits, _ or -, each used once",
        ));
    }
    let label = clean_text(&flow.label, "credential flow label", 60, true)?;
    if flow.steps.is_empty() || flow.steps.len() > MAX_CREDENTIAL_FLOW_STEPS {
        return Err(invalid(format!(
            "credential flow {id} must have 1 to {MAX_CREDENTIAL_FLOW_STEPS} steps"
        )));
    }
    if let Some(t) = flow.timeout_secs
        && !(MIN_CREDENTIAL_FLOW_TIMEOUT_SECS..=MAX_CREDENTIAL_FLOW_TIMEOUT_SECS).contains(&t)
    {
        return Err(invalid(format!(
            "credential flow {id}: timeout_secs must be between {MIN_CREDENTIAL_FLOW_TIMEOUT_SECS} and {MAX_CREDENTIAL_FLOW_TIMEOUT_SECS}"
        )));
    }
    if let Some(e) = flow.expires_in
        && !(1..=MAX_CREDENTIAL_EXPIRES_IN_SECS).contains(&e)
    {
        return Err(invalid(format!(
            "credential flow {id}: expires_in must be between 1 and {MAX_CREDENTIAL_EXPIRES_IN_SECS} seconds"
        )));
    }
    let apply = clean_credential_apply(&flow.apply)?;
    let mut earlier = Earlier {
        any: false,
        saved: HashSet::new(),
    };
    let mut steps = Vec::with_capacity(flow.steps.len());
    for step in &flow.steps {
        let step = clean_credential_step(step, hosts, &earlier)?;
        let (CredentialStep::Browser { save_as, .. } | CredentialStep::Http { save_as, .. }) =
            &step;
        earlier.any = true;
        earlier.saved.extend(save_as.clone());
        steps.push(step);
    }
    Ok(CredentialFlow {
        id: id.to_owned(),
        label,
        steps,
        apply,
        browser_profile: flow.browser_profile,
        expires_in: flow.expires_in,
        timeout_secs: flow.timeout_secs,
    })
}

fn clean_save_as(save_as: Option<&str>) -> Result<Option<String>> {
    let Some(name) = trimmed(save_as) else {
        return Ok(None);
    };
    if !valid_ident(name) {
        return Err(invalid("save_as must be 1 to 40 letters, digits or _"));
    }
    Ok(Some(name.to_owned()))
}

fn clean_credential_step(
    step: &CredentialStep,
    hosts: &[String],
    earlier: &Earlier,
) -> Result<CredentialStep> {
    match step {
        CredentialStep::Browser {
            url,
            match_url,
            capture,
            finish_url,
            cancel_navigation,
            save_as,
            expires_in_param,
        } => {
            let url = url.trim().to_owned();
            check_line(
                &url,
                "browser url",
                MAX_CREDENTIAL_URL_TEMPLATE,
                true,
                earlier,
            )?;
            check_browser_prefix(&url, "browser url")?;
            if authority(&url).is_some() {
                check_static_host(&url, "browser url", hosts)?;
            }
            let match_url = clean_pattern(match_url, "browser match_url", earlier)?;
            let finish_url = trimmed(finish_url.as_deref())
                .map(|pattern| clean_pattern(pattern, "browser finish_url", earlier))
                .transpose()?;
            if *cancel_navigation && finish_url.is_some() {
                return Err(invalid(
                    "browser cancel_navigation stops at the captured page, so finish_url would never load: use one of them",
                ));
            }
            let capture = match capture {
                BrowserCapture::Query { name } => BrowserCapture::Query {
                    name: clean_param_name(name, "browser query capture name")?,
                },
                BrowserCapture::Fragment { name } => BrowserCapture::Fragment {
                    name: trimmed(name.as_deref())
                        .map(|name| clean_param_name(name, "browser fragment capture name"))
                        .transpose()?,
                },
                BrowserCapture::Cookie { name } => BrowserCapture::Cookie {
                    name: clean_param_name(name, "browser cookie capture name")?,
                },
            };
            let expires_in_param = trimmed(expires_in_param.as_deref())
                .map(|name| clean_param_name(name, "expires_in_param"))
                .transpose()?;
            Ok(CredentialStep::Browser {
                url,
                match_url,
                capture,
                finish_url,
                cancel_navigation: *cancel_navigation,
                save_as: clean_save_as(save_as.as_deref())?,
                expires_in_param,
            })
        }
        CredentialStep::Http {
            url,
            method,
            headers,
            body,
            capture,
            save_as,
            expires_in_pointer,
        } => {
            let url = url.trim().to_owned();
            check_line(&url, "http url", MAX_CREDENTIAL_URL_TEMPLATE, true, earlier)?;
            check_static_host(&url, "http step url", hosts)?;
            let method = match trimmed(method.as_deref()) {
                Some(m) => {
                    let upper = m.to_ascii_uppercase();
                    if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&upper.as_str()) {
                        return Err(invalid("http step method: GET, POST, PUT, PATCH or DELETE"));
                    }
                    Some(upper)
                }
                None => None,
            };
            if headers.len() > MAX_CREDENTIAL_HEADERS {
                return Err(invalid(format!(
                    "http step allows up to {MAX_CREDENTIAL_HEADERS} headers"
                )));
            }
            let mut clean_headers = BTreeMap::new();
            for (k, v) in headers {
                let name = HeaderName::from_bytes(k.trim().as_bytes())
                    .map_err(|_| invalid(format!("http step header {k} is not valid")))?;
                if matches!(
                    name.as_str(),
                    "host" | "content-length" | "connection" | "transfer-encoding"
                ) {
                    return Err(invalid(format!("Odx sets the {name} header itself")));
                }
                check_line(v, "http header value", 4096, true, earlier)?;
                clean_headers.insert(k.trim().to_owned(), v.clone());
            }
            let body = match body {
                Some(b) if !b.is_empty() => {
                    if b.len() > MAX_CREDENTIAL_BODY {
                        return Err(invalid(format!(
                            "http step body is up to {MAX_CREDENTIAL_BODY} bytes"
                        )));
                    }
                    if b.chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                    {
                        return Err(invalid("http body contains disallowed control characters"));
                    }
                    check_placeholders(b, "http body", true, earlier)?;
                    Some(b.clone())
                }
                _ => None,
            };
            let capture = match capture {
                HttpCapture::Json { pointer } => {
                    let pointer = pointer.trim();
                    if !valid_json_pointer(pointer) {
                        return Err(invalid(
                            "http json capture pointer must start with / and have no control characters",
                        ));
                    }
                    HttpCapture::Json {
                        pointer: pointer.to_owned(),
                    }
                }
                HttpCapture::Header { name } => {
                    let name = name.trim();
                    HeaderName::from_bytes(name.as_bytes())
                        .map_err(|_| invalid(format!("http capture header {name} is not valid")))?;
                    HttpCapture::Header {
                        name: name.to_owned(),
                    }
                }
            };
            let expires_in_pointer = match trimmed(expires_in_pointer.as_deref()) {
                Some(p) => {
                    if !valid_json_pointer(p) {
                        return Err(invalid("expires_in_pointer must be a valid JSON pointer"));
                    }
                    Some(p.to_owned())
                }
                None => None,
            };
            Ok(CredentialStep::Http {
                url,
                method,
                headers: clean_headers,
                body,
                capture,
                save_as: clean_save_as(save_as.as_deref())?,
                expires_in_pointer,
            })
        }
    }
}

fn clean_credential_apply(apply: &CredentialApply) -> Result<CredentialApply> {
    match apply {
        CredentialApply::Secret => Ok(CredentialApply::Secret),
        CredentialApply::Header { name, template } => {
            let name = name.trim();
            let template = template.trim();
            if template.is_empty()
                || template.len() > 256
                || !template.contains("{{value}}")
                || template.chars().any(char::is_control)
            {
                return Err(invalid(
                    "header apply template must be 1 to 256 characters and include {{value}}",
                ));
            }
            if !crate::headers::is_sensitive(name) {
                return Err(invalid(format!(
                    "credential header {name} must be a sensitive header"
                )));
            }
            let sample = template.replace("{{value}}", "sample");
            crate::headers::validate(&[crate::headers::HeaderEntry {
                name: name.to_owned(),
                value: sample,
                enabled: true,
            }])?;
            Ok(CredentialApply::Header {
                name: name.to_owned(),
                template: template.to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_browser_flow() -> CredentialFlow {
        CredentialFlow {
            id: "sign-in".into(),
            label: "Sign-in".into(),
            steps: vec![CredentialStep::Browser {
                url: "https://login.example.test/authorize?target={env.url}&db={env.database}&user={env.login}&client={{secret:CLIENT_ID}}".into(),
                match_url: "https://{env.host}/auth/callback*".into(),
                capture: BrowserCapture::Query { name: "token".into() },
                finish_url: Some("https://{env.host}/web*".into()),
                cancel_navigation: false,
                save_as: Some("code".into()),
                expires_in_param: Some("expires_in".into()),
            }],
            apply: CredentialApply::Secret,
            browser_profile: BrowserProfile::Ephemeral,
            expires_in: Some(3600),
            timeout_secs: Some(120),
        }
    }

    #[test]
    fn validates_credential_flows_patterns_hosts_templates_and_limits() {
        let hosts = vec!["login.example.test".to_owned()];
        let flow = sample_browser_flow();
        let cleaned = clean_credential_flows(std::slice::from_ref(&flow), &hosts).unwrap();
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].id, "sign-in");

        // Chained browser -> http flow.
        let chained = CredentialFlow {
            id: "two-step".into(),
            label: "Two steps".into(),
            steps: vec![
                CredentialStep::Browser {
                    url: "https://login.example.test/auth?db={env.database}".into(),
                    match_url: "https://{env.host}/cb*".into(),
                    capture: BrowserCapture::Fragment {
                        name: Some("code".into()),
                    },
                    finish_url: None,
                    cancel_navigation: true,
                    save_as: Some("auth_code".into()),
                    expires_in_param: None,
                },
                CredentialStep::Http {
                    url: "https://login.example.test/token".into(),
                    method: Some("post".into()),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        "Basic {{secret:CLIENT_CRED}}".into(),
                    )]),
                    body: Some("code={{capture:auth_code}}&fallback={{capture}}".into()),
                    capture: HttpCapture::Json {
                        pointer: "/session_token".into(),
                    },
                    save_as: None,
                    expires_in_pointer: Some("/expires_in".into()),
                },
            ],
            apply: CredentialApply::Header {
                name: "Authorization".into(),
                template: "Bearer {{value}}".into(),
            },
            browser_profile: BrowserProfile::Persistent,
            expires_in: None,
            timeout_secs: Some(180),
        };
        let cleaned = clean_credential_flows(std::slice::from_ref(&chained), &hosts).unwrap();
        assert_eq!(cleaned[0].steps.len(), 2);

        // Duplicate flow ids rejected.
        assert!(clean_credential_flows(&[flow.clone(), flow.clone()], &hosts).is_err());

        // Exceeding MAX_PLUGIN_CREDENTIAL_FLOWS rejected.
        let too_many: Vec<_> = (0..=MAX_PLUGIN_CREDENTIAL_FLOWS)
            .map(|i| CredentialFlow {
                id: format!("f-{i}"),
                ..flow.clone()
            })
            .collect();
        assert!(clean_credential_flows(&too_many, &hosts).is_err());

        // Exceeding MAX_CREDENTIAL_FLOW_STEPS rejected.
        let mut too_many_steps = flow.clone();
        too_many_steps.steps = vec![flow.steps[0].clone(); MAX_CREDENTIAL_FLOW_STEPS + 1];
        assert!(clean_credential_flows(&[too_many_steps], &hosts).is_err());

        // Timeout bounds enforced.
        for bad_timeout in [0, 4, MAX_CREDENTIAL_FLOW_TIMEOUT_SECS + 1] {
            let mut f = flow.clone();
            f.timeout_secs = Some(bad_timeout);
            assert!(clean_credential_flows(&[f], &hosts).is_err());
        }

        // Http step targeting undeclared host or plaintext http rejected.
        let mut bad_host = chained.clone();
        assert!(clean_credential_flows(&[bad_host.clone()], &[]).is_err());
        if let CredentialStep::Http { url, .. } = &mut bad_host.steps[1] {
            *url = "http://login.example.test/token".into();
        }
        assert!(clean_credential_flows(&[bad_host], &hosts).is_err());

        // Secrets in match_url rejected.
        let mut secret_in_match = flow.clone();
        if let CredentialStep::Browser { match_url, .. } = &mut secret_in_match.steps[0] {
            *match_url = "https://{env.host}/cb?s={{secret:X}}".into();
        }
        assert!(clean_credential_flows(&[secret_in_match], &hosts).is_err());

        // Unknown capture reference rejected.
        let mut bad_capture_ref = chained.clone();
        if let CredentialStep::Http { body, .. } = &mut bad_capture_ref.steps[1] {
            *body = Some("code={{capture:unknown}}".into());
        }
        assert!(clean_credential_flows(&[bad_capture_ref], &hosts).is_err());

        // Capture in first step rejected.
        let mut first_step_capture = flow.clone();
        if let CredentialStep::Browser { url, .. } = &mut first_step_capture.steps[0] {
            *url = "https://login.example.test/?c={{capture}}".into();
        }
        assert!(clean_credential_flows(&[first_step_capture], &hosts).is_err());

        // Header apply without {{value}}, on reserved header, or on non-sensitive header rejected.
        for bad_apply in [
            CredentialApply::Header {
                name: "Authorization".into(),
                template: "Bearer static".into(),
            },
            CredentialApply::Header {
                name: "Host".into(),
                template: "{{value}}".into(),
            },
            CredentialApply::Header {
                name: "Accept".into(),
                template: "{{value}}".into(),
            },
        ] {
            let mut f = flow.clone();
            f.apply = bad_apply;
            assert!(clean_credential_flows(&[f], &hosts).is_err());
        }
    }

    #[test]
    fn browser_steps_start_on_the_environment_or_a_declared_host() {
        let hosts = vec!["login.example.test".to_owned()];
        let with_url = |start: &str| {
            let mut flow = sample_browser_flow();
            if let CredentialStep::Browser { url, .. } = &mut flow.steps[0] {
                *url = start.into();
            }
            clean_credential_flows(&[flow], &hosts)
        };
        for start in [
            "https://login.example.test/login",
            "{env.url}/web/login",
            "https://{env.host}/web/login",
            "http://localhost:8069/web/login",
        ] {
            assert!(with_url(start).is_ok(), "{start}");
        }
        for start in [
            "https://evil.example.test/?s={{secret:X}}",
            "HttpS://evil.example.test/",
            "https://login.example.test:8443/login",
            "https://evil.example.test\\.login.example.test/",
            "https://login.example.test@evil.example.test/",
            "http://login.example.test/login",
        ] {
            assert!(with_url(start).is_err(), "{start}");
        }
    }

    #[test]
    fn cancel_navigation_and_finish_url_exclude_each_other() {
        let hosts = vec!["login.example.test".to_owned()];
        let mut flow = sample_browser_flow();
        if let CredentialStep::Browser {
            cancel_navigation, ..
        } = &mut flow.steps[0]
        {
            *cancel_navigation = true;
        }
        assert!(clean_credential_flows(std::slice::from_ref(&flow), &hosts).is_err());
        if let CredentialStep::Browser { finish_url, .. } = &mut flow.steps[0] {
            *finish_url = None;
        }
        assert!(clean_credential_flows(&[flow], &hosts).is_ok());
    }
}
