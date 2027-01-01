//! Scheduled monitors: a dashboard's monitor widget run on its environments, and the alerts its results raise.
use super::{Dashboard, ParamContext, WidgetEnvironment, WidgetRunData};
use crate::{error::Result, execution::Core};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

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
                let env = WidgetEnvironment {
                    id: env_id.clone(),
                    name: env_name.clone(),
                };
                let ctx = ParamContext::new(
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
                        Some(WidgetRunData::Table { total_count, .. }) => (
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
                        Some(WidgetRunData::Chart { total_count, .. }) => (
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
