//! The last versions of each dashboard that a save, delete or restore replaced, so an edit can be undone
//! and a deleted dashboard brought back.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::Dashboard;
use crate::{
    error::{OdxError, Result},
    execution::{Core, OdooReads},
    vault::VaultData,
};

/// Versions kept per dashboard.
pub const MAX_REVISIONS: usize = 5;
/// `replaced_by` of the desktop's own saves and deletes.
pub(crate) const BY_USER: &str = "user";
/// Desktop saves this soon after the last kept one (drags, resizes, typing) are one undo step.
const COALESCE_SECS: i64 = 60;
/// A deleted dashboard stays restorable this long, and only the most recently deleted ones.
const KEEP_DELETED_DAYS: i64 = 30;
const MAX_DELETED: usize = 20;
/// Total serialized byte cap for all stored revisions so artifact-heavy history cannot fill the 16 MiB vault.
const MAX_REVISIONS_BYTES: usize = 4 * 1024 * 1024;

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
    /// What replaced it: "user" (a desktop save or delete), "agent" (an MCP client's) or "restore".
    pub replaced_by: String,
    pub dashboard: Dashboard,
}

/// The newest revision of each deleted dashboard, most recently deleted first.
fn latest_deleted(data: &VaultData) -> Vec<&DashboardRevision> {
    let mut latest: Vec<&DashboardRevision> = Vec::new();
    for r in &data.dashboard_revisions {
        if data.dashboards.iter().any(|d| d.id == r.dashboard_id) {
            continue;
        }
        match latest.iter_mut().find(|l| l.dashboard_id == r.dashboard_id) {
            Some(l) if l.replaced_at <= r.replaced_at => *l = r,
            Some(_) => {}
            None => latest.push(r),
        }
    }
    latest.sort_by_key(|r| std::cmp::Reverse(r.replaced_at));
    latest
}

/// Drops every revision of deleted dashboards past the age or count limit.
fn prune_deleted(data: &mut VaultData, now: DateTime<Utc>) {
    let expired: Vec<String> = latest_deleted(data)
        .into_iter()
        .enumerate()
        .filter(|(i, r)| {
            *i >= MAX_DELETED || now - r.replaced_at > Duration::days(KEEP_DELETED_DAYS)
        })
        .map(|(_, r)| r.dashboard_id.clone())
        .collect();
    data.dashboard_revisions
        .retain(|r| !expired.contains(&r.dashboard_id));
}

/// Drops the oldest revisions (by `replaced_at`) until total serialized size is within `budget`.
/// The last one, just pushed, is always kept: it may be the only copy of a deleted dashboard.
fn trim_to_byte_budget(revisions: &mut Vec<DashboardRevision>, budget: usize) {
    let mut sizes: Vec<usize> = revisions
        .iter()
        .map(|r| serde_json::to_vec(r).map_or(0, |v| v.len()))
        .collect();
    let mut total: usize = sizes.iter().sum();
    while total > budget && revisions.len() > 1 {
        let oldest = revisions[..revisions.len() - 1]
            .iter()
            .enumerate()
            .min_by_key(|(_, r)| r.replaced_at)
            .map(|(i, _)| i)
            .unwrap_or(0);
        revisions.remove(oldest);
        total = total.saturating_sub(sizes.remove(oldest));
    }
}

/// Keeps `previous`, dropping the dashboard's oldest version past the limit. A desktop save soon after
/// the last kept desktop save keeps nothing: the version from before the burst is the one to go back to.
pub(crate) fn push_revision(
    data: &mut VaultData,
    previous: Dashboard,
    by: &str,
    now: DateTime<Utc>,
) {
    let id = previous.id.clone();
    let replaced = data.dashboards.iter().any(|d| d.id == id);
    let burst = by == BY_USER
        && replaced
        && data
            .dashboard_revisions
            .iter()
            .rev()
            .find(|r| r.dashboard_id == id)
            .is_some_and(|r| {
                r.replaced_by == BY_USER && now - r.replaced_at < Duration::seconds(COALESCE_SECS)
            });
    if burst {
        return;
    }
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
    prune_deleted(data, now);
    trim_to_byte_budget(&mut data.dashboard_revisions, MAX_REVISIONS_BYTES);
}

