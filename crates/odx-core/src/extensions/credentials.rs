//! Declarative credential flows for plugins: Odx executes the browser/HTTP steps and stores
//! the captured credential directly in the encrypted vault without exposing it to plugin pages.
use super::*;
use crate::{
    config::{CredentialProvider, Environment},
    environments::EnvironmentView,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use zeroize::Zeroizing;

pub const MAX_PLUGIN_CREDENTIAL_FLOWS: usize = 10;
pub const MAX_CREDENTIAL_FLOW_STEPS: usize = 6;
pub const DEFAULT_CREDENTIAL_FLOW_TIMEOUT_SECS: u32 = 180;
pub const MIN_CREDENTIAL_FLOW_TIMEOUT_SECS: u32 = 5;
pub const MAX_CREDENTIAL_FLOW_TIMEOUT_SECS: u32 = 600;
pub const MAX_CREDENTIAL_URL_TEMPLATE: usize = 2048;
pub const MAX_CREDENTIAL_PATTERN: usize = 512;
pub const MAX_CREDENTIAL_HEADERS: usize = 20;
pub const MAX_CREDENTIAL_BODY: usize = 64 * 1024;
pub const MAX_CREDENTIAL_VALUE: usize = 16 * 1024;
const MAX_CREDENTIAL_HTTP_RESPONSE: usize = 1024 * 1024;
const MAX_CREDENTIAL_EXPIRES_IN_SECS: u32 = 365 * 24 * 3600;

/// Browser isolation mode for `browser` steps in a credential flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum BrowserProfile {
    /// Fresh ephemeral browser context per execution (no cookies or storage retained).
    #[default]
    Ephemeral,
    /// Dedicated persistent profile directory per plugin and flow so the provider can remember the session.
    Persistent,
}

/// A declarative credential flow offered by a plugin with the `credentials` permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct CredentialFlow {
    /// Stable identifier (1 to 40 letters, digits, _ or -), unique within the plugin.
    pub id: String,
    /// Human-readable label shown in the environment authentication selector.
    pub label: String,
    /// Ordered steps executed by Odx; the final captured value is applied according to `apply`.
    pub steps: Vec<CredentialStep>,
    /// Where the captured credential is stored on the environment.
    pub apply: CredentialApply,
    /// Isolation mode for browser steps (`ephemeral` by default).
    #[serde(default)]
    pub browser_profile: BrowserProfile,
    /// Optional fallback lifetime in seconds when no step captures one dynamically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub expires_in: Option<u32>,
    /// Maximum total duration for the flow in seconds (default 180, up to 600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub timeout_secs: Option<u32>,
}

/// One step in a declarative credential flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum CredentialStep {
    /// Opens an isolated, ephemeral browser window at `url` and captures a value when navigation
    /// reaches a URL matching `match_url`.
    Browser {
        /// URL template supporting `{env.url}`, `{env.host}`, `{env.database}`, `{env.login}`,
        /// `{{secret:NAME}}`, and `{{capture}}` / `{{capture:NAME}}` from earlier steps.
        url: String,
        /// URL glob pattern (`*` wildcard) that triggers value capture.
        match_url: String,
        /// Where to extract the value once `match_url` matches.
        capture: BrowserCapture,
        /// Optional URL glob pattern indicating when the window may close after capture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        finish_url: Option<String>,
        /// Cancel the captured navigation instead of letting it finish. Default `false`.
        #[serde(default)]
        cancel_navigation: bool,
        /// Optional capture name for later steps (`{{capture:NAME}}`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        save_as: Option<String>,
        /// Optional query/fragment parameter name holding credential lifetime in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        expires_in_param: Option<String>,
    },
    /// Makes a direct HTTPS request (no redirects) to a host declared in the plugin's `hosts`.
    Http {
        /// HTTPS URL template supporting `{env.*}`, `{{secret:NAME}}`, and `{{capture*}}`.
        url: String,
        /// HTTP method (GET, POST, PUT, PATCH, DELETE); defaults to GET.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        method: Option<String>,
        /// Request headers whose values may hold templates (`{{secret:NAME}}`, `{{capture*}}`).
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
        headers: BTreeMap<String, String>,
        /// Optional request body template.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        body: Option<String>,
        /// Where to extract the value from the HTTP response.
        capture: HttpCapture,
        /// Optional capture name for later steps (`{{capture:NAME}}`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        save_as: Option<String>,
        /// Optional RFC 6901 JSON pointer to a lifetime in seconds in a JSON response body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        expires_in_pointer: Option<String>,
    },
}

/// Where a `browser` step extracts its credential value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum BrowserCapture {
    /// Query parameter `?name=...`.
    Query { name: String },
    /// Fragment parameter `#name=...` (or the whole fragment when `name` is omitted).
    Fragment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        name: Option<String>,
    },
    /// Cookie `name` from the environment's domain.
    Cookie { name: String },
}

/// Where an `http` step extracts its credential value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum HttpCapture {
    /// RFC 6901 JSON pointer into a JSON response body (e.g. `/session_token`).
    Json { pointer: String },
    /// Case-insensitive HTTP response header name.
    Header { name: String },
}

/// Where the captured credential is applied on the target environment.
/// Tagged enum so additional targets can be added later without breaking manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum CredentialApply {
    /// Stores the value in the environment's `secret` (used as password / API key by all transports).
    Secret,
    /// Sets or replaces an enabled sensitive HTTP header on the environment, rendering `{{value}}` in `template`.
    Header { name: String, template: String },
}

/// Safe metadata returned to the desktop UI after running a credential flow (never carries the value).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct CredentialFlowOutcome {
    pub environment: EnvironmentView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub expires_at: Option<DateTime<Utc>>,
}

/// Outcome of one environment inside a batch credential sign-in run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum BatchSignInStatus {
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

/// Per-environment summary item in a batch sign-in report (never carries any secret).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct BatchSignInItem {
    pub environment_id: String,
    pub environment_name: String,
    pub status: BatchSignInStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub expires_at: Option<DateTime<Utc>>,
}

