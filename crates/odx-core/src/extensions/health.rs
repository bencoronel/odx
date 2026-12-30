//! Per-environment health checks declared by plugins.
//!
//! Declarative checks (`search_count` or `read_group`) run through the exact same policed and
//! redacted read pipeline as any other Odoo read, cached with a minimum interval. Bridge checks
//! let a plugin's sandboxed page report `{ status, label, detail }` without marking an environment
//! unreachable when a check warns or errors.
use super::bridge::{PluginRun, crosses_relations};
use super::*;
use serde_json::Map;
use std::time::{Duration, Instant};

pub const MAX_PLUGIN_HEALTH_CHECKS: usize = 10;
pub const MIN_HEALTH_CHECK_INTERVAL_SECS: u32 = 30;
pub const DEFAULT_HEALTH_CHECK_INTERVAL_SECS: u32 = 300;
pub const MAX_HEALTH_CHECK_INTERVAL_SECS: u32 = 86_400;
const MAX_HEALTH_LABEL_CHARS: usize = 80;
const MAX_HEALTH_DETAIL_CHARS: usize = 300;
const MAX_CACHED_HEALTH_CHECKS: usize = 2_000;
/// Checks run at once for one environment, and how long all of them may hold back its report.
const HEALTH_CHECK_WORKERS: usize = 4;
const HEALTH_CHECKS_DEADLINE: Duration = Duration::from_secs(15);
/// A check that could not be evaluated is tried again soon, whatever its interval.
const FAILED_CHECK_TTL: Duration = Duration::from_secs(60);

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
    pub expires_at: Instant,
}

impl CachedHealthCheck {
    fn fresh(&self) -> bool {
        self.expires_at > Instant::now()
    }
}

pub(crate) type HealthCheckCache =
    std::sync::Mutex<HashMap<(String, String, String), CachedHealthCheck>>;

