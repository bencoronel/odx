use super::params::ParamContext;
use super::{
    ArtifactDataset, ArtifactDatasetKind, ArtifactQuery, ChartPoint, DashboardRunResult,
    DashboardWidget, KpiAggregate, KpiValue, MAX_ARTIFACT_QUERY_OFFSET, WidgetEnvironment,
    WidgetRunData, WidgetRunResult, WidgetSpec,
};
use crate::{
    error::{OdxError, Result},
    execution::Core,
    output::ToolError,
    shell::{ShellCall, ShellResult},
    tools::args::expand_domain_placeholders,
};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, future::Future, task::Poll};

pub(super) type RunOutcome = std::result::Result<(WidgetRunData, u64), String>;

struct ChartQuery<'a> {
    model: &'a str,
    domain: &'a Value,
    groupby: &'a str,
    measure: &'a KpiAggregate,
    limit: u32,
    order: Option<&'a str>,
    series: Option<&'a str>,
    /// Count the records when the groups are cut at `limit`, for `total_count`.
    count: bool,
}

/// Widgets `run_dashboard` runs at once, so a big dashboard stays within each environment's queue
/// (a widget makes up to four calls at a time).
const DASHBOARD_POOL: usize = 4;
/// Groups a KPI sparkline shows.
const SPARKLINE_POINTS: u32 = 30;

/// A search_read with nested field paths, shared by Table widgets, artifact datasets and legacy saved views.
pub(crate) struct TableQuery<'a> {
    pub(crate) model: &'a str,
    pub(crate) domain: &'a Value,
    pub(crate) fields: &'a [String],
    pub(crate) order: Option<&'a str>,
    pub(crate) limit: u32,
    pub(crate) offset: u32,
}

pub(crate) struct TableRows {
    pub(crate) rows: Vec<Value>,
    pub(crate) total_count: u64,
    pub(crate) duration_ms: u64,
}

/// A read-only call made by the desktop itself (no client grant applies).
pub(super) fn read_call(
    environment_id: &str,
    model: &str,
    method: &str,
    args: Vec<Value>,
    kwargs: Map<String, Value>,
) -> ShellCall {
    ShellCall {
        environment_id: environment_id.to_owned(),
        model: model.to_owned(),
        method: method.into(),
        args,
        kwargs,
        context: Map::new(),
        confirmed: false,
        client_id: None,
        client_revision: None,
    }
}

/// Poll all futures concurrently on the current task, keeping input order.
pub(super) async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (fut, out) in futures.iter_mut().zip(outputs.iter_mut()) {
            if out.is_none() {
                match fut.as_mut().poll(cx) {
                    Poll::Ready(value) => *out = Some(value),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

pub(super) fn aggregate_spec(agg: &KpiAggregate) -> Option<(String, String)> {
    match agg {
        KpiAggregate::Count => None,
        KpiAggregate::Sum { field } => Some((format!("{field}:sum"), field.clone())),
        KpiAggregate::Avg { field } => Some((format!("{field}:avg"), field.clone())),
    }
}

/// The raw value of a group (a record id for a many2one), for click actions.
pub(super) fn group_key(val: Option<&Value>) -> Value {
    match val {
        None | Some(Value::Bool(false)) => Value::Null,
        Some(Value::Array(pair)) if pair.len() == 2 && pair[0].is_number() => pair[0].clone(),
        Some(other) => other.clone(),
    }
}

pub(super) fn extract_group_label(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) | Some(Value::Bool(false)) => "—".into(),
        Some(Value::Bool(true)) => "true".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(arr)) => {
            if arr.len() == 2
                && let Some(label) = arr[1].as_str()
            {
                return label.to_owned();
            }
            serde_json::to_string(arr).unwrap_or_default()
        }
        Some(other) => other.to_string(),
    }
}

/// A search_count sent alongside the read: its count, or `fallback` when it failed. The calls ran
/// concurrently, so the read took the longer of both.
fn counted(res: std::result::Result<ShellResult, ToolError>, fallback: u64, ms: &mut u64) -> u64 {
    match res {
        Ok(c) => {
            *ms = (*ms).max(c.upstream_ms);
            c.data.as_u64().unwrap_or(fallback)
        }
        Err(_) => fallback,
    }
}