/// Summary returned when a batch sign-in run finishes or is cancelled.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct BatchSignInReport {
    pub items: Vec<BatchSignInItem>,
    pub succeeded: u32,
    pub failed: u32,
    pub skipped: u32,
    pub cancelled: bool,
}

/// Live progress update emitted before each environment in a batch sign-in run.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct BatchSignInProgress {
    pub index: u32,
    pub total: u32,
    pub environment_id: String,
    pub environment_name: String,
}

/// Parameters handed by the core to the desktop browser driver for one `browser` step.
pub struct BrowserStepRequest {
    pub title: String,
    pub url: Zeroizing<String>,
    pub match_url: String,
    pub finish_url: Option<String>,
    pub capture: BrowserCapture,
    pub cancel_navigation: bool,
    pub expires_in_param: Option<String>,
    pub env_url: String,
    pub allowed_hosts: Vec<String>,
    pub browser_profile: BrowserProfile,
    pub profile_dir: Option<std::path::PathBuf>,
    pub timeout: Duration,
    pub session: u64,
    pub session_watch: tokio::sync::watch::Receiver<u64>,
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

/// Value returned by the desktop browser driver (kept in zeroizing memory).
pub struct BrowserStepOutcome {
    pub value: Zeroizing<String>,
    pub expires_in: Option<u64>,
}

/// Host capability that opens an isolated ephemeral browser window for `CredentialStep::Browser`.
pub trait BrowserFlowDriver: Send + Sync {
    fn run_browser_step(
        &self,
        request: BrowserStepRequest,
    ) -> Pin<Box<dyn Future<Output = Result<BrowserStepOutcome>> + Send + '_>>;
}

pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Whether `url` is allowed as a starting URL for a `browser` step.
pub fn browser_start_url_allowed(url: &url::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    match url.scheme() {
        "https" => true,
        "http" => is_loopback_host(&host),
        _ => false,
    }
}

/// Whether `url` is allowed to trigger capture in a `browser` step: HTTPS (or HTTP on loopback)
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

/// Simple glob matching where `*` matches any sequence of characters (0 or more).
pub fn url_matches_pattern(url: &str, pattern: &str) -> bool {
    let u: Vec<char> = url.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ui, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ui) = (None, 0usize);
    while ui < u.len() {
        if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ui = ui;
            pi += 1;
        } else if pi < p.len() && p[pi] == u[ui] {
            ui += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ui += 1;
            ui = star_ui;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn check_captured_value(raw: String) -> Result<Zeroizing<String>> {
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

/// `host` or `host:port` (when non-default) of an environment URL.
pub(super) fn env_host_authority(env_url: &str) -> String {
    let Ok(parsed) = url::Url::parse(env_url) else {
        return String::new();
    };
    let host = parsed.host_str().unwrap_or_default();
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

/// Render a template with `{env.*}`, `{{secret:NAME}}`, and `{{capture}}` / `{{capture:NAME}}`.
pub(crate) fn render_template(
    template: &str,
    env: &Environment,
    secrets: &BTreeMap<String, String>,
    captures: &BTreeMap<String, Zeroizing<String>>,
    last_capture: Option<&Zeroizing<String>>,
    allow_secrets: bool,
) -> Result<Zeroizing<String>> {
    let env_url = env.url.trim_end_matches('/');
    let env_host = env_host_authority(env_url);
    let mut out = Zeroizing::new(String::with_capacity(template.len()));
    let mut rest = template;
    while !rest.is_empty() {
        let next_double = rest.find("{{");
        let next_env = rest.find("{env.");
        match (next_double, next_env) {
            (Some(d), Some(e)) if d <= e => {
                out.push_str(&rest[..d]);
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid("template tag {{...}} is not closed"))?;
                let tag = &after[..end];
                expand_double_tag(
                    tag,
                    secrets,
                    captures,
                    last_capture,
                    allow_secrets,
                    &mut out,
                )?;
                rest = &after[end + 2..];
            }
            (Some(d), None) => {
                out.push_str(&rest[..d]);
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid("template tag {{...}} is not closed"))?;
                let tag = &after[..end];
                expand_double_tag(
                    tag,
                    secrets,
                    captures,
                    last_capture,
                    allow_secrets,
                    &mut out,
                )?;
                rest = &after[end + 2..];
            }
            (_, Some(e)) => {
                out.push_str(&rest[..e]);
                let after = &rest[e + 1..];
                let end = after
                    .find('}')
                    .ok_or_else(|| invalid("environment placeholder {env.*} is not closed"))?;
                match &after[..end] {
                    "env.url" => out.push_str(env_url),
                    "env.host" => out.push_str(&env_host),
                    "env.database" => out.push_str(&env.database),
                    "env.login" => out.push_str(&env.login),
                    other => {
                        return Err(invalid(format!(
                            "unknown placeholder {{{other}}}; use {{env.url}}, {{env.host}}, {{env.database}} or {{env.login}}"
                        )));
                    }
                }
                rest = &after[end + 1..];
            }
            (None, None) => {
                out.push_str(rest);
                break;
            }
        }
    }
    Ok(out)
}

fn expand_double_tag(
    tag: &str,
    secrets: &BTreeMap<String, String>,
    captures: &BTreeMap<String, Zeroizing<String>>,
    last_capture: Option<&Zeroizing<String>>,
    allow_secrets: bool,
    out: &mut String,
) -> Result<()> {
    if let Some(name) = tag.strip_prefix("secret:") {
        if !allow_secrets {
            return Err(invalid("secrets are not allowed in URL match patterns"));
        }
        let value = secrets.get(name).ok_or_else(|| {
            invalid(format!(
                "no secret named {name}: the user sets it in Settings > Plugins"
            ))
        })?;
        out.push_str(value);
        return Ok(());
    }
    if tag == "capture" {
        let value = last_capture
            .ok_or_else(|| invalid("{{capture}} requires a previous step in the flow"))?;
        out.push_str(value.as_str());
        return Ok(());
    }
    if let Some(name) = tag.strip_prefix("capture:") {
        let value = captures.get(name).ok_or_else(|| {
            invalid(format!(
                "{{{{capture:{name}}}}} requires a previous step with save_as \"{name}\""
            ))
        })?;
        out.push_str(value.as_str());
        return Ok(());
    }
    Err(invalid(format!("unknown template tag {{{{{tag}}}}}")))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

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

fn validate_template_syntax(
    template: &str,
    what: &str,
    max: usize,
    allow_secrets: bool,
    has_previous: bool,
    known_captures: &std::collections::HashSet<String>,
) -> Result<()> {
    if template.is_empty() || template.len() > max || template.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{what} must be 1 to {max} single-line characters"
        )));
    }
    let mut rest = template;
    while !rest.is_empty() {
        let next_double = rest.find("{{");
        let next_env = rest.find("{env.");
        match (next_double, next_env) {
            (Some(d), Some(e)) if d <= e => {
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid(format!("{what}: unclosed {{{{...}}}} tag")))?;
                validate_tag(
                    &after[..end],
                    what,
                    allow_secrets,
                    has_previous,
                    known_captures,
                )?;
                rest = &after[end + 2..];
            }
            (Some(d), None) => {
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid(format!("{what}: unclosed {{{{...}}}} tag")))?;
                validate_tag(
                    &after[..end],
                    what,
                    allow_secrets,
                    has_previous,
                    known_captures,
                )?;
                rest = &after[end + 2..];
            }
            (_, Some(e)) => {
                let after = &rest[e + 1..];
                let end = after
                    .find('}')
                    .ok_or_else(|| invalid(format!("{what}: unclosed {{env.*}} placeholder")))?;
                if !matches!(
                    &after[..end],
                    "env.url" | "env.host" | "env.database" | "env.login"
                ) {
                    return Err(invalid(format!(
                        "{what}: unknown placeholder {{{}}}",
                        &after[..end]
                    )));
                }
                rest = &after[end + 1..];
            }
            (None, None) => break,
        }
    }
    Ok(())
}

