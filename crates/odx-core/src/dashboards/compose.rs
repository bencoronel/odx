//! What native widgets add over a plain run: parameters bound into domains, KPI comparisons,
//! computed table columns, pivots, text templates and the options of record parameters.
use super::{
    ArtifactDataset, DashboardWidget, ParamKind, ParamOption, PivotRow, WidgetEnvironment,
    WidgetRunData, WidgetRunResult, WidgetSpec,
    expr::Expr,
    params::ParamContext,
    run::{RunOutcome, aggregate_spec, extract_group_label, extract_number, group_key, read_call},
    template::Template,
};
use crate::{
    error::{OdxError, Result},
    execution::Core,
    tools::args::expand_domain_placeholders,
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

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
pub(super) fn with_columns(spec: &WidgetSpec, outcome: RunOutcome) -> RunOutcome {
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
        },
        ms,
    ) = outcome?
    else {
        return Err("unexpected table result".into());
    };
    let today = chrono::Local::now().date_naive();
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
    Ok((WidgetRunData::Table { rows, total_count }, ms))
}

type Cell = (String, Value, String, f64);
/// A pivot row while it fills: label, group key and (column, value) cells.
type Filling = (String, Value, Vec<(usize, f64)>);

/// A pivot from (row label, row key, column label, value) cells; the first `limit` rows stay.
fn build_pivot(cells: Vec<Cell>, limit: usize) -> WidgetRunData {
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Filling> = Vec::new();
    for (label, key, column, value) in cells {
        let c = match columns.iter().position(|x| *x == column) {
            Some(c) => c,
            None => {
                columns.push(column);
                columns.len() - 1
            }
        };
        if let Some(row) = rows.iter_mut().find(|r| r.0 == label) {
            row.2.push((c, value));
        } else if rows.len() < limit {
            rows.push((label, key, vec![(c, value)]));
        }
    }
    let mut column_totals = vec![0.0; columns.len()];
    let rows: Vec<PivotRow> = rows
        .into_iter()
        .map(|(label, key, values)| {
            let mut cells = vec![0.0; columns.len()];
            for (c, v) in values {
                cells[c] += v;
                column_totals[c] += v;
            }
            PivotRow {
                label,
                key,
                total: cells.iter().sum(),
                cells,
            }
        })
        .collect();
    let total = column_totals.iter().sum();
    WidgetRunData::Pivot {
        columns,
        rows,
        column_totals,
        total,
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
        columns: by, limit, ..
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
                        cells.push((label, row.key.clone(), column, *value));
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
    (Ok((build_pivot(cells, limit), duration_ms)), warnings)
}

impl Core {
    /// Runs a widget with the parameters bound; a KPI with `compare_param` also runs for the month before.
    pub(crate) async fn execute_bound(
        &self,
        widget: &DashboardWidget,
        envs: &[WidgetEnvironment],
        ctx: &ParamContext,
    ) -> WidgetRunResult {
        let mut res = self
            .execute_widget(&bind_widget(widget, ctx), envs, ctx)
            .await;
        if let WidgetSpec::Kpi {
            compare_param: Some(param),
            ..
        } = &widget.spec
            && let Some(before) = ctx.shifted(param, -1)
            && matches!(res.data, Some(WidgetRunData::Kpi { .. }))
        {
            let prev = self
                .execute_widget(&bind_widget(widget, &before), envs, &before)
                .await;
            if let (Some(WidgetRunData::Kpi { values }), Some(WidgetRunData::Kpi { values: old })) =
                (res.data.as_mut(), prev.data)
            {
                for v in values {
                    v.previous = old
                        .iter()
                        .find(|o| o.environment == v.environment)
                        .map(|o| o.value);
                }
            }
        }
        res
    }

    pub(super) async fn run_pivot(
        &self,
        environment_id: &str,
        spec: &WidgetSpec,
        now: DateTime<Utc>,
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
        kwargs.insert("domain".into(), expand_domain_placeholders(domain, now));
        kwargs.insert(
            "fields".into(),
            json!(agg.iter().map(|(e, _)| e.clone()).collect::<Vec<_>>()),
        );
        kwargs.insert("groupby".into(), json!(groupby));
        kwargs.insert("lazy".into(), json!(false));
        kwargs.insert("limit".into(), json!(MAX_PIVOT_GROUPS));
        let res = self
            .shell_call(read_call(
                environment_id,
                model,
                "read_group",
                Vec::new(),
                kwargs,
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
                let value = match &agg {
                    None => obj.get("__count").and_then(Value::as_f64).unwrap_or(0.0),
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
                )
            })
            .collect();
        Ok((build_pivot(cells, limit as usize), res.upstream_ms))
    }

    pub(super) async fn run_text(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        template: &str,
        ctx: &ParamContext,
        now: DateTime<Utc>,
    ) -> RunOutcome {
        let tpl = Template::parse(template)?;
        let (data, ms) = self.run_datasets(envs, datasets, now).await?;
        let data = Value::Object(data.into_iter().collect());
        let content = tpl.render(&data, ctx, chrono::Local::now().date_naive());
        Ok((WidgetRunData::Text { content }, ms))
    }

    /// Records a record parameter can take, by name search on its model and environment (read-only).
    pub async fn param_options(
        &self,
        dashboard_id: &str,
        param_id: &str,
        query: &str,
    ) -> Result<Vec<ParamOption>> {
        let (model, environment_id, domain) = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let param = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .and_then(|d| d.params.iter().find(|p| p.id == param_id))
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
            )
        };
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
    fn pivots_fill_missing_cells_and_total() {
        let cells = vec![
            ("User A".into(), json!(7), "Done".into(), 2.0),
            ("User A".into(), json!(7), "Open".into(), 1.0),
            ("User B".into(), json!(9), "Open".into(), 4.0),
            ("User C".into(), json!(3), "Open".into(), 5.0),
        ];
        let WidgetRunData::Pivot {
            columns,
            rows,
            column_totals,
            total,
        } = build_pivot(cells, 2)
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
}
