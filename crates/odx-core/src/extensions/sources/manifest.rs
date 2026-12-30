//! What a plugin declares about its environment sources, and its validation on save.
use super::*;

/// Declarative mapping from each JSON object in the source list to an `EnvironmentSourceDraft`.
/// Values are RFC 6901 JSON pointers (starting with `/`) or plain top-level field names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentSourceMapping {
    pub external_key: String,
    pub name: String,
    pub url: String,
    pub database: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub default_login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tags: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub headers: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub credential_flow_id: Option<String>,
}

/// How an environment source obtains its list of drafts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum EnvironmentSourceKind {
    /// Declarative HTTPS request to one of the plugin's declared `hosts` (no redirects).
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        method: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
        headers: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        body: Option<String>,
        /// RFC 6901 JSON pointer to the array of items in the JSON response (e.g. `""` for root or `"/items"`).
        #[serde(default)]
        list_pointer: String,
        mapping: Box<EnvironmentSourceMapping>,
        /// Optional static credential flow id on the *same* plugin applied to imported environments.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        credential_flow_id: Option<String>,
    },
    /// Drafts provided by the plugin's sandboxed code via `odx.submitEnvironmentSource`.
    Bridge,
}

/// One environment source declared in a plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginEnvironmentSource {
    /// Stable identifier (1 to 40 letters, digits, _ or -), unique within the plugin.
    pub id: String,
    pub label: String,
    #[serde(flatten)]
    pub source: EnvironmentSourceKind,
}

fn valid_pointer(p: &str, allow_empty: bool) -> bool {
    if p.is_empty() {
        return allow_empty;
    }
    p.len() <= 256 && !p.chars().any(char::is_control)
}

/// Names of the `{{secret:NAME}}` tags in `text`, each checked.
fn secret_names(text: &str, what: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{secret:") {
        let after = &rest[start + "{{secret:".len()..];
        let end = after
            .find("}}")
            .ok_or_else(|| invalid(format!("{what}: unclosed {{{{secret:...}}}} tag")))?;
        let name = &after[..end];
        if name.is_empty()
            || name.len() > 40
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(invalid(format!("{what}: invalid secret name {name}")));
        }
        names.push(name.to_owned());
        rest = &after[end + 2..];
    }
    Ok(names)
}