fn validate_tag(
    tag: &str,
    what: &str,
    allow_secrets: bool,
    has_previous: bool,
    known_captures: &std::collections::HashSet<String>,
) -> Result<()> {
    if let Some(name) = tag.strip_prefix("secret:") {
        if !allow_secrets {
            return Err(invalid(format!("{what}: secrets are not allowed here")));
        }
        if !valid_ident(name) {
            return Err(invalid(format!(
                "{what}: secret names are 1 to 40 letters, digits or _"
            )));
        }
        return Ok(());
    }
    if tag == "capture" {
        if !has_previous {
            return Err(invalid(format!(
                "{what}: {{{{capture}}}} needs an earlier step"
            )));
        }
        return Ok(());
    }
    if let Some(name) = tag.strip_prefix("capture:") {
        if !valid_ident(name) || !known_captures.contains(name) {
            return Err(invalid(format!(
                "{what}: {{{{capture:{name}}}}} has no earlier step saving \"{name}\""
            )));
        }
        return Ok(());
    }
    Err(invalid(format!("{what}: unknown tag {{{{{tag}}}}}")))
}

fn allowed_url_prefix(url: &str, allow_env_url: bool) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://")
        || (allow_env_url && url.starts_with("{env.url}"))
        || (allow_env_url
            && (lower.starts_with("http://localhost")
                || lower.starts_with("http://127.0.0.1")
                || lower.starts_with("http://[::1]")))
}

/// Validate a static host in an `http` step URL against `hosts` when the host has no placeholders.
fn validate_static_http_host(url_template: &str, hosts: &[String]) -> Result<()> {
    let Some(after_scheme) = url_template
        .strip_prefix("https://")
        .or_else(|| url_template.strip_prefix("HTTPS://"))
    else {
        return Err(invalid("http step url must start with https://"));
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(invalid(
            "http step url must have a host without user credentials",
        ));
    }
    if authority.contains('{') {
        return Ok(());
    }
    let parsed = url::Url::parse(&format!("https://{authority}/"))
        .map_err(|_| invalid("http step url has an invalid host"))?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(443);
    if !fetch::host_allowed(hosts, &host, port) {
        return Err(invalid(format!(
            "http step host {host}:{port} is not among the plugin's hosts"
        )));
    }
    Ok(())
}

/// Validate and normalize `credential_flows` in a plugin draft.
pub(super) fn clean_credential_flows(
    flows: &[CredentialFlow],
    hosts: &[String],
) -> Result<Vec<CredentialFlow>> {
    if flows.len() > MAX_PLUGIN_CREDENTIAL_FLOWS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_CREDENTIAL_FLOWS} credential flows"
        )));
    }
    let mut seen_ids = std::collections::HashSet::new();
    flows
        .iter()
        .map(|flow| clean_credential_flow(flow, hosts, &mut seen_ids))
        .collect()
}

