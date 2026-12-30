//! Per-environment health checks declared by plugins.
//!
//! Declarative checks (`search_count` or `read_group`) run through the exact same policed and
//! redacted read pipeline as any other Odoo read, cached with a minimum interval. Bridge checks
//! let a plugin's sandboxed page report `{ status, label, detail }` without marking an environment
//! unreachable when a check warns or errors.
use super::bridge::crosses_relations;
use super::*;
use std::time::Instant;

pub const MAX_PLUGIN_HEALTH_CHECKS: usize = 10;
pub const MIN_HEALTH_CHECK_INTERVAL_SECS: u32 = 30;
pub const DEFAULT_HEALTH_CHECK_INTERVAL_SECS: u32 = 300;
pub const MAX_HEALTH_CHECK_INTERVAL_SECS: u32 = 86_400;
const MAX_HEALTH_LABEL_CHARS: usize = 80;
const MAX_HEALTH_DETAIL_CHARS: usize = 300;
const MAX_CACHED_HEALTH_CHECKS: usize = 2_000;

/// Severity level of a plugin health check (distinct from environment connectivity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum HealthCheckStatus {
    Ok,
    Warn,
    Error,
}

/// How a plugin health check is evaluated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum HealthCheckKind {
    /// Declarative `search_count` on one of the plugin's declared `models`.
    SearchCount {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        warn_above: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        error_above: Option<f64>,
    },
    /// Declarative `read_group` on one of the plugin's declared `models`.
    ReadGroup {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        field: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        warn_above: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        error_above: Option<f64>,
    },
    /// Reported by the plugin's sandboxed code via `odx.reportHealthCheck`.
    Bridge,
}

fn empty_array() -> Value {
    Value::Array(Vec::new())
}

/// One per-environment health check declared in a plugin manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginHealthCheck {
    /// Stable identifier (1 to 40 letters, digits, _ or -), unique within the plugin.
    pub id: String,
    pub label: String,
    /// Minimum cache interval in seconds (30 to 86400; default 300).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub interval_secs: Option<u32>,
    #[serde(flatten)]
    pub check: HealthCheckKind,
}

/// Evaluated result of a plugin health check for one environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct HealthCheckResult {
    pub plugin_id: String,
    pub plugin_name: String,
    pub check_id: String,
    pub label: String,
    pub status: HealthCheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub detail: Option<String>,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub(crate) struct CachedHealthCheck {
    pub result: HealthCheckResult,
    pub recorded_at: Instant,
}

pub(crate) type HealthCheckCache =
    std::sync::Mutex<HashMap<(String, String, String), CachedHealthCheck>>;

fn valid_check_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn validate_thresholds(warn_above: Option<f64>, error_above: Option<f64>) -> Result<()> {
    for (name, val) in [("warn_above", warn_above), ("error_above", error_above)] {
        if let Some(v) = val
            && (!v.is_finite() || v < 0.0)
        {
            return Err(invalid(format!(
                "health check {name} must be a non-negative finite number"
            )));
        }
    }
    if let (Some(w), Some(e)) = (warn_above, error_above)
        && w > e
    {
        return Err(invalid("health check warn_above cannot exceed error_above"));
    }
    Ok(())
}

/// Evaluate numeric thresholds: `> error_above` -> Error, `> warn_above` -> Warn, else Ok.
pub fn evaluate_thresholds(
    value: f64,
    warn_above: Option<f64>,
    error_above: Option<f64>,
) -> HealthCheckStatus {
    if error_above.is_some_and(|limit| value > limit) {
        HealthCheckStatus::Error
    } else if warn_above.is_some_and(|limit| value > limit) {
        HealthCheckStatus::Warn
    } else {
        HealthCheckStatus::Ok
    }
}

