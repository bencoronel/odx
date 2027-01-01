//! Saved read-only Odoo views (SQL-view style queries) and optional local scheduled monitors.
use crate::{
    dashboards::{MAX_INTERVAL_MINUTES, MIN_INTERVAL_MINUTES, ViewSchedule, ViewScheduleDraft},
    error::{OdxError, Result},
    execution::{Core, OdooReads},
    odoo::vocabulary::{valid_field_path, valid_model, validate_domain},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_VIEW_NAME: usize = 120;
pub const MAX_VIEW_DESCRIPTION: usize = 300;
pub const MAX_VIEW_LIMIT: u32 = 500;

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
pub struct ViewRunResult {
    pub view_id: String,
    pub environment_id: String,
    pub environment_name: String,
    pub rows: Vec<Value>,
    pub total_count: u64,
    pub duration_ms: u64,
    pub at: DateTime<Utc>,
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
        self.forget_odoo_reads(OdooReads::Dashboards);
        saved.ok_or(OdxError::Persistence)
    }

    /// Execute a saved view in read-only mode against one environment. An MCP client's reads are audited as its own and
    /// never come from the desktop's cache.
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboards::AlertCondition;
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
        reopened.delete_dashboard(&created.id).await.unwrap();
        assert!(reopened.views().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn saving_a_view_keeps_the_monitor_state_and_its_own_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        let draft = |id: Option<&str>, minutes: u32| -> SavedViewDraft {
            serde_json::from_value(json!({
                "id": id, "name": "Orders", "model": "sale.order",
                "schedule": {"enabled": true, "environment_ids": ["e"], "interval_minutes": minutes,
                             "alert_on": {"kind": "any_rows"}}
            }))
            .unwrap()
        };
        let id = core.save_view(draft(None, 15)).await.unwrap().id;
        let ran_at = Utc::now();
        {
            let mut s = core.inner.lock().await;
            let run = serde_json::from_value(json!({
                "environment_id": "e", "environment_name": "E", "at": ran_at, "count": 7,
                "triggered": true, "duration_ms": 1
            }))
            .unwrap();
            s.vault_mut()
                .unwrap()
                .record_monitor_run(&id, ran_at, vec![run])
                .unwrap();
        }
        core.save_view(draft(Some(&id), 30)).await.unwrap();
        let schedule = core.views().await.unwrap().remove(0).schedule.unwrap();
        assert_eq!(schedule.interval_minutes, 30);
        assert_eq!(schedule.last_run_at, Some(ran_at));
        assert_eq!(schedule.last_runs[0].count, 7);

        // Its errors are the view's, not the dashboard's.
        let error = core.save_view(draft(Some(&id), 1)).await.unwrap_err();
        assert_eq!(error.code(), "validation.view.interval_invalid");
        // Dashboards refuse this order and this many fields; views have always taken them.
        let loose = SavedViewDraft {
            order: Some("name sideways".into()),
            fields: (0..51).map(|i| format!("f{i}")).collect(),
            ..draft(None, 15)
        };
        let loose = core.save_view(loose).await.unwrap().id;
        let stored = core.dashboard(&loose).await.unwrap().unwrap();
        for widget in &stored.widgets {
            assert!(crate::dashboards::validate_widget(widget).is_err());
        }
    }
}