fn extract_group_count(obj: &Map<String, Value>, groupby: &str) -> u64 {
    let base = groupby.split(':').next().unwrap_or(groupby);
    let key = format!("{base}_count");
    obj.get(&key)
        .or_else(|| obj.get("__count"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// Keeps the points of the first `limit` labels (told apart by group key), each with all its series.
fn keep_first_labels(points: &mut Vec<ChartPoint>, limit: usize) {
    let mut seen: Vec<Option<Value>> = Vec::new();
    points.retain(|p| {
        if seen.contains(&p.key) {
            return true;
        }
        let room = seen.len() < limit;
        if room {
            seen.push(p.key.clone());
        }
        room
    });
}

pub(super) fn extract_number(obj: &Map<String, Value>, field: &str) -> f64 {
    obj.get(field)
        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)))
        .unwrap_or(0.0)
}

impl WidgetRunResult {
    fn failed(
        widget: &DashboardWidget,
        environments: Vec<WidgetEnvironment>,
        error: String,
    ) -> Self {
        Self {
            widget_id: widget.id.clone(),
            environments,
            params: Vec::new(),
            warnings: Vec::new(),
            data: None,
            error: Some(error),
            duration_ms: 0,
            at: Utc::now(),
        }
    }
}

/// Environment names by id, to resolve what widgets reference.
pub(super) fn environment_names(data: &crate::config::VaultData) -> BTreeMap<String, String> {
    data.environments
        .iter()
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect()
}

/// The widget's environments that still exist, in its order, and a warning for each one that doesn't.
pub(super) fn widget_environments(
    widget: &DashboardWidget,
    names: &BTreeMap<String, String>,
) -> (Vec<WidgetEnvironment>, Vec<String>) {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for id in &widget.environment_ids {
        match names.get(id) {
            Some(name) => found.push(WidgetEnvironment {
                id: id.clone(),
                name: name.clone(),
            }),
            None => missing.push(format!("{id}: environment not found")),
        }
    }
    (found, missing)
}

/// Marks one environment's data so merged results stay attributable.
fn tag_environment(
    data: WidgetRunData,
    env: &str,
    compare: bool,
    by_environment: bool,
) -> WidgetRunData {
    match data {
        WidgetRunData::Kpi { mut values } => {
            for v in &mut values {
                v.environment = env.to_owned();
            }
            WidgetRunData::Kpi { values }
        }
        WidgetRunData::Table {
            mut rows,
            total_count,
            columns,
            totals,
        } if compare => {
            for row in &mut rows {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("_environment".into(), Value::String(env.to_owned()));
                }
            }
            WidgetRunData::Table {
                rows,
                total_count,
                columns,
                totals,
            }
        }
        WidgetRunData::Chart {
            mut points,
            total_count,
        } => {
            for p in &mut points {
                if by_environment {
                    p.label = env.to_owned();
                } else if compare {
                    p.series = Some(match p.series.take() {
                        Some(series) => format!("{env} · {series}"),
                        None => env.to_owned(),
                    });
                }
            }
            WidgetRunData::Chart {
                points,
                total_count,
            }
        }
        other => other,
    }
}