/// Validate and normalize `health_checks` in a plugin draft.
pub(super) fn clean_health_checks(
    checks: &[PluginHealthCheck],
    permissions: &[PluginPermission],
    models: &[String],
) -> Result<Vec<PluginHealthCheck>> {
    if checks.len() > MAX_PLUGIN_HEALTH_CHECKS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_HEALTH_CHECKS} health checks"
        )));
    }
    let has_read = permissions.contains(&PluginPermission::OdooRead);
    let mut seen_ids = std::collections::HashSet::new();
    checks
        .iter()
        .map(|entry| {
            let id = entry.id.trim();
            if !valid_check_id(id) || !seen_ids.insert(id.to_owned()) {
                return Err(invalid(
                    "health check ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let label = clean_text(&entry.label, "health check label", MAX_HEALTH_LABEL_CHARS, true)?;
            if let Some(secs) = entry.interval_secs
                && !(MIN_HEALTH_CHECK_INTERVAL_SECS..=MAX_HEALTH_CHECK_INTERVAL_SECS)
                    .contains(&secs)
            {
                return Err(invalid(format!(
                    "health check {id}: interval_secs must be between {MIN_HEALTH_CHECK_INTERVAL_SECS} and {MAX_HEALTH_CHECK_INTERVAL_SECS}"
                )));
            }
            let check = match &entry.check {
                HealthCheckKind::SearchCount {
                    model,
                    domain,
                    warn_above,
                    error_above,
                } => {
                    let model = model.trim().to_owned();
                    if !has_read || !models.contains(&model) {
                        return Err(invalid(format!(
                            "health check {id}: search_count requires odoo:read and model {model} in models"
                        )));
                    }
                    let items = domain.as_array().ok_or_else(|| {
                        invalid(format!("health check {id}: domain must be a JSON array"))
                    })?;
                    crate::tools::args::validate_domain(items)
                        .map_err(|msg| invalid(format!("health check {id}: {msg}")))?;
                    if crosses_relations(domain) {
                        return Err(invalid(format!(
                            "health check {id}: domain may not follow relations (field.subfield)"
                        )));
                    }
                    validate_thresholds(*warn_above, *error_above)?;
                    HealthCheckKind::SearchCount {
                        model,
                        domain: domain.clone(),
                        warn_above: *warn_above,
                        error_above: *error_above,
                    }
                }
                HealthCheckKind::ReadGroup {
                    model,
                    domain,
                    field,
                    warn_above,
                    error_above,
                } => {
                    let model = model.trim().to_owned();
                    if !has_read || !models.contains(&model) {
                        return Err(invalid(format!(
                            "health check {id}: read_group requires odoo:read and model {model} in models"
                        )));
                    }
                    let items = domain.as_array().ok_or_else(|| {
                        invalid(format!("health check {id}: domain must be a JSON array"))
                    })?;
                    crate::tools::args::validate_domain(items)
                        .map_err(|msg| invalid(format!("health check {id}: {msg}")))?;
                    if crosses_relations(domain) {
                        return Err(invalid(format!(
                            "health check {id}: domain may not follow relations (field.subfield)"
                        )));
                    }
                    let field = match field.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(f) => {
                            if !crate::tools::args::is_identifier(f, false) {
                                return Err(invalid(format!(
                                    "health check {id}: invalid read_group field {f}"
                                )));
                            }
                            Some(f.to_owned())
                        }
                        None => None,
                    };
                    validate_thresholds(*warn_above, *error_above)?;
                    HealthCheckKind::ReadGroup {
                        model,
                        domain: domain.clone(),
                        field,
                        warn_above: *warn_above,
                        error_above: *error_above,
                    }
                }
                HealthCheckKind::Bridge => HealthCheckKind::Bridge,
            };
            Ok(PluginHealthCheck {
                id: id.to_owned(),
                label,
                interval_secs: entry.interval_secs,
                check,
            })
        })
        .collect()
}

fn extract_read_group_value(data: &Value, field: Option<&str>) -> Option<f64> {
    let rows = data.as_array()?;
    let Some(first) = rows.first() else {
        return Some(0.0);
    };
    let obj = first.as_object()?;
    if let Some(f) = field
        && let Some(v) = obj.get(f).and_then(Value::as_f64)
    {
        return Some(v);
    }
    obj.get("__count")
        .and_then(Value::as_f64)
        .or(Some(rows.len() as f64))
}

impl Core {
    pub(crate) fn clear_all_health_checks(&self) {
        self.health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    pub(crate) fn clear_plugin_health_checks(&self, plugin_id: &str) {
        self.health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(_, pid, _), _| pid != plugin_id);
    }

    pub(crate) fn clear_environment_health_checks(&self, env_id: &str) {
        self.health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(eid, _, _), _| eid != env_id);
    }

    /// Cached plugin health check results for `env_id`, filtered to currently enabled plugins.
    pub(crate) fn cached_plugin_health_checks_in(
        &self,
        vault: &Vault,
        env_id: &str,
    ) -> Vec<HealthCheckResult> {
        let plugins: Vec<Plugin> = list(vault, PLUGIN).unwrap_or_default();
        let cache = self
            .health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = Vec::new();
        for plugin in plugins {
            if !plugin.enabled
                || plugin.health_checks.is_empty()
                || (!plugin.environments.is_empty()
                    && !plugin.environments.iter().any(|id| id == env_id))
            {
                continue;
            }
            for check in &plugin.health_checks {
                let key = (env_id.to_owned(), plugin.id.clone(), check.id.clone());
                if let Some(entry) = cache.get(&key) {
                    out.push(entry.result.clone());
                }
            }
        }
        out
    }

    /// Run (or return cached) plugin health checks for `env_id`.
    /// Declarative checks go through `shell_call_via` (full policy, redaction and Activity).
    pub async fn run_plugin_health_checks(&self, env_id: &str) -> Result<Vec<HealthCheckResult>> {
        let plugins: Vec<Plugin> = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let _ = v.data().environment(env_id)?;
            list(v, PLUGIN)?
        };

        let mut results = Vec::new();
        for plugin in plugins {
            if !plugin.enabled
                || plugin.health_checks.is_empty()
                || (!plugin.environments.is_empty()
                    && !plugin.environments.iter().any(|id| id == env_id))
            {
                continue;
            }
            for check in &plugin.health_checks {
                let interval_secs = check
                    .interval_secs
                    .unwrap_or(DEFAULT_HEALTH_CHECK_INTERVAL_SECS)
                    .max(MIN_HEALTH_CHECK_INTERVAL_SECS);
                let key = (env_id.to_owned(), plugin.id.clone(), check.id.clone());

                // Return cached result while within the minimum cache interval.
                let cached = {
                    let cache = self
                        .health_check_cache
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    cache.get(&key).cloned()
                };
                if let Some(entry) = &cached {
                    let ttl = match check.check {
                        HealthCheckKind::Bridge => u64::from(interval_secs) * 2,
                        _ => u64::from(interval_secs),
                    };
                    if entry.recorded_at.elapsed().as_secs() < ttl {
                        results.push(entry.result.clone());
                        continue;
                    }
                }

                let evaluated = match &check.check {
                    HealthCheckKind::Bridge => continue,
                    HealthCheckKind::SearchCount {
                        model,
                        domain,
                        warn_above,
                        error_above,
                    } => {
                        let call = ShellCall {
                            environment_id: env_id.to_owned(),
                            model: model.clone(),
                            method: "search_count".into(),
                            args: vec![domain.clone()],
                            kwargs: serde_json::Map::new(),
                            context: serde_json::Map::new(),
                            confirmed: false,
                            client_id: None,
                            client_revision: None,
                        };
                        match self.shell_call_via(call, Some(&plugin.name)).await {
                            Ok(res) => {
                                let count = res.data.as_f64().unwrap_or(0.0);
                                let status = evaluate_thresholds(count, *warn_above, *error_above);
                                HealthCheckResult {
                                    plugin_id: plugin.id.clone(),
                                    plugin_name: plugin.name.clone(),
                                    check_id: check.id.clone(),
                                    label: check.label.clone(),
                                    status,
                                    value: Some(count),
                                    detail: Some(format!("{}", count as i64)),
                                    checked_at: Utc::now(),
                                }
                            }
                            Err(err) => HealthCheckResult {
                                plugin_id: plugin.id.clone(),
                                plugin_name: plugin.name.clone(),
                                check_id: check.id.clone(),
                                label: check.label.clone(),
                                status: HealthCheckStatus::Error,
                                value: None,
                                detail: Some(
                                    err.message.chars().take(MAX_HEALTH_DETAIL_CHARS).collect(),
                                ),
                                checked_at: Utc::now(),
                            },
                        }
                    }
                    HealthCheckKind::ReadGroup {
                        model,
                        domain,
                        field,
                        warn_above,
                        error_above,
                    } => {
                        let fields_arg = match field {
                            Some(f) => serde_json::json!([f]),
                            None => serde_json::json!(["__count"]),
                        };
                        let call = ShellCall {
                            environment_id: env_id.to_owned(),
                            model: model.clone(),
                            method: "read_group".into(),
                            args: vec![domain.clone(), fields_arg, serde_json::json!([])],
                            kwargs: serde_json::Map::new(),
                            context: serde_json::Map::new(),
                            confirmed: false,
                            client_id: None,
                            client_revision: None,
                        };
                        match self.shell_call_via(call, Some(&plugin.name)).await {
                            Ok(res) => {
                                let val = extract_read_group_value(&res.data, field.as_deref())
                                    .unwrap_or(0.0);
                                let status = evaluate_thresholds(val, *warn_above, *error_above);
                                HealthCheckResult {
                                    plugin_id: plugin.id.clone(),
                                    plugin_name: plugin.name.clone(),
                                    check_id: check.id.clone(),
                                    label: check.label.clone(),
                                    status,
                                    value: Some(val),
                                    detail: Some(format!("{val}")),
                                    checked_at: Utc::now(),
                                }
                            }
                            Err(err) => HealthCheckResult {
                                plugin_id: plugin.id.clone(),
                                plugin_name: plugin.name.clone(),
                                check_id: check.id.clone(),
                                label: check.label.clone(),
                                status: HealthCheckStatus::Error,
                                value: None,
                                detail: Some(
                                    err.message.chars().take(MAX_HEALTH_DETAIL_CHARS).collect(),
                                ),
                                checked_at: Utc::now(),
                            },
                        }
                    }
                };

                {
                    let mut cache = self
                        .health_check_cache
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !cache.contains_key(&key)
                        && cache.len() >= MAX_CACHED_HEALTH_CHECKS
                        && let Some(oldest) = cache
                            .iter()
                            .min_by_key(|(_, v)| v.recorded_at)
                            .map(|(k, _)| k.clone())
                    {
                        cache.remove(&oldest);
                    }
                    cache.insert(
                        key,
                        CachedHealthCheck {
                            result: evaluated.clone(),
                            recorded_at: Instant::now(),
                        },
                    );
                }
                results.push(evaluated);
            }
        }
        Ok(results)
    }

    /// Record a bridge health check reported by an active plugin page (`odx.reportHealthCheck`).
    pub async fn report_plugin_health_check(
        &self,
        plugin_id: &str,
        environment: &str,
        check_id: &str,
        status: HealthCheckStatus,
        label: Option<String>,
        detail: Option<String>,
    ) -> Result<HealthCheckResult> {
        let (plugin, env_id, check) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let plugin: Plugin = get(v, PLUGIN, plugin_id)?
                .ok_or_else(|| invalid(format!("plugin {plugin_id} not found")))?;
            if !plugin.enabled {
                return Err(invalid("the plugin is turned off"));
            }
            let wanted = environment.trim();
            let env = v
                .data()
                .environments
                .iter()
                .find(|e| e.id == wanted || e.name.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| invalid("environment not found"))?;
            if !plugin.environments.is_empty() && !plugin.environments.contains(&env.id) {
                return Err(invalid("environment is outside the plugin's scope"));
            }
            let check = plugin
                .health_checks
                .iter()
                .find(|c| c.id == check_id.trim())
                .cloned()
                .ok_or_else(|| invalid(format!("health check {check_id} not found on plugin")))?;
            if !matches!(check.check, HealthCheckKind::Bridge) {
                return Err(invalid(
                    "only bridge health checks can be reported by plugin code",
                ));
            }
            (plugin, env.id.clone(), check)
        };

        let label = match label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(l) => clean_text(l, "health check label", MAX_HEALTH_LABEL_CHARS, true)?,
            None => check.label.clone(),
        };
        let detail = match detail.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(d) => Some(clean_text(
                d,
                "health check detail",
                MAX_HEALTH_DETAIL_CHARS,
                false,
            )?),
            None => None,
        };
        let result = HealthCheckResult {
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            check_id: check.id.clone(),
            label,
            status,
            value: None,
            detail,
            checked_at: Utc::now(),
        };
        let key = (env_id, plugin.id, check.id);
        let mut cache = self
            .health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !cache.contains_key(&key)
            && cache.len() >= MAX_CACHED_HEALTH_CHECKS
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, v)| v.recorded_at)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(
            key,
            CachedHealthCheck {
                result: result.clone(),
                recorded_at: Instant::now(),
            },
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_health_checks_thresholds_models_and_limits() {
        let perms = vec![PluginPermission::OdooRead];
        let models = vec!["ir.cron".into(), "mail.mail".into()];
        let valid: Vec<PluginHealthCheck> = serde_json::from_value(json!([
            {
                "id": "failed-mail",
                "label": "Failed emails",
                "kind": "search_count",
                "model": "mail.mail",
                "domain": [["state", "=", "exception"]],
                "warn_above": 5,
                "error_above": 20,
                "interval_secs": 60
            },
            {
                "id": "cron-sum",
                "label": "Active crons",
                "kind": "read_group",
                "model": "ir.cron",
                "domain": [["active", "=", true]],
                "field": "priority",
                "warn_above": 10
            },
            {
                "id": "custom-bridge",
                "label": "Bridge check",
                "kind": "bridge"
            }
        ]))
        .unwrap();
        let cleaned = clean_health_checks(&valid, &perms, &models).unwrap();
        assert_eq!(cleaned.len(), 3);

        // Threshold evaluation.
        assert_eq!(
            evaluate_thresholds(5.0, Some(5.0), Some(20.0)),
            HealthCheckStatus::Ok
        );
        assert_eq!(
            evaluate_thresholds(6.0, Some(5.0), Some(20.0)),
            HealthCheckStatus::Warn
        );
        assert_eq!(
            evaluate_thresholds(21.0, Some(5.0), Some(20.0)),
            HealthCheckStatus::Error
        );

        // Model outside plugin.models or without odoo:read rejected.
        assert!(clean_health_checks(&valid[..1], &[], &models).is_err());
        assert!(clean_health_checks(&valid[..1], &perms, &["ir.cron".into()]).is_err());

        // Interval below minimum rejected.
        let mut too_fast = valid[0].clone();
        too_fast.interval_secs = Some(MIN_HEALTH_CHECK_INTERVAL_SECS - 1);
        assert!(clean_health_checks(&[too_fast], &perms, &models).is_err());

        // warn_above > error_above rejected.
        let inverted: PluginHealthCheck = serde_json::from_value(json!({
            "id": "bad",
            "label": "Bad",
            "kind": "search_count",
            "model": "mail.mail",
            "warn_above": 20,
            "error_above": 5
        }))
        .unwrap();
        assert!(clean_health_checks(&[inverted], &perms, &models).is_err());

        // Relational domain rejected.
        let relational: PluginHealthCheck = serde_json::from_value(json!({
            "id": "rel",
            "label": "Rel",
            "kind": "search_count",
            "model": "mail.mail",
            "domain": [["author_id.name", "=", "x"]]
        }))
        .unwrap();
        assert!(clean_health_checks(&[relational], &perms, &models).is_err());

        // Over MAX_PLUGIN_HEALTH_CHECKS rejected.
        let too_many: Vec<_> = (0..=MAX_PLUGIN_HEALTH_CHECKS)
            .map(|i| PluginHealthCheck {
                id: format!("chk-{i}"),
                ..valid[2].clone()
            })
            .collect();
        assert!(clean_health_checks(&too_many, &perms, &models).is_err());
    }
}