/// Host and port a source URL template calls, checked against the plugin's hosts. They are recorded
/// in Activity, so a secret is only allowed after them.
pub(super) fn source_authority(template: &str, hosts: &[String]) -> Result<(String, u16)> {
    const MARK: &str = "odxsecretvalue";
    let marks = secret_names(template, "environment source url")?
        .into_iter()
        .map(|name| (name, MARK.to_owned()))
        .collect();
    let parsed = url::Url::parse(&fetch::with_secrets(template, &marks)?)
        .map_err(|_| invalid("environment source url must be an absolute https:// URL"))?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid(
            "environment source url must use https:// without embedded credentials",
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if host.contains(MARK) {
        return Err(invalid(
            "environment source url cannot use {{secret:NAME}} in its host",
        ));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    if !fetch::host_allowed(hosts, &host, port) {
        return Err(invalid(format!(
            "environment source host {host}:{port} is not among the plugin's hosts"
        )));
    }
    Ok((host, port))
}

/// Validate and normalize `environment_sources` in a plugin draft.
pub(in crate::extensions) fn clean_environment_sources(
    sources: &[PluginEnvironmentSource],
    hosts: &[String],
    flows: &[CredentialFlow],
    has_credentials: bool,
) -> Result<Vec<PluginEnvironmentSource>> {
    if sources.len() > MAX_PLUGIN_ENV_SOURCES {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_ENV_SOURCES} environment sources"
        )));
    }
    let mut seen = HashSet::new();
    sources
        .iter()
        .map(|entry| {
            let id = entry.id.trim();
            if !valid_id(id) || !seen.insert(id.to_owned()) {
                return Err(invalid(
                    "environment source ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let label = clean_text(&entry.label, "environment source label", 80, true)?;
            let source = match &entry.source {
                EnvironmentSourceKind::Http {
                    url,
                    method,
                    headers,
                    body,
                    list_pointer,
                    mapping,
                    credential_flow_id,
                } => {
                    let url = url.trim().to_owned();
                    if url.is_empty()
                        || url.len() > MAX_SOURCE_URL
                        || url.chars().any(char::is_control)
                    {
                        return Err(invalid(
                            "environment source url must be 1 to 2048 characters",
                        ));
                    }
                    source_authority(&url, hosts)?;
                    let method = match method.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(m) => {
                            let upper = m.to_ascii_uppercase();
                            if !["GET", "POST"].contains(&upper.as_str()) {
                                return Err(invalid(
                                    "environment source method must be GET or POST",
                                ));
                            }
                            Some(upper)
                        }
                        None => None,
                    };
                    if headers.len() > MAX_SOURCE_HEADERS {
                        return Err(invalid(format!(
                            "environment source allows up to {MAX_SOURCE_HEADERS} headers"
                        )));
                    }
                    let mut clean_headers = BTreeMap::new();
                    for (k, v) in headers {
                        let name = HeaderName::from_bytes(k.trim().as_bytes()).map_err(|_| {
                            invalid(format!("environment source header {k} is not valid"))
                        })?;
                        if matches!(
                            name.as_str(),
                            "host" | "content-length" | "connection" | "transfer-encoding"
                        ) {
                            return Err(invalid(format!("Odx sets the {name} header itself")));
                        }
                        if v.len() > 4096 || v.chars().any(char::is_control) {
                            return Err(invalid("environment source header value is invalid"));
                        }
                        secret_names(v, "environment source header")?;
                        clean_headers.insert(k.trim().to_owned(), v.clone());
                    }
                    let body = match body {
                        Some(b) if !b.is_empty() => {
                            if b.len() > MAX_SOURCE_BODY {
                                return Err(invalid(format!(
                                    "environment source body is up to {MAX_SOURCE_BODY} bytes"
                                )));
                            }
                            secret_names(b, "environment source body")?;
                            Some(b.clone())
                        }
                        _ => None,
                    };
                    let list_pointer = list_pointer.trim().to_owned();
                    if !list_pointer.is_empty() && !list_pointer.starts_with('/') {
                        return Err(invalid(
                            "environment source list_pointer must be empty or start with /",
                        ));
                    }
                    if !valid_pointer(&list_pointer, true) {
                        return Err(invalid("environment source list_pointer is invalid"));
                    }
                    let mapping = Box::new(clean_mapping(mapping)?);
                    let credential_flow_id =
                        clean_flow_ref(credential_flow_id.as_deref(), flows, has_credentials)?;
                    EnvironmentSourceKind::Http {
                        url,
                        method,
                        headers: clean_headers,
                        body,
                        list_pointer,
                        mapping,
                        credential_flow_id,
                    }
                }
                EnvironmentSourceKind::Bridge => EnvironmentSourceKind::Bridge,
            };
            Ok(PluginEnvironmentSource {
                id: id.to_owned(),
                label,
                source,
            })
        })
        .collect()
}

pub(super) fn clean_flow_ref(
    flow_id: Option<&str>,
    flows: &[CredentialFlow],
    has_credentials: bool,
) -> Result<Option<String>> {
    let Some(fid) = flow_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if !has_credentials || !flows.iter().any(|f| f.id == fid) {
        return Err(invalid(format!(
            "environment source credential_flow_id {fid} must reference a credential flow on the same plugin"
        )));
    }
    Ok(Some(fid.to_owned()))
}

fn clean_mapping(m: &EnvironmentSourceMapping) -> Result<EnvironmentSourceMapping> {
    for (name, val) in [
        ("external_key", m.external_key.trim()),
        ("name", m.name.trim()),
        ("url", m.url.trim()),
        ("database", m.database.trim()),
    ] {
        if !valid_pointer(val, false) {
            return Err(invalid(format!(
                "environment source mapping.{name} must be a non-empty field name or JSON pointer"
            )));
        }
    }
    let clean_opt = |v: &Option<String>, what: &str| -> Result<Option<String>> {
        match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => {
                if !valid_pointer(s, false) {
                    return Err(invalid(format!(
                        "environment source mapping.{what} is invalid"
                    )));
                }
                Ok(Some(s.to_owned()))
            }
            None => Ok(None),
        }
    };
    let login = clean_opt(&m.login, "login")?;
    let default_login = clean_opt(&m.default_login, "default_login")?;
    if login.is_none() && default_login.is_none() {
        return Err(invalid(
            "environment source mapping requires login or default_login",
        ));
    }
    Ok(EnvironmentSourceMapping {
        external_key: m.external_key.trim().to_owned(),
        name: m.name.trim().to_owned(),
        url: m.url.trim().to_owned(),
        database: m.database.trim().to_owned(),
        login,
        default_login,
        project: clean_opt(&m.project, "project")?,
        stage: clean_opt(&m.stage, "stage")?,
        tags: clean_opt(&m.tags, "tags")?,
        headers: clean_opt(&m.headers, "headers")?,
        credential_flow_id: clean_opt(&m.credential_flow_id, "credential_flow_id")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_only_allowed_after_the_host_of_a_source_url() {
        let hosts = ["*.example.test".to_owned(), "example.test".to_owned()];
        let ok = "https://api.example.test/{{secret:KEY}}/list?token={{secret:KEY}}";
        assert_eq!(
            source_authority(ok, &hosts).unwrap(),
            ("api.example.test".to_owned(), 443)
        );
        for bad in [
            "https://{{secret:KEY}}.example.test/list",
            "https:/{{secret:KEY}}.example.test/list",
            "https:{{secret:KEY}}.example.test/list",
            "https://api.example.test:{{secret:KEY}}/list",
            "https://{{secret:KEY}}@api.example.test/list",
            "https://u:{{secret:KEY}}@api.example.test/list",
            "{{secret:KEY}}://api.example.test/list",
            "{{secret:KEY}}",
            "http://api.example.test/list",
            "https://other.test/list",
            "https://api.example.test:8443/list",
        ] {
            assert!(source_authority(bad, &hosts).is_err(), "{bad}");
        }
    }
}