/// Folds per-environment runs into one result; environments that failed while others answered
/// become warnings.
fn merge_runs(
    spec: &WidgetSpec,
    envs: &[WidgetEnvironment],
    runs: Vec<RunOutcome>,
) -> (RunOutcome, Vec<String>) {
    let compare = envs.len() > 1;
    let by_environment =
        matches!(spec, WidgetSpec::Chart { groupby, .. } if groupby.trim().is_empty());
    let mut errors = Vec::new();
    let mut merged: Option<WidgetRunData> = None;
    let mut duration_ms = 0u64;
    for (env, run) in envs.iter().zip(runs) {
        let (data, ms) = match run {
            Ok(ok) => ok,
            Err(e) if compare => {
                errors.push(format!("{}: {e}", env.name));
                continue;
            }
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        // The environments ran concurrently.
        duration_ms = duration_ms.max(ms);
        let data = tag_environment(data, &env.name, compare, by_environment);
        merged = Some(match (merged, data) {
            (None, data) => data,
            (Some(WidgetRunData::Kpi { mut values }), WidgetRunData::Kpi { values: more }) => {
                values.extend(more);
                WidgetRunData::Kpi { values }
            }
            (
                Some(WidgetRunData::Table {
                    mut rows,
                    total_count,
                    columns,
                    totals,
                }),
                WidgetRunData::Table {
                    rows: more,
                    total_count: more_count,
                    columns: more_columns,
                    totals: more_totals,
                },
            ) => {
                rows.extend(more);
                // Totals add up across environments; one that could not sum leaves the field out.
                let totals = match (totals, more_totals) {
                    (Some(mut a), Some(b)) => {
                        a.retain(|k, _| b.contains_key(k));
                        for (k, v) in &mut a {
                            *v += b[k];
                        }
                        Some(a)
                    }
                    (a, b) => a.or(b),
                };
                WidgetRunData::Table {
                    rows,
                    total_count: total_count.saturating_add(more_count),
                    columns: if columns.is_empty() { more_columns } else { columns },
                    totals,
                }
            }
            (
                Some(WidgetRunData::Chart {
                    mut points,
                    total_count,
                }),
                WidgetRunData::Chart {
                    points: more,
                    total_count: more_count,
                },
            ) => {
                points.extend(more);
                WidgetRunData::Chart {
                    points,
                    total_count: total_count.saturating_add(more_count),
                }
            }
            (Some(prev), _) => prev,
        });
    }
    match merged {
        Some(data) => (Ok((data, duration_ms)), errors),
        None => (Err(errors.join("; ")), Vec::new()),
    }
}

impl Core {
    /// Execute a single widget on its own environments, returning isolated data or error. `offset`
    /// pages a table (the rows after the first `offset`); other widgets ignore it.
    pub async fn run_dashboard_widget(
        &self,
        dashboard_id: &str,
        widget_id: &str,
        params: &BTreeMap<String, Value>,
        offset: u32,
    ) -> Result<WidgetRunResult> {
        if offset > MAX_ARTIFACT_QUERY_OFFSET {
            return Err(OdxError::Invalid("offset is limited to 100000".into()));
        }
        let (widget, names, ctx, used) = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let dashboard = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .ok_or_else(|| OdxError::Invalid("dashboard not found".into()))?;
            let widget = dashboard
                .widgets
                .iter()
                .find(|w| w.id == widget_id)
                .cloned()
                .ok_or_else(|| OdxError::Invalid("widget not found".into()))?;
            let ctx =
                ParamContext::new(&dashboard.params, params, chrono::Local::now().date_naive());
            let used = super::params::used_params(&widget.spec, &dashboard.params);
            (widget, environment_names(data), ctx, used)
        };
        let (envs, missing) = widget_environments(&widget, &names);
        let mut res = self.execute_bound(&widget, &envs, &ctx, offset).await;
        res.warnings.splice(0..0, missing);
        res.params = used;
        Ok(res)
    }

    /// Execute every widget in a dashboard, a few at a time, each on its own environments.
    pub async fn run_dashboard(
        &self,
        dashboard_id: &str,
        params: &BTreeMap<String, Value>,
    ) -> Result<DashboardRunResult> {
        let (dashboard, names) = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let dashboard = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .cloned()
                .ok_or_else(|| OdxError::Invalid("dashboard not found".into()))?;
            (dashboard, environment_names(data))
        };
        let started = std::time::Instant::now();
        let now = Utc::now();
        let ctx = ParamContext::new(&dashboard.params, params, chrono::Local::now().date_naive());
        let ctx = &ctx;
        let pool = tokio::sync::Semaphore::new(DASHBOARD_POOL);
        let pool = &pool;
        let defs = &dashboard.params;
        let runs = dashboard.widgets.iter().map(|widget| {
            let (envs, missing) = widget_environments(widget, &names);
            async move {
                // The semaphore is never closed, so acquiring only waits.
                let _slot = pool.acquire().await.ok();
                let mut res = self.execute_bound(widget, &envs, ctx, 0).await;
                res.warnings.splice(0..0, missing);
                res.params = super::params::used_params(&widget.spec, defs);
                res
            }
        });
        let widgets = join_all(runs.collect()).await;
        Ok(DashboardRunResult {
            dashboard_id: dashboard.id,
            widgets,
            duration_ms: started.elapsed().as_millis() as u64,
            at: now,
        })
    }

    /// Runs a widget on each of `envs` concurrently and merges the answers.
    pub(super) async fn execute_widget(
        &self,
        widget: &DashboardWidget,
        envs: &[WidgetEnvironment],
        ctx: &ParamContext,
        offset: u32,
    ) -> WidgetRunResult {
        let now = Utc::now();
        if let WidgetSpec::Markdown { content, .. } = &widget.spec {
            return WidgetRunResult {
                widget_id: widget.id.clone(),
                environments: Vec::new(),
                params: Vec::new(),
                warnings: Vec::new(),
                data: Some(WidgetRunData::Markdown {
                    content: content.clone(),
                }),
                error: None,
                duration_ms: 0,
                at: now,
            };
        }
        if envs.is_empty() {
            return WidgetRunResult::failed(
                widget,
                Vec::new(),
                "this widget reads no environment; edit it and pick at least one".into(),
            );
        }
        let (outcome, warnings) = match &widget.spec {
            WidgetSpec::Artifact { datasets, html, .. } => (
                self.run_artifact(envs, datasets, html, now).await,
                Vec::new(),
            ),
            WidgetSpec::Text { template, datasets } => (
                self.run_text(envs, datasets, template, ctx, now).await,
                Vec::new(),
            ),
            spec => {
                let runs = envs
                    .iter()
                    .map(|env| self.execute_on(spec, &env.id, now, offset))
                    .collect();
                let runs = join_all(runs).await;
                let (outcome, warnings) = if matches!(spec, WidgetSpec::Pivot { .. }) {
                    super::compose::merge_pivots(spec, envs, runs)
                } else {
                    merge_runs(spec, envs, runs)
                };
                (super::compose::with_columns(spec, outcome), warnings)
            }
        };
        let (data, error, duration_ms) = match outcome {
            Ok((data, ms)) => (Some(data), None, ms),
            Err(err) => (None, Some(err), 0),
        };
        WidgetRunResult {
            widget_id: widget.id.clone(),
            environments: envs.to_vec(),
            params: Vec::new(),
            warnings,
            data,
            error,
            duration_ms,
            at: now,
        }
    }

    /// One KPI, table or chart on one environment.
    async fn execute_on(
        &self,
        spec: &WidgetSpec,
        environment_id: &str,
        now: DateTime<Utc>,
        offset: u32,
    ) -> RunOutcome {
        match spec {
            WidgetSpec::Kpi {
                model,
                domain,
                aggregate,
                sparkline,
                ..
            } => {
                let trend = async {
                    let line = sparkline.as_ref()?;
                    let groupby = format!("{}:{}", line.field, line.granularity);
                    let order = format!("{} desc", line.field);
                    let q = ChartQuery {
                        model,
                        domain,
                        groupby: &groupby,
                        measure: aggregate,
                        limit: SPARKLINE_POINTS,
                        order: Some(&order),
                        series: None,
                        count: false,
                    };
                    match self.run_chart(environment_id, q, now).await {
                        Ok((WidgetRunData::Chart { mut points, .. }, _)) => {
                            points.reverse();
                            Some(points)
                        }
                        _ => None,
                    }
                };
                let (kpi, line) = tokio::join!(
                    self.run_kpi(environment_id, model, domain, aggregate, now),
                    trend
                );
                let (mut data, ms) = kpi?;
                if let WidgetRunData::Kpi { values } = &mut data {
                    for v in values {
                        v.sparkline.clone_from(&line);
                    }
                }
                Ok((data, ms))
            }
            WidgetSpec::Table {
                model,
                domain,
                fields,
                order,
                limit,
                totals,
                ..
            } => {
                let query = TableQuery {
                    model,
                    domain,
                    fields,
                    order: order.as_deref(),
                    limit: *limit,
                    offset,
                };
                // Headers and totals are extras: when Odoo refuses them the rows still show.
                let extras = async {
                    let meta = self
                        .dashboard_fields(environment_id, model)
                        .await
                        .unwrap_or_default();
                    let sums = if *totals && offset == 0 {
                        self.table_totals(environment_id, model, domain, fields, &meta, now)
                            .await
                    } else {
                        None
                    };
                    (super::meta::table_columns(fields, &meta), sums)
                };
                let (t, (columns, totals)) =
                    tokio::join!(self.run_table(environment_id, &query, now), extras);
                let t = t?;
                Ok((
                    WidgetRunData::Table {
                        rows: t.rows,
                        total_count: t.total_count,
                        columns,
                        totals,
                    },
                    t.duration_ms,
                ))
            }
            // No groupby: the environment's total is its one bar.
            WidgetSpec::Chart {
                model,
                domain,
                groupby,
                measure,
                ..
            } if groupby.trim().is_empty() => {
                let (data, ms) = self
                    .run_kpi(environment_id, model, domain, measure, now)
                    .await?;
                let WidgetRunData::Kpi { values } = data else {
                    return Err("unexpected KPI result".into());
                };
                let points: Vec<ChartPoint> = values
                    .into_iter()
                    .map(|v| ChartPoint {
                        key: None,
                        label: String::new(),
                        series: None,
                        value: v.value,
                        count: v.count,
                    })
                    .collect();
                let total_count = points.iter().map(|p| p.count).sum();
                Ok((
                    WidgetRunData::Chart {
                        points,
                        total_count,
                    },
                    ms,
                ))
            }
            WidgetSpec::Chart {
                model,
                domain,
                groupby,
                measure,
                limit,
                order,
                series_groupby,
                ..
            } => {
                self.run_chart(
                    environment_id,
                    ChartQuery {
                        model,
                        domain,
                        groupby,
                        measure,
                        limit: *limit,
                        order: order.as_deref(),
                        series: series_groupby.as_deref().filter(|s| !s.trim().is_empty()),
                        count: true,
                    },
                    now,
                )
                .await
            }
            WidgetSpec::Pivot { .. } => self.run_pivot(environment_id, spec, now).await,
            WidgetSpec::Markdown { .. } | WidgetSpec::Artifact { .. } | WidgetSpec::Text { .. } => {
                Err("this widget does not run per environment".into())
            }
        }
    }

    async fn run_kpi(
        &self,
        environment_id: &str,
        model: &str,
        domain: &Value,
        aggregate: &KpiAggregate,
        now: DateTime<Utc>,
    ) -> RunOutcome {
        let expanded = expand_domain_placeholders(domain, now);
        match aggregate_spec(aggregate) {
            None => {
                let res = self
                    .shell_call(read_call(
                        environment_id,
                        model,
                        "search_count",
                        vec![expanded],
                        Map::new(),
                    ))
                    .await
                    .map_err(|e| e.message)?;
                let count = res.data.as_u64().unwrap_or(0);
                Ok((
                    WidgetRunData::Kpi {
                        values: vec![KpiValue {
                            value: count as f64,
                            count,
                            ..KpiValue::default()
                        }],
                    },
                    res.upstream_ms,
                ))
            }
            Some((agg_expr, field_name)) => {
                let mut kwargs = Map::new();
                kwargs.insert("domain".into(), expanded);
                kwargs.insert("fields".into(), json!([agg_expr]));
                kwargs.insert("groupby".into(), json!([]));
                kwargs.insert("lazy".into(), json!(false));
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
                let first = res
                    .data
                    .as_array()
                    .and_then(|rows| rows.first())
                    .and_then(Value::as_object);
                let value = first
                    .map(|obj| extract_number(obj, &field_name))
                    .unwrap_or(0.0);
                let count = first
                    .and_then(|obj| obj.get("__count").and_then(Value::as_u64))
                    .unwrap_or(0);
                Ok((
                    WidgetRunData::Kpi {
                        values: vec![KpiValue {
                            value,
                            count,
                            ..KpiValue::default()
                        }],
                    },
                    res.upstream_ms,
                ))
            }
        }
    }

    pub(crate) async fn run_table(
        &self,
        environment_id: &str,
        q: &TableQuery<'_>,
        now: DateTime<Utc>,
    ) -> std::result::Result<TableRows, String> {
        let expanded = expand_domain_placeholders(q.domain, now);
        let mut kwargs = Map::new();
        let selection = crate::tools::nested::select(q.fields.to_vec());
        if !q.fields.is_empty() {
            kwargs.insert("fields".into(), json!(selection.upstream));
        }
        kwargs.insert("limit".into(), Value::from(q.limit));
        if q.offset > 0 {
            kwargs.insert("offset".into(), Value::from(q.offset));
        }
        if let Some(ord) = q.order {
            kwargs.insert("order".into(), Value::String(ord.to_owned()));
        }
        let read = async {
            let read = self
                .shell_call(read_call(
                    environment_id,
                    q.model,
                    "search_read",
                    vec![expanded.clone()],
                    kwargs,
                ))
                .await
                .map_err(|e| e.message)?;
            let mut rows = read.data.as_array().cloned().unwrap_or_default();
            let mut reader = crate::tools::nested::ShellReader {
                core: self,
                environment_id,
                upstream_ms: read.upstream_ms,
            };
            // Unreadable related records stay null; a run has no warnings to report them in.
            crate::tools::nested::apply(&mut reader, q.model, &mut rows, &selection, &mut Map::new())
                .await
                .map_err(|e| e.message)?;
            Ok::<_, String>((rows, reader.upstream_ms))
        };
        let count = self.shell_call(read_call(
            environment_id,
            q.model,
            "search_count",
            vec![expanded.clone()],
            Map::new(),
        ));
        let (read, count) = tokio::join!(read, count);
        let (rows, mut duration_ms) = read?;
        let shown = rows.len() as u64;
        // A full page may have more after it; a short one ends the records.
        let seen = u64::from(q.offset) + shown;
        let total_count = if shown >= u64::from(q.limit) {
            counted(count, seen, &mut duration_ms)
        } else {
            seen
        };
        Ok(TableRows {
            rows,
            total_count,
            duration_ms,
        })
    }

    async fn run_chart(
        &self,
        environment_id: &str,
        q: ChartQuery<'_>,
        now: DateTime<Utc>,
    ) -> RunOutcome {
        let expanded = expand_domain_placeholders(q.domain, now);
        let agg = aggregate_spec(q.measure);
        let group_fields = match &agg {
            Some((expr, _)) => vec![expr.clone()],
            None => Vec::new(),
        };
        let mut kwargs = Map::new();
        kwargs.insert("domain".into(), expanded.clone());
        kwargs.insert("fields".into(), json!(group_fields));
        let groupby: Vec<&str> = std::iter::once(q.groupby).chain(q.series).collect();
        kwargs.insert("groupby".into(), json!(groupby));
        // With a series each label repeats once per series value.
        let limit = if q.series.is_some() {
            (q.limit * 20).min(2000)
        } else {
            q.limit
        };
        kwargs.insert("limit".into(), Value::from(limit));
        kwargs.insert("lazy".into(), json!(false));
        if let Some(ord) = q.order {
            kwargs.insert("orderby".into(), Value::String(ord.to_owned()));
        }
        let read = self.shell_call(read_call(
            environment_id,
            q.model,
            "read_group",
            Vec::new(),
            kwargs,
        ));
        let count = async {
            match q.count {
                true => Some(
                    self.shell_call(read_call(
                        environment_id,
                        q.model,
                        "search_count",
                        vec![expanded.clone()],
                        Map::new(),
                    ))
                    .await,
                ),
                false => None,
            }
        };
        let (res, count) = tokio::join!(read, count);
        let res = res.map_err(|e| e.message)?;
        let groups = res.data.as_array().cloned().unwrap_or_default();
        let mut points = Vec::with_capacity(groups.len());
        let mut grouped = 0u64;
        for row in &groups {
            let Some(obj) = row.as_object() else {
                continue;
            };
            let label = extract_group_label(obj.get(q.groupby));
            let count = extract_group_count(obj, q.groupby);
            grouped = grouped.saturating_add(count);
            let value = match &agg {
                None => count as f64,
                Some((_, field_name)) => extract_number(obj, field_name),
            };
            points.push(ChartPoint {
                key: Some(group_key(obj.get(q.groupby))),
                series: q.series.map(|s| extract_group_label(obj.get(s))),
                label,
                value,
                count,
            });
        }
        if q.series.is_some() {
            keep_first_labels(&mut points, q.limit as usize);
        }
        let mut duration_ms = res.upstream_ms;
        // With every group read their counts add up to the total; a truncated read needs a real count.
        let total_count = match count {
            Some(count) if groups.len() as u64 >= u64::from(limit) => {
                counted(count, grouped, &mut duration_ms)
            }
            _ => grouped,
        };
        Ok((
            WidgetRunData::Chart {
                points,
                total_count,
            },
            duration_ms,
        ))
    }

    /// One dataset (or live artifact query) as the artifact receives it, with its upstream time.
    async fn run_dataset(
        &self,
        environment_id: &str,
        ds: &ArtifactDataset,
        offset: u32,
        now: DateTime<Utc>,
    ) -> std::result::Result<(Value, u64), String> {
        match ds.kind {
            ArtifactDatasetKind::SearchCount => {
                let expanded = expand_domain_placeholders(&ds.domain, now);
                let res = self
                    .shell_call(read_call(
                        environment_id,
                        &ds.model,
                        "search_count",
                        vec![expanded],
                        Map::new(),
                    ))
                    .await
                    .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
            ArtifactDatasetKind::SearchRead => {
                let t = self
                    .run_table(
                        environment_id,
                        &TableQuery {
                            model: &ds.model,
                            domain: &ds.domain,
                            fields: &ds.fields,
                            order: ds.order.as_deref(),
                            limit: ds.limit,
                            offset,
                        },
                        now,
                    )
                    .await?;
                Ok((
                    json!({ "rows": t.rows, "total_count": t.total_count }),
                    t.duration_ms,
                ))
            }
            ArtifactDatasetKind::ReadGroup => {
                let mut kwargs = Map::new();
                kwargs.insert("domain".into(), expand_domain_placeholders(&ds.domain, now));
                kwargs.insert("fields".into(), json!(ds.fields));
                kwargs.insert("groupby".into(), json!(ds.groupby));
                kwargs.insert("limit".into(), Value::from(ds.limit));
                if offset > 0 {
                    kwargs.insert("offset".into(), Value::from(offset));
                }
                kwargs.insert("lazy".into(), json!(false));
                if let Some(ord) = ds.order.as_deref() {
                    kwargs.insert("orderby".into(), Value::String(ord.to_owned()));
                }
                let res = self
                    .shell_call(read_call(
                        environment_id,
                        &ds.model,
                        "read_group",
                        Vec::new(),
                        kwargs,
                    ))
                    .await
                    .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
        }
    }

    /// Every dataset, concurrently, each on its own environment (the widget's first by default).
    async fn run_artifact(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        html: &str,
        now: DateTime<Utc>,
    ) -> RunOutcome {
        let (out, duration_ms) = self.run_datasets(envs, datasets, now).await?;
        Ok((
            WidgetRunData::Artifact {
                datasets: out,
                html: html.to_owned(),
            },
            duration_ms,
        ))
    }

    /// Datasets by name, run concurrently, each on its environment.
    pub(super) async fn run_datasets(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        now: DateTime<Utc>,
    ) -> std::result::Result<(BTreeMap<String, Value>, u64), String> {
        let runs = datasets.iter().map(|ds| async move {
            let env = match ds.environment_id.as_deref() {
                None => envs.first(),
                Some(id) => envs.iter().find(|e| e.id == id),
            }
            .ok_or_else(|| format!("{}: environment not available", ds.name))?;
            self.run_dataset(&env.id, ds, 0, now)
                .await
                .map_err(|e| format!("{}: {e}", ds.name))
        });
        let mut out = BTreeMap::new();
        let mut duration_ms = 0u64;
        for (ds, run) in datasets.iter().zip(join_all(runs.collect()).await) {
            let (val, ms) = run?;
            duration_ms = duration_ms.max(ms);
            out.insert(ds.name.clone(), val);
        }
        Ok((out, duration_ms))
    }

    /// A read an Artifact widget asks for while it runs (`odx.query`). Only models the widget
    /// declares (its datasets' or `allowed_models`) pass, read-only, on one of its environments.
    pub async fn artifact_query(
        &self,
        dashboard_id: &str,
        widget_id: &str,
        query: ArtifactQuery,
    ) -> Result<Value> {
        let env_id = {
            let s = self.inner.lock().await;
            let data = s.vault()?.data();
            let widget = data
                .dashboards
                .iter()
                .find(|d| d.id == dashboard_id)
                .and_then(|d| d.widgets.iter().find(|w| w.id == widget_id))
                .ok_or_else(|| OdxError::Invalid("widget not found".into()))?;
            let WidgetSpec::Artifact {
                datasets,
                allowed_models,
                ..
            } = &widget.spec
            else {
                return Err(OdxError::Invalid("only artifact widgets can query".into()));
            };
            let model = query.model.trim();
            let allowed = allowed_models.iter().any(|m| m == model)
                || datasets.iter().any(|ds| ds.model == model);
            if !allowed {
                return Err(OdxError::Invalid(format!(
                    "model {model} is not allowed for this artifact; add it to allowed_models"
                )));
            }
            let names = environment_names(data);
            let target = match query
                .environment
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => widget.environment_ids.first(),
                Some(wanted) => widget.environment_ids.iter().find(|id| {
                    id.as_str() == wanted
                        || names
                            .get(*id)
                            .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                }),
            }
            .ok_or_else(|| {
                OdxError::Invalid(
                    "the environment is not one of this artifact's environment_ids".into(),
                )
            })?;
            data.environment(target)?.id.clone()
        };
        if query.offset > MAX_ARTIFACT_QUERY_OFFSET {
            return Err(OdxError::Invalid("offset is limited to 100000".into()));
        }
        let ds = ArtifactDataset {
            name: "query".into(),
            kind: query.kind,
            model: query.model.trim().to_owned(),
            domain: query.domain,
            fields: query.fields.iter().map(|f| f.trim().to_owned()).collect(),
            groupby: query.groupby.iter().map(|g| g.trim().to_owned()).collect(),
            order: query
                .order
                .map(|o| o.trim().to_owned())
                .filter(|o| !o.is_empty()),
            limit: query.limit,
            environment_id: None,
        };
        super::validate_dataset(&ds)?;
        self.run_dataset(&env_id, &ds, query.offset, Utc::now())
            .await
            .map(|(value, _)| value)
            .map_err(OdxError::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_labels_and_counts_follow_read_group_shapes() {
        assert_eq!(extract_group_label(Some(&json!([7, "Spain"]))), "Spain");
        assert_eq!(extract_group_label(Some(&json!(false))), "—");
        assert_eq!(
            extract_group_label(Some(&json!("March 2026"))),
            "March 2026"
        );
        let lazy = json!({"state": "draft", "state_count": 4});
        assert_eq!(extract_group_count(lazy.as_object().unwrap(), "state"), 4);
        let eager = json!({"date_order:month": "March 2026", "__count": 9});
        assert_eq!(
            extract_group_count(eager.as_object().unwrap(), "date_order:month"),
            9
        );
    }

    #[test]
    fn series_charts_keep_the_first_labels() {
        let point = |key: i64, series: &str| ChartPoint {
            label: key.to_string(),
            key: Some(json!(key)),
            series: Some(series.into()),
            value: 1.0,
            count: 1,
        };
        let mut points = vec![
            point(1, "a"),
            point(1, "b"),
            point(2, "a"),
            point(3, "a"),
            point(2, "b"),
        ];
        keep_first_labels(&mut points, 2);
        let kept: Vec<_> = points.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(kept, ["1", "1", "2", "2"]);
    }

    #[tokio::test]
    async fn join_all_keeps_input_order() {
        let slow = async {
            tokio::task::yield_now().await;
            1
        };
        let fast = async { 2 };
        let out = join_all(vec![
            Box::pin(slow) as std::pin::Pin<Box<dyn Future<Output = i32>>>,
            Box::pin(fast),
        ])
        .await;
        assert_eq!(out, vec![1, 2]);
    }
}
