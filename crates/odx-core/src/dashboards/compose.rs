//! What native widgets add over a plain run: parameters bound into domains, KPI comparisons,
//! computed table columns, pivots, text templates and the options of record parameters.
use super::{
    ArtifactDataset, DashboardWidget, KpiAggregate, KpiValue, ParamKind, ParamOption, PivotRow,
    WidgetEnvironment, WidgetRunData, WidgetRunResult, WidgetSpec,
    expr::Expr,
    params::ParamContext,
    run::{
        DASHBOARD_POOL, RunOutcome, aggregate_spec, expand_dashboard_domain, extract_group_label,
        extract_number, group_key, read_call, read_call_as,
    },
    template::Template,
};
use crate::{
    clients::ClientIdentity,
    error::{OdxError, Result},
    execution::Core,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Read groups a pivot asks for at most.
const MAX_PIVOT_GROUPS: u32 = 2000;

/// The widget with the parameters' values in its domains.
fn bind_widget(widget: &DashboardWidget, ctx: &ParamContext) -> DashboardWidget {
    let mut bound = widget.clone();
    match &mut bound.spec {
        WidgetSpec::Kpi { domain, .. }
        | WidgetSpec::Table { domain, .. }
        | WidgetSpec::Chart { domain, .. }
        | WidgetSpec::Pivot { domain, .. } => *domain = ctx.bind_domain(domain),
        WidgetSpec::Text { datasets, .. } | WidgetSpec::Artifact { datasets, .. } => {
            for ds in datasets {
                ds.domain = ctx.bind_domain(&ds.domain);
            }
        }
        WidgetSpec::Markdown { .. } => {}
    }
    bound
}

/// Computed columns added to every table row, in order, so a column may use the ones before it.
pub(super) fn with_columns(
    spec: &WidgetSpec,
    outcome: RunOutcome,
    today: NaiveDate,
) -> RunOutcome {
    let WidgetSpec::Table { columns, .. } = spec else {
        return outcome;
    };
    if columns.is_empty() {
        return outcome;
    }
    let (
        WidgetRunData::Table {
            mut rows,
            total_count,
            columns: headers,
            totals,
        },
        ms,
    ) = outcome?
    else {
        return Err("unexpected table result".into());
    };
    let compiled: Vec<_> = columns
        .iter()
        .map(|c| {
            let tone = c.tone.as_deref().and_then(|t| Expr::parse(t).ok());
            (c.name.as_str(), Expr::parse(&c.expr).ok(), tone)
        })
        .collect();
    for row in &mut rows {
        let Some(obj) = row.as_object_mut() else {
            continue;
        };
        for (name, expr, tone) in &compiled {
            let value = expr.as_ref().map_or(Value::Null, |e| e.eval(obj, today));
            obj.insert((*name).to_owned(), value);
            if let Some(tone) = tone {
                let t = tone.eval(obj, today);
                obj.insert(format!("_tone:{name}"), t);
            }
        }
    }
    Ok((
        WidgetRunData::Table {
            rows,
            total_count,
            columns: headers,
            totals,
        },
        ms,
    ))
}

/// Each value's `target` (a number, or an expression over `value`, `previous` and `count`) and progress.
fn apply_target(target: &Value, values: &mut [KpiValue], today: NaiveDate) {
    let expr = target.as_str().and_then(|s| Expr::parse(s).ok());
    // A goal set from the period before has none when there is no period before (null reads as 0).
    let needs_previous = expr.as_ref().is_some_and(|e| e.references_field("previous"));
    for v in values {
        let goal = match (target.as_f64(), &expr) {
            (Some(n), _) => Some(n),
            (None, Some(_)) if needs_previous && v.previous.is_none() => None,
            (None, Some(e)) => {
                let mut row = Map::new();
                row.insert("value".into(), json!(v.value));
                row.insert("count".into(), json!(v.count));
                row.insert("previous".into(), json!(v.previous));
                e.eval(&row, today).as_f64()
            }
            (None, None) => None,
        }
        .filter(|g| g.is_finite());
        v.target = goal;
        v.progress = goal.filter(|g| *g != 0.0).map(|g| v.value / g);
    }
}

/// A pivot cell: row label, row key, column label, value and the records behind it.
type Cell = (String, Value, String, f64, u64);
/// A pivot row while it fills: label, group key and (column, value, count) cells.
type Filling = (String, Value, Vec<(usize, f64, u64)>);

/// A pivot from cells; rows are told apart by label and key, the first `limit` stay. With `avg`
/// values are averages: cells and totals weigh them by their records instead of adding them.
fn build_pivot(cells: Vec<Cell>, limit: usize, avg: bool) -> WidgetRunData {
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Filling> = Vec::new();
    for (label, key, column, value, count) in cells {
        let c = match columns.iter().position(|x| *x == column) {
            Some(c) => c,
            None => {
                columns.push(column);
                columns.len() - 1
            }
        };
        if let Some(row) = rows.iter_mut().find(|r| r.0 == label && r.1 == key) {
            row.2.push((c, value, count));
        } else if rows.len() < limit {
            rows.push((label, key, vec![(c, value, count)]));
        }
    }
    // (sum, records) per cell; an average adds value × records.
    let add = |acc: &mut (f64, u64), v: f64, n: u64| {
        acc.0 += if avg { v * n as f64 } else { v };
        acc.1 += n;
    };
    let value = |(sum, n): (f64, u64)| match (avg, n) {
        (false, _) => sum,
        (true, 0) => 0.0,
        (true, n) => sum / n as f64,
    };
    let mut column_acc = vec![(0.0, 0u64); columns.len()];
    let mut total_acc = (0.0, 0u64);
    let rows: Vec<PivotRow> = rows
        .into_iter()
        .map(|(label, key, values)| {
            let mut acc = vec![(0.0, 0u64); columns.len()];
            let mut row_acc = (0.0, 0u64);
            for (c, v, n) in values {
                add(&mut acc[c], v, n);
                add(&mut column_acc[c], v, n);
                add(&mut row_acc, v, n);
                add(&mut total_acc, v, n);
            }
            PivotRow {
                label,
                key,
                total: value(row_acc),
                cells: acc.iter().map(|a| value(*a)).collect(),
                counts: acc.iter().map(|a| a.1).collect(),
            }
        })
        .collect();
    WidgetRunData::Pivot {
        columns,
        rows,
        column_totals: column_acc.into_iter().map(value).collect(),
        total: value(total_acc),
    }
}

/// Folds per-environment pivots: with no column groupby the environments are the columns,
/// otherwise each row says its environment.
pub(super) fn merge_pivots(
    spec: &WidgetSpec,
    envs: &[WidgetEnvironment],
    runs: Vec<RunOutcome>,
) -> (RunOutcome, Vec<String>) {
    let WidgetSpec::Pivot {
        columns: by,
        limit,
        measure,
        ..
    } = spec
    else {
        return (Err("unexpected pivot".into()), Vec::new());
    };
    let compare = envs.len() > 1;
    let mut warnings = Vec::new();
    let mut cells = Vec::new();
    let mut duration_ms = 0u64;
    let mut answered = false;
    for (env, run) in envs.iter().zip(runs) {
        match run {
            Ok((WidgetRunData::Pivot { columns, rows, .. }, ms)) => {
                answered = true;
                duration_ms = duration_ms.max(ms);
                for row in rows {
                    for (c, value) in row.cells.iter().enumerate() {
                        let (label, column) = match (compare, by.trim().is_empty()) {
                            (true, true) => (row.label.clone(), env.name.clone()),
                            (true, false) => {
                                (format!("{} · {}", env.name, row.label), columns[c].clone())
                            }
                            (false, _) => (row.label.clone(), columns[c].clone()),
                        };
                        let count = row.counts.get(c).copied().unwrap_or(0);
                        cells.push((label, row.key.clone(), column, *value, count));
                    }
                }
            }
            Ok(_) => warnings.push(format!("{}: unexpected result", env.name)),
            Err(e) if compare => warnings.push(format!("{}: {e}", env.name)),
            Err(e) => warnings.push(e),
        }
    }
    if !answered {
        return (Err(warnings.join("; ")), Vec::new());
    }
    let limit = *limit as usize
        * if compare && !by.trim().is_empty() {
            envs.len()
        } else {
            1
        };
    let avg = matches!(measure, KpiAggregate::Avg { .. });
    (Ok((build_pivot(cells, limit, avg), duration_ms)), warnings)
}

impl Core {
    /// Runs a widget with the parameters bound; a KPI with `compare_param` also runs, at the same
    /// time, for the period before.
    pub(crate) async fn execute_bound(
        &self,
        widget: &DashboardWidget,
        envs: &[WidgetEnvironment],
        ctx: &ParamContext,
        offset: u32,
        client: Option<&ClientIdentity>,
    ) -> WidgetRunResult {
        let before = match &widget.spec {
            WidgetSpec::Kpi {
                compare_param: Some(param),
                ..
            } => ctx.previous(param),
            _ => None,
        };
        let pool = tokio::sync::Semaphore::new(DASHBOARD_POOL);
        let bound = bind_widget(widget, ctx);
        let current = self.execute_widget(&bound, envs, ctx, offset, client, &pool);
        let mut res = match &before {
            None => current.await,
            Some(before) => {
                // The period before needs only its values.
                let mut plain = bind_widget(widget, before);
                if let WidgetSpec::Kpi { sparkline, .. } = &mut plain.spec {
                    *sparkline = None;
                }
                let (mut res, prev) = tokio::join!(
                    current,
                    self.execute_widget(&plain, envs, before, 0, client, &pool)
                );
                for w in prev.warnings {
                    res.warnings.push(format!("previous period: {w}"));
                }
                if let Some(err) = prev.error {
                    res.warnings.push(format!("previous period: {err}"));
                }
                if let (
                    Some(WidgetRunData::Kpi { values }),
                    Some(WidgetRunData::Kpi { values: old }),
                ) = (res.data.as_mut(), prev.data)
                {
                    for v in values {
                        v.previous = old
                            .iter()
                            .find(|o| o.environment == v.environment)
                            .map(|o| o.value);
                    }
                }
                res
            }
        };
        if let WidgetSpec::Kpi {
            target: Some(target),
            ..
        } = &widget.spec
            && let Some(WidgetRunData::Kpi { values }) = res.data.as_mut()
        {
            apply_target(target, values, ctx.today());
        }
        res
    }

    pub(super) async fn run_pivot(
        &self,
        environment_id: &str,
        spec: &WidgetSpec,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> RunOutcome {
        let WidgetSpec::Pivot {
            model,
            domain,
            rows,
            columns,
            measure,
            limit,
        } = spec
        else {
            return Err("unexpected pivot".into());
        };
        let limit = *limit;
        let (rows, columns) = (rows.trim(), columns.trim());
        let agg = aggregate_spec(measure);
        let groupby: Vec<&str> = std::iter::once(rows)
            .chain((!columns.is_empty()).then_some(columns))
            .collect();
        let mut kwargs = Map::new();
        kwargs.insert(
            "domain".into(),
            expand_dashboard_domain(domain, today, now),
        );
        kwargs.insert(
            "fields".into(),
            json!(agg.iter().map(|(e, _)| e.clone()).collect::<Vec<_>>()),
        );
        kwargs.insert("groupby".into(), json!(groupby));
        kwargs.insert("lazy".into(), json!(false));
        kwargs.insert("limit".into(), json!(MAX_PIVOT_GROUPS));
        let res = self
            .shell_call(read_call_as(
                environment_id,
                model,
                "read_group",
                Vec::new(),
                kwargs,
                client,
            ))
            .await
            .map_err(|e| e.message)?;
        let cells = res
            .data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .map(|obj| {
                let count = obj.get("__count").and_then(Value::as_u64).unwrap_or(0);
                let value = match &agg {
                    None => count as f64,
                    Some((_, field)) => extract_number(obj, field),
                };
                let column = if columns.is_empty() {
                    String::new()
                } else {
                    extract_group_label(obj.get(columns))
                };
                (
                    extract_group_label(obj.get(rows)),
                    group_key(obj.get(rows)),
                    column,
                    value,
                    count,
                )
            })
            .collect();
        let avg = matches!(measure, KpiAggregate::Avg { .. });
        Ok((build_pivot(cells, limit as usize, avg), res.upstream_ms))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_text(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        template: &str,
        ctx: &ParamContext,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> (RunOutcome, Vec<String>) {
        let tpl = match Template::parse(template) {
            Ok(t) => t,
            Err(e) => return (Err(e), Vec::new()),
        };
        match self
            .run_datasets(envs, datasets, ctx.today(), now, client, pool)
            .await
        {
            Ok((data, ms, warnings)) => {
                let data = Value::Object(data.into_iter().collect());
                let content = tpl.render(&data, ctx, ctx.today());
                (Ok((WidgetRunData::Text { content }, ms)), warnings)
            }
            Err(e) => (Err(e), Vec::new()),
        }
    }

    /// Records a record parameter can take, by name search on its model and environment (read-only).
    pub async fn param_options(
        &self,
        dashboard_id: &str,
        param_id: &str,
        query: &str,
    ) -> Result<Vec<ParamOption>> {
        self.param_options_with_params(dashboard_id, param_id, query, &BTreeMap::new())
            .await
    }

    /// Records a record parameter can take, expanding date placeholders and binding provided
    /// parameters for cascading filters.
    pub async fn param_options_with_params(
        &self,
        dashboard_id: &str,
        param_id: &str,
        query: &str,
        params: &BTreeMap<String, Value>,
    ) -> Result<Vec<ParamOption>> {
        let (model, environment_id, domain, param_defs) = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let dash = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .ok_or_else(|| OdxError::Invalid("parameter not found".into()))?;
            let param = dash
                .params
                .iter()
                .find(|p| p.id == param_id)
                .ok_or_else(|| OdxError::Invalid("parameter not found".into()))?;
            let ParamKind::Record {
                model,
                environment_id,
                domain,
                ..
            } = &param.kind
            else {
                return Err(OdxError::Invalid(
                    "only record parameters search options".into(),
                ));
            };
            (
                model.clone(),
                data.environment(environment_id)?.id.clone(),
                domain.clone(),
                dash.params.clone(),
            )
        };
        let today = chrono::Local::now().date_naive();
        let now = Utc::now();
        let ctx = ParamContext::new(&param_defs, params, today);
        let domain = expand_dashboard_domain(&ctx.bind_domain(&domain), today, now);
        let query: String = query.chars().take(100).collect();
        let res = self
            .shell_call(read_call(
                &environment_id,
                &model,
                "name_search",
                vec![json!(query), domain, json!("ilike"), json!(50)],
                Map::new(),
            ))
            .await
            .map_err(|e| OdxError::Invalid(e.message))?;
        Ok(res
            .data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pair| {
                let pair = pair.as_array()?;
                Some(ParamOption {
                    value: pair.first()?.to_string(),
                    label: pair.get(1)?.as_str()?.to_owned(),
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kpi_targets_take_numbers_or_expressions() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let kpi = |value: f64, previous: Option<f64>| KpiValue {
            value,
            previous,
            ..KpiValue::default()
        };
        let mut values = vec![kpi(50.0, Some(100.0)), kpi(5.0, None)];
        apply_target(&json!("previous * 1.1"), &mut values, today);
        assert!((values[0].target.unwrap() - 110.0).abs() < 1e-9);
        assert!((values[0].progress.unwrap() - 50.0 / 110.0).abs() < 1e-9);
        assert_eq!(values[1].target, None, "no previous: no goal");
        apply_target(&json!(0), &mut values, today);
        assert_eq!((values[1].target, values[1].progress), (Some(0.0), None));
        apply_target(&json!(20), &mut values, today);
        assert_eq!(values[1].progress, Some(0.25));

        // Substring "previous" inside another identifier or string literal does not suppress target.
        let mut no_prev = vec![kpi(25.0, None)];
        apply_target(&json!("if(previous_goal > 0, previous_goal, 50)"), &mut no_prev, today);
        assert_eq!(no_prev[0].target, Some(50.0));
        let mut str_lit = vec![kpi(25.0, None)];
        apply_target(&json!("if('previous' == 'x', 10, 100)"), &mut str_lit, today);
        assert_eq!(str_lit[0].target, Some(100.0));
    }

    #[test]
    fn pivots_fill_missing_cells_and_total() {
        let cells = vec![
            ("User A".into(), json!(7), "Done".into(), 2.0, 2),
            ("User A".into(), json!(7), "Open".into(), 1.0, 1),
            ("User B".into(), json!(9), "Open".into(), 4.0, 4),
            ("User C".into(), json!(3), "Open".into(), 5.0, 5),
        ];
        let WidgetRunData::Pivot {
            columns,
            rows,
            column_totals,
            total,
        } = build_pivot(cells, 2, false)
        else {
            panic!()
        };
        assert_eq!(columns, ["Done", "Open"]);
        assert_eq!(rows.len(), 2, "limit keeps the first rows");
        assert_eq!(rows[1].cells, [0.0, 4.0]);
        assert_eq!(rows[0].total, 3.0);
        assert_eq!(column_totals, [2.0, 5.0]);
        assert_eq!(total, 7.0);
    }

    #[test]
    fn pivot_averages_weigh_by_records_and_rows_keep_their_keys() {
        // Two different users share a name; averages of 10 over 1 record and 40 over 3.
        let cells = vec![
            ("Ana".into(), json!(1), "Open".into(), 10.0, 1),
            ("Ana".into(), json!(2), "Open".into(), 40.0, 3),
            ("Ana".into(), json!(2), "Done".into(), 0.0, 0),
        ];
        let WidgetRunData::Pivot {
            rows,
            column_totals,
            total,
            ..
        } = build_pivot(cells, 10, true)
        else {
            panic!()
        };
        assert_eq!(rows.len(), 2, "same label, different key: two rows");
        assert_eq!(rows[1].cells, [40.0, 0.0]);
        assert_eq!(rows[1].total, 40.0);
        assert_eq!(column_totals, [32.5, 0.0]);
        assert_eq!(total, 32.5);
    }
}
