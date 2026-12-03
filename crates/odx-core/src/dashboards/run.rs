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
/// Short-TTL cache for dashboard read queries (`offset == 0`).
const DASHBOARD_RPC_TTL: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_DASHBOARD_RPC_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    session: u64,
    vault_generation: u64,
    environment_id: String,
    environment_revision: u64,
    client_id: Option<String>,
    client_revision: Option<u64>,
    model: String,
    method: String,
    canonical_args_json: String,
    canonical_kwargs_json: String,
}

struct CacheEntry {
    at: std::time::Instant,
    result: ShellResult,
}

type InflightResult = std::result::Result<ShellResult, ToolError>;
type InflightTx = tokio::sync::watch::Sender<Option<InflightResult>>;
type InflightRx = tokio::sync::watch::Receiver<Option<InflightResult>>;

#[derive(Default)]
struct CacheState {
    entries: std::collections::HashMap<CacheKey, CacheEntry>,
    inflight: std::collections::HashMap<CacheKey, InflightRx>,
}

#[derive(Default)]
pub(crate) struct DashboardRpcCache {
    state: std::sync::Mutex<CacheState>,
}

impl DashboardRpcCache {
    pub(crate) fn clear(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.entries.clear();
        state.inflight.clear();
    }
}

struct InflightGuard<'a> {
    cache: &'a DashboardRpcCache,
    key: Option<CacheKey>,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut state = self
                .cache
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.inflight.remove(&key);
        }
    }
}

fn canonicalize_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(&String, Value)> = map
                .iter()
                .map(|(k, val)| (k, canonicalize_value(val)))
                .collect();
            entries.sort_by_key(|(k, _)| *k);
            let mut sorted = Map::with_capacity(entries.len());
            for (k, val) in entries {
                sorted.insert(k.clone(), val);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_value).collect()),
        other => other.clone(),
    }
}

fn canonical_json(value: &Value) -> String {
    serde_json::to_string(&canonicalize_value(value)).unwrap_or_default()
}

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

/// A read-only call, either by the desktop (client = None) or an audited MCP client.
pub(super) fn read_call_as(
    environment_id: &str,
    model: &str,
    method: &str,
    args: Vec<Value>,
    kwargs: Map<String, Value>,
    client: Option<&ClientIdentity>,
) -> ShellCall {
    ShellCall {
        environment_id: environment_id.to_owned(),
        model: model.to_owned(),
        method: method.into(),
        args,
        kwargs,
        context: Map::new(),
        confirmed: false,
        client_id: client.map(|c| c.client_id.clone()),
        client_revision: client.map(|c| c.revision),
    }
}

/// A read-only call made by the desktop itself (no client grant applies).
pub(super) fn read_call(
    environment_id: &str,
    model: &str,
    method: &str,
    args: Vec<Value>,
    kwargs: Map<String, Value>,
) -> ShellCall {
    read_call_as(environment_id, model, method, args, kwargs, None)
}