impl Core {
    /// Deleted dashboards that can still be restored: the last version of each, most recently deleted
    /// first. `restore_dashboard_revision` with its `replaced_at` brings one back.
    pub async fn deleted_dashboards(&self) -> Result<Vec<DashboardRevision>> {
        let s = self.inner.lock().await;
        Ok(latest_deleted(s.vault()?.data())
            .into_iter()
            .cloned()
            .collect())
    }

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
        v.update_dashboards(|data| {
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
            let i = data.dashboards.iter().position(|d| d.id == id);
            // An agent's delete keeps the last version: restoring it brings the dashboard back.
            if i.is_none() && data.dashboards.len() >= super::MAX_DASHBOARDS {
                return Err(OdxError::validation(
                    "validation.dashboard.limit_reached",
                    "maximum number of dashboards reached",
                ));
            }
            let mut dashboard = data.dashboard_revisions.remove(r).dashboard;
            dashboard.updated_at = now;
            let Some(i) = i else {
                data.dashboards.push(dashboard.clone());
                restored = Some(dashboard);
                return Ok(());
            };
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
        self.forget_odoo_reads(OdooReads::Dashboards);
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

    fn dash(id: &str, name: &str) -> Dashboard {
        serde_json::from_value(json!({"id": id, "name": name, "widgets": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
        .unwrap()
    }

    #[test]
    fn rapid_desktop_saves_are_one_step_and_deletes_always_kept() {
        let mut data = VaultData::default();
        data.dashboards.push(dash("d", "live"));
        let t0 = Utc::now();
        push_revision(&mut data, dash("d", "before"), BY_USER, t0);
        push_revision(
            &mut data,
            dash("d", "drag"),
            BY_USER,
            t0 + Duration::seconds(5),
        );
        push_revision(
            &mut data,
            dash("d", "agent"),
            "agent",
            t0 + Duration::seconds(6),
        );
        push_revision(
            &mut data,
            dash("d", "mine"),
            BY_USER,
            t0 + Duration::seconds(7),
        );
        push_revision(
            &mut data,
            dash("d", "later"),
            BY_USER,
            t0 + Duration::seconds(30),
        );
        let names: Vec<&str> = data
            .dashboard_revisions
            .iter()
            .map(|r| r.dashboard.name.as_str())
            .collect();
        assert_eq!(names, ["before", "agent", "mine"]);
        // A delete right after a save is still kept: it is the only copy left.
        data.dashboards.clear();
        push_revision(
            &mut data,
            dash("d", "live"),
            BY_USER,
            t0 + Duration::seconds(8),
        );
        assert_eq!(latest_deleted(&data)[0].dashboard.name, "live");
    }

    #[test]
    fn deleted_dashboards_expire_by_age_and_count() {
        let mut data = VaultData::default();
        let now = Utc::now();
        push_revision(
            &mut data,
            dash("old", "old"),
            BY_USER,
            now - Duration::days(40),
        );
        for n in 0..MAX_DELETED + 2 {
            let at = now - Duration::minutes(n as i64);
            push_revision(&mut data, dash(&format!("d{n}"), "x"), BY_USER, at);
        }
        prune_deleted(&mut data, now);
        let kept = latest_deleted(&data);
        assert_eq!(kept.len(), MAX_DELETED);
        assert_eq!(kept[0].dashboard_id, "d0", "most recently deleted first");
        assert!(kept.iter().all(|r| r.dashboard_id != "old"));
    }

    #[test]
    fn revision_history_trims_oldest_past_byte_budget() {
        let big_dash = |id: &str, name: &str| -> Dashboard {
            serde_json::from_value(json!({
                "id": id,
                "name": name,
                "widgets": [{
                    "id": "art",
                    "title": "Art",
                    "environment_ids": ["e1"],
                    "spec": {
                        "kind": "artifact",
                        "html": "x".repeat(400_000),
                        "datasets": []
                    }
                }],
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        let mut data = VaultData::default();
        let t0 = Utc::now();
        for n in 0..12 {
            push_revision(
                &mut data,
                big_dash(&format!("d{n}"), &format!("v{n}")),
                "agent",
                t0 + Duration::seconds(n),
            );
        }
        let total = serde_json::to_vec(&data.dashboard_revisions).unwrap().len();
        assert!(
            total <= MAX_REVISIONS_BYTES,
            "total revision bytes {total} must fit budget {MAX_REVISIONS_BYTES}"
        );
        assert!(
            data.dashboard_revisions.len() >= 8 && data.dashboard_revisions.len() < 12,
            "keeps newest revisions while dropping oldest: {}",
            data.dashboard_revisions.len()
        );
        assert_eq!(data.dashboard_revisions.last().unwrap().dashboard_id, "d11");
        assert!(
            data.dashboard_revisions
                .iter()
                .all(|r| r.dashboard_id != "d0")
        );
    }

    #[test]
    fn a_revision_over_the_byte_budget_alone_is_kept() {
        let mut huge = dash("big", "big");
        huge.name = "x".repeat(MAX_REVISIONS_BYTES + 1);
        let mut data = VaultData::default();
        let t0 = Utc::now();
        push_revision(&mut data, dash("other", "old"), "agent", t0);
        push_revision(&mut data, huge, BY_USER, t0 + Duration::seconds(1));
        assert_eq!(data.dashboard_revisions.len(), 1);
        assert_eq!(latest_deleted(&data)[0].dashboard_id, "big");
    }
}
