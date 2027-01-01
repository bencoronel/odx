//! Saved read-only Odoo views (SQL-view style queries) and optional local scheduled monitors.
use crate::{
    error::{OdxError, Result},
    execution::Core,
    tools::args::{valid_field_path, valid_model, validate_domain},
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_VIEW_NAME: usize = 120;
pub const MAX_VIEW_DESCRIPTION: usize = 300;
pub const MAX_VIEW_LIMIT: u32 = 500;
pub const MIN_INTERVAL_MINUTES: u32 = 5;
pub const MAX_INTERVAL_MINUTES: u32 = 10_080; // 7 days

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum AlertCondition {
    AnyRows,
    CountAbove {
        #[cfg_attr(test, ts(as = "u32"))]
        threshold: u64,
    },
    Changed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ViewRunSummary {
    pub environment_id: String,
    pub environment_name: String,
    pub at: DateTime<Utc>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub count: u64,
    pub triggered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error: Option<String>,
    /// The last successful count, kept through failed runs so "changed" still compares with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "Option<u32>", optional))]
    pub previous_count: Option<u64>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ViewSchedule {
    pub enabled: bool,
    #[serde(default)]
    pub environment_ids: Vec<String>,
    pub interval_minutes: u32,
    pub alert_on: AlertCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub last_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_runs: Vec<ViewRunSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub model: String,
    #[serde(default = "empty_array")]
    #[cfg_attr(test, ts(type = "unknown[]"))]
    pub domain: Value,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub order: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub schedule: Option<ViewSchedule>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ViewScheduleDraft {
    pub enabled: bool,
    #[serde(default)]
    pub environment_ids: Vec<String>,
    pub interval_minutes: u32,
    pub alert_on: AlertCondition,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SavedViewDraft {
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub model: String,
    #[serde(default = "empty_array")]
    #[cfg_attr(test, ts(type = "unknown[]"))]
    #[cfg_attr(test, ts(optional = nullable))]
    pub domain: Value,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub order: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub schedule: Option<ViewScheduleDraft>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ViewRunResult {
    pub view_id: String,
    pub environment_id: String,
    pub environment_name: String,
    #[cfg_attr(test, ts(type = "Array<Record<string, unknown>>"))]
    pub rows: Vec<Value>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub total_count: u64,
    #[cfg_attr(test, ts(as = "u32"))]
    pub duration_ms: u64,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ViewAlert {
    pub view_id: String,
    pub view_name: String,
    pub environment_id: String,
    pub environment_name: String,
    pub count: u64,
    pub error: Option<String>,
}

fn empty_array() -> Value {
    Value::Array(Vec::new())
}

fn default_limit() -> u32 {
    50
}

impl SavedViewDraft {
    pub fn validate(&self) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > MAX_VIEW_NAME {
            return Err(OdxError::validation(
                "validation.view.name_invalid",
                "view name must be 1 to 120 characters",
            ));
        }
        if self.description.trim().chars().count() > MAX_VIEW_DESCRIPTION {
            return Err(OdxError::validation(
                "validation.view.description_too_long",
                "view description is limited to 300 characters",
            ));
        }
        if !valid_model(self.model.trim()) {
            return Err(OdxError::validation(
                "validation.view.model_invalid",
                "invalid Odoo model name",
            ));
        }
        let Some(items) = self.domain.as_array() else {
            return Err(OdxError::validation(
                "validation.view.domain_invalid",
                "domain must be a JSON array",
            ));
        };
        if let Err(message) = validate_domain(items) {
            return Err(OdxError::validation(
                "validation.view.domain_invalid",
                message,
            ));
        }
        if self.fields.iter().any(|f| !valid_field_path(f.trim())) {
            return Err(OdxError::validation(
                "validation.view.fields_invalid",
                "invalid field name",
            ));
        }
        if self.limit < 1 || self.limit > MAX_VIEW_LIMIT {
            return Err(OdxError::validation(
                "validation.view.limit_invalid",
                "limit must be between 1 and 500",
            ));
        }
        if let Some(schedule) = &self.schedule {
            if schedule.interval_minutes < MIN_INTERVAL_MINUTES
                || schedule.interval_minutes > MAX_INTERVAL_MINUTES
            {
                return Err(OdxError::validation(
                    "validation.view.interval_invalid",
                    "schedule interval must be between 5 minutes and 7 days",
                ));
            }
            if schedule.enabled && schedule.environment_ids.is_empty() {
                return Err(OdxError::validation(
                    "validation.view.schedule_environments_required",
                    "select at least one environment for an enabled monitor",
                ));
            }
        }
        Ok(())
    }
}

pub fn should_alert(condition: &AlertCondition, count: u64, previous_count: Option<u64>) -> bool {
    match condition {
        AlertCondition::AnyRows => count > 0,
        AlertCondition::CountAbove { threshold } => count > *threshold,
        AlertCondition::Changed => previous_count.is_some_and(|prev| prev != count),
    }
}

fn should_alert_metric(
    condition: &AlertCondition,
    value: f64,
    rounded_count: u64,
    previous_count: Option<u64>,
) -> bool {
    match condition {
        AlertCondition::AnyRows => value.is_finite() && value > 0.0,
        AlertCondition::CountAbove { threshold } => value.is_finite() && value > *threshold as f64,
        AlertCondition::Changed => previous_count.is_some_and(|prev| prev != rounded_count),
    }
}

fn kpi_metric_count(value: f64) -> u64 {
    if value.is_finite() && value >= 0.0 {
        value.min(u64::MAX as f64).round() as u64
    } else {
        0
    }
}

impl Core {
    pub async fn views(&self) -> Result<Vec<SavedView>> {
        let s = self.inner.lock().await;
        Ok(s.vault()?
            .data()
            .dashboards
            .iter()
            .filter_map(crate::dashboards::Dashboard::as_saved_view)
            .collect())
    }

    pub async fn save_view(&self, draft: SavedViewDraft) -> Result<SavedView> {
        self.save_view_as(draft, None).await
    }

    /// Saves; when `revision` names what replaces it, the dashboard's previous version is kept to restore.
    pub(crate) async fn save_view_as(
        &self,
        draft: SavedViewDraft,
        revision: Option<&str>,
    ) -> Result<SavedView> {
        draft.validate()?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = Utc::now();
        let fields: Vec<String> = draft
            .fields
            .iter()
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty())
            .collect();
        let order = draft
            .order
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut saved = None;
        v.update_dashboards(|data| {
            let existing = draft
                .id
                .as_deref()
                .and_then(|id| data.dashboards.iter().position(|item| item.id == id));
            if existing.is_none() && data.dashboards.len() >= crate::dashboards::MAX_DASHBOARDS {
                return Err(OdxError::validation(
                    "validation.view.limit_reached",
                    "maximum number of saved views reached",
                ));
            }
            let prev_schedule = existing.and_then(|i| data.dashboards[i].schedule.clone());
            let schedule = draft.schedule.as_ref().map(|s| ViewSchedule {
                enabled: s.enabled,
                environment_ids: s.environment_ids.clone(),
                interval_minutes: s.interval_minutes,
                alert_on: s.alert_on.clone(),
                last_run_at: prev_schedule.as_ref().and_then(|p| p.last_run_at),
                last_runs: prev_schedule.map(|p| p.last_runs).unwrap_or_default(),
            });
            let view = SavedView {
                id: draft
                    .id
                    .clone()
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                name: draft.name.trim().to_owned(),
                description: draft.description.trim().to_owned(),
                model: draft.model.trim().to_owned(),
                domain: draft.domain.clone(),
                fields: fields.clone(),
                order: order.clone(),
                limit: draft.limit,
                schedule,
                created_at: existing
                    .map(|i| data.dashboards[i].created_at)
                    .unwrap_or(now),
                updated_at: now,
            };
            match existing {
                // Only the table the view exposes changes; the dashboard's other widgets stay.
                Some(i) => {
                    let previous = data.dashboards[i].clone();
                    if !data.dashboards[i].apply_saved_view(view.clone()) {
                        return Err(OdxError::Invalid("saved view not found".into()));
                    }
                    if let Some(by) = revision {
                        crate::dashboards::push_revision(data, previous, by, now);
                    }
                }
                None => data
                    .dashboards
                    .push(crate::dashboards::Dashboard::from_saved_view(view.clone())),
            }
            saved = Some(view);
            Ok(())
        })?;
        self.dashboard_rpc_cache.clear();
        saved.ok_or(OdxError::Persistence)
    }

    pub async fn delete_view(&self, id: &str) -> Result<()> {
        self.delete_dashboard(id).await
    }

    /// Execute a saved view in read-only mode against one environment.
    pub async fn run_view(&self, view_id: &str, environment_id: &str) -> Result<ViewRunResult> {
        self.run_view_as(view_id, environment_id, None).await
    }

    /// `run_view` for an MCP client: its reads are audited as its own and never come from the desktop's cache.
    pub(crate) async fn run_view_as(
        &self,
        view_id: &str,
        environment_id: &str,
        client: Option<&crate::clients::ClientIdentity>,
    ) -> Result<ViewRunResult> {
        let (view, env_name) = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let view = data
                .dashboards
                .iter()
                .find(|v| v.id == view_id)
                .and_then(crate::dashboards::Dashboard::as_saved_view)
                .ok_or_else(|| OdxError::Invalid("saved view not found".into()))?;
            let env = data.environment(environment_id)?;
            (view, env.name.clone())
        };
        let now = Utc::now();
        let today = chrono::Local::now().date_naive();
        let table = self
            .run_table_as(
                environment_id,
                &crate::dashboards::TableQuery {
                    model: &view.model,
                    domain: &view.domain,
                    fields: &view.fields,
                    order: view.order.as_deref(),
                    limit: view.limit,
                    offset: 0,
                },
                today,
                now,
                client,
            )
            .await
            .map_err(OdxError::Invalid)?;
        let (rows, total_count, duration_ms) = (table.rows, table.total_count, table.duration_ms);
        Ok(ViewRunResult {
            view_id: view.id,
            environment_id: environment_id.to_owned(),
            environment_name: env_name,
            rows,
            total_count,
            duration_ms,
            at: now,
        })
    }

    /// Run all enabled scheduled dashboards/views that are due, persist summaries, and return triggered alerts.
    pub async fn run_due_views(&self) -> Result<Vec<ViewAlert>> {
        let now = Utc::now();
        let due: Vec<(crate::dashboards::Dashboard, Vec<(String, String)>)> = {
            let s = self.inner.lock().await;
            let Ok(v) = s.vault() else {
                return Ok(Vec::new());
            };
            let data = v.data();
            data.dashboards
                .iter()
                .filter_map(|dash| {
                    let sched = dash.schedule.as_ref()?;
                    if !sched.enabled || sched.environment_ids.is_empty() {
                        return None;
                    }
                    let is_due = sched.last_run_at.is_none_or(|last| {
                        now - last >= Duration::minutes(i64::from(sched.interval_minutes))
                    });
                    if !is_due {
                        return None;
                    }
                    let targets: Vec<(String, String)> = sched
                        .environment_ids
                        .iter()
                        .filter_map(|id| {
                            data.environments
                                .iter()
                                .find(|e| &e.id == id)
                                .map(|e| (e.id.clone(), e.name.clone()))
                        })
                        .collect();
                    if targets.is_empty() {
                        None
                    } else {
                        Some((dash.clone(), targets))
                    }
                })
                .collect()
        };

        let mut alerts = Vec::new();
        for (dash, targets) in due {
            let Some(sched) = &dash.schedule else {
                continue;
            };
            let Some(widget) = dash.monitor_widget().cloned() else {
                continue;
            };
            let mut summaries = Vec::with_capacity(targets.len());
            for (env_id, env_name) in targets {
                let prev = sched
                    .last_runs
                    .iter()
                    .find(|r| r.environment_id == env_id)
                    .and_then(|r| match r.error {
                        None => Some(r.count),
                        Some(_) => r.previous_count,
                    });
                let env = crate::dashboards::WidgetEnvironment {
                    id: env_id.clone(),
                    name: env_name.clone(),
                };
                let ctx = crate::dashboards::ParamContext::new(
                    &dash.params,
                    &std::collections::BTreeMap::new(),
                    chrono::Local::now().date_naive(),
                );
                let run = self.execute_bound(&widget, &[env], &ctx, 0, None).await;
                if let Some(msg) = run.error {
                    alerts.push(ViewAlert {
                        view_id: dash.id.clone(),
                        view_name: dash.name.clone(),
                        environment_id: env_id.clone(),
                        environment_name: env_name.clone(),
                        count: 0,
                        error: Some(msg.clone()),
                    });
                    summaries.push(ViewRunSummary {
                        environment_id: env_id,
                        environment_name: env_name,
                        at: run.at,
                        count: 0,
                        triggered: true,
                        error: Some(msg),
                        previous_count: prev,
                        duration_ms: run.duration_ms,
                    });
                } else {
                    let (count, triggered) = match run.data {
                        Some(crate::dashboards::WidgetRunData::Table { total_count, .. }) => (
                            total_count,
                            should_alert(&sched.alert_on, total_count, prev),
                        ),
                        Some(crate::dashboards::WidgetRunData::Kpi { values }) => {
                            let val = values.first().map_or(0.0, |v| v.value);
                            let count = kpi_metric_count(val);
                            (
                                count,
                                should_alert_metric(&sched.alert_on, val, count, prev),
                            )
                        }
                        Some(crate::dashboards::WidgetRunData::Chart { total_count, .. }) => (
                            total_count,
                            should_alert(&sched.alert_on, total_count, prev),
                        ),
                        _ => (0, should_alert(&sched.alert_on, 0, prev)),
                    };
                    if triggered {
                        alerts.push(ViewAlert {
                            view_id: dash.id.clone(),
                            view_name: dash.name.clone(),
                            environment_id: env_id.clone(),
                            environment_name: env_name.clone(),
                            count,
                            error: None,
                        });
                    }
                    summaries.push(ViewRunSummary {
                        environment_id: env_id,
                        environment_name: env_name,
                        at: run.at,
                        count,
                        triggered,
                        error: None,
                        previous_count: None,
                        duration_ms: run.duration_ms,
                    });
                }
            }
            let mut s = self.inner.lock().await;
            if let Ok(v) = s.vault_mut()
                && let Err(error) = v.record_monitor_run(&dash.id, now, summaries)
            {
                crate::log(format_args!(
                    "the results of monitor {} were not saved: {error}",
                    dash.id
                ));
            }
        }
        Ok(alerts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn whatever_a_saved_view_accepts_the_mcp_validators_accept() {
        use crate::tools::args::{Args, domain, field_paths};
        let draft = |domain: Value, fields: &[&str]| SavedViewDraft {
            id: None,
            name: "v".into(),
            description: String::new(),
            model: "res.partner".into(),
            domain,
            fields: fields.iter().map(|f| f.to_string()).collect(),
            order: None,
            limit: 10,
            schedule: None,
        };
        for field in [
            "name",
            "Name",
            "_x",
            "2ab",
            "a.2b",
            "a b",
            "a..b",
            "a.",
            ".a",
            "",
            " name ",
            "a.b.c.d",
            "a.b.c.d.e",
            "a-b",
            "name;drop",
        ] {
            let accepted = draft(json!([]), &[field]).validate().is_ok();
            let mut args =
                Args::for_tool("search_read", json!({ "fields": [field.trim()] })).unwrap();
            assert!(
                !accepted || field_paths(&mut args, &[]).is_ok(),
                "field {field:?}"
            );
        }
        for items in [
            json!([]),
            json!([["a", "=", 1], "|", ["b", "ilike", "{{today}}"]]),
            json!(["&&"]),
            json!([1]),
            json!([["a", "="]]),
            json!([["", "=", 1]]),
            json!([["a", 1, 1]]),
            json!([{"a": 1}]),
            json!({"a": 1}),
        ] {
            let accepted = draft(items.clone(), &[]).validate().is_ok();
            let mut args = Args::for_tool("search_read", json!({ "domain": items })).unwrap();
            assert!(!accepted || domain(&mut args).is_ok(), "domain {items}");
        }
        assert!(draft(json!([]), &["2ab"]).validate().is_err());
        assert!(draft(json!(["&&"]), &[]).validate().is_err());
    }

    #[test]
    fn alert_conditions_evaluate_accurately() {
        assert!(!should_alert(&AlertCondition::AnyRows, 0, None));
        assert!(should_alert(&AlertCondition::AnyRows, 1, None));
        assert!(!should_alert(
            &AlertCondition::CountAbove { threshold: 5 },
            5,
            None
        ));
        assert!(should_alert(
            &AlertCondition::CountAbove { threshold: 5 },
            6,
            None
        ));
        assert!(!should_alert(&AlertCondition::Changed, 3, None));
        assert!(!should_alert(&AlertCondition::Changed, 3, Some(3)));
        assert!(should_alert(&AlertCondition::Changed, 4, Some(3)));

        // Fractional f64 KPI values trigger CountAbove and AnyRows without truncation loss.
        assert!(should_alert_metric(
            &AlertCondition::AnyRows,
            0.4,
            kpi_metric_count(0.4),
            None
        ));
        assert!(should_alert_metric(
            &AlertCondition::CountAbove { threshold: 10 },
            10.2,
            kpi_metric_count(10.2),
            None
        ));
        assert!(!should_alert_metric(
            &AlertCondition::CountAbove { threshold: 10 },
            10.0,
            kpi_metric_count(10.0),
            None
        ));
        assert!(!should_alert_metric(
            &AlertCondition::Changed,
            10.2,
            kpi_metric_count(10.2),
            Some(10)
        ));
        assert!(should_alert_metric(
            &AlertCondition::Changed,
            15.6,
            kpi_metric_count(15.6),
            Some(10)
        ));
    }

    #[tokio::test]
    async fn saved_views_persist_across_vault_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("vault.sqlite3");
        let core = Core::new(path.clone()).unwrap();
        core.create("fixture password").await.unwrap();
        let created = core
            .save_view(SavedViewDraft {
                id: None,
                name: "Failed emails".into(),
                description: "Outgoing emails in exception".into(),
                model: "mail.mail".into(),
                domain: json!([["state", "=", "exception"]]),
                fields: vec!["id".into(), "subject".into(), "date".into()],
                order: Some("date desc".into()),
                limit: 50,
                schedule: Some(ViewScheduleDraft {
                    enabled: true,
                    environment_ids: vec!["env-1".into()],
                    interval_minutes: 15,
                    alert_on: AlertCondition::AnyRows,
                }),
            })
            .await
            .unwrap();
        assert_eq!(created.name, "Failed emails");
        core.lock().await;
        drop(core);

        let reopened = Core::new(path).unwrap();
        reopened.unlock("fixture password").await.unwrap();
        let views = reopened.views().await.unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, created.id);
        assert_eq!(views[0].model, "mail.mail");
        assert!(views[0].schedule.as_ref().unwrap().enabled);
        reopened.delete_view(&created.id).await.unwrap();
        assert!(reopened.views().await.unwrap().is_empty());
    }
}
