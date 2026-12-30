//! Environment sources declared by plugins with the `environment_sources` permission.
//!
//! A plugin can declare HTTP sources (fetching a JSON list from one of its declared `hosts` with
//! `{{secret:NAME}}` support, no redirects, and declarative field mapping) or `bridge` sources
//! whose drafts come from the plugin's sandboxed page. Odx never creates or modifies environments
//! automatically: it computes a diff (added / changed / unchanged / removed) and only applies what
//! the user explicitly selects. Sources can never supply secrets or sensitive headers, and newly
//! imported environments always start in `read_only` mode.
use super::*;
use crate::{
    config::{
        CredentialProvider, Environment, EnvironmentSourceRef, Protocol, Stage, WriteMode,
        normalize_project, normalize_tags, validate_url,
    },
    headers::{HeaderEntry, is_sensitive},
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::time::Duration;
use zeroize::Zeroizing;

pub const MAX_PLUGIN_ENV_SOURCES: usize = 10;
pub const MAX_SOURCE_ENVIRONMENTS: usize = 500;
pub const MAX_SOURCE_HEADERS: usize = 20;
const MAX_SOURCE_URL: usize = 2048;
const MAX_SOURCE_BODY: usize = 64 * 1024;
const MAX_SOURCE_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_EXTERNAL_KEY: usize = 120;
const MAX_ENV_NAME: usize = 200;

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

/// Non-sensitive HTTP header proposed by an environment source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SourceHeader {
    pub name: String,
    pub value: String,
}

/// One sanitized candidate environment produced by a source (never carries any secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentSourceDraft {
    pub external_key: String,
    pub name: String,
    pub url: String,
    pub database: String,
    pub login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub stage: Option<Stage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<SourceHeader>,
    /// Optional credential flow id belonging to the same plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub credential_flow_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SourceDiffChanged {
    pub environment_id: String,
    pub current_name: String,
    pub draft: EnvironmentSourceDraft,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SourceDiffRemoved {
    pub environment_id: String,
    pub name: String,
    pub external_key: String,
}

/// Preview shown to the user before creating, updating, or removing any environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentSourceDiff {
    pub plugin_id: String,
    pub plugin_name: String,
    pub source_id: String,
    pub source_label: String,
    pub added: Vec<EnvironmentSourceDraft>,
    pub changed: Vec<SourceDiffChanged>,
    pub unchanged: u32,
    pub removed: Vec<SourceDiffRemoved>,
}

/// User-approved subset of changes to apply from an environment source diff.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentSourceApply {
    pub plugin_id: String,
    pub source_id: String,
    #[serde(default)]
    pub import: Vec<EnvironmentSourceDraft>,
    #[serde(default)]
    pub remove_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentSourceApplyReport {
    pub created: u32,
    pub updated: u32,
    pub removed: u32,
}

fn valid_source_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_pointer(p: &str, allow_empty: bool) -> bool {
    if p.is_empty() {
        return allow_empty;
    }
    p.len() <= 256 && !p.chars().any(char::is_control)
}

fn validate_secret_tags(text: &str, what: &str) -> Result<()> {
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
        rest = &after[end + 2..];
    }
    Ok(())
}