fn clean_credential_flow(
    flow: &CredentialFlow,
    hosts: &[String],
    seen_ids: &mut std::collections::HashSet<String>,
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
    let mut known_captures = std::collections::HashSet::new();
    let mut steps = Vec::with_capacity(flow.steps.len());
    for (idx, step) in flow.steps.iter().enumerate() {
        let has_prev = idx > 0;
        let cleaned = clean_credential_step(step, hosts, has_prev, &known_captures)?;
        if let Some(name) = step_save_as(&cleaned) {
            known_captures.insert(name.to_owned());
        }
        steps.push(cleaned);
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

fn step_save_as(step: &CredentialStep) -> Option<&str> {
    match step {
        CredentialStep::Browser { save_as, .. } | CredentialStep::Http { save_as, .. } => {
            save_as.as_deref()
        }
    }
}

fn clean_save_as(save_as: Option<&str>) -> Result<Option<String>> {
    let Some(name) = save_as.map(str::trim).filter(|s| !s.is_empty()) else {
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
    has_prev: bool,
    known_captures: &std::collections::HashSet<String>,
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
            validate_template_syntax(
                &url,
                "browser url",
                MAX_CREDENTIAL_URL_TEMPLATE,
                true,
                has_prev,
                known_captures,
            )?;
            if !allowed_url_prefix(&url, true) {
                return Err(invalid(
                    "browser url must start with https://, {env.url} or http://localhost/127.0.0.1",
                ));
            }
            let match_url = match_url.trim().to_owned();
            validate_template_syntax(
                &match_url,
                "browser match_url",
                MAX_CREDENTIAL_PATTERN,
                false,
                has_prev,
                known_captures,
            )?;
            if !allowed_url_prefix(&match_url, true) {
                return Err(invalid(
                    "browser match_url must start with https://, {env.url} or http://localhost/127.0.0.1",
                ));
            }
            let finish_url = match finish_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(pattern) => {
                    validate_template_syntax(
                        pattern,
                        "browser finish_url",
                        MAX_CREDENTIAL_PATTERN,
                        false,
                        has_prev,
                        known_captures,
                    )?;
                    if !allowed_url_prefix(pattern, true) {
                        return Err(invalid(
                            "browser finish_url must start with https://, {env.url} or http://localhost/127.0.0.1",
                        ));
                    }
                    Some(pattern.to_owned())
                }
                None => None,
            };
            let capture = match capture {
                BrowserCapture::Query { name } => {
                    let name = name.trim();
                    if !valid_param_name(name) {
                        return Err(invalid("browser query capture name is not valid"));
                    }
                    BrowserCapture::Query {
                        name: name.to_owned(),
                    }
                }
                BrowserCapture::Fragment { name } => {
                    let name = match name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(n) => {
                            if !valid_param_name(n) {
                                return Err(invalid("browser fragment capture name is not valid"));
                            }
                            Some(n.to_owned())
                        }
                        None => None,
                    };
                    BrowserCapture::Fragment { name }
                }
                BrowserCapture::Cookie { name } => {
                    let name = name.trim();
                    if !valid_param_name(name) {
                        return Err(invalid("browser cookie capture name is not valid"));
                    }
                    BrowserCapture::Cookie {
                        name: name.to_owned(),
                    }
                }
            };
            let expires_in_param = match expires_in_param
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(p) => {
                    if !valid_param_name(p) {
                        return Err(invalid("expires_in_param is not valid"));
                    }
                    Some(p.to_owned())
                }
                None => None,
            };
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
            validate_template_syntax(
                &url,
                "http url",
                MAX_CREDENTIAL_URL_TEMPLATE,
                true,
                has_prev,
                known_captures,
            )?;
            validate_static_http_host(&url, hosts)?;
            let method = match method.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
                validate_template_syntax(
                    v,
                    "http header value",
                    4096,
                    true,
                    has_prev,
                    known_captures,
                )?;
                clean_headers.insert(k.trim().to_owned(), v.clone());
            }
            let body = match body {
                Some(b) if !b.is_empty() => {
                    if b.len() > MAX_CREDENTIAL_BODY {
                        return Err(invalid(format!(
                            "http step body is up to {MAX_CREDENTIAL_BODY} bytes"
                        )));
                    }
                    // Bodies may contain newlines (JSON, form data), so validate tags only without rejecting \n/\r/\t.
                    validate_body_template(b, has_prev, known_captures)?;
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
            let expires_in_pointer = match expires_in_pointer
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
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

fn validate_body_template(
    body: &str,
    has_previous: bool,
    known_captures: &std::collections::HashSet<String>,
) -> Result<()> {
    if body
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid("http body contains disallowed control characters"));
    }
    let mut rest = body;
    while !rest.is_empty() {
        let next_double = rest.find("{{");
        let next_env = rest.find("{env.");
        match (next_double, next_env) {
            (Some(d), Some(e)) if d <= e => {
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid("http body: unclosed {{...}} tag"))?;
                validate_tag(
                    &after[..end],
                    "http body",
                    true,
                    has_previous,
                    known_captures,
                )?;
                rest = &after[end + 2..];
            }
            (Some(d), None) => {
                let after = &rest[d + 2..];
                let end = after
                    .find("}}")
                    .ok_or_else(|| invalid("http body: unclosed {{...}} tag"))?;
                validate_tag(
                    &after[..end],
                    "http body",
                    true,
                    has_previous,
                    known_captures,
                )?;
                rest = &after[end + 2..];
            }
            (_, Some(e)) => {
                let after = &rest[e + 1..];
                let end = after
                    .find('}')
                    .ok_or_else(|| invalid("http body: unclosed {env.*} placeholder"))?;
                if !matches!(
                    &after[..end],
                    "env.url" | "env.host" | "env.database" | "env.login"
                ) {
                    return Err(invalid(format!(
                        "http body: unknown placeholder {{{}}}",
                        &after[..end]
                    )));
                }
                rest = &after[end + 1..];
            }
            (None, None) => break,
        }
    }
    Ok(())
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

/// Apply a captured credential to `env` in place. Never leaks the value in errors.
pub(crate) fn apply_credential_value(
    env: &mut Environment,
    apply: &CredentialApply,
    value: &Zeroizing<String>,
) -> Result<()> {
    match apply {
        CredentialApply::Secret => {
            env.secret = crate::security::Secret::new(value.as_str())?;
            Ok(())
        }
        CredentialApply::Header { name, template } => {
            let rendered = Zeroizing::new(template.replace("{{value}}", value.as_str()));
            HeaderValue::from_str(rendered.as_str()).map_err(|_| {
                OdxError::validation(
                    "validation.headers.value_invalid",
                    "invalid HTTP header value",
                )
            })?;
            let mut headers = env.headers.clone();
            if let Some(existing) = headers
                .iter_mut()
                .find(|h| h.name.eq_ignore_ascii_case(name))
            {
                existing.value = rendered.as_str().to_owned();
                existing.enabled = true;
            } else {
                headers.push(crate::headers::HeaderEntry {
                    name: name.clone(),
                    value: rendered.as_str().to_owned(),
                    enabled: true,
                });
            }
            crate::headers::validate(&headers)?;
            env.headers = headers;
            Ok(())
        }
    }
}

