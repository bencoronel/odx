//! Declarative credential flows for plugins: Odx executes the browser/HTTP steps and stores
//! the captured credential directly in the encrypted vault without exposing it to plugin pages.
use super::*;
use crate::{
    config::{CredentialProvider, Environment},
    environments::EnvironmentView,
};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use zeroize::Zeroizing;

mod batch;
mod capture;
mod run;
mod template;
mod validate;

pub use capture::*;
pub(super) use template::env_host_authority;
pub use template::url_matches_pattern;
pub(super) use validate::clean_credential_flows;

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
pub(crate) const MAX_CREDENTIAL_EXPIRES_IN_SECS: u32 = 365 * 24 * 3600;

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
    /// `http://` or `socks5://` proxy of the environment; `None` connects directly.
    pub proxy: Option<String>,
}

/// Value returned by the desktop browser driver (kept in zeroizing memory).
pub struct BrowserStepOutcome {
    pub value: Zeroizing<String>,
    pub expires_in: Option<u64>,
}

/// Host capability that opens an isolated browser window for `CredentialStep::Browser`. The core drops the
/// returned future when the user cancels, the vault locks or time runs out: dropping it must close the window.
pub trait BrowserFlowDriver: Send + Sync {
    fn run_browser_step(
        &self,
        request: BrowserStepRequest,
    ) -> Pin<Box<dyn Future<Output = Result<BrowserStepOutcome>> + Send + '_>>;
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

impl Core {
    /// Base directory holding per-plugin/per-flow persistent browser profiles beside the vault.
    pub(crate) fn credential_profiles_dir(&self) -> std::path::PathBuf {
        self.outputs_dir()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("credential-profiles")
    }

    /// Existing profile directories of one flow: `<flow>` or `<flow>.<suffix>`.
    fn credential_profiles_of(&self, plugin_id: &str, flow_id: &str) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(self.credential_profiles_dir().join(plugin_id))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    // Flow ids have no dots.
                    name.split('.').next() == Some(flow_id)
                })
            })
            .map(|entry| entry.path())
            .collect()
    }

    /// WebKit keeps a profile's session in memory until Odx quits, by directory: once one was cleared,
    /// new profiles get another name so they never meet an old session.
    fn retire_credential_profile_names(&self) {
        *self
            .profile_suffix
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            format!(".{}", uuid::Uuid::new_v4().simple());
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
        if let Some(existing) = self
            .credential_profiles_of(plugin_id, flow_id)
            .into_iter()
            .next()
        {
            return Ok(existing);
        }
        let suffix = self
            .profile_suffix
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(self
            .credential_profiles_dir()
            .join(plugin_id)
            .join(format!("{flow_id}{suffix}")))
    }

    /// Delete the stored browser profile for a plugin (one flow, or every flow of that plugin).
    /// Returns `true` when an existing directory was removed.
    pub fn clear_credential_profile(&self, plugin_id: &str, flow_id: Option<&str>) -> Result<bool> {
        let plugin_id = plugin_id.trim();
        if !valid_id(plugin_id) {
            return Err(invalid("invalid plugin id"));
        }
        let targets = match flow_id.map(str::trim) {
            Some(flow) if !valid_id(flow) => {
                return Err(invalid("invalid plugin or flow id for browser profile"));
            }
            Some(flow) => self.credential_profiles_of(plugin_id, flow),
            None => vec![self.credential_profiles_dir().join(plugin_id)],
        };
        let mut removed = false;
        for target in targets.iter().filter(|target| target.exists()) {
            self.retire_credential_profile_names();
            std::fs::remove_dir_all(target)?;
            removed = true;
        }
        Ok(removed)
    }

    /// Delete every persistent browser profile directory (used on vault reset).
    pub(crate) fn clear_all_credential_profiles(&self) {
        let dir = self.credential_profiles_dir();
        if dir.exists() {
            self.retire_credential_profile_names();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Validate that `provider` references an active plugin with the `credentials` permission,
    /// an existing flow, and access to that environment. `None` is an environment being created: only a
    /// plugin for every environment covers it.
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
        if !environment_id.map_or(plugin.environments.is_empty(), |id| plugin.covers(id)) {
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

    /// Delete the stored browser profiles of flows `current` no longer keeps one for.
    pub(super) fn clear_dropped_credential_profiles(&self, previous: &Plugin, current: &Plugin) {
        let persistent = |plugin: &Plugin, id: &str| {
            plugin
                .credential_flows
                .iter()
                .any(|f| f.id == id && f.browser_profile == BrowserProfile::Persistent)
        };
        for flow in &previous.credential_flows {
            if persistent(previous, &flow.id) && !persistent(current, &flow.id) {
                let _ = self.clear_credential_profile(&previous.id, Some(&flow.id));
            }
        }
    }

    /// Mark an environment linked to a credential flow as needing sign-in when Odoo rejects the credential
    /// `used` holds, unless a newer one was stored meanwhile. Never revokes pending approvals or opens
    /// browser windows automatically.
    pub(crate) async fn handle_auth_rejection(
        &self,
        used: &Environment,
        error: OdxError,
    ) -> OdxError {
        let rejected = matches!(
            &error,
            OdxError::AuthenticationRejected | OdxError::HttpStatus { status: 401, .. }
        ) || matches!(&error, OdxError::Remote(msg) if is_access_denied_message(msg));
        if !rejected {
            return error;
        }
        let linked = {
            let mut s = self.inner.lock().await;
            let Ok(v) = s.vault_mut() else {
                return error;
            };
            match v.data().environment(&used.id) {
                Ok(stored) if !stored.same_credential(used) => return error,
                Ok(stored) if stored.credential_provider.is_some() => {
                    if !stored.needs_sign_in {
                        let _ = v.update(|data| {
                            data.environment_mut(&used.id)?.needs_sign_in = true;
                            Ok(())
                        });
                    }
                    true
                }
                _ => false,
            }
        };
        self.odoo.invalidate_auth(&used.id).await;
        if linked {
            let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
            OdxError::SignInRequired
        } else {
            error
        }
    }
}

impl Environment {
    /// Whether both hold the same stored credential for the same connection.
    pub(crate) fn same_credential(&self, other: &Self) -> bool {
        (self.revision, self.credential_revision) == (other.revision, other.credential_revision)
    }
}

pub(crate) fn is_access_denied_message(message: &str) -> bool {
    let head = message.split(':').next().unwrap_or("").trim();
    head == "AccessDenied" || head.ends_with(".AccessDenied")
}