impl Core {
    /// Execute a dashboard read call with short-TTL caching and inflight deduplication.
    pub(super) async fn dashboard_read_call(
        &self,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        if !call.context.is_empty() || call.kwargs.contains_key("context") {
            return self.shell_call(call).await;
        }
        let key = {
            let s = self.inner.lock().await;
            let Ok(v) = s.vault() else {
                drop(s);
                return self.shell_call(call).await;
            };
            let data = v.data();
            let Ok(env) = data.environment(&call.environment_id) else {
                drop(s);
                return self.shell_call(call).await;
            };
            if let Some(client_id) = &call.client_id {
                let authorized = data.clients.iter().any(|g| {
                    &g.id == client_id
                        && !g.revoked
                        && Some(g.revision) == call.client_revision
                        && (g.all_environments || g.environment_ids.contains(&env.id))
                        && g.capabilities.contains(&crate::clients::Capability::OdooRead)
                });
                if !authorized {
                    drop(s);
                    return self.shell_call(call).await;
                }
            }
            CacheKey {
                session: s.session,
                vault_generation: v.generation,
                environment_id: env.id.clone(),
                environment_revision: env.revision,
                client_id: call.client_id.clone(),
                client_revision: call.client_revision,
                model: call.model.clone(),
                method: call.method.clone(),
                canonical_args_json: canonical_json(&Value::Array(call.args.clone())),
                canonical_kwargs_json: canonical_json(&Value::Object(call.kwargs.clone())),
            }
        };

        enum Action {
            Hit(ShellResult),
            Wait(InflightRx),
            Leader(InflightTx),
        }

        let action = {
            let mut state = self
                .dashboard_rpc_cache
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = state.entries.get(&key) {
                if entry.at.elapsed() < DASHBOARD_RPC_TTL {
                    Action::Hit(ShellResult {
                        upstream_ms: 0,
                        ..entry.result.clone()
                    })
                } else {
                    state.entries.remove(&key);
                    if let Some(rx) = state.inflight.get(&key) {
                        Action::Wait(rx.clone())
                    } else {
                        let (tx, rx) = tokio::sync::watch::channel(None);
                        state.inflight.insert(key.clone(), rx);
                        Action::Leader(tx)
                    }
                }
            } else if let Some(rx) = state.inflight.get(&key) {
                Action::Wait(rx.clone())
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                state.inflight.insert(key.clone(), rx);
                Action::Leader(tx)
            }
        };

        match action {
            Action::Hit(res) => Ok(res),
            Action::Wait(mut rx) => {
                loop {
                    if let Some(res) = rx.borrow().clone() {
                        return res.map(|ok| ShellResult {
                            upstream_ms: 0,
                            ..ok
                        });
                    }
                    if rx.changed().await.is_err() {
                        return self.shell_call(call).await;
                    }
                }
            }
            Action::Leader(tx) => {
                let mut guard = InflightGuard {
                    cache: &self.dashboard_rpc_cache,
                    key: Some(key.clone()),
                };
                let res = self.shell_call(call).await;
                {
                    let mut state = self
                        .dashboard_rpc_cache
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.key = None;
                    let still_inflight = state.inflight.remove(&key).is_some();
                    if still_inflight && let Ok(ref ok) = res {
                        state
                            .entries
                            .retain(|_, e| e.at.elapsed() < DASHBOARD_RPC_TTL);
                        while state.entries.len() >= MAX_DASHBOARD_RPC_ENTRIES {
                            let Some(oldest) = state
                                .entries
                                .iter()
                                .min_by_key(|(_, e)| e.at)
                                .map(|(k, _)| k.clone())
                            else {
                                break;
                            };
                            state.entries.remove(&oldest);
                        }
                        state.entries.insert(
                            key,
                            CacheEntry {
                                at: std::time::Instant::now(),
                                result: ok.clone(),
                            },
                        );
                    }
                }
                let _ = tx.send(Some(res.clone()));
                res
            }
        }
    }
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
    let mut totals_incomplete = false;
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
                // Totals add up across environments; if any environment failed to compute totals,
                // omit combined totals rather than presenting partial totals as the whole.
                let totals = match (totals, more_totals) {
                    (Some(mut a), Some(b)) if !totals_incomplete => {
                        a.retain(|k, _| b.contains_key(k));
                        for (k, v) in &mut a {
                            *v += b[k];
                        }
                        (!a.is_empty()).then_some(a)
                    }
                    (Some(_), None) | (None, Some(_)) => {
                        totals_incomplete = true;
                        None
                    }
                    _ => None,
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
    if totals_incomplete {
        errors.push("totals omitted: could not compute totals for all environments".into());
    }
    if let Some(WidgetRunData::Table { totals, .. }) = &mut merged
        && !errors.is_empty()
        && compare
        && totals.is_some()
    {
        *totals = None;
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
        let mut res = self.execute_bound(&widget, &envs, &ctx, offset, client).await;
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
                        self.run_artifact(envs, datasets, &html, today, now, client, pool)
                            .await
                    }
                    Err(e) => (Err(e), Vec::new()),
                }
            }
            WidgetSpec::Text { template, datasets } => {
                self.run_text(envs, datasets, template, ctx, now, client, pool)
                    .await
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
                    self.run_kpi(environment_id, model, domain, aggregate, today, now, client),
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
                            domain,
                            fields,
                            &meta,
                            today,
                            now,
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
                    .run_kpi(environment_id, model, domain, measure, today, now, client)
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

    #[allow(clippy::too_many_arguments)]
    async fn run_kpi(
        &self,
        environment_id: &str,
        model: &str,
        domain: &Value,
        aggregate: &KpiAggregate,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> RunOutcome {
        let expanded = expand_dashboard_domain(domain, today, now);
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

    /// One dataset (or live artifact query) as the artifact receives it, with its upstream time.
    pub(crate) async fn run_dataset(
        &self,
        environment_id: &str,
        ds: &ArtifactDataset,
        offset: u32,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
    ) -> std::result::Result<(Value, u64), String> {
        match ds.kind {
            ArtifactDatasetKind::SearchCount => {
                let expanded = expand_dashboard_domain(&ds.domain, today, now);
                let call = read_call_as(
                    environment_id,
                    &ds.model,
                    "search_count",
                    vec![expanded],
                    Map::new(),
                    client,
                );
                let res = if offset == 0 {
                    self.dashboard_read_call(call).await
                } else {
                    self.shell_call(call).await
                }
                .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
            ArtifactDatasetKind::SearchRead => {
                let t = self
                    .run_table_as(
                        environment_id,
                        &TableQuery {
                            model: &ds.model,
                            domain: &ds.domain,
                            fields: &ds.fields,
                            order: ds.order.as_deref(),
                            limit: ds.limit,
                            offset,
                        },
                        today,
                        now,
                        client,
                    )
                    .await?;
                Ok((
                    json!({ "rows": t.rows, "total_count": t.total_count }),
                    t.duration_ms,
                ))
            }
            ArtifactDatasetKind::ReadGroup => {
                let mut kwargs = Map::new();
                kwargs.insert(
                    "domain".into(),
                    expand_dashboard_domain(&ds.domain, today, now),
                );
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
                let call = read_call_as(
                    environment_id,
                    &ds.model,
                    "read_group",
                    Vec::new(),
                    kwargs,
                    client,
                );
                let res = if offset == 0 {
                    self.dashboard_read_call(call).await
                } else {
                    self.shell_call(call).await
                }
                .map_err(|e| e.message)?;
                Ok((res.data, res.upstream_ms))
            }
        }
    }

    /// Every dataset, concurrently, each on its own environment (the widget's first by default).
    #[allow(clippy::too_many_arguments)]
    async fn run_artifact(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        html: &str,
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> (RunOutcome, Vec<String>) {
        match self
            .run_datasets(envs, datasets, today, now, client, pool)
            .await
        {
            Ok((out, duration_ms, warnings)) => (
                Ok((
                    WidgetRunData::Artifact {
                        datasets: out,
                        html: html.to_owned(),
                    },
                    duration_ms,
                )),
                warnings,
            ),
            Err(e) => (Err(e), Vec::new()),
        }
    }

    /// Datasets by name, run concurrently (bounded by `pool`), tolerating partial failures.
    pub(super) async fn run_datasets(
        &self,
        envs: &[WidgetEnvironment],
        datasets: &[ArtifactDataset],
        today: NaiveDate,
        now: DateTime<Utc>,
        client: Option<&ClientIdentity>,
        pool: &tokio::sync::Semaphore,
    ) -> std::result::Result<(BTreeMap<String, Value>, u64, Vec<String>), String> {
        if datasets.is_empty() {
            return Ok((BTreeMap::new(), 0, Vec::new()));
        }
        let runs = datasets.iter().map(|ds| async move {
            let _slot = pool.acquire().await.ok();
            let env = match ds.environment_id.as_deref() {
                None => envs.first(),
                Some(id) => envs.iter().find(|e| e.id == id),
            }
            .ok_or_else(|| format!("{}: environment not available", ds.name))?;
            self.run_dataset(&env.id, ds, 0, today, now, client)
                .await
                .map_err(|e| format!("{}: {e}", ds.name))
        });
        let mut out = BTreeMap::new();
        let mut warnings = Vec::new();
        let mut duration_ms = 0u64;
        let mut succeeded = 0usize;
        for (ds, run) in datasets.iter().zip(join_all(runs.collect()).await) {
            match run {
                Ok((val, ms)) => {
                    succeeded += 1;
                    duration_ms = duration_ms.max(ms);
                    out.insert(ds.name.clone(), val);
                }
                Err(e) => {
                    warnings.push(e);
                    out.insert(ds.name.clone(), empty_dataset_value(ds.kind));
                }
            }
        }
        if succeeded == 0 {
            return Err(warnings.join("; "));
        }
        Ok((out, duration_ms, warnings))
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
        self.run_dataset(
            &env_id,
            &ds,
            query.offset,
            chrono::Local::now().date_naive(),
            Utc::now(),
            None,
        )
        .await
        .map(|(value, _)| value)
        .map_err(OdxError::Invalid)
    }
}

fn empty_dataset_value(kind: ArtifactDatasetKind) -> Value {
    match kind {
        ArtifactDatasetKind::SearchCount => json!(0),
        ArtifactDatasetKind::SearchRead => json!({ "rows": [], "total_count": 0 }),
        ArtifactDatasetKind::ReadGroup => json!([]),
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

    #[test]
    fn merge_runs_omits_incomplete_multi_env_table_totals_with_warning() {
        let envs = vec![
            WidgetEnvironment {
                id: "e1".into(),
                name: "A".into(),
            },
            WidgetEnvironment {
                id: "e2".into(),
                name: "B".into(),
            },
        ];
        let spec = WidgetSpec::Table {
            model: "sale.order".into(),
            domain: json!([]),
            fields: vec!["name".into(), "amount".into()],
            order: None,
            limit: 50,
            columns: vec![],
            totals: true,
        };
        let ok_with_totals = |amt: f64| {
            Ok((
                WidgetRunData::Table {
                    rows: vec![json!({"id": 1, "name": "SO1", "amount": amt})],
                    total_count: 1,
                    columns: vec![],
                    totals: Some(BTreeMap::from([("amount".into(), amt)])),
                },
                5,
            ))
        };
        let ok_no_totals = Ok((
            WidgetRunData::Table {
                rows: vec![json!({"id": 2, "name": "SO2", "amount": 20.0})],
                total_count: 1,
                columns: vec![],
                totals: None,
            },
            5,
        ));

        // Both compute totals -> combined sum.
        let (res, warnings) = merge_runs(&spec, &envs, vec![ok_with_totals(10.0), ok_with_totals(20.0)]);
        assert!(warnings.is_empty());
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, Some(BTreeMap::from([("amount".into(), 30.0)])));

        // One env omits totals -> combined totals omitted + warning.
        let (res, warnings) = merge_runs(&spec, &envs, vec![ok_with_totals(10.0), ok_no_totals]);
        assert!(!warnings.is_empty());
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, None);

        // One env errors -> combined totals omitted.
        let (res, warnings) = merge_runs(
            &spec,
            &envs,
            vec![ok_with_totals(10.0), Err("upstream error".into())],
        );
        assert_eq!(warnings, ["B: upstream error"]);
        let (WidgetRunData::Table { totals, .. }, _) = res.unwrap() else {
            panic!()
        };
        assert_eq!(totals, None);
    }

    #[test]
    fn canonical_json_normalizes_object_key_order() {
        let mut a = Map::new();
        a.insert("z".into(), json!({"b": 2, "a": 1}));
        a.insert("a".into(), json!([{"y": 1, "x": 2}]));
        let mut b = Map::new();
        b.insert("a".into(), json!([{"x": 2, "y": 1}]));
        b.insert("z".into(), json!({"a": 1, "b": 2}));
        assert_eq!(
            canonical_json(&Value::Object(a)),
            canonical_json(&Value::Object(b))
        );
    }

    #[test]
    fn dashboard_rpc_cache_evicts_expired_and_enforces_max_entries() {
        let cache = DashboardRpcCache::default();
        let make_key = |idx: usize, client_id: Option<&str>| CacheKey {
            session: 1,
            vault_generation: 1,
            environment_id: "env-1".into(),
            environment_revision: 1,
            client_id: client_id.map(str::to_owned),
            client_revision: client_id.map(|_| 1),
            model: "res.partner".into(),
            method: "search_count".into(),
            canonical_args_json: format!("[{idx}]"),
            canonical_kwargs_json: "{}".into(),
        };
        {
            let mut state = cache.state.lock().unwrap();
            let expired = std::time::Instant::now() - std::time::Duration::from_secs(30);
            state.entries.insert(
                make_key(0, Some("c1")),
                CacheEntry {
                    at: expired,
                    result: ShellResult {
                        data: json!(0),
                        write: false,
                        upstream_ms: 5,
                        upstream_bytes: 10,
                    },
                },
            );
            for i in 1..=MAX_DASHBOARD_RPC_ENTRIES + 10 {
                state.entries.retain(|_, e| e.at.elapsed() < DASHBOARD_RPC_TTL);
                while state.entries.len() >= MAX_DASHBOARD_RPC_ENTRIES {
                    let oldest = state
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.at)
                        .map(|(k, _)| k.clone())
                        .unwrap();
                    state.entries.remove(&oldest);
                }
                state.entries.insert(
                    make_key(i, None),
                    CacheEntry {
                        at: std::time::Instant::now(),
                        result: ShellResult {
                            data: json!(i),
                            write: false,
                            upstream_ms: 5,
                            upstream_bytes: 10,
                        },
                    },
                );
            }
            assert!(!state.entries.contains_key(&make_key(0, Some("c1"))));
            assert_eq!(state.entries.len(), MAX_DASHBOARD_RPC_ENTRIES);
        }
        cache.clear();
        assert!(cache.state.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn dashboard_read_call_deduplicates_inflight_and_caches_per_actor() {
        use axum::{Json, Router, extract::State, routing::post};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Clone)]
        struct MockState {
            rpc_calls: Arc<AtomicUsize>,
            gate: Arc<tokio::sync::Notify>,
            gate_open: Arc<std::sync::atomic::AtomicBool>,
        }

        async fn handler(State(st): State<MockState>, Json(body): Json<Value>) -> Json<Value> {
            let id = body["id"].clone();
            let method = body["method"].as_str().unwrap_or("");
            if method == "call" {
                let svc = body["params"]["service"].as_str().unwrap_or("");
                if svc == "common" {
                    return Json(json!({"jsonrpc": "2.0", "id": id, "result": 7}));
                }
                if svc == "object" {
                    st.rpc_calls.fetch_add(1, Ordering::SeqCst);
                    while !st.gate_open.load(Ordering::SeqCst) {
                        st.gate.notified().await;
                    }
                    return Json(json!({"jsonrpc": "2.0", "id": id, "result": 42}));
                }
            }
            Json(json!({"jsonrpc": "2.0", "id": id, "result": null}))
        }

        let state = MockState {
            rpc_calls: Arc::new(AtomicUsize::new(0)),
            gate: Arc::new(tokio::sync::Notify::new()),
            gate_open: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let app = Router::new()
            .route("/jsonrpc", post(handler))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("http://{addr}");

        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        let env = core
            .save_environment(crate::config::EnvironmentDraft {
                name: "Sim".into(),
                url,
                database: "db".into(),
                login: "user".into(),
                protocol: crate::Protocol::LegacyJsonrpc,
                context: json!({}),
                secret: "secret".into(),
            })
            .await
            .unwrap();
        let issued = core
            .create_client(
                "reader",
                crate::ClientScope::All,
                vec![crate::clients::Capability::OdooRead],
            )
            .await
            .unwrap();
        let client = core.authenticate_client(&issued.token).await.unwrap();

        // Two concurrent identical desktop reads coalesce into a single upstream RPC.
        let (c1, c2) = (core.clone(), core.clone());
        let (e1, e2) = (env.id.clone(), env.id.clone());
        let h1 = tokio::spawn(async move {
            c1.dashboard_read_call(read_call(&e1, "res.partner", "search_count", vec![json!([])], Map::new()))
                .await
        });
        let h2 = tokio::spawn(async move {
            c2.dashboard_read_call(read_call(&e2, "res.partner", "search_count", vec![json!([])], Map::new()))
                .await
        });
        while state.rpc_calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
        state.gate_open.store(true, Ordering::SeqCst);
        state.gate.notify_waiters();
        let (r1, r2) = tokio::join!(h1, h2);
        assert_eq!(r1.unwrap().unwrap().data, json!(42));
        assert_eq!(r2.unwrap().unwrap().data, json!(42));
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 1);

        // Sequential repeat hits the TTL cache (no additional RPC).
        let r3 = core
            .dashboard_read_call(read_call(
                &env.id,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
            ))
            .await
            .unwrap();
        assert_eq!(r3.data, json!(42));
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 1);

        // Different actor (MCP client vs desktop) does not share cache entries.
        let r4 = core
            .dashboard_read_call(read_call_as(
                &env.id,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
                Some(&client),
            ))
            .await
            .unwrap();
        assert_eq!(r4.data, json!(42));
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 2);

        // Locking clears the cache.
        core.lock().await;
        assert!(core.dashboard_rpc_cache.state.lock().unwrap().entries.is_empty());
        server.abort();
    }
}