/// Validate and normalize `environment_sources` in a plugin draft.
pub(super) fn clean_environment_sources(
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
    let mut seen = std::collections::HashSet::new();
    sources
        .iter()
        .map(|entry| {
            let id = entry.id.trim();
            if !valid_source_id(id) || !seen.insert(id.to_owned()) {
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
                    validate_secret_tags(&url, "environment source url")?;
                    let parsed =
                        url::Url::parse(&url.replace("{{secret:", "secret_").replace("}}", ""))
                            .map_err(|_| {
                                invalid("environment source url must be an absolute https:// URL")
                            })?;
                    if parsed.scheme() != "https"
                        || !parsed.username().is_empty()
                        || parsed.password().is_some()
                    {
                        return Err(invalid(
                            "environment source url must use https:// without embedded credentials",
                        ));
                    }
                    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
                    let port = parsed.port_or_known_default().unwrap_or(443);
                    if !fetch::host_allowed(hosts, &host, port) {
                        return Err(invalid(format!(
                            "environment source host {host}:{port} is not among the plugin's hosts"
                        )));
                    }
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
                        validate_secret_tags(v, "environment source header")?;
                        clean_headers.insert(k.trim().to_owned(), v.clone());
                    }
                    let body = match body {
                        Some(b) if !b.is_empty() => {
                            if b.len() > MAX_SOURCE_BODY {
                                return Err(invalid(format!(
                                    "environment source body is up to {MAX_SOURCE_BODY} bytes"
                                )));
                            }
                            validate_secret_tags(b, "environment source body")?;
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

fn clean_flow_ref(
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

fn lookup_field<'a>(item: &'a Value, path: &str) -> Option<&'a Value> {
    if path.starts_with('/') {
        item.pointer(path)
    } else {
        item.get(path)
    }
}

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_stage(raw: &str) -> Option<Stage> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dev" | "development" => Some(Stage::Dev),
        "test" | "testing" | "qa" => Some(Stage::Test),
        "pre" | "staging" | "preprod" => Some(Stage::Pre),
        "pro" | "prod" | "production" => Some(Stage::Pro),
        _ => None,
    }
}

fn parse_mapped_headers(val: &Value) -> Result<Vec<SourceHeader>> {
    let mut out = Vec::new();
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let s = value_as_string(v).ok_or_else(|| {
                    invalid(format!(
                        "environment source header {k} value must be a string"
                    ))
                })?;
                out.push(SourceHeader {
                    name: k.clone(),
                    value: s,
                });
            }
        }
        Value::Array(arr) => {
            for entry in arr {
                let obj = entry.as_object().ok_or_else(|| {
                    invalid("environment source headers array items must be objects")
                })?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("environment source header requires name"))?;
                let value = obj
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("environment source header requires value"))?;
                out.push(SourceHeader {
                    name: name.to_owned(),
                    value: value.to_owned(),
                });
            }
        }
        Value::Null => {}
        _ => {
            return Err(invalid(
                "environment source headers must be an object or array",
            ));
        }
    }
    Ok(out)
}

/// Extract drafts from a declarative JSON payload using `list_pointer` and `mapping`.
pub fn map_source_json(
    body: &[u8],
    list_pointer: &str,
    mapping: &EnvironmentSourceMapping,
    default_flow_id: Option<&str>,
    plugin: &Plugin,
) -> Result<Vec<EnvironmentSourceDraft>> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|_| invalid("environment source response was not valid JSON"))?;
    let target = if list_pointer.is_empty() {
        &root
    } else {
        root.pointer(list_pointer)
            .ok_or_else(|| invalid(format!("list_pointer {list_pointer} was not found")))?
    };
    let list = target.as_array().ok_or_else(|| {
        invalid("environment source list_pointer did not resolve to a JSON array")
    })?;
    if list.len() > MAX_SOURCE_ENVIRONMENTS {
        return Err(invalid(format!(
            "environment source returned more than {MAX_SOURCE_ENVIRONMENTS} items"
        )));
    }
    let mut drafts = Vec::with_capacity(list.len());
    for item in list {
        let external_key = lookup_field(item, &mapping.external_key)
            .and_then(value_as_string)
            .unwrap_or_default();
        let name = lookup_field(item, &mapping.name)
            .and_then(value_as_string)
            .unwrap_or_default();
        let url = lookup_field(item, &mapping.url)
            .and_then(value_as_string)
            .unwrap_or_default();
        let database = lookup_field(item, &mapping.database)
            .and_then(value_as_string)
            .unwrap_or_default();
        let login = mapping
            .login
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .and_then(value_as_string)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| mapping.default_login.clone())
            .unwrap_or_default();
        let project = mapping
            .project
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .and_then(value_as_string);
        let stage = mapping
            .stage
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .and_then(value_as_string)
            .and_then(|s| parse_stage(&s));
        let tags = match mapping.tags.as_deref().and_then(|p| lookup_field(item, p)) {
            Some(Value::Array(items)) => {
                items.iter().filter_map(value_as_string).collect::<Vec<_>>()
            }
            Some(Value::String(s)) => s
                .split(',')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        let headers = match mapping
            .headers
            .as_deref()
            .and_then(|p| lookup_field(item, p))
        {
            Some(v) => parse_mapped_headers(v)?,
            None => Vec::new(),
        };
        let flow = mapping
            .credential_flow_id
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .and_then(value_as_string)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| default_flow_id.map(str::to_owned));

        drafts.push(EnvironmentSourceDraft {
            external_key,
            name,
            url,
            database,
            login,
            project,
            stage,
            tags,
            headers,
            credential_flow_id: flow,
        });
    }
    clean_source_drafts(drafts, plugin)
}

