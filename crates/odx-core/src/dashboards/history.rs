//! The last versions of each dashboard that an agent replaced, so a bad edit can be undone.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::Dashboard;
use crate::{
    config::VaultData,
    error::{OdxError, Result},
    execution::Core,
};

/// Versions kept per dashboard.
pub const MAX_REVISIONS: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardRevision {
    pub dashboard_id: String,
    /// When this version was replaced.
    pub replaced_at: DateTime<Utc>,
    /// What replaced it: "agent" (an MCP client's save) or "restore".
    pub replaced_by: String,
    pub dashboard: Dashboard,
}

/// Keeps `previous`, dropping the dashboard's oldest version past the limit.
pub(crate) fn push_revision(
    data: &mut VaultData,
    previous: Dashboard,
    by: &str,
    now: DateTime<Utc>,
) {
    let id = previous.id.clone();
    data.dashboard_revisions.push(DashboardRevision {
        dashboard_id: id.clone(),
        replaced_at: now,
        replaced_by: by.to_owned(),
        dashboard: previous,
    });
    let kept = data
        .dashboard_revisions
        .iter()
        .filter(|r| r.dashboard_id == id)
        .count();
    if kept > MAX_REVISIONS
        && let Some(oldest) = data
            .dashboard_revisions
            .iter()
            .position(|r| r.dashboard_id == id)
    {
        data.dashboard_revisions.remove(oldest);
    }
}

impl Core {
    /// Replaced versions of a dashboard, newest first.
    pub async fn dashboard_revisions(&self, id: &str) -> Result<Vec<DashboardRevision>> {
        let s = self.inner.lock().await;
        let mut list: Vec<DashboardRevision> = s
            .vault()?
            .data()
            .dashboard_revisions
            .iter()
            .filter(|r| r.dashboard_id == id)
            .cloned()
            .collect();
        list.reverse();
        Ok(list)
    }

    /// Puts a replaced version back. The current one becomes a revision, so a restore can be undone too;
    /// the monitor keeps its run history.
    pub async fn restore_dashboard_revision(
        &self,
        id: &str,
        replaced_at: &str,
    ) -> Result<Dashboard> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = Utc::now();
        let mut restored = None;
        v.update(|data| {
            let missing = || {
                OdxError::validation(
                    "validation.dashboard.revision_missing",
                    "that version of the dashboard is no longer kept",
                )
            };
            let replaced_at: DateTime<Utc> = replaced_at.parse().map_err(|_| missing())?;
            let r = data
                .dashboard_revisions
                .iter()
                .position(|r| r.dashboard_id == id && r.replaced_at == replaced_at)
                .ok_or_else(missing)?;
            let i = data
                .dashboards
                .iter()
                .position(|d| d.id == id)
                .ok_or_else(missing)?;
            let mut dashboard = data.dashboard_revisions.remove(r).dashboard;
            dashboard.updated_at = now;
            if let (Some(next), Some(current)) = (
                dashboard.schedule.as_mut(),
                data.dashboards[i].schedule.as_ref(),
            ) {
                next.last_run_at = current.last_run_at;
                next.last_runs = current.last_runs.clone();
            }
            let previous = std::mem::replace(&mut data.dashboards[i], dashboard.clone());
            push_revision(data, previous, "restore", now);
            restored = Some(dashboard);
            Ok(())
        })?;
        restored.ok_or(OdxError::Persistence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_the_last_five_versions_of_each_dashboard() {
        let dash = |id: &str, name: &str| -> Dashboard {
            serde_json::from_value(json!({"id": id, "name": name, "widgets": [],
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
            .unwrap()
        };
        let mut data = VaultData::default();
        push_revision(&mut data, dash("other", "keep"), "agent", Utc::now());
        for n in 0..7 {
            push_revision(&mut data, dash("d", &n.to_string()), "agent", Utc::now());
        }
        let names: Vec<&str> = data
            .dashboard_revisions
            .iter()
            .filter(|r| r.dashboard_id == "d")
            .map(|r| r.dashboard.name.as_str())
            .collect();
        assert_eq!(names, ["2", "3", "4", "5", "6"]);
        assert_eq!(data.dashboard_revisions[0].dashboard.name, "keep");
    }
}