/// Build the default HTTPS client for credential `http` steps: no redirects, public DNS when direct.
fn credential_http_client(proxy: Option<&ProxySettings>) -> Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("Odx/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10));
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
    /// Base directory holding per-plugin/per-flow persistent browser profiles beside the vault.
    pub(crate) fn credential_profiles_dir(&self) -> std::path::PathBuf {
        self.outputs_dir()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("credential-profiles")
    }

    /// Safe path for one plugin's persistent browser profile directory (validated against traversal).
    pub fn credential_profile_dir(
        &self,
        plugin_id: &str,
        flow_id: &str,
    ) -> Result<std::path::PathBuf> {
        let plugin_id = plugin_id.trim();
        let flow_id = flow_id.trim();
        if !valid_id(plugin_id) || !valid_id(flow_id) {
            return Err(invalid("invalid plugin or flow id for browser profile"));
        }
        Ok(self.credential_profiles_dir().join(plugin_id).join(flow_id))
    }

    /// Delete the stored browser profile for a plugin (one flow, or every flow of that plugin).
    /// Returns `true` when an existing directory was removed.
    pub fn clear_credential_profile(&self, plugin_id: &str, flow_id: Option<&str>) -> Result<bool> {
        let plugin_id = plugin_id.trim();
        if !valid_id(plugin_id) {
            return Err(invalid("invalid plugin id"));
        }
        let target = match flow_id {
            Some(flow) => self.credential_profile_dir(plugin_id, flow)?,
            None => self.credential_profiles_dir().join(plugin_id),
        };
        if !target.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&target)?;
        Ok(true)
    }

    /// Delete every persistent browser profile directory (used on vault reset).
    pub(crate) fn clear_all_credential_profiles(&self) {
        let dir = self.credential_profiles_dir();
        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Validate that `provider` references an active plugin with the `credentials` permission,
    /// an existing flow, and (when `environment_id` is known) access to that environment.
    pub(crate) fn validate_credential_provider_in(
        vault: &Vault,
        provider: &CredentialProvider,
        environment_id: Option<&str>,
    ) -> Result<(Plugin, CredentialFlow)> {
        let plugin: Plugin = get(vault, PLUGIN, provider.plugin_id.trim())?.ok_or_else(|| {
            OdxError::validation(
                "validation.environment.credential_provider_invalid",
                "credential provider plugin not found",
            )
        })?;
        if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::Credentials) {
            return Err(OdxError::validation(
                "validation.environment.credential_provider_invalid",
                "credential provider plugin is disabled or lacks the credentials permission",
            ));
        }
        if let Some(env_id) = environment_id
            && !plugin.environments.is_empty()
            && !plugin.environments.iter().any(|id| id == env_id)
        {
            return Err(OdxError::validation(
                "validation.environment.credential_provider_invalid",
                "credential provider plugin is not allowed on this environment",
            ));
        }
        let flow = plugin
            .credential_flows
            .iter()
            .find(|f| f.id == provider.flow_id.trim())
            .cloned()
            .ok_or_else(|| {
                OdxError::validation(
                    "validation.environment.credential_provider_invalid",
                    "credential flow not found on the plugin",
                )
            })?;
        Ok((plugin, flow))
    }

    /// Execute the credential flow linked to `environment_id` and apply the captured value directly
    /// to the environment in the vault. Never returns or logs the captured value.
    pub async fn run_credential_flow(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
    ) -> Result<CredentialFlowOutcome> {
        self.run_credential_flow_internal(environment_id, driver, None)
            .await
    }

    /// Test helper: run a credential flow with a custom `reqwest::Client` (e.g. local TLS CA + DNS override)
    /// while still enforcing every URL, host, redirect, secret, vault and audit invariant.
    #[doc(hidden)]
    pub async fn run_credential_flow_with_client(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        http_client: reqwest::Client,
    ) -> Result<CredentialFlowOutcome> {
        self.run_credential_flow_internal(environment_id, driver, Some(http_client))
            .await
    }

    /// Run credential flows sequentially for multiple environments, skipping failures without stopping
    /// the rest, honouring `cancel` mid-run, and writing a single Activity record for the whole batch.
    pub async fn run_credential_batch(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        self.run_credential_batch_internal(environment_ids, driver, None, cancel, on_progress)
            .await
    }

    /// Test helper: batch sign-in with a custom `reqwest::Client`.
    #[doc(hidden)]
    pub async fn run_credential_batch_with_client(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        http_client: reqwest::Client,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        self.run_credential_batch_internal(
            environment_ids,
            driver,
            Some(http_client),
            cancel,
            on_progress,
        )
        .await
    }

    async fn run_credential_batch_internal(
        &self,
        environment_ids: &[String],
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: tokio::sync::watch::Receiver<bool>,
        on_progress: impl Fn(BatchSignInProgress) + Send + Sync,
    ) -> Result<BatchSignInReport> {
        // Deduplicate requested IDs preserving user order.
        let mut unique_ids = Vec::with_capacity(environment_ids.len());
        let mut seen = std::collections::HashSet::new();
        for id in environment_ids {
            let trimmed = id.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                unique_ids.push(trimmed.to_owned());
            }
        }
        if unique_ids.is_empty() {
            return Err(OdxError::validation(
                "validation.environment.batch_sign_in_empty",
                "no environments selected for batch sign-in",
            ));
        }

        // Resolve initial names and verify the vault is unlocked.
        let (targets, session): (Vec<(String, String, bool)>, u64) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let list = unique_ids
                .iter()
                .map(|id| match v.data().environment(id) {
                    Ok(env) => (
                        env.id.clone(),
                        env.name.clone(),
                        env.credential_provider.is_some(),
                    ),
                    Err(_) => (id.clone(), id.clone(), false),
                })
                .collect();
            (list, s.session)
        };

        let total = targets.len() as u32;
        let operation = "credentials:batch";
        let mut audit = self
            .log_as(
                None,
                "",
                operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "total": total,
                    "environments": targets
                        .iter()
                        .map(|(id, name, _)| serde_json::json!({ "id": id, "name": name }))
                        .collect::<Vec<_>>(),
                })),
            )
            .await?;

        let mut items = Vec::with_capacity(targets.len());
        let mut succeeded: u32 = 0;
        let mut failed: u32 = 0;
        let mut skipped: u32 = 0;
        let mut cancelled = false;

        for (index, (env_id, env_name, has_provider)) in targets.into_iter().enumerate() {
            let vault_locked = {
                let s = self.inner.lock().await;
                s.session != session || s.vault.is_none()
            };
            if cancelled || *cancel.borrow() || vault_locked {
                cancelled = true;
                items.push(BatchSignInItem {
                    environment_id: env_id,
                    environment_name: env_name,
                    status: BatchSignInStatus::Cancelled,
                    error_code: None,
                    expires_at: None,
                });
                continue;
            }

            on_progress(BatchSignInProgress {
                index: index as u32,
                total,
                environment_id: env_id.clone(),
                environment_name: env_name.clone(),
            });

            if !has_provider {
                skipped += 1;
                items.push(BatchSignInItem {
                    environment_id: env_id,
                    environment_name: env_name,
                    status: BatchSignInStatus::Skipped,
                    error_code: Some("validation.environment.credential_provider_missing".into()),
                    expires_at: None,
                });
                continue;
            }

            match self
                .run_credential_flow_raw(
                    &env_id,
                    driver,
                    custom_client.clone(),
                    Some(cancel.clone()),
                )
                .await
            {
                Ok(outcome) => {
                    succeeded += 1;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Succeeded,
                        error_code: None,
                        expires_at: outcome.expires_at,
                    });
                }
                Err(OdxError::Locked) => {
                    cancelled = true;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Cancelled,
                        error_code: Some(OdxError::Locked.code().to_owned()),
                        expires_at: None,
                    });
                }
                Err(err) if *cancel.borrow() => {
                    cancelled = true;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Cancelled,
                        error_code: Some(err.code().to_owned()),
                        expires_at: None,
                    });
                }
                Err(err) => {
                    failed += 1;
                    items.push(BatchSignInItem {
                        environment_id: env_id,
                        environment_name: env_name,
                        status: BatchSignInStatus::Failed,
                        error_code: Some(err.code().to_owned()),
                        expires_at: None,
                    });
                }
            }
        }

        let report = BatchSignInReport {
            items,
            succeeded,
            failed,
            skipped,
            cancelled,
        };

        let audit_outcome = if cancelled {
            AuditOutcome::Cancelled
        } else if failed > 0 {
            AuditOutcome::Failed
        } else {
            AuditOutcome::Succeeded
        };
        audit.finish(
            &Environment::default(),
            Ok(&serde_json::json!({
                "succeeded": report.succeeded,
                "failed": report.failed,
                "skipped": report.skipped,
                "cancelled": report.cancelled,
                "items": report.items,
            })),
        );
        let _ = self
            .log_outcome_as(audit, None, "", operation, audit_outcome)
            .await;

        Ok(report)
    }

    async fn run_credential_flow_internal(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
    ) -> Result<CredentialFlowOutcome> {
        let (env, plugin, flow) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let env = v.data().environment(environment_id)?.clone();
            let provider = env.credential_provider.as_ref().ok_or_else(|| {
                OdxError::validation(
                    "validation.environment.credential_provider_missing",
                    "environment does not use a plugin credential flow",
                )
            })?;
            let (plugin, flow) = Self::validate_credential_provider_in(v, provider, Some(&env.id))?;
            (env, plugin, flow)
        };

        let operation = format!("credentials:{}", flow.id);
        let apply_label = match &flow.apply {
            CredentialApply::Secret => "secret".to_owned(),
            CredentialApply::Header { name, .. } => format!("header:{name}"),
        };
        let mut audit = self
            .log_as(
                None,
                &env.id,
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": plugin.name,
                    "flow": flow.id,
                    "label": flow.label,
                    "apply": apply_label,
                })),
            )
            .await?;

        let outcome = self
            .run_credential_flow_raw(environment_id, driver, custom_client, None)
            .await;

        let audit_outcome = match &outcome {
            Ok(done) => {
                audit.finish(
                    &env,
                    Ok(&serde_json::json!({
                        "applied": apply_label,
                        "expires_at": done.expires_at,
                    })),
                );
                AuditOutcome::Succeeded
            }
            Err(err) => {
                audit.finish_odx_error(&env, err);
                if err.code() == "app.credential_flow_cancelled" {
                    AuditOutcome::Cancelled
                } else {
                    AuditOutcome::Failed
                }
            }
        };
        let _ = self
            .log_outcome_as(audit, None, &env.id, &operation, audit_outcome)
            .await;
        outcome
    }

    async fn run_credential_flow_raw(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<CredentialFlowOutcome> {
        let (env, plugin, flow, secrets, proxy, session, session_watch) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let env = v.data().environment(environment_id)?.clone();
            let provider = env.credential_provider.as_ref().ok_or_else(|| {
                OdxError::validation(
                    "validation.environment.credential_provider_missing",
                    "environment does not use a plugin credential flow",
                )
            })?;
            let (plugin, flow) = Self::validate_credential_provider_in(v, provider, Some(&env.id))?;
            let secrets: BTreeMap<String, String> =
                get(v, SECRETS, &secrets_id(&plugin.id))?.unwrap_or_default();
            let proxy = match v.data().effective_proxy(&env) {
                crate::proxy::EnvironmentProxy::Custom(p) => Some(p),
                _ => None,
            };
            (
                env,
                plugin,
                flow,
                secrets,
                proxy,
                s.session,
                self.session_watch.subscribe(),
            )
        };

        let timeout = Duration::from_secs(u64::from(
            flow.timeout_secs
                .unwrap_or(DEFAULT_CREDENTIAL_FLOW_TIMEOUT_SECS),
        ));
        let deadline = tokio::time::Instant::now() + timeout;

        let exec = self.execute_credential_steps(
            &env,
            &plugin,
            &flow,
            &secrets,
            proxy.as_ref(),
            session,
            session_watch,
            cancel,
            deadline,
            driver,
            custom_client,
        );
        let step_result = match tokio::time::timeout_at(deadline, exec).await {
            Ok(res) => res,
            Err(_) => Err(OdxError::validation(
                "upstream.credential_flow_timeout",
                "credential sign-in timed out",
            )),
        };

        match step_result {
            Ok((captured, captured_expires_in)) => {
                let effective_expires_in =
                    captured_expires_in.or_else(|| flow.expires_in.map(u64::from));
                self.commit_credential_flow(
                    &env.id,
                    session,
                    &flow.apply,
                    &captured,
                    effective_expires_in,
                )
                .await
            }
            Err(err) => Err(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_credential_steps(
        &self,
        env: &Environment,
        plugin: &Plugin,
        flow: &CredentialFlow,
        secrets: &BTreeMap<String, String>,
        proxy: Option<&ProxySettings>,
        session: u64,
        session_watch: tokio::sync::watch::Receiver<u64>,
        cancel: Option<tokio::sync::watch::Receiver<bool>>,
        deadline: tokio::time::Instant,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
    ) -> Result<(Zeroizing<String>, Option<u64>)> {
        let mut captures: BTreeMap<String, Zeroizing<String>> = BTreeMap::new();
        let mut last_capture: Option<Zeroizing<String>> = None;
        let mut expires_in: Option<u64> = None;
        let mut http_client: Option<reqwest::Client> = custom_client;

        for step in &flow.steps {
            if cancel.as_ref().is_some_and(|c| *c.borrow()) {
                return Err(OdxError::validation(
                    "app.credential_flow_cancelled",
                    "sign-in was cancelled",
                ));
            }
            // Abort immediately if the vault locked between steps.
            {
                let s = self.inner.lock().await;
                if s.session != session || s.vault.is_none() {
                    return Err(OdxError::Locked);
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(OdxError::validation(
                    "upstream.credential_flow_timeout",
                    "credential sign-in timed out",
                ));
            }
            let (value, step_expires_in, save_as) = match step {
                CredentialStep::Browser {
                    url,
                    match_url,
                    capture,
                    finish_url,
                    cancel_navigation,
                    save_as,
                    expires_in_param,
                } => {
                    let driver = driver.ok_or_else(|| {
                        OdxError::validation(
                            "system.credential_browser_unavailable",
                            "browser sign-in requires the Odx desktop window",
                        )
                    })?;
                    let rendered_url =
                        render_template(url, env, secrets, &captures, last_capture.as_ref(), true)?;
                    let parsed = url::Url::parse(rendered_url.as_str())
                        .map_err(|_| invalid("browser step rendered an invalid URL"))?;
                    if !browser_start_url_allowed(&parsed) {
                        return Err(invalid(
                            "browser step URL must use https:// (or http:// on localhost/127.0.0.1)",
                        ));
                    }
                    let rendered_match = render_template(
                        match_url,
                        env,
                        secrets,
                        &captures,
                        last_capture.as_ref(),
                        false,
                    )?;
                    let rendered_finish = finish_url
                        .as_deref()
                        .map(|f| {
                            render_template(
                                f,
                                env,
                                secrets,
                                &captures,
                                last_capture.as_ref(),
                                false,
                            )
                        })
                        .transpose()?;
                    let profile_dir = match flow.browser_profile {
                        BrowserProfile::Ephemeral => None,
                        BrowserProfile::Persistent => {
                            Some(self.credential_profile_dir(&plugin.id, &flow.id)?)
                        }
                    };
                    let outcome = driver
                        .run_browser_step(BrowserStepRequest {
                            title: format!("{} · {}", flow.label, env.name),
                            url: rendered_url,
                            match_url: rendered_match.as_str().to_owned(),
                            finish_url: rendered_finish.map(|s| s.as_str().to_owned()),
                            capture: capture.clone(),
                            cancel_navigation: *cancel_navigation,
                            expires_in_param: expires_in_param.clone(),
                            env_url: env.url.clone(),
                            allowed_hosts: plugin.hosts.clone(),
                            browser_profile: flow.browser_profile,
                            profile_dir,
                            timeout: remaining,
                            session,
                            session_watch: session_watch.clone(),
                            cancel: cancel.clone(),
                        })
                        .await?;
                    let value = check_captured_value(outcome.value.as_str().to_owned())?;
                    (value, outcome.expires_in, save_as.as_deref())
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
                    let rendered_url =
                        render_template(url, env, secrets, &captures, last_capture.as_ref(), true)?;
                    let parsed = reqwest::Url::parse(rendered_url.as_str())
                        .map_err(|_| invalid("http step url must be an absolute https:// URL"))?;
                    if parsed.scheme() != "https"
                        || !parsed.username().is_empty()
                        || parsed.password().is_some()
                    {
                        return Err(invalid(
                            "http step url must be https:// without embedded credentials",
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
                        .map_err(|_| invalid("http step method is not valid"))?;
                    let mut req_headers = HeaderMap::new();
                    for (name, tmpl) in headers {
                        let header_name = HeaderName::from_bytes(name.as_bytes())
                            .map_err(|_| invalid(format!("header {name} is not valid")))?;
                        let rendered_val = render_template(
                            tmpl,
                            env,
                            secrets,
                            &captures,
                            last_capture.as_ref(),
                            true,
                        )?;
                        let mut header_val = HeaderValue::from_str(rendered_val.as_str())
                            .map_err(|_| invalid(format!("header {name} value is not valid")))?;
                        header_val.set_sensitive(true);
                        req_headers.insert(header_name, header_val);
                    }
                    let req_body = body
                        .as_deref()
                        .map(|b| {
                            render_template(b, env, secrets, &captures, last_capture.as_ref(), true)
                        })
                        .transpose()?;
                    if http_client.is_none() {
                        http_client = Some(credential_http_client(proxy)?);
                    }
                    let client = http_client.as_ref().expect("initialized");
                    let mut req = client
                        .request(req_method, parsed)
                        .headers(req_headers)
                        .timeout(remaining);
                    if let Some(body) = req_body {
                        req = req.body(bytes::Bytes::from_owner(crate::security::WipeBody(
                            Zeroizing::new(body.as_str().as_bytes().to_vec()),
                        )));
                    }
                    let send_fut = async {
                        let mut response = req
                            .send()
                            .await
                            .map_err(|e| OdxError::Upstream(e.without_url().to_string()))?;
                        let status = response.status().as_u16();
                        if !(200..300).contains(&status) {
                            return Err(OdxError::HttpStatus {
                                status,
                                detail: None,
                            });
                        }
                        let resp_headers = response.headers().clone();
                        let mut resp_bytes = Zeroizing::new(Vec::new());
                        while let Some(chunk) = response
                            .chunk()
                            .await
                            .map_err(|e| OdxError::Upstream(e.without_url().to_string()))?
                        {
                            if resp_bytes.len() + chunk.len() > MAX_CREDENTIAL_HTTP_RESPONSE {
                                return Err(OdxError::ResponseTooLarge { limit_mib: 1 });
                            }
                            resp_bytes.extend_from_slice(&chunk);
                        }
                        Ok((resp_headers, resp_bytes))
                    };
                    let mut cancel_watch = cancel.clone();
                    let wait_cancel = async {
                        match cancel_watch.as_mut() {
                            Some(rx) => loop {
                                if *rx.borrow() {
                                    return;
                                }
                                if rx.changed().await.is_err() {
                                    std::future::pending::<()>().await;
                                }
                            },
                            None => std::future::pending::<()>().await,
                        }
                    };
                    let (resp_headers, resp_bytes) = tokio::select! {
                        res = send_fut => res?,
                        _ = wait_cancel => {
                            return Err(OdxError::validation(
                                "app.credential_flow_cancelled",
                                "sign-in was cancelled",
                            ));
                        }
                    };
                    let captured = match capture {
                        HttpCapture::Json { pointer } => capture_from_json(&resp_bytes, pointer)?,
                        HttpCapture::Header { name } => capture_from_header(&resp_headers, name)?,
                    };
                    let step_exp = expires_in_pointer
                        .as_deref()
                        .and_then(|p| extract_expires_in_from_json(&resp_bytes, p));
                    (captured, step_exp, save_as.as_deref())
                }
            };
            if let Some(secs) = step_expires_in {
                expires_in = Some(secs);
            }
            if let Some(name) = save_as {
                captures.insert(name.to_owned(), value.clone());
            }
            last_capture = Some(value);
        }

        let final_value = last_capture.ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                "credential flow produced no value",
            )
        })?;
        Ok((final_value, expires_in))
    }

    /// Persist the captured credential without bumping `env.revision` (so pending approvals stay valid).
    /// Increments `env.credential_revision` and invalidates the cached Odoo uid.
    async fn commit_credential_flow(
        &self,
        environment_id: &str,
        session: u64,
        apply: &CredentialApply,
        value: &Zeroizing<String>,
        expires_in_secs: Option<u64>,
    ) -> Result<CredentialFlowOutcome> {
        let outcome = {
            let mut s = self.inner.lock().await;
            if s.session != session {
                return Err(OdxError::Locked);
            }
            let v = s.vault_mut()?;
            let now = v.now();
            let expires_at = expires_in_secs
                .and_then(|secs| now.checked_add_signed(chrono::Duration::seconds(secs as i64)));
            let mut view = None;
            v.update(|data| {
                let env = data.environment_mut(environment_id)?;
                apply_credential_value(env, apply, value)?;
                env.credential_revision = env.credential_revision.wrapping_add(1);
                env.needs_sign_in = false;
                env.credential_expires_at = expires_at;
                view = Some(EnvironmentView::new(env, now));
                Ok(())
            })?;
            CredentialFlowOutcome {
                environment: view.ok_or(OdxError::EnvironmentNotFound)?,
                expires_at,
            }
        };
        // Invalidate cached Odoo uid for this environment without revoking pending approvals.
        self.odoo.invalidate_auth(environment_id).await;
        let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
        Ok(outcome)
    }

    /// Mark a credential-provider-linked environment as needing sign-in when Odoo rejects its
    /// credential. Never revokes pending approvals or opens browser windows automatically.
    pub(crate) async fn handle_auth_rejection(&self, env_id: &str, error: OdxError) -> OdxError {
        let rejected = matches!(
            &error,
            OdxError::AuthenticationRejected | OdxError::HttpStatus { status: 401, .. }
        ) || matches!(&error, OdxError::Remote(msg) if is_access_denied_message(msg));
        if !rejected {
            return error;
        }
        self.odoo.invalidate_auth(env_id).await;
        let linked = {
            let mut s = self.inner.lock().await;
            let Ok(v) = s.vault_mut() else {
                return error;
            };
            let is_linked = v
                .data()
                .environment(env_id)
                .ok()
                .is_some_and(|e| e.credential_provider.is_some());
            if is_linked {
                let already = v
                    .data()
                    .environment(env_id)
                    .ok()
                    .is_some_and(|e| e.needs_sign_in);
                if !already {
                    let _ = v.update(|data| {
                        if let Ok(env) = data.environment_mut(env_id) {
                            env.needs_sign_in = true;
                        }
                        Ok(())
                    });
                }
            }
            is_linked
        };
        if linked {
            let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
            OdxError::SignInRequired
        } else {
            error
        }
    }
}

pub(crate) fn is_access_denied_message(message: &str) -> bool {
    let head = message.split(':').next().unwrap_or("").trim();
    head == "AccessDenied" || head.ends_with(".AccessDenied")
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
    fn url_glob_matching_and_capture_host_enforcement() {
        assert!(url_matches_pattern(
            "https://odoo.example.test/auth/cb?token=abc",
            "https://odoo.example.test/auth/cb*"
        ));
        assert!(url_matches_pattern(
            "https://sub.login.example.test/a/b/done",
            "https://*.login.example.test/*/done"
        ));
        assert!(!url_matches_pattern(
            "https://evil.example.test/auth/cb",
            "https://odoo.example.test/auth/cb*"
        ));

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

    #[test]
    fn renders_templates_with_env_secrets_and_captures() {
        let env = Environment {
            url: "https://odoo.example.test:8443".into(),
            database: "prod_db".into(),
            login: "alice@example.test".into(),
            ..Default::default()
        };
        let secrets = BTreeMap::from([("CLIENT_SECRET".into(), "sec_val".into())]);
        let captures = BTreeMap::from([("code".into(), Zeroizing::new("code_1".into()))]);
        let last = Zeroizing::new("last_2".into());
        let rendered = render_template(
            "{env.url}/cb?h={env.host}&db={env.database}&u={env.login}&c={{capture:code}}&l={{capture}}&s={{secret:CLIENT_SECRET}}",
            &env,
            &secrets,
            &captures,
            Some(&last),
            true,
        )
        .unwrap();
        assert_eq!(
            rendered.as_str(),
            "https://odoo.example.test:8443/cb?h=odoo.example.test:8443&db=prod_db&u=alice@example.test&c=code_1&l=last_2&s=sec_val"
        );
    }
}
