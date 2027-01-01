//! Scheduled monitors: a dashboard's monitor widget run on its environments, and the alerts its results raise.
use super::{
    Dashboard, DashboardWidget, ParamContext, WidgetEnvironment, WidgetRunData,
    run::{DASHBOARD_POOL, join_all, read_call},
};
use crate::{error::Result, execution::Core};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use std::collections::HashMap;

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

#[derive(Debug, Clone, Serialize)]
pub struct ViewAlert {
    pub view_id: String,
    pub view_name: String,
    pub environment_id: String,
    pub environment_name: String,
    pub count: u64,
    pub error: Option<String>,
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
    /// Run all enabled scheduled dashboards/views that are due, persist summaries, and return triggered alerts.
    pub async fn run_due_views(&self) -> Result<Vec<ViewAlert>> {
        let now = Utc::now();
        let due: Vec<(Dashboard, Vec<(String, String)>)> = {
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

        // One monitor at a time in each environment, a few environments at once. Each turn keeps the
        // error of an environment that did not answer, so its other monitors do not wait for it too.
        let turns: HashMap<&str, tokio::sync::Mutex<Option<String>>> = due
            .iter()
            .flat_map(|(_, targets)| targets)
            .map(|(id, _)| (id.as_str(), Default::default()))
            .collect();
        let pool = tokio::sync::Semaphore::new(DASHBOARD_POOL);
        let runs = due.iter().map(|(dash, targets)| {
            let (turns, pool) = (&turns, &pool);
            async move {
                let (Some(sched), Some(widget)) = (&dash.schedule, dash.monitor_widget()) else {
                    return Vec::new();
                };
                let runs = targets.iter().map(|(id, name)| async move {
                    let env = WidgetEnvironment {
                        id: id.clone(),
                        name: name.clone(),
                    };
                    let mut silent = match turns.get(id.as_str()) {
                        Some(turn) => Some(turn.lock().await),
                        None => None,
                    };
                    let known = silent.as_deref().cloned().flatten();
                    if let Some(error) = known {
                        return failed_run(&env, sched, Utc::now(), 0, error);
                    }
                    let _slot = pool.acquire().await;
                    let started = std::time::Instant::now();
                    let summary = self.run_monitor(dash, sched, widget, env).await;
                    // One heavy query can time out too: only an environment that answers nothing is given up.
                    if let (Some(silent), Some(error)) = (silent.as_deref_mut(), &summary.error)
                        && started.elapsed() >= SLOW_FAILURE
                        && !self.answers(id).await
                    {
                        *silent = Some(error.clone());
                    }
                    summary
                });
                let summaries = join_all(runs.collect()).await;
                let alerts: Vec<ViewAlert> = summaries
                    .iter()
                    .filter(|run| run.triggered)
                    .map(|run| ViewAlert {
                        view_id: dash.id.clone(),
                        view_name: dash.name.clone(),
                        environment_id: run.environment_id.clone(),
                        environment_name: run.environment_name.clone(),
                        count: run.count,
                        error: run.error.clone(),
                    })
                    .collect();
                let mut s = self.inner.lock().await;
                if let Ok(v) = s.vault_mut()
                    && let Err(error) = v.record_monitor_run(&dash.id, now, summaries)
                {
                    crate::log(format_args!(
                        "the results of monitor {} were not saved: {error}",
                        dash.id
                    ));
                }
                alerts
            }
        });
        Ok(join_all(runs.collect())
            .await
            .into_iter()
            .flatten()
            .collect())
    }

    /// Whether the environment answers a minimal read, or at least fails fast: a slow failure (timeout,
    /// network, gateway) is one its other monitors would wait for too.
    async fn answers(&self, environment_id: &str) -> bool {
        let read = read_call(
            environment_id,
            "res.users",
            "search_count",
            vec![json!([["id", "=", 1]])],
            Map::new(),
        );
        let started = std::time::Instant::now();
        let failed = match self.shell_call(read).await {
            Ok(_) => false,
            // A rule blocked the read here, which says nothing about the server.
            Err(error) if error.ui_code == Some("app.rule_denied") => {
                self.server_version(environment_id).await.is_err()
            }
            Err(_) => true,
        };
        !failed || started.elapsed() < SLOW_FAILURE
    }

    async fn run_monitor(
        &self,
        dash: &Dashboard,
        sched: &ViewSchedule,
        widget: &DashboardWidget,
        env: WidgetEnvironment,
    ) -> ViewRunSummary {
        let ctx = ParamContext::new(
            &dash.params,
            &std::collections::BTreeMap::new(),
            chrono::Local::now().date_naive(),
        );
        let run = self
            .execute_bound(widget, std::slice::from_ref(&env), &ctx, 0, None)
            .await;
        if let Some(error) = run.error {
            return failed_run(&env, sched, run.at, run.duration_ms, error);
        }
        let prev = previous_count(sched, &env.id);
        let (count, triggered) = match run.data {
            Some(
                WidgetRunData::Table { total_count, .. } | WidgetRunData::Chart { total_count, .. },
            ) => (
                total_count,
                should_alert(&sched.alert_on, total_count, prev),
            ),
            Some(WidgetRunData::Kpi { values }) => {
                let val = values.first().map_or(0.0, |v| v.value);
                let count = kpi_metric_count(val);
                (
                    count,
                    should_alert_metric(&sched.alert_on, val, count, prev),
                )
            }
            _ => (0, should_alert(&sched.alert_on, 0, prev)),
        };
        ViewRunSummary {
            environment_id: env.id,
            environment_name: env.name,
            at: run.at,
            count,
            triggered,
            error: None,
            previous_count: None,
            duration_ms: run.duration_ms,
        }
    }
}

/// A failure slower than this may be a timeout: the shortest one Settings allows.
const SLOW_FAILURE: std::time::Duration = std::time::Duration::from_secs(5);

/// The last count the monitor got from an environment, through any failed runs since.
fn previous_count(sched: &ViewSchedule, environment_id: &str) -> Option<u64> {
    let run = sched
        .last_runs
        .iter()
        .find(|r| r.environment_id == environment_id)?;
    match run.error {
        None => Some(run.count),
        Some(_) => run.previous_count,
    }
}

fn failed_run(
    env: &WidgetEnvironment,
    sched: &ViewSchedule,
    at: DateTime<Utc>,
    duration_ms: u64,
    error: String,
) -> ViewRunSummary {
    ViewRunSummary {
        environment_id: env.id.clone(),
        environment_name: env.name.clone(),
        at,
        count: 0,
        triggered: true,
        error: Some(error),
        previous_count: previous_count(sched, &env.id),
        duration_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