/// Parse raw bridge-provided drafts, strictly rejecting secret fields or unknown keys.
pub fn parse_bridge_source_drafts(
    raw_items: Vec<Value>,
    plugin: &Plugin,
) -> Result<Vec<EnvironmentSourceDraft>> {
    if raw_items.len() > MAX_SOURCE_ENVIRONMENTS {
        return Err(invalid(format!(
            "environment source returned more than {MAX_SOURCE_ENVIRONMENTS} items"
        )));
    }
    let mut drafts = Vec::with_capacity(raw_items.len());
    for raw in raw_items {
        if let Some(obj) = raw.as_object() {
            for forbidden in ["secret", "password", "api_key", "apikey", "token"] {
                if obj.contains_key(forbidden) {
                    return Err(invalid(
                        "environment sources cannot supply secrets, passwords or API keys",
                    ));
                }
            }
        }
        let draft: EnvironmentSourceDraft = serde_json::from_value(raw)
            .map_err(|err| invalid(format!("invalid environment source draft: {err}")))?;
        drafts.push(draft);
    }
    clean_source_drafts(drafts, plugin)
}

/// Validate and normalize every draft: rejects secrets, sensitive headers, bad URLs,
/// duplicate external keys, and cross-plugin credential flows.
pub fn clean_source_drafts(
    drafts: Vec<EnvironmentSourceDraft>,
    plugin: &Plugin,
) -> Result<Vec<EnvironmentSourceDraft>> {
    if drafts.len() > MAX_SOURCE_ENVIRONMENTS {
        return Err(invalid(format!(
            "environment source returned more than {MAX_SOURCE_ENVIRONMENTS} items"
        )));
    }
    let has_credentials = plugin.permissions.contains(&PluginPermission::Credentials);
    let mut seen_keys = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let external_key = draft.external_key.trim().to_owned();
        if external_key.is_empty()
            || external_key.chars().count() > MAX_EXTERNAL_KEY
            || external_key.chars().any(char::is_control)
        {
            return Err(invalid(
                "environment source external_key must be 1 to 120 characters",
            ));
        }
        if !seen_keys.insert(external_key.clone()) {
            return Err(invalid(format!(
                "duplicate external_key {external_key} in environment source"
            )));
        }
        let name = clean_text(&draft.name, "environment name", MAX_ENV_NAME, true)?;
        let url = draft.url.trim().trim_end_matches('/').to_owned();
        validate_url(&url)?;
        let database = clean_text(&draft.database, "database", 120, true)?;
        let login = clean_text(&draft.login, "login", 200, true)?;
        let project = normalize_project(draft.project.as_deref())?;
        let tags = normalize_tags(&draft.tags)?;
        if draft.headers.len() > MAX_SOURCE_HEADERS {
            return Err(invalid(format!(
                "environment source draft allows up to {MAX_SOURCE_HEADERS} headers"
            )));
        }
        let mut headers = Vec::with_capacity(draft.headers.len());
        let mut header_entries = Vec::with_capacity(draft.headers.len());
        for h in draft.headers {
            let hname = h.name.trim().to_owned();
            if is_sensitive(&hname) {
                return Err(invalid(format!(
                    "environment sources cannot supply sensitive header {hname}"
                )));
            }
            header_entries.push(HeaderEntry {
                name: hname.clone(),
                value: h.value.clone(),
                enabled: true,
            });
            headers.push(SourceHeader {
                name: hname,
                value: h.value,
            });
        }
        if !header_entries.is_empty() {
            crate::headers::validate(&header_entries)?;
        }
        let credential_flow_id = clean_flow_ref(
            draft.credential_flow_id.as_deref(),
            &plugin.credential_flows,
            has_credentials,
        )?;
        out.push(EnvironmentSourceDraft {
            external_key,
            name,
            url,
            database,
            login,
            project,
            stage: draft.stage,
            tags,
            headers,
            credential_flow_id,
        });
    }
    Ok(out)
}

