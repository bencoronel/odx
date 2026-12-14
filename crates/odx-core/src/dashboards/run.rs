use super::params::ParamContext;
use super::{
    ArtifactDataset, ArtifactDatasetKind, ArtifactQuery, ChartPoint, DashboardRunResult,
    DashboardWidget, KpiAggregate, KpiValue, MAX_ARTIFACT_QUERY_OFFSET, WidgetEnvironment,
    WidgetRunData, WidgetRunResult, WidgetSpec,
};
use crate::{
    clients::ClientIdentity,
    error::{OdxError, Result},
    execution::Core,
    output::ToolError,
    shell::{ShellCall, ShellResult},
    tools::args::expand_domain_placeholders,
};
use chrono::{DateTime, Days, NaiveDate, Utc};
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

/// Widgets `run_dashboard` runs at once (and per-widget env/dataset fan-out limit), so a big
/// dashboard stays within each environment's queue.
pub(super) const DASHBOARD_POOL: usize = 4;
/// Groups a KPI sparkline shows.
const SPARKLINE_POINTS: u32 = 30;
mod datasets;
mod merge;
mod rpc;

pub(super) use datasets::DatasetsQuery;
use merge::*;
pub(crate) use rpc::DashboardRpcCache;
pub(super) use rpc::{read_call, read_call_as};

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

fn expand_local_date_str(input: &str, today: NaiveDate) -> String {
    if !input.contains("{{") {
        return input.to_owned();
    }
    let mut out = input.replace("{{today}}", &today.format("%Y-%m-%d").to_string());
    let prefix = "{{days_ago:";
    while let Some(start) = out.find(prefix) {
        let rest = &out[start + prefix.len()..];
        let Some(end) = rest.find("}}") else {
            break;
        };
        let raw_n = rest[..end].trim();
        let Ok(n) = raw_n.parse::<i64>() else {
            break;
        };
        let clamped = u64::try_from(n.clamp(0, 3650)).unwrap_or(0);
        let d = today.checked_sub_days(Days::new(clamped)).unwrap_or(today);
        let formatted = d.format("%Y-%m-%d").to_string();
        out.replace_range(start..start + prefix.len() + end + 2, &formatted);
    }
    out
}

