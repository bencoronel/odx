//! Environment sources declared by plugins with the `environment_sources` permission.
//!
//! A plugin can declare HTTP sources (fetching a JSON list from one of its declared `hosts` with
//! `{{secret:NAME}}` support, no redirects, and declarative field mapping) or `bridge` sources
//! whose drafts come from the plugin's sandboxed page. Odx never creates or modifies environments
//! automatically: it computes a diff (added / changed / unchanged / removed) and only applies what
//! the user explicitly selects. Sources can never supply secrets or sensitive headers, and newly
//! imported environments always start in `read_only` mode.
use super::*;
use crate::config::Environment;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::{collections::HashSet, time::Duration};
use zeroize::Zeroizing;

mod manifest;
mod mapping;
mod sync;

pub use manifest::*;
use mapping::*;
use sync::*;

pub const MAX_PLUGIN_ENV_SOURCES: usize = 10;
pub const MAX_SOURCE_ENVIRONMENTS: usize = 500;
pub const MAX_SOURCE_HEADERS: usize = 20;
const MAX_SOURCE_URL: usize = 2048;
const MAX_SOURCE_BODY: usize = 64 * 1024;
const MAX_SOURCE_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_EXTERNAL_KEY: usize = 120;
const MAX_ENV_NAME: usize = 200;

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
/// An absent optional field is not managed by the source: it is never compared nor overwritten.
/// A present but empty one is managed and clears the value.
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
    #[cfg_attr(test, ts(type = "\"dev\" | \"test\" | \"pre\" | \"pro\" | \"\""))]
    #[cfg_attr(test, ts(optional))]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub headers: Option<Vec<SourceHeader>>,
    /// Credential flow id belonging to the same plugin; empty unlinks this plugin's flow only.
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
    /// The URL, database or login changes: applying clears the key, sensitive headers, rules and write mode.
    pub retarget: bool,
    /// Display text before and after, keyed by the names in `changes`; never holds a secret.
    pub before: BTreeMap<String, String>,
    pub after: BTreeMap<String, String>,
}

/// A row of the source that cannot be imported; it never hides the valid ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SourceDiffSkipped {
    /// Empty when the row has none.
    pub external_key: String,
    pub reason: String,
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
    pub skipped: Vec<SourceDiffSkipped>,
    /// External keys whose name another environment keeps, so importing them fails until one is renamed.
    pub name_conflicts: Vec<String>,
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

fn find_source<'a>(plugin: &'a Plugin, id: &str) -> Result<&'a PluginEnvironmentSource> {
    plugin
        .environment_sources
        .iter()
        .find(|s| s.id == id.trim())
        .ok_or_else(|| invalid(format!("environment source {id} not found")))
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
        let source = find_source(&plugin, source_id)?;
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

        let (host, port) = source_authority(url, &plugin.hosts)?;
        let rendered_url = Zeroizing::new(fetch::with_secrets(url, &secrets)?);
        // The template cannot hold a secret before its path, so this only fails on a corrupt value.
        let parsed = reqwest::Url::parse(rendered_url.as_str())
            .ok()
            .filter(|u| {
                u.host_str() == Some(host.as_str()) && u.port_or_known_default() == Some(port)
            })
            .ok_or_else(|| invalid("environment source url is not valid with its secrets"))?;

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
            None => fetch::http_client(
                proxy.as_ref(),
                Duration::from_secs(10),
                Some(Duration::from_secs(30)),
            )?,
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

        let rows = match fetched {
            Ok(rows) => {
                audit.finish(
                    &Environment::default(),
                    Ok(&serde_json::json!({ "count": rows.drafts.len(), "skipped": rows.skipped.len() })),
                );
                let _ = self
                    .log_outcome_as(audit, None, "", &operation, AuditOutcome::Succeeded)
                    .await;
                rows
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
        let installed = plugins_in(v)?;
        Ok(SourceSync {
            plugin: &plugin,
            source,
            installed: &installed,
        }
        .diff(&v.data().environments, rows))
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
        let source = find_source(&plugin, source_id)?;
        if !matches!(source.source, EnvironmentSourceKind::Bridge) {
            return Err(invalid(format!(
                "environment source {source_id} is not a bridge source"
            )));
        }
        let rows = parse_bridge_source_drafts(&raw_drafts, &plugin)?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let installed = plugins_in(v)?;
        Ok(SourceSync {
            plugin: &plugin,
            source,
            installed: &installed,
        }
        .diff(&v.data().environments, rows))
    }
}