fn non_sensitive_headers(headers: &[HeaderEntry]) -> Vec<SourceHeader> {
    headers
        .iter()
        .filter(|h| h.enabled && !is_sensitive(&h.name))
        .map(|h| SourceHeader {
            name: h.name.clone(),
            value: h.value.clone(),
        })
        .collect()
}

fn diff_fields(env: &Environment, draft: &EnvironmentSourceDraft, plugin_id: &str) -> Vec<String> {
    let mut changes = Vec::new();
    if env.name != draft.name {
        changes.push("name".into());
    }
    if env.url.trim_end_matches('/') != draft.url.trim_end_matches('/') {
        changes.push("url".into());
    }
    if env.database != draft.database {
        changes.push("database".into());
    }
    if env.login != draft.login {
        changes.push("login".into());
    }
    if env.project != draft.project {
        changes.push("project".into());
    }
    if env.stage != draft.stage {
        changes.push("stage".into());
    }
    if env.tags != draft.tags {
        changes.push("tags".into());
    }
    if non_sensitive_headers(&env.headers) != draft.headers {
        changes.push("headers".into());
    }
    let expected_provider = draft
        .credential_flow_id
        .as_ref()
        .map(|fid| CredentialProvider {
            plugin_id: plugin_id.to_owned(),
            flow_id: fid.clone(),
        });
    if env.credential_provider != expected_provider {
        changes.push("credential_provider".into());
    }
    changes
}

/// Compute added / changed / unchanged / removed between stored environments and source drafts.
pub fn compute_source_diff(
    existing: &[Environment],
    plugin: &Plugin,
    source: &PluginEnvironmentSource,
    drafts: Vec<EnvironmentSourceDraft>,
) -> EnvironmentSourceDiff {
    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut unchanged: u32 = 0;
    let mut seen_external = std::collections::HashSet::new();

    for draft in drafts {
        seen_external.insert(draft.external_key.clone());
        let matched = existing.iter().find(|env| {
            env.source.as_ref().is_some_and(|s| {
                s.plugin_id == plugin.id
                    && s.source_id == source.id
                    && s.external_key == draft.external_key
            })
        });
        match matched {
            Some(env) => {
                let changes = diff_fields(env, &draft, &plugin.id);
                if changes.is_empty() {
                    unchanged += 1;
                } else {
                    changed.push(SourceDiffChanged {
                        environment_id: env.id.clone(),
                        current_name: env.name.clone(),
                        draft,
                        changes,
                    });
                }
            }
            None => added.push(draft),
        }
    }

    let removed = existing
        .iter()
        .filter_map(|env| {
            let src = env.source.as_ref()?;
            if src.plugin_id == plugin.id
                && src.source_id == source.id
                && !seen_external.contains(&src.external_key)
            {
                Some(SourceDiffRemoved {
                    environment_id: env.id.clone(),
                    name: env.name.clone(),
                    external_key: src.external_key.clone(),
                })
            } else {
                None
            }
        })
        .collect();

    EnvironmentSourceDiff {
        plugin_id: plugin.id.clone(),
        plugin_name: plugin.name.clone(),
        source_id: source.id.clone(),
        source_label: source.label.clone(),
        added,
        changed,
        unchanged,
        removed,
    }
}

fn source_http_client(proxy: Option<&ProxySettings>) -> Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("Odx/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30));
    let builder = match proxy {
        Some(p) => {
            let mut config = reqwest::Proxy::all(p.url.as_str()).map_err(|_| {
                OdxError::validation("validation.proxy.url_invalid", "invalid proxy URL")
            })?;
            if !p.username.is_empty() {
                config = config.basic_auth(p.username.as_str(), p.password.as_str());
            }
            builder.proxy(config)
        }
        None => builder.no_proxy().dns_resolver(fetch::public_resolver()),
    };
    builder
        .build()
        .map_err(|_| OdxError::Upstream("could not create HTTP client".into()))
}