fn expand_local_dates(value: &Value, today: NaiveDate) -> Value {
    match value {
        Value::String(s) => Value::String(expand_local_date_str(s, today)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| expand_local_dates(v, today)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), expand_local_dates(v, today)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Expands `{{today}}` and `{{days_ago:N}}` against `today` (local date) so domains stay aligned
/// with `ParamContext`, `Expr::eval`, and `Template::render`, while `{{now}}` and `{{hours_ago:N}}`
/// stay UTC for Odoo datetime columns.
pub(super) fn expand_dashboard_domain(
    domain: &Value,
    today: NaiveDate,
    now: DateTime<Utc>,
) -> Value {
    let with_local_dates = expand_local_dates(domain, today);
    expand_domain_placeholders(&with_local_dates, now)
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

/// A search_count sent after a full page or offset read: its count, or `fallback` when it failed.
fn counted(res: std::result::Result<ShellResult, ToolError>, fallback: u64, ms: &mut u64) -> u64 {
    match res {
        Ok(c) => {
            *ms = ms.saturating_add(c.upstream_ms);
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
        self.run_dashboard_widget_as(dashboard_id, widget_id, params, offset, None)
            .await
    }

    pub(crate) async fn run_dashboard_widget_as(
        &self,
        dashboard_id: &str,
        widget_id: &str,
        params: &BTreeMap<String, Value>,
        offset: u32,
        client: Option<&ClientIdentity>,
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
        let mut res = self
            .execute_bound(&widget, &envs, &ctx, offset, client)
            .await;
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
        self.run_dashboard_as(dashboard_id, params, None).await
    }

    pub(crate) async fn run_dashboard_as(
        &self,
        dashboard_id: &str,
        params: &BTreeMap<String, Value>,
        client: Option<&ClientIdentity>,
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
                let mut res = self.execute_bound(widget, &envs, ctx, 0, client).await;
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

    /// Runs a widget on each of `envs` concurrently (bounded by `pool`) and merges the answers.
    pub(super) async fn execute_widget(
        &self,
        widget: &DashboardWidget,
        envs: &[WidgetEnvironment],
        ctx: &ParamContext,
        offset: u32,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> WidgetRunResult {
        let now = Utc::now();
        let today = ctx.today();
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
            WidgetSpec::Artifact {
                datasets,
                html,
                plugin,
                ..
            } => {
                let html = match plugin {
                    None => Ok(html.clone()),
                    Some(id) => self
                        .widget_plugin_html(id, envs)
                        .await
                        .map_err(|e| e.to_string()),
                };
                match html {
                    Ok(html) => {
                        let q = DatasetsQuery { envs, datasets };
                        self.run_artifact(q, &html, today, now, client, pool).await
                    }
                    Err(e) => (Err(e), Vec::new()),
                }
            }
            WidgetSpec::Text { template, datasets } => {
                let q = DatasetsQuery { envs, datasets };
                self.run_text(q, template, ctx, now, client, pool).await
            }
            spec => {
                let runs = envs
                    .iter()
                    .map(|env| async move {
                        let _slot = pool.acquire().await.ok();
                        self.execute_on(spec, &env.id, today, now, offset, client)
                            .await
                    })
                    .collect();
                let runs = join_all(runs).await;
                let (outcome, warnings) = if matches!(spec, WidgetSpec::Pivot { .. }) {
                    super::compose::merge_pivots(spec, envs, runs)
                } else {
                    merge_runs(spec, envs, runs)
                };
                (super::compose::with_columns(spec, outcome, today), warnings)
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
        today: NaiveDate,
        now: DateTime<Utc>,
        offset: u32,
        client: Option<&ClientIdentity>,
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
                    match self.run_chart(environment_id, q, today, now, client).await {
                        Ok((WidgetRunData::Chart { mut points, .. }, _)) => {
                            points.reverse();
                            Some(points)
                        }
                        _ => None,
                    }
                };
                let (kpi, line) = tokio::join!(
                    self.run_kpi(
                        environment_id,
                        model,
                        expand_dashboard_domain(domain, today, now),
                        aggregate,
                        client
                    ),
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
                        .dashboard_fields_as(environment_id, model, client)
                        .await
                        .unwrap_or_default();
                    let sums = if *totals && offset == 0 {
                        self.table_totals(
                            environment_id,
                            model,
                            expand_dashboard_domain(domain, today, now),
                            fields,
                            &meta,
                            client,
                        )
                        .await
                    } else {
                        None
                    };
                    (super::meta::table_columns(fields, &meta), sums)
                };
                let (t, (columns, totals)) = tokio::join!(
                    self.run_table_as(environment_id, &query, today, now, client),
                    extras
                );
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
                    .run_kpi(
                        environment_id,
                        model,
                        expand_dashboard_domain(domain, today, now),
                        measure,
                        client,
                    )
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
                    today,
                    now,
                    client,
                )
                .await
            }
            WidgetSpec::Pivot { .. } => {
                self.run_pivot(environment_id, spec, today, now, client)
                    .await
            }
            WidgetSpec::Markdown { .. } | WidgetSpec::Artifact { .. } | WidgetSpec::Text { .. } => {
                Err("this widget does not run per environment".into())
            }
        }
    }

    /// `expanded`: the domain with its placeholders already expanded (`expand_dashboard_domain`).
    async fn run_kpi(
        &self,
        environment_id: &str,
        model: &str,
        expanded: Value,
        aggregate: &KpiAggregate,
        client: Option<&ClientIdentity>,
    ) -> RunOutcome {
        match aggregate_spec(aggregate) {
            None => {
                let res = self
                    .dashboard_read_call(read_call_as(
                        environment_id,
                        model,
                        "search_count",
                        vec![expanded],
                        Map::new(),
                        client,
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
                    .dashboard_read_call(read_call_as(
                        environment_id,
                        model,
                        "read_group",
                        Vec::new(),
                        kwargs,
                        client,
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

    pub(crate) async fn run_table_as(
        &self,
        environment_id: &str,
        q: &TableQuery<'_>,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> std::result::Result<TableRows, String> {
        let expanded = expand_dashboard_domain(q.domain, today, now);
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
        let search_call = read_call_as(
            environment_id,
            q.model,
            "search_read",
            vec![expanded.clone()],
            kwargs,
            client,
        );
        let read = if q.offset == 0 {
            self.dashboard_read_call(search_call).await
        } else {
            self.shell_call(search_call).await
        }
        .map_err(|e| e.message)?;
        let mut rows = read.data.as_array().cloned().unwrap_or_default();
        let mut reader = crate::tools::nested::ShellReader {
            core: self,
            environment_id,
            upstream_ms: read.upstream_ms,
            client,
        };
        // Unreadable related records stay null; a run has no warnings to report them in.
        crate::tools::nested::apply(&mut reader, q.model, &mut rows, &selection, &mut Map::new())
            .await
            .map_err(|e| e.message)?;
        let mut duration_ms = reader.upstream_ms;
        let shown = rows.len() as u64;
        // A full page or non-zero offset may have more (or fewer if offset > total) records;
        // a short first page already knows the exact total without an extra search_count RPC.
        let seen = u64::from(q.offset) + shown;
        let total_count = if shown >= u64::from(q.limit) || q.offset > 0 {
            let count_call = read_call_as(
                environment_id,
                q.model,
                "search_count",
                vec![expanded],
                Map::new(),
                client,
            );
            let count = if q.offset == 0 {
                self.dashboard_read_call(count_call).await
            } else {
                self.shell_call(count_call).await
            };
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
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> RunOutcome {
        let expanded = expand_dashboard_domain(q.domain, today, now);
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
        let res = self
            .dashboard_read_call(read_call_as(
                environment_id,
                q.model,
                "read_group",
                Vec::new(),
                kwargs,
                client,
            ))
            .await
            .map_err(|e| e.message)?;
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
        let total_count = if q.count && groups.len() as u64 >= u64::from(limit) {
            let count = self
                .dashboard_read_call(read_call_as(
                    environment_id,
                    q.model,
                    "search_count",
                    vec![expanded],
                    Map::new(),
                    client,
                ))
                .await;
            counted(count, grouped, &mut duration_ms)
        } else {
            grouped
        };
        Ok((
            WidgetRunData::Chart {
                points,
                total_count,
            },
            duration_ms,
        ))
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

    #[test]
    fn expand_dashboard_domain_uses_local_date_for_day_placeholders_and_utc_for_time() {
        use chrono::TimeZone;
        let local_today = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        let utc_now = Utc.with_ymd_and_hms(2026, 12, 3, 23, 30, 0).unwrap();
        let domain = json!([
            ["date", "=", "{{today}}"],
            ["date", ">=", "{{days_ago:1}}"],
            ["create_date", "<=", "{{now}}"],
            ["write_date", ">=", "{{hours_ago:2}}"]
        ]);
        assert_eq!(
            expand_dashboard_domain(&domain, local_today, utc_now),
            json!([
                ["date", "=", "2026-12-04"],
                ["date", ">=", "2026-12-03"],
                ["create_date", "<=", "2026-12-03 23:30:00"],
                ["write_date", ">=", "2026-12-03 21:30:00"]
            ])
        );
    }
}