fn validate_thresholds(id: &str, warn_above: Option<f64>, error_above: Option<f64>) -> Result<()> {
    if warn_above.is_none() && error_above.is_none() {
        return Err(invalid(format!(
            "health check {id}: set warn_above or error_above; without one it always reads ok"
        )));
    }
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
            if !valid_id(id) || !seen_ids.insert(id.to_owned()) {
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
                    validate_thresholds(id, *warn_above, *error_above)?;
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
                    validate_thresholds(id, *warn_above, *error_above)?;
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

/// The aggregate of `field` (or the record count) in an ungrouped `read_group` answer; 0 without records.
fn read_group_value(data: &Value, field: Option<&str>) -> std::result::Result<f64, String> {
    let field = field.unwrap_or("__count");
    match data.as_array().map(|rows| rows.first()) {
        Some(None) => Ok(0.0),
        Some(Some(row)) => match row.get(field) {
            Some(Value::Null | Value::Bool(false)) => Ok(0.0),
            Some(Value::Number(n)) => n.as_f64().ok_or_else(|| format!("{field} is out of range")),
            _ => Err(format!(
                "Odoo returned no total for {field}: it must be a stored number field"
            )),
        },
        None => Err("Odoo returned an unexpected answer".into()),
    }
}

impl PluginHealthCheck {
    fn ttl(&self, failed: bool) -> Duration {
        let secs = self
            .interval_secs
            .unwrap_or(DEFAULT_HEALTH_CHECK_INTERVAL_SECS)
            .max(MIN_HEALTH_CHECK_INTERVAL_SECS);
        let interval = Duration::from_secs(u64::from(secs));
        match self.check {
            HealthCheckKind::Bridge => interval * 2,
            _ if failed => interval.min(FAILED_CHECK_TTL),
            _ => interval,
        }
    }
    fn result(
        &self,
        plugin: &Plugin,
        status: HealthCheckStatus,
        value: Option<f64>,
        detail: Option<String>,
    ) -> HealthCheckResult {
        HealthCheckResult {
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            check_id: self.id.clone(),
            label: self.label.clone(),
            status,
            value,
            detail,
            checked_at: Utc::now(),
        }
    }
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

    /// Cached and still fresh plugin health check results for `env_id`, filtered to currently enabled plugins.
    pub(crate) fn cached_plugin_health_checks_in(
        &self,
        vault: &Vault,
        env_id: &str,
    ) -> Vec<HealthCheckResult> {
        let plugins = plugins_in(vault).unwrap_or_default();
        let cache = self
            .health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = Vec::new();
        for plugin in plugins.iter() {
            if plugin.health_checks.is_empty() || !plugin.active_in(env_id) {
                continue;
            }
            for check in &plugin.health_checks {
                let key = (env_id.to_owned(), plugin.id.clone(), check.id.clone());
                if let Some(entry) = cache.get(&key).filter(|entry| entry.fresh()) {
                    out.push(entry.result.clone());
                }
            }
        }
        out
    }

    fn insert_health_check(
        &self,
        env_id: &str,
        plugin: &Plugin,
        check: &PluginHealthCheck,
        failed: bool,
        result: HealthCheckResult,
    ) {
        let now = Instant::now();
        let key = (env_id.to_owned(), plugin.id.clone(), check.id.clone());
        let entry = CachedHealthCheck {
            result,
            recorded_at: now,
            expires_at: now + check.ttl(failed),
        };
        let mut cache = self
            .health_check_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        insert_bounded(&mut cache, MAX_CACHED_HEALTH_CHECKS, key, entry, |e| {
            e.recorded_at
        });
    }

    /// The number a declarative check watches and its thresholds, or why it could not be read.
    async fn evaluate_health_check(
        &self,
        run: &PluginRun<'_>,
        check: &PluginHealthCheck,
    ) -> std::result::Result<(f64, HealthCheckStatus), String> {
        let (value, warn_above, error_above) = match &check.check {
            HealthCheckKind::Bridge => return Err("reported by the plugin's page".into()),
            HealthCheckKind::SearchCount {
                model,
                domain,
                warn_above,
                error_above,
            } => {
                let count = self
                    .plugin_read(run, model, "search_count", vec![domain.clone()], Map::new())
                    .await
                    .map_err(|e| e.message)?;
                let count = count.as_f64().ok_or("Odoo returned an unexpected answer")?;
                (count, warn_above, error_above)
            }
            HealthCheckKind::ReadGroup {
                model,
                domain,
                field,
                warn_above,
                error_above,
            } => {
                let fields = serde_json::json!([field.as_deref().unwrap_or("__count")]);
                let args = vec![domain.clone(), fields, serde_json::json!([])];
                let rows = self
                    .plugin_read(run, model, "read_group", args, Map::new())
                    .await
                    .map_err(|e| e.message)?;
                let value = read_group_value(&rows, field.as_deref())?;
                (value, warn_above, error_above)
            }
        };
        Ok((value, evaluate_thresholds(value, *warn_above, *error_above)))
    }

    /// Run (or return cached) plugin health checks for `env_id`: a few at a time, all within
    /// HEALTH_CHECKS_DEADLINE. Declarative checks go through `plugin_read` (full policy, redaction and Activity).
    pub async fn run_plugin_health_checks(&self, env_id: &str) -> Result<Vec<HealthCheckResult>> {
        let (plugins, revision, session) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            (
                plugins_in(v)?,
                v.data().environment(env_id)?.revision,
                s.session,
            )
        };
        let mut results = Vec::new();
        let mut due = Vec::new();
        let checks = plugins
            .iter()
            .filter(|plugin| plugin.active_in(env_id))
            .flat_map(|plugin| {
                plugin
                    .health_checks
                    .iter()
                    .map(move |check| (plugin, check))
            });
        for (index, (plugin, check)) in checks.enumerate() {
            let key = (env_id.to_owned(), plugin.id.clone(), check.id.clone());
            let cached = self
                .health_check_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&key)
                .filter(|entry| entry.fresh())
                .cloned();
            if let Some(entry) = cached {
                results.push((index, entry.result));
            } else if !matches!(check.check, HealthCheckKind::Bridge) {
                due.push((index, plugin, check));
            }
        }

        let deadline = tokio::time::Instant::now() + HEALTH_CHECKS_DEADLINE;
        let due = std::sync::Mutex::new(due.into_iter());
        let next = || {
            due.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .next()
        };
        let worker = || async {
            let mut done = Vec::new();
            while let Some((index, plugin, check)) = next() {
                let run = PluginRun {
                    plugin,
                    env_id,
                    revision,
                    session,
                };
                let started = tokio::time::Instant::now() < deadline;
                let late = || Err("no answer in time".into());
                let evaluated = if started {
                    tokio::time::timeout_at(deadline, self.evaluate_health_check(&run, check))
                        .await
                        .unwrap_or_else(|_| late())
                } else {
                    late()
                };
                let failed = evaluated.is_err();
                let result = match evaluated {
                    Ok((value, status)) => {
                        check.result(plugin, status, Some(value), Some(value.to_string()))
                    }
                    Err(why) => {
                        let why = why.chars().take(MAX_HEALTH_DETAIL_CHARS).collect();
                        check.result(plugin, HealthCheckStatus::Error, None, Some(why))
                    }
                };
                // One that never got its turn is not remembered as failed: it goes first next time.
                let current = self
                    .if_current(&run, || {
                        if started {
                            self.insert_health_check(env_id, plugin, check, failed, result.clone());
                        }
                    })
                    .await;
                if current.is_some() {
                    done.push((index, result));
                }
            }
            done
        };
        let workers: [_; HEALTH_CHECK_WORKERS] = std::array::from_fn(|_| worker());
        let [a, b, c, d] = workers;
        let (a, b, c, d) = tokio::join!(a, b, c, d);
        results.extend([a, b, c, d].into_iter().flatten());
        results.sort_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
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
        // Held until the result is stored: turning the plugin off meanwhile clears it.
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let (plugin, env_id, check) = {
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
            if !plugin.covers(&env.id) {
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
            label,
            ..check.result(&plugin, status, None, detail)
        };
        self.insert_health_check(&env_id, &plugin, &check, false, result.clone());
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
            "domain": [["author_id.name", "=", "x"]],
            "warn_above": 1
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

    #[test]
    fn thresholds_totals_and_retries() {
        let check = |value: Value| -> PluginHealthCheck { serde_json::from_value(value).unwrap() };
        let silent = check(json!({"id": "a", "label": "A", "kind": "read_group", "model": "m"}));
        let models = ["m".to_owned()];
        let error =
            clean_health_checks(&[silent], &[PluginPermission::OdooRead], &models).unwrap_err();
        assert!(error.to_string().contains("warn_above"), "{error}");

        // The total asked for, never the record count in its place.
        let rows = json!([{"__count": 7, "amount": 12.5, "empty": false}]);
        assert_eq!(read_group_value(&rows, None), Ok(7.0));
        assert_eq!(read_group_value(&rows, Some("amount")), Ok(12.5));
        assert_eq!(read_group_value(&rows, Some("empty")), Ok(0.0));
        assert_eq!(read_group_value(&json!([]), Some("amount")), Ok(0.0));
        assert!(read_group_value(&rows, Some("name")).is_err());
        assert!(read_group_value(&json!(false), None).is_err());

        // A failed check is asked again within a minute, whatever its interval.
        let hourly = check(
            json!({"id": "a", "label": "A", "kind": "search_count", "model": "m",
                                  "warn_above": 1, "interval_secs": 3600}),
        );
        assert_eq!(hourly.ttl(false), Duration::from_secs(3600));
        assert_eq!(hourly.ttl(true), Duration::from_secs(60));
        let quick = PluginHealthCheck {
            interval_secs: Some(30),
            ..hourly
        };
        assert_eq!(quick.ttl(true), Duration::from_secs(30));
    }
}