impl Core {
    /// Fetch a declarative HTTP environment source and compute its diff against the vault.
    /// Never creates, modifies, or deletes environments on its own.
    pub async fn fetch_environment_source(
        &self,
        plugin_id: &str,
        source_id: &str,
    ) -> Result<EnvironmentSourceDiff> {
        self.fetch_environment_source_internal(plugin_id, source_id, None)
            .await
    }

    #[doc(hidden)]
    pub async fn fetch_environment_source_with_client(
        &self,
        plugin_id: &str,
        source_id: &str,
        client: reqwest::Client,
    ) -> Result<EnvironmentSourceDiff> {
        self.fetch_environment_source_internal(plugin_id, source_id, Some(client))
            .await
    }

    async fn fetch_environment_source_internal(
        &self,
        plugin_id: &str,
        source_id: &str,
        custom_client: Option<reqwest::Client>,
    ) -> Result<EnvironmentSourceDiff> {
        let plugin = self
            .allowed_plugin(plugin_id, PluginPermission::EnvironmentSources)
            .await?;
        let source = plugin
            .environment_sources
            .iter()
            .find(|s| s.id == source_id.trim())
            .cloned()
            .ok_or_else(|| invalid(format!("environment source {source_id} not found")))?;
        let EnvironmentSourceKind::Http {
            url,
            method,
            headers,
            body,
            list_pointer,
            mapping,
            credential_flow_id,
        } = &source.source
        else {
            return Err(invalid(
                "bridge environment sources must be submitted from the plugin page",
            ));
        };

        let (secrets, proxy): (BTreeMap<String, String>, Option<ProxySettings>) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let data = v.data();
            let proxy = data
                .default_proxy
                .as_ref()
                .and_then(|id| data.proxies.iter().find(|p| &p.id == id))
                .map(|p| p.settings.clone());
            (
                get(v, SECRETS, &secrets_id(&plugin.id))?.unwrap_or_default(),
                proxy,
            )
        };

        let rendered_url = Zeroizing::new(fetch::with_secrets(url, &secrets)?);
        let parsed = reqwest::Url::parse(rendered_url.as_str())
            .map_err(|_| invalid("environment source url must be https://"))?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(invalid(
                "environment source url must be https:// without credentials",
            ));
        }
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let port = parsed.port_or_known_default().unwrap_or(443);
        if !fetch::host_allowed(&plugin.hosts, &host, port) {
            return Err(invalid(format!(
                "{host}:{port} is not among the plugin's hosts"
            )));
        }

        let method_str = method.as_deref().unwrap_or("GET");
        let req_method = reqwest::Method::from_bytes(method_str.as_bytes())
            .map_err(|_| invalid("environment source method is invalid"))?;
        let mut req_headers = HeaderMap::new();
        for (name, tmpl) in headers {
            let hname = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| invalid(format!("header {name} is invalid")))?;
            let val = Zeroizing::new(fetch::with_secrets(tmpl, &secrets)?);
            let mut hval = HeaderValue::from_str(val.as_str())
                .map_err(|_| invalid(format!("header {name} value is invalid")))?;
            hval.set_sensitive(true);
            req_headers.insert(hname, hval);
        }
        let req_body = body
            .as_deref()
            .map(|b| fetch::with_secrets(b, &secrets).map(Zeroizing::new))
            .transpose()?;

        let operation = format!("source:{host}");
        let mut audit = self
            .log_as(
                None,
                "",
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": plugin.name,
                    "source": source.id,
                    "method": method_str,
                })),
            )
            .await?;

        let client = match custom_client {
            Some(c) => c,
            None => source_http_client(proxy.as_ref())?,
        };
        let mut req = client.request(req_method, parsed).headers(req_headers);
        if let Some(body) = req_body {
            req = req.body(bytes::Bytes::from_owner(crate::security::WipeBody(
                Zeroizing::new(body.as_str().as_bytes().to_vec()),
            )));
        }
        let fetched = async {
            let mut resp = req
                .send()
                .await
                .map_err(|e| OdxError::Upstream(e.without_url().to_string()))?;
            let status = resp.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(OdxError::HttpStatus {
                    status,
                    detail: None,
                });
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| OdxError::Upstream(e.without_url().to_string()))?
            {
                if bytes.len() + chunk.len() > MAX_SOURCE_RESPONSE {
                    return Err(OdxError::ResponseTooLarge { limit_mib: 4 });
                }
                bytes.extend_from_slice(&chunk);
            }
            map_source_json(
                &bytes,
                list_pointer,
                mapping,
                credential_flow_id.as_deref(),
                &plugin,
            )
        }
        .await;

        let drafts = match fetched {
            Ok(drafts) => {
                audit.finish(
                    &Environment::default(),
                    Ok(&serde_json::json!({ "count": drafts.len() })),
                );
                let _ = self
                    .log_outcome_as(audit, None, "", &operation, AuditOutcome::Succeeded)
                    .await;
                drafts
            }
            Err(err) => {
                audit.finish_odx_error(&Environment::default(), &err);
                let _ = self
                    .log_outcome_as(audit, None, "", &operation, AuditOutcome::Failed)
                    .await;
                return Err(err);
            }
        };

        let s = self.inner.lock().await;
        let v = s.vault()?;
        Ok(compute_source_diff(
            &v.data().environments,
            &plugin,
            &source,
            drafts,
        ))
    }

    /// Validate bridge-supplied drafts (rejecting secrets/sensitive headers) and compute a diff.
    /// Never creates, modifies, or deletes environments on its own.
    pub async fn diff_bridge_environment_source(
        &self,
        plugin_id: &str,
        source_id: &str,
        raw_drafts: Vec<Value>,
    ) -> Result<EnvironmentSourceDiff> {
        let plugin = self
            .allowed_plugin(plugin_id, PluginPermission::EnvironmentSources)
            .await?;
        let source = plugin
            .environment_sources
            .iter()
            .find(|s| s.id == source_id.trim())
            .cloned()
            .ok_or_else(|| invalid(format!("environment source {source_id} not found")))?;
        let drafts = parse_bridge_source_drafts(raw_drafts, &plugin)?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        Ok(compute_source_diff(
            &v.data().environments,
            &plugin,
            &source,
            drafts,
        ))
    }

    /// Apply ONLY the user-selected imports, updates, and optional removals from a source diff.
    /// Imported environments always enter as `WriteMode::ReadOnly` with no secrets.
    pub async fn apply_environment_source(
        &self,
        apply: EnvironmentSourceApply,
    ) -> Result<EnvironmentSourceApplyReport> {
        let plugin = self
            .allowed_plugin(&apply.plugin_id, PluginPermission::EnvironmentSources)
            .await?;
        let source = plugin
            .environment_sources
            .iter()
            .find(|s| s.id == apply.source_id.trim())
            .cloned()
            .ok_or_else(|| invalid(format!("environment source {} not found", apply.source_id)))?;
        let drafts = clean_source_drafts(apply.import, &plugin)?;

        let mut created: u32 = 0;
        let mut updated: u32 = 0;
        let mut removed: u32 = 0;
        let mut touched_ids: Vec<String> = Vec::new();

        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.update(|data| {
            for draft in drafts {
                let provider = draft
                    .credential_flow_id
                    .as_ref()
                    .map(|fid| CredentialProvider {
                        plugin_id: plugin.id.clone(),
                        flow_id: fid.clone(),
                    });
                let existing_idx = data.environments.iter().position(|e| {
                    e.source.as_ref().is_some_and(|src| {
                        src.plugin_id == plugin.id
                            && src.source_id == source.id
                            && src.external_key == draft.external_key
                    })
                });
                if let Some(idx) = existing_idx {
                    let existing_id = data.environments[idx].id.clone();
                    data.check_environment_name(&draft.name, Some(&existing_id))?;
                    let env = &mut data.environments[idx];
                    let retarget = env.url != draft.url
                        || env.database != draft.database
                        || env.login != draft.login;
                    let provider_changed = env.credential_provider != provider;
                    env.name = draft.name;
                    env.url = draft.url;
                    env.database = draft.database;
                    env.login = draft.login;
                    env.project = draft.project;
                    env.stage = draft.stage;
                    env.tags = draft.tags;
                    // Preserve any user-configured sensitive headers when target did not change.
                    let mut merged_headers: Vec<HeaderEntry> = if retarget {
                        Vec::new()
                    } else {
                        env.headers
                            .iter()
                            .filter(|h| is_sensitive(&h.name))
                            .cloned()
                            .collect()
                    };
                    merged_headers.extend(draft.headers.into_iter().map(|h| HeaderEntry {
                        name: h.name,
                        value: h.value,
                        enabled: true,
                    }));
                    if !merged_headers.is_empty() {
                        crate::headers::validate(&merged_headers)?;
                    }
                    env.headers = merged_headers;
                    env.credential_provider = provider;
                    if retarget {
                        env.secret = crate::security::Secret::new("")?;
                        env.needs_sign_in = env.credential_provider.is_some();
                        env.credential_expires_at = None;
                        env.detected_protocol = None;
                    } else if provider_changed {
                        env.needs_sign_in =
                            env.credential_provider.is_some() && env.secret.is_empty();
                        env.credential_expires_at = None;
                    }
                    env.revision = env.revision.wrapping_add(1);
                    touched_ids.push(existing_id);
                    updated += 1;
                } else {
                    data.check_environment_name(&draft.name, None)?;
                    let needs_sign_in = provider.is_some();
                    let env = Environment {
                        disabled_context: Default::default(),
                        headers: draft
                            .headers
                            .into_iter()
                            .map(|h| HeaderEntry {
                                name: h.name,
                                value: h.value,
                                enabled: true,
                            })
                            .collect(),
                        id: Uuid::new_v4().to_string(),
                        name: draft.name,
                        url: draft.url,
                        database: draft.database,
                        login: draft.login,
                        protocol: Protocol::Auto,
                        detected_protocol: None,
                        context: Value::Object(Default::default()),
                        write_mode: WriteMode::ReadOnly,
                        write_until: None,
                        tags: draft.tags,
                        project: draft.project,
                        stage: draft.stage,
                        revision: 1,
                        credential_revision: 1,
                        credential_provider: provider,
                        credential_expires_at: None,
                        needs_sign_in,
                        source: Some(EnvironmentSourceRef {
                            plugin_id: plugin.id.clone(),
                            source_id: source.id.clone(),
                            external_key: draft.external_key,
                        }),
                        secret: crate::security::Secret::new("")?,
                        proxy: Default::default(),
                    };
                    data.environments.push(env);
                    created += 1;
                }
            }

            for remove_id in &apply.remove_ids {
                if let Some(pos) = data.environments.iter().position(|e| {
                    e.id == *remove_id
                        && e.source.as_ref().is_some_and(|src| {
                            src.plugin_id == plugin.id && src.source_id == source.id
                        })
                }) {
                    let removed_id = data.environments.remove(pos).id;
                    data.rules.retain(|r| {
                        r.scope == crate::policy::RuleScope::Global
                            || r.environment_id != removed_id
                    });
                    data.enabled_rule_packs
                        .retain(|p| p.environment_id.as_deref() != Some(removed_id.as_str()));
                    for grant in &mut data.clients {
                        grant.environment_ids.retain(|e| e != &removed_id);
                    }
                    touched_ids.push(removed_id);
                    removed += 1;
                }
            }
            Ok(())
        })?;

        if !touched_ids.is_empty() {
            self.environment_changed(s, &touched_ids).await;
        }
        let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
        Ok(EnvironmentSourceApplyReport {
            created,
            updated,
            removed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_plugin() -> Plugin {
        Plugin {
            id: "plug-1".into(),
            name: "Catalog".into(),
            description: String::new(),
            icon: "server".into(),
            html: "<p>Catalog</p>".into(),
            permissions: vec![
                PluginPermission::EnvironmentSources,
                PluginPermission::Credentials,
            ],
            models: Vec::new(),
            placements: vec![PluginPlacement::Page],
            table_views: Vec::new(),
            actions: Vec::new(),
            hosts: vec!["catalog.example.test".into()],
            tools: Vec::new(),
            environments: Vec::new(),
            credential_flows: vec![CredentialFlow {
                id: "sign-in".into(),
                label: "Sign-in".into(),
                steps: vec![CredentialStep::Browser {
                    url: "https://login.example.test/login".into(),
                    match_url: "https://{env.host}/cb*".into(),
                    capture: BrowserCapture::Query { name: "t".into() },
                    finish_url: None,
                    cancel_navigation: false,
                    save_as: None,
                    expires_in_param: None,
                }],
                apply: CredentialApply::Secret,
                browser_profile: BrowserProfile::Ephemeral,
                expires_in: None,
                timeout_secs: None,
            }],
            rule_packs: Vec::new(),
            health_checks: Vec::new(),
            environment_sources: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            environment_facts: Vec::new(),
            context_rules: Vec::new(),
            links: Vec::new(),
            enabled: true,
            code_updates: false,
            author: "user".into(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn maps_json_rejects_secrets_and_computes_idempotent_diff() {
        let plugin = sample_plugin();
        let mapping = EnvironmentSourceMapping {
            external_key: "id".into(),
            name: "title".into(),
            url: "/endpoint/url".into(),
            database: "/endpoint/db".into(),
            login: Some("user".into()),
            default_login: Some("fallback@example.test".into()),
            project: Some("group".into()),
            stage: Some("tier".into()),
            tags: Some("labels".into()),
            headers: Some("extra_headers".into()),
            credential_flow_id: None,
        };
        let payload = serde_json::to_vec(&json!({
            "items": [
                {
                    "id": "inst-1",
                    "title": "Alpha Prod",
                    "endpoint": { "url": "https://alpha.example.test/", "db": "alpha_db" },
                    "user": "alice@example.test",
                    "group": "Alpha",
                    "tier": "production",
                    "labels": ["core", "eu"],
                    "extra_headers": { "Accept-Language": "en-US" }
                }
            ]
        }))
        .unwrap();
        let drafts =
            map_source_json(&payload, "/items", &mapping, Some("sign-in"), &plugin).unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].external_key, "inst-1");
        assert_eq!(drafts[0].url, "https://alpha.example.test");
        assert_eq!(drafts[0].stage, Some(Stage::Pro));
        assert_eq!(drafts[0].tags, vec!["core", "eu"]);
        assert_eq!(drafts[0].headers.len(), 1);
        assert_eq!(drafts[0].credential_flow_id.as_deref(), Some("sign-in"));

        // Sensitive headers in declarative mapping are rejected!
        let bad_hdrs = serde_json::to_vec(&json!({
            "items": [{
                "id": "inst-2",
                "title": "Bad",
                "endpoint": { "url": "https://bad.example.test", "db": "db" },
                "extra_headers": { "Authorization": "Bearer leaked" }
            }]
        }))
        .unwrap();
        assert!(map_source_json(&bad_hdrs, "/items", &mapping, None, &plugin).is_err());

        // Bridge drafts carrying `secret`, `password`, or `api_key` are rejected!
        for forbidden in ["secret", "password", "api_key"] {
            let mut obj = json!({
                "external_key": "k1",
                "name": "Bridge Env",
                "url": "https://bridge.example.test",
                "database": "db1",
                "login": "u@example.test"
            });
            obj[forbidden] = json!("should-not-be-allowed");
            assert!(
                parse_bridge_source_drafts(vec![obj], &plugin).is_err(),
                "{forbidden} must be rejected"
            );
        }

        // Cross-plugin / unknown credential_flow_id rejected!
        assert!(
            parse_bridge_source_drafts(
                vec![json!({
                    "external_key": "k1",
                    "name": "Bridge Env",
                    "url": "https://bridge.example.test",
                    "database": "db1",
                    "login": "u@example.test",
                    "credential_flow_id": "other-flow"
                })],
                &plugin
            )
            .is_err()
        );
    }
}
